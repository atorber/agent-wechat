//! Read-only helpers over `apps.db` Workplace tables.
//!
//! Every reader checks `sqlite_master` first so an isolated Assistant test or
//! an older account without a sibling app still gets clean empty results.

use super::types::{
    FileEntry, LinkEntry, MemberEntry, NoteEntry, ReportEntry, TodoEntry, WorkCircleEntry,
};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension, Row};
use std::collections::HashSet;

const MAX_KEYWORDS: usize = 8;
const MIN_KEYWORD_CHARS: usize = 3;

/// Whether one table exists in the current database.
pub(in crate::apps::assistant) fn table_exists(
    conn: &Connection,
    table: &str,
) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        params![table],
        |row| row.get(0),
    )
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Lowercased ASCII/CJK search tokens from a prompt, deduped and capped.
pub(super) fn prompt_keywords(prompt: &str) -> Vec<String> {
    let mut keywords = Vec::new();
    let mut current = String::new();
    for ch in prompt.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            current.extend(ch.to_lowercase());
        } else {
            push_keyword(&mut keywords, &mut current);
        }
    }
    push_keyword(&mut keywords, &mut current);
    keywords.truncate(MAX_KEYWORDS);
    keywords
}

fn push_keyword(keywords: &mut Vec<String>, current: &mut String) {
    if current.chars().count() >= MIN_KEYWORD_CHARS && !keywords.contains(current) {
        keywords.push(current.clone());
    }
    current.clear();
}

/// Escapes LIKE wildcards so a user prompt only matches literal text.
fn like_pattern(keyword: &str) -> String {
    let mut out = String::with_capacity(keyword.len() + 2);
    out.push('%');
    for ch in keyword.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('%');
    out
}

/// Builds an OR-ed `LIKE` clause for the given columns using unnamed `?` args.
fn keyword_clause(columns: &[&str], keywords: &[String]) -> String {
    if keywords.is_empty() {
        return String::new();
    }
    let mut clauses = Vec::new();
    for _keyword in keywords {
        let parts: Vec<String> = columns
            .iter()
            .map(|column| format!("LOWER(COALESCE({column}, '')) LIKE ? ESCAPE '\\'"))
            .collect();
        clauses.push(format!("({})", parts.join(" OR ")));
    }
    format!(" AND ({})", clauses.join(" OR "))
}

fn keyword_values(keywords: &[String], columns: usize) -> Vec<Value> {
    let mut values = Vec::new();
    for _keyword in keywords {
        let pattern = like_pattern(_keyword);
        for _ in 0..columns {
            values.push(Value::Text(pattern.clone()));
        }
    }
    values
}

fn map_work_circle(row: &Row<'_>) -> rusqlite::Result<WorkCircleEntry> {
    Ok(WorkCircleEntry {
        thread_id: row.get(0)?,
        kind: row.get(1)?,
        display_name: row.get(2)?,
        company: row.get(3)?,
        stage: row.get(4)?,
        pinned_note: row.get(5)?,
        next_followup_at: row.get(6)?,
        relationship: row.get(7)?,
        attitude_and_style: row.get(8)?,
        my_role: row.get(9)?,
        ai_guidance: row.get(10)?,
        updated_at: row.get(11)?,
        members: Vec::new(),
    })
}

