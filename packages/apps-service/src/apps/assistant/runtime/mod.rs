//! The DSH child process, the sessions it drives, and the events it reports.

use crate::{
    apps::assistant::{
        config::{AssistantRuntimeOptions, ResolvedRuntimeConfig},
        protocol::{
            ApprovalOutcome, AssistantEventKind, SdkTextBlock, SdkUserQuestionResult,
            SessionQueryParams, SessionResumeParams, SessionStatus, TurnErrorPayload,
        },
        store,
    },
    core::{db::DbPool, error::ApiError},
};
use events::dispatch_frame;
use process::{kill_process_tree, spawn_and_initialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncWriteExt,
    process::{Child, ChildStdin},
    sync::{mpsc, oneshot, watch, Mutex},
};

mod events;
mod process;
mod server_requests;
mod shared;

pub use shared::SharedSupervisor;

const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const IDLE_TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// How long a write to DSH's stdin may block before it is reported as failed.
const STDIN_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long DSH gets to stop itself before its process group is killed.
const SHUTDOWN_REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
struct RuntimeKey {
    dsh_bin: PathBuf,
    provider: String,
    model: String,
}

struct PendingApproval {
    session_id: String,
    tx: oneshot::Sender<ApprovalOutcome>,
}

struct PendingQuestion {
    session_id: String,
    tx: oneshot::Sender<SdkUserQuestionResult>,
}

type PendingRpcMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

struct RunningDsh {
    key: RuntimeKey,
    stdin: Arc<Mutex<ChildStdin>>,
    child: Mutex<Child>,
    /// The child's process id, which is also the id of the process group it
    /// leads, so a signal to the group reaches everything DSH started.
    pid: Option<u32>,
    pending_rpc: PendingRpcMap,
    next_id: AtomicU64,
    active_dsh_sessions: Mutex<HashSet<String>>,
    last_used: Mutex<Instant>,
    _stderr_tail: Arc<Mutex<Vec<u8>>>,
    reader_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl RunningDsh {
    async fn send_json(&self, frame: &Value) -> Result<(), String> {
        let mut line = serde_json::to_string(frame).map_err(|err| err.to_string())?;
        line.push('\n');
        let mut stdin = self.stdin.lock().await;
        tokio::time::timeout(STDIN_WRITE_TIMEOUT, async {
            stdin
                .write_all(line.as_bytes())
                .await
                .map_err(|err| format!("failed writing to DSH stdin: {err}"))?;
            stdin
                .flush()
                .await
                .map_err(|err| format!("failed flushing DSH stdin: {err}"))
        })
        .await
        .map_err(|_| {
            format!(
                "timed out writing to DSH stdin after {}s",
                STDIN_WRITE_TIMEOUT.as_secs()
            )
        })?
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending_rpc.lock().await.insert(id, tx);
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(err) = self.send_json(&frame).await {
            self.pending_rpc.lock().await.remove(&id);
            return Err(err);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("DSH runtime exited before responding".to_string()),
            Err(_) => {
                self.pending_rpc.lock().await.remove(&id);
                Err(format!("timed out waiting for DSH {method} response"))
            }
        }
    }

    async fn stderr_summary(&self) -> String {
        let bytes = self._stderr_tail.lock().await;
        String::from_utf8_lossy(&bytes).trim().to_string()
    }

    async fn is_alive(&self) -> bool {
        let mut child = self.child.lock().await;
        matches!(child.try_wait(), Ok(None))
    }

    /// Stop DSH and everything it started, then fail every RPC still waiting.
    async fn terminate(&self) {
        if let Some(handle) = self.reader_task.lock().await.take() {
            handle.abort();
        }
        self.request_shutdown().await;
        let mut child = self.child.lock().await;
        kill_process_tree(self.pid, &mut child).await;
        drop(child);
        let mut pending = self.pending_rpc.lock().await;
        for (_, tx) in pending.drain() {
            let _ = tx.send(Err("DSH runtime was stopped".to_string()));
        }
    }

    /// Ask DSH to stop itself before its process group is killed. Best effort:
    /// a runtime that is wedged or already gone must not delay the kill.
    async fn request_shutdown(&self) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "shutdown",
            "params": {},
        });
        let _ = tokio::time::timeout(SHUTDOWN_REQUEST_TIMEOUT, self.send_json(&frame)).await;
    }
}

