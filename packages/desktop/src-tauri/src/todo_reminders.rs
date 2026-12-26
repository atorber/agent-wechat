//! Background todo and Work Circle follow-up reminder poller.
//!
//! Every 30 seconds it asks the bundled `apps-service` for todos whose reminder
//! time has arrived and for Work Circle chats whose follow-up date has passed,
//! posts one native notification for each, then acknowledges it so the same
//! reminder is never delivered twice. In local mode it only polls while the
//! service is already running, so this loop never boots the sidecar on its own;
//! when the service is down or unreachable the poll fails silently and simply
//! waits for the next tick.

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

/// One Work Circle chat returned by `/v1/apps/context/due-followups`, with only
/// the fields the poller needs. Unknown fields are ignored.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DueFollowup {
    server_id: String,
    account_id: String,
    thread_id: String,
    display_name: String,
    company: String,
    pinned_note: String,
}

#[derive(Deserialize)]
struct DueFollowupsEnvelope {
    items: Vec<DueFollowup>,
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

    let now = now_millis();
    if let Ok(response) = desktop
        .apps_service
        .forward(
            remote.clone(),
            AppsServiceRequest {
                method: "GET".to_string(),
                path: due_reminders_path(now),
                body: None,
            },
        )
        .await
    {
        if response.status == 200 {
            for item in parse_due_reminders(&response.body)? {
                show_and_ack(app, &desktop, remote.clone(), item).await;
            }
        }
    }
    poll_followups(app, &desktop, remote, now).await
}

/// Reminds about every Work Circle chat whose follow-up date has passed and has
/// not been acknowledged yet. An older `apps-service` without the Context app
/// answers 404, which is skipped silently.
async fn poll_followups(
    app: &tauri::AppHandle,
    desktop: &Desktop,
    remote: Option<(String, Option<String>)>,
    now: i64,
) -> Result<()> {
    let response = desktop
        .apps_service
        .forward(
            remote.clone(),
            AppsServiceRequest {
                method: "GET".to_string(),
                path: due_followups_path(now),
                body: None,
            },
        )
        .await?;
    if response.status != 200 {
        return Ok(());
    }
    for item in parse_due_followups(&response.body)? {
        show_and_ack_followup(app, desktop, remote.clone(), item).await;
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

async fn show_and_ack_followup(
    app: &tauri::AppHandle,
    desktop: &Desktop,
    remote: Option<(String, Option<String>)>,
    item: DueFollowup,
) {
    let (title, body) = followup_notification_text(&item);
    if show_reminder(app, &title, &body).is_err() {
        // Leave it unacknowledged so the next poll tries again.
        return;
    }
    let _ = ack_followup(desktop, remote, &item).await;
}

async fn ack_followup(
    desktop: &Desktop,
    remote: Option<(String, Option<String>)>,
    item: &DueFollowup,
) -> Result<()> {
    let response = desktop
        .apps_service
        .forward(
            remote,
            AppsServiceRequest {
                method: "POST".to_string(),
                path: ack_followup_path(item),
                body: None,
            },
        )
        .await?;
    if response.status != 200 {
        bail!("ack-followup returned status {}", response.status);
    }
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

fn due_followups_path(now_ms: i64) -> String {
    format!("/v1/apps/context/due-followups?now={now_ms}")
}

fn ack_followup_path(item: &DueFollowup) -> String {
    format!(
        "/v1/apps/context/work-circle/{}/ack-followup?serverId={}&accountId={}",
        encode_query_component(&item.thread_id),
        encode_query_component(&item.server_id),
        encode_query_component(&item.account_id),
    )
}

fn parse_due_reminders(body: &str) -> Result<Vec<DueTodo>> {
    let envelope: DueRemindersEnvelope = serde_json::from_str(body)?;
    Ok(envelope.items)
}

fn parse_due_followups(body: &str) -> Result<Vec<DueFollowup>> {
    let envelope: DueFollowupsEnvelope = serde_json::from_str(body)?;
    Ok(envelope.items)
}

/// The follow-up notification: the chat (and its company) as the title's body,
/// and the pinned note when the user wrote one.
fn followup_notification_text(item: &DueFollowup) -> (String, String) {
    let title = crate::i18n::text("followupReminderTitle");
    let name = item.display_name.trim();
    let company = item.company.trim();
    let note = item.pinned_note.trim();
    let mut body = if name.is_empty() {
        item.thread_id.trim().to_string()
    } else if company.is_empty() {
        name.to_string()
    } else {
        format!("{name} · {company}")
    };
    if !note.is_empty() {
        let note: String = note.chars().take(MAX_NOTIFY_CHARS).collect();
        body.push_str(": ");
        body.push_str(&note);
    }
    (title, body)
}

fn notification_text(item: &DueTodo) -> (String, String) {
    let body = if item.text.chars().count() <= MAX_NOTIFY_CHARS {
        item.text.clone()
    } else {
        item.text.chars().take(MAX_NOTIFY_CHARS).collect()
    };
    (crate::i18n::text("todoReminderTitle"), body)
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

    fn due_followup() -> DueFollowup {
        DueFollowup {
            server_id: "srv".to_string(),
            account_id: "acc".to_string(),
            thread_id: "g@chatroom".to_string(),
            display_name: "Zhang".to_string(),
            company: "Acme".to_string(),
            pinned_note: "Send the quote".to_string(),
        }
    }

    #[test]
    fn builds_due_followups_path() {
        assert_eq!(
            due_followups_path(1_700_000_000_000),
            "/v1/apps/context/due-followups?now=1700000000000"
        );
    }

    #[test]
    fn ack_followup_path_encodes_the_scope() {
        assert_eq!(
            ack_followup_path(&due_followup()),
            "/v1/apps/context/work-circle/g%40chatroom/ack-followup?serverId=srv&accountId=acc"
        );
    }

    #[test]
    fn parses_due_followups_envelope() {
        let body = r#"{"items":[{"serverId":"s","accountId":"a","threadId":"t","kind":"direct","displayName":"Zhang","company":"Acme","stage":"quoting","pinnedNote":"note","nextFollowupAt":1,"createdAt":1,"updatedAt":1}]}"#;
        let items = parse_due_followups(body).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].thread_id, "t");
        assert_eq!(items[0].display_name, "Zhang");
        assert_eq!(items[0].pinned_note, "note");
    }

    #[test]
    fn followup_notification_text_names_the_chat_and_caps_the_note() {
        let (title, body) = followup_notification_text(&due_followup());
        assert_eq!(title, crate::i18n::text_in("en", "followupReminderTitle"));
        assert_eq!(body, "Zhang · Acme: Send the quote");

        let long = DueFollowup {
            display_name: String::new(),
            company: String::new(),
            pinned_note: "x".repeat(400),
            ..due_followup()
        };
        let (_, body) = followup_notification_text(&long);
        assert_eq!(
            body.chars().count(),
            MAX_NOTIFY_CHARS + "g@chatroom: ".chars().count()
        );
    }

    #[test]
    fn notification_text_caps_long_todos() {
        let long = "x".repeat(400);
        let (title, body) = notification_text(&due_todo(&long));
        assert_eq!(title, crate::i18n::text_in("en", "todoReminderTitle"));
        assert_eq!(body.chars().count(), MAX_NOTIFY_CHARS);
    }

    #[test]
    fn query_component_encodes_reserved_bytes() {
        assert_eq!(encode_query_component("@chatroom"), "%40chatroom");
        assert_eq!(encode_query_component("a b"), "a%20b");
        assert_eq!(encode_query_component("abc-._~"), "abc-._~");
    }
}