/// Work Circle rows joined with any saved Soul profile, newest first.
pub(super) fn load_work_circle(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
) -> rusqlite::Result<Vec<WorkCircleEntry>> {
    if !table_exists(conn, "work_circle_items")? {
        return Ok(Vec::new());
    }
    let has_profiles = table_exists(conn, "persona_profiles")?;
    let sql = if has_profiles {
        "SELECT w.thread_id, w.kind, w.display_name, w.company, w.stage, w.pinned_note, \
                w.next_followup_at, COALESCE(p.relationship, ''), COALESCE(p.attitude_and_style, ''), \
                COALESCE(p.my_role, ''), COALESCE(p.ai_guidance, ''), w.updated_at \
         FROM work_circle_items w \
         LEFT JOIN persona_profiles p \
           ON p.server_id = w.server_id AND p.account_id = w.account_id AND p.thread_id = w.thread_id \
         WHERE w.server_id = ?1 AND w.account_id = ?2 \
         ORDER BY w.updated_at DESC, w.thread_id ASC"
    } else {
        "SELECT w.thread_id, w.kind, w.display_name, w.company, w.stage, w.pinned_note, \
                w.next_followup_at, '', '', '', '', w.updated_at \
         FROM work_circle_items w \
         WHERE w.server_id = ?1 AND w.account_id = ?2 \
         ORDER BY w.updated_at DESC, w.thread_id ASC"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params![server_id, account_id], map_work_circle)?;
    let has_members = table_exists(conn, "persona_group_members")?;
    let mut entries = Vec::new();
    for row in rows {
        let mut entry = row?;
        if has_members {
            entry.members =
                load_group_members(conn, server_id, account_id, &entry.thread_id, has_profiles)?;
        }
        entries.push(entry);
    }
    Ok(entries)
}

fn load_group_members(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
    has_profiles: bool,
) -> rusqlite::Result<Vec<MemberEntry>> {
    let sql = if has_profiles {
        "SELECT m.display_name, m.role_tag, m.persona_note, COALESCE(p.relationship, ''), \
                COALESCE(p.attitude_and_style, '') \
         FROM persona_group_members m \
         LEFT JOIN persona_profiles p \
           ON p.server_id = m.server_id AND p.account_id = m.account_id \
          AND p.thread_id = m.member_id AND p.kind = 'direct' \
         WHERE m.server_id = ?1 AND m.account_id = ?2 AND m.thread_id = ?3 \
         ORDER BY m.updated_at DESC, m.member_id ASC"
    } else {
        "SELECT display_name, role_tag, persona_note, '', '' FROM persona_group_members \
         WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3 \
         ORDER BY updated_at DESC, member_id ASC"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params![server_id, account_id, thread_id], |row| {
        Ok(MemberEntry {
            display_name: row.get(0)?,
            role_tag: row.get(1)?,
            persona_note: row.get(2)?,
            relationship: row.get(3)?,
            attitude_and_style: row.get(4)?,
        })
    })?;
    rows.collect()
}

