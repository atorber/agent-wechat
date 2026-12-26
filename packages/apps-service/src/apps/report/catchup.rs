//! The 99+ group catch-up: one structured summary of a chat's unread messages.
//!
//! The banner hands the app one flat list of unread (or recent) messages and
//! the chat that owns them. The app attaches the chat's Work Circle / Soul
//! profile so the model weights decision-makers and client POCs over our own
//! team, runs one non-streaming completion, and folds the model's answer back
//! into the five sections the client renders.

use super::digest::{collapse_line_breaks, optional_string};
use super::generate;
use super::ReportState;
use crate::core::{
    error::ApiError,
    llm::LlmPurpose,
    soul::{format_thread_soul_prompt, load_thread_soul_bundle},
};
use serde::Serialize;
use serde_json::Value;

const MAX_CATCHUP_MESSAGES: usize = 200;
const MAX_CATCHUP_CHARS: usize = 2000;
const CATCHUP_SYSTEM_PROMPT: &str = "You produce a concise structured catch-up summary of a WeChat conversation. Answer only with a single JSON object whose fields match the requested structure exactly.";

/// One unread message the client handed over.
#[derive(Clone, Debug)]
pub(super) struct CatchupMessage {
    pub sender_name: String,
    pub is_self: bool,
    pub text: String,
    /// Whether the message `@`-mentioned the user.
    pub at: bool,
}

/// The body of `POST /catch-up`: one chat and its unread messages.
pub(super) struct CatchupInput {
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub chat_name: String,
    pub is_group: bool,
    pub unread_count: i64,
    pub own_name: Option<String>,
    pub messages: Vec<CatchupMessage>,
}

/// The structured summary the client renders behind the banner.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CatchupResult {
    pub summary: String,
    pub mentions_and_actions: Vec<String>,
    pub decisions: Vec<String>,
    pub files_and_links: Vec<String>,
    pub suggested_todos: Vec<String>,
}

/// Read and clamp the `POST /catch-up` body. Empty messages are dropped; a body
/// with no readable text is a bad request.
pub(super) fn read_catchup(body: &Value) -> Result<CatchupInput, ApiError> {
    let server_id = optional_string(body.get("serverId"), "serverId")?
        .unwrap_or_default()
        .trim()
        .to_string();
    let account_id = optional_string(body.get("accountId"), "accountId")?
        .map(str::trim)
        .filter(|account_id| !account_id.is_empty())
        .ok_or_else(|| ApiError::bad_request("accountId is required"))?
        .to_string();
    let thread_id = optional_string(body.get("threadId"), "threadId")?
        .map(str::trim)
        .filter(|thread_id| !thread_id.is_empty())
        .ok_or_else(|| ApiError::bad_request("threadId is required"))?
        .chars()
        .take(160)
        .collect::<String>();
    let chat_name = optional_string(body.get("chatName"), "chatName")?
        .unwrap_or_default()
        .trim()
        .chars()
        .take(120)
        .collect::<String>();
    let is_group = body.get("isGroup") == Some(&Value::Bool(true));
    let unread_count = body.get("unreadCount").and_then(Value::as_i64).unwrap_or(0);
    let own_name = optional_string(body.get("ownName"), "ownName")?
        .map(str::trim)
        .filter(|own_name| !own_name.is_empty())
        .map(str::to_string);

    let raw_messages = body
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| ApiError::bad_request("messages must be an array"))?;
    if raw_messages.len() > MAX_CATCHUP_MESSAGES {
        return Err(ApiError::bad_request(format!(
            "messages cannot exceed {MAX_CATCHUP_MESSAGES}"
        )));
    }
    let mut messages = Vec::new();
    for raw in raw_messages {
        if !raw.is_object() {
            return Err(ApiError::bad_request("messages entries must be objects"));
        }
        let text = raw
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if text.is_empty() {
            continue;
        }
        messages.push(CatchupMessage {
            sender_name: raw
                .get("senderName")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .chars()
                .take(120)
                .collect(),
            is_self: raw.get("isSelf") == Some(&Value::Bool(true)),
            text: text.chars().take(MAX_CATCHUP_CHARS).collect(),
            at: raw.get("at") == Some(&Value::Bool(true)),
        });
    }
    if messages.is_empty() {
        return Err(ApiError::bad_request("messages contain no text"));
    }
    Ok(CatchupInput {
        server_id,
        account_id,
        thread_id,
        chat_name,
        is_group,
        unread_count,
        own_name,
        messages,
    })
}

