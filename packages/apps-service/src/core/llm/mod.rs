//! Shared LLM service contract for all apps (assistant, report, links, etc.).
//!
//! [`LiveLlmService`] resolves the active engine (BYOK by default, `dsh` as an
//! advanced mode), picks the provider and model of one request and calls it
//! through the driver of its wire protocol. [`UnconfiguredLlmService`] fails
//! cleanly with `unavailable`, and [`StubLlmService`] lets apps run unit tests
//! without a provider.

use crate::core::error::ApiError;
use serde::{Deserialize, Serialize};
use std::{future::Future, pin::Pin};
use tokio::sync::mpsc;

pub mod anthropic;
pub mod catalog;
pub mod driver;
pub mod openai_compat;
pub mod service;
pub mod store;

pub use driver::{LlmError, LlmErrorCode};
pub use service::{
    resolve_engine, EngineInputs, EngineStatus, LiveLlmService, UNCONFIGURED_MESSAGE,
};
pub use store::{LlmSettings, ProviderRecord};

/// Boxed `Send` future used for object-safe async trait methods.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Active AI execution backend selected by the user (or compatibility default).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActiveEngine {
    #[default]
    Byok,
    Dsh,
}

/// Role of one message in a model completion request.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LlmRole {
    System,
    User,
    Assistant,
}

/// One chat message passed to an [`LlmService`] call.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LlmMessage {
    pub role: LlmRole,
    pub content: String,
}

/// Purpose tag allowing routing or budget selection per feature.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LlmPurpose {
    Assistant,
    Report,
    LinkSummary,
    CatchUp,
    SoulDraft,
    Test,
}

/// Normalized completion request shared by non-streaming and streaming calls.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionRequest {
    pub purpose: LlmPurpose,
    pub messages: Vec<LlmMessage>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub provider_override: Option<String>,
    #[serde(default)]
    pub model_override: Option<String>,
}

/// Optional token-usage metadata returned by a provider.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LlmUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
}

/// Result of a non-streaming completion call.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CompletionResponse {
    pub text: String,
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<LlmUsage>,
}

/// One incremental event emitted by [`LlmService::stream`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LlmStreamChunk {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Uniform interface for calling configured AI providers across apps.
pub trait LlmService: Send + Sync {
    /// Runs a single non-streaming completion (reports, summaries, probes).
    fn complete(
        &self,
        req: CompletionRequest,
    ) -> BoxFuture<'_, Result<CompletionResponse, ApiError>>;

    /// Starts a streaming completion and returns chunks until `done` or error.
    fn stream(
        &self,
        req: CompletionRequest,
    ) -> BoxFuture<'_, Result<mpsc::UnboundedReceiver<LlmStreamChunk>, ApiError>>;
}

/// Default [`LlmService`] returned before any live provider router is wired up.
#[derive(Clone, Debug, Default)]
pub struct UnconfiguredLlmService;

impl LlmService for UnconfiguredLlmService {
    fn complete(
        &self,
        _req: CompletionRequest,
    ) -> BoxFuture<'_, Result<CompletionResponse, ApiError>> {
        Box::pin(async { Err(ApiError::unavailable("No LLM provider is configured")) })
    }

    fn stream(
        &self,
        _req: CompletionRequest,
    ) -> BoxFuture<'_, Result<mpsc::UnboundedReceiver<LlmStreamChunk>, ApiError>> {
        Box::pin(async { Err(ApiError::unavailable("No LLM provider is configured")) })
    }
}

/// Fixed-response [`LlmService`] stub for parallel development and unit tests.
#[derive(Clone, Debug)]
pub struct StubLlmService {
    text: String,
    provider: String,
    model: String,
}

impl StubLlmService {
    pub fn new(
        text: impl Into<String>,
        provider: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            text: text.into(),
            provider: provider.into(),
            model: model.into(),
        }
    }
}

impl LlmService for StubLlmService {
    fn complete(
        &self,
        req: CompletionRequest,
    ) -> BoxFuture<'_, Result<CompletionResponse, ApiError>> {
        let response = CompletionResponse {
            text: self.text.clone(),
            provider: req
                .provider_override
                .unwrap_or_else(|| self.provider.clone()),
            model: req.model_override.unwrap_or_else(|| self.model.clone()),
            usage: None,
        };
        Box::pin(async move { Ok(response) })
    }

    fn stream(
        &self,
        _req: CompletionRequest,
    ) -> BoxFuture<'_, Result<mpsc::UnboundedReceiver<LlmStreamChunk>, ApiError>> {
        let text = self.text.clone();
        Box::pin(async move {
            let (tx, rx) = mpsc::unbounded_channel();
            let _ = tx.send(LlmStreamChunk {
                delta: Some(text),
                done: false,
                error: None,
            });
            let _ = tx.send(LlmStreamChunk {
                delta: None,
                done: true,
                error: None,
            });
            Ok(rx)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_request() -> CompletionRequest {
        CompletionRequest {
            purpose: LlmPurpose::LinkSummary,
            messages: vec![LlmMessage {
                role: LlmRole::User,
                content: "Summarize".to_string(),
            }],
            temperature: Some(0.2),
            max_tokens: Some(256),
            provider_override: None,
            model_override: None,
        }
    }

    #[tokio::test]
    async fn stub_service_completes_and_streams() {
        let service = StubLlmService::new("summary", "stub-provider", "stub-model");
        let resp = service.complete(sample_request()).await.unwrap();
        assert_eq!(resp.text, "summary");
        assert_eq!(resp.provider, "stub-provider");
        assert_eq!(resp.model, "stub-model");

        let mut rx = service.stream(sample_request()).await.unwrap();
        let first = rx.recv().await.unwrap();
        assert_eq!(first.delta.as_deref(), Some("summary"));
        assert!(!first.done);
        let second = rx.recv().await.unwrap();
        assert!(second.done);
        assert!(second.error.is_none());
    }

    #[tokio::test]
    async fn unconfigured_service_returns_unavailable() {
        let service = UnconfiguredLlmService;
        assert!(matches!(
            service.complete(sample_request()).await,
            Err(ApiError::Unavailable(_))
        ));
        assert!(matches!(
            service.stream(sample_request()).await,
            Err(ApiError::Unavailable(_))
        ));
    }
}
