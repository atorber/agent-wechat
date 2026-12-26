use crate::core::error::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistantAvailability {
    Ready,
    Unconfigured,
    DshMissing,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Idle,
    Running,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw {
            "running" => Self::Running,
            _ => Self::Idle,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalOutcome {
    AllowedOnce,
    Rejected,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistantEventKind {
    UserMessage,
    AssistantMessage,
    ToolCall,
    ToolResult,
    ApprovalRequest,
    ApprovalResolved,
    QuestionRequest,
    QuestionResolved,
    Status,
    TurnError,
}

impl AssistantEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserMessage => "user_message",
            Self::AssistantMessage => "assistant_message",
            Self::ToolCall => "tool_call",
            Self::ToolResult => "tool_result",
            Self::ApprovalRequest => "approval_request",
            Self::ApprovalResolved => "approval_resolved",
            Self::QuestionRequest => "question_request",
            Self::QuestionResolved => "question_resolved",
            Self::Status => "status",
            Self::TurnError => "turn_error",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw {
            "user_message" => Self::UserMessage,
            "assistant_message" => Self::AssistantMessage,
            "tool_call" => Self::ToolCall,
            "tool_result" => Self::ToolResult,
            "approval_request" => Self::ApprovalRequest,
            "approval_resolved" => Self::ApprovalResolved,
            "question_request" => Self::QuestionRequest,
            "question_resolved" => Self::QuestionResolved,
            "turn_error" => Self::TurnError,
            _ => Self::Status,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub cwd: String,
    pub approval_requests: bool,
    pub provider: String,
    pub model: String,
    pub capabilities: InitializeCapabilities,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeCapabilities {
    pub user_questions: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    pub server_info: ServerInfo,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SdkTextBlock {
    #[serde(rename = "type")]
    pub block_type: &'static str,
    pub text: String,
}

impl SdkTextBlock {
    pub fn new(text: String) -> Self {
        Self {
            block_type: "text",
            text,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionQueryParams {
    pub session_id: String,
    pub content_blocks: Vec<SdkTextBlock>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionResumeParams {
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionEventNotification {
    pub session_id: String,
    pub event: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatusNotification {
    pub session_id: String,
    pub status: SessionStatus,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdkUserQuestionCancelled {
    pub request_id: String,
    pub session_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequestParams {
    pub session_id: String,
    pub tool_name: String,
    #[serde(default)]
    pub call_id: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequestResult {
    pub outcome: ApprovalOutcome,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskUserQuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskUserQuestionItem {
    pub id: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<AskUserQuestionOption>>,
    #[serde(default)]
    pub multi_select: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdkUserQuestionRequest {
    pub request_id: String,
    pub session_id: String,
    pub questions: Vec<AskUserQuestionItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskUserQuestionAnswerItem {
    pub id: String,
    pub selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskUserQuestionAnswer {
    pub answers: Vec<AskUserQuestionAnswerItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SdkUserQuestionResult {
    Answered(AskUserQuestionAnswer),
    Cancelled { cancelled: bool },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotedChatMessage {
    pub message_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatContextMessage {
    pub sender_name: String,
    #[serde(default)]
    pub is_self: bool,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
}

/// Truncate UTF-8 text cleanly on a character boundary.
pub fn truncate_chars(input: &str, max_chars: usize) -> String {
    let mut chars = input.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

/// Project a raw DSH `session.event` envelope into a UI timeline event, if user-visible.
pub fn project_dsh_event(event: &Value) -> Option<(AssistantEventKind, Value)> {
    let event_type = event.get("type")?.as_str()?;
    let data = event.get("data").unwrap_or(&Value::Null);
    match event_type {
        "assistant/message" => {
            let message = data.get("message")?;
            let content = message.get("content")?.as_array()?;
            let mut text_parts = Vec::new();
            let mut reasoning_parts = Vec::new();
            for block in content {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(t) = block.get("text").and_then(Value::as_str) {
                            if !t.is_empty() {
                                text_parts.push(t);
                            }
                        }
                    }
                    Some("reasoning") | Some("thinking") => {
                        if let Some(t) = block.get("text").and_then(Value::as_str) {
                            if !t.trim().is_empty() {
                                reasoning_parts.push(t);
                            }
                        }
                    }
                    _ => {}
                }
            }
            if text_parts.is_empty() && reasoning_parts.is_empty() {
                return None;
            }
            let model = message
                .get("source")
                .and_then(|s| s.get("model"))
                .and_then(Value::as_str);
            let mut payload = serde_json::Map::new();
            payload.insert("text".into(), Value::String(text_parts.join("\n")));
            if !reasoning_parts.is_empty() {
                payload.insert(
                    "reasoning".into(),
                    Value::String(reasoning_parts.join("\n\n")),
                );
            }
            if let Some(model_name) = model {
                payload.insert("model".into(), Value::String(model_name.to_string()));
            }
            Some((AssistantEventKind::AssistantMessage, Value::Object(payload)))
        }
        "tool/call" => {
            let call_id = data.get("callId").and_then(Value::as_str).unwrap_or("");
            let name = data.get("name").and_then(Value::as_str).unwrap_or("tool");
            let args_preview = match data.get("arguments") {
                Some(Value::String(raw)) => truncate_chars(raw, 600),
                Some(other) => truncate_chars(&other.to_string(), 600),
                None => String::new(),
            };
            Some((
                AssistantEventKind::ToolCall,
                serde_json::json!({
                    "callId": call_id,
                    "name": name,
                    "argumentsPreview": args_preview,
                }),
            ))
        }
        "tool/result" => {
            let call_id = data
                .get("message")
                .and_then(|m| m.get("toolCallId"))
                .and_then(Value::as_str)
                .or_else(|| data.get("callId").and_then(Value::as_str))
                .unwrap_or("");
            let preview = extract_tool_result_preview(data);
            Some((
                AssistantEventKind::ToolResult,
                serde_json::json!({
                    "callId": call_id,
                    "preview": preview,
                }),
            ))
        }
        "turn/end" => {
            let reason = data.get("reason")?;
            if reason.get("kind").and_then(Value::as_str) != Some("error") {
                return None;
            }
            let err = reason.get("error").unwrap_or(&Value::Null);
            let message = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Assistant turn failed");
            let code = err.get("code").and_then(Value::as_str);
            let mut payload = serde_json::Map::new();
            payload.insert(
                "message".into(),
                Value::String(truncate_chars(message, 800)),
            );
            if let Some(c) = code {
                payload.insert("code".into(), Value::String(c.to_string()));
            }
            Some((AssistantEventKind::TurnError, Value::Object(payload)))
        }
        _ => None,
    }
}

fn extract_tool_result_preview(data: &Value) -> String {
    let Some(content) = data
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
    else {
        return String::new();
    };
    let mut parts = Vec::new();
    for block in content {
        if let Some(text) = block.get("text").and_then(Value::as_str) {
            if !text.trim().is_empty() {
                parts.push(text);
            }
        }
    }
    truncate_chars(&parts.join("\n"), 800)
}

pub fn parse_json_rpc_result<T: for<'de> Deserialize<'de>>(
    value: Value,
    label: &str,
) -> Result<T, ApiError> {
    serde_json::from_value(value)
        .map_err(|err| ApiError::internal(format!("invalid DSH {label} response: {err}")))
}
