//! The notes app: `/v1/apps/notes/items...`.
//!
//! A note belongs to one account and one conversation (`thread_id`); the
//! placeholder thread id `__workplace__` marks a note written directly in the
//! Workplace so it shows there along with every chat's notes. Notes carry an
//! optional source message so the UI can jump back to the message they were
//! saved from, and a SQLite FTS5 index for full-text search with a LIKE
//! fallback for CJK substrings FTS5 cannot tokenize.

use crate::core::{
    app::{AppContext, AppManifest, AppModule, Migration},
    error::ApiError,
    scope::AppScope,
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    sql: r#"
CREATE TABLE IF NOT EXISTS notes_items (
  id                TEXT PRIMARY KEY,
  server_id         TEXT NOT NULL DEFAULT '',
  account_id        TEXT NOT NULL,
  thread_id         TEXT NOT NULL,
  title             TEXT NOT NULL DEFAULT '',
  content_md        TEXT NOT NULL DEFAULT '',
  tags_json         TEXT NOT NULL DEFAULT '[]',
  pinned            INTEGER NOT NULL DEFAULT 0,
  source_message_id TEXT,
  source_excerpt    TEXT,
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_notes_items_scope_updated
  ON notes_items (server_id, account_id, thread_id, pinned DESC, updated_at DESC);

CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(
  title,
  content_md,
  source_excerpt,
  content='notes_items',
  content_rowid='rowid'
);

CREATE TRIGGER IF NOT EXISTS notes_ai AFTER INSERT ON notes_items BEGIN
  INSERT INTO notes_fts(rowid, title, content_md, source_excerpt)
  VALUES (new.rowid, new.title, new.content_md, COALESCE(new.source_excerpt, ''));
END;

CREATE TRIGGER IF NOT EXISTS notes_ad AFTER DELETE ON notes_items BEGIN
  INSERT INTO notes_fts(notes_fts, rowid, title, content_md, source_excerpt)
  VALUES ('delete', old.rowid, old.title, old.content_md, COALESCE(old.source_excerpt, ''));
END;

CREATE TRIGGER IF NOT EXISTS notes_au AFTER UPDATE ON notes_items BEGIN
  INSERT INTO notes_fts(notes_fts, rowid, title, content_md, source_excerpt)
  VALUES ('delete', old.rowid, old.title, old.content_md, COALESCE(old.source_excerpt, ''));
  INSERT INTO notes_fts(rowid, title, content_md, source_excerpt)
  VALUES (new.rowid, new.title, new.content_md, COALESCE(new.source_excerpt, ''));
END;
"#,
}];

const MAX_TITLE_CHARS: usize = 200;
const MAX_CONTENT_CHARS: usize = 200_000;
const MAX_EXCERPT_CHARS: usize = 1_000;
const MAX_TAGS: usize = 20;
const MAX_TAG_CHARS: usize = 32;

/// The columns read back into a [`NoteItem`], in `map_row`'s named order.
const NOTE_COLS: &str = "id, server_id, account_id, thread_id, title, content_md, \
     tags_json, pinned, source_message_id, source_excerpt, created_at, updated_at";

pub struct NotesApp;

