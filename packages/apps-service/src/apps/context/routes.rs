//! HTTP handlers for `/v1/apps/context`.
//!
//! Every route is scoped by `serverId` and `accountId`, so one hub or account
//! never reads or writes another one's Work Circle or Soul rows.

use super::{
    draft::{self, CurrentSoul, DraftRequest, SoulDraft},
    overview::{self, Overview},
    store::{
        self, MemberInput, SoulInput, WorkCircleInput, MAX_NAME_CHARS, MAX_NOTE_CHARS,
        MAX_STAGE_CHARS,
    },
};
use crate::core::{
    app::AppContext,
    error::ApiError,
    soul::{
        GroupMemberPersona, PersonaProfile, ResolvedMemberPersona, ThreadSoulBundle,
        WorkCircleItem, WorkCircleKind,
    },
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};

const MAX_BATCH_ITEMS: usize = 200;
const MAX_SOUL_FIELD_CHARS: usize = 4_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccountQuery {
    #[serde(default)]
    server_id: String,
    account_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThreadQuery {
    #[serde(default)]
    server_id: String,
    account_id: String,
    thread_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DueFollowupsQuery {
    #[serde(default)]
    now: Option<i64>,
}

#[derive(Serialize)]
pub(super) struct ItemsResponse {
    items: Vec<WorkCircleItem>,
}

#[derive(Serialize)]
pub(super) struct WorkCircleResponse {
    item: WorkCircleItem,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkCircleBody {
    #[serde(default)]
    server_id: String,
    account_id: String,
    #[serde(default)]
    kind: WorkCircleKind,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    company: String,
    #[serde(default)]
    stage: String,
    #[serde(default)]
    pinned_note: String,
    #[serde(default, deserialize_with = "deserialize_optional_i64")]
    next_followup_at: Option<Option<i64>>,
}

/// One chat of a batch sync: what the Work Circle picker sends per thread.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BatchItem {
    thread_id: String,
    #[serde(default)]
    kind: WorkCircleKind,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    company: String,
    #[serde(default)]
    stage: String,
    #[serde(default)]
    pinned_note: String,
    #[serde(default, deserialize_with = "deserialize_optional_i64")]
    next_followup_at: Option<Option<i64>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BatchBody {
    #[serde(default)]
    server_id: String,
    account_id: String,
    #[serde(default)]
    add: Vec<BatchItem>,
    #[serde(default)]
    remove: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BatchResponse {
    added: usize,
    removed: usize,
    items: Vec<WorkCircleItem>,
}

#[derive(Serialize)]
pub(super) struct AckFollowupResponse {
    acknowledged: bool,
    at: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SoulResponse {
    profile: Option<PersonaProfile>,
    group_members: Vec<ResolvedMemberPersona>,
}

#[derive(Serialize)]
pub(super) struct MemberResponse {
    member: GroupMemberPersona,
}

#[derive(Serialize)]
pub(super) struct DraftResponse {
    draft: SoulDraft,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SoulBody {
    #[serde(default)]
    server_id: String,
    account_id: String,
    thread_id: String,
    #[serde(default)]
    kind: WorkCircleKind,
    #[serde(default)]
    relationship: String,
    #[serde(default)]
    attitude_and_style: String,
    #[serde(default)]
    my_role: String,
    #[serde(default)]
    ai_guidance: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MemberBody {
    #[serde(default)]
    server_id: String,
    account_id: String,
    thread_id: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    role_tag: String,
    #[serde(default)]
    persona_note: String,
}

/// Reads `null` as "no follow-up date" and an omitted field as "leave it out".
fn deserialize_optional_i64<'de, D>(deserializer: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<i64>::deserialize(deserializer)?;
    Ok(Some(value))
}

fn account_scope(server_id: &str, account_id: &str) -> Result<(String, String), ApiError> {
    let account = account_id.trim();
    if account.is_empty() {
        return Err(ApiError::bad_request("accountId is required"));
    }
    Ok((server_id.trim().to_string(), account.to_string()))
}

fn thread_scope(
    server_id: &str,
    account_id: &str,
    thread_id: &str,
) -> Result<(String, String, String), ApiError> {
    let (server, account) = account_scope(server_id, account_id)?;
    let thread = thread_id.trim();
    if thread.is_empty() {
        return Err(ApiError::bad_request("threadId is required"));
    }
    Ok((server, account, thread.to_string()))
}

/// One Work Circle row in the shape both the single and the batch route read.
#[derive(Clone, Copy, Debug)]
struct WorkCircleFields<'a> {
    kind: WorkCircleKind,
    display_name: &'a str,
    company: &'a str,
    stage: &'a str,
    pinned_note: &'a str,
    next_followup_at: Option<i64>,
}

fn work_circle_input(
    server_id: String,
    account_id: String,
    thread_id: String,
    fields: WorkCircleFields<'_>,
) -> WorkCircleInput {
    WorkCircleInput {
        server_id,
        account_id,
        thread_id,
        kind: fields.kind,
        display_name: store::clean_text(fields.display_name, MAX_NAME_CHARS),
        company: store::clean_text(fields.company, MAX_NAME_CHARS),
        stage: store::clean_text(fields.stage, MAX_STAGE_CHARS),
        pinned_note: store::clean_text(fields.pinned_note, MAX_NOTE_CHARS),
        next_followup_at: fields.next_followup_at,
    }
}

pub(super) async fn list_work_circle(
    State(ctx): State<AppContext>,
    Query(query): Query<AccountQuery>,
) -> Result<Json<ItemsResponse>, ApiError> {
    let (server_id, account_id) = account_scope(&query.server_id, &query.account_id)?;
    let items = ctx
        .db
        .run(move |conn| store::list_work_circle(conn, &server_id, &account_id))
        .await?;
    Ok(Json(ItemsResponse { items }))
}

pub(super) async fn upsert_work_circle(
    State(ctx): State<AppContext>,
    Path(thread_id): Path<String>,
    Json(body): Json<WorkCircleBody>,
) -> Result<Json<WorkCircleResponse>, ApiError> {
    let (server_id, account_id, thread_id) =
        thread_scope(&body.server_id, &body.account_id, &thread_id)?;
    let input = work_circle_input(
        server_id,
        account_id,
        thread_id,
        WorkCircleFields {
            kind: body.kind,
            display_name: &body.display_name,
            company: &body.company,
            stage: &body.stage,
            pinned_note: &body.pinned_note,
            next_followup_at: body.next_followup_at.flatten(),
        },
    );
    let item = ctx
        .db
        .run(move |conn| store::upsert_work_circle(conn, &input))
        .await?;
    Ok(Json(WorkCircleResponse { item }))
}

pub(super) async fn delete_work_circle(
    State(ctx): State<AppContext>,
    Path(thread_id): Path<String>,
    Query(query): Query<AccountQuery>,
) -> Result<StatusCode, ApiError> {
    let (server_id, account_id, thread_id) =
        thread_scope(&query.server_id, &query.account_id, &thread_id)?;
    let removed = ctx
        .db
        .run(move |conn| store::delete_work_circle(conn, &server_id, &account_id, &thread_id))
        .await?;
    if !removed {
        return Err(ApiError::not_found("work circle item not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Adds and removes chats in one call, for the 30-second Work Circle picker.
/// A chat named in both lists is left in the Work Circle.
pub(super) async fn batch_work_circle(
    State(ctx): State<AppContext>,
    Json(body): Json<BatchBody>,
) -> Result<Json<BatchResponse>, ApiError> {
    let (server_id, account_id) = account_scope(&body.server_id, &body.account_id)?;
    if body.add.len() + body.remove.len() > MAX_BATCH_ITEMS {
        return Err(ApiError::bad_request("too many chats in one batch"));
    }
    let adds: Vec<WorkCircleInput> = body
        .add
        .iter()
        .filter_map(|item| {
            let thread_id = item.thread_id.trim();
            if thread_id.is_empty() {
                return None;
            }
            Some(work_circle_input(
                server_id.clone(),
                account_id.clone(),
                thread_id.to_string(),
                WorkCircleFields {
                    kind: item.kind,
                    display_name: &item.display_name,
                    company: &item.company,
                    stage: &item.stage,
                    pinned_note: &item.pinned_note,
                    next_followup_at: item.next_followup_at.flatten(),
                },
            ))
        })
        .collect();
    let removes: Vec<String> = body
        .remove
        .iter()
        .map(|thread_id| thread_id.trim().to_string())
        .filter(|thread_id| !thread_id.is_empty())
        .collect();

    let (added, removed, items) = ctx
        .db
        .run(move |conn| {
            let keep: Vec<String> = adds.iter().map(|input| input.thread_id.clone()).collect();
            let mut added = 0usize;
            for input in &adds {
                if store::add_work_circle_if_absent(conn, input)? {
                    added += 1;
                }
            }
            let mut removed = 0usize;
            for thread_id in &removes {
                if keep.contains(thread_id) {
                    continue;
                }
                if store::delete_work_circle(conn, &server_id, &account_id, thread_id)? {
                    removed += 1;
                }
            }
            let items = store::list_work_circle(conn, &server_id, &account_id)?;
            Ok((added, removed, items))
        })
        .await?;
    Ok(Json(BatchResponse {
        added,
        removed,
        items,
    }))
}

pub(super) async fn due_followups(
    State(ctx): State<AppContext>,
    Query(query): Query<DueFollowupsQuery>,
) -> Result<Json<ItemsResponse>, ApiError> {
    let now = query.now.unwrap_or_else(store::now_millis);
    let items = ctx
        .db
        .run(move |conn| store::due_followups(conn, now))
        .await?;
    Ok(Json(ItemsResponse { items }))
}

pub(super) async fn ack_followup(
    State(ctx): State<AppContext>,
    Path(thread_id): Path<String>,
    Query(query): Query<AccountQuery>,
) -> Result<Json<AckFollowupResponse>, ApiError> {
    let (server_id, account_id, thread_id) =
        thread_scope(&query.server_id, &query.account_id, &thread_id)?;
    let now = store::now_millis();
    let acknowledged = ctx
        .db
        .run(move |conn| store::ack_followup(conn, &server_id, &account_id, &thread_id, now))
        .await?;
    if !acknowledged {
        return Err(ApiError::not_found("work circle item not found"));
    }
    Ok(Json(AckFollowupResponse {
        acknowledged: true,
        at: now,
    }))
}

pub(super) async fn overview(
    State(ctx): State<AppContext>,
    Query(query): Query<ThreadQuery>,
) -> Result<Json<Overview>, ApiError> {
    let (server_id, account_id, thread_id) =
        thread_scope(&query.server_id, &query.account_id, &query.thread_id)?;
    let overview = ctx
        .db
        .run(move |conn| overview::load_overview(conn, &server_id, &account_id, &thread_id))
        .await?;
    Ok(Json(overview))
}

pub(super) async fn get_soul(
    State(ctx): State<AppContext>,
    Query(query): Query<ThreadQuery>,
) -> Result<Json<SoulResponse>, ApiError> {
    let (server_id, account_id, thread_id) =
        thread_scope(&query.server_id, &query.account_id, &query.thread_id)?;
    let bundle = ctx
        .db
        .run(move |conn| store::soul_bundle(conn, &server_id, &account_id, &thread_id))
        .await?;
    Ok(Json(soul_response(bundle)))
}

fn soul_response(bundle: ThreadSoulBundle) -> SoulResponse {
    SoulResponse {
        profile: bundle.profile,
        group_members: bundle.group_members,
    }
}

pub(super) async fn upsert_soul(
    State(ctx): State<AppContext>,
    Json(body): Json<SoulBody>,
) -> Result<Json<SoulResponse>, ApiError> {
    let (server_id, account_id, thread_id) =
        thread_scope(&body.server_id, &body.account_id, &body.thread_id)?;
    let input = SoulInput {
        server_id,
        account_id,
        thread_id,
        kind: body.kind,
        relationship: store::clean_text(&body.relationship, MAX_SOUL_FIELD_CHARS),
        attitude_and_style: store::clean_text(&body.attitude_and_style, MAX_SOUL_FIELD_CHARS),
        my_role: store::clean_text(&body.my_role, MAX_SOUL_FIELD_CHARS),
        ai_guidance: store::clean_text(&body.ai_guidance, MAX_SOUL_FIELD_CHARS),
    };
    let (server_id, account_id, thread_id) = (
        input.server_id.clone(),
        input.account_id.clone(),
        input.thread_id.clone(),
    );
    let bundle = ctx
        .db
        .run(move |conn| {
            let _ = store::upsert_profile(conn, &input)?;
            store::soul_bundle(conn, &server_id, &account_id, &thread_id)
        })
        .await?;
    Ok(Json(soul_response(bundle)))
}

pub(super) async fn upsert_member(
    State(ctx): State<AppContext>,
    Path(member_id): Path<String>,
    Json(body): Json<MemberBody>,
) -> Result<Json<MemberResponse>, ApiError> {
    let (server_id, account_id, thread_id) =
        thread_scope(&body.server_id, &body.account_id, &body.thread_id)?;
    let member_id = member_id.trim();
    if member_id.is_empty() {
        return Err(ApiError::bad_request("memberId is required"));
    }
    let input = MemberInput {
        server_id,
        account_id,
        thread_id,
        member_id: member_id.to_string(),
        display_name: store::clean_text(&body.display_name, MAX_NAME_CHARS),
        role_tag: store::clean_text(&body.role_tag, MAX_NAME_CHARS),
        persona_note: store::clean_text(&body.persona_note, MAX_NOTE_CHARS),
    };
    let member = ctx
        .db
        .run(move |conn| store::upsert_member(conn, &input))
        .await?;
    Ok(Json(MemberResponse { member }))
}

pub(super) async fn delete_member(
    State(ctx): State<AppContext>,
    Path(member_id): Path<String>,
    Query(query): Query<ThreadQuery>,
) -> Result<StatusCode, ApiError> {
    let (server_id, account_id, thread_id) =
        thread_scope(&query.server_id, &query.account_id, &query.thread_id)?;
    let removed = ctx
        .db
        .run(move |conn| {
            store::delete_member(conn, &server_id, &account_id, &thread_id, member_id.trim())
        })
        .await?;
    if !removed {
        return Err(ApiError::not_found("group member not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Asks the configured provider for a Soul draft. The draft is returned for
/// review only: this route never writes to SQLite.
pub(super) async fn draft_soul(
    State(ctx): State<AppContext>,
    Json(body): Json<DraftRequest>,
) -> Result<Json<DraftResponse>, ApiError> {
    let (server_id, account_id, thread_id) =
        thread_scope(&body.server_id, &body.account_id, &body.thread_id)?;
    let mut request = body;
    request.server_id = server_id;
    request.account_id = account_id;
    request.thread_id = thread_id;

    let saved = {
        let (server_id, account_id, thread_id) = (
            request.server_id.clone(),
            request.account_id.clone(),
            request.thread_id.clone(),
        );
        ctx.db
            .run(move |conn| store::soul_bundle(conn, &server_id, &account_id, &thread_id))
            .await?
    };
    if request.current_soul.is_none() {
        request.current_soul = Some(CurrentSoul::from_profile(saved.profile.as_ref()));
    }

    let response = ctx
        .llm
        .complete(draft::completion_request(&request))
        .await?;
    let draft = draft::parse_draft(&response.text)?;
    Ok(Json(DraftResponse { draft }))
}
