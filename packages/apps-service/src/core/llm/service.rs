//! The live [`LlmService`]: it resolves which provider and model one request
//! uses, decrypts that provider's key and hands the call to its driver.

use super::driver::{LlmError, LlmErrorCode, ProviderTarget};
use super::store::{self, LlmSettings, ProviderRecord};
use crate::core::{
    crypto::MasterCipher,
    db::DbPool,
    error::ApiError,
    llm::{
        anthropic, openai_compat, ActiveEngine, BoxFuture, CompletionRequest, CompletionResponse,
        LlmPurpose, LlmService, LlmStreamChunk,
    },
};
use std::sync::Arc;
use tokio::sync::mpsc;

/// The message every app shows when BYOK is the engine but nothing is set up.
pub const UNCONFIGURED_MESSAGE: &str =
    "No AI model is configured. Add a provider in Settings → AI Models.";

/// Which engine a request would run on, and whether it can run at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineStatus {
    pub engine: ActiveEngine,
    /// `"ready"`, or `"unconfigured"` when BYOK is active without a usable provider.
    pub availability: &'static str,
}

impl EngineStatus {
    pub fn is_ready(self) -> bool {
        self.availability == "ready"
    }
}

/// The inputs of [`resolve_engine`]: what the user chose, whether a BYOK
/// provider is usable and whether a local `dsh` a turn could start with exists.
#[derive(Clone, Copy, Debug)]
pub struct EngineInputs {
    pub active_engine: Option<ActiveEngine>,
    pub has_enabled_provider: bool,
    pub dsh_available: bool,
}

/// Resolves the engine, in the order the product requires:
/// 1. an explicit `byok` or `dsh` choice wins;
/// 2. with no choice, any usable BYOK provider wins;
/// 3. otherwise a local `dsh` keeps existing users working;
/// 4. otherwise BYOK is the default, reported as unconfigured.
pub fn resolve_engine(inputs: EngineInputs) -> EngineStatus {
    let engine = match inputs.active_engine {
        Some(explicit) => explicit,
        None if inputs.has_enabled_provider => ActiveEngine::Byok,
        None if inputs.dsh_available => ActiveEngine::Dsh,
        None => ActiveEngine::Byok,
    };
    let availability = match engine {
        ActiveEngine::Byok if !inputs.has_enabled_provider => "unconfigured",
        ActiveEngine::Byok => "ready",
        ActiveEngine::Dsh if !inputs.dsh_available => "unconfigured",
        ActiveEngine::Dsh => "ready",
    };
    EngineStatus {
        engine,
        availability,
    }
}

/// The engine a request would run on, read from the database. `dsh_available`
/// comes from the caller because only the DSH runtime knows which binary and
/// saved path it may use.
pub async fn engine_status(db: &DbPool, dsh_available: bool) -> Result<EngineStatus, ApiError> {
    let settings = store::load_settings(db).await?;
    let providers = store::list_providers(db).await?;
    Ok(resolve_engine(EngineInputs {
        active_engine: settings.active_engine,
        has_enabled_provider: providers.iter().any(ProviderRecord::is_usable),
        dsh_available,
    }))
}

/// One resolved call: the provider record plus the model and key to use.
struct Resolved {
    record: ProviderRecord,
    model: String,
}

/// The [`LlmService`] every app shares, backed by the `llm_providers` table.
/// It serves BYOK calls only; which engine a request belongs to is decided by
/// [`resolve_engine`] in the app that makes the call.
#[derive(Clone)]
pub struct LiveLlmService {
    db: DbPool,
    cipher: Arc<MasterCipher>,
}

impl LiveLlmService {
    pub fn new(db: DbPool, cipher: Arc<MasterCipher>) -> Self {
        Self { db, cipher }
    }

