//! AI drafts of a Contact / Group Soul profile.
//!
//! The model is shown a trimmed transcript of the chat plus whatever Soul
//! already exists, and answers with one JSON object. The draft is returned to
//! the client for review; nothing is written to SQLite here.

use crate::core::{
    error::ApiError,
    llm::{CompletionRequest, LlmMessage, LlmPurpose, LlmRole},
    soul::{PersonaProfile, WorkCircleKind},
};
use serde::{Deserialize, Serialize};

/// How many messages of the chat are sent to the model.
const MAX_MESSAGES: usize = 60;
/// The longest slice of one message the model sees.
const MAX_MESSAGE_CHARS: usize = 600;
const MAX_FIELD_CHARS: usize = 1_200;
const MAX_MEMBERS: usize = 20;

const SYSTEM_PROMPT: &str = "You write a compact Soul profile for one WeChat chat so an AI assistant can answer in it with the right \
relationship, tone and role. Use only what the transcript shows; leave a field empty when the transcript does not support it. \
Answer with one JSON object and nothing else, in this shape: \
{\"relationship\":\"\",\"attitudeAndStyle\":\"\",\"myRole\":\"\",\"aiGuidance\":\"\",\"suggestedMembers\":[{\"memberId\":\"\",\
\"displayName\":\"\",\"roleTag\":\"\",\"personaNote\":\"\"}]}. \
`relationship` is who the other side is to the user, `attitudeAndStyle` how they communicate, `myRole` the user's own role in \
this chat, and `aiGuidance` how the assistant should write here. `suggestedMembers` is empty for a one-to-one chat; for a group \
it lists the people who matter, each with a short role tag and one line of evidence.";

/// One chat message sent to the model.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftMessage {
    pub sender_name: String,
    #[serde(default)]
    pub is_self: bool,
    pub text: String,
}

/// The Soul already saved for this chat, so a draft improves it instead of
/// replacing it blindly.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentSoul {
    #[serde(default)]
    pub relationship: String,
    #[serde(default)]
    pub attitude_and_style: String,
    #[serde(default)]
    pub my_role: String,
    #[serde(default)]
    pub ai_guidance: String,
}

impl CurrentSoul {
    /// The saved Soul of one chat, or an empty one.
    pub fn from_profile(profile: Option<&PersonaProfile>) -> Self {
        profile.map_or_else(Self::default, |profile| Self {
            relationship: profile.relationship.clone(),
            attitude_and_style: profile.attitude_and_style.clone(),
            my_role: profile.my_role.clone(),
            ai_guidance: profile.ai_guidance.clone(),
        })
    }
}

/// What the client sends to `POST /soul/draft`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftRequest {
    #[serde(default)]
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    #[serde(default)]
    pub kind: WorkCircleKind,
    #[serde(default)]
    pub chat_name: String,
    #[serde(default)]
    pub messages: Vec<DraftMessage>,
    #[serde(default)]
    pub current_soul: Option<CurrentSoul>,
}

/// One group member the model suggests tagging.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SuggestedMember {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_id: Option<String>,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub role_tag: String,
    #[serde(default)]
    pub persona_note: String,
}

/// The draft the client reviews before saving anything.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SoulDraft {
    #[serde(default)]
    pub relationship: String,
    #[serde(default)]
    pub attitude_and_style: String,
    #[serde(default)]
    pub my_role: String,
    #[serde(default)]
    pub ai_guidance: String,
    #[serde(default)]
    pub suggested_members: Vec<SuggestedMember>,
}

fn clip(raw: &str, max_chars: usize) -> String {
    raw.trim().chars().take(max_chars).collect()
}

/// The prompt describing the chat and the Soul that already exists.
pub fn build_prompt(request: &DraftRequest) -> String {
    let kind_label = match request.kind {
        WorkCircleKind::Direct => "one-to-one chat with one contact",
        WorkCircleKind::Group => "group chat",
    };
    let mut lines = vec![
        format!("Chat kind: {kind_label}"),
        format!("Chat name: {}", clip(&request.chat_name, MAX_FIELD_CHARS)),
    ];
    if let Some(current) = request.current_soul.as_ref() {
        let saved: Vec<String> = [
            ("relationship", current.relationship.as_str()),
            ("attitudeAndStyle", current.attitude_and_style.as_str()),
            ("myRole", current.my_role.as_str()),
            ("aiGuidance", current.ai_guidance.as_str()),
        ]
        .iter()
        .filter(|(_, value)| !value.trim().is_empty())
        .map(|(name, value)| format!("- {name}: {}", clip(value, MAX_FIELD_CHARS)))
        .collect();
        if !saved.is_empty() {
            lines.push("Soul already saved (improve it, keep what still holds):".to_string());
            lines.extend(saved);
        }
    }
    let messages: Vec<&DraftMessage> = request.messages.iter().rev().take(MAX_MESSAGES).collect();
    lines.push("Transcript (newest last):".to_string());
    if messages.is_empty() {
        lines.push("(no messages available)".to_string());
    }
    for message in messages.iter().rev() {
        let who = if message.is_self {
            "Me".to_string()
        } else {
            clip(&message.sender_name, MAX_FIELD_CHARS)
        };
        lines.push(format!("{who}: {}", clip(&message.text, MAX_MESSAGE_CHARS)));
    }
    lines.join("\n")
}

/// The completion request sent to the configured provider.
pub fn completion_request(request: &DraftRequest) -> CompletionRequest {
    CompletionRequest {
        purpose: LlmPurpose::SoulDraft,
        messages: vec![
            LlmMessage {
                role: LlmRole::System,
                content: SYSTEM_PROMPT.to_string(),
            },
            LlmMessage {
                role: LlmRole::User,
                content: build_prompt(request),
            },
        ],
        temperature: Some(0.2),
        max_tokens: Some(1_200),
        provider_override: None,
        model_override: None,
    }
}

/// The JSON object inside a model answer that may be fenced or wrapped in prose.
fn extract_json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        return None;
    }
    Some(&text[start..=end])
}

/// Parses a model answer into a draft, dropping empty member suggestions.
pub fn parse_draft(text: &str) -> Result<SoulDraft, ApiError> {
    let raw = extract_json_object(text)
        .ok_or_else(|| ApiError::unavailable("the model returned no Soul draft"))?;
    let mut draft: SoulDraft = serde_json::from_str(raw).map_err(|err| {
        ApiError::unavailable(format!(
            "the model returned an unreadable Soul draft: {err}"
        ))
    })?;
    draft.relationship = clip(&draft.relationship, MAX_FIELD_CHARS);
    draft.attitude_and_style = clip(&draft.attitude_and_style, MAX_FIELD_CHARS);
    draft.my_role = clip(&draft.my_role, MAX_FIELD_CHARS);
    draft.ai_guidance = clip(&draft.ai_guidance, MAX_FIELD_CHARS);
    draft.suggested_members = draft
        .suggested_members
        .into_iter()
        .filter(|member| {
            !member.display_name.trim().is_empty()
                || member
                    .member_id
                    .as_deref()
                    .is_some_and(|id| !id.trim().is_empty())
        })
        .take(MAX_MEMBERS)
        .map(|member| SuggestedMember {
            member_id: member
                .member_id
                .map(|id| clip(&id, MAX_FIELD_CHARS))
                .filter(|id| !id.is_empty()),
            display_name: clip(&member.display_name, MAX_FIELD_CHARS),
            role_tag: clip(&member.role_tag, MAX_FIELD_CHARS),
            persona_note: clip(&member.persona_note, MAX_FIELD_CHARS),
        })
        .collect();
    Ok(draft)
}
