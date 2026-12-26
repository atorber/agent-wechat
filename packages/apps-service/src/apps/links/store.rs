//! SQLite persistence and [`IndexerSink`] implementation for the Links app.

use super::normalize::{normalize_url, SourceKind};
use crate::core::{
    app::Migration,
    error::ApiError,
    indexer::{IndexerSink, IngestLinkRecord, RecalledMessageRef},
};
use rusqlite::{params, types::Value, Connection, Row};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    sql: r#"
CREATE TABLE IF NOT EXISTS links_items (
  id             TEXT PRIMARY KEY,
  server_id      TEXT NOT NULL DEFAULT '',
  account_id     TEXT NOT NULL,
  thread_id      TEXT NOT NULL,
  message_id     TEXT NOT NULL,
  url            TEXT NOT NULL,
  normalized_url TEXT NOT NULL,
  domain         TEXT NOT NULL DEFAULT '',
  source_kind    TEXT NOT NULL DEFAULT 'web_link',
  title          TEXT NOT NULL DEFAULT '',
  description    TEXT,
  account_name   TEXT,
  sender_id      TEXT,
  sender_name    TEXT,
  message_at     INTEGER NOT NULL,
  is_read        INTEGER NOT NULL DEFAULT 0,
  is_starred     INTEGER NOT NULL DEFAULT 0,
  tags_json      TEXT NOT NULL DEFAULT '[]',
  ai_summary     TEXT,
  is_recalled    INTEGER NOT NULL DEFAULT 0,
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_links_items_unique_msg_url
  ON links_items (server_id, account_id, thread_id, message_id, normalized_url);
CREATE INDEX IF NOT EXISTS idx_links_items_scope_time
  ON links_items (server_id, account_id, message_at DESC);
CREATE INDEX IF NOT EXISTS idx_links_items_thread_time
  ON links_items (server_id, account_id, thread_id, message_at DESC);
"#,
}];

pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_LIMIT: usize = 200;
const MAX_TAGS: usize = 20;
const MAX_TAG_LEN: usize = 40;
const MAX_TITLE_LEN: usize = 500;

/// Stored link item returned by `/v1/apps/links` endpoints.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinkItem {
    pub id: String,
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub message_id: String,
    pub url: String,
    pub normalized_url: String,
    pub domain: String,
    pub source_kind: SourceKind,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
    pub message_at: i64,
    pub is_read: bool,
    pub is_starred: bool,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai_summary: Option<String>,
    pub is_recalled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Filter parameters for listing links with keyset pagination.
#[derive(Clone, Debug)]
pub struct ListLinksParams {
    pub server_id: String,
    pub account_id: String,
    pub thread_id: Option<String>,
    pub source_kind: Option<SourceKind>,
    pub unread_only: bool,
    pub starred: Option<bool>,
    pub tag: Option<String>,
    pub query: Option<String>,
    pub include_recalled: bool,
    pub cursor: Option<(i64, String)>,
    pub limit: usize,
}

/// Fields allowed in `PATCH /v1/apps/links/items/{id}`.
#[derive(Clone, Debug)]
pub struct UpdateLinkPatch {
    pub is_read: Option<bool>,
    pub is_starred: Option<bool>,
    pub tags: Option<Vec<String>>,
    pub title: Option<String>,
}

pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn encode_cursor(message_at: i64, id: &str) -> String {
    format!("{message_at}:{id}")
}

pub fn decode_cursor(raw: &str) -> Result<(i64, String), ApiError> {
    let trimmed = raw.trim();
    let Some((ts, id)) = trimmed.split_once(':') else {
        return Err(ApiError::bad_request("invalid cursor"));
    };
    let message_at = ts
        .parse::<i64>()
        .map_err(|_| ApiError::bad_request("invalid cursor"))?;
    if id.is_empty() {
        return Err(ApiError::bad_request("invalid cursor"));
    }
    Ok((message_at, id.to_string()))
}