struct SharedState {
    db: DbPool,
    /// How long an approval or question waits for the user.
    user_response_timeout: Duration,
    watchers: Mutex<HashMap<String, watch::Sender<u64>>>,
    dsh_to_local: Mutex<HashMap<String, String>>,
    /// Raw `session.event` payloads forwarded to one-off turns that no
    /// assistant session tracks (see `shared`).
    event_taps: Mutex<HashMap<String, mpsc::UnboundedSender<Value>>>,
    pending_approvals: Mutex<HashMap<String, PendingApproval>>,
    pending_questions: Mutex<HashMap<String, PendingQuestion>>,
    runtime: Mutex<Option<Arc<RunningDsh>>>,
}

impl SharedState {
    async fn bump_watcher(&self, session_id: &str) {
        let tx = {
            let mut watchers = self.watchers.lock().await;
            watchers
                .entry(session_id.to_string())
                .or_insert_with(|| watch::channel(0u64).0)
                .clone()
        };
        let next = (*tx.borrow()).wrapping_add(1);
        let _ = tx.send(next);
    }

    async fn record_and_notify(&self, session_id: &str, kind: AssistantEventKind, payload: Value) {
        if let Err(err) = store::append_event(&self.db, session_id.to_string(), kind, payload).await
        {
            eprintln!(
                "apps-service: failed to record assistant event for session {session_id}: {err}"
            );
            return;
        }
        self.bump_watcher(session_id).await;
    }

    async fn resolve_local_session_id(&self, dsh_session_id: &str) -> Option<String> {
        self.dsh_to_local.lock().await.get(dsh_session_id).cloned()
    }

    /// Forward one raw `session.event` payload to the tap of a one-off turn, if
    /// any is listening for this DSH session.
    async fn forward_event(&self, dsh_session_id: &str, event: &Value) {
        let taps = self.event_taps.lock().await;
        if let Some(tx) = taps.get(dsh_session_id) {
            let _ = tx.send(event.clone());
        }
    }

    /// Drop every tap. The turns they belong to can no longer make progress
    /// once the runtime they listen to is gone.
    async fn close_event_taps(&self) {
        self.event_taps.lock().await.clear();
    }

    async fn clear_pending_requests(&self) {
        self.pending_approvals.lock().await.clear();
        self.pending_questions.lock().await.clear();
    }

    async fn settle_running_sessions(&self, error_message: Option<&str>) {
        self.clear_pending_requests().await;
        let Ok(ids) = store::list_running_session_ids(&self.db).await else {
            return;
        };
        for id in ids {
            let _ = store::set_session_status(
                &self.db,
                id.clone(),
                SessionStatus::Idle,
                error_message.map(str::to_string),
            )
            .await;
            if let Some(msg) = error_message {
                self.record_and_notify(
                    &id,
                    AssistantEventKind::TurnError,
                    TurnErrorPayload::turn_failed(msg).to_value(),
                )
                .await;
            } else {
                self.record_and_notify(
                    &id,
                    AssistantEventKind::Status,
                    json!({ "status": "idle", "stopped": true }),
                )
                .await;
            }
        }
    }
}

#[derive(Clone)]
pub struct DshSupervisor {
    pub options: AssistantRuntimeOptions,
    shared: Arc<SharedState>,
}

impl DshSupervisor {
    pub fn new(db: DbPool, options: AssistantRuntimeOptions) -> Self {
        let shared = Arc::new(SharedState {
            db,
            user_response_timeout: options.user_response_timeout,
            watchers: Mutex::new(HashMap::new()),
            dsh_to_local: Mutex::new(HashMap::new()),
            event_taps: Mutex::new(HashMap::new()),
            pending_approvals: Mutex::new(HashMap::new()),
            pending_questions: Mutex::new(HashMap::new()),
            runtime: Mutex::new(None),
        });
        let supervisor = Self { options, shared };
        supervisor.spawn_idle_reaper();
        supervisor
    }

