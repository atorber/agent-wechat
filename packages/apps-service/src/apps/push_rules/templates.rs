//! Built-in push card templates for Feishu, DingTalk, WeCom and a plain
//! generic JSON payload. Each builder is pure (`message` fields in, JSON out)
//! so the shape is cheap to keep under test.

use super::TargetKind;
use serde_json::{json, Value};

/// Everything a card template needs, resolved once from the rule and message.
#[derive(Clone, Debug)]
pub struct CardContext {
    pub rule_name: String,
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub sender: String,
    pub body: String,
    pub message: Value,
}

fn sender_label(message: &Value) -> String {
    for key in ["senderName", "senderId", "fromUser"] {
        if let Some(value) = message.get(key).and_then(Value::as_str) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    "Unknown sender".to_string()
}

impl CardContext {
    pub fn from_parts(
        rule_name: String,
        server_id: String,
        account_id: String,
        message: &Value,
    ) -> Self {
        let thread_id = message
            .get("threadId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_default()
            .to_string();
        let body = message
            .get("body")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_default()
            .to_string();
        let sender = sender_label(message);
        Self {
            rule_name,
            server_id,
            account_id,
            thread_id,
            sender,
            body,
            message: message.clone(),
        }
    }
}

/// Builds the JSON card for `target` from a resolved card context.
pub fn build_card(target: TargetKind, ctx: &CardContext) -> Value {
    match target {
        TargetKind::Feishu => feishu_card(ctx),
        TargetKind::Dingtalk => dingtalk_card(ctx),
        TargetKind::Wecom => wecom_card(ctx),
        TargetKind::GenericJson => generic_json(ctx),
    }
}

fn md_line(label: &str, value: &str) -> String {
    format!(
        "**{label}**\n{}",
        if value.is_empty() { "(empty)" } else { value }
    )
}

fn feishu_card(ctx: &CardContext) -> Value {
    json!({
        "msg_type": "interactive",
        "card": {
            "header": {
                "template": "blue",
                "title": { "tag": "plain_text", "content": ctx.rule_name }
            },
            "elements": [
                { "tag": "div", "text": { "tag": "lark_md", "content": md_line("Sender", &ctx.sender) } },
                { "tag": "div", "text": { "tag": "lark_md", "content": md_line("Chat", &ctx.thread_id) } },
                { "tag": "div", "text": { "tag": "lark_md", "content": md_line("Message", &ctx.body) } }
            ]
        }
    })
}

fn dingtalk_card(ctx: &CardContext) -> Value {
    let text = format!(
        "### {}\n\n{}\n\n{}\n\n{}",
        ctx.rule_name,
        md_line("Sender", &ctx.sender),
        md_line("Chat", &ctx.thread_id),
        md_line("Message", &ctx.body),
    );
    json!({
        "msgtype": "markdown",
        "markdown": { "title": ctx.rule_name, "text": text }
    })
}

fn wecom_card(ctx: &CardContext) -> Value {
    let content = format!(
        "### {}\n> {} · {}\n\n{}",
        ctx.rule_name,
        ctx.sender,
        ctx.thread_id,
        if ctx.body.is_empty() {
            "(empty)"
        } else {
            &ctx.body
        }
    );
    json!({
        "msgtype": "markdown",
        "markdown": { "content": content }
    })
}

fn generic_json(ctx: &CardContext) -> Value {
    json!({
        "type": "message.committed",
        "ruleName": ctx.rule_name,
        "serverId": ctx.server_id,
        "accountId": ctx.account_id,
        "message": ctx.message
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> CardContext {
        CardContext::from_parts(
            "Deals".to_string(),
            "srv".to_string(),
            "acc".to_string(),
            &serde_json::json!({
                "id": "m1",
                "threadId": "proj@chatroom",
                "direction": "incoming",
                "senderName": "Alice",
                "body": "Please review the contract"
            }),
        )
    }

    #[test]
    fn feishu_card_has_interactive_shape() {
        let card = build_card(TargetKind::Feishu, &ctx());
        assert_eq!(card["msg_type"], "interactive");
        assert_eq!(card["card"]["header"]["title"]["tag"], "plain_text");
        assert!(card["card"]["elements"].as_array().unwrap().len() >= 3);
        let text = card.to_string();
        assert!(text.contains("Alice"));
        assert!(text.contains("proj@chatroom"));
        assert!(text.contains("review the contract"));
    }

    #[test]
    fn dingtalk_card_has_markdown_shape() {
        let card = build_card(TargetKind::Dingtalk, &ctx());
        assert_eq!(card["msgtype"], "markdown");
        assert_eq!(card["markdown"]["title"], "Deals");
        assert!(card["markdown"]["text"]
            .as_str()
            .unwrap()
            .contains("### Deals"));
    }

    #[test]
    fn wecom_card_has_markdown_shape() {
        let card = build_card(TargetKind::Wecom, &ctx());
        assert_eq!(card["msgtype"], "markdown");
        assert!(card["markdown"]["content"]
            .as_str()
            .unwrap()
            .contains("### Deals"));
    }

    #[test]
    fn generic_json_embeds_the_raw_message() {
        let card = build_card(TargetKind::GenericJson, &ctx());
        assert_eq!(card["type"], "message.committed");
        assert_eq!(card["ruleName"], "Deals");
        assert_eq!(card["serverId"], "srv");
        assert_eq!(card["accountId"], "acc");
        assert_eq!(card["message"]["id"], "m1");
    }
}
