//! Desktop message webhooks. While the app is running and the setting is on,
//! live incoming messages are POSTed as JSON to the configured HTTP address.
//! Delivery runs off the notification listen loop, retries a few times on
//! failure, and never initiates a WeChat lookup or media transfer.
use crate::apps_service::AppsServiceRequest;
use crate::{config, Active, Desktop};
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};
use tauri::{Manager, State};
use tokio::sync::{mpsc, Mutex, Semaphore};

const MAX_ATTEMPTS: u8 = 3;
const MAX_PENDING: usize = 64;
/// Webhook requests allowed in flight at once. A slow receiver occupies one slot,
/// not the whole delivery pipeline.
const MAX_IN_FLIGHT: usize = 4;

#[derive(Clone)]
struct Job {
    account: String,
    server_id: String,
    connection_id: String,
    cursor: String,
    message_id: String,
    message: Value,
    attempt: u8,
}

pub struct Webhooks {
    status: Mutex<String>,
    tx: StdMutex<Option<mpsc::Sender<Job>>>,
    in_flight: Arc<Semaphore>,
    /// One delivery per (hub, account) at a time: the receipt ledger is a
    /// read-modify-write file, so concurrent jobs for one account could lose a
    /// receipt and deliver the same message again.
    accounts: StdMutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl Default for Webhooks {
    fn default() -> Self {
        Self {
            status: Mutex::new(String::new()),
            tx: StdMutex::new(None),
            in_flight: Arc::new(Semaphore::new(MAX_IN_FLIGHT)),
            accounts: StdMutex::new(HashMap::new()),
        }
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Ledger {
    cursor: String,
    seen: VecDeque<String>,
}

impl Ledger {
    fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        ensure!(
            wechat_platform::private_path(path)? && std::fs::metadata(path)?.len() <= 512 * 1024,
            "Invalid webhook state file"
        );
        let ledger: Self = serde_json::from_slice(&std::fs::read(path)?)?;
        ensure!(
            ledger.seen.len() <= 200 && ledger.seen.iter().all(|id| id.len() <= 2048),
            "Invalid webhook receipts"
        );
        Ok(ledger)
    }

    fn contains(&self, id: &str) -> bool {
        self.seen.iter().any(|prior| prior == id)
    }

    fn record(&mut self, path: &Path, id: &str, cursor: &str) -> Result<()> {
        ensure!(id.len() <= 2048, "Invalid webhook message identity");
        if self.contains(id) {
            return Ok(());
        }
        self.seen.push_back(id.into());
        while self.seen.len() > 200 {
            self.seen.pop_front();
        }
        self.cursor = cursor.into();
        config::private_write(path, &serde_json::to_vec(self)?)?;
        Ok(())
    }
}

fn ledger_path(base: &Path, server: &str, account: &str) -> Result<PathBuf> {
    Ok(base.join("webhooks").join(format!(
        "{:x}.json",
        Sha256::digest(serde_json::to_vec(&(server, account))?)
    )))
}

fn http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()?)
}

/// Starts the background delivery worker. Safe to call once at app startup.
pub fn start(app: tauri::AppHandle) {
    let (tx, mut rx) = mpsc::channel::<Job>(MAX_PENDING);
    {
        let desktop = app.state::<Desktop>();
        *desktop
            .webhooks
            .tx
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(tx);
    }
    let worker = app.clone();
    tauri::async_runtime::spawn(async move {
        let client = match http_client() {
            Ok(client) => client,
            Err(error) => {
                set_status(&worker, format!("Webhook client unavailable: {error}")).await;
                return;
            }
        };
        // Each job runs in its own task: a receiver that is slow or failing must
        // not hold up messages for other accounts or later messages.
        while let Some(job) = rx.recv().await {
            let worker = worker.clone();
            let client = client.clone();
            tauri::async_runtime::spawn(async move {
                deliver_job(&worker, &client, job).await;
            });
        }
    });
}

async fn set_status(app: &tauri::AppHandle, status: impl Into<String>) {
    let desktop = app.state::<Desktop>();
    *desktop.webhooks.status.lock().await = status.into();
}

async fn deliver_job(app: &tauri::AppHandle, client: &reqwest::Client, mut job: Job) {
    let desktop = app.state::<Desktop>();
    // The receipt ledger is read and rewritten around every attempt, so two jobs
    // for one account must not overlap. Different accounts still run in parallel.
    let lock = {
        let mut accounts = desktop
            .webhooks
            .accounts
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        accounts
            .entry(format!("{}|{}", job.server_id, job.account))
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };
    let _account = lock.lock().await;
    loop {
        match deliver_once(app, client, &job).await {
            Ok(()) => return,
            Err(reason) => {
                if job.attempt + 1 >= MAX_ATTEMPTS {
                    set_status(app, format!("Webhook delivery failed: {reason}")).await;
                    return;
                }
                job.attempt += 1;
                set_status(
                    app,
                    format!(
                        "Webhook delivery retrying ({}/{}): {reason}",
                        job.attempt, MAX_ATTEMPTS
                    ),
                )
                .await;
                tokio::time::sleep(Duration::from_secs(2u64.pow(u32::from(job.attempt)))).await;
            }
        }
    }
}

