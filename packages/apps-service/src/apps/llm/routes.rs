//! The HTTP routes of the `llm` app: provider CRUD, connection tests and the
//! engine settings. Nothing here answers with a plaintext API key.

use super::LlmState;
use crate::{
    apps::assistant::{
        config::{discover_dsh_binary, has_usable_dsh, resolve_dsh_home, AssistantRuntimeOptions},
        store as assistant_store,
    },
    core::{
        app::AppContext,
        db::DbPool,
        error::ApiError,
        llm::{
            anthropic,
            catalog::{self, ProviderKind},
            driver::{self, LlmError, ProviderTarget},
            openai_compat,
            service::{resolve_engine, EngineInputs, EngineStatus},
            store::{
                self, LlmSettings, NewProvider, ProviderPatch, ProviderRecord, ProviderView,
                SettingsView,
            },
            ActiveEngine, CompletionRequest, LlmMessage, LlmPurpose, LlmRole,
        },
    },
};
use axum::{
    extract::{Path, State},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Instant;

/// `GET /catalog`: the built-in provider presets the settings screen offers.
pub async fn catalog() -> Json<Value> {
    Json(json!({ "presets": catalog::PRESETS }))
}

/// `GET /providers`: every configured provider, without any secret.
pub async fn list_providers(State(state): State<LlmState>) -> Result<Json<Value>, ApiError> {
    let providers = store::list_providers(&state.ctx.db).await?;
    let views: Vec<ProviderView> = providers.iter().map(ProviderView::from).collect();
    Ok(Json(json!({ "providers": views })))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProviderRequest {
    #[serde(default)]
    preset_id: Option<String>,
    #[serde(default)]
    kind: Option<ProviderKind>,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    default_model: Option<String>,
    #[serde(default)]
    models: Option<Value>,
    #[serde(default)]
    enabled: Option<bool>,
}

/// `POST /providers`: store one provider, encrypting its API key.
pub async fn create_provider(
    State(state): State<LlmState>,
    Json(body): Json<CreateProviderRequest>,
) -> Result<Json<Value>, ApiError> {
    let preset = body.preset_id.as_deref().and_then(catalog::preset);
    let kind = body.kind.or_else(|| preset.map(|entry| entry.kind));
    let kind = kind.unwrap_or(ProviderKind::OpenaiCompat);
    let base_url = body
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_string)
        .or_else(|| preset.map(|entry| entry.base_url.to_string()))
        .unwrap_or_default();
    let models = match body.models {
        Some(value) => store::parse_models(Some(&value)),
        None => preset
            .map(|entry| entry.models.iter().map(|model| model.to_string()).collect())
            .unwrap_or_default(),
    };
    if base_url.is_empty() {
        return Err(ApiError::bad_request("baseUrl is required"));
    }
    let api_key = body.api_key.as_deref().map(str::trim).unwrap_or_default();
    if kind.requires_api_key() && api_key.is_empty() {
        return Err(ApiError::bad_request(
            "apiKey is required for this provider kind",
        ));
    }
    let display_name = body
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or_else(|| preset.map(|entry| entry.display_name.to_string()))
        .unwrap_or_else(|| "Custom provider".to_string());
    let record = store::create_provider(
        &state.ctx.db,
        &state.ctx.cipher,
        NewProvider {
            preset_id: body.preset_id.clone(),
            kind: Some(kind),
            display_name: Some(display_name),
            base_url: Some(base_url),
            api_key: (!api_key.is_empty()).then(|| api_key.to_string()),
            default_model: body.default_model.clone(),
            models: Some(models),
            enabled: body.enabled,
        },
    )
    .await?;
    Ok(Json(json!({ "provider": ProviderView::from(&record) })))
}

/// `PATCH /providers/{id}`: change one provider; an empty `apiKey` removes it.
pub async fn update_provider(
    State(state): State<LlmState>,
    Path(id): Path<String>,
    Json(patch): Json<ProviderPatch>,
) -> Result<Json<Value>, ApiError> {
    let updated = store::update_provider(&state.ctx.db, &state.ctx.cipher, id, patch).await?;
    let Some(record) = updated else {
        return Err(ApiError::not_found("provider not found"));
    };
    Ok(Json(json!({ "provider": ProviderView::from(&record) })))
}

/// `DELETE /providers/{id}`: forget one provider and the settings naming it.
pub async fn delete_provider(
    State(state): State<LlmState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if !store::delete_provider(&state.ctx.db, id).await? {
        return Err(ApiError::not_found("provider not found"));
    }
    Ok(Json(json!({ "ok": true })))
}

/// One connection test result. A failed test is still HTTP 200: the UI shows
/// the reason instead of treating it as a transport error.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    latency_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

impl TestResult {
    fn success(latency_ms: u64, model: String) -> Self {
        Self {
            ok: true,
            latency_ms: Some(latency_ms),
            model: Some(model),
            error_code: None,
            message: None,
        }
    }

    fn failure(error: &LlmError) -> Self {
        Self {
            ok: false,
            latency_ms: None,
            model: None,
            error_code: Some(error.code.as_str()),
            message: Some(error.message.clone()),
        }
    }
}

fn probe_request() -> CompletionRequest {
    CompletionRequest {
        purpose: LlmPurpose::Test,
        messages: vec![LlmMessage {
            role: LlmRole::User,
            content: "Reply with the single word: ok".to_string(),
        }],
        temperature: Some(0.0),
        max_tokens: Some(16),
        provider_override: None,
        model_override: None,
    }
}

/// Sends one tiny completion to `target` and reports how it went.
async fn run_probe(target: &ProviderTarget) -> TestResult {
    let started = Instant::now();
    let request = probe_request();
    let outcome = match target.kind {
        ProviderKind::Anthropic => anthropic::complete(target, &request).await,
        _ => openai_compat::complete(target, &request).await,
    };
    match outcome {
        Ok(response) => TestResult::success(started.elapsed().as_millis() as u64, response.model),
        Err(error) => TestResult::failure(&error),
    }
}

/// `POST /providers/{id}/test`: test one stored provider with its own key.
pub async fn test_provider(
    State(state): State<LlmState>,
    Path(id): Path<String>,
) -> Result<Json<TestResult>, ApiError> {
    let Some(record) = store::get_provider(&state.ctx.db, id).await? else {
        return Err(ApiError::not_found("provider not found"));
    };
    let target = match stored_target(&record, &state.ctx) {
        Ok(target) => target,
        Err(error) => return Ok(Json(TestResult::failure(&error))),
    };
    Ok(Json(run_probe(&target).await))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestUnsavedRequest {
    kind: ProviderKind,
    base_url: String,
    #[serde(default)]
    api_key: Option<String>,
    model: String,
}

/// `POST /test`: test a configuration the user has not saved yet.
pub async fn test_unsaved(
    Json(body): Json<TestUnsavedRequest>,
) -> Result<Json<TestResult>, ApiError> {
    let base_url = body.base_url.trim();
    let model = body.model.trim();
    if base_url.is_empty() || model.is_empty() {
        return Err(ApiError::bad_request("baseUrl and model are required"));
    }
    let key = body.api_key.as_deref().map(str::trim).unwrap_or_default();
    if body.kind.requires_api_key() && key.is_empty() {
        return Ok(Json(TestResult::failure(&LlmError::unconfigured(
            "An API key is required for this provider kind.",
        ))));
    }
    let target = ProviderTarget {
        provider_id: "unsaved".to_string(),
        kind: body.kind,
        base_url: base_url.to_string(),
        api_key: (!key.is_empty()).then(|| key.to_string()),
        model: model.to_string(),
    };
    Ok(Json(run_probe(&target).await))
}

/// The target of a stored provider, with its key decrypted.
fn stored_target(record: &ProviderRecord, ctx: &AppContext) -> Result<ProviderTarget, LlmError> {
    let model = record
        .preferred_model()
        .ok_or_else(|| LlmError::unconfigured("The provider has no model configured.".to_string()))?
        .to_string();
    let api_key = record.api_key(&ctx.cipher).map_err(|_| {
        LlmError::new(
            driver::LlmErrorCode::Unconfigured,
            "The stored API key could not be decrypted; unlock the system keyring and restart.",
        )
    })?;
    if record.kind.requires_api_key() && api_key.is_none() {
        return Err(LlmError::unconfigured(
            "The provider has no API key.".to_string(),
        ));
    }
    Ok(ProviderTarget {
        provider_id: record.id.clone(),
        kind: record.kind,
        base_url: record.base_url.clone(),
        api_key,
        model,
    })
}

/// The `dsh` detection the Advanced section shows.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DshStatus {
    detected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    dsh_path: Option<String>,
}

/// Looks for a usable local `dsh` binary. Discovery is the same one the
/// assistant runtime uses, so the Advanced toggle never claims DSH is there
/// when a turn could not start.
pub async fn detect_dsh(db: &DbPool, options: &AssistantRuntimeOptions) -> DshStatus {
    let saved_path = saved_dsh_path(db).await;
    let dsh_home = resolve_dsh_home(options);
    let binary = discover_dsh_binary(saved_path.as_deref(), options);
    let detected = has_usable_dsh(options, saved_path.as_deref(), &dsh_home);
    DshStatus {
        detected,
        dsh_path: binary.map(|path| path.to_string_lossy().to_string()),
    }
}

/// The DSH path saved by the assistant, when the assistant tables exist. The
/// `llm` module can be mounted on its own, so a missing table means unset.
async fn saved_dsh_path(db: &DbPool) -> Option<String> {
    assistant_store::load_settings(db)
        .await
        .ok()
        .and_then(|settings| settings.dsh_path)
}

/// The settings answer: the stored values plus the engine the service would
/// actually use, so a client never has to repeat the resolution rules.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsResponse {
    #[serde(flatten)]
    settings: SettingsView,
    dsh: DshStatus,
}

