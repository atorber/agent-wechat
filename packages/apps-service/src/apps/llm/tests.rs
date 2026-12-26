//! Tests of the `llm` app module against a mock provider served in-process.

use crate::{
    apps::{assistant::config::AssistantRuntimeOptions, llm::LlmApp, test_support::send},
    build_router_with_runtime,
    core::{
        crypto::MasterCipher,
        db::DbPool,
        llm::{
            anthropic,
            catalog::ProviderKind,
            driver::ProviderTarget,
            openai_compat,
            service::{resolve_engine, EngineInputs},
            ActiveEngine, CompletionRequest, LiveLlmService, LlmMessage, LlmPurpose, LlmRole,
            LlmService,
        },
    },
    ServiceRuntimeOptions,
};
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::mpsc};

const MASTER_KEY: &str = "9f2c4a7be1d30586c74e2ab90d16f3b85a7ce4d20b691f38e5c07a4d2b68e131";

/// What the mock provider does with one request.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Answer an OpenAI Chat Completions request, streaming or not.
    Openai,
    /// Answer an Anthropic Messages request, streaming or not.
    Anthropic,
    /// Refuse the key.
    Unauthorized,
    /// Refuse the request for rate limiting.
    RateLimited,
    /// Never answer, so the client times out.
    Hang,
}

#[derive(Clone)]
struct MockState {
    mode: Mode,
    /// The last request body the provider received.
    last_body: Arc<std::sync::Mutex<Option<Value>>>,
    /// The authorization headers the provider received.
    headers: Arc<std::sync::Mutex<Vec<HeaderMap>>>,
}

impl MockState {
    fn new(mode: Mode) -> Self {
        Self {
            mode,
            last_body: Arc::new(std::sync::Mutex::new(None)),
            headers: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }
}

async fn record(state: &MockState, headers: HeaderMap, body: Value) {
    *state.last_body.lock().unwrap() = Some(body);
    state.headers.lock().unwrap().push(headers);
}

async fn openai_handler(
    State(state): State<MockState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    record(&state, headers, body.clone()).await;
    match state.mode {
        Mode::Unauthorized => (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": { "message": "invalid api key" } })),
        )
            .into_response(),
        Mode::RateLimited => (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": { "message": "slow down" } })),
        )
            .into_response(),
        Mode::Hang => {
            tokio::time::sleep(Duration::from_secs(30)).await;
            Json(json!({})).into_response()
        }
        _ if body["stream"] == json!(true) => sse_response(openai_stream()),
        _ => Json(json!({
            "model": "mock-model-2026",
            "choices": [{ "message": { "role": "assistant", "content": "ok" } }],
            "usage": { "prompt_tokens": 4, "completion_tokens": 1, "total_tokens": 5 }
        }))
        .into_response(),
    }
}

fn openai_stream() -> String {
    let frames = [
        r#"data: {"choices":[{"delta":{"content":"He"}}]}"#,
        r#"data: {"choices":[{"delta":{"content":"llo"}}]}"#,
        r#"data: {"choices":[],"usage":{"total_tokens":7}}"#,
        "data: [DONE]",
    ];
    format!("{}\n\n", frames.join("\n\n"))
}

async fn anthropic_handler(
    State(state): State<MockState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    record(&state, headers, body.clone()).await;
    if body["stream"] == json!(true) {
        return sse_response(anthropic_stream());
    }
    Json(json!({
        "model": "claude-mock",
        "content": [{ "type": "text", "text": "ok" }],
        "usage": { "input_tokens": 3, "output_tokens": 1 }
    }))
    .into_response()
}

fn anthropic_stream() -> String {
    let frames = [
        "event: message_start\ndata: {\"type\":\"message_start\"}",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"He\"}}",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"llo\"}}",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}",
    ];
    format!("{}\n\n", frames.join("\n\n"))
}

fn sse_response(body: String) -> axum::response::Response {
    ([("content-type", "text/event-stream")], body).into_response()
}

