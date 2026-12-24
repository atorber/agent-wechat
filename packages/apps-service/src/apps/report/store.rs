//! Stored reports and the scope rules that decide which row a request means.

use crate::core::error::ApiError;
use jiff::civil::Date;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

const COLUMNS: &str =
    "server_id, account_id, thread_id, thread_name, kind, day, content, generation, created_at, updated_at";

/// Which chats a report covers.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum ReportKind {
    All,
    Direct,
    Group,
}

impl ReportKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ReportKind::All => "all",
            ReportKind::Direct => "direct",
            ReportKind::Group => "group",
        }
    }

    /// The kind stored in a row. An unexpected value is an error: reading it
    /// as `all` would silently widen the scope of the report.
    fn from_db(value: &str) -> rusqlite::Result<Self> {
        match value {
            "all" => Ok(ReportKind::All),
            "direct" => Ok(ReportKind::Direct),
            "group" => Ok(ReportKind::Group),
            other => Err(rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                format!("unknown report kind {other:?}").into(),
            )),
        }
    }
}

/// The account and chat a request is about. An empty `thread_id` means the
/// report covers every chat (private and group) of the account; a `thread_id`
/// with its `kind` names one private or group chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReportScope {
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub thread_name: String,
    pub kind: ReportKind,
}

impl ReportScope {
    /// The chat name shown to the model: the stored name, or the chat id when
    /// the caller sent no name.
    pub fn display_name(&self) -> &str {
        if !self.thread_name.is_empty() {
            &self.thread_name
        } else if !self.thread_id.is_empty() {
            &self.thread_id
        } else {
            "未命名聊天"
        }
    }
}

/// One stored report.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReportDocument {
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub thread_name: String,
    pub kind: ReportKind,
    pub day: String,
    pub content: String,
    pub generation: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// Whether a chat id names a WeChat or WeCom group chat.
fn is_group_thread_id(thread_id: &str) -> bool {
    thread_id.ends_with("@chatroom") || thread_id.ends_with("@im.chatroom")
}

/// The kind of a scope that names no kind: older callers only send a
/// `threadId`, whose shape tells private chats from group chats.
fn infer_report_kind(thread_id: &str) -> ReportKind {
    if thread_id.is_empty() {
        ReportKind::All
    } else if is_group_thread_id(thread_id) {
        ReportKind::Group
    } else {
        ReportKind::Direct
    }
}

/// An explicit report kind from a request. An absent or empty value returns
/// `None`.
pub(super) fn parse_report_kind(value: Option<&str>) -> Result<Option<ReportKind>, ApiError> {
    let kind = match value.map(str::trim) {
        None | Some("") => return Ok(None),
        Some("all") => ReportKind::All,
        Some("direct") => ReportKind::Direct,
        Some("group") => ReportKind::Group,
        Some(_) => return Err(ApiError::bad_request("kind must be all, direct or group")),
    };
    Ok(Some(kind))
}

/// Read the scope of a request. A value that is not a string reads as absent.
pub(super) fn report_scope(
    server_id: Option<&str>,
    account_id: Option<&str>,
    thread_id: Option<&str>,
    thread_name: Option<&str>,
    kind: Option<&str>,
) -> Result<ReportScope, ApiError> {
    let account_id = account_id.unwrap_or_default().trim();
    if account_id.is_empty() {
        return Err(ApiError::bad_request("accountId is required"));
    }
    let server_id = server_id.unwrap_or_default().trim().to_string();
    let thread_id: String = thread_id
        .unwrap_or_default()
        .trim()
        .chars()
        .take(160)
        .collect();
    let thread_name: String = thread_name
        .unwrap_or_default()
        .trim()
        .chars()
        .take(120)
        .collect();
    let kind = parse_report_kind(kind)?.unwrap_or_else(|| infer_report_kind(&thread_id));
    if kind == ReportKind::All && !thread_id.is_empty() {
        return Err(ApiError::bad_request(
            "a report covering all chats cannot name a threadId",
        ));
    }
    if kind != ReportKind::All && thread_id.is_empty() {
        return Err(ApiError::bad_request(format!(
            "a {} report needs a threadId",
            kind.as_str()
        )));
    }
    Ok(ReportScope {
        server_id,
        account_id: account_id.to_string(),
        thread_id,
        thread_name,
        kind,
    })
}

