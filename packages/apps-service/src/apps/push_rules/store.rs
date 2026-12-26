//! Persistence for push rules and their delivery receipts in `apps.db`.
//!
//! Webhook URLs are stored encrypted (`v1:...`) using the runtime
//! `MasterCipher` (fail-closed when encryption is disabled). Nothing here ever
//! returns the stored URL intact: list views only carry the masked
//! `webhook_url_hint`.

use super::{ScopeMode, TargetKind};
use crate::core::{
    crypto::{mask_secret, MasterCipher},
    db::DbPool,
    error::ApiError,
};
use reqwest::Url;
use rusqlite::{params, Row};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const MAX_WEBHOOK_URL_CHARS: usize = 2048;

pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// A push rule as stored, with its webhook URL still encrypted or `plain:`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleRecord {
    pub id: String,
    pub server_id: String,
    pub account_id: String,
    pub name: String,
    pub enabled: bool,
    pub scope_mode: ScopeMode,
    pub thread_ids: Vec<String>,
    pub keywords: Vec<String>,
    pub match_mention_me: bool,
    pub match_files: bool,
    pub match_links: bool,
    pub target_kind: TargetKind,
    pub webhook_url_enc: String,
    pub webhook_url_hint: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// The secret-free rule view returned by every route: hint only, never the URL.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleView {
    pub id: String,
    pub server_id: String,
    pub account_id: String,
    pub name: String,
    pub enabled: bool,
    pub scope_mode: ScopeMode,
    pub thread_ids: Vec<String>,
    pub keywords: Vec<String>,
    pub match_mention_me: bool,
    pub match_files: bool,
    pub match_links: bool,
    pub target_kind: TargetKind,
    pub webhook_url_hint: String,
    pub created_at: i64,
    pub updated_at: i64,
}

impl From<&RuleRecord> for RuleView {
    fn from(record: &RuleRecord) -> Self {
        Self {
            id: record.id.clone(),
            server_id: record.server_id.clone(),
            account_id: record.account_id.clone(),
            name: record.name.clone(),
            enabled: record.enabled,
            scope_mode: record.scope_mode,
            thread_ids: record.thread_ids.clone(),
            keywords: record.keywords.clone(),
            match_mention_me: record.match_mention_me,
            match_files: record.match_files,
            match_links: record.match_links,
            target_kind: record.target_kind,
            webhook_url_hint: record.webhook_url_hint.clone(),
            created_at: record.created_at,
            updated_at: record.updated_at,
        }
    }
}

/// The fields accepted when creating a rule.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewRule {
    #[serde(default)]
    pub server_id: String,
    pub account_id: String,
    pub name: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub scope_mode: Option<ScopeMode>,
    #[serde(default)]
    pub thread_ids: Option<Vec<String>>,
    #[serde(default)]
    pub keywords: Option<Vec<String>>,
    #[serde(default)]
    pub match_mention_me: Option<bool>,
    #[serde(default)]
    pub match_files: Option<bool>,
    #[serde(default)]
    pub match_links: Option<bool>,
    #[serde(default)]
    pub target_kind: Option<TargetKind>,
    pub webhook_url: String,
}

/// The fields a caller may change on an existing rule; `None` keeps the value.
/// The scope (`server_id`, `account_id`) is resolved by the route, not here.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RulePatch {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub scope_mode: Option<ScopeMode>,
    pub thread_ids: Option<Vec<String>>,
    pub keywords: Option<Vec<String>>,
    pub match_mention_me: Option<bool>,
    pub match_files: Option<bool>,
    pub match_links: Option<bool>,
    pub target_kind: Option<TargetKind>,
    pub webhook_url: Option<String>,
}

/// Validates and normalizes a webhook URL: `http`/`https`, no fragment, and no
/// embedded credentials. Standard bot-hook URLs (Feishu/DingTalk/WeCom) pass.
fn is_blocked_ipv4(ip: Ipv4Addr, allow_loopback: bool) -> bool {
    if ip.is_loopback() {
        return !allow_loopback;
    }
    ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
}

