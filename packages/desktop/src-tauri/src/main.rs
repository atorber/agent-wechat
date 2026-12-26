#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod apps_archive;
mod apps_service;
mod call_notifications;
mod calls;
mod cli_install;
mod config;
mod credentials;
mod emoji;
mod files;
mod hub;
mod i18n;
#[cfg(target_os = "macos")]
mod macos_notifications;
mod media_stream;
mod notification_sound;
mod notifications;
mod todo_reminders;
mod transport;
mod updates;
mod webhooks;
mod window_lifecycle;
#[cfg(any(windows, test))]
mod windows_notifications;

use anyhow::{bail, Context, Result};
use config::{local_wanted, Config, Connection};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ops::Deref,
    path::PathBuf,
    sync::{
        atomic::{AtomicU32, AtomicU8, Ordering},
        Arc,
    },
};
use tauri::{Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::{watch, Mutex};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

pub struct Active {
    connection: Connection,
    key: Zeroizing<String>,
    http: reqwest::Client,
    stream_cancel: CancellationToken,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalHubStatus {
    /// One of: "idle", "starting", "running", "stopped", "crashed", "failed", "official_conflict".
    pub state: &'static str,
    /// Human-readable reason for stopped / crashed / failed / official_conflict states.
    pub reason: Option<String>,
    /// True when an earlier run of this app left its hub running on the local port.
    pub leftover: bool,
    /// True when the local port appears to be held by another agent-wechat hub (e.g. `wx daemon install`).
    pub port_in_use_by_other: bool,
}

impl LocalHubStatus {
    fn idle() -> Self {
        Self {
            state: "idle",
            reason: None,
            leftover: false,
            port_in_use_by_other: false,
        }
    }
    fn starting() -> Self {
        Self {
            state: "starting",
            reason: None,
            leftover: false,
            port_in_use_by_other: false,
        }
    }
    fn running() -> Self {
        Self {
            state: "running",
            reason: None,
            leftover: false,
            port_in_use_by_other: false,
        }
    }
    fn stopped(reason: impl Into<String>) -> Self {
        Self {
            state: "stopped",
            reason: Some(reason.into()),
            leftover: false,
            port_in_use_by_other: false,
        }
    }
    fn crashed(reason: impl Into<String>) -> Self {
        Self {
            state: "crashed",
            reason: Some(reason.into()),
            leftover: false,
            port_in_use_by_other: false,
        }
    }
    fn failed(reason: impl Into<String>, leftover: bool, port_in_use_by_other: bool) -> Self {
        Self {
            state: "failed",
            reason: Some(reason.into()),
            leftover,
            port_in_use_by_other,
        }
    }
    fn official_conflict() -> Self {
        Self {
            state: "official_conflict",
            reason: Some(
                "Official WeChat is running on this device. Quit official WeChat before starting this device's hub so only one app writes to your profile."
                    .into(),
            ),
            leftover: false,
            port_in_use_by_other: false,
        }
    }
    fn local_error_message(&self) -> Option<String> {
        matches!(self.state, "crashed" | "failed" | "official_conflict")
            .then(|| self.reason.clone())
            .flatten()
    }
    pub(crate) fn unavailable_message(&self) -> String {
        match self.state {
            "starting" => "This device's hub is starting; wait a moment and try again".into(),
            "stopped" => self
                .reason
                .clone()
                .unwrap_or_else(|| "This device's hub is stopped".into()),
            "official_conflict" => self
                .reason
                .clone()
                .unwrap_or_else(|| "Official WeChat is running on this device".into()),
            "crashed" | "failed" => self
                .reason
                .clone()
                .unwrap_or_else(|| "This device's hub isn't running".into()),
            _ => "This device's hub isn't running".into(),
        }
    }
}

const STOP_NONE: u8 = 0;
const STOP_USER: u8 = 1;
const STOP_IDLE: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopMode {
    /// Explicit stop requested by the user from Settings → Troubleshoot.
    UserRequested,
    /// Unconditional stop (app quit, restart, or local settings change).
    Shutdown,
    /// Stop only if `local_wanted(&inner.config)` is still false under the lock.
    OnlyIfUnused,
}

struct RunningHub {
    generation: u64,
    pid: u32,
    connection: Connection,
    key: Zeroizing<String>,
    identity: serde_json::Value,
    stop_intent: Arc<watch::Sender<u8>>,
    exited: watch::Receiver<bool>,
}

/// Waits for a shutting-down hub to exit, or wakes immediately if the stop is
/// called off (for example when `send_shutdown` fails while the hub stays alive).
/// A closed channel also means the stopping hub has already been cleared.
async fn wait_for_stop_to_settle(
    exited: &mut watch::Receiver<bool>,
    stop_intent: &mut watch::Receiver<u8>,
) -> Result<()> {
    tokio::time::timeout(std::time::Duration::from_secs(35), async {
        tokio::select! {
            _ = exited.wait_for(|done| *done) => {}
            _ = stop_intent.wait_for(|&intent| intent == STOP_NONE) => {}
        }
    })
    .await
    .context("The hub is still stopping; wait before trying again")?;
    Ok(())
}

struct StartingHub {
    generation: u64,
    cancel: CancellationToken,
    done: watch::Receiver<bool>,
}

pub struct Inner {
    config: Config,
    hub: Option<RunningHub>,
    starting: Option<StartingHub>,
    active: Option<Arc<Active>>,
    local_status: LocalHubStatus,
    hub_generation: u64,
}

#[derive(Clone)]
pub struct Desktop(Arc<DesktopState>);

pub struct DesktopState {
    app: Option<tauri::AppHandle>,
    /// Short-lived state lock. Never held across hub startup/shutdown or network I/O.
    inner: Mutex<Inner>,
    config_file: PathBuf,
    data: PathBuf,
    binaries: PathBuf,
    uploads: Mutex<HashMap<String, transport::Upload>>,
    requests: Arc<Mutex<HashMap<String, transport::Control>>>,
    quit: AtomicU8,
    /// Process ID of this device's hub while it runs or starts, else 0. It is
    /// read without the `inner` lock when the app ends.
    hub_pid: AtomicU32,
    notifications: notifications::Notifications,
    webhooks: webhooks::Webhooks,
    calls: calls::CallManager,
    updates: updates::Updates,
    media_stream: media_stream::MediaStreamState,
    apps_service: apps_service::AppsServiceManager,
}

impl Deref for Desktop {
    type Target = DesktopState;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
/// How long an ending app waits for its hub to stop.
#[cfg(unix)]
const EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
fn stderr_indicates_profile_conflict(stderr_tail: &str) -> bool {
    let lower = stderr_tail.to_ascii_lowercase();
    [
        "database is locked",
        "sqlite_busy",
        "profile lock",
        "official wechat",
        "another writer",
        "takeover",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}
fn classify_unexpected_exit(
    status: Option<std::process::ExitStatus>,
    stderr_tail: &str,
    official_running: bool,
) -> LocalHubStatus {
    let clean = hub::is_clean_exit(status);
    if official_running && (clean || stderr_indicates_profile_conflict(stderr_tail)) {
        return LocalHubStatus::official_conflict();
    }
    if clean {
        return LocalHubStatus::stopped(
            "This device's hub was stopped and will not restart automatically.",
        );
    }
    LocalHubStatus::crashed(hub::format_exit_reason(status, stderr_tail))
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    id: String,
    endpoint: String,
    local: bool,
    status: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_stream_base_url: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    connections: Vec<Connection>,
    active: Option<String>,
    local_port: u16,
    network_port: u16,
    network_enabled: bool,
    network_addresses: Vec<String>,
    certificate: Option<String>,
    cli_path: String,
    notifications_enabled: bool,
    notification_sound_enabled: bool,
    notification_status: String,
    webhook_enabled: bool,
    webhook_url: Option<String>,
    webhook_status: String,
    keep_local_hub_running: bool,
    local_hub_error: Option<String>,
    leftover_hub: bool,
    local_hub_status: LocalHubStatus,
}
impl Desktop {
    fn new(
        app: Option<tauri::AppHandle>,
        config: Config,
        config_file: PathBuf,
        data: PathBuf,
        binaries: PathBuf,
    ) -> Self {
        let notifications = notifications::Notifications::from_config(&config);
        let apps_data = data.parent().unwrap_or(&data).join("apps");
        let apps_service = apps_service::AppsServiceManager::new(
            apps_data,
            binaries.clone(),
            config.installation_id.clone(),
        );
        Self(Arc::new(DesktopState {
            app,
            inner: Mutex::new(Inner {
                config,
                hub: None,
                starting: None,
                active: None,
                local_status: LocalHubStatus::idle(),
                hub_generation: 0,
            }),
            config_file,
            data,
            binaries,
            uploads: Mutex::new(HashMap::new()),
            requests: Arc::new(Mutex::new(HashMap::new())),
            quit: AtomicU8::new(0),
            hub_pid: AtomicU32::new(0),
            notifications,
            webhooks: webhooks::Webhooks::default(),
            calls: calls::CallManager::default(),
            updates: updates::Updates::default(),
            media_stream: media_stream::MediaStreamState::new(),
            apps_service,
        }))
    }
    fn clear_hub_pid(&self, expected: u32) {
        if expected != 0 {
            let _ = self
                .hub_pid
                .compare_exchange(expected, 0, Ordering::AcqRel, Ordering::Acquire);
        }
    }
    fn emit_hub_status(&self, status: &LocalHubStatus) {
        if let Some(app) = &self.app {
            let _ = app.emit("desktop-hub-status", status);
        }
    }
    pub(crate) fn check_local_hub_running(&self, inner: &Inner) -> std::result::Result<(), String> {
        if inner.hub.is_some() && inner.local_status.state == "running" {
            Ok(())
        } else {
            Err(inner.local_status.unavailable_message())
        }
    }
    pub(crate) async fn local_hub_ready_for_retry(&self) -> std::result::Result<(), String> {
        if self.quit.load(Ordering::Acquire) != 0 {
            return Err("The desktop app is shutting down".into());
        }
        let inner = self.inner.lock().await;
        if inner
            .active
            .as_ref()
            .is_none_or(|active| !active.connection.local)
        {
            return Err("Reconnect to the selected hub".into());
        }
        self.check_local_hub_running(&inner)
    }
    async fn handle_local_hub_exit(
        &self,
        generation: u64,
        pid: u32,
        exit_status: std::io::Result<std::process::ExitStatus>,
        stderr_tail: String,
        stop_intent: Arc<watch::Sender<u8>>,
    ) {
        let intent_status = {
            let mut inner = self.inner.lock().await;
            if inner
                .hub
                .as_ref()
                .is_none_or(|hub| hub.generation != generation)
            {
                return;
            }
            inner.hub = None;
            self.clear_hub_pid(pid);
            if self.quit.load(Ordering::Acquire) != 0 {
                return;
            }
            let intent = *stop_intent.borrow();
            if intent != STOP_NONE {
                let next_status = if intent == STOP_USER {
                    LocalHubStatus::stopped(
                        "This device's hub was stopped and will not restart automatically.",
                    )
                } else {
                    LocalHubStatus::idle()
                };
                if inner.starting.is_none()
                    && inner.hub_generation == generation
                    && inner.local_status != next_status
                {
                    inner.local_status = next_status.clone();
                    Some(Some(next_status))
                } else {
                    Some(None)
                }
            } else {
                None
            }
        };
        if let Some(maybe_status) = intent_status {
            if let Some(status) = maybe_status {
                self.emit_hub_status(&status);
            }
            return;
        }
        let official = tokio::task::spawn_blocking(hub::official_wechat_running)
            .await
            .unwrap_or(false);
        let next_status = classify_unexpected_exit(exit_status.ok(), &stderr_tail, official);
        let emitted = {
            let mut inner = self.inner.lock().await;
            if inner.hub.is_none() && inner.starting.is_none() && inner.hub_generation == generation
            {
                inner.local_status = next_status.clone();
                true
            } else {
                false
            }
        };
        if emitted {
            self.emit_hub_status(&next_status);
        }
    }
    /// Starts this device's hub without holding `inner` across startup I/O, so
    /// Settings, hub switching, and Quit stay responsive during slow starts.
    #[expect(clippy::too_many_lines)]
    async fn start_local_unlocked(
        &self,
        key: Zeroizing<String>,
        check_leftover: bool,
    ) -> Result<serde_json::Value> {
        let (generation, config, cancel, done_tx) = loop {
            let mut inner = self.inner.lock().await;
            if self.quit.load(Ordering::Acquire) != 0 {
                bail!("The desktop app is shutting down");
            }
            if let Some(hub) = &inner.hub {
                if *hub.stop_intent.borrow() != STOP_NONE {
                    let mut exited = hub.exited.clone();
                    let mut stop_intent_rx = hub.stop_intent.subscribe();
                    drop(inner);
                    wait_for_stop_to_settle(&mut exited, &mut stop_intent_rx).await?;
                    continue;
                }
                return Ok(hub.identity.clone());
            }
            if let Some(starting) = &inner.starting {
                let was_cancelled = starting.cancel.is_cancelled();
                let mut done = starting.done.clone();
                drop(inner);
                let _ = done.wait_for(|finished| *finished).await;
                if was_cancelled {
                    // Previous start was being cancelled; wait for its teardown, then start fresh.
                    continue;
                }
                let inner = self.inner.lock().await;
                if let Some(hub) = &inner.hub {
                    if *hub.stop_intent.borrow() != STOP_NONE {
                        let mut exited = hub.exited.clone();
                        let mut stop_intent_rx = hub.stop_intent.subscribe();
                        drop(inner);
                        wait_for_stop_to_settle(&mut exited, &mut stop_intent_rx).await?;
                        continue;
                    }
                    return Ok(hub.identity.clone());
                }
                bail!("{}", inner.local_status.unavailable_message());
            }
            inner.hub_generation += 1;
            let generation = inner.hub_generation;
            let cancel = CancellationToken::new();
            let (done_tx, done_rx) = watch::channel(false);
            inner.starting = Some(StartingHub {
                generation,
                cancel: cancel.clone(),
                done: done_rx,
            });
            inner.local_status = LocalHubStatus::starting();
            let config = inner.config.clone();
            let status = inner.local_status.clone();
            drop(inner);
            self.emit_hub_status(&status);
            break (generation, config, cancel, done_tx);
        };

        let start_result = tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            result = hub::start(
                &config,
                &self.data,
                &self.binaries,
                Zeroizing::new(key.to_string()),
                &self.hub_pid,
            ) => Some(result),
        };

        match start_result {
            Some(Ok(owned)) => {
                let child_pid = owned.child.id().unwrap_or(0);
                let install = {
                    let mut inner = self.inner.lock().await;
                    if self.quit.load(Ordering::Acquire) != 0
                        || cancel.is_cancelled()
                        || inner.hub_generation != generation
                    {
                        // Keep `inner.starting` populated until `owned` finishes stopping so
                        // a concurrent Start waits for teardown and never collides on port/PID.
                        Err(owned)
                    } else {
                        let (stop_intent_tx, _) = watch::channel(STOP_NONE);
                        let stop_intent = Arc::new(stop_intent_tx);
                        let (exited_tx, exited_rx) = watch::channel(false);
                        let identity = owned.identity.clone();
                        let child = owned.child;
                        let stderr_tail = owned.stderr_tail;
                        inner.hub = Some(RunningHub {
                            generation,
                            pid: child_pid,
                            connection: owned.connection,
                            key: owned.key,
                            identity: identity.clone(),
                            stop_intent: stop_intent.clone(),
                            exited: exited_rx,
                        });
                        inner.starting = None;
                        inner.local_status = LocalHubStatus::running();
                        let status = inner.local_status.clone();
                        Ok((identity, status, child, stderr_tail, stop_intent, exited_tx))
                    }
                };
                match install {
                    Ok((identity, status, child, stderr_tail, stop_intent, exited_tx)) => {
                        self.emit_hub_status(&status);
                        let desktop = self.clone();
                        tokio::spawn(async move {
                            let mut child = child;
                            let exit_status = child.wait().await;
                            // Clear the shutdown PID immediately once the child is reaped so
                            // stop_hub_now() can never signal a reused PID while stderr drains.
                            desktop.clear_hub_pid(child_pid);
                            let tail = tokio::time::timeout(
                                std::time::Duration::from_millis(500),
                                stderr_tail,
                            )
                            .await
                            .ok()
                            .and_then(|res| res.ok())
                            .unwrap_or_default();
                            desktop
                                .handle_local_hub_exit(
                                    generation,
                                    child_pid,
                                    exit_status,
                                    tail,
                                    stop_intent,
                                )
                                .await;
                            let _ = exited_tx.send_replace(true);
                        });
                        let _ = done_tx.send_replace(true);
                        Ok(identity)
                    }
                    Err(mut owned) => {
                        let _ = hub::stop(&mut owned).await;
                        self.clear_hub_pid(child_pid);
                        let emitted = {
                            let mut inner = self.inner.lock().await;
                            if inner
                                .starting
                                .as_ref()
                                .is_some_and(|s| s.generation == generation)
                            {
                                inner.starting = None;
                            }
                            if inner.hub_generation == generation
                                && inner.local_status.state == "starting"
                            {
                                inner.local_status = LocalHubStatus::idle();
                                Some(inner.local_status.clone())
                            } else {
                                None
                            }
                        };
                        if let Some(status) = emitted {
                            self.emit_hub_status(&status);
                        }
                        let _ = done_tx.send_replace(true);
                        if self.quit.load(Ordering::Acquire) != 0 {
                            bail!("The desktop app is shutting down");
                        }
                        bail!("Local hub startup was cancelled");
                    }
                }
            }
            Some(Err(error)) => {
                if cancel.is_cancelled() || self.quit.load(Ordering::Acquire) != 0 {
                    let emitted = {
                        let mut inner = self.inner.lock().await;
                        if inner
                            .starting
                            .as_ref()
                            .is_some_and(|s| s.generation == generation)
                        {
                            inner.starting = None;
                        }
                        if inner.hub_generation == generation
                            && inner.local_status.state == "starting"
                        {
                            inner.local_status = LocalHubStatus::idle();
                            Some(inner.local_status.clone())
                        } else {
                            None
                        }
                    };
                    if let Some(status) = emitted {
                        self.emit_hub_status(&status);
                    }
                    let _ = done_tx.send_replace(true);
                    if self.quit.load(Ordering::Acquire) != 0 {
                        bail!("The desktop app is shutting down");
                    }
                    bail!("Local hub startup was cancelled");
                }
                let port_busy = hub::is_local_port_unavailable(&error);
                let other_native_hub = port_busy && hub::other_native_hub_on_port(&config).await;
                let leftover = check_leftover
                    && other_native_hub
                    && hub::leftover(&config, &self.data, &key).await.is_some();
                let port_in_use_by_other = other_native_hub && !leftover;
                let error = if leftover {
                    anyhow::anyhow!(
                        "An earlier AgentWechat session left its hub running on port {}",
                        config.local_port
                    )
                } else if port_in_use_by_other {
                    anyhow::anyhow!(
                        "Port {} is already in use by another local service (such as another agent-wechat hub from wx daemon install). Change this device's port in Settings, or connect to that hub instead.",
                        config.local_port
                    )
                } else {
                    error
                };
                let failed_status =
                    LocalHubStatus::failed(error.to_string(), leftover, port_in_use_by_other);
                let emitted = {
                    let mut inner = self.inner.lock().await;
                    if inner
                        .starting
                        .as_ref()
                        .is_some_and(|s| s.generation == generation)
                    {
                        inner.starting = None;
                    }
                    if !cancel.is_cancelled()
                        && self.quit.load(Ordering::Acquire) == 0
                        && inner.hub_generation == generation
                    {
                        inner.local_status = failed_status.clone();
                        true
                    } else {
                        false
                    }
                };
                if emitted {
                    self.emit_hub_status(&failed_status);
                }
                let _ = done_tx.send_replace(true);
                Err(error)
            }
            None => {
                let emitted = {
                    let mut inner = self.inner.lock().await;
                    if inner
                        .starting
                        .as_ref()
                        .is_some_and(|s| s.generation == generation)
                    {
                        inner.starting = None;
                    }
                    if inner.hub_generation == generation && inner.local_status.state == "starting"
                    {
                        inner.local_status = LocalHubStatus::idle();
                        Some(inner.local_status.clone())
                    } else {
                        None
                    }
                };
                if let Some(status) = emitted {
                    self.emit_hub_status(&status);
                }
                let _ = done_tx.send_replace(true);
                if self.quit.load(Ordering::Acquire) != 0 {
                    bail!("The desktop app is shutting down");
                }
                bail!("Local hub startup was cancelled");
            }
        }
    }
    /// Starts this device's hub if the user keeps it running while another hub
    /// is selected. Selecting "This device" starts it through `activate`.
    async fn resume_local(&self) -> Result<()> {
        self.resume_local_with_key(None).await
    }
    async fn resume_local_with_key(&self, key_override: Option<Zeroizing<String>>) -> Result<()> {
        let installation_id = {
            let inner = self.inner.lock().await;
            if !local_wanted(&inner.config) {
                return Ok(());
            }
            inner.config.installation_id.clone()
        };
        // Read the keyring outside the state lock: it can block on an OS prompt,
        // which must not pause every other desktop operation.
        let key = match key_override {
            Some(key) => key,
            None => match credentials::read(&installation_id, "local").and_then(|value| {
                value.context(
                    "The local hub access key is missing; restore it before starting this hub",
                )
            }) {
                Ok(key) => key,
                Err(error) => {
                    let failed = LocalHubStatus::failed(error.to_string(), false, false);
                    let mut inner = self.inner.lock().await;
                    inner.local_status = failed.clone();
                    drop(inner);
                    self.emit_hub_status(&failed);
                    return Err(error);
                }
            },
        };
        self.start_local_unlocked(key, true).await?;
        Ok(())
    }
    /// Cancels any in-flight startup and stops this device's hub if running,
    /// without holding `inner` across shutdown I/O.
    async fn stop_local_unlocked(&self, mode: StopMode) -> Result<()> {
        let mark_user_stopped = mode == StopMode::UserRequested;
        let in_flight = {
            let mut inner = self.inner.lock().await;
            if mode == StopMode::OnlyIfUnused && local_wanted(&inner.config) {
                return Ok(());
            }
            if let Some(starting) = inner.starting.as_ref() {
                starting.cancel.cancel();
                let done = starting.done.clone();
                if mark_user_stopped {
                    inner.local_status = LocalHubStatus::stopped(
                        "This device's hub was stopped and will not restart automatically.",
                    );
                } else {
                    inner.local_status = LocalHubStatus::idle();
                }
                let status = inner.local_status.clone();
                Some((done, status))
            } else {
                None
            }
        };
        if let Some((mut done, status)) = in_flight {
            self.emit_hub_status(&status);
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                done.wait_for(|finished| *finished),
            )
            .await;
        }

        let desired_intent = if mark_user_stopped {
            STOP_USER
        } else {
            STOP_IDLE
        };
        let target = {
            let mut inner = self.inner.lock().await;
            if mode == StopMode::OnlyIfUnused && local_wanted(&inner.config) {
                return Ok(());
            }
            if let Some(hub) = inner.hub.as_ref() {
                let _ = hub.stop_intent.send_replace(desired_intent);
                Some((
                    hub.generation,
                    hub.pid,
                    hub.connection.clone(),
                    hub.key.clone(),
                    hub.identity.clone(),
                    hub.stop_intent.clone(),
                    hub.exited.clone(),
                ))
            } else {
                if mark_user_stopped {
                    let next_status = LocalHubStatus::stopped(
                        "This device's hub was stopped and will not restart automatically.",
                    );
                    if inner.local_status != next_status {
                        inner.local_status = next_status.clone();
                        drop(inner);
                        self.emit_hub_status(&next_status);
                    }
                }
                None
            }
        };
        let Some((generation, pid, connection, key, identity, stop_intent, mut exited)) = target
        else {
            return Ok(());
        };
        if !*exited.borrow() {
            let shutdown = hub::send_shutdown(&connection, key.as_str(), &identity).await;
            if let Err(error) = shutdown {
                if !*exited.borrow() {
                    let _ = stop_intent.send_replace(STOP_NONE);
                    return Err(error);
                }
            }
            tokio::time::timeout(
                std::time::Duration::from_secs(35),
                exited.wait_for(|done| *done),
            )
            .await
            .context("The hub is still stopping; wait before trying again")??;
        }
        let emitted = {
            let mut inner = self.inner.lock().await;
            if inner
                .hub
                .as_ref()
                .is_some_and(|h| h.generation == generation)
            {
                inner.hub = None;
                self.clear_hub_pid(pid);
            }
            if inner.hub.is_none() && inner.starting.is_none() && inner.hub_generation == generation
            {
                let next_status = if mark_user_stopped {
                    LocalHubStatus::stopped(
                        "This device's hub was stopped and will not restart automatically.",
                    )
                } else {
                    LocalHubStatus::idle()
                };
                if inner.local_status != next_status {
                    inner.local_status = next_status.clone();
                    Some(next_status)
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some(status) = emitted {
            self.emit_hub_status(&status);
        }
        Ok(())
    }
    /// Stops this device's hub once nothing needs it, such as after switching
    /// to another hub. A hub that refuses to stop stays owned and stops at Quit.
    async fn stop_unused_local(&self) {
        {
            let inner = self.inner.lock().await;
            if (inner.hub.is_none() && inner.starting.is_none()) || local_wanted(&inner.config) {
                return;
            }
        }
        for control in self.requests.lock().await.values() {
            control.cancel.cancel();
        }
        let _ = self.stop_local_unlocked(StopMode::OnlyIfUnused).await;
    }
    /// Signals this device's hub to stop and waits briefly, for an app the
    /// system is ending without asking first (on macOS: Quit from the Dock,
    /// logging out or shutting down). The hub also stops by itself once the app
    /// is gone; this only starts that sooner, so a quick relaunch finds the
    /// local port free. It never blocks longer than [`EXIT_WAIT`].
    fn stop_hub_now(&self) {
        let pid = self.hub_pid.swap(0, Ordering::AcqRel);
        if pid == 0 {
            return;
        }
        #[cfg(unix)]
        {
            // The process is this app's unreaped child, so its ID is not reused.
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
            tauri::async_runtime::block_on(async {
                let exited = self
                    .inner
                    .lock()
                    .await
                    .hub
                    .as_ref()
                    .map(|h| h.exited.clone());
                if let Some(mut exited) = exited {
                    let _ = tokio::time::timeout(EXIT_WAIT, exited.wait_for(|done| *done)).await;
                }
            });
        }
    }
    async fn bootstrap(&self) -> Result<Option<Session>> {
        self.bootstrap_with_local_key(None).await
    }
    async fn bootstrap_with_local_key(
        &self,
        local_key_override: Option<Zeroizing<String>>,
    ) -> Result<Option<Session>> {
        let id = self.inner.lock().await.config.active.clone();
        if id.as_deref() != Some("local") {
            // A kept-running local hub must not stop the selected hub from
            // opening. `resume_local` / `start_local_unlocked` already record
            // its status (including `stopped` if the user cancelled or stopped it).
            let _ = self.resume_local_with_key(local_key_override).await;
        }
        match id {
            Some(id) => self.activate(&id).await.map(Some),
            None => Ok(None),
        }
    }
    async fn activate(&self, id: &str) -> Result<Session> {
        let (mut connection, installation_id) = {
            let inner = self.inner.lock().await;
            let connection = inner
                .config
                .connections
                .iter()
                .find(|connection| connection.id == id)
                .context("Saved hub was not found")?
                .clone();
            let connection = if connection.local {
                hub::local_connection(&inner.config)
            } else {
                connection
            };
            (connection, inner.config.installation_id.clone())
        };
        // Read the keyring outside the state lock: it can block on an OS prompt,
        // which must not pause every other desktop operation.
        let key = credentials::read(&installation_id, id)?
            .context("The saved access key is missing; reconnect to this hub")?;
        let identity = if connection.local {
            self.start_local_unlocked(Zeroizing::new(key.to_string()), true)
                .await?
        } else {
            hub::identity(&connection, &key).await?
        };
        connection.server_id = Some(
            identity["serverId"]
                .as_str()
                .context("Missing hub identity")?
                .into(),
        );
        let active = Arc::new(Active {
            http: hub::http(&connection)?,
            connection: connection.clone(),
            key,
            stream_cancel: self.media_stream.child_token(),
        });
        let session = Session {
            id: connection.id.clone(),
            endpoint: connection.endpoint.clone(),
            local: connection.local,
            status: Some(identity),
            media_stream_base_url: self.media_stream.base_url(),
        };
        let local = connection.local;
        let switching_hub = {
            let mut inner = self.inner.lock().await;
            let switching_hub = inner
                .active
                .as_ref()
                .is_some_and(|prior| prior.connection.id != id);
            inner.config.connections.retain(|value| value.id != id);
            inner.config.connections.push(connection);
            inner.config.active = Some(id.into());
            inner.config.save(&self.config_file)?;
            media_stream::MediaStreamState::replace_active(&mut inner.active, Some(active));
            switching_hub
        };
        if switching_hub {
            self.calls.shutdown_all().await;
        }
        if !local {
            self.stop_unused_local().await;
        }
        Ok(session)
    }
    async fn cancel_hub_work(&self) {
        self.calls.shutdown_all().await;
        self.media_stream
            .reset_active_streams(&mut self.inner.lock().await.active);
        for control in self.requests.lock().await.values() {
            control.cancel.cancel();
        }
    }
    async fn stop_hub(&self) -> Result<()> {
        self.cancel_hub_work().await;
        self.stop_local_unlocked(StopMode::Shutdown).await
    }
    async fn stop(&self) -> Result<()> {
        self.stop_hub().await?;
        self.apps_service.stop_local().await;
        media_stream::MediaStreamState::replace_active(&mut self.inner.lock().await.active, None);
        self.media_stream.shutdown();
        self.notifications.cancel.cancel();
        Ok(())
    }
    /// Applies a change to a copy of the settings and saves it. The disk sync
    /// runs outside `inner`, so a slow write cannot stall every desktop
    /// command. If another command changed the settings in the meantime, the
    /// change is applied again to the newer values.
    async fn change_config(&self, mut change: impl FnMut(&mut Config) -> Result<()>) -> Result<()> {
        loop {
            let (mut next, unchanged) = {
                let inner = self.inner.lock().await;
                (inner.config.clone(), serde_json::to_vec(&inner.config)?)
            };
            change(&mut next)?;
            next.save(&self.config_file)?;
            let mut inner = self.inner.lock().await;
            if serde_json::to_vec(&inner.config)? == unchanged {
                inner.config = next;
                return Ok(());
            }
        }
    }
}
#[tauri::command]
async fn desktop_bootstrap(state: State<'_, Desktop>) -> Result<Option<Session>, String> {
    state.reset_transfers().await;
    state.bootstrap().await.map_err(|error| error.to_string())
}
#[tauri::command]
async fn desktop_local(state: State<'_, Desktop>) -> Result<Session, String> {
    let result = async {
        let installation_id = {
            let inner = state.inner.lock().await;
            if inner.config.connections.iter().any(|value| value.local) {
                None
            } else {
                Some(inner.config.installation_id.clone())
            }
        };
        if let Some(installation_id) = installation_id {
            // Never replace a missing key for an existing hub or create a second identity.
            if state.data.exists() && std::fs::read_dir(&state.data)?.next().is_some() { bail!("This hub already has data but no saved connection; restore its access key before continuing"); }
            let key = match credentials::read(&installation_id, "local")? { Some(key) => key, None => {
                let key = hub::fresh_key(); credentials::write(&installation_id, "local", &key)?; key
            } };
            drop(key);
            let mut inner = state.inner.lock().await;
            if !inner.config.connections.iter().any(|value| value.local) {
                let connection = hub::local_connection(&inner.config);
                inner.config.connections.push(connection);
                inner.config.save(&state.config_file)?;
            }
        }
        state.activate("local").await
    }.await;
    result.map_err(|error: anyhow::Error| error.to_string())
}
#[tauri::command]
async fn desktop_remote(
    state: State<'_, Desktop>,
    name: String,
    endpoint: String,
    key: String,
    certificate: Option<String>,
) -> Result<Session, String> {
    let key = Zeroizing::new(key);
    let result = async {
        config::token(&key)?;
        let url = config::endpoint(&endpoint)?;
        if name.trim().is_empty() || name.len() > 128 {
            bail!("Enter a hub name of at most 128 bytes");
        }
        if certificate
            .as_ref()
            .is_some_and(|value| value.len() > 64 * 1024)
        {
            bail!("Certificate is too large");
        }
        let mut connection = Connection {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.trim().into(),
            endpoint: url.origin().ascii_serialization(),
            local: false,
            server_id: None,
            certificate,
        };
        let identity = hub::identity(&connection, &key).await?;
        connection.server_id = identity["serverId"].as_str().map(str::to_owned);
        let installation_id = {
            let inner = state.inner.lock().await;
            if inner.config.connections.len() >= 32 {
                bail!("Remove a saved hub before adding another");
            }
            inner.config.installation_id.clone()
        };
        let id = connection.id.clone();
        // Write the keyring outside the state lock: it can block on an OS prompt,
        // which must not pause every other desktop operation.
        credentials::write(&installation_id, &id, &key)?;
        {
            let mut inner = state.inner.lock().await;
            if inner.config.connections.len() >= 32 {
                bail!("Remove a saved hub before adding another");
            }
            inner.config.connections.push(connection);
            inner.config.save(&state.config_file)?;
        }
        state.activate(&id).await
    }
    .await;
    result.map_err(|error: anyhow::Error| error.to_string())
}
#[tauri::command]
async fn desktop_select(state: State<'_, Desktop>, id: String) -> Result<Session, String> {
    state.activate(&id).await.map_err(|error| error.to_string())
}
#[tauri::command]
async fn desktop_settings(state: State<'_, Desktop>) -> Result<Settings, String> {
    let (config, local_status) = {
        let inner = state.inner.lock().await;
        (inner.config.clone(), inner.local_status.clone())
    };
    let certificate = std::fs::read_to_string(state.data.join("network/certificate.pem")).ok();
    let addresses = if config.network_enabled {
        wechat_platform::local_ipv4_addresses()
            .unwrap_or_default()
            .iter()
            .map(|ip| format!("https://{ip}:{}", config.network_port))
            .collect()
    } else {
        Vec::new()
    };
    Ok(Settings {
        connections: config.connections,
        active: config.active,
        local_port: config.local_port,
        network_port: config.network_port,
        network_enabled: config.network_enabled,
        network_addresses: addresses,
        certificate,
        cli_path: hub::executable(&state.binaries, "wx")
            .map_err(|error| error.to_string())?
            .display()
            .to_string(),
        notifications_enabled: config.notifications_enabled,
        notification_sound_enabled: config.notification_sound_enabled,
        notification_status: notifications::status(&state).await,
        webhook_enabled: config.webhook_enabled,
        webhook_url: config.webhook_url,
        webhook_status: webhooks::status(&state).await,
        keep_local_hub_running: config.keep_local_hub_running,
        local_hub_error: local_status.local_error_message(),
        leftover_hub: local_status.leftover,
        local_hub_status: local_status,
    })
}
/// Explicitly starts or restarts this device's hub from Settings → Troubleshoot.
/// Returns the refreshed session when "This device" is selected.
#[tauri::command]
async fn desktop_restart_local(state: State<'_, Desktop>) -> Result<Option<Session>, String> {
    let result = async {
        let active_is_local = {
            let inner = state.inner.lock().await;
            if !inner.config.connections.iter().any(|c| c.local) {
                bail!("This device's hub is not configured yet");
            }
            inner.config.active.as_deref() == Some("local")
        };
        if active_is_local {
            state.cancel_hub_work().await;
        }
        state.stop_local_unlocked(StopMode::Shutdown).await?;
        if active_is_local {
            return state.activate("local").await.map(Some);
        }
        let installation_id = {
            let inner = state.inner.lock().await;
            inner.config.installation_id.clone()
        };
        // Read the keyring outside the state lock: it can block on an OS prompt,
        // which must not pause every other desktop operation.
        let key = credentials::read(&installation_id, "local")?
            .context("The local hub access key is missing; restore it before starting this hub")?;
        state.start_local_unlocked(key, true).await?;
        Ok(None)
    }
    .await;
    result.map_err(|error: anyhow::Error| error.to_string())
}
/// Explicitly stops this device's hub from Settings → Troubleshoot without
/// switching hubs or deleting profiles. It will stay stopped until started again.
#[tauri::command]
async fn desktop_stop_local(state: State<'_, Desktop>) -> Result<(), String> {
    let result = async {
        let active_is_local = state
            .inner
            .lock()
            .await
            .active
            .as_ref()
            .is_some_and(|active| active.connection.local);
        if active_is_local {
            state.cancel_hub_work().await;
        }
        state.stop_local_unlocked(StopMode::UserRequested).await
    }
    .await;
    result.map_err(|error: anyhow::Error| error.to_string())
}
/// Cancels an in-flight startup of this device's hub.
#[tauri::command]
async fn desktop_cancel_local_start(state: State<'_, Desktop>) -> Result<(), String> {
    let in_flight = {
        let mut inner = state.inner.lock().await;
        if let Some(starting) = inner.starting.as_ref() {
            starting.cancel.cancel();
            let done = starting.done.clone();
            inner.local_status = LocalHubStatus::stopped(
                "Local hub startup was cancelled. Start it again when you are ready.",
            );
            Some((done, inner.local_status.clone()))
        } else {
            None
        }
    };
    if let Some((mut done, status)) = in_flight {
        state.emit_hub_status(&status);
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            done.wait_for(|finished| *finished),
        )
        .await;
    }
    Ok(())
}
/// Keeps this device's hub running while another hub is selected, or lets it
/// stop then. The hub stops when the app quits either way.
#[tauri::command]
async fn desktop_keep_local_hub(state: State<'_, Desktop>, enabled: bool) -> Result<(), String> {
    let result = async {
        {
            let mut inner = state.inner.lock().await;
            let mut next = inner.config.clone();
            next.keep_local_hub_running = enabled;
            next.save(&state.config_file)?;
            inner.config = next;
        }
        if enabled {
            state.resume_local().await
        } else {
            state.stop_unused_local().await;
            Ok(())
        }
    }
    .await;
    result.map_err(|error: anyhow::Error| error.to_string())
}
/// Stops a hub that an earlier run of this app left on the local port, after
/// checking it uses this app's data folder and key, then starts this device's
/// hub if it should run. Returns the session when "This device" is selected.
#[tauri::command]
async fn desktop_stop_leftover_hub(state: State<'_, Desktop>) -> Result<Option<Session>, String> {
    let result = async {
        let config = state.inner.lock().await.config.clone();
        let key = credentials::read(&config.installation_id, "local")?
            .context("The local hub access key is missing; restore it before starting this hub")?;
        hub::stop_leftover(&config, &state.data, &key).await?;
        {
            let mut inner = state.inner.lock().await;
            inner.local_status = LocalHubStatus::idle();
        }
        state.emit_hub_status(&LocalHubStatus::idle());
        if config.active.as_deref() == Some("local") {
            return state.activate("local").await.map(Some);
        }
        state.resume_local().await?;
        Ok(None)
    }
    .await;
    result.map_err(|error: anyhow::Error| error.to_string())
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocalSettings {
    local_port: u16,
    network_port: u16,
    network_enabled: bool,
}
#[tauri::command]
async fn desktop_save_local(
    state: State<'_, Desktop>,
    settings: LocalSettings,
) -> Result<Option<Session>, String> {
    let result = async {
        let (previous, next) = {
            let mut inner = state.inner.lock().await;
            let previous = inner.config.clone();
            let mut next = previous.clone();
            next.local_port = settings.local_port;
            next.network_port = settings.network_port;
            next.network_enabled = settings.network_enabled;
            next.validate()?;
            if !next.connections.iter().any(|connection| connection.local) {
                next.save(&state.config_file)?;
                inner.config = next;
                return Ok(None);
            }
            (previous, next)
        };
        if next.network_enabled {
            hub::tls_files(&state.data)?;
        }
        state.cancel_hub_work().await;
        state.stop_local_unlocked(StopMode::Shutdown).await?;
        {
            let mut inner = state.inner.lock().await;
            media_stream::MediaStreamState::replace_active(&mut inner.active, None);
            inner.config = next;
        }
        match state.activate("local").await {
            Ok(session) => Ok(Some(session)),
            Err(error) => {
                let previous_active = {
                    let mut inner = state.inner.lock().await;
                    inner.config = previous;
                    inner.config.save(&state.config_file)?;
                    inner.config.active.clone()
                };
                // Return to whichever hub was selected before this save, which is
                // not necessarily the local one (for example when none was active).
                if let Some(id) = previous_active {
                    let _ = state.activate(&id).await;
                }
                Err(error)
            }
        }
    }
    .await;
    result.map_err(|error: anyhow::Error| error.to_string())
}
#[tauri::command]
async fn desktop_forget(state: State<'_, Desktop>, id: String) -> Result<(), String> {
    if id == "local" {
        return Err("The local hub cannot be removed here; its profiles are preserved".into());
    }
    let (installation_id, cleared_active) = {
        let mut inner = state.inner.lock().await;
        let mut next = inner.config.clone();
        next.connections.retain(|value| value.id != id);
        let cleared_active = next.active.as_ref() == Some(&id);
        if cleared_active {
            next.active = None;
        }
        // Save before removing the credential: a failed save then leaves the
        // hub in place with its key, instead of a saved hub whose key is gone.
        next.save(&state.config_file)
            .map_err(|error| error.to_string())?;
        let installation_id = next.installation_id.clone();
        inner.config = next;
        if cleared_active {
            media_stream::MediaStreamState::replace_active(&mut inner.active, None);
        }
        (installation_id, cleared_active)
    };
    if cleared_active {
        state.calls.shutdown_all().await;
    }
    // Touch the keyring outside the state lock: it can block on an OS prompt,
    // which must not pause every other desktop operation.
    credentials::remove(&installation_id, &id).map_err(|error| error.to_string())
}
#[tauri::command]
fn desktop_quit(app: tauri::AppHandle) {
    request_quit(app);
}
/// Tray and app menu items whose labels follow the UI language.
struct TrayMenu {
    show: tauri::menu::MenuItem<tauri::Wry>,
    quit: tauri::menu::MenuItem<tauri::Wry>,
    #[cfg(target_os = "macos")]
    app_quit: tauri::menu::MenuItem<tauri::Wry>,
}
/// Menu item IDs. Every Quit item stops the hub before the app exits.
const MENU_SHOW: &str = "show";
const MENU_QUIT: &str = "quit";
#[cfg(target_os = "macos")]
const MENU_APP_QUIT: &str = "app-quit";
fn menu_event(app: &tauri::AppHandle, event: tauri::menu::MenuEvent) {
    match event.id.as_ref() {
        MENU_SHOW => show_main_window(app),
        MENU_QUIT => request_quit(app.clone()),
        #[cfg(target_os = "macos")]
        MENU_APP_QUIT => request_quit(app.clone()),
        _ => {}
    }
}
/// Tauri's default macOS menu, with its Quit item replaced. The standard
/// item ends the app at once, without the chance to stop the hub that
/// `request_quit` needs; this one runs `request_quit` for the same ⌘Q.
#[cfg(target_os = "macos")]
fn app_menu(
    app: &tauri::AppHandle,
    quit: &tauri::menu::MenuItem<tauri::Wry>,
) -> Result<tauri::menu::Menu<tauri::Wry>> {
    let menu = tauri::menu::Menu::default(app)?;
    let application = menu
        .items()?
        .into_iter()
        .next()
        .and_then(|item| item.as_submenu().cloned())
        .context("Missing application menu")?;
    let last = application
        .items()?
        .len()
        .checked_sub(1)
        .context("Missing application menu")?;
    // The default application menu ends with the standard Quit item.
    match application.remove_at(last)? {
        Some(tauri::menu::MenuItemKind::Predefined(_)) => {}
        _ => bail!("Unexpected application menu"),
    }
    application.append(quit)?;
    Ok(menu)
}
/// Records the language the UI shows, for tray and notification text.
#[tauri::command]
async fn desktop_language(
    app: tauri::AppHandle,
    state: State<'_, Desktop>,
    language: String,
) -> Result<(), String> {
    let language = i18n::supported(language.trim()).ok_or("Unsupported display language")?;
    let mut inner = state.inner.lock().await;
    if inner.config.language.as_deref() != Some(language) {
        let mut next = inner.config.clone();
        next.language = Some(language.into());
        next.save(&state.config_file)
            .map_err(|error| error.to_string())?;
        inner.config = next;
    }
    drop(inner);
    i18n::set_language(language);
    if let Some(tray) = app.try_state::<TrayMenu>() {
        let _ = tray.show.set_text(i18n::text("trayOpen"));
        let _ = tray.quit.set_text(i18n::text("trayQuit"));
        #[cfg(target_os = "macos")]
        let _ = tray.app_quit.set_text(i18n::text("trayQuit"));
    }
    Ok(())
}
fn request_quit(app: tauri::AppHandle) {
    let state = app.state::<Desktop>();
    if state
        .quit
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let state = app.state::<Desktop>();
        match state.stop().await {
            Ok(()) => {
                state.quit.store(2, Ordering::Release);
                app.exit(0);
            }
            Err(_) => {
                state.quit.store(0, Ordering::Release);
                app.dialog()
                    .message(i18n::text("quitStillStopping"))
                    .title("AgentWechat")
                    .show(|_| {});
                window_lifecycle::reveal_main_window(&app);
            }
        }
    });
}
fn show_main_window(app: &tauri::AppHandle) {
    notifications::dismiss_call_alerts(app);
    window_lifecycle::reveal_main_window(app);
}
#[expect(clippy::too_many_lines)]
fn main() {
    let _ = wechat_platform::use_current_user_default_owner();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .setup(|app| {
            let config_file = app.path().app_config_dir()?.join("settings/desktop.json");
            let config = Config::load(&config_file)?;
            config.save(&config_file)?;
            i18n::set_language(config.language.as_deref().unwrap_or("en"));
            let data = app.path().app_local_data_dir()?.join("hub");
            #[cfg(target_os = "linux")]
            let binaries = app.path().resource_dir()?.join("bin");
            #[cfg(not(target_os = "linux"))]
            let binaries = std::env::current_exe()?
                .parent()
                .context("Missing executable folder")?
                .to_owned();
            let desktop = Desktop::new(
                Some(app.handle().clone()),
                config,
                config_file,
                data,
                binaries,
            );
            media_stream::start(desktop.clone())?;
            app.manage(desktop);
            notifications::start(app.handle().clone())?;
            webhooks::start(app.handle().clone());
            updates::start(app.handle().clone());
            todo_reminders::start(app.handle().clone());
            let show = tauri::menu::MenuItem::with_id(
                app,
                MENU_SHOW,
                i18n::text("trayOpen"),
                true,
                None::<&str>,
            )?;
            let quit = tauri::menu::MenuItem::with_id(
                app,
                MENU_QUIT,
                i18n::text("trayQuit"),
                true,
                None::<&str>,
            )?;
            let menu = tauri::menu::Menu::with_items(app, &[&show, &quit])?;
            #[cfg(target_os = "macos")]
            let app_quit = {
                let item = tauri::menu::MenuItem::with_id(
                    app,
                    MENU_APP_QUIT,
                    i18n::text("trayQuit"),
                    true,
                    Some("CmdOrCtrl+Q"),
                )?;
                app.set_menu(app_menu(app.handle(), &item)?)?;
                item
            };
            app.manage(TrayMenu {
                show: show.clone(),
                quit: quit.clone(),
                #[cfg(target_os = "macos")]
                app_quit,
            });
            // Menu events from the tray and the app menu share one handler.
            app.on_menu_event(menu_event);
            tauri::tray::TrayIconBuilder::new()
                .icon(
                    app.default_window_icon()
                        .context("Missing app icon")?
                        .clone(),
                )
                .menu(&menu)
                .build(app)?;
            window_lifecycle::install(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                window_lifecycle::hide_on_close(window);
            }
            tauri::WindowEvent::Focused(focused) => {
                notifications::set_window_focused(window.app_handle(), *focused);
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            desktop_bootstrap,
            desktop_local,
            desktop_remote,
            desktop_select,
            desktop_settings,
            desktop_language,
            desktop_save_local,
            desktop_keep_local_hub,
            desktop_stop_leftover_hub,
            desktop_restart_local,
            desktop_stop_local,
            desktop_cancel_local_start,
            files::desktop_reveal,
            files::desktop_copy_key,
            files::desktop_copy_token,
            desktop_forget,
            cli_install::desktop_install_cli,
            desktop_quit,
            notifications::notifications_context,
            notifications::notifications_take_target,
            notifications::notifications_take_call_action,
            notifications::notifications_enabled,
            notifications::notifications_account_settings,
            notifications::notifications_sound_enabled,
            webhooks::webhook_settings,
            calls::call_connect,
            calls::call_disconnect,
            calls::call_devices,
            calls::call_preview_start,
            calls::call_preview_stop,
            calls::call_preview_ack,
            calls::call_preview_set_visible,
            calls::call_dial,
            calls::call_conference_start,
            calls::call_conference_join,
            calls::call_answer,
            calls::call_reject,
            calls::call_invite,
            calls::call_set_mute,
            calls::call_set_camera,
            calls::call_set_early_camera,
            calls::call_set_speaker_muted,
            calls::call_switch_devices,
            calls::call_end,
            calls::call_attach_media,
            calls::call_stop_local_media,
            calls::call_stop_media,
            calls::call_video_ack,
            calls::call_set_video_visible,
            calls::call_set_fullscreen,
            updates::updates_status,
            updates::updates_preferences,
            updates::updates_check,
            updates::updates_install,
            files::desktop_save_download,
            files::desktop_save_file,
            files::desktop_export_key,
            files::desktop_save_token_file,
            transport::http_body_begin,
            transport::http_body_chunk,
            transport::http_request,
            transport::http_ack,
            transport::http_cancel,
            apps_service::apps_service_request,
            apps_service::apps_service_config,
            apps_service::apps_service_set_remote,
            apps_archive::apps_archive_file,
            apps_archive::apps_archive_download,
            apps_archive::apps_reveal_archived_file
        ])
        .build(tauri::generate_context!())
        .expect("Cannot initialize AgentWechat")
        .run(|app, event| match event {
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => show_main_window(app),
            tauri::RunEvent::ExitRequested { api, .. } => {
                if app.state::<Desktop>().quit.load(Ordering::Acquire) != 2 {
                    api.prevent_exit();
                    request_quit(app.clone());
                }
            }
            // Reached without ExitRequested when the system ends the app, as
            // macOS does for Quit from the Dock, logging out or shutting down.
            tauri::RunEvent::Exit => {
                let desktop = app.state::<Desktop>();
                desktop.calls.cancel_now();
                todo_reminders::cancel_now();
                desktop.apps_service.stop_now();
                desktop.stop_hub_now();
            }
            _ => {}
        });
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;

#[cfg(test)]
mod hub_port_conflict_tests;
