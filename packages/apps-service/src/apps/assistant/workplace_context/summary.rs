//! Single-request Today Cockpit aggregator over `apps.db` Workplace tables.

use super::{
    query::{self, table_exists},
    types::{ReportEntry, SummaryFile, SummaryFollowup, SummaryLink, SummaryReport, SummaryTodo},
};
use crate::apps::assistant::routes::AssistantState;
use crate::core::error::ApiError;
use axum::{
    extract::{Query, State},
    Json,
};
use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const MAX_DUE_TODOS: usize = 8;
const MAX_HIGH_PRIORITY_TODOS: usize = 3;
const MAX_DUE_FOLLOWUPS: usize = 8;
const MAX_RECENT_FILES: usize = 5;
const MAX_UNREAD_LINKS: usize = 5;
const MAX_TZ_OFFSET_MINUTES: i64 = 14 * 60;
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryQuery {
    #[serde(default)]
    server_id: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    today: Option<String>,
    #[serde(default)]
    yesterday: Option<String>,
    #[serde(default)]
    tz_offset_minutes: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodaySummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub due_todos: Vec<SummaryTodo>,
    pub overdue_count: usize,
    pub due_followups: Vec<SummaryFollowup>,
    pub work_circle_count: usize,
    pub recent_files: Vec<SummaryFile>,
    pub unread_links: Vec<SummaryLink>,
    pub today_report: Option<SummaryReport>,
    pub yesterday_report: Option<SummaryReport>,
}

#[derive(Clone, Debug)]
struct TodoRow {
    id: String,
    server_id: String,
    account_id: String,
    thread_id: String,
    text: String,
    source_message_id: Option<String>,
    source_sender_name: Option<String>,
    due_at: Option<i64>,
    priority: String,
    updated_at: i64,
}

impl TodoRow {
    fn into_summary(self) -> SummaryTodo {
        SummaryTodo {
            id: self.id,
            server_id: self.server_id,
            account_id: self.account_id,
            thread_id: self.thread_id,
            text: self.text,
            completed: false,
            source_message_id: self.source_message_id,
            source_sender_name: self.source_sender_name,
            due_at: self.due_at,
            priority: self.priority,
            updated_at: self.updated_at,
        }
    }
}

fn parse_tz_offset(raw: Option<&str>) -> Result<i64, ApiError> {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(0);
    };
    let minutes = raw
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .map(|value| value.round() as i64)
        .ok_or_else(|| ApiError::bad_request("tzOffsetMinutes must be a number"))?;
    Ok(minutes.clamp(-MAX_TZ_OFFSET_MINUTES, MAX_TZ_OFFSET_MINUTES))
}

