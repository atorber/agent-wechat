use crate::{
    apps::assistant::protocol::{AssistantEventKind, SessionStatus},
    core::{db::DbPool, error::ApiError, scope::AppScope},
};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const DEFAULT_SESSION_TITLE: &str = "New conversation";

const SESSION_COLS: &str = "id, dsh_session_id, server_id, account_id, thread_id, title, status, provider, model, cwd, turn_count, last_error, created_at, updated_at";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AssistantSession {
    pub id: String,
    pub dsh_session_id: String,
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub title: String,
    pub status: SessionStatus,
    pub provider: String,
    pub model: String,
    pub cwd: String,
    pub turn_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantTimelineEvent {
    pub session_id: String,
    pub seq: i64,
    pub kind: AssistantEventKind,
    pub payload: Value,
    pub created_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dsh_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn map_session(row: &Row<'_>) -> rusqlite::Result<AssistantSession> {
    let status_raw: String = row.get(6)?;
    Ok(AssistantSession {
        id: row.get(0)?,
        dsh_session_id: row.get(1)?,
        server_id: row.get(2)?,
        account_id: row.get(3)?,
        thread_id: row.get(4)?,
        title: row.get(5)?,
        status: SessionStatus::from_db(&status_raw),
        provider: row.get(7)?,
        model: row.get(8)?,
        cwd: row.get(9)?,
        turn_count: row.get(10)?,
        last_error: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

fn map_event(row: &Row<'_>) -> rusqlite::Result<AssistantTimelineEvent> {
    let kind_raw: String = row.get(2)?;
    let payload_raw: String = row.get(3)?;
    let payload = serde_json::from_str(&payload_raw).unwrap_or(Value::Null);
    Ok(AssistantTimelineEvent {
        session_id: row.get(0)?,
        seq: row.get(1)?,
        kind: AssistantEventKind::from_db(2, &kind_raw)?,
        payload,
        created_at: row.get(4)?,
    })
}

pub async fn list_sessions(
    db: &DbPool,
    server_id: String,
    account_id: String,
    thread_id: Option<String>,
) -> Result<Vec<AssistantSession>, ApiError> {
    db.run(move |conn| {
        let mut sessions = Vec::new();
        if let Some(tid) = thread_id {
            let sql = format!(
                "SELECT {SESSION_COLS} FROM assistant_sessions \
                 WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3 \
                 ORDER BY updated_at DESC, rowid DESC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![server_id, account_id, tid], map_session)?;
            for row in rows {
                sessions.push(row?);
            }
        } else {
            let sql = format!(
                "SELECT {SESSION_COLS} FROM assistant_sessions \
                 WHERE server_id = ?1 AND account_id = ?2 \
                 ORDER BY updated_at DESC, rowid DESC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![server_id, account_id], map_session)?;
            for row in rows {
                sessions.push(row?);
            }
        }
        Ok(sessions)
    })
    .await
}

pub async fn create_session(
    db: &DbPool,
    scope: AppScope,
    title: String,
    provider: String,
    model: String,
    cwd: String,
) -> Result<AssistantSession, ApiError> {
    let now = now_millis();
    let id = Uuid::new_v4().to_string();
    let dsh_session_id = format!("aw-{}", Uuid::new_v4());
    let session = AssistantSession {
        id,
        dsh_session_id,
        server_id: scope.server_id,
        account_id: scope.account_id,
        thread_id: scope.thread_id,
        title,
        status: SessionStatus::Idle,
        provider,
        model,
        cwd,
        turn_count: 0,
        last_error: None,
        created_at: now,
        updated_at: now,
    };
    let created = session.clone();
    db.run(move |conn| {
        conn.execute(
            "INSERT INTO assistant_sessions \
             (id, dsh_session_id, server_id, account_id, thread_id, title, status, provider, model, cwd, turn_count, last_error, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, NULL, ?11, ?12)",
            params![
                created.id,
                created.dsh_session_id,
                created.server_id,
                created.account_id,
                created.thread_id,
                created.title,
                created.status.as_str(),
                created.provider,
                created.model,
                created.cwd,
                created.created_at,
                created.updated_at,
            ],
        )?;
        Ok(created)
    })
    .await
}

pub async fn get_session_scoped(
    db: &DbPool,
    id: String,
    scope: AppScope,
) -> Result<AssistantSession, ApiError> {
    db.run(move |conn| {
        let sql = format!(
            "SELECT {SESSION_COLS} FROM assistant_sessions \
             WHERE id = ?1 AND server_id = ?2 AND account_id = ?3 AND thread_id = ?4"
        );
        let mut stmt = conn.prepare(&sql)?;
        stmt.query_row(
            params![id, scope.server_id, scope.account_id, scope.thread_id],
            map_session,
        )
        .map_err(|err| match err {
            rusqlite::Error::QueryReturnedNoRows => {
                ApiError::not_found("assistant session not found")
            }
            other => ApiError::from(other),
        })
    })
    .await
}

pub async fn delete_session_scoped(
    db: &DbPool,
    id: String,
    scope: AppScope,
) -> Result<bool, ApiError> {
    db.run(move |conn| {
        let deleted = conn.execute(
            "DELETE FROM assistant_sessions \
             WHERE id = ?1 AND server_id = ?2 AND account_id = ?3 AND thread_id = ?4",
            params![id, scope.server_id, scope.account_id, scope.thread_id],
        )?;
        Ok(deleted > 0)
    })
    .await
}

pub async fn set_session_status(
    db: &DbPool,
    session_id: String,
    status: SessionStatus,
    last_error: Option<String>,
) -> Result<(), ApiError> {
    let now = now_millis();
    db.run(move |conn| {
        conn.execute(
            "UPDATE assistant_sessions SET status = ?1, last_error = ?2, updated_at = ?3 WHERE id = ?4",
            params![status.as_str(), last_error, now, session_id],
        )?;
        Ok(())
    })
    .await
}

pub async fn list_running_session_ids(db: &DbPool) -> Result<Vec<String>, ApiError> {
    let running = SessionStatus::Running.as_str();
    db.run(move |conn| {
        let mut stmt = conn.prepare("SELECT id FROM assistant_sessions WHERE status = ?1")?;
        let rows = stmt.query_map(params![running], |row| row.get::<_, String>(0))?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row?);
        }
        Ok(ids)
    })
    .await
}

pub async fn mark_turn_started(
    db: &DbPool,
    session_id: String,
    scope: AppScope,
    new_title: Option<String>,
    provider: String,
    model: String,
) -> Result<AssistantSession, ApiError> {
    let now = now_millis();
    let running = SessionStatus::Running.as_str();
    db.run(move |conn| {
        // One statement claims the turn, so two requests for the same session
        // cannot both start one. The scope is part of the condition: a session
        // id from another account must not start a turn here.
        let changed = conn.execute(
            "UPDATE assistant_sessions \
             SET title = COALESCE(?1, title), status = ?2, provider = ?3, model = ?4, \
                 turn_count = turn_count + 1, last_error = NULL, updated_at = ?5 \
             WHERE id = ?6 AND server_id = ?7 AND account_id = ?8 AND thread_id = ?9 \
               AND status != ?2",
            params![
                new_title,
                running,
                provider,
                model,
                now,
                session_id,
                scope.server_id,
                scope.account_id,
                scope.thread_id,
            ],
        )?;
        if changed == 0 {
            // Either the session is already running a turn, or it is gone.
            // A database error here is neither, and must not read as 404.
            let exists = conn
                .query_row(
                    "SELECT 1 FROM assistant_sessions \
                     WHERE id = ?1 AND server_id = ?2 AND account_id = ?3 AND thread_id = ?4",
                    params![
                        session_id,
                        scope.server_id,
                        scope.account_id,
                        scope.thread_id,
                    ],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            return Err(if exists {
                ApiError::conflict("assistant session is already processing a message")
            } else {
                ApiError::not_found("assistant session not found")
            });
        }
        let sql = format!("SELECT {SESSION_COLS} FROM assistant_sessions WHERE id = ?1");
        let mut stmt = conn.prepare(&sql)?;
        stmt.query_row(params![session_id], map_session)
            .map_err(ApiError::from)
    })
    .await
}

/// Undo `mark_turn_started` for a turn whose first event could not be written.
///
/// `previous` is the session as it read before the claim and `claimed_turn_count`
/// the turn count the claim produced. Status, title, provider, model, turn
/// count and last error all go back to what `previous` had. The row is only
/// rewritten while it still shows exactly this claim (`running` with that turn
/// count), so a newer claim is never rolled back over; `false` says the claim
/// no longer matched.
pub async fn release_turn_claim(
    db: &DbPool,
    previous: AssistantSession,
    claimed_turn_count: i64,
    last_error: Option<String>,
) -> Result<bool, ApiError> {
    let now = now_millis();
    let idle = SessionStatus::Idle.as_str();
    let running = SessionStatus::Running.as_str();
    db.run(move |conn| {
        let changed = conn.execute(
            "UPDATE assistant_sessions \
             SET status = ?1, title = ?2, provider = ?3, model = ?4, \
                 turn_count = ?5, last_error = ?6, updated_at = ?7 \
             WHERE id = ?8 AND server_id = ?9 AND account_id = ?10 AND thread_id = ?11 \
               AND status = ?12 AND turn_count = ?13",
            params![
                idle,
                previous.title,
                previous.provider,
                previous.model,
                previous.turn_count,
                last_error,
                now,
                previous.id,
                previous.server_id,
                previous.account_id,
                previous.thread_id,
                running,
                claimed_turn_count,
            ],
        )?;
        Ok(changed == 1)
    })
    .await
}

pub async fn append_event(
    db: &DbPool,
    session_id: String,
    kind: AssistantEventKind,
    payload: Value,
) -> Result<AssistantTimelineEvent, ApiError> {
    let now = now_millis();
    let payload_json = serde_json::to_string(&payload)
        .map_err(|err| ApiError::internal(format!("serialize event payload: {err}")))?;
    db.run(move |conn| {
        let tx = conn.transaction()?;
        let next_seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM assistant_events WHERE session_id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT INTO assistant_events (session_id, seq, kind, payload_json, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![session_id, next_seq, kind.as_str(), payload_json, now],
        )?;
        tx.execute(
            "UPDATE assistant_sessions SET updated_at = ?1 WHERE id = ?2",
            params![now, session_id],
        )?;
        tx.commit()?;
        Ok(AssistantTimelineEvent {
            session_id,
            seq: next_seq,
            kind,
            payload,
            created_at: now,
        })
    })
    .await
}

pub async fn list_events_after(
    db: &DbPool,
    session_id: String,
    after_seq: i64,
) -> Result<Vec<AssistantTimelineEvent>, ApiError> {
    db.run(move |conn| {
        let mut stmt = conn.prepare(
            "SELECT session_id, seq, kind, payload_json, created_at \
             FROM assistant_events \
             WHERE session_id = ?1 AND seq > ?2 \
             ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map(params![session_id, after_seq], map_event)?;
        let mut events = Vec::new();
        for row in rows {
            events.push(row?);
        }
        Ok(events)
    })
    .await
}

pub async fn load_settings(db: &DbPool) -> Result<AssistantSettings, ApiError> {
    db.run(|conn| {
        let mut settings = AssistantSettings::default();
        let mut stmt = conn.prepare("SELECT key, value_json FROM assistant_settings")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (key, raw) = row?;
            let val: Option<String> = serde_json::from_str(&raw).ok().flatten();
            match key.as_str() {
                "dshPath" => settings.dsh_path = val,
                "provider" => settings.provider = val,
                "model" => settings.model = val,
                _ => {}
            }
        }
        Ok(settings)
    })
    .await
}

pub async fn save_settings(db: &DbPool, settings: &AssistantSettings) -> Result<(), ApiError> {
    let now = now_millis();
    let entries = [
        ("dshPath", settings.dsh_path.clone()),
        ("provider", settings.provider.clone()),
        ("model", settings.model.clone()),
    ];
    db.run(move |conn| {
        let tx = conn.transaction()?;
        for (key, value) in entries {
            let encoded = serde_json::to_string(&value)
                .map_err(|err| ApiError::internal(format!("serialize setting {key}: {err}")))?;
            tx.execute(
                "INSERT INTO assistant_settings (key, value_json, updated_at) \
                 VALUES (?1, ?2, ?3) \
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
                params![key, encoded, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    })
    .await
}
