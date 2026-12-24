use crate::core::error::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistantAvailability {
    Ready,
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

/// Why a turn failed. The client owns the text it shows for each code; the
/// service only reports which failure it saw and an optional raw detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnErrorCode {
    /// The turn ended with an error DSH reported, or the prompt could not be
    /// submitted to DSH at all.
    TurnFailed,
    /// DSH sent a `session.event` this version does not understand.
    UnsupportedEvent,
}

/// The payload of a `turn_error` timeline event. `code` is always present;
/// `detail` is raw diagnostic text (DSH's message or the service's error text)
/// and is left out when there is none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnErrorPayload {
    pub code: TurnErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl TurnErrorPayload {
    pub fn new(code: TurnErrorCode, detail: Option<String>) -> Self {
        let detail = detail
            .map(|text| truncate_chars(text.trim(), 800))
            .filter(|text| !text.is_empty());
        Self { code, detail }
    }

    /// A `turn_failed` payload for a message DSH or the service produced.
    pub fn turn_failed(detail: impl Into<String>) -> Self {
        Self::new(TurnErrorCode::TurnFailed, Some(detail.into()))
    }

    pub fn to_value(&self) -> Value {
        // A struct of strings cannot fail to serialize; if it ever did, the
        // code alone is still a payload the client can read.
        serde_json::to_value(self).unwrap_or_else(|_| serde_json::json!({ "code": self.code }))
    }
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

    /// The kind stored in a row. An unexpected value is an error: reading an
    /// unknown kind as `Status` would hide a corrupted timeline.
    pub fn from_db(column: usize, raw: &str) -> rusqlite::Result<Self> {
        match raw {
            "user_message" => Ok(Self::UserMessage),
            "assistant_message" => Ok(Self::AssistantMessage),
            "tool_call" => Ok(Self::ToolCall),
            "tool_result" => Ok(Self::ToolResult),
            "approval_request" => Ok(Self::ApprovalRequest),
            "approval_resolved" => Ok(Self::ApprovalResolved),
            "question_request" => Ok(Self::QuestionRequest),
            "question_resolved" => Ok(Self::QuestionResolved),
            "status" => Ok(Self::Status),
            "turn_error" => Ok(Self::TurnError),
            other => Err(rusqlite::Error::FromSqlConversionFailure(
                column,
                rusqlite::types::Type::Text,
                format!("unknown assistant event kind {other:?}").into(),
            )),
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
                .map(str::to_string);
            let code = err.get("code").and_then(Value::as_str).map(str::to_string);
            // The service reports which failure it saw and DSH's own text; the
            // client decides what to show when DSH gave no text. DSH's own
            // error code, when it has one, is folded into that text.
            let detail = match (message, code) {
                (Some(message), Some(code)) => Some(format!("{message} ({code})")),
                (Some(message), None) => Some(message),
                (None, _) => None,
            };
            let payload = TurnErrorPayload::new(TurnErrorCode::TurnFailed, detail);
            Some((AssistantEventKind::TurnError, payload.to_value()))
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

/// The `session.event` frames a turn reads by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
enum SessionEventType {
    #[serde(rename = "assistant/message")]
    AssistantMessage,
    #[serde(rename = "turn/end")]
    TurnEnd,
}

/// A raw `session.event` payload. `event_type` is `None` for a frame this
/// service does not read, so such a frame is skipped instead of failing.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionEventFrame {
    #[serde(rename = "type", default)]
    event_type: Option<SessionEventType>,
    #[serde(default)]
    data: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssistantMessageData {
    message: AssistantMessagePayload,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssistantMessagePayload {
    #[serde(default)]
    content: Vec<AssistantContentBlock>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssistantContentBlock {
    #[serde(rename = "type", default)]
    block_type: Option<ContentBlockType>,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ContentBlockType {
    Text,
    Reasoning,
    Thinking,
}

impl AssistantMessageData {
    /// The message's text: its `text` blocks joined by newlines.
    fn text(&self) -> String {
        let blocks: Vec<&str> = self
            .message
            .content
            .iter()
            .filter(|block| block.block_type == Some(ContentBlockType::Text))
            .filter_map(|block| block.text.as_deref())
            .filter(|text| !text.trim().is_empty())
            .collect();
        blocks.join("\n").trim().to_string()
    }
}

/// Why a turn ended, when it ended in an error. `summary` is what the user
/// sees; it is `None` when DSH reported no message.
#[derive(Clone, Debug)]
pub struct TurnFailure {
    pub summary: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnEndData {
    #[serde(default)]
    reason: TurnEndReason,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnEndReason {
    #[serde(default)]
    kind: Option<TurnEndKind>,
    #[serde(default)]
    error: Option<TurnEndError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TurnEndKind {
    Error,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnEndError {
    #[serde(default)]
    message: Option<String>,
}

impl TurnEndData {
    fn failure(&self) -> Option<TurnFailure> {
        if self.reason.kind != Some(TurnEndKind::Error) {
            return None;
        }
        let summary = self
            .reason
            .error
            .as_ref()
            .and_then(|error| error.message.as_deref())
            .map(str::trim)
            .filter(|message| !message.is_empty())
            .map(str::to_string);
        Some(TurnFailure { summary })
    }
}

/// What one raw `session.event` frame means to a turn that collects text.
#[derive(Clone, Debug)]
pub enum TurnProgress {
    /// The model wrote an assistant message; its text replaces any earlier
    /// text of the same turn.
    Message(String),
    /// The turn is over. `failure` is set when it ended in an error.
    Finished { failure: Option<TurnFailure> },
    /// A frame a turn does not read.
    Other,
}

/// Read one `session.event` payload through the typed shapes above, so a
/// caller does not walk the JSON itself.
pub fn read_turn_progress(event: &Value) -> TurnProgress {
    let Ok(frame) = serde_json::from_value::<SessionEventFrame>(event.clone()) else {
        return TurnProgress::Other;
    };
    match frame.event_type {
        Some(SessionEventType::AssistantMessage) => {
            match serde_json::from_value::<AssistantMessageData>(frame.data) {
                Ok(data) => TurnProgress::Message(data.text()),
                Err(_) => TurnProgress::Other,
            }
        }
        Some(SessionEventType::TurnEnd) => {
            match serde_json::from_value::<TurnEndData>(frame.data) {
                Ok(data) => TurnProgress::Finished {
                    failure: data.failure(),
                },
                // A turn that ended in a shape this version cannot read still
                // ended; report it as finished without an error summary.
                Err(_) => TurnProgress::Finished { failure: None },
            }
        }
        None => TurnProgress::Other,
    }
}

pub fn parse_json_rpc_result<T: for<'de> Deserialize<'de>>(
    value: Value,
    label: &str,
) -> Result<T, ApiError> {
    serde_json::from_value(value)
        .map_err(|err| ApiError::internal(format!("invalid DSH {label} response: {err}")))
}

#[cfg(test)]
mod tests {
    use super::{
        project_dsh_event, read_turn_progress, AssistantEventKind, TurnErrorCode, TurnErrorPayload,
        TurnProgress,
    };
    use serde_json::json;

    #[test]
    fn turn_error_payload_carries_a_code_and_an_optional_detail() {
        let failed = json!({
            "type": "turn/end",
            "data": { "reason": { "kind": "error", "error": {
                "message": "quota exceeded",
                "code": "rate_limit"
            } } }
        });
        let (kind, payload) = project_dsh_event(&failed).expect("a failed turn is visible");
        assert_eq!(kind, AssistantEventKind::TurnError);
        assert_eq!(payload["code"], "turn_failed");
        assert_eq!(payload["detail"], "quota exceeded (rate_limit)");

        // DSH gave no message: the code alone, so the client shows its own text.
        let bare = json!({ "type": "turn/end", "data": { "reason": { "kind": "error" } } });
        let (_, payload) = project_dsh_event(&bare).expect("a failed turn is visible");
        assert_eq!(payload["code"], "turn_failed");
        assert!(payload.get("detail").is_none());

        let unsupported = TurnErrorPayload::new(TurnErrorCode::UnsupportedEvent, None).to_value();
        assert_eq!(unsupported["code"], "unsupported_event");
        assert!(unsupported.get("detail").is_none());

        // Detail is raw text truncated to 800 characters, and blank text is
        // no detail at all.
        let long = TurnErrorPayload::turn_failed("x".repeat(900));
        assert_eq!(
            long.detail.as_deref().map(|text| text.chars().count()),
            Some(801)
        );
        assert_eq!(TurnErrorPayload::turn_failed("   ").detail, None);
    }

    #[test]
    fn event_kind_from_db_rejects_an_unknown_kind() {
        assert_eq!(
            AssistantEventKind::from_db(2, "status").unwrap(),
            AssistantEventKind::Status
        );
        assert_eq!(
            AssistantEventKind::from_db(2, "turn_error").unwrap(),
            AssistantEventKind::TurnError
        );
        let err = AssistantEventKind::from_db(2, "not_a_kind").unwrap_err();
        assert!(
            matches!(err, rusqlite::Error::FromSqlConversionFailure(2, _, _)),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn turn_progress_reads_a_message_and_its_end() {
        let message = json!({
            "type": "assistant/message",
            "data": { "message": { "role": "assistant", "content": [
                { "type": "reasoning", "text": "thinking" },
                { "type": "text", "text": "first" },
                { "type": "text", "text": "  " },
                { "type": "text", "text": "second" }
            ] } }
        });
        match read_turn_progress(&message) {
            TurnProgress::Message(text) => assert_eq!(text, "first\nsecond"),
            other => panic!("expected a message, got {other:?}"),
        }

        let ended = json!({ "type": "turn/end", "data": { "reason": { "kind": "completed" } } });
        assert!(matches!(
            read_turn_progress(&ended),
            TurnProgress::Finished { failure: None }
        ));

        let failed = json!({
            "type": "turn/end",
            "data": { "reason": { "kind": "error", "error": { "message": "quota exceeded" } } }
        });
        match read_turn_progress(&failed) {
            TurnProgress::Finished {
                failure: Some(failure),
            } => assert_eq!(failure.summary.as_deref(), Some("quota exceeded")),
            other => panic!("expected a failed turn, got {other:?}"),
        }

        let failed_without_message =
            json!({ "type": "turn/end", "data": { "reason": { "kind": "error" } } });
        match read_turn_progress(&failed_without_message) {
            TurnProgress::Finished {
                failure: Some(failure),
            } => assert_eq!(failure.summary, None),
            other => panic!("expected a failed turn, got {other:?}"),
        }
    }

    #[test]
    fn turn_progress_skips_frames_it_does_not_read() {
        let tool = json!({ "type": "tool/call", "data": { "callId": "c-1" } });
        assert!(matches!(read_turn_progress(&tool), TurnProgress::Other));
        assert!(matches!(
            read_turn_progress(&json!({})),
            TurnProgress::Other
        ));
        // A message frame without the fields a message needs is skipped, not
        // reported as an empty message.
        let bare = json!({ "type": "assistant/message", "data": {} });
        assert!(matches!(read_turn_progress(&bare), TurnProgress::Other));
    }
}
