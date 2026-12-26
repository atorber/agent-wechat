//! Size-bounded `<workplace_knowledge>` prompt assembly for Global Copilot.

use super::query;
use super::types::{FileEntry, LinkEntry, NoteEntry, ReportEntry, TodoEntry, WorkCircleEntry};
use crate::core::error::ApiError;
use rusqlite::Connection;
use std::cmp::Reverse;

pub(super) const MAX_KNOWLEDGE_CHARS: usize = 12_000;
pub(super) const OPEN_TAG: &str = "<workplace_knowledge>";
pub(super) const CLOSE_TAG: &str = "</workplace_knowledge>";

const MAX_WORK_CIRCLE: usize = 8;
const MAX_TODOS: usize = 8;
const MAX_NOTES: usize = 6;
const MAX_FILES: usize = 8;
const MAX_LINKS: usize = 8;
const MAX_REPORTS: usize = 3;
const MAX_NOTE_CHARS: usize = 900;
const MAX_REPORT_CHARS: usize = 1_600;
const MAX_LINK_SUMMARY_CHARS: usize = 500;
const MAX_DESCRIPTION_CHARS: usize = 300;
const MAX_PINNED_CHARS: usize = 300;
const MAX_PROFILE_CHARS: usize = 400;

fn clip(text: &str, limit: usize) -> String {
    let cleaned = text.trim();
    if cleaned.chars().count() <= limit {
        return cleaned.replace('\n', " ");
    }
    let mut out: String = cleaned.chars().take(limit.saturating_sub(1)).collect();
    out.push('…');
    out.replace('\n', " ")
}

fn push_field(lines: &mut Vec<String>, indent: &str, label: &str, value: &str) {
    let trimmed = value.trim();
    if !trimmed.is_empty() {
        lines.push(format!("{indent}- {label}: {trimmed}"));
    }
}

fn format_work_circle(entries: &[WorkCircleEntry]) -> Vec<String> {
    if entries.is_empty() {
        return Vec::new();
    }
    let mut lines = vec!["## Work Circle (customers & project groups)".to_string()];
    for entry in entries {
        let name = if entry.display_name.trim().is_empty() {
            entry.thread_id.as_str()
        } else {
            entry.display_name.trim()
        };
        let kind = if entry.kind == "group" {
            "project group"
        } else {
            "customer / direct contact"
        };
        let mut head = format!("- {name} [{kind}] (thread={})", entry.thread_id);
        if !entry.company.trim().is_empty() {
            head.push_str(&format!(", company={}", entry.company.trim()));
        }
        if !entry.stage.trim().is_empty() {
            head.push_str(&format!(", stage={}", entry.stage.trim()));
        }
        if let Some(due) = entry.next_followup_at {
            head.push_str(&format!(", follow-up-due={due}"));
        }
        lines.push(head);
        push_field(
            &mut lines,
            "  ",
            "Pinned note",
            &clip(&entry.pinned_note, MAX_PINNED_CHARS),
        );
        push_field(
            &mut lines,
            "  ",
            "Relationship",
            &clip(&entry.relationship, MAX_PROFILE_CHARS),
        );
        push_field(
            &mut lines,
            "  ",
            "Attitude & style",
            &clip(&entry.attitude_and_style, MAX_PROFILE_CHARS),
        );
        push_field(
            &mut lines,
            "  ",
            "My role",
            &clip(&entry.my_role, MAX_PROFILE_CHARS),
        );
        push_field(
            &mut lines,
            "  ",
            "AI guidance",
            &clip(&entry.ai_guidance, MAX_PROFILE_CHARS),
        );
        for member in &entry.members {
            let mut parts = Vec::new();
            if !member.role_tag.trim().is_empty() {
                parts.push(format!("role={}", member.role_tag.trim()));
            }
            if !member.persona_note.trim().is_empty() {
                parts.push(clip(&member.persona_note, MAX_PROFILE_CHARS));
            }
            if !member.relationship.trim().is_empty() {
                parts.push(format!("relationship={}", member.relationship.trim()));
            }
            if !member.attitude_and_style.trim().is_empty() {
                parts.push(format!("style={}", member.attitude_and_style.trim()));
            }
            if !parts.is_empty() {
                let label = if member.display_name.trim().is_empty() {
                    "member"
                } else {
                    member.display_name.trim()
                };
                lines.push(format!("  - Member {label}: {}", parts.join("; ")));
            }
        }
    }
    lines
}