/// Whether `day` is a real `YYYY-MM-DD` date. Years below 100 are refused:
/// a two-digit year would name a different century than the one written.
pub(super) fn valid_day(day: &str) -> bool {
    let bytes = day.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes
        .iter()
        .enumerate()
        .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
    {
        return false;
    }
    let Ok(year) = day[0..4].parse::<i16>() else {
        return false;
    };
    let Ok(month) = day[5..7].parse::<i8>() else {
        return false;
    };
    let Ok(date) = day[8..10].parse::<i8>() else {
        return false;
    };
    year >= 100 && Date::new(year, month, date).is_ok()
}

fn map_row(row: &Row<'_>) -> rusqlite::Result<ReportDocument> {
    Ok(ReportDocument {
        server_id: row.get("server_id")?,
        account_id: row.get("account_id")?,
        thread_id: row.get("thread_id")?,
        thread_name: row.get("thread_name")?,
        kind: ReportKind::from_db(&row.get::<_, String>("kind")?)?,
        day: row.get("day")?,
        content: row.get("content")?,
        generation: row.get("generation")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

/// The stored reports of one account, newest day first. `thread_filter`
/// restricts the list to one chat when the request named a `threadId`.
pub(super) fn list_reports(
    conn: &Connection,
    scope: &ReportScope,
    thread_filter: Option<&str>,
    kind: Option<ReportKind>,
    limit: i64,
) -> rusqlite::Result<Vec<ReportDocument>> {
    let mut sql =
        format!("SELECT {COLUMNS} FROM report_documents WHERE server_id = ?1 AND account_id = ?2");
    let mut args: Vec<Box<dyn rusqlite::ToSql>> = vec![
        Box::new(scope.server_id.clone()),
        Box::new(scope.account_id.clone()),
    ];
    if let Some(thread_id) = thread_filter {
        sql.push_str(" AND thread_id = ?");
        args.push(Box::new(thread_id.to_string()));
    }
    if let Some(kind) = kind {
        sql.push_str(" AND kind = ?");
        args.push(Box::new(kind.as_str().to_string()));
    }
    sql.push_str(" ORDER BY day DESC, updated_at DESC LIMIT ?");
    args.push(Box::new(limit));

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        rusqlite::params_from_iter(args.iter().map(|arg| arg.as_ref())),
        map_row,
    )?;
    rows.collect()
}

/// The report of one scope and day, if it was generated before.
pub(super) fn find_report(
    conn: &Connection,
    scope: &ReportScope,
    day: &str,
) -> rusqlite::Result<Option<ReportDocument>> {
    let sql = format!(
        "SELECT {COLUMNS} FROM report_documents \
         WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3 AND day = ?4"
    );
    conn.query_row(
        &sql,
        params![scope.server_id, scope.account_id, scope.thread_id, day],
        map_row,
    )
    .optional()
}

/// Store a report as its first generation, or as the next generation of the
/// report already stored for the same scope and day.
pub(super) fn save_report(
    conn: &Connection,
    scope: &ReportScope,
    day: &str,
    content: &str,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO report_documents \
           (server_id, account_id, thread_id, thread_name, kind, day, content, generation, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?8) \
         ON CONFLICT (server_id, account_id, thread_id, day) DO UPDATE SET \
           content = excluded.content, \
           thread_name = excluded.thread_name, \
           kind = excluded.kind, \
           generation = report_documents.generation + 1, \
           updated_at = excluded.updated_at",
        params![
            scope.server_id,
            scope.account_id,
            scope.thread_id,
            scope.thread_name,
            scope.kind.as_str(),
            day,
            content,
            now
        ],
    )?;
    Ok(())
}
