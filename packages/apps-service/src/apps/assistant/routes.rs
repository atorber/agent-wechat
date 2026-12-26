use crate::{
    apps::assistant::{
        config::{
            discover_dsh_binary, has_usable_dsh, resolve_dsh_home, resolve_runtime_config,
            ProviderCatalogEntry,
        },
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
    core::{
        app::AppContext,
        error::ApiError,
        llm::{
            service::{engine_status, EngineStatus, UNCONFIGURED_MESSAGE},
            store as llm_store, ActiveEngine, CompletionRequest, LlmMessage, LlmPurpose, LlmRole,
            LlmStreamChunk,
        },
        scope::AppScope,
    },
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};
use tokio::task::AbortHandle;

/// In-flight BYOK streaming turns, keyed by session id.
pub type ActiveTurns = Arc<tokio::sync::Mutex<HashMap<String, AbortHandle>>>;

const MAX_PROMPT_CHARS: usize = 16_000;
const MAX_CONTEXT_MESSAGES: usize = 80;
const MAX_POLL_WAIT_MS: u64 = 15_000;
const BYOK_SYSTEM_PROMPT: &str =
    "You are a helpful AI assistant inside WeChatPro. Answer the user using the WeChat conversation context when it helps. Be concise and accurate.";
const DSH_MISSING_MESSAGE: &str =
    "DSH CLI executable not found. Install @deepseek-ai/dsh or configure dshPath.";

#[derive(Clone)]
pub struct AssistantState {
    pub ctx: AppContext,
    pub supervisor: DshSupervisor,
    /// Abort handles of in-flight BYOK streaming turns, keyed by session id.
    pub active_turns: ActiveTurns,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusResponse {
    availability: AssistantAvailability,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    engine: Option<ActiveEngine>,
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

fn error_message(error: &ApiError) -> String {
    match error {
        ApiError::BadRequest(message)
        | ApiError::NotFound(message)
        | ApiError::Conflict(message)
        | ApiError::Unavailable(message)
        | ApiError::Internal(message) => message.clone(),
        ApiError::Unauthorized => "Unauthorized".to_string(),
    }
}

/// The assistant workspace directory, always absolute so a relative data dir
/// is resolved once against the service process.
fn workspace_dir(data_dir: &std::path::Path) -> Result<PathBuf, ApiError> {
    let dir = data_dir.join("assistant").join("workspace");
    std::path::absolute(&dir)
        .map_err(|err| ApiError::internal(format!("resolve assistant workspace: {err}")))
}

/// Whether this router shares the `llm` module's tables. Older tests mount
/// only the assistant module and keep the legacy DSH-only behavior.
async fn has_llm_tables(state: &AssistantState) -> Result<bool, ApiError> {
    llm_store::tables_exist(&state.ctx.db).await
}

async fn resolve_engine_for_state(state: &AssistantState) -> Result<EngineStatus, ApiError> {
    let settings = store::load_settings(&state.ctx.db).await?;
    let dsh_home = resolve_dsh_home(&state.supervisor.options);
    let dsh_available = has_usable_dsh(
        &state.supervisor.options,
        settings.dsh_path.as_deref(),
        &dsh_home,
    );
    engine_status(&state.ctx.db, dsh_available).await
}

/// The usable BYOK providers in the shape the assistant status reports.
fn byok_providers(records: &[llm_store::ProviderRecord]) -> Vec<ProviderCatalogEntry> {
    records
        .iter()
        .filter(|record| record.is_usable())
        .map(|record| {
            let mut models = record.models.clone();
            if let Some(preferred) = record.preferred_model() {
                if !models.iter().any(|model| model == preferred) {
                    models.insert(0, preferred.to_string());
                }
            }
            if models.is_empty() {
                models.push(record.default_model.clone());
            }
            ProviderCatalogEntry {
                id: record.id.clone(),
                display_name: record.display_name.clone(),
                models,
            }
        })
        .collect()
}

/// The BYOK provider and model one assistant turn should use: the saved default
/// when it is still usable, else the first usable provider, else nothing.
async fn byok_route(state: &AssistantState) -> Result<Option<(String, String)>, ApiError> {
    let settings = llm_store::load_settings(&state.ctx.db).await?;
    let records = llm_store::list_providers(&state.ctx.db).await?;
    let usable: Vec<&llm_store::ProviderRecord> =
        records.iter().filter(|record| record.is_usable()).collect();
    let Some(first) = usable.first() else {
        return Ok(None);
    };
    let wanted = settings.default_provider_id.as_deref();
    let chosen = usable
        .iter()
        .find(|record| Some(record.id.as_str()) == wanted)
        .copied()
        .unwrap_or(*first);
    let default_model = if Some(chosen.id.as_str()) == wanted {
        settings
            .default_model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(str::to_string)
    } else {
        None
    };
    let model = default_model
        .or_else(|| chosen.preferred_model().map(str::to_string))
        .unwrap_or_default();
    Ok(Some((chosen.id.clone(), model)))
}

async fn build_legacy_status_response(
    state: &AssistantState,
    settings: AssistantSettings,
) -> Result<StatusResponse, ApiError> {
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
            Some(DSH_MISSING_MESSAGE.to_string()),
        )
    };
    Ok(StatusResponse {
        availability,
        reason,
        engine: None,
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

async fn build_status_response(state: &AssistantState) -> Result<StatusResponse, ApiError> {
    let settings = store::load_settings(&state.ctx.db).await?;
    if !has_llm_tables(state).await? {
        return build_legacy_status_response(state, settings).await;
    }
    let engine = resolve_engine_for_state(state).await?;
    let runtime_active = state.supervisor.is_runtime_active().await;
    if engine.engine == ActiveEngine::Dsh {
        let mut response = build_legacy_status_response(state, settings).await?;
        response.engine = Some(ActiveEngine::Dsh);
        if !engine.is_ready() {
            response.availability = AssistantAvailability::DshMissing;
            response.reason = Some(DSH_MISSING_MESSAGE.to_string());
        }
        return Ok(response);
    }

    let records = llm_store::list_providers(&state.ctx.db).await?;
    let providers = byok_providers(&records);
    let route = byok_route(state).await?;
    let (availability, reason) = if route.is_some() {
        (AssistantAvailability::Ready, None)
    } else {
        (
            AssistantAvailability::Unconfigured,
            Some(UNCONFIGURED_MESSAGE.to_string()),
        )
    };
    let dsh_home = resolve_dsh_home(&state.supervisor.options);
    let dsh_bin = discover_dsh_binary(settings.dsh_path.as_deref(), &state.supervisor.options);
    let workspace = workspace_dir(&state.ctx.data_dir)?;
    let _ = std::fs::create_dir_all(&workspace);
    let (provider, model) = route.unwrap_or_default();
    Ok(StatusResponse {
        availability,
        reason,
        engine: Some(ActiveEngine::Byok),
        dsh_path: dsh_bin.map(|path| path.to_string_lossy().to_string()),
        dsh_home: dsh_home.to_string_lossy().to_string(),
        workspace_dir: workspace.to_string_lossy().to_string(),
        provider,
        model,
        providers,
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
    let provider_changed = body.provider.is_some();
    let model_changed = body.model.is_some();
    if body.dsh_path.is_some() {
        settings.dsh_path = clean_opt(body.dsh_path);
    }
    if provider_changed {
        settings.provider = clean_opt(body.provider);
    }
    if model_changed {
        settings.model = clean_opt(body.model);
    }
    store::save_settings(&state.ctx.db, &settings).await?;
    // In BYOK mode the assistant's model dropdown edits the shared default
    // provider/model, without disturbing the report-specific settings.
    if has_llm_tables(&state).await?
        && resolve_engine_for_state(&state).await?.engine == ActiveEngine::Byok
    {
        let mut llm = llm_store::load_settings(&state.ctx.db).await?;
        if provider_changed {
            llm.default_provider_id = settings.provider.clone();
            if !model_changed && settings.provider.is_none() {
                llm.default_model = None;
            }
        }
        if model_changed {
            llm.default_model = settings.model.clone();
        }
        llm_store::save_settings(&state.ctx.db, llm).await?;
    }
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
    let title = clean_opt(body.title)
        .map(|t| truncate_chars(&t, 60))
        .unwrap_or_else(|| DEFAULT_SESSION_TITLE.to_string());
    if has_llm_tables(&state).await?
        && resolve_engine_for_state(&state).await?.engine == ActiveEngine::Byok
    {
        let workspace = workspace_dir(&state.ctx.data_dir)?;
        std::fs::create_dir_all(&workspace)
            .map_err(|err| ApiError::internal(format!("create assistant workspace: {err}")))?;
        let (provider, model) = byok_route(&state).await?.unwrap_or_default();
        let session = store::create_session(
            &state.ctx.db,
            scope,
            title,
            provider,
            model,
            workspace.to_string_lossy().to_string(),
        )
        .await?;
        return Ok((StatusCode::CREATED, Json(SessionResponse { session })));
    }
    let cfg = resolve_runtime_config(
        &state.ctx.data_dir,
        &state.supervisor.options,
        settings.dsh_path.as_deref(),
        settings.provider.as_deref(),
        settings.model.as_deref(),
    )
    .map_err(|err| ApiError::internal(err.to_string()))?;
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

/// The Global Copilot uses the account-wide `__workplace__` scope; every
/// other Assistant session is a single chat scoped to its Work Circle.
fn is_workplace_scope(scope: &AppScope) -> bool {
    scope.thread_id == "__workplace__"
}

/// Reads and formats the prompt context for one Assistant turn. For a single
/// chat this is its saved SoulContext (if the chat is in the Work Circle); for
/// Global Copilot it is the size-bounded Workplace knowledge block.
async fn build_turn_knowledge(
    state: &AssistantState,
    scope: &AppScope,
    text: &str,
) -> Result<Option<String>, ApiError> {
    if is_workplace_scope(scope) {
        return crate::apps::assistant::workplace_context::build_workplace_knowledge(
            &state.ctx.db,
            &scope.server_id,
            &scope.account_id,
            text,
        )
        .await;
    }
    let server_id = scope.server_id.clone();
    let account_id = scope.account_id.clone();
    let thread_id = scope.thread_id.clone();
    state
        .ctx
        .db
        .run(move |conn| {
            let bundle = crate::core::soul::load_thread_soul_bundle(
                conn,
                &server_id,
                &account_id,
                &thread_id,
            )?;
            Ok(crate::core::soul::format_thread_soul_prompt(&bundle))
        })
        .await
}

fn prepend_knowledge(knowledge: &str, prompt: String) -> String {
    format!("{knowledge}\n\n{prompt}")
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

/// Starts one BYOK streaming turn: records the user message, spawns the
/// model call into the timeline and returns 202 so the panel can poll events.
async fn send_byok_message(
    state: &AssistantState,
    existing: AssistantSession,
    text: String,
    context: Vec<ChatContextMessage>,
    quoted: Option<QuotedChatMessage>,
    knowledge: Option<String>,
) -> Result<(StatusCode, Json<SendMessageResponse>), ApiError> {
    let Some((provider_id, model)) = byok_route(state).await? else {
        return Err(ApiError::unavailable(UNCONFIGURED_MESSAGE));
    };
    if model.trim().is_empty() {
        return Err(ApiError::unavailable(
            "The selected BYOK provider has no model configured.",
        ));
    }
    let new_title = if existing.turn_count == 0 && existing.title == DEFAULT_SESSION_TITLE {
        Some(truncate_chars(&text, 36))
    } else {
        None
    };
    let event_payload = json!({
        "text": text,
        "quotedMessage": quoted.as_ref().map(|q| json!({
            "messageId": q.message_id,
            "senderName": q.sender_name,
            "text": truncate_chars(&q.text, 500),
        })),
        "contextCount": context.len(),
    });
    let mut prompt_text = format_prompt_for_dsh(&text, quoted.as_ref(), &context);
    if let Some(knowledge) = knowledge.as_deref() {
        prompt_text = prepend_knowledge(knowledge, prompt_text);
    }
    let session = store::mark_turn_started(
        &state.ctx.db,
        existing.id.clone(),
        new_title,
        provider_id.clone(),
        model.clone(),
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

    let request = CompletionRequest {
        purpose: LlmPurpose::Assistant,
        messages: vec![
            LlmMessage {
                role: LlmRole::System,
                content: BYOK_SYSTEM_PROMPT.to_string(),
            },
            LlmMessage {
                role: LlmRole::User,
                content: prompt_text,
            },
        ],
        temperature: Some(0.7),
        max_tokens: Some(4096),
        provider_override: Some(provider_id.clone()),
        model_override: Some(model.clone()),
    };
    let receiver = match state.ctx.llm.stream(request).await {
        Ok(receiver) => receiver,
        Err(error) => {
            let message = error_message(&error);
            let _ = store::set_session_status(
                &state.ctx.db,
                existing.id.clone(),
                SessionStatus::Idle,
                Some(message.clone()),
            )
            .await;
            let _ = store::append_event(
                &state.ctx.db,
                existing.id.clone(),
                AssistantEventKind::TurnError,
                json!({ "message": message }),
            )
            .await;
            state.supervisor.notify(&existing.id).await;
            return Err(error);
        }
    };

    let session_id = existing.id.clone();
    let db = state.ctx.db.clone();
    let supervisor = state.supervisor.clone();
    let active_turns = state.active_turns.clone();
    let running_id = session_id.clone();
    let handle = tokio::spawn(async move {
        let outcome = consume_byok_stream(&db, &supervisor, &running_id, &model, receiver).await;
        if let Err(message) = outcome {
            let _ = store::set_session_status(
                &db,
                running_id.clone(),
                SessionStatus::Idle,
                Some(message.clone()),
            )
            .await;
            let _ = store::append_event(
                &db,
                running_id.clone(),
                AssistantEventKind::TurnError,
                json!({ "message": message }),
            )
            .await;
        } else {
            let _ =
                store::set_session_status(&db, running_id.clone(), SessionStatus::Idle, None).await;
        }
        supervisor.notify(&running_id).await;
        active_turns.lock().await.remove(&running_id);
    });
    state
        .active_turns
        .lock()
        .await
        .insert(session_id, handle.abort_handle());

    Ok((
        StatusCode::ACCEPTED,
        Json(SendMessageResponse { session, event }),
    ))
}

/// Drains one BYOK stream into a single assistant timeline message. An error
/// chunk, or a stream that ends without `done`, becomes an error string.
async fn consume_byok_stream(
    db: &crate::core::db::DbPool,
    supervisor: &DshSupervisor,
    session_id: &str,
    model: &str,
    mut receiver: tokio::sync::mpsc::UnboundedReceiver<LlmStreamChunk>,
) -> Result<(), String> {
    let mut text = String::new();
    let mut finished = false;
    while let Some(chunk) = receiver.recv().await {
        if let Some(delta) = chunk.delta {
            text.push_str(&delta);
        }
        if let Some(error) = chunk.error {
            return Err(error);
        }
        if chunk.done {
            finished = true;
            break;
        }
    }
    if !finished {
        return Err("The model stream ended before the response completed.".to_string());
    }
    if text.trim().is_empty() {
        return Err("The model returned an empty response.".to_string());
    }
    store::append_event(
        db,
        session_id.to_string(),
        AssistantEventKind::AssistantMessage,
        json!({ "text": text, "model": model }),
    )
    .await
    .map_err(|err| error_message(&err))?;
    supervisor.notify(session_id).await;
    Ok(())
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
    // Resolve the scoped SoulContext (or Global Copilot Workplace knowledge)
    // before either engine path builds its prompt. The Work Circle whitelist
    // and Workplace tables are the only sources; raw chats are never read here.
    let knowledge = build_turn_knowledge(&state, &scope, &text).await?;

    let existing = store::get_session_scoped(&state.ctx.db, id.clone(), scope).await?;

    if existing.status == SessionStatus::Running {
        return Err(ApiError::conflict(
            "assistant session is already processing a message",
        ));
    }

    if has_llm_tables(&state).await?
        && resolve_engine_for_state(&state).await?.engine == ActiveEngine::Byok
    {
        return send_byok_message(
            &state,
            existing,
            text,
            context,
            body.quoted_message,
            knowledge,
        )
        .await;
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
    let mut prompt_text = format_prompt_for_dsh(&text, body.quoted_message.as_ref(), &context);
    if let Some(knowledge) = knowledge.as_deref() {
        prompt_text = prepend_knowledge(knowledge, prompt_text);
    }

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
    let byok_turn = state.active_turns.lock().await.remove(&id);
    if let Some(handle) = byok_turn {
        handle.abort();
        store::set_session_status(&state.ctx.db, id.clone(), SessionStatus::Idle, None).await?;
        store::append_event(
            &state.ctx.db,
            id.clone(),
            AssistantEventKind::Status,
            json!({ "status": "idle", "stopped": true }),
        )
        .await?;
        state.supervisor.notify(&id).await;
    } else {
        state.supervisor.stop_session(&id).await?;
    }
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
