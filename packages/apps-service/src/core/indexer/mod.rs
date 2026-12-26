//! Shared incremental indexer core for chat files and links.
//!
//! Owns the `indexer_thread_cursors` table and exposes `/v1/apps/indexer`:
//! - `POST /ingest` fans out one batch inside a single SQLite transaction to
//!   every registered [`IndexerSink`] (implemented separately by `Files` and
//!   `Links` so both apps stay decoupled).
//! - `GET /cursors` and `PUT /cursors` track per-thread backfill watermarks.

use crate::core::{app::Migration, db::DbPool, error::ApiError};
use axum::{
    extract::{Query, State},
    routing::{get, post},
    Json, Router,
};
use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

pub const CORE_INDEXER_APP_ID: &str = "core_indexer";

pub const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    sql: r#"
CREATE TABLE IF NOT EXISTS indexer_thread_cursors (
  server_id         TEXT NOT NULL DEFAULT '',
  account_id        TEXT NOT NULL,
  thread_id         TEXT NOT NULL,
  oldest_message_id TEXT,
  oldest_at         INTEGER,
  newest_at         INTEGER,
  backfill_complete INTEGER NOT NULL DEFAULT 0,
  updated_at        INTEGER NOT NULL,
  PRIMARY KEY (server_id, account_id, thread_id)
);
"#,
}];

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// File metadata record accepted by `POST /v1/apps/indexer/ingest`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IngestFileRecord {
    pub thread_id: String,
    pub message_id: String,
    #[serde(default)]
    pub server_msg_id: Option<String>,
    pub file_name: String,
    #[serde(default)]
    pub file_size: Option<i64>,
    #[serde(default)]
    pub sender_id: Option<String>,
    #[serde(default)]
    pub sender_name: Option<String>,
    #[serde(default = "default_direction")]
    pub direction: String,
    pub message_at: i64,
    #[serde(default)]
    pub is_recalled: bool,
}

/// Link metadata record accepted by `POST /v1/apps/indexer/ingest`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IngestLinkRecord {
    pub thread_id: String,
    pub message_id: String,
    pub url: String,
    #[serde(default)]
    pub source_kind: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub account_name: Option<String>,
    #[serde(default)]
    pub sender_id: Option<String>,
    #[serde(default)]
    pub sender_name: Option<String>,
    pub message_at: i64,
    #[serde(default)]
    pub is_recalled: bool,
}

/// Reference to a message whose recalled state should propagate to indexed rows.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecalledMessageRef {
    pub thread_id: String,
    pub message_id: String,
}

fn default_direction() -> String {
    "incoming".to_string()
}

/// Batch payload sent by live event taps or background history backfill.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IngestBatchRequest {
    #[serde(default)]
    pub server_id: String,
    pub account_id: String,
    #[serde(default)]
    pub files: Vec<IngestFileRecord>,
    #[serde(default)]
    pub links: Vec<IngestLinkRecord>,
    #[serde(default)]
    pub recalled_message_ids: Vec<RecalledMessageRef>,
}

/// Counts returned by `POST /v1/apps/indexer/ingest`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IngestBatchResponse {
    pub upserted_files: usize,
    pub upserted_links: usize,
    pub marked_recalled: usize,
}

/// Saved per-thread history backfill watermark.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCursorRecord {
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oldest_message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oldest_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub newest_at: Option<i64>,
    pub backfill_complete: bool,
    pub updated_at: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListCursorsQuery {
    #[serde(default)]
    pub server_id: String,
    pub account_id: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListCursorsResponse {
    pub cursors: Vec<ThreadCursorRecord>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertCursorRequest {
    #[serde(default)]
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    #[serde(default)]
    pub oldest_message_id: Option<String>,
    #[serde(default)]
    pub oldest_at: Option<i64>,
    #[serde(default)]
    pub newest_at: Option<i64>,
    #[serde(default)]
    pub backfill_complete: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertCursorResponse {
    pub cursor: ThreadCursorRecord,
}

/// Extension point allowing app modules to persist records during `/indexer/ingest`.
pub trait IndexerSink: Send + Sync {
    fn ingest_files(
        &self,
        _conn: &Connection,
        _server_id: &str,
        _account_id: &str,
        _files: &[IngestFileRecord],
    ) -> Result<usize, ApiError> {
        Ok(0)
    }

    fn ingest_links(
        &self,
        _conn: &Connection,
        _server_id: &str,
        _account_id: &str,
        _links: &[IngestLinkRecord],
    ) -> Result<usize, ApiError> {
        Ok(0)
    }

    fn mark_recalled(
        &self,
        _conn: &Connection,
        _server_id: &str,
        _account_id: &str,
        _recalled: &[RecalledMessageRef],
    ) -> Result<usize, ApiError> {
        Ok(0)
    }
}

#[derive(Clone)]
struct IndexerState {
    db: DbPool,
    sinks: Arc<Vec<Arc<dyn IndexerSink>>>,
}

/// Builds the `/v1/apps/indexer` router wired to the registered sinks.
pub fn router(db: DbPool, sinks: Vec<Arc<dyn IndexerSink>>) -> Router {
    let state = IndexerState {
        db,
        sinks: Arc::new(sinks),
    };
    Router::new()
        .route("/ingest", post(ingest))
        .route("/cursors", get(list_cursors).put(upsert_cursor))
        .with_state(state)
}

fn require_non_empty(value: &str, field: &str) -> Result<String, ApiError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request(format!("{field} is required")));
    }
    Ok(trimmed.to_string())
}