fn map_todo(row: &Row<'_>) -> rusqlite::Result<TodoEntry> {
    Ok(TodoEntry {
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

/// Incomplete todos for an account, due soonest then highest priority first.
pub(super) fn load_pending_todos(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    limit: usize,
) -> rusqlite::Result<Vec<TodoEntry>> {
    if !table_exists(conn, "todo_items")? {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT id, server_id, account_id, thread_id, text, source_message_id, \
                source_sender_name, due_at, priority, updated_at \
         FROM todo_items \
         WHERE server_id = ?1 AND account_id = ?2 AND completed = 0 \
         ORDER BY (due_at IS NULL) ASC, due_at ASC, \
                  CASE priority WHEN 'high' THEN 0 WHEN 'normal' THEN 1 ELSE 2 END, \
                  updated_at DESC \
         LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![server_id, account_id, limit as i64], map_todo)?;
    rows.collect()
}

fn map_note(row: &Row<'_>) -> rusqlite::Result<NoteEntry> {
    let pinned: i64 = row.get(5)?;
    Ok(NoteEntry {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        title: row.get(2)?,
        content_md: row.get(3)?,
        tags_json: row.get(4)?,
        pinned: pinned != 0,
        updated_at: row.get(6)?,
    })
}

fn query_notes(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    keywords: &[String],
    limit: usize,
) -> rusqlite::Result<Vec<NoteEntry>> {
    let filter = keyword_clause(&["title", "content_md", "tags_json"], keywords);
    let sql = format!(
        "SELECT id, thread_id, title, content_md, tags_json, pinned, updated_at \
         FROM notes_items WHERE server_id = ? AND account_id = ?{filter} \
         ORDER BY pinned DESC, updated_at DESC LIMIT ?"
    );
    let mut args = vec![
        Value::Text(server_id.to_string()),
        Value::Text(account_id.to_string()),
    ];
    args.extend(keyword_values(keywords, 3));
    args.push(Value::Integer(limit as i64));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args.iter()), map_note)?;
    rows.collect()
}

/// Keyword-matched notes first, then recent notes, deduped and capped.
pub(super) fn load_notes(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    keywords: &[String],
    limit: usize,
) -> rusqlite::Result<Vec<NoteEntry>> {
    if !table_exists(conn, "notes_items")? {
        return Ok(Vec::new());
    }
    let mut entries = query_notes(conn, server_id, account_id, keywords, limit)?;
    if entries.len() < limit {
        let recent = query_notes(conn, server_id, account_id, &[], limit)?;
        append_unique_notes(&mut entries, recent, limit);
    }
    Ok(entries)
}

fn append_unique_notes(entries: &mut Vec<NoteEntry>, incoming: Vec<NoteEntry>, limit: usize) {
    let mut seen: HashSet<String> = entries.iter().map(|entry| entry.id.clone()).collect();
    for entry in incoming {
        if entries.len() >= limit {
            break;
        }
        if seen.insert(entry.id.clone()) {
            entries.push(entry);
        }
    }
}

fn map_file(row: &Row<'_>) -> rusqlite::Result<FileEntry> {
    Ok(FileEntry {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        file_name: row.get(2)?,
        file_ext: row.get(3)?,
        category: row.get(4)?,
        sender_name: row.get(5)?,
        message_at: row.get(6)?,
        created_at: row.get(7)?,
    })
}

fn query_files(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    keywords: &[String],
    recalled_clause: &str,
    limit: usize,
) -> rusqlite::Result<Vec<FileEntry>> {
    let filter = keyword_clause(
        &["file_name", "file_ext", "category", "sender_name"],
        keywords,
    );
    let sql = format!(
        "SELECT id, thread_id, file_name, file_ext, category, sender_name, message_at, created_at \
         FROM files_items WHERE server_id = ? AND account_id = ?{recalled_clause}{filter} \
         ORDER BY message_at DESC, created_at DESC LIMIT ?"
    );
    let mut args = vec![
        Value::Text(server_id.to_string()),
        Value::Text(account_id.to_string()),
    ];
    args.extend(keyword_values(keywords, 4));
    args.push(Value::Integer(limit as i64));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args.iter()), map_file)?;
    rows.collect()
}

/// Non-recalled files: keyword matches first, then newest, deduped, capped.
pub(super) fn load_files(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    keywords: &[String],
    limit: usize,
) -> rusqlite::Result<Vec<FileEntry>> {
    if !table_exists(conn, "files_items")? {
        return Ok(Vec::new());
    }
    let recalled = if column_exists(conn, "files_items", "is_recalled")? {
        " AND is_recalled = 0"
    } else {
        ""
    };
    let mut entries = query_files(conn, server_id, account_id, keywords, recalled, limit)?;
    if entries.len() < limit {
        let recent = query_files(conn, server_id, account_id, &[], recalled, limit)?;
        let mut seen: HashSet<String> = entries.iter().map(|entry| entry.id.clone()).collect();
        for entry in recent {
            if entries.len() >= limit {
                break;
            }
            if seen.insert(entry.id.clone()) {
                entries.push(entry);
            }
        }
    }
    Ok(entries)
}

fn map_link(row: &Row<'_>) -> rusqlite::Result<LinkEntry> {
    let is_read: i64 = row.get(9)?;
    let is_starred: i64 = row.get(10)?;
    Ok(LinkEntry {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        url: row.get(2)?,
        domain: row.get(3)?,
        source_kind: row.get(4)?,
        title: row.get(5)?,
        description: row.get(6)?,
        sender_name: row.get(7)?,
        ai_summary: row.get(8)?,
        is_read: is_read != 0,
        is_starred: is_starred != 0,
        message_at: row.get(11)?,
        created_at: row.get(12)?,
    })
}

