//! The one-off DSH turn that writes a report.
//!
//! A report is a single unattended turn in a DSH session that no assistant
//! session tracks: the supervisor forwards its events here through a tap and
//! refuses any approval or question it raises.

use super::ReportState;
use crate::{
    apps::assistant::{
        config::{resolve_runtime_config_async, ResolvedRuntimeConfig},
        protocol::{read_turn_progress, TurnProgress},
        store as assistant_store,
    },
    core::error::ApiError,
};
use serde_json::Value;
use std::time::Duration;
use tokio::sync::mpsc;
use uuid::Uuid;

/// How long the model may take to write one report.
const GENERATION_TIMEOUT: Duration = Duration::from_secs(180);

/// Run `prompt` as a one-off DSH turn and return the Markdown it answered
/// with. The turn uses the assistant's configured binary, provider and model.
pub(super) async fn generate_report(
    state: &ReportState,
    prompt: String,
) -> Result<String, ApiError> {
    let settings = assistant_store::load_settings(&state.ctx.db).await?;
    let cfg = resolve_runtime_config_async(
        state.ctx.data_dir.clone(),
        state.supervisor.options.clone(),
        settings.dsh_path.clone(),
        settings.provider.clone(),
        settings.model.clone(),
    )
    .await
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
        match read_turn_progress(&event) {
            TurnProgress::Message(value) => {
                if !value.is_empty() {
                    text = value;
                }
            }
            TurnProgress::Finished { failure } => {
                if let Some(failure) = failure {
                    return Err(ApiError::unavailable(
                        failure
                            .summary
                            .unwrap_or_else(|| "the report turn failed".to_string()),
                    ));
                }
                break;
            }
            TurnProgress::Other => {}
        }
    }

    let content = text.trim();
    if content.is_empty() {
        return Err(ApiError::unavailable("the model returned an empty report"));
    }
    Ok(content.to_string())
}