async fn ingest(
    State(state): State<IndexerState>,
    Json(req): Json<IngestBatchRequest>,
) -> Result<Json<IngestBatchResponse>, ApiError> {
    let server_id = req.server_id.trim().to_string();
    let account_id = require_non_empty(&req.account_id, "accountId")?;
    let sinks = state.sinks.clone();
    let files = req.files;
    let links = req.links;
    let recalled = req.recalled_message_ids;

    let response = state
        .db
        .run(move |conn| {
            let tx = conn.transaction()?;
            let mut upserted_files = 0usize;
            let mut upserted_links = 0usize;
            let mut marked_recalled = 0usize;
            for sink in sinks.iter() {
                if !files.is_empty() {
                    upserted_files += sink.ingest_files(&tx, &server_id, &account_id, &files)?;
                }
                if !links.is_empty() {
                    upserted_links += sink.ingest_links(&tx, &server_id, &account_id, &links)?;
                }
                if !recalled.is_empty() {
                    marked_recalled +=
                        sink.mark_recalled(&tx, &server_id, &account_id, &recalled)?;
                }
            }
            tx.commit()?;
            Ok(IngestBatchResponse {
                upserted_files,
                upserted_links,
                marked_recalled,
            })
        })
        .await?;

    Ok(Json(response))
}

fn map_cursor(row: &Row<'_>) -> rusqlite::Result<ThreadCursorRecord> {
    Ok(ThreadCursorRecord {
        server_id: row.get(0)?,
        account_id: row.get(1)?,
        thread_id: row.get(2)?,
        oldest_message_id: row.get(3)?,
        oldest_at: row.get(4)?,
        newest_at: row.get(5)?,
        backfill_complete: row.get::<_, i64>(6)? != 0,
        updated_at: row.get(7)?,
    })
}

async fn list_cursors(
    State(state): State<IndexerState>,
    Query(query): Query<ListCursorsQuery>,
) -> Result<Json<ListCursorsResponse>, ApiError> {
    let server_id = query.server_id.trim().to_string();
    let account_id = require_non_empty(&query.account_id, "accountId")?;

    let cursors = state
        .db
        .run(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT server_id, account_id, thread_id, oldest_message_id, oldest_at, newest_at, \
                        backfill_complete, updated_at \
                 FROM indexer_thread_cursors \
                 WHERE server_id = ?1 AND account_id = ?2 \
                 ORDER BY updated_at DESC, thread_id ASC",
            )?;
            let rows = stmt.query_map(params![server_id, account_id], map_cursor)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
        .await?;

    Ok(Json(ListCursorsResponse { cursors }))
}