#[allow(clippy::too_many_arguments)]
fn query_links(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    keywords: &[String],
    unread_only: bool,
    recalled_clause: &str,
    limit: usize,
) -> rusqlite::Result<Vec<LinkEntry>> {
    let filter = keyword_clause(
        &["title", "description", "domain", "url", "ai_summary"],
        keywords,
    );
    let unread_clause = if unread_only { " AND is_read = 0" } else { "" };
    let sql = format!(
        "SELECT id, thread_id, url, domain, source_kind, title, description, sender_name, \
                ai_summary, is_read, is_starred, message_at, created_at \
         FROM links_items WHERE server_id = ? AND account_id = ?{recalled_clause}{unread_clause}{filter} \
         ORDER BY message_at DESC, created_at DESC LIMIT ?"
    );
    let mut args = vec![
        Value::Text(server_id.to_string()),
        Value::Text(account_id.to_string()),
    ];
    args.extend(keyword_values(keywords, 5));
    args.push(Value::Integer(limit as i64));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args.iter()), map_link)?;
    rows.collect()
}

fn load_links_where(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    keywords: &[String],
    unread_only: bool,
    limit: usize,
) -> rusqlite::Result<Vec<LinkEntry>> {
    let recalled = if column_exists(conn, "links_items", "is_recalled")? {
        " AND is_recalled = 0"
    } else {
        ""
    };
    let mut entries = query_links(
        conn,
        server_id,
        account_id,
        keywords,
        unread_only,
        recalled,
        limit,
    )?;
    if entries.len() < limit {
        let recent = query_links(
            conn,
            server_id,
            account_id,
            &[],
            unread_only,
            recalled,
            limit,
        )?;
        let mut seen: HashSet<String> = entries.iter().map(|entry| entry.id.clone()).collect();
        for entry in recent {
            if entries.len() >= limit {
                break;
            }
            if seen.insert(entry.id.clone()) {
                entries.push(entry);
            }
        }
    }
    Ok(entries)
}

/// Non-recalled links of any read state, keyword matches then newest.
pub(super) fn load_links(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    keywords: &[String],
    limit: usize,
) -> rusqlite::Result<Vec<LinkEntry>> {
    if !table_exists(conn, "links_items")? {
        return Ok(Vec::new());
    }
    load_links_where(conn, server_id, account_id, keywords, false, limit)
}

fn map_report(row: &Row<'_>) -> rusqlite::Result<ReportEntry> {
    Ok(ReportEntry {
        day: row.get(0)?,
        thread_id: row.get(1)?,
        thread_name: row.get(2)?,
        kind: row.get(3)?,
        content: row.get(4)?,
        generation: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

/// Latest all-chats reports for an account, newest day first.
pub(super) fn load_reports(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    limit: usize,
) -> rusqlite::Result<Vec<ReportEntry>> {
    if !table_exists(conn, "report_documents")? {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT day, thread_id, thread_name, kind, content, generation, created_at, updated_at \
         FROM report_documents \
         WHERE server_id = ?1 AND account_id = ?2 AND thread_id = '' \
         ORDER BY day DESC, updated_at DESC LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![server_id, account_id, limit as i64], map_report)?;
    rows.collect()
}

/// One exact all-chats report, or `None` when it has not been generated.
pub(super) fn load_report_for_day(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    day: &str,
) -> rusqlite::Result<Option<ReportEntry>> {
    if !table_exists(conn, "report_documents")? {
        return Ok(None);
    }
    conn.query_row(
        "SELECT day, thread_id, thread_name, kind, content, generation, created_at, updated_at \
         FROM report_documents \
         WHERE server_id = ?1 AND account_id = ?2 AND thread_id = '' AND day = ?3",
        params![server_id, account_id, day],
        map_report,
    )
    .optional()
}
