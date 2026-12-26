//! Background todo-reminder poller.
//!
//! Every 30 seconds it asks the bundled `apps-service` for todos whose reminder
//! time has arrived, posts one native notification for each, then acknowledges
//! it so the same reminder is never delivered twice. In local mode it only
//! polls while the service is already running, so this loop never boots the
//! sidecar on its own; when the service is down or unreachable the poll fails
//! silently and simply waits for the next tick.

use crate::{apps_service::AppsServiceRequest, config, Desktop};
use anyhow::{bail, Result};
use serde::Deserialize;
use std::{
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::Manager;
use tauri_plugin_notification::NotificationExt;
use tokio_util::sync::CancellationToken;

/// How often the desktop checks for due reminders.
const POLL_INTERVAL: Duration = Duration::from_secs(30);
/// The longest todo text a notification shows, so a very long todo never makes
/// an oversized OS notification.
const MAX_NOTIFY_CHARS: usize = 160;
const REMINDER_TITLE: &str = "Todo reminder";

/// The shared cancellation token; `start` is called once at app startup, so a
/// `OnceLock` keeps the cancel path reachable from `RunEvent::Exit`.
static CANCEL: OnceLock<CancellationToken> = OnceLock::new();

/// Starts the polling loop. Safe to call once at app startup.
pub fn start(app: tauri::AppHandle) {
    let cancel = CancellationToken::new();
    let _ = CANCEL.set(cancel.clone());
    tauri::async_runtime::spawn(async move {
        run_loop(app, cancel).await;
    });
}

/// Cancels the polling loop; safe to call from `RunEvent::Exit`.
pub fn cancel_now() {
    if let Some(cancel) = CANCEL.get() {
        cancel.cancel();
    }
}

/// One todo returned by `/v1/apps/todo/due-reminders`, with only the fields the
/// poller needs. Unknown fields are ignored.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DueTodo {
    id: String,
    server_id: String,
    account_id: String,
    thread_id: String,
    text: String,
}

#[derive(Deserialize)]
struct DueRemindersEnvelope {
    items: Vec<DueTodo>,
}

async fn run_loop(app: tauri::AppHandle, cancel: CancellationToken) {
    let mut ticker = tokio::time::interval(POLL_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = ticker.tick() => {
                let _ = poll_once(&app).await;
            }
        }
    }
}

async fn poll_once(app: &tauri::AppHandle) -> Result<()> {
    let desktop = app.state::<Desktop>();
    let (remote, notifications_enabled) = {
        let inner = desktop.inner.lock().await;
        (
            remote_from_config(&inner.config),
            inner.config.notifications_enabled,
        )
    };
    if !notifications_enabled || (remote.is_none() && !desktop.apps_service.local_active().await) {
        return Ok(());
    }

    let response = desktop
        .apps_service
        .forward(
            remote.clone(),
            AppsServiceRequest {
                method: "GET".to_string(),
                path: due_reminders_path(now_millis()),
                body: None,
            },
        )
        .await?;
    if response.status != 200 {
        return Ok(());
    }
    let items = parse_due_reminders(&response.body)?;
    for item in items {
        show_and_ack(app, &desktop, remote.clone(), item).await;
    }
    Ok(())
}

async fn show_and_ack(
    app: &tauri::AppHandle,
    desktop: &Desktop,
    remote: Option<(String, Option<String>)>,
    item: DueTodo,
) {
    let (title, body) = notification_text(&item);
    if show_reminder(app, &title, &body).is_err() {
        // Leave it unacknowledged so the next poll tries again.
        return;
    }
    let _ = ack_reminder(desktop, remote, &item).await;
}

fn show_reminder(app: &tauri::AppHandle, title: &str, body: &str) -> Result<()> {
    app.notification()
        .builder()
        .title(title)
        .body(body)
        .show()?;
    Ok(())
}

async fn ack_reminder(
    desktop: &Desktop,
    remote: Option<(String, Option<String>)>,
    item: &DueTodo,
) -> Result<()> {
    let response = desktop
        .apps_service
        .forward(
            remote,
            AppsServiceRequest {
                method: "POST".to_string(),
                path: ack_reminder_path(item),
                body: None,
            },
        )
        .await?;
    if response.status != 200 {
        bail!("ack-reminder returned status {}", response.status);
    }
    Ok(())
}

fn remote_from_config(cfg: &config::Config) -> Option<(String, Option<String>)> {
    cfg.apps_service_endpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|ep| (ep.to_string(), cfg.apps_service_token.clone()))
}

fn due_reminders_path(now_ms: i64) -> String {
    format!("/v1/apps/todo/due-reminders?now={now_ms}")
}

fn ack_reminder_path(item: &DueTodo) -> String {
    format!(
        "/v1/apps/todo/items/{}/ack-reminder?serverId={}&accountId={}&threadId={}",
        encode_query_component(&item.id),
        encode_query_component(&item.server_id),
        encode_query_component(&item.account_id),
        encode_query_component(&item.thread_id),
    )
}

fn parse_due_reminders(body: &str) -> Result<Vec<DueTodo>> {
    let envelope: DueRemindersEnvelope = serde_json::from_str(body)?;
    Ok(envelope.items)
}

fn notification_text(item: &DueTodo) -> (String, String) {
    let body = if item.text.chars().count() <= MAX_NOTIFY_CHARS {
        item.text.clone()
    } else {
        item.text.chars().take(MAX_NOTIFY_CHARS).collect()
    };
    (REMINDER_TITLE.to_string(), body)
}

fn encode_query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn due_todo(text: &str) -> DueTodo {
        DueTodo {
            id: "id-1".to_string(),
            server_id: "srv".to_string(),
            account_id: "acc".to_string(),
            thread_id: "g@chatroom".to_string(),
            text: text.to_string(),
        }
    }

    #[test]
    fn builds_due_reminders_path() {
        assert_eq!(
            due_reminders_path(1_700_000_000_000),
            "/v1/apps/todo/due-reminders?now=1700000000000"
        );
    }

    #[test]
    fn ack_reminder_path_encodes_the_scope() {
        let path = ack_reminder_path(&due_todo("t"));
        assert_eq!(
            path,
            "/v1/apps/todo/items/id-1/ack-reminder?serverId=srv&accountId=acc&threadId=g%40chatroom"
        );
    }

    #[test]
    fn parses_due_reminders_envelope() {
        let body = r#"{"items":[{"id":"i1","serverId":"s","accountId":"a","threadId":"t","text":"do it","priority":"high"}]}"#;
        let items = parse_due_reminders(body).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "i1");
        assert_eq!(items[0].text, "do it");
    }

    #[test]
    fn notification_text_caps_long_todos() {
        let long = "x".repeat(400);
        let (title, body) = notification_text(&due_todo(&long));
        assert_eq!(title, REMINDER_TITLE);
        assert_eq!(body.chars().count(), MAX_NOTIFY_CHARS);
    }

    #[test]
    fn query_component_encodes_reserved_bytes() {
        assert_eq!(encode_query_component("@chatroom"), "%40chatroom");
        assert_eq!(encode_query_component("a b"), "a%20b");
        assert_eq!(encode_query_component("abc-._~"), "abc-._~");
    }
}
