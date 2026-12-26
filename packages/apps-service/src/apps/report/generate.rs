//! Report generation through the active LLM engine.
//!
//! In BYOK mode a report is one non-streaming [`LlmService::complete`] call. In
//! DSH mode it stays a single unattended DSH turn that no assistant session
//! tracks: the supervisor forwards its events here through a tap and refuses
//! any approval or question it raises.

use super::ReportState;
use crate::{
    apps::assistant::{
        config::{has_usable_dsh, resolve_dsh_home, resolve_runtime_config, ResolvedRuntimeConfig},
        store as assistant_store,
    },
    core::{
        error::ApiError,
        llm::{
            service::{engine_status, UNCONFIGURED_MESSAGE},
            store as llm_store, ActiveEngine, CompletionRequest, LlmMessage, LlmPurpose, LlmRole,
        },
    },
};
use serde_json::Value;
use std::time::Duration;
use tokio::sync::mpsc;
use uuid::Uuid;

/// How long the model may take to write one report.
const GENERATION_TIMEOUT: Duration = Duration::from_secs(180);
const REPORT_SYSTEM_PROMPT: &str =
    "You are a precise WeChat daily-report assistant. Follow the requested Markdown structure exactly and answer only with the report.";

/// Run `prompt` on the effective engine for a daily report: BYOK calls the
/// configured provider, while DSH runs one-off supervisor turn.
pub(super) async fn generate_report(
    state: &ReportState,
    prompt: String,
) -> Result<String, ApiError> {
    complete(state, LlmPurpose::Report, REPORT_SYSTEM_PROMPT, prompt).await
}

/// Run one non-streaming completion on the effective engine: BYOK calls the
/// configured provider through [`LlmService::complete`], while DSH runs a
/// one-off supervisor turn. Routers without the `llm` module keep the legacy
/// DSH-only behavior of older tests. `purpose` and `system_prompt` only shape
/// the BYOK call; the DSH turn runs `user_prompt` alone.
pub(super) async fn complete(
    state: &ReportState,
    purpose: LlmPurpose,
    system_prompt: &str,
    user_prompt: String,
) -> Result<String, ApiError> {
    let has_llm = llm_store::tables_exist(&state.ctx.db).await?;
    if !has_llm {
        return run_dsh(state, user_prompt).await;
    }
    let assistant_settings = assistant_store::load_settings(&state.ctx.db).await?;
    let dsh_home = resolve_dsh_home(&state.supervisor.options);
    let dsh_available = has_usable_dsh(
        &state.supervisor.options,
        assistant_settings.dsh_path.as_deref(),
        &dsh_home,
    );
    let status = engine_status(&state.ctx.db, dsh_available).await?;
    match status.engine {
        ActiveEngine::Dsh => run_dsh(state, user_prompt).await,
        ActiveEngine::Byok => {
            if status.availability != "ready" {
                return Err(ApiError::unavailable(UNCONFIGURED_MESSAGE));
            }
            complete_with_byok(state, purpose, system_prompt, user_prompt).await
        }
    }
}

/// One BYOK completion. `LiveLlmService` applies the provider and model the
/// request's `purpose` names.
async fn complete_with_byok(
    state: &ReportState,
    purpose: LlmPurpose,
    system_prompt: &str,
    user_prompt: String,
) -> Result<String, ApiError> {
    let request = CompletionRequest {
        purpose,
        messages: vec![
            LlmMessage {
                role: LlmRole::System,
                content: system_prompt.to_string(),
            },
            LlmMessage {
                role: LlmRole::User,
                content: user_prompt,
            },
        ],
        temperature: Some(0.3),
        max_tokens: Some(4096),
        provider_override: None,
        model_override: None,
    };
    let response = state.ctx.llm.complete(request).await?;
    let content = response.text.trim();
    if content.is_empty() {
        return Err(ApiError::unavailable(
            "the model returned an empty response",
        ));
    }
    Ok(content.to_string())
}

/// Runs `prompt` as a one-off DSH turn and returns the Markdown it answered with.
pub(super) async fn run_dsh(state: &ReportState, prompt: String) -> Result<String, ApiError> {
    let settings = assistant_store::load_settings(&state.ctx.db).await?;
    let cfg = resolve_runtime_config(
        &state.ctx.data_dir,
        &state.supervisor.options,
        settings.dsh_path.as_deref(),
        settings.provider.as_deref(),
        settings.model.as_deref(),
    )
    .map_err(|err| ApiError::unavailable(err.to_string()))?;

    let dsh_session_id = format!("aw-report-{}", Uuid::new_v4());
    let mut events = state.supervisor.tap_session_events(&dsh_session_id).await;
    let outcome = run_turn(state, &cfg, &dsh_session_id, prompt, &mut events).await;
    state
        .supervisor
        .forget_untracked_turn(&dsh_session_id)
        .await;
    outcome
}

async fn run_turn(
    state: &ReportState,
    cfg: &ResolvedRuntimeConfig,
    dsh_session_id: &str,
    prompt: String,
    events: &mut mpsc::UnboundedReceiver<Value>,
) -> Result<String, ApiError> {
    state
        .supervisor
        .submit_untracked_prompt(cfg, dsh_session_id.to_string(), prompt)
        .await?;

    let deadline = tokio::time::Instant::now() + GENERATION_TIMEOUT;
    let mut text = String::new();
    loop {
        let event = match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Some(event)) => event,
            Ok(None) => {
                return Err(ApiError::unavailable(
                    "the report session ended before the turn finished",
                ));
            }
            Err(_) => return Err(ApiError::unavailable("report generation timed out")),
        };
        match event.get("type").and_then(Value::as_str) {
            Some("assistant/message") => {
                let value = assistant_text(event.get("data"));
                if !value.is_empty() {
                    text = value;
                }
            }
            Some("turn/end") => {
                if let Some(failure) = turn_failure(event.get("data")) {
                    return Err(ApiError::unavailable(failure));
                }
                break;
            }
            _ => {}
        }
    }

    let content = text.trim();
    if content.is_empty() {
        return Err(ApiError::unavailable("the model returned an empty report"));
    }
    Ok(content.to_string())
}

/// The text of an assistant message: its `text` blocks joined by newlines.
fn assistant_text(data: Option<&Value>) -> String {
    let Some(content) = data
        .and_then(|data| data.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_array)
    else {
        return String::new();
    };
    let blocks: Vec<&str> = content
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .filter(|text| !text.trim().is_empty())
        .collect();
    blocks.join("\n").trim().to_string()
}

/// The error a `turn/end` event reports, if the turn ended in one.
fn turn_failure(data: Option<&Value>) -> Option<String> {
    let reason = data?.get("reason")?;
    if reason.get("kind").and_then(Value::as_str) != Some("error") {
        return None;
    }
    let message = reason
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .filter(|message| !message.is_empty())
        .unwrap_or("the report turn failed");
    Some(message.to_string())
}