    /// The provider and model one request uses, honoring its overrides and the
    /// per-purpose settings (`report` may use its own provider and model).
    async fn resolve(&self, req: &CompletionRequest) -> Result<Resolved, LlmError> {
        let settings = store::load_settings(&self.db)
            .await
            .map_err(|err| LlmError::new(LlmErrorCode::Provider, api_error_message(&err)))?;
        let providers = store::list_providers(&self.db)
            .await
            .map_err(|err| LlmError::new(LlmErrorCode::Provider, api_error_message(&err)))?;
        let (wanted_provider, wanted_model) = wanted(&settings, req);
        let provider_id = wanted_provider
            .as_deref()
            .or(settings.default_provider_id.as_deref());
        let record = pick_provider(&providers, provider_id)?;
        let model = req
            .model_override
            .clone()
            .or(wanted_model)
            .filter(|model| !model.trim().is_empty())
            .or_else(|| record.preferred_model().map(str::to_string))
            .ok_or_else(|| {
                LlmError::unconfigured(format!(
                    "The provider \"{}\" has no model configured.",
                    record.display_name
                ))
            })?;
        Ok(Resolved { record, model })
    }

    /// The [`ProviderTarget`] of a resolved call, with the key decrypted.
    fn target(resolved: &Resolved, cipher: &MasterCipher) -> Result<ProviderTarget, LlmError> {
        let api_key = resolved
            .record
            .api_key(cipher)
            .map_err(|err| LlmError::new(LlmErrorCode::Unconfigured, api_error_message(&err)))?;
        if resolved.record.kind.requires_api_key() && api_key.is_none() {
            return Err(LlmError::unconfigured(format!(
                "The provider \"{}\" has no API key. Add one in Settings → AI Models.",
                resolved.record.display_name
            )));
        }
        Ok(ProviderTarget {
            provider_id: resolved.record.id.clone(),
            kind: resolved.record.kind,
            base_url: resolved.record.base_url.clone(),
            api_key,
            model: resolved.model.clone(),
        })
    }
}

/// The message of an [`ApiError`], which deliberately has no `Display`.
fn api_error_message(error: &ApiError) -> String {
    match error {
        ApiError::BadRequest(message)
        | ApiError::NotFound(message)
        | ApiError::Conflict(message)
        | ApiError::Unavailable(message)
        | ApiError::Internal(message) => message.clone(),
        ApiError::Unauthorized => "Missing or invalid bearer token".to_string(),
    }
}

/// The provider and model the settings name for this request's purpose.
fn wanted(settings: &LlmSettings, req: &CompletionRequest) -> (Option<String>, Option<String>) {
    let provider = req.provider_override.clone();
    if req.purpose == LlmPurpose::Report {
        return (
            provider.or_else(|| settings.report_provider_id.clone()),
            settings.report_model.clone(),
        );
    }
    (
        provider.or_else(|| settings.default_provider_id.clone()),
        settings.default_model.clone(),
    )
}

/// Picks the provider to call: the wanted one when it is usable, otherwise the
/// first usable one, so a stale default never breaks every request.
fn pick_provider(
    providers: &[ProviderRecord],
    wanted_id: Option<&str>,
) -> Result<ProviderRecord, LlmError> {
    if let Some(id) = wanted_id {
        if let Some(record) = providers.iter().find(|record| record.id == id) {
            if record.is_usable() {
                return Ok(record.clone());
            }
        }
    }
    providers
        .iter()
        .find(|record| record.is_usable())
        .cloned()
        .ok_or_else(|| LlmError::unconfigured(UNCONFIGURED_MESSAGE))
}

