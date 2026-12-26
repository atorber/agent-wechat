//! The digest the panel collected: validation, clamping and the chat log.

use crate::core::error::ApiError;
use jiff::{tz::TimeZone, Timestamp, Zoned};
use serde_json::Value;
use std::collections::HashSet;

const MAX_CHATS: usize = 200;
const MAX_MESSAGES_PER_CHAT: usize = 400;
const MAX_MESSAGES_TOTAL: usize = 600;
const MAX_MESSAGE_CHARS: usize = 2000;
const MAX_LOG_CHARS: usize = 60_000;

/// One message of the day, ready for the prompt.
pub(super) struct DigestMessage {
    pub chat: String,
    pub group: bool,
    pub sender: String,
    pub is_self: bool,
    pub text: String,
    pub at: i64,
    /// The chat's thread id, when the caller names it, so the prompt can
    /// attach each conversation's Soul profile.
    pub thread_id: Option<String>,
}

/// Read an optional string field; a value of another type is a bad request.
pub(super) fn optional_string<'a>(
    value: Option<&'a Value>,
    field: &str,
) -> Result<Option<&'a str>, ApiError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(_) => Err(ApiError::bad_request(format!("{field} must be a string"))),
    }
}

/// Read the digest the panel collected. Empty-text messages are skipped;
/// everything else is clamped.
pub(super) fn read_digest(body: &Value) -> Result<Vec<DigestMessage>, ApiError> {
    let chats = body
        .get("chats")
        .and_then(Value::as_array)
        .ok_or_else(|| ApiError::bad_request("chats must be an array"))?;
    if chats.len() > MAX_CHATS {
        return Err(ApiError::bad_request(format!(
            "chats cannot exceed {MAX_CHATS} conversations"
        )));
    }

    let mut messages = Vec::new();
    for chat in chats {
        if !chat.is_object() {
            return Err(ApiError::bad_request("chats entries must be objects"));
        }
        let name = optional_string(chat.get("name"), "chat name")?.unwrap_or_default();
        let name = name.trim();
        let chat_name = if name.is_empty() {
            "chat".to_string()
        } else {
            name.chars().take(120).collect()
        };
        let group = match chat.get("kind") {
            None => false,
            Some(Value::String(kind)) if kind == "group" => true,
            Some(Value::String(kind)) if kind == "direct" => false,
            Some(_) => {
                return Err(ApiError::bad_request("chat kind must be direct or group"));
            }
        };
        let thread_id = optional_string(chat.get("threadId"), "threadId")?
            .map(str::trim)
            .filter(|thread_id| !thread_id.is_empty())
            .map(|thread_id| thread_id.chars().take(160).collect::<String>());
        let chat_messages = chat
            .get("messages")
            .and_then(Value::as_array)
            .ok_or_else(|| ApiError::bad_request("chat messages must be an array"))?;
        if chat_messages.len() > MAX_MESSAGES_PER_CHAT {
            return Err(ApiError::bad_request(format!(
                "messages per chat cannot exceed {MAX_MESSAGES_PER_CHAT}"
            )));
        }
        for message in chat_messages {
            if !message.is_object() {
                return Err(ApiError::bad_request("chat messages must be objects"));
            }
            let text = message
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim();
            if text.is_empty() {
                continue;
            }
            let sender: String = message
                .get("senderName")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .chars()
                .take(120)
                .collect();
            messages.push(DigestMessage {
                chat: chat_name.clone(),
                group,
                sender,
                is_self: message.get("isSelf") == Some(&Value::Bool(true)),
                text: text.chars().take(MAX_MESSAGE_CHARS).collect(),
                at: message_at(message.get("at")),
                thread_id: thread_id.clone(),
            });
        }
    }

    if messages.is_empty() {
        return Err(ApiError::bad_request("chats contain no messages"));
    }
    if messages.len() > MAX_MESSAGES_TOTAL {
        return Err(ApiError::bad_request(format!(
            "messages cannot exceed {MAX_MESSAGES_TOTAL}"
        )));
    }
    Ok(messages)
}