fn is_blocked_ipv6(ip: Ipv6Addr, allow_loopback: bool) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_blocked_ipv4(mapped, allow_loopback);
    }
    if ip.is_loopback() {
        return !allow_loopback;
    }
    let segments = ip.segments();
    let is_unique_local = (segments[0] & 0xfe00) == 0xfc00;
    let is_link_local = (segments[0] & 0xffc0) == 0xfe80;
    is_unique_local || is_link_local || ip.is_unspecified() || ip.is_multicast()
}

fn is_blocked_ip(ip: IpAddr, allow_loopback: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_ipv4(v4, allow_loopback),
        IpAddr::V6(v6) => is_blocked_ipv6(v6, allow_loopback),
    }
}

/// Validates a webhook URL using strict URL parsing and SSRF host/IP checks.
#[cfg(test)]
pub fn validate_webhook_url(raw: &str) -> Result<String, ApiError> {
    validate_webhook_url_with_policy(raw, false)
}

/// Validates a webhook URL with an explicit loopback override for local tests.
pub(super) fn validate_webhook_url_with_policy(
    raw: &str,
    allow_loopback: bool,
) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("webhookUrl is required"));
    }
    if trimmed.chars().count() > MAX_WEBHOOK_URL_CHARS {
        return Err(ApiError::bad_request("webhookUrl exceeds 2048 characters"));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "webhookUrl must not contain control characters",
        ));
    }
    let parsed =
        Url::parse(trimmed).map_err(|_| ApiError::bad_request("webhookUrl is not a valid URL"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        _ => return Err(ApiError::bad_request("webhookUrl must use http or https")),
    }
    if parsed.fragment().is_some() {
        return Err(ApiError::bad_request(
            "webhookUrl must not contain a fragment",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ApiError::bad_request(
            "webhookUrl must not embed credentials",
        ));
    }
    let Some(host) = parsed.host_str() else {
        return Err(ApiError::bad_request("webhookUrl is missing a host"));
    };
    let host_lower = host.trim_end_matches('.').to_ascii_lowercase();
    if host_lower == "localhost" || host_lower.ends_with(".localhost") {
        if !allow_loopback {
            return Err(ApiError::bad_request(
                "webhookUrl must not target a loopback host",
            ));
        }
    } else if host_lower == "metadata.google.internal" {
        return Err(ApiError::bad_request(
            "webhookUrl must not target a metadata host",
        ));
    }
    let ip_candidate = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = ip_candidate.parse::<IpAddr>() {
        if is_blocked_ip(ip, allow_loopback) {
            return Err(ApiError::bad_request(
                "webhookUrl must not target a private, link-local, or loopback IP",
            ));
        }
    }
    Ok(trimmed.to_string())
}

/// Encrypts a webhook URL using `cipher` (fail-closed when disabled) and
/// derives the masked hint.
pub fn encrypt_url(cipher: &MasterCipher, url: &str) -> Result<(String, String), ApiError> {
    let hint = mask_secret(url);
    Ok((cipher.encrypt(url)?, hint))
}

/// Recovers a stored webhook URL from its `v1:` envelope.
pub fn decrypt_url(cipher: &MasterCipher, encoded: &str) -> Result<String, ApiError> {
    cipher.decrypt(encoded)
}

/// Trims, dedupes and drops empty entries from a user-provided list.
fn sanitize_strings(items: Option<Vec<String>>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in items.unwrap_or_default() {
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() || !seen.insert(trimmed.clone()) {
            continue;
        }
        out.push(trimmed);
    }
    out
}

const RULE_COLS: &str = "id, server_id, account_id, name, enabled, scope_mode, \
     thread_ids_json, keywords_json, match_mention_me, match_files, match_links, \
     target_kind, webhook_url_enc, webhook_url_hint, created_at, updated_at";

fn map_rule(row: &Row<'_>) -> rusqlite::Result<RuleRecord> {
    let scope_raw: String = row.get(5)?;
    let thread_ids_raw: String = row.get(6)?;
    let keywords_raw: String = row.get(7)?;
    let target_raw: String = row.get(11)?;
    Ok(RuleRecord {
        id: row.get(0)?,
        server_id: row.get(1)?,
        account_id: row.get(2)?,
        name: row.get(3)?,
        enabled: row.get::<_, i64>(4)? != 0,
        scope_mode: ScopeMode::from_db(&scope_raw),
        thread_ids: serde_json::from_str(&thread_ids_raw).unwrap_or_default(),
        keywords: serde_json::from_str(&keywords_raw).unwrap_or_default(),
        match_mention_me: row.get::<_, i64>(8)? != 0,
        match_files: row.get::<_, i64>(9)? != 0,
        match_links: row.get::<_, i64>(10)? != 0,
        target_kind: TargetKind::from_db(&target_raw),
        webhook_url_enc: row.get(12)?,
        webhook_url_hint: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}

/// Lists every rule for one `(server_id, account_id)`, oldest first.
pub async fn list_rules(
    db: &DbPool,
    server_id: &str,
    account_id: &str,
) -> Result<Vec<RuleRecord>, ApiError> {
    let server_id = server_id.to_owned();
    let account_id = account_id.to_owned();
    db.run(move |conn| {
        let sql = format!(
            "SELECT {RULE_COLS} FROM push_rules \
             WHERE server_id = ?1 AND account_id = ?2 ORDER BY created_at ASC, id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![server_id, account_id], map_rule)?;
        let mut rules = Vec::new();
        for row in rows {
            rules.push(row?);
        }
        Ok(rules)
    })
    .await
}

/// Loads one rule by id within one scope, or `None` when absent.
pub async fn get_rule(
    db: &DbPool,
    server_id: &str,
    account_id: &str,
    id: &str,
) -> Result<Option<RuleRecord>, ApiError> {
    let server_id = server_id.to_owned();
    let account_id = account_id.to_owned();
    let id = id.to_owned();
    db.run(move |conn| {
        let sql = format!(
            "SELECT {RULE_COLS} FROM push_rules \
             WHERE id = ?1 AND server_id = ?2 AND account_id = ?3"
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query_map(params![id, server_id, account_id], map_rule)?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    })
    .await
}

/// Stores one new rule, encrypting its webhook URL with `cipher` and checking
/// SSRF policy (loopback disabled in production).
pub async fn create_rule_with_policy(
    db: &DbPool,
    cipher: &MasterCipher,
    input: NewRule,
    allow_loopback: bool,
) -> Result<RuleRecord, ApiError> {
    let server_id = input.server_id.trim().to_string();
    let account_id = input.account_id.trim().to_string();
    if account_id.is_empty() {
        return Err(ApiError::bad_request("accountId is required"));
    }
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err(ApiError::bad_request("name is required"));
    }
    let url = validate_webhook_url_with_policy(&input.webhook_url, allow_loopback)?;
    let (enc, hint) = encrypt_url(cipher, &url)?;
    let now = now_millis();
    let record = RuleRecord {
        id: Uuid::new_v4().to_string(),
        server_id,
        account_id,
        name,
        enabled: input.enabled.unwrap_or(true),
        scope_mode: input.scope_mode.unwrap_or_default(),
        thread_ids: sanitize_strings(input.thread_ids),
        keywords: sanitize_strings(input.keywords),
        match_mention_me: input.match_mention_me.unwrap_or(false),
        match_files: input.match_files.unwrap_or(false),
        match_links: input.match_links.unwrap_or(false),
        target_kind: input.target_kind.unwrap_or_default(),
        webhook_url_enc: enc,
        webhook_url_hint: hint,
        created_at: now,
        updated_at: now,
    };
    let stored = record.clone();
    db.run(move |conn| {
        conn.execute(
            "INSERT INTO push_rules (\
               id, server_id, account_id, name, enabled, scope_mode, \
               thread_ids_json, keywords_json, match_mention_me, match_files, match_links, \
               target_kind, webhook_url_enc, webhook_url_hint, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                stored.id,
                stored.server_id,
                stored.account_id,
                stored.name,
                i64::from(stored.enabled),
                stored.scope_mode.as_db(),
                serde_json::to_string(&stored.thread_ids).unwrap_or_else(|_| "[]".to_string()),
                serde_json::to_string(&stored.keywords).unwrap_or_else(|_| "[]".to_string()),
                i64::from(stored.match_mention_me),
                i64::from(stored.match_files),
                i64::from(stored.match_links),
                stored.target_kind.as_db(),
                stored.webhook_url_enc,
                stored.webhook_url_hint,
                stored.created_at,
                stored.updated_at,
            ],
        )?;
        Ok(record)
    })
    .await
}

/// Applies a patch to one rule, re-encrypting its URL when one is provided.
pub async fn update_rule_with_policy(
    db: &DbPool,
    cipher: &MasterCipher,
    server_id: &str,
    account_id: &str,
    id: &str,
    patch: RulePatch,
    allow_loopback: bool,
) -> Result<Option<RuleRecord>, ApiError> {
    let Some(mut record) = get_rule(db, server_id, account_id, id).await? else {
        return Ok(None);
    };
    if let Some(name) = patch.name {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            return Err(ApiError::bad_request("name cannot be empty"));
        }
        record.name = trimmed;
    }
    if let Some(enabled) = patch.enabled {
        record.enabled = enabled;
    }
    if let Some(scope) = patch.scope_mode {
        record.scope_mode = scope;
    }
    if patch.thread_ids.is_some() {
        record.thread_ids = sanitize_strings(patch.thread_ids);
    }
    if patch.keywords.is_some() {
        record.keywords = sanitize_strings(patch.keywords);
    }
    if let Some(value) = patch.match_mention_me {
        record.match_mention_me = value;
    }
    if let Some(value) = patch.match_files {
        record.match_files = value;
    }
    if let Some(value) = patch.match_links {
        record.match_links = value;
    }
    if let Some(target) = patch.target_kind {
        record.target_kind = target;
    }
    if let Some(url) = patch.webhook_url {
        let url = validate_webhook_url_with_policy(&url, allow_loopback)?;
        let (enc, hint) = encrypt_url(cipher, &url)?;
        record.webhook_url_enc = enc;
        record.webhook_url_hint = hint;
    }
    record.updated_at = now_millis();
    let stored = record.clone();
    db.run(move |conn| {
        conn.execute(
            "UPDATE push_rules SET name = ?1, enabled = ?2, scope_mode = ?3, \
               thread_ids_json = ?4, keywords_json = ?5, match_mention_me = ?6, \
               match_files = ?7, match_links = ?8, target_kind = ?9, \
               webhook_url_enc = ?10, webhook_url_hint = ?11, updated_at = ?12 \
             WHERE id = ?13 AND server_id = ?14 AND account_id = ?15",
            params![
                stored.name,
                i64::from(stored.enabled),
                stored.scope_mode.as_db(),
                serde_json::to_string(&stored.thread_ids).unwrap_or_else(|_| "[]".to_string()),
                serde_json::to_string(&stored.keywords).unwrap_or_else(|_| "[]".to_string()),
                i64::from(stored.match_mention_me),
                i64::from(stored.match_files),
                i64::from(stored.match_links),
                stored.target_kind.as_db(),
                stored.webhook_url_enc,
                stored.webhook_url_hint,
                stored.updated_at,
                stored.id,
                stored.server_id,
                stored.account_id,
            ],
        )?;
        Ok(Some(record))
    })
    .await
}

/// Deletes one rule and returns whether a row matched.
pub async fn delete_rule(
    db: &DbPool,
    server_id: &str,
    account_id: &str,
    id: &str,
) -> Result<bool, ApiError> {
    let server_id = server_id.to_owned();
    let account_id = account_id.to_owned();
    let id = id.to_owned();
    db.run(move |conn| {
        let deleted = conn.execute(
            "DELETE FROM push_rules WHERE id = ?1 AND server_id = ?2 AND account_id = ?3",
            params![id, server_id, account_id],
        )?;
        Ok(deleted > 0)
    })
    .await
}

/// Whether the thread is whitelisted in the Work Circle for this scope.
pub async fn in_work_circle(
    db: &DbPool,
    server_id: &str,
    account_id: &str,
    thread_id: &str,
) -> Result<bool, ApiError> {
    let server_id = server_id.to_owned();
    let account_id = account_id.to_owned();
    let thread_id = thread_id.to_owned();
    db.run(move |conn| {
        let found = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_circle_items \
             WHERE server_id = ?1 AND account_id = ?2 AND thread_id = ?3)",
            params![server_id, account_id, thread_id],
            |row| row.get::<_, i64>(0),
        )?;
        Ok(found != 0)
    })
    .await
}

