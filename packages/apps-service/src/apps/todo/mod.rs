use crate::core::{
    app::{AppContext, AppManifest, AppModule, Migration},
    error::ApiError,
    scope::AppScope,
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{delete, get, patch, post},
    Json, Router,
};
use rusqlite::{params, Row};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: r#"
CREATE TABLE IF NOT EXISTS todo_items (
  id                 TEXT PRIMARY KEY,
  server_id          TEXT NOT NULL DEFAULT '',
  account_id         TEXT NOT NULL,
  thread_id          TEXT NOT NULL,
  text               TEXT NOT NULL,
  completed          INTEGER NOT NULL DEFAULT 0,
  source_message_id  TEXT,
  source_sender_name TEXT,
  created_at         INTEGER NOT NULL,
  updated_at         INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_todo_items_scope_created
  ON todo_items (server_id, account_id, thread_id, created_at DESC);

CREATE UNIQUE INDEX IF NOT EXISTS idx_todo_items_source_message
  ON todo_items (server_id, account_id, thread_id, source_message_id)
  WHERE source_message_id IS NOT NULL;
"#,
    },
    Migration {
        version: 2,
        sql: r#"
ALTER TABLE todo_items ADD COLUMN due_at INTEGER;
ALTER TABLE todo_items ADD COLUMN remind_at INTEGER;
ALTER TABLE todo_items ADD COLUMN reminded_at INTEGER;
ALTER TABLE todo_items ADD COLUMN priority TEXT NOT NULL DEFAULT 'normal';

CREATE INDEX IF NOT EXISTS idx_todo_items_due
  ON todo_items (server_id, account_id, completed, due_at);

CREATE INDEX IF NOT EXISTS idx_todo_items_reminders
  ON todo_items (completed, reminded_at, remind_at)
  WHERE remind_at IS NOT NULL AND reminded_at IS NULL;
"#,
    },
];

/// The urgency of a todo, shown as a colored badge in the panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoPriority {
    Low,
    #[default]
    Normal,
    High,
}

impl TodoPriority {
    fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
        }
    }

    fn from_db(value: &str) -> Self {
        match value {
            "low" => Self::Low,
            "high" => Self::High,
            _ => Self::Normal,
        }
    }
}

pub struct TodoApp;