impl LlmService for LiveLlmService {
    fn complete(
        &self,
        req: CompletionRequest,
    ) -> BoxFuture<'_, Result<CompletionResponse, ApiError>> {
        Box::pin(async move {
            let resolved = self.resolve(&req).await?;
            let target = Self::target(&resolved, &self.cipher)?;
            let response = match target.kind {
                crate::core::llm::catalog::ProviderKind::Anthropic => {
                    anthropic::complete(&target, &req).await?
                }
                _ => openai_compat::complete(&target, &req).await?,
            };
            Ok(response)
        })
    }

    fn stream(
        &self,
        req: CompletionRequest,
    ) -> BoxFuture<'_, Result<mpsc::UnboundedReceiver<LlmStreamChunk>, ApiError>> {
        Box::pin(async move {
            let resolved = self.resolve(&req).await?;
            let target = Self::target(&resolved, &self.cipher)?;
            let (tx, rx) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                let outcome = match target.kind {
                    crate::core::llm::catalog::ProviderKind::Anthropic => {
                        anthropic::stream(&target, &req, tx.clone()).await
                    }
                    _ => openai_compat::stream(&target, &req, tx.clone()).await,
                };
                if let Err(error) = outcome {
                    let _ = tx.send(LlmStreamChunk {
                        delta: None,
                        done: true,
                        error: Some(error.message),
                    });
                    return;
                }
                let _ = tx.send(LlmStreamChunk {
                    delta: None,
                    done: true,
                    error: None,
                });
            });
            Ok(rx)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(active: Option<ActiveEngine>, providers: bool, dsh: bool) -> EngineInputs {
        EngineInputs {
            active_engine: active,
            has_enabled_provider: providers,
            dsh_available: dsh,
        }
    }

    #[test]
    fn explicit_choices_win() {
        assert_eq!(
            resolve_engine(inputs(Some(ActiveEngine::Byok), false, true)),
            EngineStatus {
                engine: ActiveEngine::Byok,
                availability: "unconfigured"
            }
        );
        assert_eq!(
            resolve_engine(inputs(Some(ActiveEngine::Dsh), true, false)),
            EngineStatus {
                engine: ActiveEngine::Dsh,
                availability: "unconfigured"
            }
        );
        assert_eq!(
            resolve_engine(inputs(Some(ActiveEngine::Dsh), false, true)).availability,
            "ready"
        );
        assert_eq!(
            resolve_engine(inputs(Some(ActiveEngine::Byok), true, false)).availability,
            "ready"
        );
    }

    #[test]
    fn unset_prefers_byok_then_dsh_then_unconfigured() {
        assert_eq!(
            resolve_engine(inputs(None, true, true)),
            EngineStatus {
                engine: ActiveEngine::Byok,
                availability: "ready"
            }
        );
        assert_eq!(
            resolve_engine(inputs(None, false, true)),
            EngineStatus {
                engine: ActiveEngine::Dsh,
                availability: "ready"
            }
        );
        assert_eq!(
            resolve_engine(inputs(None, false, false)),
            EngineStatus {
                engine: ActiveEngine::Byok,
                availability: "unconfigured"
            }
        );
    }

    fn record(id: &str, usable: bool) -> ProviderRecord {
        ProviderRecord {
            id: id.to_string(),
            kind: crate::core::llm::catalog::ProviderKind::OpenaiCompat,
            preset_id: String::new(),
            display_name: id.to_string(),
            base_url: "https://example.test/v1".to_string(),
            api_key_enc: None,
            api_key_hint: String::new(),
            default_model: "m".to_string(),
            models: vec!["m".to_string()],
            enabled: usable,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn provider_picking_falls_back_to_a_usable_one() {
        let providers = vec![record("a", false), record("b", true)];
        assert_eq!(pick_provider(&providers, Some("a")).unwrap().id, "b");
        assert_eq!(pick_provider(&providers, Some("b")).unwrap().id, "b");
        assert_eq!(pick_provider(&providers, None).unwrap().id, "b");
        let error = pick_provider(&[record("a", false)], Some("a")).unwrap_err();
        assert_eq!(error.code, LlmErrorCode::Unconfigured);
    }

    #[test]
    fn report_purpose_uses_its_own_settings() {
        let settings = LlmSettings {
            default_provider_id: Some("default".to_string()),
            default_model: Some("dm".to_string()),
            report_provider_id: Some("report".to_string()),
            report_model: Some("rm".to_string()),
            ..LlmSettings::default()
        };
        let report = CompletionRequest {
            purpose: LlmPurpose::Report,
            messages: Vec::new(),
            temperature: None,
            max_tokens: None,
            provider_override: None,
            model_override: None,
        };
        assert_eq!(
            wanted(&settings, &report),
            (Some("report".to_string()), Some("rm".to_string()))
        );
        let assistant = CompletionRequest {
            purpose: LlmPurpose::Assistant,
            ..report.clone()
        };
        assert_eq!(
            wanted(&settings, &assistant),
            (Some("default".to_string()), Some("dm".to_string()))
        );
    }
}
