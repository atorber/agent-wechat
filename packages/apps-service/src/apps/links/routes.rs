//! HTTP handlers for `/v1/apps/links`.

use super::{
    normalize::SourceKind,
    store::{
        decode_cursor, get_item, list_items, sanitize_tags, sanitize_title, save_summary,
        update_item, LinkItem, ListLinksParams, UpdateLinkPatch, DEFAULT_LIMIT, MAX_LIMIT,
    },
};
use crate::core::{
    app::AppContext,
    error::ApiError,
    llm::{CompletionRequest, LlmMessage, LlmPurpose, LlmRole},
};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::{Deserialize, Serialize};

const MAX_CONTENT_MARKDOWN_CHARS: usize = 12_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ListItemsQuery {
    #[serde(default)]
    server_id: String,
    account_id: String,
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    source_kind: Option<String>,
    #[serde(default)]
    unread_only: Option<bool>,
    #[serde(default)]
    starred: Option<bool>,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    include_recalled: Option<bool>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ListItemsResponse {
    items: Vec<LinkItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScopeQueryFallback {
    #[serde(default)]
    server_id: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PatchItemRequest {
    #[serde(default)]
    server_id: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    is_read: Option<bool>,
    #[serde(default)]
    is_starred: Option<bool>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    title: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SummarizeItemRequest {
    #[serde(default)]
    server_id: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    content_markdown: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ItemResponse {
    item: LinkItem,
}

fn non_empty_opt(raw: Option<String>) -> Option<String> {
    raw.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn resolve_scope(
    body_server_id: Option<String>,
    body_account_id: Option<String>,
    query: ScopeQueryFallback,
) -> Result<(String, String), ApiError> {
    let server_id = body_server_id
        .or(query.server_id)
        .unwrap_or_default()
        .trim()
        .to_string();
    let account_id = non_empty_opt(body_account_id)
        .or_else(|| non_empty_opt(query.account_id))
        .ok_or_else(|| ApiError::bad_request("accountId is required"))?;
    Ok((server_id, account_id))
}

pub(super) async fn handle_list_items(
    State(ctx): State<AppContext>,
    Query(query): Query<ListItemsQuery>,
) -> Result<Json<ListItemsResponse>, ApiError> {
    let server_id = query.server_id.trim().to_string();
    let account_id = query.account_id.trim().to_string();
    if account_id.is_empty() {
        return Err(ApiError::bad_request("accountId is required"));
    }

    let source_kind = match non_empty_opt(query.source_kind) {
        Some(raw) => Some(
            SourceKind::parse(&raw).ok_or_else(|| ApiError::bad_request("invalid sourceKind"))?,
        ),
        None => None,
    };
    let cursor = match non_empty_opt(query.cursor) {
        Some(raw) => Some(decode_cursor(&raw)?),
        None => None,
    };
    let limit = match query.limit {
        Some(0) => return Err(ApiError::bad_request("limit must be at least 1")),
        Some(n) => n.min(MAX_LIMIT),
        None => DEFAULT_LIMIT,
    };

    let params = ListLinksParams {
        server_id,
        account_id,
        thread_id: non_empty_opt(query.thread_id),
        source_kind,
        unread_only: query.unread_only.unwrap_or(false),
        starred: query.starred,
        tag: non_empty_opt(query.tag),
        query: non_empty_opt(query.q),
        include_recalled: query.include_recalled.unwrap_or(false),
        cursor,
        limit,
    };

    let (items, next_cursor) = ctx.db.run(move |conn| list_items(conn, &params)).await?;

    Ok(Json(ListItemsResponse { items, next_cursor }))
}

pub(super) async fn handle_patch_item(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
    Query(scope_query): Query<ScopeQueryFallback>,
    Json(body): Json<PatchItemRequest>,
) -> Result<Json<ItemResponse>, ApiError> {
    let (server_id, account_id) = resolve_scope(body.server_id, body.account_id, scope_query)?;
    if body.is_read.is_none()
        && body.is_starred.is_none()
        && body.tags.is_none()
        && body.title.is_none()
    {
        return Err(ApiError::bad_request(
            "at least one of isRead, isStarred, tags, or title is required",
        ));
    }

    let tags = match body.tags {
        Some(raw) => Some(sanitize_tags(raw)?),
        None => None,
    };
    let title = match body.title {
        Some(raw) => Some(sanitize_title(raw)?),
        None => None,
    };
    let patch = UpdateLinkPatch {
        is_read: body.is_read,
        is_starred: body.is_starred,
        tags,
        title,
    };

    let item = ctx
        .db
        .run(move |conn| update_item(conn, &server_id, &account_id, &id, patch))
        .await?;

    Ok(Json(ItemResponse { item }))
}

fn build_summary_prompt(item: &LinkItem, content_markdown: Option<&str>) -> String {
    let mut parts = Vec::new();
    if !item.title.is_empty() {
        parts.push(format!("Title: {}", item.title));
    }
    if let Some(ref account_name) = item.account_name {
        parts.push(format!("Source: {account_name}"));
    }
    if !item.domain.is_empty() {
        parts.push(format!("Domain: {}", item.domain));
    }
    parts.push(format!("URL: {}", item.normalized_url));
    if let Some(ref description) = item.description {
        parts.push(format!("Description: {description}"));
    }

    if let Some(markdown) = content_markdown.map(str::trim).filter(|s| !s.is_empty()) {
        let excerpt: String = markdown.chars().take(MAX_CONTENT_MARKDOWN_CHARS).collect();
        parts.push(format!("\nArticle content:\n{excerpt}"));
    } else {
        parts.push(
            "\nFull article body is unavailable; summarize concisely from the metadata above without fabricating details."
                .to_string(),
        );
    }

    parts.join("\n")
}

pub(super) async fn handle_summarize_item(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
    Query(scope_query): Query<ScopeQueryFallback>,
    Json(body): Json<SummarizeItemRequest>,
) -> Result<Json<ItemResponse>, ApiError> {
    let (server_id, account_id) = resolve_scope(body.server_id, body.account_id, scope_query)?;
    let lookup_server = server_id.clone();
    let lookup_account = account_id.clone();
    let lookup_id = id.clone();

    let item = ctx
        .db
        .run(move |conn| get_item(conn, &lookup_server, &lookup_account, &lookup_id))
        .await?;

    let user_prompt = build_summary_prompt(&item, body.content_markdown.as_deref());
    let completion = ctx
        .llm
        .complete(CompletionRequest {
            purpose: LlmPurpose::LinkSummary,
            messages: vec![
                LlmMessage {
                    role: LlmRole::System,
                    content: "You summarize shared web links and WeChat Official Account articles concisely. \
                              Respond in the same language as the source content with a brief overview \
                              and 2-4 key bullet points. Do not invent facts absent from the input."
                        .to_string(),
                },
                LlmMessage {
                    role: LlmRole::User,
                    content: user_prompt,
                },
            ],
            temperature: Some(0.2),
            max_tokens: Some(512),
            provider_override: None,
            model_override: None,
        })
        .await?;

    let summary = completion.text.trim().to_string();
    if summary.is_empty() {
        return Err(ApiError::internal("LLM returned an empty summary"));
    }

    let updated = ctx
        .db
        .run(move |conn| save_summary(conn, &server_id, &account_id, &id, summary))
        .await?;

    Ok(Json(ItemResponse { item: updated }))
}
