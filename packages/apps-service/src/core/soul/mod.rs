//! Shared Work Circle whitelist and Contact/Group Soul context core.
//!
//! Owns `work_circle_items`, `persona_profiles`, and `persona_group_members`
//! inside `apps.db`, and exposes read & prompt-formatting helpers shared by
//! Context (`apps/context`), Daily Report / Catch-up (`apps/report`), Assistant
//! / Global Copilot (`apps/assistant`), and Push Rules (`apps/push_rules`).

use crate::core::{app::Migration, error::ApiError};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const CORE_SOUL_APP_ID: &str = "core_soul";
const MAX_MULTI_THREAD_SOULS: usize = 50;

pub const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    sql: r#"
CREATE TABLE IF NOT EXISTS work_circle_items (
  server_id            TEXT NOT NULL DEFAULT '',
  account_id           TEXT NOT NULL,
  thread_id            TEXT NOT NULL,
  kind                 TEXT NOT NULL DEFAULT 'direct',
  display_name         TEXT NOT NULL DEFAULT '',
  company              TEXT NOT NULL DEFAULT '',
  stage                TEXT NOT NULL DEFAULT '',
  pinned_note          TEXT NOT NULL DEFAULT '',
  next_followup_at     INTEGER,
  followup_reminded_at INTEGER,
  created_at           INTEGER NOT NULL,
  updated_at           INTEGER NOT NULL,
  PRIMARY KEY (server_id, account_id, thread_id)
);

CREATE INDEX IF NOT EXISTS idx_work_circle_due_followups
  ON work_circle_items (next_followup_at)
  WHERE next_followup_at IS NOT NULL AND followup_reminded_at IS NULL;

CREATE TABLE IF NOT EXISTS persona_profiles (
  server_id          TEXT NOT NULL DEFAULT '',
  account_id         TEXT NOT NULL,
  thread_id          TEXT NOT NULL,
  kind               TEXT NOT NULL DEFAULT 'direct',
  relationship       TEXT NOT NULL DEFAULT '',
  attitude_and_style TEXT NOT NULL DEFAULT '',
  my_role            TEXT NOT NULL DEFAULT '',
  ai_guidance        TEXT NOT NULL DEFAULT '',
  updated_at         INTEGER NOT NULL,
  PRIMARY KEY (server_id, account_id, thread_id)
);

CREATE TABLE IF NOT EXISTS persona_group_members (
  server_id    TEXT NOT NULL DEFAULT '',
  account_id   TEXT NOT NULL,
  thread_id    TEXT NOT NULL,
  member_id    TEXT NOT NULL,
  display_name TEXT NOT NULL DEFAULT '',
  role_tag     TEXT NOT NULL DEFAULT '',
  persona_note TEXT NOT NULL DEFAULT '',
  updated_at   INTEGER NOT NULL,
  PRIMARY KEY (server_id, account_id, thread_id, member_id)
);
"#,
}];

/// Whether a Work Circle entry or Soul profile describes a 1v1 chat or group.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkCircleKind {
    #[default]
    Direct,
    Group,
}

impl WorkCircleKind {
    pub fn as_db(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Group => "group",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw {
            "group" => Self::Group,
            _ => Self::Direct,
        }
    }
}

/// One whitelisted customer (direct) or project group (group) in the Work Circle.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkCircleItem {
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub kind: WorkCircleKind,
    pub display_name: String,
    pub company: String,
    pub stage: String,
    pub pinned_note: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_followup_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub followup_reminded_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// User-authored Soul profile for one direct contact or one group chat.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PersonaProfile {
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub kind: WorkCircleKind,
    pub relationship: String,
    pub attitude_and_style: String,
    pub my_role: String,
    pub ai_guidance: String,
    pub updated_at: i64,
}

/// User-authored role and persona note for one member inside a group chat.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GroupMemberPersona {
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub member_id: String,
    pub display_name: String,
    pub role_tag: String,
    pub persona_note: String,
    pub updated_at: i64,
}

/// Group member persona enriched with inherited 1v1 direct Soul fields when present.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedMemberPersona {
    pub member_id: String,
    pub display_name: String,
    pub role_tag: String,
    pub persona_note: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inherited_relationship: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inherited_attitude_and_style: Option<String>,
    pub updated_at: i64,
}

