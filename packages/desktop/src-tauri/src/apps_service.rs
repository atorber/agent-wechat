use crate::{config, hub, Desktop};
use anyhow::{anyhow, bail, Context, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
    time::Duration,
};
use tauri::State;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{Child, Command},
    sync::Mutex,
};
use zeroize::Zeroizing;

const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the sidecar gets to finish in-flight requests and run its own
/// shutdown (which terminates DSH) after a SIGTERM, before it is killed.
/// Must exceed the sidecar's own in-flight request grace
/// (`REQUEST_GRACE_TIMEOUT` in apps-service).
const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(15);
/// Writing a daily report is one model turn that the service allows three
/// minutes for. The proxy has to wait longer than that, or it would drop a
/// report the service is still generating and the user would see an error
/// for a report that completes a moment later.
const REPORT_GENERATION_TIMEOUT: Duration = Duration::from_secs(200);
/// How much of the sidecar's stderr a failed start-up reports.
const MAX_STDERR_TAIL_BYTES: usize = 2048;
/// How long a failed start-up waits for the stderr reader to finish.
const STDERR_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);

struct OwnedAppsService {
    child: Child,
    endpoint: String,
    token: Zeroizing<String>,
    _stderr_drain: tokio::task::JoinHandle<()>,
}

/// Manages the optional bundled `apps-service` sidecar and proxies IPC requests to it
/// (or to a configured remote endpoint for multi-device sync).
pub struct AppsServiceManager {
    data_dir: PathBuf,
    binaries: PathBuf,
    http: reqwest::Client,
    owned: Mutex<Option<OwnedAppsService>>,
    pid: AtomicU32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppsServiceRequest {
    pub method: String,
    pub path: String,
    #[serde(default)]
    pub body: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppsServiceResponse {
    pub status: u16,
    pub body: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppsServiceConfigView {
    pub mode: &'static str,
    pub endpoint: Option<String>,
    pub has_token: bool,
}

fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let mut out = String::with_capacity(64);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn validate_path(path: &str) -> Result<()> {
    if !path.starts_with("/v1/") {
        bail!("Only apps-service /v1/ API paths are allowed");
    }
    if path.len() > 8192 || path.contains(['\\', '#', '\r', '\n']) {
        bail!("Invalid apps-service path");
    }
    let path_only = path.split('?').next().unwrap_or(path);
    if path_only.split('/').any(|seg| seg == "..") {
        bail!("Invalid apps-service path");
    }
    Ok(())
}

fn validate_method(method: &str) -> Result<reqwest::Method> {
    let upper = method.to_ascii_uppercase();
    match upper.as_str() {
        "GET" | "POST" | "PATCH" | "PUT" | "DELETE" => {
            reqwest::Method::from_bytes(upper.as_bytes()).context("Invalid HTTP method")
        }
        _ => bail!("Unsupported HTTP method for apps-service"),
    }
}

/// How long to wait for one request. Generating a daily report runs the model
/// inside the request, so that route gets its own, longer budget; every other
/// route keeps the short one.
fn request_timeout(path: &str) -> Duration {
    let path_only = path.split('?').next().unwrap_or(path);
    if path_only.starts_with("/v1/apps/report/reports/") && path_only.ends_with("/generate") {
        REPORT_GENERATION_TIMEOUT
    } else {
        REQUEST_TIMEOUT
    }
}

/// The tail of the sidecar's stderr, kept so a failed start-up can say why.
type StderrTail = Arc<Mutex<Vec<u8>>>;

/// Read the sidecar's stderr for as long as it runs, keeping only the tail.
/// Without a reader the child would block once the pipe fills up.
fn spawn_stderr_drain(
    stderr: Option<tokio::process::ChildStderr>,
) -> (tokio::task::JoinHandle<()>, StderrTail) {
    let tail: StderrTail = Arc::new(Mutex::new(Vec::new()));
    let kept = tail.clone();
    let handle = tokio::spawn(async move {
        let Some(mut reader) = stderr else {
            return;
        };
        let mut buf = [0u8; 1024];
        while let Ok(n) = reader.read(&mut buf).await {
            if n == 0 {
                break;
            }
            let mut bytes = kept.lock().await;
            bytes.extend_from_slice(&buf[..n]);
            if bytes.len() > MAX_STDERR_TAIL_BYTES {
                let overflow = bytes.len() - MAX_STDERR_TAIL_BYTES;
                bytes.drain(..overflow);
            }
        }
    });
    (handle, tail)
}

/// The sidecar's arguments and environment. The bearer token goes in the
/// environment, not on the command line: arguments are visible to every
/// process on the machine through the process list.
fn configure_sidecar(command: &mut Command, data_dir: &Path, token: &str) {
    command
        .args(["--host", "127.0.0.1", "--port", "0"])
        .arg("--data-dir")
        .arg(data_dir)
        .env("APPS_SERVICE_TOKEN", token)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Lead its own process group, so one signal reaches the sidecar and any
    // process it started in that group. DSH is not in that group: it leads its
    // own, and is stopped by the sidecar's SIGTERM handler running its
    // shutdown registry (`supervisor.shutdown`).
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
}

/// A sidecar that is starting up: its process and what it wrote to stderr.
struct Startup {
    child: Child,
    stderr_drain: tokio::task::JoinHandle<()>,
    stderr_tail: StderrTail,
}

impl Startup {
    /// Stop a sidecar that never became ready and describe why, ending with
    /// the tail of what it wrote to stderr.
    async fn fail(self, reason: impl std::fmt::Display) -> anyhow::Error {
        let mut child = self.child;
        let _ = child.kill().await;
        let _ = child.wait().await;
        let _ = tokio::time::timeout(STDERR_DRAIN_TIMEOUT, self.stderr_drain).await;
        let bytes = self.stderr_tail.lock().await;
        let stderr = String::from_utf8_lossy(&bytes).trim().to_string();
        if stderr.is_empty() {
            anyhow!("{reason}")
        } else {
            anyhow!("{reason}: {stderr}")
        }
    }
}

async fn spawn_local(binaries: &Path, data_dir: &Path) -> Result<OwnedAppsService> {
    let exe = hub::executable(binaries, "apps-service")
        .context("Bundled apps-service executable is missing; reinstall AgentWechat")?;
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("create apps data directory {}", data_dir.display()))?;
    let token = Zeroizing::new(generate_token());

    let mut command = Command::new(&exe);
    configure_sidecar(&mut command, data_dir, token.as_str());

    let mut child = command.spawn().context("Failed to start apps-service")?;
    let (stderr_drain, stderr_tail) = spawn_stderr_drain(child.stderr.take());
    let stdout = child.stdout.take().context("apps-service missing stdout")?;
    let mut lines = BufReader::new(stdout).lines();
    let startup = Startup {
        child,
        stderr_drain,
        stderr_tail,
    };

    let ready_line = match tokio::time::timeout(STARTUP_TIMEOUT, lines.next_line()).await {
        Ok(Ok(Some(line))) => line,
        Ok(Ok(None)) => {
            return Err(startup
                .fail("apps-service exited before becoming ready")
                .await);
        }
        Ok(Err(err)) => {
            return Err(startup
                .fail(format!("Failed reading apps-service startup output: {err}"))
                .await);
        }
        Err(_) => {
            return Err(startup
                .fail("Timed out waiting for apps-service startup")
                .await);
        }
    };
    let ready: Value = match serde_json::from_str(&ready_line) {
        Ok(ready) => ready,
        Err(err) => {
            return Err(startup
                .fail(format!("Invalid apps-service startup response: {err}"))
                .await);
        }
    };
    if ready["state"] != "ready" {
        return Err(startup
            .fail("apps-service failed to report ready state")
            .await);
    }
    let Some(endpoint) = ready["endpoint"].as_str() else {
        return Err(startup
            .fail("apps-service ready response missing endpoint")
            .await);
    };
    let endpoint = endpoint.trim_end_matches('/').to_string();
    if let Err(err) = config::endpoint(&endpoint) {
        return Err(startup
            .fail(format!("Invalid apps-service endpoint: {err}"))
            .await);
    }

    // Keep draining stdout so the child never blocks if it writes later.
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });

    Ok(OwnedAppsService {
        child: startup.child,
        endpoint,
        token,
        _stderr_drain: startup.stderr_drain,
    })
}

/// Signal the sidecar's process group, falling back to the process itself.
///
/// The sidecar leads its own group, so one signal reaches it and every process
/// it started in that group. While it is still starting up the group may not
/// exist yet, or a process that already left the group no longer has a leader;
/// then the signal goes to the process alone.
#[cfg(unix)]
fn signal_process_tree(pid: u32, signal: i32) {
    // SAFETY: plain libc `kill` calls on a pid this module owns.
    unsafe {
        let pid = pid as libc::pid_t;
        if libc::kill(-pid, signal) != 0 {
            libc::kill(pid, signal);
        }
    }
}

/// Forcefully end the sidecar and every process it started. Used on Windows,
/// where there is no process group to signal.
#[cfg(windows)]
fn taskkill_tree(pid: u32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

impl AppsServiceManager {
    pub fn new(data_dir: PathBuf, binaries: PathBuf) -> Self {
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            data_dir,
            binaries,
            http,
            owned: Mutex::new(None),
            pid: AtomicU32::new(0),
        }
    }

    pub async fn ensure_target(
        &self,
        remote: Option<(String, Option<String>)>,
    ) -> Result<(String, Option<String>)> {
        if let Some((endpoint, token)) = remote {
            let trimmed = endpoint.trim().trim_end_matches('/').to_string();
            config::endpoint(&trimmed)?;
            return Ok((trimmed, token));
        }

        let mut guard = self.owned.lock().await;
        if let Some(owned) = guard.as_mut() {
            match owned.child.try_wait() {
                Ok(None) => {
                    return Ok((owned.endpoint.clone(), Some(owned.token.to_string())));
                }
                _ => {
                    self.pid.store(0, Ordering::Release);
                    *guard = None;
                }
            }
        }

        let started = spawn_local(&self.binaries, &self.data_dir).await?;
        let pid = started.child.id().unwrap_or(0);
        self.pid.store(pid, Ordering::Release);
        let result = (started.endpoint.clone(), Some(started.token.to_string()));
        *guard = Some(started);
        Ok(result)
    }

    pub async fn stop_local(&self) {
        let mut guard = self.owned.lock().await;
        if let Some(mut owned) = guard.take() {
            // Ask the sidecar to stop: its SIGTERM handler runs the shutdown
            // registry, which terminates the DSH child it owns. Give it a
            // bounded wait, then take the whole group down as a last resort.
            #[cfg(unix)]
            {
                let pid = owned.child.id();
                if let Some(pid) = pid {
                    signal_process_tree(pid, libc::SIGTERM);
                }
                if tokio::time::timeout(GRACEFUL_STOP_TIMEOUT, owned.child.wait())
                    .await
                    .is_err()
                {
                    if let Some(pid) = pid {
                        signal_process_tree(pid, libc::SIGKILL);
                    }
                    let _ = owned.child.wait().await;
                }
            }
            #[cfg(windows)]
            {
                // `/T` takes DSH with it because DSH is a child process of
                // the sidecar.
                let pid = owned.child.id().unwrap_or(0);
                if pid != 0 {
                    taskkill_tree(pid);
                }
                let _ = owned.child.wait().await;
            }
            #[cfg(not(any(unix, windows)))]
            {
                let _ = owned.child.kill().await;
                let _ = owned.child.wait().await;
            }
        }
        self.pid.store(0, Ordering::Release);
    }

    /// Best-effort synchronous stop safe to invoke from `RunEvent::Exit`.
    pub fn stop_now(&self) {
        let pid = self.pid.swap(0, Ordering::AcqRel);
        if pid == 0 {
            return;
        }
        // The sidecar leads its own process group, so one signal reaches it
        // and every process it started in that group. DSH leads a group of its
        // own, so it is stopped by the sidecar's SIGTERM handler running its
        // shutdown registry, not by this signal.
        #[cfg(unix)]
        signal_process_tree(pid, libc::SIGTERM);
        #[cfg(windows)]
        taskkill_tree(pid);
    }

    pub async fn forward(
        &self,
        remote: Option<(String, Option<String>)>,
        request: AppsServiceRequest,
    ) -> Result<AppsServiceResponse> {
        let method = validate_method(&request.method)?;
        validate_path(&request.path)?;
        let (endpoint, token) = self.ensure_target(remote).await?;
        let url = format!("{endpoint}{}", request.path);

        let mut builder = self
            .http
            .request(method, &url)
            .timeout(request_timeout(&request.path));
        if let Some(token) = token.as_deref().filter(|t| !t.trim().is_empty()) {
            builder = builder.bearer_auth(token);
        }
        if let Some(body) = request.body {
            builder = builder
                .header("content-type", "application/json")
                .body(body);
        }

        let mut response = builder
            .send()
            .await
            .context("Cannot reach apps-service; check its address and status")?;
        let status = response.status().as_u16();
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .context("Invalid apps-service response")?
        {
            if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                bail!("apps-service response exceeded size limit");
            }
            bytes.extend_from_slice(&chunk);
        }
        let body = String::from_utf8(bytes).context("apps-service response was not valid UTF-8")?;
        Ok(AppsServiceResponse { status, body })
    }
}