/// Makes one delivery attempt. A `Ok` result means the job is settled: either
/// delivered, already recorded, or no longer matching the active webhook.
async fn deliver_once(
    app: &tauri::AppHandle,
    client: &reqwest::Client,
    job: &Job,
) -> Result<(), String> {
    let desktop = app.state::<Desktop>();
    let url = {
        let inner = desktop.inner.lock().await;
        if !inner.config.webhook_active() {
            return Ok(());
        }
        let Some(active) = inner.active.as_ref() else {
            return Ok(());
        };
        if active.connection.server_id.as_deref() != Some(job.server_id.as_str())
            || active.connection.id != job.connection_id
        {
            return Ok(());
        }
        inner.config.webhook_url.clone().unwrap_or_default()
    };
    let Ok(endpoint) = config::webhook_endpoint(&url) else {
        set_status(app, "Webhook URL is invalid").await;
        return Ok(());
    };
    let base = match desktop.config_file.parent() {
        Some(path) => path.to_path_buf(),
        None => {
            set_status(app, "Cannot locate webhook state").await;
            return Ok(());
        }
    };
    let Ok(path) = ledger_path(&base, &job.server_id, &job.account) else {
        set_status(app, "Cannot locate webhook state").await;
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        let _ = wechat_platform::private_dir(parent);
    }
    let mut ledger = match Ledger::load(&path) {
        Ok(ledger) => ledger,
        Err(error) => {
            set_status(app, format!("Cannot read webhook state: {error}")).await;
            return Ok(());
        }
    };
    if ledger.contains(&job.message_id) {
        return Ok(());
    }
    let body = json!({
        "type": "message.committed",
        "accountId": job.account,
        "connectionId": job.connection_id,
        "serverId": job.server_id,
        "cursor": job.cursor,
        "message": job.message,
        "sentAt": chrono::Utc::now().to_rfc3339(),
    });
    // Hold a request slot only while the HTTP call runs, never across a retry sleep.
    let Ok(permit) = desktop.webhooks.in_flight.clone().acquire_owned().await else {
        return Err("Webhook delivery stopped".to_string());
    };
    let result = client
        .post(endpoint)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::USER_AGENT, "agent-wechat-desktop-webhook")
        .json(&body)
        .send()
        .await;
    drop(permit);
    match result {
        Ok(response) if response.status().is_success() => {
            if let Err(error) = ledger.record(&path, &job.message_id, &job.cursor) {
                set_status(
                    app,
                    format!("Delivered, but could not record receipt: {error}"),
                )
                .await;
                return Ok(());
            }
            set_status(app, "Last webhook delivery succeeded").await;
            Ok(())
        }
        Ok(response) => Err(format!("Webhook responded with {}", response.status())),
        Err(error) => Err(format!("Webhook request failed: {error}")),
    }
}

/// Queues one live incoming message for webhook delivery without blocking the
/// notification listen loop.
pub async fn enqueue(
    app: &tauri::AppHandle,
    active: &Arc<Active>,
    account: &str,
    event: &Value,
    message: &Value,
) {
    let desktop = app.state::<Desktop>();
    let (server_id, connection_id) = {
        let inner = desktop.inner.lock().await;
        if inner
            .active
            .as_ref()
            .is_none_or(|current| !Arc::ptr_eq(active, current))
        {
            return;
        }
        (
            active.connection.server_id.clone().unwrap_or_default(),
            active.connection.id.clone(),
        )
    };
    if server_id.is_empty() {
        return;
    }
    let Some(message_id) = message["id"].as_str().filter(|value| !value.is_empty()) else {
        return;
    };
    if message["accountId"] != account || message["direction"] != "incoming" {
        return;
    }
    let Some(cursor) = event["cursor"].as_str().filter(|value| !value.is_empty()) else {
        return;
    };

    // Best-effort forward to the apps-service push-rules engine with a bounded
    // concurrency cap so bursts cannot flood apps-service or stall the listen loop.
    {
        static PUSH_RULES_IN_FLIGHT: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> =
            std::sync::OnceLock::new();
        let sem = PUSH_RULES_IN_FLIGHT
            .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT)));
        if let Ok(permit) = sem.clone().try_acquire_owned() {
            let forward_app = app.clone();
            let forward_server = server_id.clone();
            let forward_account = account.to_string();
            let forward_message_id = message_id.to_string();
            let forward_cursor = cursor.to_string();
            let forward_message = message.clone();
            tauri::async_runtime::spawn(async move {
                let _permit = permit;
                forward_to_push_rules(
                    &forward_app,
                    &forward_server,
                    &forward_account,
                    &forward_message_id,
                    &forward_cursor,
                    &forward_message,
                )
                .await;
            });
        }
    }

    // The legacy single-URL webhook stays gated on its own setting.
    {
        let inner = desktop.inner.lock().await;
        if !inner.config.webhook_active() {
            return;
        }
    }

    let job = Job {
        account: account.into(),
        server_id,
        connection_id,
        cursor: cursor.into(),
        message_id: message_id.into(),
        message: message.clone(),
        attempt: 0,
    };
    let sender = desktop
        .webhooks
        .tx
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let Some(tx) = sender else {
        *desktop.webhooks.status.lock().await = "Webhook worker is not ready".into();
        return;
    };
    match tx.try_send(job) {
        Ok(()) => {}
        Err(mpsc::error::TrySendError::Full(_)) => {
            *desktop.webhooks.status.lock().await =
                "Webhook queue is full; newer messages were dropped".into();
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {
            *desktop.webhooks.status.lock().await = "Webhook worker stopped".into();
        }
    }
}

