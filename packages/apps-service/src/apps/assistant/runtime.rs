use crate::{
    apps::assistant::{
        config::{AssistantRuntimeOptions, ResolvedRuntimeConfig},
        protocol::{
            project_dsh_event, ApprovalOutcome, ApprovalRequestParams, ApprovalRequestResult,
            AskUserQuestionAnswer, AssistantEventKind, InitializeCapabilities, InitializeParams,
            SdkTextBlock, SdkUserQuestionCancelled, SdkUserQuestionRequest, SdkUserQuestionResult,
            SessionEventNotification, SessionQueryParams, SessionResumeParams, SessionStatus,
            SessionStatusNotification,
        },
        store,
    },
    core::{db::DbPool, error::ApiError},
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStderr, ChildStdin, Command},
    sync::{oneshot, watch, Mutex},
};
use uuid::Uuid;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const IDLE_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const MAX_STDERR_BYTES: usize = 2048;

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
        stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|err| format!("failed writing to DSH stdin: {err}"))?;
        stdin
            .flush()
            .await
            .map_err(|err| format!("failed flushing DSH stdin: {err}"))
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

    async fn terminate(&self) {
        if let Some(handle) = self.reader_task.lock().await.take() {
            handle.abort();
        }
        let mut child = self.child.lock().await;
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}

struct SharedState {
    db: DbPool,
    watchers: Mutex<HashMap<String, watch::Sender<u64>>>,
    dsh_to_local: Mutex<HashMap<String, String>>,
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
        if store::append_event(&self.db, session_id.to_string(), kind, payload)
            .await
            .is_ok()
        {
            self.bump_watcher(session_id).await;
        }
    }

    async fn resolve_local_session_id(&self, dsh_session_id: &str) -> Option<String> {
        self.dsh_to_local.lock().await.get(dsh_session_id).cloned()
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
                    json!({ "message": msg }),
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
            watchers: Mutex::new(HashMap::new()),
            dsh_to_local: Mutex::new(HashMap::new()),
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
                if busy {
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
        watchers
            .entry(session_id.to_string())
            .or_insert_with(|| watch::channel(0u64).0)
            .subscribe()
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
        let dsh_bin = cfg.dsh_bin.clone().ok_or_else(|| {
            ApiError::unavailable(
                "DSH CLI is not installed or could not be found. Install @deepseek-ai/dsh or set dshPath.",
            )
        })?;
        self.register_session(&dsh_session_id, &local_session_id)
            .await;

        let rt = self
            .ensure_runtime(dsh_bin, cfg)
            .await
            .map_err(ApiError::unavailable)?;
        *rt.last_used.lock().await = Instant::now();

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

    pub async fn stop_session(&self, local_session_id: &str) -> Result<(), ApiError> {
        let running = self.shared.runtime.lock().await.take();
        if let Some(rt) = running {
            rt.terminate().await;
        }
        self.shared.clear_pending_requests().await;
        let running_ids = store::list_running_session_ids(&self.shared.db).await?;
        for id in running_ids {
            store::set_session_status(&self.shared.db, id.clone(), SessionStatus::Idle, None)
                .await?;
            self.shared
                .record_and_notify(
                    &id,
                    AssistantEventKind::Status,
                    json!({ "status": "idle", "stopped": id == local_session_id }),
                )
                .await;
        }
        Ok(())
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
            if rt.key != desired && busy && rt.is_alive().await {
                return Err(
                    "Another assistant turn is currently running; stop it before switching models."
                        .to_string(),
                );
            }
            self.shared.runtime.lock().await.take();
            rt.terminate().await;
        }

        let started = spawn_and_initialize(desired, cfg, self.shared.clone()).await?;
        let mut guard = self.shared.runtime.lock().await;
        *guard = Some(started.clone());
        Ok(started)
    }
}

fn build_child_path(dsh_bin: &Path) -> Option<OsString> {
    let parent = dsh_bin.parent()?;
    let mut dirs = vec![parent.to_path_buf()];
    if let Some(current) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&current));
    }
    env::join_paths(dirs).ok()
}

fn spawn_stderr_drain(stderr: Option<ChildStderr>) -> Arc<Mutex<Vec<u8>>> {
    let tail = Arc::new(Mutex::new(Vec::new()));
    let dest = tail.clone();
    tokio::spawn(async move {
        let Some(mut reader) = stderr else {
            return;
        };
        let mut buf = [0u8; 512];
        while let Ok(n) = reader.read(&mut buf).await {
            if n == 0 {
                break;
            }
            let mut guard = dest.lock().await;
            guard.extend_from_slice(&buf[..n]);
            if guard.len() > MAX_STDERR_BYTES {
                let overflow = guard.len() - MAX_STDERR_BYTES;
                guard.drain(..overflow);
            }
        }
    });
    tail
}

