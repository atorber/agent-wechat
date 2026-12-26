//! SQLite persistence for the Work Circle whitelist and the Soul profiles.
//!
//! Every statement is scoped by `(server_id, account_id)` (and by thread where
//! one is addressed), so two hubs or two accounts never see each other's rows.

use crate::core::{
    error::ApiError,
    soul::{
        list_work_circle_items, GroupMemberPersona, PersonaProfile, ThreadSoulBundle,
        WorkCircleItem, WorkCircleKind,
    },
};
use rusqlite::{params, Connection, OptionalExtension};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_NAME_CHARS: usize = 200;
pub const MAX_STAGE_CHARS: usize = 64;
pub const MAX_NOTE_CHARS: usize = 4_000;

pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Trims a field and caps its length in characters, so one long paste cannot
/// bloat a prompt built from it.
pub fn clean_text(raw: &str, max_chars: usize) -> String {
    raw.trim().chars().take(max_chars).collect()
}

/// One Work Circle row as the client sends it.
#[derive(Clone, Debug)]
pub struct WorkCircleInput {
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub kind: WorkCircleKind,
    pub display_name: String,
    pub company: String,
    pub stage: String,
    pub pinned_note: String,
    pub next_followup_at: Option<i64>,
}

/// One Soul profile row as the client sends it.
#[derive(Clone, Debug)]
pub struct SoulInput {
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub kind: WorkCircleKind,
    pub relationship: String,
    pub attitude_and_style: String,
    pub my_role: String,
    pub ai_guidance: String,
}

/// One group member persona row as the client sends it.
#[derive(Clone, Debug)]
pub struct MemberInput {
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub member_id: String,
    pub display_name: String,
    pub role_tag: String,
    pub persona_note: String,
}

