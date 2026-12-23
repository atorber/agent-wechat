use crate::{
    apps::assistant::{
        config::{resolve_runtime_config, ProviderCatalogEntry},
        protocol::{
            truncate_chars, ApprovalOutcome, AskUserQuestionAnswerItem, AssistantAvailability,
            AssistantEventKind, ChatContextMessage, QuotedChatMessage, SdkUserQuestionResult,
            SessionStatus,
        },
        runtime::DshSupervisor,
        store::{
            self, AssistantSession, AssistantSettings, AssistantTimelineEvent,
            DEFAULT_SESSION_TITLE,
        },
    },
    core::{app::AppContext, error::ApiError, scope::AppScope},
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;

const MAX_PROMPT_CHARS: usize = 16_000;
const MAX_CONTEXT_MESSAGES: usize = 80;
const MAX_POLL_WAIT_MS: u64 = 15_000;

#[derive(Clone)]
pub struct AssistantState {
    pub ctx: AppContext,
    pub supervisor: DshSupervisor,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusResponse {
    availability: AssistantAvailability,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dsh_path: Option<String>,
    dsh_home: String,
    workspace_dir: String,
    provider: String,
    model: String,
    providers: Vec<ProviderCatalogEntry>,
    runtime_active: bool,
    settings: AssistantSettings,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSettingsRequest {
    #[serde(default)]
    dsh_path: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsQuery {
    #[serde(default)]
    server_id: String,
    account_id: String,
    #[serde(default)]
    thread_id: Option<String>,
}

#[derive(Serialize)]
pub struct SessionsResponse {
    sessions: Vec<AssistantSession>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionRequest {
    #[serde(default)]
    server_id: String,
    account_id: String,
    thread_id: String,
    #[serde(default)]
    title: Option<String>,
}

#[derive(Serialize)]
pub struct SessionResponse {
    session: AssistantSession,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageRequest {
    #[serde(default)]
    server_id: String,
    account_id: String,
    thread_id: String,
    text: String,
    #[serde(default)]
    quoted_message: Option<QuotedChatMessage>,
    #[serde(default)]
    chat_context: Option<Vec<ChatContextMessage>>,
}

#[derive(Serialize)]
pub struct SendMessageResponse {
    session: AssistantSession,
    event: AssistantTimelineEvent,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventsQuery {
    #[serde(default)]
    server_id: String,
    account_id: String,
    thread_id: String,
    #[serde(default)]
    after_seq: i64,
    #[serde(default)]
    wait_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventsResponse {
    session: AssistantSession,
    events: Vec<AssistantTimelineEvent>,
    latest_seq: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeBody {
    #[serde(default)]
    server_id: String,
    account_id: String,
    thread_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalDecisionRequest {
    #[serde(default)]
    server_id: String,
    account_id: String,
    thread_id: String,
    outcome: ApprovalOutcome,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionDecisionRequest {
    #[serde(default)]
    server_id: String,
    account_id: String,
    thread_id: String,
    #[serde(default)]
    cancelled: bool,
    #[serde(default)]
    answers: Option<Vec<AskUserQuestionAnswerItem>>,
}

fn clean_opt(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

async fn build_status_response(state: &AssistantState) -> Result<StatusResponse, ApiError> {
    let settings = store::load_settings(&state.ctx.db).await?;
    let cfg = resolve_runtime_config(
        &state.ctx.data_dir,
        &state.supervisor.options,
        settings.dsh_path.as_deref(),
        settings.provider.as_deref(),
        settings.model.as_deref(),
    )
    .map_err(|err| ApiError::internal(err.to_string()))?;
    let runtime_active = state.supervisor.is_runtime_active().await;

    let (availability, reason) = if cfg.dsh_bin.is_some() {
        (AssistantAvailability::Ready, None)
    } else {
        (
            AssistantAvailability::DshMissing,
            Some(
                "DSH CLI executable not found. Install @deepseek-ai/dsh or configure dshPath."
                    .to_string(),
            ),
        )
    };

    Ok(StatusResponse {
        availability,
        reason,
        dsh_path: cfg.dsh_bin.map(|p| p.to_string_lossy().to_string()),
        dsh_home: cfg.dsh_home.to_string_lossy().to_string(),
        workspace_dir: cfg.workspace_dir.to_string_lossy().to_string(),
        provider: cfg.provider,
        model: cfg.model,
        providers: cfg.providers,
        runtime_active,
        settings,
    })
}

pub async fn get_status(
    State(state): State<AssistantState>,
) -> Result<Json<StatusResponse>, ApiError> {
    Ok(Json(build_status_response(&state).await?))
}

pub async fn update_settings(
    State(state): State<AssistantState>,
    Json(body): Json<UpdateSettingsRequest>,
) -> Result<Json<StatusResponse>, ApiError> {
    let mut settings = store::load_settings(&state.ctx.db).await?;
    if body.dsh_path.is_some() {
        settings.dsh_path = clean_opt(body.dsh_path);
    }
    if body.provider.is_some() {
        settings.provider = clean_opt(body.provider);
    }
    if body.model.is_some() {
        settings.model = clean_opt(body.model);
    }
    store::save_settings(&state.ctx.db, &settings).await?;
    Ok(Json(build_status_response(&state).await?))
}

pub async fn list_sessions(
    State(state): State<AssistantState>,
    Query(query): Query<ListSessionsQuery>,
) -> Result<Json<SessionsResponse>, ApiError> {
    let server_id = query.server_id.trim().to_string();
    let account_id = query.account_id.trim().to_string();
    if account_id.is_empty() {
        return Err(ApiError::bad_request("accountId is required"));
    }
    let thread_id = clean_opt(query.thread_id);
    let sessions = store::list_sessions(&state.ctx.db, server_id, account_id, thread_id).await?;
    Ok(Json(SessionsResponse { sessions }))
}

pub async fn create_session(
    State(state): State<AssistantState>,
    Json(body): Json<CreateSessionRequest>,
) -> Result<(StatusCode, Json<SessionResponse>), ApiError> {
    let scope = AppScope {
        server_id: body.server_id,
        account_id: body.account_id,
        thread_id: body.thread_id,
    }
    .normalized()?;
    let settings = store::load_settings(&state.ctx.db).await?;
    let cfg = resolve_runtime_config(
        &state.ctx.data_dir,
        &state.supervisor.options,
        settings.dsh_path.as_deref(),
        settings.provider.as_deref(),
        settings.model.as_deref(),
    )
    .map_err(|err| ApiError::internal(err.to_string()))?;

    let title = clean_opt(body.title)
        .map(|t| truncate_chars(&t, 60))
        .unwrap_or_else(|| DEFAULT_SESSION_TITLE.to_string());
    let session = store::create_session(
        &state.ctx.db,
        scope,
        title,
        cfg.provider,
        cfg.model,
        cfg.workspace_dir.to_string_lossy().to_string(),
    )
    .await?;
    state
        .supervisor
        .register_session(&session.dsh_session_id, &session.id)
        .await;
    Ok((StatusCode::CREATED, Json(SessionResponse { session })))
}

pub async fn delete_session(
    State(state): State<AssistantState>,
    Path(id): Path<String>,
    Query(scope): Query<AppScope>,
) -> Result<StatusCode, ApiError> {
    let scope = scope.normalized()?;
    let deleted = store::delete_session_scoped(&state.ctx.db, id, scope).await?;
    if !deleted {
        return Err(ApiError::not_found("assistant session not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

fn format_prompt_for_dsh(
    text: &str,
    quoted: Option<&QuotedChatMessage>,
    context: &[ChatContextMessage],
) -> String {
    let mut parts = Vec::new();
    if !context.is_empty() {
        parts.push("<wechat_conversation>".to_string());
        for msg in context {
            let speaker = if msg.is_self {
                format!("Me ({})", msg.sender_name.trim())
            } else {
                msg.sender_name.trim().to_string()
            };
            let ts = msg
                .timestamp
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|t| format!("[{t}] "))
                .unwrap_or_default();
            parts.push(format!("{ts}{speaker}: {}", msg.text.trim()));
        }
        parts.push("</wechat_conversation>".to_string());
    }
    if let Some(q) = quoted {
        let sender = q
            .sender_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Message");
        parts.push(format!(
            "<quoted_message sender=\"{sender}\">\n{}\n</quoted_message>",
            q.text.trim()
        ));
    }
    parts.push(text.to_string());
    parts.join("\n\n")
}

pub async fn send_message(
    State(state): State<AssistantState>,
    Path(id): Path<String>,
    Json(body): Json<SendMessageRequest>,
) -> Result<(StatusCode, Json<SendMessageResponse>), ApiError> {
    let scope = AppScope {
        server_id: body.server_id,
        account_id: body.account_id,
        thread_id: body.thread_id,
    }
    .normalized()?;
    let text = body.text.trim().to_string();
    if text.is_empty() {
        return Err(ApiError::bad_request("text is required"));
    }
    if text.chars().count() > MAX_PROMPT_CHARS {
        return Err(ApiError::bad_request("text exceeds maximum length"));
    }
    let context = body.chat_context.unwrap_or_default();
    if context.len() > MAX_CONTEXT_MESSAGES {
        return Err(ApiError::bad_request("chatContext exceeds 80 messages"));
    }

    let existing = store::get_session_scoped(&state.ctx.db, id.clone(), scope).await?;
    if existing.status == SessionStatus::Running {
        return Err(ApiError::conflict(
            "assistant session is already processing a message",
        ));
    }

    let settings = store::load_settings(&state.ctx.db).await?;
    let cfg = resolve_runtime_config(
        &state.ctx.data_dir,
        &state.supervisor.options,
        settings.dsh_path.as_deref(),
        settings.provider.as_deref(),
        settings.model.as_deref(),
    )
    .map_err(|err| ApiError::internal(err.to_string()))?;
    if cfg.dsh_bin.is_none() {
        return Err(ApiError::unavailable(
            "DSH CLI is not installed or could not be found. Install @deepseek-ai/dsh or set dshPath.",
        ));
    }

    let needs_resume = existing.turn_count > 0;
    let new_title = if existing.turn_count == 0 && existing.title == DEFAULT_SESSION_TITLE {
        Some(truncate_chars(&text, 36))
    } else {
        None
    };

    let event_payload = json!({
        "text": text,
        "quotedMessage": body.quoted_message.as_ref().map(|q| json!({
            "messageId": q.message_id,
            "senderName": q.sender_name,
            "text": truncate_chars(&q.text, 500),
        })),
        "contextCount": context.len(),
    });
    let prompt_text = format_prompt_for_dsh(&text, body.quoted_message.as_ref(), &context);

    let session = store::mark_turn_started(
        &state.ctx.db,
        existing.id.clone(),
        new_title,
        cfg.provider.clone(),
        cfg.model.clone(),
    )
    .await?;
    let event = store::append_event(
        &state.ctx.db,
        existing.id.clone(),
        AssistantEventKind::UserMessage,
        event_payload,
    )
    .await?;
    state.supervisor.notify(&existing.id).await;

    if let Err(err) = state
        .supervisor
        .submit_prompt(
            &cfg,
            existing.id.clone(),
            existing.dsh_session_id.clone(),
            prompt_text,
            needs_resume,
        )
        .await
    {
        let err_msg = match &err {
            ApiError::Unavailable(m)
            | ApiError::Internal(m)
            | ApiError::BadRequest(m)
            | ApiError::Conflict(m)
            | ApiError::NotFound(m) => m.clone(),
            ApiError::Unauthorized => "Unauthorized".to_string(),
        };
        let _ = store::set_session_status(
            &state.ctx.db,
            existing.id.clone(),
            SessionStatus::Idle,
            Some(err_msg.clone()),
        )
        .await;
        let _ = store::append_event(
            &state.ctx.db,
            existing.id.clone(),
            AssistantEventKind::TurnError,
            json!({ "message": err_msg }),
        )
        .await;
        state.supervisor.notify(&existing.id).await;
        return Err(err);
    }

    Ok((
        StatusCode::ACCEPTED,
        Json(SendMessageResponse { session, event }),
    ))
}

pub async fn poll_events(
    State(state): State<AssistantState>,
    Path(id): Path<String>,
    Query(query): Query<EventsQuery>,
) -> Result<Json<EventsResponse>, ApiError> {
    let scope = AppScope {
        server_id: query.server_id,
        account_id: query.account_id,
        thread_id: query.thread_id,
    }
    .normalized()?;
    let wait_ms = query.wait_ms.min(MAX_POLL_WAIT_MS);
    let mut rx = state.supervisor.subscribe(&id).await;
    let session = store::get_session_scoped(&state.ctx.db, id.clone(), scope.clone()).await?;
    let mut events = store::list_events_after(&state.ctx.db, id.clone(), query.after_seq).await?;

    if events.is_empty() && session.status == SessionStatus::Running && wait_ms > 0 {
        let _ = tokio::time::timeout(Duration::from_millis(wait_ms), rx.changed()).await;
        events = store::list_events_after(&state.ctx.db, id.clone(), query.after_seq).await?;
    }

    let latest_session = store::get_session_scoped(&state.ctx.db, id, scope).await?;
    let latest_seq = events.last().map(|e| e.seq).unwrap_or(query.after_seq);
    Ok(Json(EventsResponse {
        session: latest_session,
        events,
        latest_seq,
    }))
}

pub async fn stop_session(
    State(state): State<AssistantState>,
    Path(id): Path<String>,
    Json(body): Json<ScopeBody>,
) -> Result<Json<SessionResponse>, ApiError> {
    let scope = AppScope {
        server_id: body.server_id,
        account_id: body.account_id,
        thread_id: body.thread_id,
    }
    .normalized()?;
    let _ = store::get_session_scoped(&state.ctx.db, id.clone(), scope.clone()).await?;
    state.supervisor.stop_session(&id).await?;
    let session = store::get_session_scoped(&state.ctx.db, id, scope).await?;
    Ok(Json(SessionResponse { session }))
}

pub async fn respond_approval(
    State(state): State<AssistantState>,
    Path((id, request_id)): Path<(String, String)>,
    Json(body): Json<ApprovalDecisionRequest>,
) -> Result<StatusCode, ApiError> {
    let scope = AppScope {
        server_id: body.server_id,
        account_id: body.account_id,
        thread_id: body.thread_id,
    }
    .normalized()?;
    let _ = store::get_session_scoped(&state.ctx.db, id.clone(), scope).await?;
    state
        .supervisor
        .respond_approval(&id, &request_id, body.outcome)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn respond_question(
    State(state): State<AssistantState>,
    Path((id, request_id)): Path<(String, String)>,
    Json(body): Json<QuestionDecisionRequest>,
) -> Result<StatusCode, ApiError> {
    let scope = AppScope {
        server_id: body.server_id,
        account_id: body.account_id,
        thread_id: body.thread_id,
    }
    .normalized()?;
    let _ = store::get_session_scoped(&state.ctx.db, id.clone(), scope).await?;
    let result = if body.cancelled {
        SdkUserQuestionResult::Cancelled { cancelled: true }
    } else {
        SdkUserQuestionResult::Answered(crate::apps::assistant::protocol::AskUserQuestionAnswer {
            answers: body.answers.unwrap_or_default(),
        })
    };
    state
        .supervisor
        .respond_question(&id, &request_id, result)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