impl AppModule for NotesApp {
    fn id(&self) -> &'static str {
        "notes"
    }

    fn manifest(&self) -> AppManifest {
        AppManifest {
            id: "notes",
            name: "Notes",
            version: "0.1.0",
        }
    }

    fn migrations(&self) -> &'static [Migration] {
        MIGRATIONS
    }

    fn router(&self, ctx: AppContext) -> Router {
        Router::new()
            .route("/items", get(list_items).post(create_note))
            .route(
                "/items/{id}",
                get(get_note).patch(update_note).delete(delete_note),
            )
            .with_state(ctx)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NoteItem {
    pub id: String,
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub title: String,
    pub content_md: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub pinned: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_excerpt: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ListResponse {
    items: Vec<NoteItem>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NoteResponse {
    item: NoteItem,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListNotesQuery {
    #[serde(default)]
    server_id: String,
    account_id: String,
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    q: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateNoteRequest {
    #[serde(default)]
    server_id: String,
    account_id: String,
    thread_id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    content_md: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    source_message_id: Option<String>,
    #[serde(default)]
    source_excerpt: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateNoteRequest {
    #[serde(default)]
    server_id: String,
    account_id: String,
    thread_id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    content_md: Option<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    pinned: Option<bool>,
}

/// How a free-text note search is executed.
enum SearchClause {
    Fts(String),
    Like(String),
}

impl SearchClause {
    /// A safe FTS5 expression when the query is plain ASCII words, or a
    /// substring pattern when it has punctuation or non-ASCII (CJK) text that
    /// the FTS5 tokenizer cannot partial-match.
    fn from_query(query: &str) -> Self {
        if is_plain_ascii(query) {
            let expr = fts5_match(query);
            if !expr.is_empty() {
                return Self::Fts(expr);
            }
        }
        Self::Like(format!("%{}%", escape_like(query)))
    }
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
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

fn truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        value.to_string()
    } else {
        value.chars().take(max_chars).collect()
    }
}

fn normalize_tags(tags: Vec<String>) -> Vec<String> {
    let mut seen = Vec::new();
    for tag in tags {
        let trimmed = tag.trim().to_string();
        if trimmed.is_empty() || trimmed.chars().count() > MAX_TAG_CHARS {
            continue;
        }
        if !seen.contains(&trimmed) {
            seen.push(trimmed);
            if seen.len() >= MAX_TAGS {
                break;
            }
        }
    }
    seen
}

fn is_plain_ascii(query: &str) -> bool {
    query
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c.is_ascii_whitespace())
}

fn fts5_match(query: &str) -> String {
    query
        .split_whitespace()
        .filter_map(|token| {
            let cleaned: String = token
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect();
            if cleaned.is_empty() {
                None
            } else {
                Some(format!("{cleaned}*"))
            }
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn map_row(row: &Row<'_>) -> rusqlite::Result<NoteItem> {
    let tags_json: String = row.get("tags_json")?;
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    Ok(NoteItem {
        id: row.get("id")?,
        server_id: row.get("server_id")?,
        account_id: row.get("account_id")?,
        thread_id: row.get("thread_id")?,
        title: row.get("title")?,
        content_md: row.get("content_md")?,
        pinned: row.get::<_, i64>("pinned")? != 0,
        source_message_id: row.get("source_message_id")?,
        source_excerpt: row.get("source_excerpt")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        tags,
    })
}

fn select_note(
    conn: &Connection,
    id: &str,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
) -> rusqlite::Result<Option<NoteItem>> {
    let sql = format!(
        "SELECT {NOTE_COLS} FROM notes_items \
         WHERE id = ?1 AND server_id = ?2 AND account_id = ?3 AND thread_id = ?4"
    );
    conn.query_row(&sql, params![id, server_id, account_id, thread_id], map_row)
        .optional()
}

/// Read the notes of one scope, optionally narrowed by a tag or free-text
/// search. The FTS5 query runs first and falls back to a substring `LIKE` when
/// it finds nothing.
fn list_notes(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: Option<&str>,
    tag: Option<&str>,
    query: Option<&str>,
) -> rusqlite::Result<Vec<NoteItem>> {
    let Some(query) = query.map(str::trim).filter(|q| !q.is_empty()) else {
        return query_notes(conn, server_id, account_id, thread_id, tag, None);
    };
    match SearchClause::from_query(query) {
        SearchClause::Fts(expr) => {
            let found = query_notes(
                conn,
                server_id,
                account_id,
                thread_id,
                tag,
                Some(&SearchClause::Fts(expr)),
            )?;
            if !found.is_empty() {
                return Ok(found);
            }
            query_notes(
                conn,
                server_id,
                account_id,
                thread_id,
                tag,
                Some(&SearchClause::Like(format!("%{}%", escape_like(query)))),
            )
        }
        like @ SearchClause::Like(_) => {
            query_notes(conn, server_id, account_id, thread_id, tag, Some(&like))
        }
    }
}

fn query_notes(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: Option<&str>,
    tag: Option<&str>,
    search: Option<&SearchClause>,
) -> rusqlite::Result<Vec<NoteItem>> {
    let mut sql = format!("SELECT {NOTE_COLS} FROM notes_items");
    let mut conditions: Vec<String> = Vec::new();
    let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();

    if let Some(clause) = search {
        match clause {
            SearchClause::Fts(expr) => {
                conditions.push(
                    "rowid IN (SELECT rowid FROM notes_fts WHERE notes_fts MATCH ?)".to_string(),
                );
                args.push(Box::new(expr.clone()));
            }
            SearchClause::Like(pattern) => {
                conditions.push(
                    "(title LIKE ? ESCAPE '\\' OR content_md LIKE ? ESCAPE '\\' OR \
                     COALESCE(source_excerpt, '') LIKE ? ESCAPE '\\')"
                        .to_string(),
                );
                for _ in 0..3 {
                    args.push(Box::new(pattern.clone()));
                }
            }
        }
    }
    conditions.push("server_id = ?".to_string());
    args.push(Box::new(server_id.to_string()));
    conditions.push("account_id = ?".to_string());
    args.push(Box::new(account_id.to_string()));
    if let Some(thread_id) = thread_id {
        conditions.push("thread_id = ?".to_string());
        args.push(Box::new(thread_id.to_string()));
    }
    if let Some(tag) = tag {
        conditions.push(
            "EXISTS (SELECT 1 FROM json_each(notes_items.tags_json) WHERE json_each.value = ?)"
                .to_string(),
        );
        args.push(Box::new(tag.to_string()));
    }

    if !conditions.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&conditions.join(" AND "));
    }
    sql.push_str(" ORDER BY pinned DESC, updated_at DESC, rowid DESC");

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        rusqlite::params_from_iter(args.iter().map(|arg| arg.as_ref())),
        map_row,
    )?;
    rows.collect()
}

async fn list_items(
    State(ctx): State<AppContext>,
    Query(query): Query<ListNotesQuery>,
) -> Result<Json<ListResponse>, ApiError> {
    let server_id = query.server_id.trim().to_string();
    let account_id = query.account_id.trim().to_string();
    if account_id.is_empty() {
        return Err(ApiError::bad_request("accountId is required"));
    }
    let thread_id = normalize_optional(query.thread_id);
    let tag = normalize_optional(query.tag);
    let q = normalize_optional(query.q);
    let items = ctx
        .db
        .run(move |conn| {
            list_notes(
                conn,
                &server_id,
                &account_id,
                thread_id.as_deref(),
                tag.as_deref(),
                q.as_deref(),
            )
            .map_err(ApiError::from)
        })
        .await?;
    Ok(Json(ListResponse { items }))
}

async fn create_note(
    State(ctx): State<AppContext>,
    Json(body): Json<CreateNoteRequest>,
) -> Result<(StatusCode, Json<NoteResponse>), ApiError> {
    let scope = AppScope {
        server_id: body.server_id,
        account_id: body.account_id,
        thread_id: body.thread_id,
    }
    .normalized()?;
    let title = truncate_chars(body.title.trim(), MAX_TITLE_CHARS);
    let content_md = truncate_chars(&body.content_md, MAX_CONTENT_CHARS);
    let tags = normalize_tags(body.tags);
    let source_message_id = normalize_optional(body.source_message_id);
    let source_excerpt = normalize_optional(body.source_excerpt)
        .map(|excerpt| truncate_chars(&excerpt, MAX_EXCERPT_CHARS));
    let tags_json =
        serde_json::to_string(&tags).map_err(|err| ApiError::internal(err.to_string()))?;
    let now = now_millis();
    let item = NoteItem {
        id: Uuid::new_v4().to_string(),
        server_id: scope.server_id,
        account_id: scope.account_id,
        thread_id: scope.thread_id,
        title,
        content_md,
        tags,
        pinned: body.pinned,
        source_message_id,
        source_excerpt,
        created_at: now,
        updated_at: now,
    };
    let item = ctx
        .db
        .run(move |conn| {
            conn.execute(
                "INSERT INTO notes_items \
                 (id, server_id, account_id, thread_id, title, content_md, tags_json, \
                  pinned, source_message_id, source_excerpt, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    &item.id,
                    &item.server_id,
                    &item.account_id,
                    &item.thread_id,
                    &item.title,
                    &item.content_md,
                    &tags_json,
                    i64::from(item.pinned),
                    &item.source_message_id,
                    &item.source_excerpt,
                    item.created_at,
                    item.updated_at,
                ],
            )?;
            Ok(item)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(NoteResponse { item })))
}

async fn get_note(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
    Query(scope): Query<AppScope>,
) -> Result<Json<NoteResponse>, ApiError> {
    let scope = scope.normalized()?;
    let item = ctx
        .db
        .run(move |conn| {
            select_note(
                conn,
                &id,
                &scope.server_id,
                &scope.account_id,
                &scope.thread_id,
            )
            .map_err(ApiError::from)
        })
        .await?
        .ok_or_else(|| ApiError::not_found("note not found"))?;
    Ok(Json(NoteResponse { item }))
}

async fn update_note(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
    Json(body): Json<UpdateNoteRequest>,
) -> Result<Json<NoteResponse>, ApiError> {
    let scope = AppScope {
        server_id: body.server_id,
        account_id: body.account_id,
        thread_id: body.thread_id,
    }
    .normalized()?;
    if body.title.is_none()
        && body.content_md.is_none()
        && body.tags.is_none()
        && body.pinned.is_none()
    {
        return Err(ApiError::bad_request(
            "title, content, tags or pinned is required",
        ));
    }
    let next_title = body
        .title
        .map(|title| truncate_chars(title.trim(), MAX_TITLE_CHARS));
    let next_content = body
        .content_md
        .map(|content| truncate_chars(&content, MAX_CONTENT_CHARS));
    let next_tags = body.tags.map(normalize_tags);
    let item = ctx
        .db
        .run(move |conn| {
            let mut current = select_note(
                conn,
                &id,
                &scope.server_id,
                &scope.account_id,
                &scope.thread_id,
            )?
            .ok_or_else(|| ApiError::not_found("note not found"))?;
            if let Some(title) = next_title {
                current.title = title;
            }
            if let Some(content) = next_content {
                current.content_md = content;
            }
            if let Some(tags) = next_tags {
                current.tags = tags;
            }
            if let Some(pinned) = body.pinned {
                current.pinned = pinned;
            }
            current.updated_at = now_millis();
            let tags_json = serde_json::to_string(&current.tags)
                .map_err(|err| ApiError::internal(err.to_string()))?;
            conn.execute(
                "UPDATE notes_items \
                 SET title = ?1, content_md = ?2, tags_json = ?3, pinned = ?4, updated_at = ?5 \
                 WHERE id = ?6 AND server_id = ?7 AND account_id = ?8 AND thread_id = ?9",
                params![
                    &current.title,
                    &current.content_md,
                    &tags_json,
                    i64::from(current.pinned),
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
    Ok(Json(NoteResponse { item }))
}

async fn delete_note(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
    Query(scope): Query<AppScope>,
) -> Result<StatusCode, ApiError> {
    let scope = scope.normalized()?;
    let deleted = ctx
        .db
        .run(move |conn| {
            let count = conn.execute(
                "DELETE FROM notes_items \
                 WHERE id = ?1 AND server_id = ?2 AND account_id = ?3 AND thread_id = ?4",
                params![id, scope.server_id, scope.account_id, scope.thread_id],
            )?;
            Ok(count)
        })
        .await?;
    if deleted == 0 {
        return Err(ApiError::not_found("note not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests;