async fn upsert_cursor(
    State(state): State<IndexerState>,
    Json(req): Json<UpsertCursorRequest>,
) -> Result<Json<UpsertCursorResponse>, ApiError> {
    let server_id = req.server_id.trim().to_string();
    let account_id = require_non_empty(&req.account_id, "accountId")?;
    let thread_id = require_non_empty(&req.thread_id, "threadId")?;
    let updated_at = now_millis();
    let record = ThreadCursorRecord {
        server_id,
        account_id,
        thread_id,
        oldest_message_id: req.oldest_message_id,
        oldest_at: req.oldest_at,
        newest_at: req.newest_at,
        backfill_complete: req.backfill_complete,
        updated_at,
    };
    let saved = record.clone();

    state
        .db
        .run(move |conn| {
            conn.execute(
                "INSERT INTO indexer_thread_cursors ( \
                   server_id, account_id, thread_id, oldest_message_id, oldest_at, newest_at, \
                   backfill_complete, updated_at \
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
                 ON CONFLICT(server_id, account_id, thread_id) DO UPDATE SET \
                   oldest_message_id = excluded.oldest_message_id, \
                   oldest_at = excluded.oldest_at, \
                   newest_at = excluded.newest_at, \
                   backfill_complete = excluded.backfill_complete, \
                   updated_at = excluded.updated_at",
                params![
                    saved.server_id,
                    saved.account_id,
                    saved.thread_id,
                    saved.oldest_message_id,
                    saved.oldest_at,
                    saved.newest_at,
                    if saved.backfill_complete { 1 } else { 0 },
                    saved.updated_at,
                ],
            )?;
            Ok(())
        })
        .await?;

    Ok(Json(UpsertCursorResponse { cursor: record }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use http_body_util::BodyExt;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    struct CountingSink;

    impl IndexerSink for CountingSink {
        fn ingest_files(
            &self,
            _conn: &Connection,
            _server_id: &str,
            _account_id: &str,
            files: &[IngestFileRecord],
        ) -> Result<usize, ApiError> {
            Ok(files.len())
        }

        fn ingest_links(
            &self,
            _conn: &Connection,
            _server_id: &str,
            _account_id: &str,
            links: &[IngestLinkRecord],
        ) -> Result<usize, ApiError> {
            Ok(links.len())
        }

        fn mark_recalled(
            &self,
            _conn: &Connection,
            _server_id: &str,
            _account_id: &str,
            recalled: &[RecalledMessageRef],
        ) -> Result<usize, ApiError> {
            Ok(recalled.len())
        }
    }

    async fn send_json(
        app: &Router,
        method: Method,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let builder = Request::builder().method(method).uri(uri);
        let req = match body {
            Some(value) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(value.to_string()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let parsed = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, parsed)
    }

    #[tokio::test]
    async fn cursors_crud_and_ingest_fanout() {
        let db = DbPool::open_in_memory().unwrap();
        db.apply_migrations(CORE_INDEXER_APP_ID, MIGRATIONS)
            .unwrap();
        let app = router(db, vec![Arc::new(CountingSink), Arc::new(CountingSink)]);

        let (status, _) = send_json(
            &app,
            Method::PUT,
            "/cursors",
            Some(json!({
                "serverId": "srv",
                "accountId": "acc",
                "threadId": "group@chatroom",
                "oldestMessageId": "msg-1",
                "oldestAt": 1000,
                "newestAt": 2000,
                "backfillComplete": false
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, listed) = send_json(
            &app,
            Method::GET,
            "/cursors?serverId=srv&accountId=acc",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(listed["cursors"].as_array().unwrap().len(), 1);
        assert_eq!(listed["cursors"][0]["oldestMessageId"], "msg-1");
        assert_eq!(listed["cursors"][0]["backfillComplete"], false);

        let (status, _) = send_json(
            &app,
            Method::PUT,
            "/cursors",
            Some(json!({
                "serverId": "srv",
                "accountId": "acc",
                "threadId": "group@chatroom",
                "oldestMessageId": "msg-0",
                "oldestAt": 500,
                "newestAt": 2500,
                "backfillComplete": true
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, listed) = send_json(
            &app,
            Method::GET,
            "/cursors?serverId=srv&accountId=acc",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(listed["cursors"].as_array().unwrap().len(), 1);
        assert_eq!(listed["cursors"][0]["backfillComplete"], true);
        assert_eq!(listed["cursors"][0]["oldestAt"], 500);

        let (status, ingested) = send_json(
            &app,
            Method::POST,
            "/ingest",
            Some(json!({
                "serverId": "srv",
                "accountId": "acc",
                "files": [{
                    "threadId": "t1",
                    "messageId": "m1",
                    "fileName": "spec.pdf",
                    "messageAt": 1234
                }],
                "links": [{
                    "threadId": "t1",
                    "messageId": "m2",
                    "url": "https://example.com",
                    "title": "Example",
                    "messageAt": 1235
                }],
                "recalledMessageIds": [{ "threadId": "t1", "messageId": "m0" }]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(ingested["upsertedFiles"], 2);
        assert_eq!(ingested["upsertedLinks"], 2);
        assert_eq!(ingested["markedRecalled"], 2);
    }

    #[tokio::test]
    async fn validates_required_fields() {
        let db = DbPool::open_in_memory().unwrap();
        db.apply_migrations(CORE_INDEXER_APP_ID, MIGRATIONS)
            .unwrap();
        let app = router(db, Vec::new());

        let (status, _) = send_json(
            &app,
            Method::POST,
            "/ingest",
            Some(json!({ "serverId": "srv", "accountId": "  " })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, _) = send_json(
            &app,
            Method::PUT,
            "/cursors",
            Some(json!({ "serverId": "srv", "accountId": "acc", "threadId": "" })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