/// Starts the mock provider and returns its base URL and shared state.
async fn start_provider(mode: Mode) -> (String, MockState) {
    let state = MockState::new(mode);
    let router = Router::new()
        .route("/v1/chat/completions", post(openai_handler))
        .route("/v1/messages", post(anthropic_handler))
        .with_state(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("http://127.0.0.1:{port}/v1"), state)
}

/// A router with only the `llm` app, with encryption enabled.
fn llm_router(db: DbPool, data_dir: std::path::PathBuf) -> axum::Router {
    build_router_with_runtime(
        vec![Box::new(LlmApp::with_dsh_options(
            AssistantRuntimeOptions {
                dsh_bin: Some(std::path::PathBuf::from("/nonexistent/dsh")),
                ..AssistantRuntimeOptions::default()
            },
        ))],
        db,
        ServiceRuntimeOptions {
            data_dir,
            token: None,
            cors_origin: None,
            cipher: Arc::new(MasterCipher::from_hex(MASTER_KEY).unwrap()),
            llm: Arc::new(crate::core::llm::UnconfiguredLlmService),
        },
    )
    .unwrap()
}

fn target(kind: ProviderKind, base_url: &str) -> ProviderTarget {
    ProviderTarget {
        provider_id: "mock".to_string(),
        kind,
        base_url: base_url.to_string(),
        api_key: Some("sk-test".to_string()),
        model: "mock-model".to_string(),
    }
}

fn request() -> CompletionRequest {
    CompletionRequest {
        purpose: LlmPurpose::Test,
        messages: vec![LlmMessage {
            role: LlmRole::User,
            content: "hi".to_string(),
        }],
        temperature: None,
        max_tokens: Some(16),
        provider_override: None,
        model_override: None,
    }
}

#[tokio::test]
async fn openai_driver_completes_and_streams() {
    let (base_url, state) = start_provider(Mode::Openai).await;
    let target = target(ProviderKind::OpenaiCompat, &base_url);

    let response = openai_compat::complete(&target, &request()).await.unwrap();
    assert_eq!(response.text, "ok");
    assert_eq!(response.model, "mock-model-2026");
    assert_eq!(response.usage.unwrap().total_tokens, Some(5));
    let sent = last_body(&state);
    assert_eq!(sent["stream"], json!(false));
    assert_eq!(sent["model"], "mock-model");
    assert_eq!(last_headers(&state)[0]["authorization"], "Bearer sk-test");

    let (tx, mut rx) = mpsc::unbounded_channel();
    openai_compat::stream(&target, &request(), tx)
        .await
        .unwrap();
    assert_eq!(drain(&mut rx).await, "Hello");
    let sent = last_body(&state);
    assert_eq!(sent["stream"], json!(true));
}

/// The body of the last request the mock provider received. The lock is never
/// held across an `.await`: the provider handler needs it for the next request.
fn last_body(state: &MockState) -> Value {
    state
        .last_body
        .lock()
        .unwrap()
        .clone()
        .expect("the provider received a request")
}

/// The headers of every request the mock provider received.
fn last_headers(state: &MockState) -> Vec<HeaderMap> {
    state.headers.lock().unwrap().clone()
}

/// Joins every delta of a stream and returns the text it delivered.
async fn drain(rx: &mut mpsc::UnboundedReceiver<crate::core::llm::LlmStreamChunk>) -> String {
    let mut text = String::new();
    while let Some(chunk) = rx.recv().await {
        if let Some(delta) = chunk.delta {
            text.push_str(&delta);
        }
        if chunk.done {
            break;
        }
    }
    text
}

#[tokio::test]
async fn anthropic_driver_completes_and_streams() {
    let (base_url, state) = start_provider(Mode::Anthropic).await;
    let target = target(ProviderKind::Anthropic, &base_url);

    let response = anthropic::complete(&target, &request()).await.unwrap();
    assert_eq!(response.text, "ok");
    assert_eq!(response.model, "claude-mock");
    assert_eq!(response.usage.unwrap().total_tokens, Some(4));
    let headers = last_headers(&state);
    assert_eq!(headers[0]["x-api-key"], "sk-test");
    assert_eq!(headers[0]["anthropic-version"], "2023-06-01");

    let (tx, mut rx) = mpsc::unbounded_channel();
    anthropic::stream(&target, &request(), tx).await.unwrap();
    assert_eq!(drain(&mut rx).await, "Hello");
    let sent = last_body(&state);
    assert_eq!(sent["stream"], json!(true));
}