fn valid_day(raw: &str, field: &str) -> Result<i64, ApiError> {
    if raw.len() != 10
        || !raw.bytes().enumerate().all(|(index, byte)| {
            if index == 4 || index == 7 {
                byte == b'-'
            } else {
                byte.is_ascii_digit()
            }
        })
    {
        return Err(ApiError::bad_request(format!("{field} must be YYYY-MM-DD")));
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        raw[0..4].parse::<i16>(),
        raw[5..7].parse::<i8>(),
        raw[8..10].parse::<i8>(),
    ) else {
        return Err(ApiError::bad_request(format!("{field} must be YYYY-MM-DD")));
    };
    let date = jiff::civil::Date::new(year, month, day)
        .map_err(|_| ApiError::bad_request(format!("{field} is not a calendar date")))?;
    date.at(0, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .map(|zoned| zoned.timestamp().as_millisecond())
        .map_err(|_| ApiError::internal(format!("could not resolve {field}")))
}

fn day_bounds(
    today: &str,
    yesterday: &str,
    tz_offset_minutes: i64,
) -> Result<(i64, i64, i64), ApiError> {
    let today_start_utc = valid_day(today, "today")?;
    let _ = valid_day(yesterday, "yesterday")?;
    // `Date#getTimezoneOffset()` is UTC minus local, so local midnight is UTC
    // midnight plus the offset in milliseconds.
    let shift = tz_offset_minutes * 60_000;
    let start = today_start_utc + shift;
    Ok((start, start + DAY_MS, start - DAY_MS))
}

fn map_todo(row: &Row<'_>) -> rusqlite::Result<TodoRow> {
    Ok(TodoRow {
        id: row.get(0)?,
        server_id: row.get(1)?,
        account_id: row.get(2)?,
        thread_id: row.get(3)?,
        text: row.get(4)?,
        source_message_id: row.get(5)?,
        source_sender_name: row.get(6)?,
        due_at: row.get(7)?,
        priority: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

fn todo_select() -> &'static str {
    "SELECT id, server_id, account_id, thread_id, text, source_message_id, \
            source_sender_name, due_at, priority, updated_at \
     FROM todo_items \
     WHERE server_id = ?1 AND account_id = ?2 AND completed = 0"
}

fn load_due_todos(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    today_start: i64,
    today_end: i64,
) -> rusqlite::Result<(Vec<TodoRow>, usize)> {
    if !table_exists(conn, "todo_items")? {
        return Ok((Vec::new(), 0));
    }
    let mut stmt = conn.prepare(&format!(
        "{select} AND due_at IS NOT NULL AND due_at < ?3 \
         ORDER BY due_at ASC, \
                  CASE priority WHEN 'high' THEN 0 WHEN 'normal' THEN 1 ELSE 2 END, \
                  updated_at DESC, id ASC LIMIT ?4",
        select = todo_select()
    ))?;
    let mut rows: Vec<TodoRow> = stmt
        .query_map(
            params![server_id, account_id, today_end, MAX_DUE_TODOS],
            map_todo,
        )?
        .collect::<rusqlite::Result<_>>()?;
    let overdue_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM todo_items \
         WHERE server_id = ?1 AND account_id = ?2 AND completed = 0 \
           AND due_at IS NOT NULL AND due_at < ?3",
        params![server_id, account_id, today_start],
        |row| row.get(0),
    )?;
    if rows.len() < MAX_DUE_TODOS {
        let mut high_stmt = conn.prepare(&format!(
            "{select} AND due_at IS NULL AND priority = 'high' \
             ORDER BY updated_at DESC, id ASC LIMIT ?3",
            select = todo_select()
        ))?;
        let high: Vec<TodoRow> = high_stmt
            .query_map(
                params![server_id, account_id, MAX_HIGH_PRIORITY_TODOS],
                map_todo,
            )?
            .collect::<rusqlite::Result<_>>()?;
        let mut seen: HashSet<String> = rows.iter().map(|todo| todo.id.clone()).collect();
        for todo in high {
            if rows.len() >= MAX_DUE_TODOS {
                break;
            }
            if seen.insert(todo.id.clone()) {
                rows.push(todo);
            }
        }
    }
    Ok((
        rows,
        usize::try_from(overdue_count.max(0)).unwrap_or(usize::MAX),
    ))
}

fn map_followup(row: &Row<'_>) -> rusqlite::Result<SummaryFollowup> {
    Ok(SummaryFollowup {
        server_id: row.get(0)?,
        account_id: row.get(1)?,
        thread_id: row.get(2)?,
        kind: row.get(3)?,
        display_name: row.get(4)?,
        company: row.get(5)?,
        stage: row.get(6)?,
        pinned_note: row.get(7)?,
        next_followup_at: row.get(8)?,
    })
}

fn load_due_followups(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    today_end: i64,
) -> rusqlite::Result<(Vec<SummaryFollowup>, usize)> {
    if !table_exists(conn, "work_circle_items")? {
        return Ok((Vec::new(), 0));
    }
    let mut stmt = conn.prepare(
        "SELECT server_id, account_id, thread_id, kind, display_name, company, stage, \
                pinned_note, next_followup_at \
         FROM work_circle_items \
         WHERE server_id = ?1 AND account_id = ?2 \
           AND next_followup_at IS NOT NULL AND next_followup_at < ?3 \
         ORDER BY next_followup_at ASC, thread_id ASC LIMIT ?4",
    )?;
    let rows = stmt
        .query_map(
            params![server_id, account_id, today_end, MAX_DUE_FOLLOWUPS],
            map_followup,
        )?
        .collect::<rusqlite::Result<_>>()?;
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM work_circle_items WHERE server_id = ?1 AND account_id = ?2",
        params![server_id, account_id],
        |row| row.get(0),
    )?;
    Ok((rows, usize::try_from(count.max(0)).unwrap_or(usize::MAX)))
}

fn has_column(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if row.get::<_, String>(1)? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn load_recent_files(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
) -> rusqlite::Result<Vec<SummaryFile>> {
    if !table_exists(conn, "files_items")? {
        return Ok(Vec::new());
    }
    let recalled = if has_column(conn, "files_items", "is_recalled")? {
        " AND is_recalled = 0"
    } else {
        ""
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT id, thread_id, file_name, file_ext, category, sender_name, message_at \
         FROM files_items WHERE server_id = ?1 AND account_id = ?2{recalled} \
         ORDER BY message_at DESC, created_at DESC, id ASC LIMIT ?3"
    ))?;
    let rows = stmt.query_map(params![server_id, account_id, MAX_RECENT_FILES], |row| {
        Ok(SummaryFile {
            id: row.get(0)?,
            thread_id: row.get(1)?,
            file_name: row.get(2)?,
            file_ext: row.get(3)?,
            category: row.get(4)?,
            sender_name: row.get(5)?,
            message_at: row.get(6)?,
        })
    })?;
    rows.collect()
}

fn load_unread_links(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
) -> rusqlite::Result<Vec<SummaryLink>> {
    if !table_exists(conn, "links_items")? {
        return Ok(Vec::new());
    }
    let recalled = if has_column(conn, "links_items", "is_recalled")? {
        " AND is_recalled = 0"
    } else {
        ""
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT id, thread_id, url, domain, source_kind, title, description, sender_name, \
                ai_summary, is_starred, message_at \
         FROM links_items WHERE server_id = ?1 AND account_id = ?2 AND is_read = 0{recalled} \
         ORDER BY message_at DESC, created_at DESC, id ASC LIMIT ?3"
    ))?;
    let rows = stmt.query_map(params![server_id, account_id, MAX_UNREAD_LINKS], |row| {
        let starred: i64 = row.get(9)?;
        Ok(SummaryLink {
            id: row.get(0)?,
            thread_id: row.get(1)?,
            url: row.get(2)?,
            domain: row.get(3)?,
            source_kind: row.get(4)?,
            title: row.get(5)?,
            description: row.get(6)?,
            sender_name: row.get(7)?,
            ai_summary: row.get(8)?,
            is_starred: starred != 0,
            message_at: row.get(10)?,
        })
    })?;
    rows.collect()
}