fn format_todos(todos: &[TodoEntry]) -> Vec<String> {
    if todos.is_empty() {
        return Vec::new();
    }
    let mut lines = vec!["## Open todos".to_string()];
    for todo in todos {
        let priority = if todo.priority == "high" {
            "HIGH"
        } else {
            todo.priority.as_str()
        };
        let mut line = format!("- [{priority}]");
        if let Some(due) = todo.due_at {
            line.push_str(&format!(" due={due}"));
        }
        line.push_str(&format!(
            " (thread={}): {}",
            todo.thread_id,
            clip(&todo.text, MAX_NOTE_CHARS)
        ));
        lines.push(line);
    }
    lines
}

fn format_notes(notes: &[NoteEntry]) -> Vec<String> {
    if notes.is_empty() {
        return Vec::new();
    }
    let mut lines = vec!["## Notes".to_string()];
    for note in notes {
        let title = if note.title.trim().is_empty() {
            "Untitled note"
        } else {
            note.title.trim()
        };
        let mut head = format!("- {title}");
        if note.pinned {
            head.push_str(" [pinned]");
        }
        head.push_str(&format!(" (thread={}): ", note.thread_id));
        head.push_str(&clip(&note.content_md, MAX_NOTE_CHARS));
        lines.push(head);
    }
    lines
}

fn format_files(files: &[FileEntry]) -> Vec<String> {
    if files.is_empty() {
        return Vec::new();
    }
    let mut lines = vec!["## Recent / relevant files".to_string()];
    for file in files {
        let sender = file.sender_name.as_deref().unwrap_or("unknown sender");
        lines.push(format!(
            "- {} [{}] from {} (thread={}, at={})",
            file.file_name,
            file.category,
            sender,
            file.thread_id,
            file.message_at.max(file.created_at)
        ));
    }
    lines
}

fn format_links(links: &[LinkEntry]) -> Vec<String> {
    if links.is_empty() {
        return Vec::new();
    }
    let mut lines = vec!["## Recent / relevant links".to_string()];
    for link in links {
        let title = if link.title.trim().is_empty() {
            &link.url
        } else {
            link.title.trim()
        };
        let mut head = format!("- {title} ({})", link.domain);
        if !link.is_read {
            head.push_str(" [unread]");
        }
        if link.is_starred {
            head.push_str(" [starred]");
        }
        head.push_str(&format!(" (thread={}): {}", link.thread_id, link.url));
        lines.push(head);
        if let Some(description) = link.description.as_deref() {
            push_field(
                &mut lines,
                "  ",
                "Description",
                &clip(description, MAX_DESCRIPTION_CHARS),
            );
        }
        if let Some(summary) = link.ai_summary.as_deref() {
            push_field(
                &mut lines,
                "  ",
                "Cached AI summary",
                &clip(summary, MAX_LINK_SUMMARY_CHARS),
            );
        }
    }
    lines
}

fn format_reports(reports: &[ReportEntry]) -> Vec<String> {
    if reports.is_empty() {
        return Vec::new();
    }
    let mut lines = vec!["## Latest daily reports (all chats)".to_string()];
    for report in reports {
        lines.push(format!(
            "- {} (generation={}, updatedAt={}): {}",
            report.day,
            report.generation,
            report.updated_at,
            clip(&report.content, MAX_REPORT_CHARS)
        ));
    }
    lines
}