    fn spawn_idle_reaper(&self) {
        let shared = self.shared.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(60));
            loop {
                ticker.tick().await;
                let candidate = {
                    let guard = shared.runtime.lock().await;
                    guard.clone()
                };
                let Some(rt) = candidate else {
                    continue;
                };
                let elapsed = rt.last_used.lock().await.elapsed();
                if elapsed < IDLE_TIMEOUT {
                    continue;
                }
                let busy = store::list_running_session_ids(&shared.db)
                    .await
                    .map(|ids| !ids.is_empty())
                    .unwrap_or(false);
                // A one-off turn (a daily report) has no row in the session
                // store, so its tap is what tells the reaper it is still
                // waiting for the runtime.
                let tapped = !shared.event_taps.lock().await.is_empty();
                if busy || tapped {
                    continue;
                }
                let mut guard = shared.runtime.lock().await;
                if guard.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &rt)) {
                    guard.take();
                    drop(guard);
                    rt.terminate().await;
                }
            }
        });
    }

    pub async fn subscribe(&self, session_id: &str) -> watch::Receiver<u64> {
        let mut watchers = self.shared.watchers.lock().await;
        // A poller that went away leaves its sender behind; drop those so the
        // map cannot grow with every session that was ever watched.
        watchers.retain(|_, tx| tx.receiver_count() > 0);
        watchers
            .entry(session_id.to_string())
            .or_insert_with(|| watch::channel(0u64).0)
            .subscribe()
    }

    /// Drop every in-memory trace of a session that was deleted.
    pub async fn forget_session(&self, dsh_session_id: &str, local_session_id: &str) {
        self.shared.dsh_to_local.lock().await.remove(dsh_session_id);
        self.shared.watchers.lock().await.remove(local_session_id);
        self.shared
            .pending_approvals
            .lock()
            .await
            .retain(|_, item| item.session_id != local_session_id);
        self.shared
            .pending_questions
            .lock()
            .await
            .retain(|_, item| item.session_id != local_session_id);
    }

    pub async fn notify(&self, session_id: &str) {
        self.shared.bump_watcher(session_id).await;
    }

    pub async fn register_session(&self, dsh_session_id: &str, local_session_id: &str) {
        self.shared
            .dsh_to_local
            .lock()
            .await
            .insert(dsh_session_id.to_string(), local_session_id.to_string());
    }

    pub async fn submit_prompt(
        &self,
        cfg: &ResolvedRuntimeConfig,
        local_session_id: String,
        dsh_session_id: String,
        prompt_text: String,
        needs_resume: bool,
    ) -> Result<(), ApiError> {
        self.register_session(&dsh_session_id, &local_session_id)
            .await;
        let rt = self.open_turn(cfg).await?;
        if needs_resume {
            let already_loaded = rt
                .active_dsh_sessions
                .lock()
                .await
                .contains(&dsh_session_id);
            if !already_loaded {
                let resume_params = SessionResumeParams {
                    session_id: dsh_session_id.clone(),
                    permission_mode: Some("workspace-write".to_string()),
                };
                if let Ok(val) = serde_json::to_value(resume_params) {
                    let _ = rt.request("session/resume", val, RPC_TIMEOUT).await;
                }
            }
        }
        self.send_query(&rt, dsh_session_id, prompt_text).await
    }

    /// Make sure a DSH runtime with the configured binary, provider and model
    /// is running, and mark it as used. Every turn starts here.
    async fn open_turn(&self, cfg: &ResolvedRuntimeConfig) -> Result<Arc<RunningDsh>, ApiError> {
        let dsh_bin = cfg.dsh_bin.clone().ok_or_else(|| {
            ApiError::unavailable(
                "DSH CLI is not installed or could not be found. Install @deepseek-ai/dsh or set dshPath.",
            )
        })?;
        let rt = self
            .ensure_runtime(dsh_bin, cfg)
            .await
            .map_err(ApiError::unavailable)?;
        *rt.last_used.lock().await = Instant::now();
        Ok(rt)
    }

    /// Send one prompt to a DSH session and wait for the query to be accepted.
    async fn send_query(
        &self,
        rt: &Arc<RunningDsh>,
        dsh_session_id: String,
        prompt_text: String,
    ) -> Result<(), ApiError> {
        rt.active_dsh_sessions
            .lock()
            .await
            .insert(dsh_session_id.clone());

        let query_params = SessionQueryParams {
            session_id: dsh_session_id,
            content_blocks: vec![SdkTextBlock::new(prompt_text)],
        };
        let params_val = serde_json::to_value(query_params)
            .map_err(|err| ApiError::internal(format!("serialize query params: {err}")))?;
        rt.request("session/query", params_val, RPC_TIMEOUT)
            .await
            .map_err(ApiError::unavailable)?;
        Ok(())
    }

    /// Stop the runtime behind one session.
    ///
    /// The DSH SDK has no per-session cancel, so stopping one turn means
    /// terminating the shared runtime. That is refused while a turn of another
    /// session or a one-off turn with an event tap is in flight, and it is a
    /// no-op for a session with no turn running: there is nothing of that
    /// session in the runtime to stop, and nothing else may be disturbed.
    pub async fn stop_session(&self, local_session_id: &str) -> Result<(), ApiError> {
        let running_ids = store::list_running_session_ids(&self.shared.db).await?;
        if !running_ids.iter().any(|id| id == local_session_id) {
            return Ok(());
        }
        if running_ids.iter().any(|id| id != local_session_id) {
            return Err(ApiError::conflict(
                "Another assistant session is running; stop it before this one.",
            ));
        }
        let tapped = !self.shared.event_taps.lock().await.is_empty();
        if tapped {
            return Err(ApiError::conflict(
                "A daily report is being generated; try again when it finishes.",
            ));
        }
        let running = self.shared.runtime.lock().await.take();
        if let Some(rt) = running {
            rt.terminate().await;
        }
        self.shared.close_event_taps().await;
        self.shared.clear_pending_requests().await;
        store::set_session_status(
            &self.shared.db,
            local_session_id.to_string(),
            SessionStatus::Idle,
            None,
        )
        .await?;
        self.shared
            .record_and_notify(
                local_session_id,
                AssistantEventKind::Status,
                json!({ "status": "idle", "stopped": true }),
            )
            .await;
        Ok(())
    }

    /// Stop the shared runtime and settle every session it was driving. Safe to
    /// call more than once: a second call finds nothing left to stop.
    pub async fn shutdown(&self) {
        let running = self.shared.runtime.lock().await.take();
        if let Some(rt) = running {
            rt.terminate().await;
        }
        self.shared.close_event_taps().await;
        self.shared.settle_running_sessions(None).await;
    }

    pub async fn respond_approval(
        &self,
        local_session_id: &str,
        request_id: &str,
        outcome: ApprovalOutcome,
    ) -> Result<(), ApiError> {
        let pending = {
            let mut map = self.shared.pending_approvals.lock().await;
            let matches = map
                .get(request_id)
                .is_some_and(|item| item.session_id == local_session_id);
            if matches {
                map.remove(request_id)
            } else {
                None
            }
        };
        let Some(entry) = pending else {
            return Err(ApiError::not_found("approval request is no longer pending"));
        };
        let _ = entry.tx.send(outcome);
        self.shared
            .record_and_notify(
                local_session_id,
                AssistantEventKind::ApprovalResolved,
                json!({ "requestId": request_id, "outcome": outcome }),
            )
            .await;
        Ok(())
    }

    pub async fn respond_question(
        &self,
        local_session_id: &str,
        request_id: &str,
        result: SdkUserQuestionResult,
    ) -> Result<(), ApiError> {
        let pending = {
            let mut map = self.shared.pending_questions.lock().await;
            let matches = map
                .get(request_id)
                .is_some_and(|item| item.session_id == local_session_id);
            if matches {
                map.remove(request_id)
            } else {
                None
            }
        };
        let Some(entry) = pending else {
            return Err(ApiError::not_found("question request is no longer pending"));
        };
        let cancelled = matches!(result, SdkUserQuestionResult::Cancelled { .. });
        let _ = entry.tx.send(result);
        self.shared
            .record_and_notify(
                local_session_id,
                AssistantEventKind::QuestionResolved,
                json!({ "requestId": request_id, "cancelled": cancelled }),
            )
            .await;
        Ok(())
    }

    pub async fn pending_approvals_count(&self) -> usize {
        self.shared.pending_approvals.lock().await.len()
    }

    pub async fn is_runtime_active(&self) -> bool {
        let rt = self.shared.runtime.lock().await.clone();
        match rt {
            Some(active) => active.is_alive().await,
            None => false,
        }
    }

    async fn ensure_runtime(
        &self,
        dsh_bin: PathBuf,
        cfg: &ResolvedRuntimeConfig,
    ) -> Result<Arc<RunningDsh>, String> {
        let desired = RuntimeKey {
            dsh_bin,
            provider: cfg.provider.clone(),
            model: cfg.model.clone(),
        };
        let existing = { self.shared.runtime.lock().await.clone() };
        if let Some(rt) = existing {
            if rt.key == desired && rt.is_alive().await {
                return Ok(rt);
            }
            let busy = store::list_running_session_ids(&self.shared.db)
                .await
                .map(|ids| !ids.is_empty())
                .unwrap_or(false);
            let tapped = !self.shared.event_taps.lock().await.is_empty();
            if rt.key != desired && (busy || tapped) && rt.is_alive().await {
                return Err(
                    "Another assistant turn is currently running; stop it before switching models."
                        .to_string(),
                );
            }
            self.shared.runtime.lock().await.take();
            rt.terminate().await;
            self.shared.close_event_taps().await;
        }

        let started = spawn_and_initialize(desired, cfg, self.shared.clone()).await?;
        let mut guard = self.shared.runtime.lock().await;
        *guard = Some(started.clone());
        Ok(started)
    }
}