async fn spawn_and_initialize(
    key: RuntimeKey,
    cfg: &ResolvedRuntimeConfig,
    shared: Arc<SharedState>,
) -> Result<Arc<RunningDsh>, String> {
    let mut command = Command::new(&key.dsh_bin);
    command
        .args(["--profile", "sdk", "--patch"])
        .arg(&cfg.patch_path)
        .current_dir(&cfg.workspace_dir)
        .env("DSH_HOME", &cfg.dsh_home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for var in [
        "DSH_PROFILE",
        "DSH_PROFILE_DIR",
        "DSH_SESSION_ID",
        "DSH_SHELL",
        "DSH_WEB_URL",
    ] {
        command.env_remove(var);
    }
    if let Some(path) = build_child_path(&key.dsh_bin) {
        command.env("PATH", path);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = command
        .spawn()
        .map_err(|err| format!("failed to start DSH ({}): {err}", key.dsh_bin.display()))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "DSH process missing stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "DSH process missing stdout".to_string())?;
    let stderr_tail = spawn_stderr_drain(child.stderr.take());

    let rt = Arc::new(RunningDsh {
        key: key.clone(),
        stdin: Arc::new(Mutex::new(stdin)),
        child: Mutex::new(child),
        pending_rpc: Arc::new(Mutex::new(HashMap::new())),
        next_id: AtomicU64::new(1),
        active_dsh_sessions: Mutex::new(HashSet::new()),
        last_used: Mutex::new(Instant::now()),
        _stderr_tail: stderr_tail,
        reader_task: Mutex::new(None),
    });

    let rt_weak = Arc::downgrade(&rt);
    let shared_for_reader = shared.clone();
    let reader_handle = tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(frame) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            let Some(rt_strong) = rt_weak.upgrade() else {
                break;
            };
            dispatch_frame(&rt_strong, &shared_for_reader, frame).await;
        }
        if let Some(rt_strong) = rt_weak.upgrade() {
            let mut pending = rt_strong.pending_rpc.lock().await;
            for (_, tx) in pending.drain() {
                let _ = tx.send(Err("DSH stdout closed".to_string()));
            }
            let is_current = {
                let mut guard = shared_for_reader.runtime.lock().await;
                if guard
                    .as_ref()
                    .is_some_and(|cur| Arc::ptr_eq(cur, &rt_strong))
                {
                    guard.take();
                    true
                } else {
                    false
                }
            };
            if is_current {
                let stderr = rt_strong.stderr_summary().await;
                let msg = if stderr.is_empty() {
                    "DSH runtime exited unexpectedly".to_string()
                } else {
                    format!("DSH runtime exited unexpectedly: {stderr}")
                };
                shared_for_reader.settle_running_sessions(Some(&msg)).await;
            }
        }
    });
    *rt.reader_task.lock().await = Some(reader_handle);

    let init_params = InitializeParams {
        cwd: cfg.workspace_dir.to_string_lossy().to_string(),
        approval_requests: true,
        provider: key.provider.clone(),
        model: key.model.clone(),
        capabilities: InitializeCapabilities {
            user_questions: true,
        },
    };
    let init_val = serde_json::to_value(init_params).map_err(|err| err.to_string())?;
    if let Err(err) = rt.request("initialize", init_val, HANDSHAKE_TIMEOUT).await {
        let stderr = rt.stderr_summary().await;
        rt.terminate().await;
        return Err(if stderr.is_empty() {
            format!("DSH initialize failed: {err}")
        } else {
            format!("DSH initialize failed: {err} ({stderr})")
        });
    }
    Ok(rt)
}

async fn dispatch_frame(rt: &Arc<RunningDsh>, shared: &Arc<SharedState>, frame: Value) {
    let has_id = frame.get("id").is_some_and(|v| !v.is_null());
    let method = frame
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string);

    if has_id && method.is_none() {
        handle_rpc_response(rt, &frame).await;
        return;
    }
    if let Some(method_name) = method {
        let params = frame.get("params").cloned().unwrap_or(json!({}));
        if has_id {
            let id = frame.get("id").cloned().unwrap_or(Value::Null);
            handle_server_request(rt.clone(), shared.clone(), id, method_name, params).await;
        } else {
            handle_notification(shared, &method_name, params).await;
        }
    }
}

async fn handle_rpc_response(rt: &RunningDsh, frame: &Value) {
    let Some(id) = frame.get("id").and_then(Value::as_u64) else {
        return;
    };
    let waiter = rt.pending_rpc.lock().await.remove(&id);
    let Some(tx) = waiter else {
        return;
    };
    if let Some(err) = frame.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("JSON-RPC error")
            .to_string();
        let _ = tx.send(Err(msg));
    } else {
        let _ = tx.send(Ok(frame.get("result").cloned().unwrap_or(Value::Null)));
    }
}