fn render_log(input: &CatchupInput) -> String {
    let own = input
        .own_name
        .as_deref()
        .filter(|own_name| !own_name.is_empty())
        .unwrap_or("我");
    input
        .messages
        .iter()
        .map(|message| {
            let who = if message.is_self {
                own
            } else if message.sender_name.is_empty() {
                "未知"
            } else {
                message.sender_name.as_str()
            };
            let mention = if message.at { "【@你】" } else { "" };
            format!("- {mention}{who}: {}", collapse_line_breaks(&message.text))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Build the prompt for one catch-up: who and how many messages were missed,
/// the chat's Soul context (when there is one), the message log, and the exact
/// JSON structure to answer with.
fn build_catchup_prompt(input: &CatchupInput, soul: Option<&str>) -> String {
    let count = if input.unread_count > 0 {
        input.unread_count
    } else {
        input.messages.len() as i64
    };
    let name = if input.chat_name.is_empty() {
        "聊天"
    } else {
        input.chat_name.as_str()
    };
    let opening = if input.is_group {
        format!("你是微信聊天「补看」助手。用户错过了微信群聊「{name}」中的 {count} 条消息，请帮用户快速抓住重点，判断哪些和自己有关、需要跟进。")
    } else {
        format!("你是微信聊天「补看」助手。用户错过了与「{name}」的私聊中的 {count} 条消息，请帮用户快速抓住重点，判断哪些和自己有关、需要跟进。")
    };

    let mut parts = vec![opening];
    if let Some(soul) = soul {
        parts.push(soul.to_string());
        parts.push(
            "上面是关于这个对话/相关联系人的背景。请优先突出决策人、客户对接人（POC）、上级的观点、决定和需求；团队内部同事的寒暄和一般讨论放在其次。".to_string(),
        );
    }
    parts.push("下面是聊天记录（按时间先后）：".to_string());
    parts.push(render_log(input));
    parts.push(
        "请严格按下面的 JSON 结构输出，只输出一个 JSON 对象，不要用 Markdown 代码围栏，也不要写任何解释或前言：\n\
         {\n\
           \"summary\": \"一句话总结这些消息（不超过 80 字）\",\n\
           \"mentionsAndActions\": [\"@了你，或明确指派给你、需要你行动或回复的事项\"],\n\
           \"decisions\": [\"聊天中已经作出的决定或结论\"],\n\
           \"filesAndLinks\": [\"提到的文件、链接或需要查看的资料\"],\n\
           \"suggestedTodos\": [\"建议你后续要做的待办事项\"]\n\
         }\n\n\
         要求：只依据给出的聊天记录，不要编造；某一类没有就输出空数组 []。每条事项独立、简洁。"
            .to_string(),
    );
    parts.join("\n\n")
}

/// Run one catch-up: attach the chat's Soul profile, complete through the
/// effective engine, and parse the model's structured answer.
pub(super) async fn run_catchup(
    state: &ReportState,
    input: CatchupInput,
) -> Result<CatchupResult, ApiError> {
    let server_id = input.server_id.clone();
    let account_id = input.account_id.clone();
    let thread_id = input.thread_id.clone();
    let soul = state
        .ctx
        .db
        .run(move |conn| {
            let bundle = load_thread_soul_bundle(conn, &server_id, &account_id, &thread_id)?;
            Ok(format_thread_soul_prompt(&bundle))
        })
        .await?;
    let prompt = build_catchup_prompt(&input, soul.as_deref());
    let text =
        generate::complete(state, LlmPurpose::CatchUp, CATCHUP_SYSTEM_PROMPT, prompt).await?;
    Ok(parse_catchup(&text))
}

/// Strip a Markdown code fence around a JSON answer, leaving the JSON itself.
fn strip_fence(raw: &str) -> String {
    let text = raw.trim();
    let Some(stripped) = text.strip_prefix("```") else {
        return text.to_string();
    };
    let mut inner = stripped;
    for language in ["json", "JSON", "js", "javascript"] {
        if let Some(rest) = inner.strip_prefix(language) {
            inner = rest;
            break;
        }
    }
    let inner = inner.trim_start();
    match inner.rfind("```") {
        Some(position) => inner[..position].trim().to_string(),
        None => inner.trim().to_string(),
    }
}

fn string_field(value: &Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(text) = value.get(key).and_then(Value::as_str) {
            return text.trim().to_string();
        }
    }
    String::new()
}

fn array_field(value: &Value, keys: &[&str]) -> Vec<String> {
    for key in keys {
        if let Some(items) = value.get(key).and_then(Value::as_array) {
            return items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect();
        }
    }
    Vec::new()
}

/// Parse the model's answer into the five catch-up sections. A JSON object
/// (even wrapped in Markdown) is read field by field; anything else becomes a
/// plain-text summary with empty sections.
pub(super) fn parse_catchup(raw: &str) -> CatchupResult {
    let trimmed = raw.trim();
    let fenced = strip_fence(trimmed);
    for candidate in [fenced.as_str(), trimmed] {
        let Ok(value) = serde_json::from_str::<Value>(candidate) else {
            continue;
        };
        let Some(_object) = value.as_object() else {
            continue;
        };
        return CatchupResult {
            summary: string_field(&value, &["summary"]),
            mentions_and_actions: array_field(
                &value,
                &["mentionsAndActions", "mentions_and_actions"],
            ),
            decisions: array_field(&value, &["decisions"]),
            files_and_links: array_field(&value, &["filesAndLinks", "files_and_links"]),
            suggested_todos: array_field(&value, &["suggestedTodos", "suggested_todos"]),
        };
    }
    CatchupResult {
        summary: trimmed.to_string(),
        mentions_and_actions: Vec::new(),
        decisions: Vec::new(),
        files_and_links: Vec::new(),
        suggested_todos: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_json() {
        let result = parse_catchup(
            r#"{"summary":"s","mentionsAndActions":["a"],"decisions":["d"],"filesAndLinks":["f"],"suggestedTodos":["t"]}"#,
        );
        assert_eq!(result.summary, "s");
        assert_eq!(result.mentions_and_actions, vec!["a"]);
        assert_eq!(result.decisions, vec!["d"]);
        assert_eq!(result.files_and_links, vec!["f"]);
        assert_eq!(result.suggested_todos, vec!["t"]);
    }

    #[test]
    fn parses_json_inside_markdown_fence() {
        let result = parse_catchup("```json\n{\"summary\":\"x\",\"suggestedTodos\":[]}\n```");
        assert_eq!(result.summary, "x");
        assert!(result.suggested_todos.is_empty());
    }

    #[test]
    fn falls_back_to_plain_text_when_not_json() {
        let result = parse_catchup("没有结构化输出，只有一段话。");
        assert_eq!(result.summary, "没有结构化输出，只有一段话。");
        assert!(result.mentions_and_actions.is_empty());
        assert!(result.decisions.is_empty());
    }
}
