use crate::{config, hub, Desktop};
use anyhow::{bail, Context, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};
use tauri::State;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::Mutex,
};
use zeroize::Zeroizing;

const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const LINK_SUMMARY_TIMEOUT: Duration = Duration::from_secs(60);
const CATCH_UP_TIMEOUT: Duration = Duration::from_secs(90);
const LLM_TEST_TIMEOUT: Duration = Duration::from_secs(45);
/// Writing a daily report is one model turn that the service allows three
/// minutes for. The proxy has to wait longer than that, or it would drop a
/// report the service is still generating and the user would see an error
/// for a report that completes a moment later.
const REPORT_GENERATION_TIMEOUT: Duration = Duration::from_secs(200);
const MASTER_KEY_CREDENTIAL: &str = "apps-master-key";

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
    installation_id: String,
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

/// How long to wait for one request. Model-backed routes get dedicated budgets
/// that exceed their server-side timeouts; other routes keep the short one.
fn request_timeout(path: &str) -> Duration {
    let path_only = path.split('?').next().unwrap_or(path);
    if path_only.starts_with("/v1/apps/report/reports/") && path_only.ends_with("/generate") {
        REPORT_GENERATION_TIMEOUT
    } else if (path_only.starts_with("/v1/apps/links/items/") && path_only.ends_with("/summarize"))
        || path_only == "/v1/apps/context/soul/draft"
    {
        LINK_SUMMARY_TIMEOUT
    } else if path_only == "/v1/apps/report/catch-up" {
        CATCH_UP_TIMEOUT
    } else if path_only == "/v1/apps/llm/test"
        || (path_only.starts_with("/v1/apps/llm/providers/") && path_only.ends_with("/test"))
    {
        LLM_TEST_TIMEOUT
    } else {
        REQUEST_TIMEOUT
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BootstrapPayload<'a> {
    token: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    master_key: Option<&'a str>,
}

fn serialize_bootstrap(token: &str, master_key: Option<&str>) -> Result<Zeroizing<String>> {
    let mut line = serde_json::to_string(&BootstrapPayload { token, master_key })
        .context("Serialize apps-service bootstrap payload")?;
    line.push('\n');
    Ok(Zeroizing::new(line))
}

fn resolve_master_key(installation_id: &str) -> Option<Zeroizing<String>> {
    match crate::credentials::read(installation_id, MASTER_KEY_CREDENTIAL) {
        Ok(Some(key)) => Some(key),
        Ok(None) => {
            let key = Zeroizing::new(generate_token());
            if crate::credentials::write(installation_id, MASTER_KEY_CREDENTIAL, key.as_str())
                .is_ok()
            {
                Some(key)
            } else {
                None
            }
        }
        Err(_) => None,
    }
}

fn spawn_stderr_drain(stderr: Option<tokio::process::ChildStderr>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let Some(mut reader) = stderr else {
            return;
        };
        let mut buf = [0u8; 1024];
        while let Ok(n) = reader.read(&mut buf).await {
            if n == 0 {
                break;
            }
        }
    })
}

fn ensure_data_dir(data_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("create apps data directory {}", data_dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(data_dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("restrict apps data directory {}", data_dir.display()))?;
    }
    wechat_platform::private_dir(data_dir)
        .with_context(|| format!("apps data directory {} must be private", data_dir.display()))?;
    Ok(())
}