fn summary_report(entry: ReportEntry) -> SummaryReport {
    SummaryReport {
        day: entry.day,
        thread_id: entry.thread_id,
        thread_name: entry.thread_name,
        kind: entry.kind,
        content: entry.content,
        generation: entry.generation,
        created_at: entry.created_at,
        updated_at: entry.updated_at,
    }
}

fn load_summary(conn: &Connection, query: &SummaryQuery) -> Result<TodaySummary, ApiError> {
    let server_id = query
        .server_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let account_id = query
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("accountId is required"))?;
    let today = query.today.as_deref().unwrap_or_default();
    let yesterday = query.yesterday.as_deref().unwrap_or_default();
    let offset = parse_tz_offset(query.tz_offset_minutes.as_deref())?;
    let (today_start, today_end, _) = day_bounds(today, yesterday, offset)?;
    let server_key = server_id.unwrap_or_default();

    let (due_todo_rows, overdue_count) =
        load_due_todos(conn, server_key, account_id, today_start, today_end)?;
    let (due_followups, work_circle_count) =
        load_due_followups(conn, server_key, account_id, today_end)?;
    let recent_files = load_recent_files(conn, server_key, account_id)?;
    let unread_links = load_unread_links(conn, server_key, account_id)?;
    let today_report =
        query::load_report_for_day(conn, server_key, account_id, today)?.map(summary_report);
    let yesterday_report =
        query::load_report_for_day(conn, server_key, account_id, yesterday)?.map(summary_report);

    Ok(TodaySummary {
        server_id: server_id.map(str::to_string),
        account_id: Some(account_id.to_string()),
        due_todos: due_todo_rows
            .into_iter()
            .map(TodoRow::into_summary)
            .collect(),
        overdue_count,
        due_followups,
        work_circle_count,
        recent_files,
        unread_links,
        today_report,
        yesterday_report,
    })
}

/// One-request snapshot of the Workplace Today Cockpit for an account.
pub async fn today_summary(
    State(state): State<AssistantState>,
    Query(query): Query<SummaryQuery>,
) -> Result<Json<TodaySummary>, ApiError> {
    let db = state.ctx.db.clone();
    let summary = db.run(move |conn| load_summary(conn, &query)).await?;
    Ok(Json(summary))
}