/// Creates or replaces one Work Circle entry.
///
/// Changing `next_followup_at` clears `followup_reminded_at`, so a moved
/// follow-up date is reminded about again; every other edit keeps the existing
/// reminder state.
pub fn upsert_work_circle(
    conn: &Connection,
    input: &WorkCircleInput,
) -> Result<WorkCircleItem, ApiError> {
    let previous_followup: Option<i64> = conn
        .query_row(
            "SELECT next_followup_at FROM work_circle_items \
             WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3",
            params![input.server_id, input.account_id, input.thread_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let reminded_at: Option<i64> = conn
        .query_row(
            "SELECT followup_reminded_at FROM work_circle_items \
             WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3",
            params![input.server_id, input.account_id, input.thread_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let followup_changed = previous_followup != input.next_followup_at;
    let next_reminded_at = if followup_changed { None } else { reminded_at };
    let now = now_millis();

    conn.execute(
        "INSERT INTO work_circle_items \
         (server_id, account_id, thread_id, kind, display_name, company, stage, pinned_note, \
          next_followup_at, followup_reminded_at, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11) \
         ON CONFLICT (server_id, account_id, thread_id) DO UPDATE SET \
           kind = excluded.kind, \
           display_name = excluded.display_name, \
           company = excluded.company, \
           stage = excluded.stage, \
           pinned_note = excluded.pinned_note, \
           next_followup_at = excluded.next_followup_at, \
           followup_reminded_at = excluded.followup_reminded_at, \
           updated_at = excluded.updated_at",
        params![
            input.server_id,
            input.account_id,
            input.thread_id,
            input.kind.as_db(),
            input.display_name,
            input.company,
            input.stage,
            input.pinned_note,
            input.next_followup_at,
            next_reminded_at,
            now,
        ],
    )?;

    select_work_circle(conn, &input.server_id, &input.account_id, &input.thread_id)?
        .ok_or_else(|| ApiError::internal("work circle row disappeared after upsert"))
}

/// Reads one Work Circle entry.
pub fn select_work_circle(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
) -> Result<Option<WorkCircleItem>, ApiError> {
    let bundle =
        crate::core::soul::load_thread_soul_bundle(conn, server_id, account_id, thread_id)?;
    Ok(bundle.work_circle)
}

/// Lists every Work Circle entry of one account.
pub fn list_work_circle(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
) -> Result<Vec<WorkCircleItem>, ApiError> {
    list_work_circle_items(conn, server_id, account_id)
}

/// Removes one chat from the Work Circle. Soul profiles and group member
/// personas are deliberately kept: leaving the Work Circle only stops the AI
/// from reading that context by default, it never deletes what was written.
pub fn delete_work_circle(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
) -> Result<bool, ApiError> {
    let deleted = conn.execute(
        "DELETE FROM work_circle_items \
         WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3",
        params![server_id, account_id, thread_id],
    )?;
    Ok(deleted > 0)
}

/// Adds a chat to the Work Circle unless it is already there, leaving an
/// existing entry's stage, note and follow-up untouched.
pub fn add_work_circle_if_absent(
    conn: &Connection,
    input: &WorkCircleInput,
) -> Result<bool, ApiError> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM work_circle_items \
             WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3",
            params![input.server_id, input.account_id, input.thread_id],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_some() {
        return Ok(false);
    }
    let now = now_millis();
    conn.execute(
        "INSERT INTO work_circle_items \
         (server_id, account_id, thread_id, kind, display_name, company, stage, pinned_note, \
          next_followup_at, followup_reminded_at, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10, ?10)",
        params![
            input.server_id,
            input.account_id,
            input.thread_id,
            input.kind.as_db(),
            input.display_name,
            input.company,
            input.stage,
            input.pinned_note,
            input.next_followup_at,
            now,
        ],
    )?;
    Ok(true)
}

/// The Work Circle entries whose follow-up time has arrived and that have not
/// been reminded about yet.
pub fn due_followups(conn: &Connection, now: i64) -> Result<Vec<WorkCircleItem>, ApiError> {
    let mut stmt = conn.prepare(
        "SELECT server_id, account_id, thread_id, kind, display_name, company, stage, \
                pinned_note, next_followup_at, followup_reminded_at, created_at, updated_at \
         FROM work_circle_items \
         WHERE next_followup_at IS NOT NULL AND next_followup_at <= ?1 \
           AND followup_reminded_at IS NULL \
         ORDER BY next_followup_at ASC, thread_id ASC",
    )?;
    let rows = stmt.query_map(params![now], |row| {
        let kind: String = row.get(3)?;
        Ok(WorkCircleItem {
            server_id: row.get(0)?,
            account_id: row.get(1)?,
            thread_id: row.get(2)?,
            kind: WorkCircleKind::from_db(&kind),
            display_name: row.get(4)?,
            company: row.get(5)?,
            stage: row.get(6)?,
            pinned_note: row.get(7)?,
            next_followup_at: row.get(8)?,
            followup_reminded_at: row.get(9)?,
            created_at: row.get(10)?,
            updated_at: row.get(11)?,
        })
    })?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    Ok(items)
}

/// Records that one follow-up reminder was delivered, so it fires only once
/// per follow-up date.
pub fn ack_followup(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let updated = conn.execute(
        "UPDATE work_circle_items SET followup_reminded_at = ?1, updated_at = ?2 \
         WHERE server_id = ?3 AND account_id = ?4 AND thread_id = ?5",
        params![now, now, server_id, account_id, thread_id],
    )?;
    Ok(updated > 0)
}

/// Creates or replaces one Soul profile.
pub fn upsert_profile(conn: &Connection, input: &SoulInput) -> Result<PersonaProfile, ApiError> {
    let now = now_millis();
    conn.execute(
        "INSERT INTO persona_profiles \
         (server_id, account_id, thread_id, kind, relationship, attitude_and_style, my_role, \
          ai_guidance, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
         ON CONFLICT (server_id, account_id, thread_id) DO UPDATE SET \
           kind = excluded.kind, \
           relationship = excluded.relationship, \
           attitude_and_style = excluded.attitude_and_style, \
           my_role = excluded.my_role, \
           ai_guidance = excluded.ai_guidance, \
           updated_at = excluded.updated_at",
        params![
            input.server_id,
            input.account_id,
            input.thread_id,
            input.kind.as_db(),
            input.relationship,
            input.attitude_and_style,
            input.my_role,
            input.ai_guidance,
            now,
        ],
    )?;
    conn.query_row(
        "SELECT server_id, account_id, thread_id, kind, relationship, attitude_and_style, \
                my_role, ai_guidance, updated_at \
         FROM persona_profiles \
         WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3",
        params![input.server_id, input.account_id, input.thread_id],
        |row| {
            let kind: String = row.get(3)?;
            Ok(PersonaProfile {
                server_id: row.get(0)?,
                account_id: row.get(1)?,
                thread_id: row.get(2)?,
                kind: WorkCircleKind::from_db(&kind),
                relationship: row.get(4)?,
                attitude_and_style: row.get(5)?,
                my_role: row.get(6)?,
                ai_guidance: row.get(7)?,
                updated_at: row.get(8)?,
            })
        },
    )
    .map_err(ApiError::from)
}

/// Creates or replaces one group member persona.
pub fn upsert_member(
    conn: &Connection,
    input: &MemberInput,
) -> Result<GroupMemberPersona, ApiError> {
    let now = now_millis();
    conn.execute(
        "INSERT INTO persona_group_members \
         (server_id, account_id, thread_id, member_id, display_name, role_tag, persona_note, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
         ON CONFLICT (server_id, account_id, thread_id, member_id) DO UPDATE SET \
           display_name = excluded.display_name, \
           role_tag = excluded.role_tag, \
           persona_note = excluded.persona_note, \
           updated_at = excluded.updated_at",
        params![
            input.server_id,
            input.account_id,
            input.thread_id,
            input.member_id,
            input.display_name,
            input.role_tag,
            input.persona_note,
            now,
        ],
    )?;
    conn.query_row(
        "SELECT server_id, account_id, thread_id, member_id, display_name, role_tag, persona_note, updated_at \
         FROM persona_group_members \
         WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3 AND member_id = ?4",
        params![
            input.server_id,
            input.account_id,
            input.thread_id,
            input.member_id
        ],
        |row| {
            Ok(GroupMemberPersona {
                server_id: row.get(0)?,
                account_id: row.get(1)?,
                thread_id: row.get(2)?,
                member_id: row.get(3)?,
                display_name: row.get(4)?,
                role_tag: row.get(5)?,
                persona_note: row.get(6)?,
                updated_at: row.get(7)?,
            })
        },
    )
    .map_err(ApiError::from)
}

/// Removes one group member persona. The member's own 1v1 Soul profile, which
/// group members inherit from, is left alone.
pub fn delete_member(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
    member_id: &str,
) -> Result<bool, ApiError> {
    let deleted = conn.execute(
        "DELETE FROM persona_group_members \
         WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3 AND member_id = ?4",
        params![server_id, account_id, thread_id, member_id],
    )?;
    Ok(deleted > 0)
}

/// The Work Circle entry, Soul profile and enriched group members of one chat.
pub fn soul_bundle(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
) -> Result<ThreadSoulBundle, ApiError> {
    crate::core::soul::load_thread_soul_bundle(conn, server_id, account_id, thread_id)
}