async fn spawn_local(
    binaries: &Path,
    data_dir: &Path,
    installation_id: &str,
    pid: &AtomicU32,
) -> Result<OwnedAppsService> {
    let exe = hub::executable(binaries, "apps-service")
        .context("Bundled apps-service executable is missing; reinstall AgentWechat")?;
    ensure_data_dir(data_dir)?;
    let token = Zeroizing::new(generate_token());
    let master_key = resolve_master_key(installation_id);
    let bootstrap_line =
        serialize_bootstrap(token.as_str(), master_key.as_ref().map(|k| k.as_str()))?;

    let mut command = Command::new(&exe);
    command
        .args(["--host", "127.0.0.1", "--port", "0"])
        .arg("--data-dir")
        .arg(data_dir)
        .arg("--bootstrap-stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = command.spawn().context("Failed to start apps-service")?;
    pid.store(child.id().unwrap_or(0), Ordering::Release);
    {
        let stdin = child.stdin.as_mut().context("apps-service missing stdin")?;
        // Secrets go over the pipe instead of argv, where any local process
        // could read them. The pipe stays open for the child's lifetime: its
        // other end reports EOF when the desktop exits, which ends the service.
        stdin
            .write_all(bootstrap_line.as_bytes())
            .await
            .context("Send the apps-service bootstrap payload")?;
        stdin
            .flush()
            .await
            .context("Send the apps-service bootstrap payload")?;
    }
    let stderr_drain = spawn_stderr_drain(child.stderr.take());
    let stdout = child.stdout.take().context("apps-service missing stdout")?;
    let mut lines = BufReader::new(stdout).lines();

    let ready_line = tokio::time::timeout(STARTUP_TIMEOUT, lines.next_line())
        .await
        .context("Timed out waiting for apps-service startup")?
        .context("Failed reading apps-service startup output")?
        .context("apps-service exited before becoming ready")?;

    let ready: Value =
        serde_json::from_str(&ready_line).context("Invalid apps-service startup response")?;
    if ready["state"] != "ready" {
        bail!("apps-service failed to report ready state");
    }
    let endpoint = ready["endpoint"]
        .as_str()
        .context("apps-service ready response missing endpoint")?
        .trim_end_matches('/')
        .to_string();
    config::endpoint(&endpoint)?;

    // Keep draining stdout so the child never blocks if it writes later.
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });

    Ok(OwnedAppsService {
        child,
        endpoint,
        token,
        _stderr_drain: stderr_drain,
    })
}

impl AppsServiceManager {
    pub fn new(data_dir: PathBuf, binaries: PathBuf, installation_id: String) -> Self {
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            data_dir,
            binaries,
            installation_id,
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

        let started = match spawn_local(
            &self.binaries,
            &self.data_dir,
            &self.installation_id,
            &self.pid,
        )
        .await
        {
            Ok(started) => started,
            Err(error) => {
                self.pid.store(0, Ordering::Release);
                return Err(error);
            }
        };
        let result = (started.endpoint.clone(), Some(started.token.to_string()));
        *guard = Some(started);
        Ok(result)
    }

    /// Whether the bundled apps-service is running right now. Background work
    /// (like the todo reminder poller) uses this to avoid booting the sidecar
    /// on its own when nothing has asked for it yet.
    pub async fn local_active(&self) -> bool {
        match self.owned.lock().await.as_mut() {
            Some(owned) => matches!(owned.child.try_wait(), Ok(None)),
            None => false,
        }
    }

    pub async fn stop_local(&self) {
        let mut guard = self.owned.lock().await;
        self.pid.store(0, Ordering::Release);
        if let Some(mut owned) = guard.take() {
            let _ = owned.child.kill().await;
            let _ = owned.child.wait().await;
        }
    }

    /// Best-effort synchronous stop safe to invoke from `RunEvent::Exit`.
    pub fn stop_now(&self) {
        let pid = self.pid.swap(0, Ordering::AcqRel);
        if pid == 0 {
            return;
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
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
        assert_eq!(
            request_timeout("/v1/apps/links/items/l1/summarize"),
            LINK_SUMMARY_TIMEOUT
        );
        assert_eq!(
            request_timeout("/v1/apps/links/items/l1/summarize?x=1"),
            LINK_SUMMARY_TIMEOUT
        );
        assert_eq!(request_timeout("/v1/apps/links/items/l1"), REQUEST_TIMEOUT);
        assert_eq!(request_timeout("/v1/apps/llm/test"), LLM_TEST_TIMEOUT);
        assert_eq!(
            request_timeout("/v1/apps/llm/providers/p1/test"),
            LLM_TEST_TIMEOUT
        );
        assert_eq!(request_timeout("/v1/apps/llm/providers"), REQUEST_TIMEOUT);
        assert_eq!(
            request_timeout("/v1/apps/context/soul/draft"),
            LINK_SUMMARY_TIMEOUT
        );
        assert_eq!(
            request_timeout("/v1/apps/report/catch-up"),
            CATCH_UP_TIMEOUT
        );
    }

    #[test]
    fn serializes_bootstrap_payload_with_and_without_master_key() {
        let with_key = serialize_bootstrap("tok123", Some("abcdef")).unwrap();
        assert!(with_key.ends_with('\n'));
        let parsed: Value = serde_json::from_str(with_key.trim()).unwrap();
        assert_eq!(parsed["token"], "tok123");
        assert_eq!(parsed["masterKey"], "abcdef");

        let without_key = serialize_bootstrap("tok123", None).unwrap();
        let parsed: Value = serde_json::from_str(without_key.trim()).unwrap();
        assert_eq!(parsed["token"], "tok123");
        assert!(parsed.get("masterKey").is_none());
    }
}