pub fn sanitize_tags(tags: Vec<String>) -> Result<Vec<String>, ApiError> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for tag in tags {
        let trimmed = tag.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.chars().count() > MAX_TAG_LEN {
            return Err(ApiError::bad_request(format!(
                "tag exceeds {MAX_TAG_LEN} characters"
            )));
        }
        if seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
        if out.len() > MAX_TAGS {
            return Err(ApiError::bad_request(format!(
                "at most {MAX_TAGS} tags are allowed"
            )));
        }
    }
    Ok(out)
}

pub fn sanitize_title(title: String) -> Result<String, ApiError> {
    let trimmed = title.trim().to_string();
    if trimmed.chars().count() > MAX_TITLE_LEN {
        return Err(ApiError::bad_request(format!(
            "title exceeds {MAX_TITLE_LEN} characters"
        )));
    }
    Ok(trimmed)
}

fn normalize_opt(value: Option<&str>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out
}

const SELECT_COLS: &str = "\
id, server_id, account_id, thread_id, message_id, url, normalized_url, domain, source_kind, \
title, description, account_name, sender_id, sender_name, message_at, is_read, is_starred, \
tags_json, ai_summary, is_recalled, created_at, updated_at";

fn map_row(row: &Row<'_>) -> rusqlite::Result<LinkItem> {
    let source_kind_raw: String = row.get(8)?;
    let tags_json: String = row.get(17)?;
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    Ok(LinkItem {
        id: row.get(0)?,
        server_id: row.get(1)?,
        account_id: row.get(2)?,
        thread_id: row.get(3)?,
        message_id: row.get(4)?,
        url: row.get(5)?,
        normalized_url: row.get(6)?,
        domain: row.get(7)?,
        source_kind: SourceKind::parse(&source_kind_raw).unwrap_or(SourceKind::WebLink),
        title: row.get(9)?,
        description: row.get(10)?,
        account_name: row.get(11)?,
        sender_id: row.get(12)?,
        sender_name: row.get(13)?,
        message_at: row.get(14)?,
        is_read: row.get::<_, i64>(15)? != 0,
        is_starred: row.get::<_, i64>(16)? != 0,
        tags,
        ai_summary: row.get(18)?,
        is_recalled: row.get::<_, i64>(19)? != 0,
        created_at: row.get(20)?,
        updated_at: row.get(21)?,
    })
}

/// Indexer sink that persists ingested link records and recall updates into `links_items`.
pub struct LinksIndexerSink;