impl AppModule for TodoApp {
    fn id(&self) -> &'static str {
        "todo"
    }

    fn manifest(&self) -> AppManifest {
        AppManifest {
            id: "todo",
            name: "Todo",
            version: "0.1.0",
        }
    }

    fn migrations(&self) -> &'static [Migration] {
        MIGRATIONS
    }

    fn router(&self, ctx: AppContext) -> Router {
        Router::new()
            .route("/items", get(list_items).post(create_item))
            .route("/items/completed", delete(clear_completed))
            .route("/items/{id}", patch(update_item).delete(delete_item))
            .route("/items/{id}/ack-reminder", post(ack_reminder))
            .route("/due-reminders", get(due_reminders))
            .with_state(ctx)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TodoItem {
    pub id: String,
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub text: String,
    pub completed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_sender_name: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remind_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reminded_at: Option<i64>,
    pub priority: TodoPriority,
}

#[derive(Serialize)]
struct ListResponse {
    items: Vec<TodoItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListTodosQuery {
    #[serde(default)]
    server_id: String,
    account_id: String,
    #[serde(default)]
    thread_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateTodoRequest {
    #[serde(default)]
    server_id: String,
    account_id: String,
    thread_id: String,
    text: String,
    #[serde(default)]
    source_message_id: Option<String>,
    #[serde(default)]
    source_sender_name: Option<String>,
    #[serde(default)]
    due_at: Option<i64>,
    #[serde(default)]
    remind_at: Option<i64>,
    #[serde(default)]
    priority: TodoPriority,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateTodoResponse {
    item: TodoItem,
    already_exists: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateTodoRequest {
    #[serde(default)]
    server_id: String,
    account_id: String,
    thread_id: String,
    #[serde(default)]
    completed: Option<bool>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_i64")]
    due_at: Option<Option<i64>>,
    #[serde(default, deserialize_with = "deserialize_optional_i64")]
    remind_at: Option<Option<i64>>,
    #[serde(default)]
    priority: Option<TodoPriority>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DueRemindersQuery {
    #[serde(default)]
    now: Option<i64>,
}

#[derive(Serialize)]
struct ItemResponse {
    item: TodoItem,
}

#[derive(Serialize)]
struct ClearCompletedResponse {
    deleted: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AckReminderResponse {
    acknowledged: bool,
    at: i64,
}

/// Reads `null` as "clear the field" and a value as "set it", while an omitted
/// field stays `None` so the caller can tell the three states apart.
fn deserialize_optional_i64<'de, D>(deserializer: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<i64>::deserialize(deserializer)?;
    Ok(Some(value))
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn map_row(row: &Row<'_>) -> rusqlite::Result<TodoItem> {
    let completed: i64 = row.get(5)?;
    let priority: String = row.get(13)?;
    Ok(TodoItem {
        id: row.get(0)?,
        server_id: row.get(1)?,
        account_id: row.get(2)?,
        thread_id: row.get(3)?,
        text: row.get(4)?,
        completed: completed != 0,
        source_message_id: row.get(6)?,
        source_sender_name: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        due_at: row.get(10)?,
        remind_at: row.get(11)?,
        reminded_at: row.get(12)?,
        priority: TodoPriority::from_db(&priority),
    })
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

const SELECT_COLS: &str = "id, server_id, account_id, thread_id, text, completed, \
     source_message_id, source_sender_name, created_at, updated_at, \
     due_at, remind_at, reminded_at, priority";

async fn list_items(
    State(ctx): State<AppContext>,
    Query(query): Query<ListTodosQuery>,
) -> Result<Json<ListResponse>, ApiError> {
    let server_id = query.server_id.trim().to_string();
    let account_id = query.account_id.trim().to_string();
    if account_id.is_empty() {
        return Err(ApiError::bad_request("accountId is required"));
    }
    let thread_id = normalize_optional(query.thread_id);
    let items = ctx
        .db
        .run(move |conn| {
            let mut items = Vec::new();
            if let Some(thread_id) = thread_id {
                let sql = format!(
                    "SELECT {SELECT_COLS} FROM todo_items \
                     WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3 \
                     ORDER BY created_at DESC, rowid DESC"
                );
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params![server_id, account_id, thread_id], map_row)?;
                for row in rows {
                    items.push(row?);
                }
            } else {
                let sql = format!(
                    "SELECT {SELECT_COLS} FROM todo_items \
                     WHERE server_id = ?1 AND account_id = ?2 \
                     ORDER BY created_at DESC, rowid DESC"
                );
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params![server_id, account_id], map_row)?;
                for row in rows {
                    items.push(row?);
                }
            }
            Ok(items)
        })
        .await?;
    Ok(Json(ListResponse { items }))
}

async fn create_item(
    State(ctx): State<AppContext>,
    Json(body): Json<CreateTodoRequest>,
) -> Result<(StatusCode, Json<CreateTodoResponse>), ApiError> {
    let scope = AppScope {
        server_id: body.server_id,
        account_id: body.account_id,
        thread_id: body.thread_id,
    }
    .normalized()?;
    let text = body.text.trim().to_string();
    if text.is_empty() {
        return Err(ApiError::bad_request("text is required"));
    }
    if text.chars().count() > 2000 {
        return Err(ApiError::bad_request("text exceeds 2000 characters"));
    }
    let source_message_id = normalize_optional(body.source_message_id);
    let source_sender_name = normalize_optional(body.source_sender_name);

    let (item, already_exists) = ctx
        .db
        .run(move |conn| {
            if let Some(ref msg_id) = source_message_id {
                let sql = format!(
                    "SELECT {SELECT_COLS} FROM todo_items \
                     WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3 AND source_message_id = ?4"
                );
                let mut stmt = conn.prepare(&sql)?;
                let existing = stmt
                    .query_row(
                        params![scope.server_id, scope.account_id, scope.thread_id, msg_id],
                        map_row,
                    )
                    .ok();
                if let Some(item) = existing {
                    return Ok((item, true));
                }
            }

            let now = now_millis();
            let item = TodoItem {
                id: Uuid::new_v4().to_string(),
                server_id: scope.server_id,
                account_id: scope.account_id,
                thread_id: scope.thread_id,
                text,
                completed: false,
                source_message_id,
                source_sender_name,
                created_at: now,
                updated_at: now,
                due_at: body.due_at,
                remind_at: body.remind_at,
                reminded_at: None,
                priority: body.priority,
            };
            conn.execute(
                "INSERT INTO todo_items \
                 (id, server_id, account_id, thread_id, text, completed, source_message_id, \
                  source_sender_name, created_at, updated_at, due_at, remind_at, reminded_at, priority) \
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8, ?9, ?10, ?11, NULL, ?12)",
                params![
                    &item.id,
                    &item.server_id,
                    &item.account_id,
                    &item.thread_id,
                    &item.text,
                    &item.source_message_id,
                    &item.source_sender_name,
                    item.created_at,
                    item.updated_at,
                    item.due_at,
                    item.remind_at,
                    item.priority.as_str(),
                ],
            )?;
            Ok((item, false))
        })
        .await?;

    let status = if already_exists {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((
        status,
        Json(CreateTodoResponse {
            item,
            already_exists,
        }),
    ))
}

async fn update_item(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
    Json(body): Json<UpdateTodoRequest>,
) -> Result<Json<ItemResponse>, ApiError> {
    let scope = AppScope {
        server_id: body.server_id,
        account_id: body.account_id,
        thread_id: body.thread_id,
    }
    .normalized()?;
    if body.completed.is_none()
        && body.text.is_none()
        && body.due_at.is_none()
        && body.remind_at.is_none()
        && body.priority.is_none()
    {
        return Err(ApiError::bad_request(
            "completed, text, dueAt, remindAt or priority is required",
        ));
    }
    let next_text = match body.text {
        Some(text) => {
            let trimmed = text.trim().to_string();
            if trimmed.is_empty() {
                return Err(ApiError::bad_request("text cannot be empty"));
            }
            if trimmed.chars().count() > 2000 {
                return Err(ApiError::bad_request("text exceeds 2000 characters"));
            }
            Some(trimmed)
        }
        None => None,
    };

    let item = ctx
        .db
        .run(move |conn| {
            let sql = format!(
                "SELECT {SELECT_COLS} FROM todo_items \
                 WHERE id = ?1 AND server_id = ?2 AND account_id = ?3 AND thread_id = ?4"
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut current = stmt
                .query_row(
                    params![id, scope.server_id, scope.account_id, scope.thread_id],
                    map_row,
                )
                .map_err(|err| match err {
                    rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("todo not found"),
                    other => ApiError::from(other),
                })?;

            if let Some(completed) = body.completed {
                current.completed = completed;
            }
            if let Some(text) = next_text {
                current.text = text;
            }
            if let Some(due_at) = body.due_at {
                current.due_at = due_at;
            }
            if let Some(remind_at) = body.remind_at {
                current.remind_at = remind_at;
                // Editing the reminder re-arms it so it can fire again.
                current.reminded_at = None;
            }
            if let Some(priority) = body.priority {
                current.priority = priority;
            }
            current.updated_at = now_millis();

            conn.execute(
                "UPDATE todo_items \
                 SET text = ?1, completed = ?2, due_at = ?3, remind_at = ?4, reminded_at = ?5, \
                     priority = ?6, updated_at = ?7 \
                 WHERE id = ?8 AND server_id = ?9 AND account_id = ?10 AND thread_id = ?11",
                params![
                    &current.text,
                    i64::from(current.completed),
                    current.due_at,
                    current.remind_at,
                    current.reminded_at,
                    current.priority.as_str(),
                    current.updated_at,
                    &current.id,
                    &current.server_id,
                    &current.account_id,
                    &current.thread_id,
                ],
            )?;
            Ok(current)
        })
        .await?;

    Ok(Json(ItemResponse { item }))
}

async fn delete_item(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
    Query(scope): Query<AppScope>,
) -> Result<StatusCode, ApiError> {
    let scope = scope.normalized()?;
    let deleted = ctx
        .db
        .run(move |conn| {
            let count = conn.execute(
                "DELETE FROM todo_items \
                 WHERE id = ?1 AND server_id = ?2 AND account_id = ?3 AND thread_id = ?4",
                params![id, scope.server_id, scope.account_id, scope.thread_id],
            )?;
            Ok(count)
        })
        .await?;
    if deleted == 0 {
        return Err(ApiError::not_found("todo not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn clear_completed(
    State(ctx): State<AppContext>,
    Query(scope): Query<AppScope>,
) -> Result<Json<ClearCompletedResponse>, ApiError> {
    let scope = scope.normalized()?;
    let deleted = ctx
        .db
        .run(move |conn| {
            let count = conn.execute(
                "DELETE FROM todo_items \
                 WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3 AND completed = 1",
                params![scope.server_id, scope.account_id, scope.thread_id],
            )?;
            Ok(count as u64)
        })
        .await?;
    Ok(Json(ClearCompletedResponse { deleted }))
}

async fn due_reminders(
    State(ctx): State<AppContext>,
    Query(query): Query<DueRemindersQuery>,
) -> Result<Json<ListResponse>, ApiError> {
    let now = query.now.unwrap_or_else(now_millis);
    let items = ctx
        .db
        .run(move |conn| {
            let sql = format!(
                "SELECT {SELECT_COLS} FROM todo_items \
                 WHERE completed = 0 AND remind_at IS NOT NULL AND remind_at <= ?1 \
                   AND reminded_at IS NULL \
                 ORDER BY remind_at ASC, rowid ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![now], map_row)?;
            let mut items = Vec::new();
            for row in rows {
                items.push(row?);
            }
            Ok(items)
        })
        .await?;
    Ok(Json(ListResponse { items }))
}

async fn ack_reminder(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
    Query(scope): Query<AppScope>,
) -> Result<Json<AckReminderResponse>, ApiError> {
    let scope = scope.normalized()?;
    let now = now_millis();
    let updated = ctx
        .db
        .run(move |conn| {
            let count = conn.execute(
                "UPDATE todo_items SET reminded_at = ?1, updated_at = ?2 \
                 WHERE id = ?3 AND server_id = ?4 AND account_id = ?5 AND thread_id = ?6",
                params![
                    now,
                    now,
                    id,
                    scope.server_id,
                    scope.account_id,
                    scope.thread_id
                ],
            )?;
            Ok(count)
        })
        .await?;
    if updated == 0 {
        return Err(ApiError::not_found("todo not found"));
    }
    Ok(Json(AckReminderResponse {
        acknowledged: true,
        at: now,
    }))
}

#[cfg(test)]
mod tests;
