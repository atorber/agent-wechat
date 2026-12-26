//! HTTP handlers for `/v1/apps/push-rules`.

use super::{
    matcher::{rule_matches, MessageFacts},
    store::{
        claim_delivery, create_rule_with_policy, decrypt_url, delete_rule, finish_delivery,
        get_rule, in_work_circle, list_deliveries, list_rules, update_rule_with_policy,
        validate_webhook_url_with_policy, DeliveryTarget, DeliveryView, NewRule, RulePatch,
        RuleView,
    },
    templates::{build_card, CardContext},
    TargetKind,
};
use crate::core::{app::AppContext, error::ApiError};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, patch, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Instant;

/// Runtime state shared by the push-rules routes: the service context plus a
/// short-timeout client that only ever targets the user's own webhook.
#[derive(Clone)]
pub struct PushRulesState {
    pub ctx: AppContext,
    pub http: reqwest::Client,
    pub allow_loopback: bool,
}

pub const DELIVER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const DEFAULT_DELIVERIES_LIMIT: usize = 50;
const MAX_DELIVERIES_LIMIT: usize = 200;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScopeQuery {
    #[serde(default)]
    server_id: String,
    account_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeliveriesQuery {
    #[serde(default)]
    server_id: String,
    account_id: String,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RulesResponse {
    rules: Vec<RuleView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RuleResponse {
    rule: RuleView,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeliveriesResponse {
    deliveries: Vec<DeliveryView>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TestRequest {
    #[serde(default)]
    server_id: String,
    #[serde(default)]
    account_id: String,
    #[serde(default)]
    rule_id: Option<String>,
    #[serde(default)]
    target_kind: Option<TargetKind>,
    #[serde(default)]
    webhook_url: Option<String>,
    #[serde(default)]
    rule_name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TestResponse {
    ok: bool,
    http_status: Option<u16>,
    latency_ms: u64,
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeliverRequest {
    #[serde(default)]
    server_id: String,
    account_id: String,
    message_id: String,
    message: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeliverResponse {
    matched: usize,
    sent: usize,
    failed: usize,
}

pub fn router(ctx: AppContext) -> Router {
    router_with_policy(ctx, false)
}

pub(super) fn router_with_policy(ctx: AppContext, allow_loopback: bool) -> Router {
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(DELIVER_TIMEOUT)
        .build()
        .expect("build push-rules HTTP client");
    Router::new()
        .route("/rules", get(handle_list_rules).post(handle_create_rule))
        .route(
            "/rules/{id}",
            patch(handle_update_rule).delete(handle_delete_rule),
        )
        .route("/test", post(handle_test_rule))
        .route("/deliver", post(handle_deliver))
        .route("/deliveries", get(handle_list_deliveries))
        .with_state(PushRulesState {
            ctx,
            http,
            allow_loopback,
        })
}

async fn handle_list_rules(
    State(state): State<PushRulesState>,
    Query(query): Query<ScopeQuery>,
) -> Result<Json<RulesResponse>, ApiError> {
    let (server_id, account_id) = require_scope(query.server_id, query.account_id)?;
    let rules = list_rules(&state.ctx.db, &server_id, &account_id).await?;
    let views = rules.iter().map(RuleView::from).collect();
    Ok(Json(RulesResponse { rules: views }))
}

async fn handle_create_rule(
    State(state): State<PushRulesState>,
    Json(body): Json<NewRule>,
) -> Result<(StatusCode, Json<RuleResponse>), ApiError> {
    let record =
        create_rule_with_policy(&state.ctx.db, &state.ctx.cipher, body, state.allow_loopback)
            .await?;
    Ok((
        StatusCode::CREATED,
        Json(RuleResponse {
            rule: RuleView::from(&record),
        }),
    ))
}

async fn handle_update_rule(
    State(state): State<PushRulesState>,
    Path(id): Path<String>,
    Query(query): Query<ScopeQuery>,
    Json(body): Json<RulePatch>,
) -> Result<Json<RuleResponse>, ApiError> {
    let (server_id, account_id) = require_scope(query.server_id, query.account_id)?;
    let record = update_rule_with_policy(
        &state.ctx.db,
        &state.ctx.cipher,
        &server_id,
        &account_id,
        &id,
        body,
        state.allow_loopback,
    )
    .await?;
    match record {
        Some(record) => Ok(Json(RuleResponse {
            rule: RuleView::from(&record),
        })),
        None => Err(ApiError::not_found("push rule not found")),
    }
}

async fn handle_delete_rule(
    State(state): State<PushRulesState>,
    Path(id): Path<String>,
    Query(query): Query<ScopeQuery>,
) -> Result<StatusCode, ApiError> {
    let (server_id, account_id) = require_scope(query.server_id, query.account_id)?;
    let deleted = delete_rule(&state.ctx.db, &server_id, &account_id, &id).await?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("push rule not found"))
    }
}

async fn handle_list_deliveries(
    State(state): State<PushRulesState>,
    Query(query): Query<DeliveriesQuery>,
) -> Result<Json<DeliveriesResponse>, ApiError> {
    let (server_id, account_id) = require_scope(query.server_id, query.account_id)?;
    let limit = query
        .limit
        .unwrap_or(DEFAULT_DELIVERIES_LIMIT)
        .min(MAX_DELIVERIES_LIMIT);
    let deliveries = list_deliveries(&state.ctx.db, &server_id, &account_id, limit).await?;
    Ok(Json(DeliveriesResponse { deliveries }))
}

async fn handle_test_rule(
    State(state): State<PushRulesState>,
    Json(body): Json<TestRequest>,
) -> Result<Json<TestResponse>, ApiError> {
    let server_id = body.server_id.trim().to_string();
    let account_id = body.account_id.trim().to_string();

    let (rule_name, target_kind, url) = match body.rule_id {
        Some(rule_id) => {
            let Some(rule) = get_rule(&state.ctx.db, &server_id, &account_id, &rule_id).await?
            else {
                return Ok(Json(TestResponse {
                    ok: false,
                    http_status: None,
                    latency_ms: 0,
                    message: "Rule not found".to_string(),
                }));
            };
            let url = decrypt_url(&state.ctx.cipher, &rule.webhook_url_enc)?;
            let url = validate_webhook_url_with_policy(&url, state.allow_loopback)?;
            let rule_name = body
                .rule_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&rule.name)
                .to_string();
            let target_kind = body.target_kind.unwrap_or(rule.target_kind);
            (rule_name, target_kind, url)
        }
        None => {
            let url = match body.webhook_url {
                Some(raw) => validate_webhook_url_with_policy(&raw, state.allow_loopback)?,
                None => return Err(ApiError::bad_request("webhookUrl is required")),
            };
            let rule_name = body
                .rule_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Test card")
                .to_string();
            (rule_name, body.target_kind.unwrap_or_default(), url)
        }
    };

    let placeholder = json!({
        "threadId": "test",
        "senderName": "Push rules test",
        "body": "This is a test card from agent-wechat push rules",
    });
    let card_ctx = CardContext::from_parts(rule_name, server_id, account_id, &placeholder);
    let card = build_card(target_kind, &card_ctx);

    let started = Instant::now();
    let result = state.http.post(&url).json(&card).send().await;
    let latency_ms = started.elapsed().as_millis() as u64;
    match result {
        Ok(response) => {
            let http_status = Some(response.status().as_u16());
            let ok = response.status().is_success();
            let message = if ok {
                "Delivered".to_string()
            } else {
                format!("Webhook responded with {}", response.status())
            };
            Ok(Json(TestResponse {
                ok,
                http_status,
                latency_ms,
                message,
            }))
        }
        Err(error) => Ok(Json(TestResponse {
            ok: false,
            http_status: None,
            latency_ms,
            message: format!("Webhook request failed: {}", error.without_url()),
        })),
    }
}

async fn handle_deliver(
    State(state): State<PushRulesState>,
    Json(body): Json<DeliverRequest>,
) -> Result<Json<DeliverResponse>, ApiError> {
    let server_id = body.server_id.trim().to_string();
    let account_id = body.account_id.trim().to_string();
    let message_id = body.message_id.trim().to_string();
    if account_id.is_empty() {
        return Err(ApiError::bad_request("accountId is required"));
    }
    if message_id.is_empty() {
        return Err(ApiError::bad_request("messageId is required"));
    }
    if !body.message.is_object() {
        return Err(ApiError::bad_request("message is required"));
    }

    let facts = MessageFacts::from_message(&body.message);
    if !facts.is_incoming || facts.is_system || facts.is_recalled || facts.thread_id.is_empty() {
        return Ok(Json(DeliverResponse {
            matched: 0,
            sent: 0,
            failed: 0,
        }));
    }

    let rules = list_rules(&state.ctx.db, &server_id, &account_id).await?;
    let in_work_circle =
        in_work_circle(&state.ctx.db, &server_id, &account_id, &facts.thread_id).await?;

    let mut matched = 0usize;
    let mut sent = 0usize;
    let mut failed = 0usize;

    for rule in rules {
        if !rule_matches(&rule, &facts, in_work_circle) {
            continue;
        }
        matched += 1;
        let target = DeliveryTarget::new(
            server_id.clone(),
            account_id.clone(),
            rule.id.clone(),
            message_id.clone(),
        );
        if !claim_delivery(&state.ctx.db, &target).await? {
            continue;
        }
        let Ok(url) = decrypt_url(&state.ctx.cipher, &rule.webhook_url_enc)
            .and_then(|raw| validate_webhook_url_with_policy(&raw, state.allow_loopback))
        else {
            failed += 1;
            finish_delivery(
                &state.ctx.db,
                target,
                "failed",
                None,
                Some("cannot decrypt or validate webhook URL".to_string()),
            )
            .await?;
            continue;
        };
        let card_ctx = CardContext::from_parts(
            rule.name.clone(),
            server_id.clone(),
            account_id.clone(),
            &body.message,
        );
        let card = build_card(rule.target_kind, &card_ctx);
        match state.http.post(&url).json(&card).send().await {
            Ok(response) => {
                let status = response.status().as_u16();
                if response.status().is_success() {
                    sent += 1;
                    finish_delivery(&state.ctx.db, target, "sent", Some(status as i64), None)
                        .await?;
                } else {
                    failed += 1;
                    finish_delivery(
                        &state.ctx.db,
                        target,
                        "failed",
                        Some(status as i64),
                        Some(format!("Webhook responded with HTTP {status}")),
                    )
                    .await?;
                }
            }
            Err(error) => {
                failed += 1;
                finish_delivery(
                    &state.ctx.db,
                    target,
                    "failed",
                    None,
                    Some(error.without_url().to_string()),
                )
                .await?;
            }
        }
    }

    Ok(Json(DeliverResponse {
        matched,
        sent,
        failed,
    }))
}

fn require_scope(server_id: String, account_id: String) -> Result<(String, String), ApiError> {
    let server_id = server_id.trim().to_string();
    let account_id = account_id.trim().to_string();
    if account_id.is_empty() {
        return Err(ApiError::bad_request("accountId is required"));
    }
    Ok((server_id, account_id))
}