/// Full Work Circle + Soul context assembled for one conversation.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSoulBundle {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_circle: Option<WorkCircleItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<PersonaProfile>,
    #[serde(default)]
    pub group_members: Vec<ResolvedMemberPersona>,
}

fn non_empty_opt(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn map_work_circle(row: &Row<'_>) -> rusqlite::Result<WorkCircleItem> {
    let kind_raw: String = row.get(3)?;
    Ok(WorkCircleItem {
        server_id: row.get(0)?,
        account_id: row.get(1)?,
        thread_id: row.get(2)?,
        kind: WorkCircleKind::from_db(&kind_raw),
        display_name: row.get(4)?,
        company: row.get(5)?,
        stage: row.get(6)?,
        pinned_note: row.get(7)?,
        next_followup_at: row.get(8)?,
        followup_reminded_at: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn map_persona_profile(row: &Row<'_>) -> rusqlite::Result<PersonaProfile> {
    let kind_raw: String = row.get(3)?;
    Ok(PersonaProfile {
        server_id: row.get(0)?,
        account_id: row.get(1)?,
        thread_id: row.get(2)?,
        kind: WorkCircleKind::from_db(&kind_raw),
        relationship: row.get(4)?,
        attitude_and_style: row.get(5)?,
        my_role: row.get(6)?,
        ai_guidance: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn map_resolved_member(row: &Row<'_>) -> rusqlite::Result<ResolvedMemberPersona> {
    Ok(ResolvedMemberPersona {
        member_id: row.get(0)?,
        display_name: row.get(1)?,
        role_tag: row.get(2)?,
        persona_note: row.get(3)?,
        inherited_relationship: non_empty_opt(row.get(4)?),
        inherited_attitude_and_style: non_empty_opt(row.get(5)?),
        updated_at: row.get(6)?,
    })
}

/// Lists all Work Circle entries for one `(server_id, account_id)`.
pub fn list_work_circle_items(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
) -> Result<Vec<WorkCircleItem>, ApiError> {
    let mut stmt = conn.prepare(
        "SELECT server_id, account_id, thread_id, kind, display_name, company, stage, \
                pinned_note, next_followup_at, followup_reminded_at, created_at, updated_at \
         FROM work_circle_items \
         WHERE server_id = ?1 AND account_id = ?2 \
         ORDER BY updated_at DESC, thread_id ASC",
    )?;
    let rows = stmt.query_map(params![server_id, account_id], map_work_circle)?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    Ok(items)
}

/// Loads the Work Circle item, Soul profile, and enriched group member personas
/// for one conversation. Group members automatically inherit `relationship` and
/// `attitude_and_style` from any matching 1v1 direct `persona_profiles` row.
pub fn load_thread_soul_bundle(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
) -> Result<ThreadSoulBundle, ApiError> {
    let work_circle = conn
        .query_row(
            "SELECT server_id, account_id, thread_id, kind, display_name, company, stage, \
                    pinned_note, next_followup_at, followup_reminded_at, created_at, updated_at \
             FROM work_circle_items \
             WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3",
            params![server_id, account_id, thread_id],
            map_work_circle,
        )
        .optional()?;

    let profile = conn
        .query_row(
            "SELECT server_id, account_id, thread_id, kind, relationship, attitude_and_style, \
                    my_role, ai_guidance, updated_at \
             FROM persona_profiles \
             WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3",
            params![server_id, account_id, thread_id],
            map_persona_profile,
        )
        .optional()?;

    let mut stmt = conn.prepare(
        "SELECT m.member_id, m.display_name, m.role_tag, m.persona_note, \
                p.relationship, p.attitude_and_style, m.updated_at \
         FROM persona_group_members m \
         LEFT JOIN persona_profiles p \
           ON p.server_id = m.server_id \
          AND p.account_id = m.account_id \
          AND p.thread_id = m.member_id \
          AND p.kind = 'direct' \
         WHERE m.server_id = ?1 AND m.account_id = ?2 AND m.thread_id = ?3 \
         ORDER BY m.updated_at DESC, m.member_id ASC",
    )?;
    let rows = stmt.query_map(
        params![server_id, account_id, thread_id],
        map_resolved_member,
    )?;
    let mut group_members = Vec::new();
    for row in rows {
        group_members.push(row?);
    }

    Ok(ThreadSoulBundle {
        work_circle,
        profile,
        group_members,
    })
}

fn push_non_empty(lines: &mut Vec<String>, label: &str, value: &str) {
    let trimmed = value.trim();
    if !trimmed.is_empty() {
        lines.push(format!("- {label}: {trimmed}"));
    }
}

fn format_bundle_lines(bundle: &ThreadSoulBundle) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(ref item) = bundle.work_circle {
        let kind_label = match item.kind {
            WorkCircleKind::Direct => "Key Contact (direct)",
            WorkCircleKind::Group => "Core Project Group (group)",
        };
        lines.push(format!("- Work Circle Type: {kind_label}"));
        push_non_empty(&mut lines, "Name", &item.display_name);
        push_non_empty(&mut lines, "Company", &item.company);
        push_non_empty(&mut lines, "Stage", &item.stage);
        push_non_empty(&mut lines, "Pinned Note", &item.pinned_note);
    }
    if let Some(ref profile) = bundle.profile {
        push_non_empty(
            &mut lines,
            "Relationship / Positioning",
            &profile.relationship,
        );
        push_non_empty(&mut lines, "Attitude & Style", &profile.attitude_and_style);
        push_non_empty(&mut lines, "My Role", &profile.my_role);
        push_non_empty(&mut lines, "AI Guidance", &profile.ai_guidance);
    }
    let member_lines: Vec<String> = bundle
        .group_members
        .iter()
        .filter_map(format_member_line)
        .collect();
    if !member_lines.is_empty() {
        lines.push("- Key Group Members:".to_string());
        for line in member_lines {
            lines.push(format!("  - {line}"));
        }
    }
    lines
}

fn format_member_line(member: &ResolvedMemberPersona) -> Option<String> {
    let mut parts = Vec::new();
    if !member.role_tag.trim().is_empty() {
        parts.push(format!("role={}", member.role_tag.trim()));
    }
    if !member.persona_note.trim().is_empty() {
        parts.push(member.persona_note.trim().to_string());
    }
    if let Some(ref rel) = member.inherited_relationship {
        parts.push(format!("contact_relationship={rel}"));
    }
    if let Some(ref style) = member.inherited_attitude_and_style {
        parts.push(format!("contact_style={style}"));
    }
    if parts.is_empty() {
        return None;
    }
    let label = if member.display_name.trim().is_empty() {
        member.member_id.trim()
    } else {
        member.display_name.trim()
    };
    Some(format!("{label}: {}", parts.join("; ")))
}

/// Neutralizes XML-like angle brackets inside untrusted context text so a
/// third-party display name or note cannot close `<soul_context>`.
fn escape_context_tags(raw: &str) -> String {
    raw.replace('<', "&lt;").replace('>', "&gt;")
}

/// Formats one conversation's Work Circle & Soul context as a concise prompt block,
/// or returns `None` when no context has been saved.
pub fn format_thread_soul_prompt(bundle: &ThreadSoulBundle) -> Option<String> {
    let lines = format_bundle_lines(bundle);
    if lines.is_empty() {
        return None;
    }
    let body = escape_context_tags(&lines.join("\n"));
    Some(format!("<soul_context>\n{body}\n</soul_context>"))
}

/// Formats Soul context blocks across multiple conversations (deduped, capped at 50)
/// for account-wide daily reports. Returns `None` when none have saved context.
pub fn format_multi_thread_soul_prompt(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    thread_ids: &[String],
) -> Result<Option<String>, ApiError> {
    let mut seen = HashSet::new();
    let mut sections = Vec::new();
    for raw_id in thread_ids {
        let tid = raw_id.trim();
        if tid.is_empty() || !seen.insert(tid.to_string()) {
            continue;
        }
        if seen.len() > MAX_MULTI_THREAD_SOULS {
            break;
        }
        let bundle = load_thread_soul_bundle(conn, server_id, account_id, tid)?;
        let lines = format_bundle_lines(&bundle);
        if lines.is_empty() {
            continue;
        }
        let title = bundle
            .work_circle
            .as_ref()
            .map(|item| item.display_name.trim())
            .filter(|name| !name.is_empty())
            .unwrap_or(tid);
        sections.push(format!("### {title} ({tid})\n{}", lines.join("\n")));
    }
    if sections.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!(
        "<soul_context>\n{}\n</soul_context>",
        sections.join("\n\n")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::db::DbPool;

    fn setup_db() -> DbPool {
        let db = DbPool::open_in_memory().unwrap();
        db.apply_migrations(CORE_SOUL_APP_ID, MIGRATIONS).unwrap();
        db
    }

    #[tokio::test]
    async fn empty_bundle_returns_none_prompt() {
        let db = setup_db();
        let prompt = db
            .run(|conn| {
                let bundle = load_thread_soul_bundle(conn, "srv", "acc", "missing")?;
                Ok(format_thread_soul_prompt(&bundle))
            })
            .await
            .unwrap();
        assert!(prompt.is_none());
    }

    #[tokio::test]
    async fn group_members_inherit_direct_contact_soul_and_format_prompts() {
        let db = setup_db();
        let (single_prompt, group_prompt, multi_prompt, items) = db
            .run(|conn| {
                conn.execute(
                    "INSERT INTO work_circle_items ( \
                       server_id, account_id, thread_id, kind, display_name, company, stage, \
                       pinned_note, next_followup_at, followup_reminded_at, created_at, updated_at \
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10, ?10)",
                    params![
                        "srv",
                        "acc",
                        "wxid_boss",
                        "direct",
                        "Zhang",
                        "Acme",
                        "contracting",
                        "Prefers bottom-line numbers",
                        1_700_000_000_000i64,
                        100i64
                    ],
                )?;
                conn.execute(
                    "INSERT INTO persona_profiles ( \
                       server_id, account_id, thread_id, kind, relationship, attitude_and_style, \
                       my_role, ai_guidance, updated_at \
                     ) VALUES (?1, ?2, ?3, 'direct', ?4, ?5, '', ?6, 100)",
                    params![
                        "srv",
                        "acc",
                        "wxid_boss",
                        "Client decision-maker",
                        "Fast-paced, price-sensitive",
                        "Lead with conclusions"
                    ],
                )?;
                conn.execute(
                    "INSERT INTO persona_profiles ( \
                       server_id, account_id, thread_id, kind, relationship, attitude_and_style, \
                       my_role, ai_guidance, updated_at \
                     ) VALUES (?1, ?2, ?3, 'group', ?4, ?5, ?6, '', 200)",
                    params![
                        "srv",
                        "acc",
                        "proj@chatroom",
                        "Q4 delivery group",
                        "Formal external group",
                        "Vendor PM"
                    ],
                )?;
                conn.execute(
                    "INSERT INTO persona_group_members ( \
                       server_id, account_id, thread_id, member_id, display_name, role_tag, \
                       persona_note, updated_at \
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 250)",
                    params![
                        "srv",
                        "acc",
                        "proj@chatroom",
                        "wxid_boss",
                        "Zhang",
                        "Decision maker",
                        "Approves milestones"
                    ],
                )?;
                let direct = load_thread_soul_bundle(conn, "srv", "acc", "wxid_boss")?;
                let group = load_thread_soul_bundle(conn, "srv", "acc", "proj@chatroom")?;
                let multi = format_multi_thread_soul_prompt(
                    conn,
                    "srv",
                    "acc",
                    &[
                        "wxid_boss".to_string(),
                        "proj@chatroom".to_string(),
                        "wxid_boss".to_string(),
                        "empty".to_string(),
                    ],
                )?;
                let list = list_work_circle_items(conn, "srv", "acc")?;
                Ok((
                    format_thread_soul_prompt(&direct),
                    format_thread_soul_prompt(&group),
                    multi,
                    list,
                ))
            })
            .await
            .unwrap();

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].stage, "contracting");

        let direct_text = single_prompt.unwrap();
        assert!(direct_text.contains("<soul_context>"));
        assert!(direct_text.contains("Client decision-maker"));
        assert!(direct_text.contains("Lead with conclusions"));

        let group_text = group_prompt.unwrap();
        assert!(group_text.contains("Vendor PM"));
        assert!(group_text.contains("role=Decision maker"));
        assert!(group_text.contains("contact_relationship=Client decision-maker"));
        assert!(group_text.contains("contact_style=Fast-paced, price-sensitive"));

        let multi_text = multi_prompt.unwrap();
        assert!(multi_text.contains("### Zhang (wxid_boss)"));
        assert!(multi_text.contains("### proj@chatroom (proj@chatroom)"));
        assert_eq!(multi_text.matches("### Zhang").count(), 1);
        assert!(!multi_text.contains("empty"));
    }
}