impl IndexerSink for LinksIndexerSink {
    fn ingest_links(
        &self,
        conn: &Connection,
        server_id: &str,
        account_id: &str,
        links: &[IngestLinkRecord],
    ) -> Result<usize, ApiError> {
        let now = now_millis();
        let mut count = 0usize;
        let mut stmt = conn.prepare_cached(
            "INSERT INTO links_items ( \
               id, server_id, account_id, thread_id, message_id, url, normalized_url, domain, \
               source_kind, title, description, account_name, sender_id, sender_name, message_at, \
               is_read, is_starred, tags_json, ai_summary, is_recalled, created_at, updated_at \
             ) VALUES ( \
               ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, \
               ?9, ?10, ?11, ?12, ?13, ?14, ?15, \
               0, 0, '[]', NULL, ?16, ?17, ?18 \
             ) \
             ON CONFLICT(server_id, account_id, thread_id, message_id, normalized_url) \
             DO UPDATE SET \
               url = excluded.url, \
               domain = CASE WHEN excluded.domain != '' THEN excluded.domain ELSE links_items.domain END, \
               source_kind = excluded.source_kind, \
               title = CASE WHEN links_items.title = '' AND excluded.title != '' THEN excluded.title ELSE links_items.title END, \
               description = COALESCE(NULLIF(excluded.description, ''), links_items.description), \
               account_name = COALESCE(NULLIF(excluded.account_name, ''), links_items.account_name), \
               sender_id = COALESCE(NULLIF(excluded.sender_id, ''), links_items.sender_id), \
               sender_name = COALESCE(NULLIF(excluded.sender_name, ''), links_items.sender_name), \
               message_at = excluded.message_at, \
               is_recalled = MAX(links_items.is_recalled, excluded.is_recalled), \
               updated_at = excluded.updated_at",
        )?;

        for record in links {
            let thread_id = record.thread_id.trim();
            let message_id = record.message_id.trim();
            let raw_url = record.url.trim();
            if thread_id.is_empty() || message_id.is_empty() || raw_url.is_empty() {
                return Err(ApiError::bad_request(
                    "link record requires threadId, messageId, and url",
                ));
            }

            let normalized = normalize_url(raw_url);
            let source_kind = match normalized.source_kind {
                SourceKind::WechatArticle | SourceKind::OnlineDoc => normalized.source_kind,
                SourceKind::WebLink => record
                    .source_kind
                    .as_deref()
                    .and_then(SourceKind::parse)
                    .unwrap_or(SourceKind::WebLink),
            };
            let title = record.title.trim();
            let description = normalize_opt(record.description.as_deref());
            let account_name = normalize_opt(record.account_name.as_deref());
            let sender_id = normalize_opt(record.sender_id.as_deref());
            let sender_name = normalize_opt(record.sender_name.as_deref());
            let id = Uuid::new_v4().to_string();

            stmt.execute(params![
                id,
                server_id,
                account_id,
                thread_id,
                message_id,
                raw_url,
                normalized.normalized_url,
                normalized.domain,
                source_kind.as_str(),
                title,
                description,
                account_name,
                sender_id,
                sender_name,
                record.message_at,
                i64::from(record.is_recalled),
                now,
                now,
            ])?;
            count += 1;
        }
        Ok(count)
    }

    fn mark_recalled(
        &self,
        conn: &Connection,
        server_id: &str,
        account_id: &str,
        recalled: &[RecalledMessageRef],
    ) -> Result<usize, ApiError> {
        let now = now_millis();
        let mut updated = 0usize;
        let mut stmt = conn.prepare_cached(
            "UPDATE links_items \
             SET is_recalled = 1, updated_at = ?1 \
             WHERE server_id = ?2 AND account_id = ?3 AND thread_id = ?4 AND message_id = ?5 \
               AND is_recalled = 0",
        )?;
        for item in recalled {
            let thread_id = item.thread_id.trim();
            let message_id = item.message_id.trim();
            if thread_id.is_empty() || message_id.is_empty() {
                continue;
            }
            updated += stmt.execute(params![now, server_id, account_id, thread_id, message_id])?;
        }
        Ok(updated)
    }
}