/// One recent delivery row, as returned by the deliveries log.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryView {
    pub id: String,
    pub server_id: String,
    pub account_id: String,
    pub rule_id: String,
    pub message_id: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    pub created_at: i64,
}

/// Identity of one delivery attempt: the scope plus the rule and message.
#[derive(Clone, Debug)]
pub struct DeliveryTarget {
    pub server_id: String,
    pub account_id: String,
    pub rule_id: String,
    pub message_id: String,
}

impl DeliveryTarget {
    pub fn new(server_id: String, account_id: String, rule_id: String, message_id: String) -> Self {
        Self {
            server_id,
            account_id,
            rule_id,
            message_id,
        }
    }
}

/// Whether a delivery for the target identity is already recorded, sent or
/// failed.
/// Atomically reserves a delivery row for `(server_id, account_id, rule_id,
/// message_id)` so concurrent requests never send the same card twice.
///
/// Inserts a `pending` row when absent, or re-claims an earlier `failed` row
/// so transient errors can be retried. Returns `true` only when this caller
/// owns the delivery attempt.
pub async fn claim_delivery(db: &DbPool, target: &DeliveryTarget) -> Result<bool, ApiError> {
    let target = target.clone();
    db.run(move |conn| {
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO push_deliveries (\
               id, server_id, account_id, rule_id, message_id, status, http_status, \
               error_message, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, 'pending', NULL, NULL, ?6)",
            params![
                Uuid::new_v4().to_string(),
                target.server_id,
                target.account_id,
                target.rule_id,
                target.message_id,
                now_millis(),
            ],
        )?;
        if inserted > 0 {
            return Ok(true);
        }
        let reclaimed = conn.execute(
            "UPDATE push_deliveries \
             SET status = 'pending', http_status = NULL, error_message = NULL \
             WHERE server_id = ?1 AND account_id = ?2 AND rule_id = ?3 \
               AND message_id = ?4 AND status = 'failed'",
            params![
                target.server_id,
                target.account_id,
                target.rule_id,
                target.message_id,
            ],
        )?;
        Ok(reclaimed > 0)
    })
    .await
}

