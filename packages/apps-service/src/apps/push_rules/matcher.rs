//! Deterministic zero-token message matcher for push rules.
//!
//! Scope (`work_circle` / `selected` / `all`) is decided by the caller, which
//! knows both the saved rule and whether the message's thread is whitelisted in
//! the Work Circle. Trigger conditions use OR semantics and are evaluated only
//! from `key` presence in the incoming message JSON — never from a model call.

use super::store::RuleRecord;
use serde_json::Value;

/// WeChat app-message subtypes the matcher recognises for the file/link flags:
/// `5` is a shared link and `6` is a file, both carried inside a type-49 app
/// message. Named constants keep the wire numbers out of comparison code.
const APP_SUBTYPE_LINK: i64 = 5;
const APP_SUBTYPE_FILE: i64 = 6;
/// WeChat system notice message types excluded from push-rule matching.
const MSG_TYPE_SYSTEM: i64 = 10000;
const MSG_TYPE_SYSMSG: i64 = 10002;

/// The facts a rule can match against, extracted once per incoming message.
#[derive(Clone, Debug, Default)]
pub struct MessageFacts {
    pub thread_id: String,
    pub body: String,
    pub is_incoming: bool,
    pub is_system: bool,
    pub is_recalled: bool,
    pub mentions_me: bool,
    pub has_file: bool,
    pub has_link: bool,
}