#[tokio::test]
async fn failures_map_to_stable_codes() {
    let (base_url, _) = start_provider(Mode::Unauthorized).await;
    let error = openai_compat::complete(&target(ProviderKind::OpenaiCompat, &base_url), &request())
        .await
        .unwrap_err();
    assert_eq!(error.code.as_str(), "unauthorized");
    assert!(error.message.contains("invalid api key"));

    let (base_url, _) = start_provider(Mode::RateLimited).await;
    let error = openai_compat::complete(&target(ProviderKind::OpenaiCompat, &base_url), &request())
        .await
        .unwrap_err();
    assert_eq!(error.code.as_str(), "rate_limited");
    assert!(error.message.contains("slow down"));

    let (base_url, _) = start_provider(Mode::Hang).await;
    let error = openai_compat::complete_within(
        &target(ProviderKind::OpenaiCompat, &base_url),
        &request(),
        Duration::from_millis(300),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code.as_str(), "timeout");

    // A port nothing listens on cannot be reached.
    let unreachable = target(ProviderKind::OpenaiCompat, "http://127.0.0.1:1/v1");
    let error = openai_compat::complete(&unreachable, &request())
        .await
        .unwrap_err();
    assert_eq!(error.code.as_str(), "network");
}

#[tokio::test]
async fn provider_crud_never_returns_the_key() {
    let dir = tempfile::TempDir::new().unwrap();
    let app = llm_router(DbPool::open_in_memory().unwrap(), dir.path().join("data"));

    let (status, created) = send(
        &app,
        axum::http::Method::POST,
        "/v1/apps/llm/providers",
        Some(json!({
            "presetId": "deepseek",
            "apiKey": "sk-super-secret-value",
            "defaultModel": "deepseek-chat"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {created}");
    let id = created["provider"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["provider"]["displayName"], "DeepSeek");
    assert_eq!(
        created["provider"]["baseUrl"],
        "https://api.deepseek.com/v1"
    );
    assert_eq!(created["provider"]["hasApiKey"], true);
    assert!(created["provider"].get("apiKey").is_none());
    assert!(!created.to_string().contains("sk-super-secret-value"));

    let (_, listed) = send(
        &app,
        axum::http::Method::GET,
        "/v1/apps/llm/providers",
        None,
    )
    .await;
    let provider = &listed["providers"][0];
    assert_eq!(provider["id"], id);
    assert!(!listed.to_string().contains("sk-super-secret-value"));
    assert!(provider["apiKeyHint"].as_str().unwrap().len() < "sk-super-secret-value".len());

    // A kind that needs a key refuses to be stored without one.
    let (status, error) = send(
        &app,
        axum::http::Method::POST,
        "/v1/apps/llm/providers",
        Some(json!({ "presetId": "openai" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["error"]["code"], "bad_request");

    // Ollama needs no key.
    let (status, ollama) = send(
        &app,
        axum::http::Method::POST,
        "/v1/apps/llm/providers",
        Some(json!({ "presetId": "ollama", "defaultModel": "qwen3" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ollama["provider"]["hasApiKey"], false);

    let (status, patched) = send(
        &app,
        axum::http::Method::PATCH,
        &format!("/v1/apps/llm/providers/{id}"),
        Some(json!({ "defaultModel": "deepseek-reasoner", "enabled": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(patched["provider"]["defaultModel"], "deepseek-reasoner");
    assert_eq!(patched["provider"]["enabled"], false);

    let (status, _) = send(
        &app,
        axum::http::Method::PATCH,
        "/v1/apps/llm/providers/nope",
        Some(json!({ "enabled": true })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = send(
        &app,
        axum::http::Method::DELETE,
        &format!("/v1/apps/llm/providers/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, listed) = send(
        &app,
        axum::http::Method::GET,
        "/v1/apps/llm/providers",
        None,
    )
    .await;
    assert_eq!(listed["providers"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn catalog_lists_every_preset() {
    let dir = tempfile::TempDir::new().unwrap();
    let app = llm_router(DbPool::open_in_memory().unwrap(), dir.path().join("data"));
    let (_, body) = send(&app, axum::http::Method::GET, "/v1/apps/llm/catalog", None).await;
    let ids: Vec<&str> = body["presets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|preset| preset["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "deepseek",
            "dashscope",
            "moonshot",
            "ark",
            "openai",
            "anthropic",
            "ollama",
            "custom"
        ]
    );
    assert_eq!(body["presets"][0]["requiresApiKey"], true);
    assert_eq!(body["presets"][6]["requiresApiKey"], false);
}

#[tokio::test]
async fn testing_a_saved_and_an_unsaved_provider() {
    let dir = tempfile::TempDir::new().unwrap();
    let app = llm_router(DbPool::open_in_memory().unwrap(), dir.path().join("data"));
    let (base_url, _) = start_provider(Mode::Openai).await;

    let (status, created) = send(
        &app,
        axum::http::Method::POST,
        "/v1/apps/llm/providers",
        Some(json!({
            "kind": "openai_compat",
            "displayName": "Mock",
            "baseUrl": base_url,
            "apiKey": "sk-test",
            "defaultModel": "mock-model"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let id = created["provider"]["id"].as_str().unwrap();

    let (status, tested) = send(
        &app,
        axum::http::Method::POST,
        &format!("/v1/apps/llm/providers/{id}/test"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(tested["ok"], true);
    assert_eq!(tested["model"], "mock-model-2026");
    assert!(tested["latencyMs"].is_u64());

    let (status, unsaved) = send(
        &app,
        axum::http::Method::POST,
        "/v1/apps/llm/test",
        Some(json!({
            "kind": "openai_compat",
            "baseUrl": base_url,
            "apiKey": "sk-test",
            "model": "mock-model"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(unsaved["ok"], true);

    // A failing test is still HTTP 200 and carries the reason.
    let (dead_url, _) = start_provider(Mode::Unauthorized).await;
    let (status, failed) = send(
        &app,
        axum::http::Method::POST,
        "/v1/apps/llm/test",
        Some(json!({
            "kind": "openai_compat",
            "baseUrl": dead_url,
            "apiKey": "sk-test",
            "model": "mock-model"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(failed["ok"], false);
    assert_eq!(failed["errorCode"], "unauthorized");

    // A kind that needs a key reports that instead of calling out.
    let (_, no_key) = send(
        &app,
        axum::http::Method::POST,
        "/v1/apps/llm/test",
        Some(json!({ "kind": "openai_compat", "baseUrl": base_url, "model": "mock-model" })),
    )
    .await;
    assert_eq!(no_key["ok"], false);
    assert_eq!(no_key["errorCode"], "unconfigured");
}

#[tokio::test]
async fn settings_expose_the_effective_engine() {
    let dir = tempfile::TempDir::new().unwrap();
    let app = llm_router(DbPool::open_in_memory().unwrap(), dir.path().join("data"));

    let (status, empty) = send(&app, axum::http::Method::GET, "/v1/apps/llm/settings", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty["activeEngine"], Value::Null);
    assert_eq!(empty["availability"], "unconfigured");
    assert!(empty["dsh"]["detected"].is_boolean());

    let (_, created) = send(
        &app,
        axum::http::Method::POST,
        "/v1/apps/llm/providers",
        Some(json!({ "presetId": "ollama", "defaultModel": "qwen3" })),
    )
    .await;
    let id = created["provider"]["id"].as_str().unwrap();

    // With a usable provider and no choice, BYOK wins.
    let (_, chosen) = send(&app, axum::http::Method::GET, "/v1/apps/llm/settings", None).await;
    assert_eq!(chosen["effectiveEngine"], "byok");
    assert_eq!(chosen["availability"], "ready");

    let (status, patched) = send(
        &app,
        axum::http::Method::PATCH,
        "/v1/apps/llm/settings",
        Some(json!({
            "activeEngine": "dsh",
            "defaultProviderId": id,
            "defaultModel": "qwen3",
            "reportProviderId": null
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(patched["activeEngine"], "dsh");
    assert_eq!(patched["effectiveEngine"], "dsh");
    assert_eq!(patched["defaultProviderId"], id);
    assert_eq!(patched["defaultModel"], "qwen3");
    assert!(patched["reportProviderId"].is_null());

    let (status, _) = send(
        &app,
        axum::http::Method::PATCH,
        "/v1/apps/llm/settings",
        Some(json!({ "defaultProviderId": "does-not-exist" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, back) = send(
        &app,
        axum::http::Method::PATCH,
        "/v1/apps/llm/settings",
        Some(json!({ "activeEngine": "byok" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(back["effectiveEngine"], "byok");
    assert_eq!(back["availability"], "ready");
}

#[tokio::test]
async fn live_service_serves_a_configured_provider() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = DbPool::open_in_memory().unwrap();
    let app = llm_router(db.clone(), dir.path().join("data"));
    let (base_url, _) = start_provider(Mode::Openai).await;

    send(
        &app,
        axum::http::Method::POST,
        "/v1/apps/llm/providers",
        Some(json!({
            "kind": "openai_compat",
            "displayName": "Mock",
            "baseUrl": base_url,
            "apiKey": "sk-test",
            "defaultModel": "mock-model"
        })),
    )
    .await;

    let service = LiveLlmService::new(db, Arc::new(MasterCipher::from_hex(MASTER_KEY).unwrap()));
    let response = service.complete(request()).await.unwrap();
    assert_eq!(response.text, "ok");
    assert_eq!(response.model, "mock-model-2026");

    let mut rx = service.stream(request()).await.unwrap();
    assert_eq!(drain(&mut rx).await, "Hello");
}

#[tokio::test]
async fn live_service_without_a_provider_is_unconfigured() {
    let db = DbPool::open_in_memory().unwrap();
    db.apply_migrations(
        "llm",
        &[crate::core::app::Migration {
            version: 1,
            sql: crate::core::llm::store::MIGRATION_SQL,
        }],
    )
    .unwrap();
    let service = LiveLlmService::new(db, Arc::new(MasterCipher::from_hex(MASTER_KEY).unwrap()));
    let error = service.complete(request()).await.unwrap_err();
    assert!(matches!(
        error,
        crate::core::error::ApiError::Unavailable(_)
    ));
}

#[test]
fn engine_resolution_rules() {
    let byok = EngineInputs {
        active_engine: Some(ActiveEngine::Byok),
        has_enabled_provider: false,
        dsh_available: true,
    };
    assert_eq!(resolve_engine(byok).availability, "unconfigured");
    assert_eq!(resolve_engine(byok).engine, ActiveEngine::Byok);

    let dsh = EngineInputs {
        active_engine: Some(ActiveEngine::Dsh),
        has_enabled_provider: true,
        dsh_available: false,
    };
    assert_eq!(resolve_engine(dsh).engine, ActiveEngine::Dsh);
    assert_eq!(resolve_engine(dsh).availability, "unconfigured");

    let unset_with_provider = EngineInputs {
        active_engine: None,
        has_enabled_provider: true,
        dsh_available: true,
    };
    assert_eq!(
        resolve_engine(unset_with_provider).engine,
        ActiveEngine::Byok
    );

    let unset_with_dsh = EngineInputs {
        active_engine: None,
        has_enabled_provider: false,
        dsh_available: true,
    };
    assert_eq!(resolve_engine(unset_with_dsh).engine, ActiveEngine::Dsh);

    let unset_with_nothing = EngineInputs {
        active_engine: None,
        has_enabled_provider: false,
        dsh_available: false,
    };
    let resolved = resolve_engine(unset_with_nothing);
    assert_eq!(resolved.engine, ActiveEngine::Byok);
    assert_eq!(resolved.availability, "unconfigured");
}