fn remote_from_config(cfg: &config::Config) -> Option<(String, Option<String>)> {
    cfg.apps_service_endpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|ep| (ep.to_string(), cfg.apps_service_token.clone()))
}

/// Builds the compact deliver request for the apps-service push-rules engine.
fn push_rules_deliver_request(
    server_id: &str,
    account: &str,
    message_id: &str,
    cursor: &str,
    message: &Value,
) -> AppsServiceRequest {
    let body = json!({
        "serverId": server_id,
        "accountId": account,
        "messageId": message_id,
        "cursor": cursor,
        "message": message,
    });
    AppsServiceRequest {
        method: "POST".to_string(),
        path: "/v1/apps/push-rules/deliver".to_string(),
        body: Some(body.to_string()),
    }
}

/// Best-effort forward of one live incoming message to the apps-service
/// push-rules engine. It runs in the background and swallows every error, so a
/// missing or failing apps-service can never block or kill the legacy webhook
/// loop or the notification listen loop.
async fn forward_to_push_rules(
    app: &tauri::AppHandle,
    server_id: &str,
    account: &str,
    message_id: &str,
    cursor: &str,
    message: &Value,
) {
    let desktop = app.state::<Desktop>();
    let remote = {
        let inner = desktop.inner.lock().await;
        remote_from_config(&inner.config)
    };
    if remote.is_none() && !desktop.apps_service.local_active().await {
        return;
    }
    let request = push_rules_deliver_request(server_id, account, message_id, cursor, message);
    let _ = desktop.apps_service.forward(remote, request).await;
}

pub async fn status(desktop: &Desktop) -> String {
    desktop.webhooks.status.lock().await.clone()
}

#[tauri::command]
pub async fn webhook_settings(
    state: State<'_, Desktop>,
    enabled: Option<bool>,
    url: Option<String>,
) -> Result<Value, String> {
    if enabled.is_some() || url.is_some() {
        let url = url.map(|url| {
            let trimmed = url.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        });
        state
            .change_config(|config| {
                if let Some(enabled) = enabled {
                    config.webhook_enabled = enabled;
                }
                if let Some(url) = &url {
                    config.webhook_url = url.clone();
                }
                Ok(())
            })
            .await
            .map_err(|error| error.to_string())?;
    }
    let inner = state.inner.lock().await;
    Ok(json!({
        "enabled": inner.config.webhook_enabled,
        "url": inner.config.webhook_url,
        "active": inner.config.webhook_active(),
        "status": status(&state).await,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ledger_records_each_message_once() {
        let directory = wechat_platform::private_tempdir("desktop-webhook-ledger-").unwrap();
        let path = directory.path().join("ledger.json");
        let mut ledger = Ledger::default();
        ledger.record(&path, "m1", "1").unwrap();
        ledger.record(&path, "m1", "2").unwrap();
        ledger.record(&path, "m2", "3").unwrap();
        let reloaded = Ledger::load(&path).unwrap();
        assert!(reloaded.contains("m1"));
        assert!(reloaded.contains("m2"));
        assert_eq!(reloaded.seen.len(), 2);
        assert_eq!(reloaded.cursor, "3");
    }

    #[test]
    fn http_client_builds_with_locked_down_policy() {
        assert!(http_client().is_ok());
    }

    #[test]
    fn push_rules_deliver_request_serializes_compact_payload() {
        let message = json!({
            "id": "msg-1",
            "accountId": "acc",
            "direction": "incoming",
            "threadId": "g@chatroom",
            "body": "hello"
        });
        let request = push_rules_deliver_request("srv", "acc", "msg-1", "c-9", &message);
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/v1/apps/push-rules/deliver");
        let body: Value = serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
        assert_eq!(body["serverId"], "srv");
        assert_eq!(body["accountId"], "acc");
        assert_eq!(body["messageId"], "msg-1");
        assert_eq!(body["cursor"], "c-9");
        assert_eq!(body["message"]["body"], "hello");
    }
}
