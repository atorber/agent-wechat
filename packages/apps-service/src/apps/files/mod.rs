//! The Files app: indexes every file shared across chats, exposes a per-chat
//! side panel and a full-page Workplace hub, and records where a file has been
//! permanently archived on the local device.
//!
//! Ingestion is decoupled from the panel: the shared `/v1/apps/indexer/ingest`
//! endpoint fans one batch out to every registered [`IndexerSink`], and this
//! module's [`FilesIndexerSink`] persists those rows into `files_items`.

use crate::core::{
    app::{AppContext, AppManifest, AppModule, Migration},
    error::ApiError,
    indexer::{IndexerSink, IngestFileRecord, RecalledMessageRef},
};
use axum::{routing::get, Router};
use rusqlite::{params, Connection};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

mod routes;
#[cfg(test)]
mod tests;

const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    sql: r#"
CREATE TABLE IF NOT EXISTS files_items (
  id                TEXT PRIMARY KEY,
  server_id         TEXT NOT NULL DEFAULT '',
  account_id        TEXT NOT NULL,
  thread_id         TEXT NOT NULL,
  message_id        TEXT NOT NULL,
  server_msg_id     TEXT,
  file_name         TEXT NOT NULL,
  file_ext          TEXT NOT NULL DEFAULT '',
  category          TEXT NOT NULL DEFAULT 'other',
  file_size         INTEGER,
  sender_id         TEXT,
  sender_name       TEXT,
  direction         TEXT NOT NULL DEFAULT 'incoming',
  message_at        INTEGER NOT NULL,
  is_starred        INTEGER NOT NULL DEFAULT 0,
  is_archived       INTEGER NOT NULL DEFAULT 0,
  archive_rel_path  TEXT,
  is_recalled       INTEGER NOT NULL DEFAULT 0,
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_files_items_unique_msg
  ON files_items (server_id, account_id, thread_id, message_id);
CREATE INDEX IF NOT EXISTS idx_files_items_scope_time
  ON files_items (server_id, account_id, message_at DESC);
CREATE INDEX IF NOT EXISTS idx_files_items_thread_time
  ON files_items (server_id, account_id, thread_id, message_at DESC);
"#,
}];

pub struct FilesApp;

impl AppModule for FilesApp {
    fn id(&self) -> &'static str {
        "files"
    }

    fn manifest(&self) -> AppManifest {
        AppManifest {
            id: "files",
            name: "Files",
            version: "0.1.0",
        }
    }

    fn migrations(&self) -> &'static [Migration] {
        MIGRATIONS
    }

    fn router(&self, ctx: AppContext) -> Router {
        Router::new()
            .route("/items", get(routes::list_items))
            .route("/items/{id}", axum::routing::patch(routes::update_item))
            .route("/stats", get(routes::stats))
            .with_state(ctx)
    }

    fn indexer_sink(&self) -> Option<Arc<dyn IndexerSink>> {
        Some(Arc::new(FilesIndexerSink))
    }
}

/// Persists files and recall propagation during `/v1/apps/indexer/ingest`.
pub struct FilesIndexerSink;

/// Lowercased extension of a file name without its dot, or empty when none.
pub(crate) fn file_ext(file_name: &str) -> String {
    match file_name.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// The Files category an extension belongs to.
pub(crate) fn category_for_ext(ext: &str) -> &'static str {
    match ext {
        "doc" | "docx" | "txt" | "md" | "rtf" | "odt" => "document",
        "xls" | "xlsx" | "csv" | "ods" | "numbers" => "spreadsheet",
        "ppt" | "pptx" | "key" | "odp" => "presentation",
        "pdf" => "pdf",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" => "archive",
        _ => "other",
    }
}

pub(crate) fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl IndexerSink for FilesIndexerSink {
    fn ingest_files(
        &self,
        conn: &Connection,
        server_id: &str,
        account_id: &str,
        files: &[IngestFileRecord],
    ) -> Result<usize, ApiError> {
        let now = now_millis();
        let mut upserted = 0usize;
        for file in files {
            let ext = file_ext(&file.file_name);
            let category = category_for_ext(&ext);
            let changed = conn.execute(
                "INSERT INTO files_items (\
                   id, server_id, account_id, thread_id, message_id, server_msg_id, file_name, \
                   file_ext, category, file_size, sender_id, sender_name, direction, message_at, \
                   is_starred, is_archived, archive_rel_path, is_recalled, created_at, updated_at \
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, \
                   0, 0, NULL, ?15, ?16, ?17) \
                 ON CONFLICT(server_id, account_id, thread_id, message_id) DO UPDATE SET \
                   server_msg_id = excluded.server_msg_id, \
                   file_name = excluded.file_name, \
                   file_ext = excluded.file_ext, \
                   category = excluded.category, \
                   file_size = excluded.file_size, \
                   sender_id = excluded.sender_id, \
                   sender_name = excluded.sender_name, \
                   direction = excluded.direction, \
                   message_at = excluded.message_at, \
                   is_recalled = excluded.is_recalled, \
                   updated_at = excluded.updated_at",
                params![
                    Uuid::new_v4().to_string(),
                    server_id,
                    account_id,
                    file.thread_id,
                    file.message_id,
                    file.server_msg_id,
                    file.file_name,
                    ext,
                    category,
                    file.file_size,
                    file.sender_id,
                    file.sender_name,
                    file.direction,
                    file.message_at,
                    i64::from(file.is_recalled),
                    now,
                    now,
                ],
            )?;
            upserted += changed;
        }
        Ok(upserted)
    }

    fn mark_recalled(
        &self,
        conn: &Connection,
        server_id: &str,
        account_id: &str,
        recalled: &[RecalledMessageRef],
    ) -> Result<usize, ApiError> {
        let now = now_millis();
        let mut marked = 0usize;
        for reference in recalled {
            marked += conn.execute(
                "UPDATE files_items \
                 SET is_recalled = 1, updated_at = ?1 \
                 WHERE server_id = ?2 AND account_id = ?3 AND thread_id = ?4 AND message_id = ?5",
                params![
                    now,
                    server_id,
                    account_id,
                    reference.thread_id,
                    reference.message_id,
                ],
            )?;
        }
        Ok(marked)
    }
}
