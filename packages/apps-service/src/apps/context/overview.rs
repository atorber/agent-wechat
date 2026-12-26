//! One fast per-chat read that puts the top Todo, Files, Links and Notes rows
//! next to the Work Circle and Soul context of the same chat.
//!
//! The rows come from the other apps' own tables inside `apps.db`, so no extra
//! index or copy is kept. A table belonging to an app that is not mounted in
//! this router is simply reported as empty.

use crate::core::{error::ApiError, soul::ThreadSoulBundle};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;

/// How many rows of each kind the overview returns.
const TOP_N: i64 = 3;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TodoOverviewItem {
    pub id: String,
    pub text: String,
    pub completed: bool,
    pub priority: String,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_message_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileOverviewItem {
    pub id: String,
    pub message_id: String,
    pub file_name: String,
    pub file_ext: String,
    pub category: String,
    pub message_at: i64,
    pub is_starred: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinkOverviewItem {
    pub id: String,
    pub message_id: String,
    pub url: String,
    pub domain: String,
    pub source_kind: String,
    pub title: String,
    pub message_at: i64,
    pub is_read: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NoteOverviewItem {
    pub id: String,
    pub title: String,
    pub content_md: String,
    pub pinned: bool,
    pub updated_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_message_id: Option<String>,
}

/// Everything the Context panel shows for one chat, read in one go.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub work_circle: Option<crate::core::soul::WorkCircleItem>,
    pub soul: ThreadSoulBundle,
    pub group_members: Vec<crate::core::soul::ResolvedMemberPersona>,
    pub todos: Vec<TodoOverviewItem>,
    pub files: Vec<FileOverviewItem>,
    pub links: Vec<LinkOverviewItem>,
    pub notes: Vec<NoteOverviewItem>,
}

/// Whether a table exists in this database.
fn table_exists(conn: &Connection, name: &str) -> Result<bool, ApiError> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![name],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

fn map_todo(row: &Row<'_>) -> rusqlite::Result<TodoOverviewItem> {
    let completed: i64 = row.get(3)?;
    Ok(TodoOverviewItem {
        id: row.get(0)?,
        text: row.get(1)?,
        priority: row.get(2)?,
        completed: completed != 0,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
        due_at: row.get(6)?,
        source_message_id: row.get(7)?,
    })
}

fn map_file(row: &Row<'_>) -> rusqlite::Result<FileOverviewItem> {
    let starred: i64 = row.get(7)?;
    Ok(FileOverviewItem {
        id: row.get(0)?,
        message_id: row.get(1)?,
        file_name: row.get(2)?,
        file_ext: row.get(3)?,
        category: row.get(4)?,
        file_size: row.get(5)?,
        sender_name: row.get(6)?,
        is_starred: starred != 0,
        message_at: row.get(8)?,
    })
}

fn map_link(row: &Row<'_>) -> rusqlite::Result<LinkOverviewItem> {
    let is_read: i64 = row.get(7)?;
    Ok(LinkOverviewItem {
        id: row.get(0)?,
        message_id: row.get(1)?,
        url: row.get(2)?,
        domain: row.get(3)?,
        source_kind: row.get(4)?,
        title: row.get(5)?,
        sender_name: row.get(6)?,
        is_read: is_read != 0,
        message_at: row.get(8)?,
    })
}

fn map_note(row: &Row<'_>) -> rusqlite::Result<NoteOverviewItem> {
    let pinned: i64 = row.get(3)?;
    Ok(NoteOverviewItem {
        id: row.get(0)?,
        title: row.get(1)?,
        content_md: row.get(2)?,
        pinned: pinned != 0,
        source_message_id: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

/// The three soonest open todos of one chat: dated ones first, then the newest.
fn top_todos(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
) -> Result<Vec<TodoOverviewItem>, ApiError> {
    if !table_exists(conn, "todo_items")? {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT id, text, priority, completed, created_at, updated_at, due_at, source_message_id \
         FROM todo_items \
         WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3 AND completed = 0 \
         ORDER BY CASE WHEN due_at IS NULL THEN 1 ELSE 0 END ASC, due_at ASC, created_at DESC, rowid DESC \
         LIMIT ?4",
    )?;
    let rows = stmt.query_map(params![server_id, account_id, thread_id, TOP_N], map_todo)?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    Ok(items)
}

/// The three newest files shared in one chat, recalled ones excluded.
fn top_files(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
) -> Result<Vec<FileOverviewItem>, ApiError> {
    if !table_exists(conn, "files_items")? {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT id, message_id, file_name, file_ext, category, file_size, sender_name, \
                is_starred, message_at \
         FROM files_items \
         WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3 AND is_recalled = 0 \
         ORDER BY message_at DESC, id DESC \
         LIMIT ?4",
    )?;
    let rows = stmt.query_map(params![server_id, account_id, thread_id, TOP_N], map_file)?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    Ok(items)
}

/// The three newest links shared in one chat, recalled ones excluded.
fn top_links(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
) -> Result<Vec<LinkOverviewItem>, ApiError> {
    if !table_exists(conn, "links_items")? {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT id, message_id, url, domain, source_kind, title, sender_name, is_read, message_at \
         FROM links_items \
         WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3 AND is_recalled = 0 \
         ORDER BY message_at DESC, id DESC \
         LIMIT ?4",
    )?;
    let rows = stmt.query_map(params![server_id, account_id, thread_id, TOP_N], map_link)?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    Ok(items)
}

/// The three most relevant notes of one chat: pinned first, then the newest.
fn top_notes(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
) -> Result<Vec<NoteOverviewItem>, ApiError> {
    if !table_exists(conn, "notes_items")? {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT id, title, content_md, pinned, source_message_id, updated_at \
         FROM notes_items \
         WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3 \
         ORDER BY pinned DESC, updated_at DESC, rowid DESC \
         LIMIT ?4",
    )?;
    let rows = stmt.query_map(params![server_id, account_id, thread_id, TOP_N], map_note)?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    Ok(items)
}

/// Reads the Work Circle, Soul and top rows of every other app for one chat.
pub fn load_overview(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
) -> Result<Overview, ApiError> {
    let bundle = super::store::soul_bundle(conn, server_id, account_id, thread_id)?;
    let group_members = bundle.group_members.clone();
    Ok(Overview {
        work_circle: bundle.work_circle.clone(),
        soul: bundle,
        group_members,
        todos: top_todos(conn, server_id, account_id, thread_id)?,
        files: top_files(conn, server_id, account_id, thread_id)?,
        links: top_links(conn, server_id, account_id, thread_id)?,
        notes: top_notes(conn, server_id, account_id, thread_id)?,
    })
}