fn remote_from_config(cfg: &config::Config) -> Option<(String, Option<String>)> {
    cfg.apps_service_endpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|ep| (ep.to_string(), cfg.apps_service_token.clone()))
}

fn config_view(cfg: &config::Config) -> AppsServiceConfigView {
    let endpoint = cfg
        .apps_service_endpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let has_token = cfg
        .apps_service_token
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty());
    AppsServiceConfigView {
        mode: if endpoint.is_some() {
            "remote"
        } else {
            "local"
        },
        endpoint,
        has_token,
    }
}

#[tauri::command]
pub async fn apps_service_request(
    state: State<'_, Desktop>,
    request: AppsServiceRequest,
) -> Result<AppsServiceResponse, String> {
    let remote = {
        let inner = state.inner.lock().await;
        remote_from_config(&inner.config)
    };
    state
        .apps_service
        .forward(remote, request)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn apps_service_config(
    state: State<'_, Desktop>,
) -> Result<AppsServiceConfigView, String> {
    let inner = state.inner.lock().await;
    Ok(config_view(&inner.config))
}

#[tauri::command]
pub async fn apps_service_set_remote(
    state: State<'_, Desktop>,
    endpoint: Option<String>,
    token: Option<String>,
) -> Result<AppsServiceConfigView, String> {
    let normalized_ep = endpoint
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty());
    if let Some(ref ep) = normalized_ep {
        config::endpoint(ep).map_err(|err| err.to_string())?;
    }
    let normalized_token = token
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let (view, switched_to_remote) = {
        let mut inner = state.inner.lock().await;
        let mut next = inner.config.clone();
        next.apps_service_endpoint = normalized_ep.clone();
        next.apps_service_token = if normalized_ep.is_some() {
            normalized_token
        } else {
            None
        };
        next.save(&state.config_file)
            .map_err(|err| err.to_string())?;
        inner.config = next;
        (config_view(&inner.config), normalized_ep.is_some())
    };
    if switched_to_remote {
        state.apps_service.stop_local().await;
    }
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bearer_token_is_passed_in_the_environment_not_on_the_command_line() {
        let token = "0123456789abcdef0123456789abcdef";
        let mut command = Command::new("apps-service");
        configure_sidecar(&mut command, Path::new("/tmp/apps-data"), token);

        let args: Vec<String> = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(
            !args.iter().any(|arg| arg.contains(token)),
            "the token must not be visible in the process list: {args:?}"
        );
        assert!(!args.iter().any(|arg| arg == "--token"), "{args:?}");

        let env: Vec<(String, Option<String>)> = command
            .as_std()
            .get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert!(
            env.iter()
                .any(|(key, value)| key == "APPS_SERVICE_TOKEN" && value.as_deref() == Some(token)),
            "{env:?}"
        );
    }

    #[test]
    fn validates_paths_and_methods() {
        assert!(validate_path("/v1/apps/todo/items").is_ok());
        assert!(validate_path("/v1/apps/todo/items?accountId=a&threadId=b").is_ok());
        assert!(validate_path("/health").is_err());
        assert!(validate_path("/v1/../secret").is_err());
        assert!(validate_path("/v1/apps\r\nX-Inject: 1").is_err());
        assert!(validate_method("GET").is_ok());
        assert!(validate_method("PATCH").is_ok());
        assert!(validate_method("TRACE").is_err());
    }

    #[test]
    fn report_generation_gets_a_longer_timeout() {
        assert_eq!(
            request_timeout("/v1/apps/report/reports/2026-12-20/generate"),
            REPORT_GENERATION_TIMEOUT
        );
        assert_eq!(
            request_timeout("/v1/apps/report/reports/2026-12-20/generate?x=1"),
            REPORT_GENERATION_TIMEOUT
        );
        assert_eq!(
            request_timeout("/v1/apps/report/reports/2026-12-20"),
            REQUEST_TIMEOUT
        );
        assert_eq!(request_timeout("/v1/apps/report/reports"), REQUEST_TIMEOUT);
        assert_eq!(request_timeout("/v1/apps/report/status"), REQUEST_TIMEOUT);
        assert_eq!(
            request_timeout("/v1/apps/assistant/sessions/s1/messages"),
            REQUEST_TIMEOUT
        );
        // Only the report app's route gets the longer budget.
        assert_eq!(
            request_timeout("/v1/apps/todo/reports/x/generate"),
            REQUEST_TIMEOUT
        );
    }
}