fn neutralize_tags(knowledge: &str) -> String {
    knowledge.replace('<', "&lt;").replace('>', "&gt;")
}

fn assemble(knowledge: &str) -> String {
    let escaped = neutralize_tags(knowledge);
    let mut out = String::with_capacity(escaped.len() + OPEN_TAG.len() + CLOSE_TAG.len() + 2);
    out.push_str(OPEN_TAG);
    out.push('\n');
    out.push_str(&escaped);
    if !escaped.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(CLOSE_TAG);
    out
}

/// Keeps the full block, including both tags and a clean closing tag, below
/// `MAX_KNOWLEDGE_CHARS` characters on a char boundary.
fn clamp_block(block: String) -> String {
    if block.chars().count() <= MAX_KNOWLEDGE_CHARS {
        return block;
    }
    let suffix = format!("\n... (truncated)\n{CLOSE_TAG}");
    let budget = MAX_KNOWLEDGE_CHARS.saturating_sub(suffix.chars().count());
    let prefix = format!("{OPEN_TAG}\n");
    let mut out = String::new();
    out.push_str(&prefix);
    let body_budget = budget.saturating_sub(prefix.chars().count());
    for ch in block.chars().skip(prefix.chars().count()).take(body_budget) {
        out.push(ch);
    }
    out.push_str(&suffix);
    out
}

/// Builds the Global Copilot's read-only Workplace knowledge block.
///
/// The block is sourced strictly from `apps.db` Workplace tables. Raw chats are
/// never queried, and a missing table contributes nothing instead of failing.
pub fn build(
    conn: &Connection,
    server_id: &str,
    account_id: &str,
    prompt: &str,
) -> Result<Option<String>, ApiError> {
    let keywords = query::prompt_keywords(prompt);
    let mut work_circle = query::load_work_circle(conn, server_id, account_id)?;
    work_circle.sort_by_key(|entry| {
        (
            entry.next_followup_at.is_none(),
            entry.next_followup_at.unwrap_or(i64::MAX),
            Reverse(entry.updated_at),
        )
    });
    let mut todos = query::load_pending_todos(conn, server_id, account_id, usize::MAX)?;
    todos.sort_by_key(|todo| {
        let priority_rank = match todo.priority.as_str() {
            "high" => 0,
            "normal" => 1,
            _ => 2,
        };
        let group = if todo.due_at.is_some() {
            0
        } else if todo.priority == "high" {
            1
        } else {
            2
        };
        (
            group,
            todo.due_at.unwrap_or(i64::MAX),
            priority_rank,
            Reverse(todo.updated_at),
        )
    });
    todos.truncate(MAX_TODOS);
    let notes = query::load_notes(conn, server_id, account_id, &keywords, MAX_NOTES)?;
    let files = query::load_files(conn, server_id, account_id, &keywords, MAX_FILES)?;
    let links = query::load_links(conn, server_id, account_id, &keywords, MAX_LINKS)?;
    let reports = query::load_reports(conn, server_id, account_id, MAX_REPORTS)?;

    let has_knowledge = !work_circle.is_empty()
        || !todos.is_empty()
        || !notes.is_empty()
        || !files.is_empty()
        || !links.is_empty()
        || !reports.is_empty();
    if !has_knowledge {
        return Ok(None);
    }

    let mut lines = vec![
        "The following Workplace knowledge comes only from apps.db Workplace tables; raw non-Work-Circle chat messages are never included.".to_string(),
    ];
    let work_circle: Vec<_> = work_circle.into_iter().take(MAX_WORK_CIRCLE).collect();
    lines.extend(format_work_circle(&work_circle));
    lines.extend(format_todos(&todos));
    lines.extend(format_notes(&notes));
    lines.extend(format_files(&files));
    lines.extend(format_links(&links));
    lines.extend(format_reports(&reports));
    Ok(Some(clamp_block(assemble(&lines.join("\n")))))
}