impl MessageFacts {
    pub fn from_message(message: &Value) -> Self {
        let thread_id = as_text(message, "threadId");
        let body = as_text(message, "body");
        let is_incoming = message.get("direction").and_then(Value::as_str) == Some("incoming");
        let msg_type = message.get("type").and_then(Value::as_i64);
        let is_system = matches!(msg_type, Some(MSG_TYPE_SYSTEM | MSG_TYPE_SYSMSG));
        let is_recalled = message.get("recall").is_some_and(Value::is_object)
            || message
                .get("recalledAt")
                .is_some_and(|value| value.as_str().is_some_and(|s| !s.is_empty()))
            || body == "[Message recalled]";
        let mentions = message.get("mentions");
        let mentions_me = mentions
            .and_then(|m| m.get("self"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || mentions
                .and_then(|m| m.get("all"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
        let has_file =
            message.get("appMessageType").and_then(Value::as_i64) == Some(APP_SUBTYPE_FILE);
        let has_link = message.get("link").is_some_and(Value::is_object)
            || message.get("appMessageType").and_then(Value::as_i64) == Some(APP_SUBTYPE_LINK);
        Self {
            thread_id,
            body,
            is_incoming,
            is_system,
            is_recalled,
            mentions_me,
            has_file,
            has_link,
        }
    }
}

fn as_text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
        .to_string()
}

/// Whether the message falls inside the rule's configured scope.
pub fn scope_allows(rule: &RuleRecord, facts: &MessageFacts, in_work_circle: bool) -> bool {
    match rule.scope_mode {
        super::ScopeMode::WorkCircle => in_work_circle,
        super::ScopeMode::Selected => rule.thread_ids.iter().any(|id| id == &facts.thread_id),
        super::ScopeMode::All => true,
    }
}

/// Evaluates the rule's trigger conditions with OR semantics. A rule with no
/// trigger configured matches every in-scope incoming message.
pub fn triggers_match(rule: &RuleRecord, facts: &MessageFacts) -> bool {
    let has_condition =
        !rule.keywords.is_empty() || rule.match_mention_me || rule.match_files || rule.match_links;
    if !has_condition {
        return true;
    }
    let body = facts.body.to_lowercase();
    let keyword_hit = rule.keywords.iter().any(|raw| {
        let keyword = raw.trim().to_lowercase();
        !keyword.is_empty() && body.contains(&keyword)
    });
    let mention_hit = rule.match_mention_me && facts.mentions_me;
    let file_hit = rule.match_files && facts.has_file;
    let link_hit = rule.match_links && facts.has_link;
    keyword_hit || mention_hit || file_hit || link_hit
}

/// Full match decision for one enabled rule against one incoming message.
/// Outgoing, recalled or thread-less messages never match.
pub fn rule_matches(rule: &RuleRecord, facts: &MessageFacts, in_work_circle: bool) -> bool {
    if !rule.enabled
        || !facts.is_incoming
        || facts.is_system
        || facts.is_recalled
        || facts.thread_id.is_empty()
    {
        return false;
    }
    scope_allows(rule, facts, in_work_circle) && triggers_match(rule, facts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::push_rules::{ScopeMode, TargetKind};

    fn rule() -> RuleRecord {
        RuleRecord {
            id: "r1".to_string(),
            server_id: "srv".to_string(),
            account_id: "acc".to_string(),
            name: "Rule".to_string(),
            enabled: true,
            scope_mode: ScopeMode::All,
            thread_ids: vec![],
            keywords: vec![],
            match_mention_me: false,
            match_files: false,
            match_links: false,
            target_kind: TargetKind::GenericJson,
            webhook_url_enc: "plain:https://example.test/hook".to_string(),
            webhook_url_hint: "••••".to_string(),
            created_at: 0,
            updated_at: 0,
        }
    }

    fn incoming(overrides: Value) -> MessageFacts {
        let mut base = serde_json::json!({
            "id": "m1",
            "threadId": "g@chatroom",
            "direction": "incoming",
            "body": "hello world",
            "mentions": { "state": "unknown", "userIds": [], "self": null, "all": null, "source": null }
        });
        if let Some(obj) = overrides.as_object() {
            for (key, value) in obj {
                base[key] = value.clone();
            }
        }
        MessageFacts::from_message(&base)
    }

    #[test]
    fn outgoing_system_and_recalled_never_match() {
        let mut facts = incoming(serde_json::json!({"direction": "outgoing"}));
        assert!(!facts.is_incoming);
        assert!(!rule_matches(&rule(), &facts, true));

        facts = incoming(serde_json::json!({"direction": null, "type": 10000}));
        assert!(!facts.is_incoming);
        assert!(facts.is_system);
        assert!(!rule_matches(&rule(), &facts, true));

        facts = incoming(serde_json::json!({"type": 10002}));
        assert!(facts.is_system);
        assert!(!rule_matches(&rule(), &facts, true));

        facts = incoming(serde_json::json!({"recall": {"by": "x"}}));
        assert!(facts.is_recalled);
        assert!(!rule_matches(&rule(), &facts, true));

        facts = incoming(serde_json::json!({"body": "[Message recalled]"}));
        assert!(!rule_matches(&rule(), &facts, true));
    }

    #[test]
    fn empty_triggers_match_any_incoming_in_scope() {
        let facts = incoming(serde_json::json!({}));
        assert!(triggers_match(&rule(), &facts));
        assert!(rule_matches(&rule(), &facts, true));
    }

    #[test]
    fn keywords_match_case_insensitively_with_or_semantics() {
        let mut r = rule();
        r.keywords = vec!["Invoice".to_string(), "PO-".to_string()];
        assert!(rule_matches(
            &r,
            &incoming(serde_json::json!({"body": "the INVOICE is here"})),
            true
        ));
        assert!(!rule_matches(
            &r,
            &incoming(serde_json::json!({"body": "nothing relevant"})),
            true
        ));
    }

    #[test]
    fn optional_flags_require_their_condition() {
        let mut r = rule();
        r.match_mention_me = true;
        r.match_files = true;
        r.match_links = true;
        assert!(!rule_matches(
            &r,
            &incoming(serde_json::json!({"body": "plain text, no trigger"})),
            true
        ));

        r.keywords.clear();
        r.match_mention_me = true;
        r.match_files = false;
        r.match_links = false;
        assert!(rule_matches(
            &r,
            &incoming(
                serde_json::json!({"mentions": {"state": "known", "userIds": ["me"], "self": true, "all": false, "source": "x"}})
            ),
            true
        ));

        r.match_mention_me = false;
        r.match_files = true;
        r.match_links = true;
        assert!(rule_matches(
            &r,
            &incoming(serde_json::json!({"appMessageType": 6})),
            true
        ));
        assert!(rule_matches(
            &r,
            &incoming(serde_json::json!({"link": {"title": "x"}})),
            true
        ));
    }

    #[test]
    fn scope_selection_checks_thread_list() {
        let mut r = rule();
        r.scope_mode = ScopeMode::Selected;
        r.thread_ids = vec!["g@chatroom".to_string(), "boss".to_string()];
        let facts = incoming(serde_json::json!({"threadId": "boss"}));
        assert!(scope_allows(&r, &facts, false));
        assert!(rule_matches(&r, &facts, false));
        let other = incoming(serde_json::json!({"threadId": "stranger"}));
        assert!(!scope_allows(&r, &other, false));
        assert!(!rule_matches(&r, &other, false));
    }

    #[test]
    fn scope_work_circle_uses_external_decision() {
        let mut r = rule();
        r.scope_mode = ScopeMode::WorkCircle;
        let facts = incoming(serde_json::json!({}));
        assert!(rule_matches(&r, &facts, true));
        assert!(!rule_matches(&r, &facts, false));
    }
}