/// The send time in milliseconds; anything that is not a finite number is 0.
/// A number too large for a timestamp becomes one that no clock can show.
fn message_at(value: Option<&Value>) -> i64 {
    match value.and_then(Value::as_f64) {
        Some(at) if !at.is_finite() => 0,
        Some(at) if at >= i64::MIN as f64 && at <= i64::MAX as f64 => at as i64,
        Some(_) => i64::MAX,
        None => 0,
    }
}

fn local_time(timestamp: Timestamp) -> Zoned {
    let zone = TimeZone::try_system().unwrap_or(TimeZone::UTC);
    timestamp.to_zoned(zone)
}

/// The `HH:mm` a message was sent at in `time_zone`, or in the system zone
/// when no valid zone is given.
pub(super) fn optional_hour(at: i64, time_zone: Option<&str>) -> String {
    let Ok(timestamp) = Timestamp::from_millisecond(at) else {
        return "--:--".to_string();
    };
    let zoned = match time_zone.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => match TimeZone::get(name) {
            Ok(zone) => timestamp.to_zoned(zone),
            Err(_) => local_time(timestamp),
        },
        None => local_time(timestamp),
    };
    format!("{:02}:{:02}", zoned.hour(), zoned.minute())
}

/// Join the lines of a message so one message stays on one line of the log.
pub(super) fn collapse_line_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    for ch in text.chars() {
        if ch.is_whitespace() {
            run.push(ch);
            continue;
        }
        if !run.is_empty() {
            if run.contains('\n') {
                out.push(' ');
            } else {
                out.push_str(&run);
            }
            run.clear();
        }
        out.push(ch);
    }
    if run.contains('\n') {
        out.push(' ');
    } else {
        out.push_str(&run);
    }
    out
}

/// Render the digest as a compact chat log. When it is over budget the oldest
/// messages are dropped, so the report always works from the newest context.
pub(super) fn build_chat_log(messages: &[DigestMessage], time_zone: Option<&str>) -> String {
    struct Entry {
        key: String,
        heading: String,
        line: String,
    }
    let entries: Vec<Entry> = messages
        .iter()
        .map(|message| {
            let heading = if message.group {
                format!("### 群聊「{}」", message.chat)
            } else {
                format!("### 与 {} 的私聊", message.chat)
            };
            let who = if message.is_self {
                "我"
            } else if message.sender.is_empty() {
                message.chat.as_str()
            } else {
                message.sender.as_str()
            };
            Entry {
                key: format!(
                    "{}\n{}",
                    if message.group { "group" } else { "direct" },
                    message.chat
                ),
                heading,
                line: format!(
                    "[{}] {}: {}",
                    optional_hour(message.at, time_zone),
                    who,
                    collapse_line_breaks(&message.text)
                ),
            }
        })
        .collect();

    let mut used = 0usize;
    let mut kept = entries.len();
    for index in (0..entries.len()).rev() {
        let entry = &entries[index];
        let cost = entry.line.chars().count() + entry.key.chars().count() + 8;
        if used + cost > MAX_LOG_CHARS {
            kept = index + 1;
            break;
        }
        used += cost;
    }

    // Group the kept messages by chat in order of first appearance, so a
    // report covering many chats does not repeat the heading each time the
    // chat changes.
    let mut seen = HashSet::new();
    let mut lines = Vec::new();
    for entry in &entries[entries.len() - kept..] {
        if seen.insert(entry.key.as_str()) {
            lines.push(entry.heading.clone());
        }
        lines.push(entry.line.clone());
    }

    let omitted = entries.len() - kept;
    let prefix = if omitted > 0 {
        format!("（已省略较早的 {omitted} 条消息）\n")
    } else {
        String::new()
    };
    format!("{prefix}{}", lines.join("\n"))
}