async fn handle_notification(shared: &SharedState, method: &str, params: Value) {
    match method {
        "session.event" => {
            let Ok(note) = serde_json::from_value::<SessionEventNotification>(params) else {
                return;
            };
            let Some(local_id) = shared.resolve_local_session_id(&note.session_id).await else {
                return;
            };
            if let Some((kind, payload)) = project_dsh_event(&note.event) {
                shared.record_and_notify(&local_id, kind, payload).await;
            }
        }
        "session.status" => {
            let Ok(note) = serde_json::from_value::<SessionStatusNotification>(params) else {
                return;
            };
            let Some(local_id) = shared.resolve_local_session_id(&note.session_id).await else {
                return;
            };
            let _ =
                store::set_session_status(&shared.db, local_id.clone(), note.status, None).await;
            shared
                .record_and_notify(
                    &local_id,
                    AssistantEventKind::Status,
                    json!({ "status": note.status.as_str() }),
                )
                .await;
        }
        "user-question.cancelled" => {
            let Ok(note) = serde_json::from_value::<SdkUserQuestionCancelled>(params) else {
                return;
            };
            let removed = shared
                .pending_questions
                .lock()
                .await
                .remove(&note.request_id);
            if let Some(entry) = removed {
                shared
                    .record_and_notify(
                        &entry.session_id,
                        AssistantEventKind::QuestionResolved,
                        json!({ "requestId": note.request_id, "cancelled": true }),
                    )
                    .await;
            }
        }
        _ => {}
    }
}

async fn handle_server_request(
    rt: Arc<RunningDsh>,
    shared: Arc<SharedState>,
    id: Value,
    method: String,
    params: Value,
) {
    match method.as_str() {
        "approval/request" => {
            let Ok(req) = serde_json::from_value::<ApprovalRequestParams>(params) else {
                let _ = rt
                    .send_json(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32602, "message": "invalid approval/request params" }
                    }))
                    .await;
                return;
            };
            let Some(local_id) = shared.resolve_local_session_id(&req.session_id).await else {
                let _ = rt
                    .send_json(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": ApprovalRequestResult { outcome: ApprovalOutcome::Rejected }
                    }))
                    .await;
                return;
            };
            let request_id = Uuid::new_v4().to_string();
            let (tx, rx) = oneshot::channel();
            shared.pending_approvals.lock().await.insert(
                request_id.clone(),
                PendingApproval {
                    session_id: local_id.clone(),
                    tx,
                },
            );
            shared
                .record_and_notify(
                    &local_id,
                    AssistantEventKind::ApprovalRequest,
                    json!({
                        "requestId": request_id,
                        "toolName": req.tool_name,
                        "callId": req.call_id,
                        "reason": req.reason,
                    }),
                )
                .await;
            tokio::spawn(async move {
                let outcome = rx.await.unwrap_or(ApprovalOutcome::Cancelled);
                let _ = rt
                    .send_json(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": ApprovalRequestResult { outcome },
                    }))
                    .await;
            });
        }
        "user-question/ask" => {
            let Ok(req) = serde_json::from_value::<SdkUserQuestionRequest>(params) else {
                let _ = rt
                    .send_json(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32602, "message": "invalid user-question/ask params" }
                    }))
                    .await;
                return;
            };
            let Some(local_id) = shared.resolve_local_session_id(&req.session_id).await else {
                let _ = rt
                    .send_json(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "cancelled": true }
                    }))
                    .await;
                return;
            };
            let request_id = req.request_id.clone();
            let (tx, rx) = oneshot::channel();
            shared.pending_questions.lock().await.insert(
                request_id.clone(),
                PendingQuestion {
                    session_id: local_id.clone(),
                    tx,
                },
            );
            shared
                .record_and_notify(
                    &local_id,
                    AssistantEventKind::QuestionRequest,
                    json!({
                        "requestId": request_id,
                        "questions": req.questions,
                    }),
                )
                .await;
            tokio::spawn(async move {
                let result = rx
                    .await
                    .unwrap_or(SdkUserQuestionResult::Cancelled { cancelled: true });
                let result_val = match result {
                    SdkUserQuestionResult::Answered(AskUserQuestionAnswer { answers }) => {
                        json!({ "answers": answers })
                    }
                    SdkUserQuestionResult::Cancelled { cancelled } => {
                        json!({ "cancelled": cancelled })
                    }
                };
                let _ = rt
                    .send_json(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": result_val,
                    }))
                    .await;
            });
        }
        _ => {
            let _ = rt
                .send_json(&json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": format!("method not found: {method}") }
                }))
                .await;
        }
    }
}