pub fn list_items(
    conn: &Connection,
    filter: &ListLinksParams,
) -> Result<(Vec<LinkItem>, Option<String>), ApiError> {
    let mut clauses = vec!["server_id = ?".to_string(), "account_id = ?".to_string()];
    let mut values: Vec<Value> = vec![
        Value::Text(filter.server_id.clone()),
        Value::Text(filter.account_id.clone()),
    ];

    if !filter.include_recalled {
        clauses.push("is_recalled = 0".to_string());
    }
    if let Some(ref thread_id) = filter.thread_id {
        clauses.push("thread_id = ?".to_string());
        values.push(Value::Text(thread_id.clone()));
    }
    if let Some(kind) = filter.source_kind {
        clauses.push("source_kind = ?".to_string());
        values.push(Value::Text(kind.as_str().to_string()));
    }
    if filter.unread_only {
        clauses.push("is_read = 0".to_string());
    }
    if let Some(starred) = filter.starred {
        clauses.push("is_starred = ?".to_string());
        values.push(Value::Integer(i64::from(starred)));
    }
    if let Some(ref tag) = filter.tag {
        clauses.push(
            "EXISTS (SELECT 1 FROM json_each(links_items.tags_json) WHERE value = ?)".to_string(),
        );
        values.push(Value::Text(tag.clone()));
    }
    if let Some(ref q) = filter.query {
        let pattern = format!("%{}%", escape_like(q));
        clauses.push(
            "(title LIKE ? ESCAPE '\\' OR COALESCE(description, '') LIKE ? ESCAPE '\\' \
              OR url LIKE ? ESCAPE '\\' OR domain LIKE ? ESCAPE '\\' \
              OR COALESCE(account_name, '') LIKE ? ESCAPE '\\' \
              OR COALESCE(sender_name, '') LIKE ? ESCAPE '\\' \
              OR COALESCE(ai_summary, '') LIKE ? ESCAPE '\\')"
                .to_string(),
        );
        for _ in 0..7 {
            values.push(Value::Text(pattern.clone()));
        }
    }
    if let Some((cursor_at, ref cursor_id)) = filter.cursor {
        clauses.push("(message_at < ? OR (message_at = ? AND id < ?))".to_string());
        values.push(Value::Integer(cursor_at));
        values.push(Value::Integer(cursor_at));
        values.push(Value::Text(cursor_id.clone()));
    }

    let fetch_limit = filter.limit.clamp(1, MAX_LIMIT) + 1;
    values.push(Value::Integer(fetch_limit as i64));

    let sql = format!(
        "SELECT {SELECT_COLS} FROM links_items \
         WHERE {} \
         ORDER BY message_at DESC, id DESC \
         LIMIT ?",
        clauses.join(" AND ")
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(values), map_row)?;
    let mut items = Vec::with_capacity(fetch_limit);
    for row in rows {
        items.push(row?);
    }

    let next_cursor = if items.len() > filter.limit {
        items.truncate(filter.limit);
        items
            .last()
            .map(|last| encode_cursor(last.message_at, &last.id))
    } else {
        None
    };

    Ok((items, next_cursor))
}

pub fn get_item(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    id: &str,
) -> Result<LinkItem, ApiError> {
    let sql = format!(
        "SELECT {SELECT_COLS} FROM links_items \
         WHERE id = ?1 AND server_id = ?2 AND account_id = ?3"
    );
    let mut stmt = conn.prepare(&sql)?;
    stmt.query_row(params![id, server_id, account_id], map_row)
        .map_err(|err| match err {
            rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("link not found"),
            other => ApiError::from(other),
        })
}

pub fn update_item(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    id: &str,
    patch: UpdateLinkPatch,
) -> Result<LinkItem, ApiError> {
    let mut current = get_item(conn, server_id, account_id, id)?;
    if let Some(is_read) = patch.is_read {
        current.is_read = is_read;
    }
    if let Some(is_starred) = patch.is_starred {
        current.is_starred = is_starred;
    }
    if let Some(tags) = patch.tags {
        current.tags = tags;
    }
    if let Some(title) = patch.title {
        current.title = title;
    }
    current.updated_at = now_millis();
    let tags_json = serde_json::to_string(&current.tags)
        .map_err(|err| ApiError::internal(format!("serialize tags: {err}")))?;

    conn.execute(
        "UPDATE links_items \
         SET is_read = ?1, is_starred = ?2, tags_json = ?3, title = ?4, updated_at = ?5 \
         WHERE id = ?6 AND server_id = ?7 AND account_id = ?8",
        params![
            i64::from(current.is_read),
            i64::from(current.is_starred),
            tags_json,
            current.title,
            current.updated_at,
            current.id,
            current.server_id,
            current.account_id,
        ],
    )?;
    Ok(current)
}

pub fn save_summary(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    id: &str,
    summary: String,
) -> Result<LinkItem, ApiError> {
    let mut current = get_item(conn, server_id, account_id, id)?;
    current.ai_summary = Some(summary);
    current.updated_at = now_millis();
    conn.execute(
        "UPDATE links_items \
         SET ai_summary = ?1, updated_at = ?2 \
         WHERE id = ?3 AND server_id = ?4 AND account_id = ?5",
        params![
            current.ai_summary,
            current.updated_at,
            current.id,
            current.server_id,
            current.account_id,
        ],
    )?;
    Ok(current)
}