/// Builds the settings answer from the stored rows and the DSH detection.
pub fn settings_response(
    settings: &LlmSettings,
    providers: &[ProviderRecord],
    dsh: &DshStatus,
) -> SettingsResponse {
    let status: EngineStatus = resolve_engine(EngineInputs {
        active_engine: settings.active_engine,
        has_enabled_provider: providers.iter().any(ProviderRecord::is_usable),
        dsh_available: dsh.detected,
    });
    SettingsResponse {
        settings: SettingsView {
            active_engine: settings.active_engine,
            effective_engine: status.engine,
            availability: status.availability,
            default_provider_id: settings.default_provider_id.clone(),
            default_model: settings.default_model.clone(),
            report_provider_id: settings.report_provider_id.clone(),
            report_model: settings.report_model.clone(),
        },
        dsh: DshStatus {
            detected: dsh.detected,
            dsh_path: dsh.dsh_path.clone(),
        },
    }
}

/// `GET /settings`: the stored engine settings plus the effective engine.
pub async fn get_settings(
    State(state): State<LlmState>,
) -> Result<Json<SettingsResponse>, ApiError> {
    let settings = store::load_settings(&state.ctx.db).await?;
    let providers = store::list_providers(&state.ctx.db).await?;
    let dsh = detect_dsh(&state.ctx.db, &state.dsh).await;
    Ok(Json(settings_response(&settings, &providers, &dsh)))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSettingsRequest {
    #[serde(default)]
    active_engine: Option<ActiveEngine>,
    #[serde(default)]
    default_provider_id: Option<Option<String>>,
    #[serde(default)]
    default_model: Option<Option<String>>,
    #[serde(default)]
    report_provider_id: Option<Option<String>>,
    #[serde(default)]
    report_model: Option<Option<String>>,
}

/// A trimmed, non-empty string, or `None` for a blank one.
fn non_blank(value: Option<String>) -> Option<String> {
    value
        .map(|raw| raw.trim().to_string())
        .filter(|raw| !raw.is_empty())
}

/// Applies one settings patch. A field left out keeps its stored value; an
/// explicit `null` clears it. Only the engine and the provider references are
/// validated: a model id is free text the provider itself has the last word on.
fn apply_patch(
    current: LlmSettings,
    patch: UpdateSettingsRequest,
    providers: &[ProviderRecord],
) -> Result<LlmSettings, ApiError> {
    let mut next = current;
    if let Some(engine) = patch.active_engine {
        next.active_engine = Some(engine);
    }
    let known = |id: &str| providers.iter().any(|record| record.id == id);
    let provider_id = |value: Option<Option<String>>| -> Result<Option<String>, ApiError> {
        let Some(value) = value else {
            return Ok(None);
        };
        let id = non_blank(value);
        match id {
            Some(id) if !known(&id) => {
                Err(ApiError::bad_request(format!("unknown provider id: {id}")))
            }
            other => Ok(other),
        }
    };
    if patch.default_provider_id.is_some() {
        next.default_provider_id = provider_id(patch.default_provider_id)?;
    }
    if patch.report_provider_id.is_some() {
        next.report_provider_id = provider_id(patch.report_provider_id)?;
    }
    if patch.default_model.is_some() {
        next.default_model = non_blank(patch.default_model.flatten());
    }
    if patch.report_model.is_some() {
        next.report_model = non_blank(patch.report_model.flatten());
    }
    Ok(next)
}

/// `PATCH /settings`: change the engine and the default models.
pub async fn update_settings(
    State(state): State<LlmState>,
    Json(patch): Json<UpdateSettingsRequest>,
) -> Result<Json<SettingsResponse>, ApiError> {
    let current = store::load_settings(&state.ctx.db).await?;
    let providers = store::list_providers(&state.ctx.db).await?;
    let next = apply_patch(current, patch, &providers)?;
    store::save_settings(&state.ctx.db, next.clone()).await?;
    let dsh = detect_dsh(&state.ctx.db, &state.dsh).await;
    Ok(Json(settings_response(&next, &providers, &dsh)))
}
