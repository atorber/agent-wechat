//! Row shapes shared by the Workplace knowledge builder and Today summary.

use serde::Serialize;

#[derive(Clone, Debug, Default)]
pub(super) struct WorkCircleEntry {
    pub thread_id: String,
    pub kind: String,
    pub display_name: String,
    pub company: String,
    pub stage: String,
    pub pinned_note: String,
    pub next_followup_at: Option<i64>,
    pub relationship: String,
    pub attitude_and_style: String,
    pub my_role: String,
    pub ai_guidance: String,
    pub updated_at: i64,
    pub members: Vec<MemberEntry>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct MemberEntry {
    pub display_name: String,
    pub role_tag: String,
    pub persona_note: String,
    pub relationship: String,
    pub attitude_and_style: String,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(super) struct TodoEntry {
    pub id: String,
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub text: String,
    pub source_message_id: Option<String>,
    pub source_sender_name: Option<String>,
    pub due_at: Option<i64>,
    pub priority: String,
    pub updated_at: i64,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(super) struct NoteEntry {
    pub id: String,
    pub thread_id: String,
    pub title: String,
    pub content_md: String,
    pub tags_json: String,
    pub pinned: bool,
    pub updated_at: i64,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(super) struct FileEntry {
    pub id: String,
    pub thread_id: String,
    pub file_name: String,
    pub file_ext: String,
    pub category: String,
    pub sender_name: Option<String>,
    pub message_at: i64,
    pub created_at: i64,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(super) struct LinkEntry {
    pub id: String,
    pub thread_id: String,
    pub url: String,
    pub domain: String,
    pub source_kind: String,
    pub title: String,
    pub description: Option<String>,
    pub sender_name: Option<String>,
    pub ai_summary: Option<String>,
    pub is_read: bool,
    pub is_starred: bool,
    pub message_at: i64,
    pub created_at: i64,
}

#[derive(Clone, Debug)]
pub(super) struct ReportEntry {
    pub day: String,
    pub thread_id: String,
    pub thread_name: String,
    pub kind: String,
    pub content: String,
    pub generation: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryTodo {
    pub id: String,
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub text: String,
    pub completed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_sender_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_at: Option<i64>,
    pub priority: String,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryFollowup {
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub kind: String,
    pub display_name: String,
    pub company: String,
    pub stage: String,
    pub pinned_note: String,
    pub next_followup_at: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryFile {
    pub id: String,
    pub thread_id: String,
    pub file_name: String,
    pub file_ext: String,
    pub category: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
    pub message_at: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryLink {
    pub id: String,
    pub thread_id: String,
    pub url: String,
    pub domain: String,
    pub source_kind: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai_summary: Option<String>,
    pub is_starred: bool,
    pub message_at: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryReport {
    pub day: String,
    pub thread_id: String,
    pub thread_name: String,
    pub kind: String,
    pub content: String,
    pub generation: i64,
    pub created_at: i64,
    pub updated_at: i64,
}