/// Updates a previously claimed delivery row with its final outcome (`sent` or
/// `failed`).
pub async fn finish_delivery(
    db: &DbPool,
    target: DeliveryTarget,
    status: &'static str,
    http_status: Option<i64>,
    error_message: Option<String>,
) -> Result<(), ApiError> {
    db.run(move |conn| {
        conn.execute(
            "UPDATE push_deliveries \
             SET status = ?1, http_status = ?2, error_message = ?3 \
             WHERE server_id = ?4 AND account_id = ?5 AND rule_id = ?6 AND message_id = ?7",
            params![
                status,
                http_status,
                error_message,
                target.server_id,
                target.account_id,
                target.rule_id,
                target.message_id,
            ],
        )?;
        Ok(())
    })
    .await
}

/// Lists recent delivery outcomes for one scope, newest first.
pub async fn list_deliveries(
    db: &DbPool,
    server_id: &str,
    account_id: &str,
    limit: usize,
) -> Result<Vec<DeliveryView>, ApiError> {
    let server_id = server_id.to_owned();
    let account_id = account_id.to_owned();
    db.run(move |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, server_id, account_id, rule_id, message_id, status, \
                    http_status, error_message, created_at \
             FROM push_deliveries \
             WHERE server_id = ?1 AND account_id = ?2 \
             ORDER BY created_at DESC, id DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![server_id, account_id, limit as i64], |row| {
            Ok(DeliveryView {
                id: row.get(0)?,
                server_id: row.get(1)?,
                account_id: row.get(2)?,
                rule_id: row.get(3)?,
                message_id: row.get(4)?,
                status: row.get(5)?,
                http_status: row.get(6)?,
                error_message: row.get(7)?,
                created_at: row.get(8)?,
            })
        })?;
        let mut deliveries = Vec::new();
        for row in rows {
            deliveries.push(row?);
        }
        Ok(deliveries)
    })
    .await
}
