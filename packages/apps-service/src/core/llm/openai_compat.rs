//! The OpenAI Chat Completions driver, shared by DeepSeek, DashScope, Moonshot,
//! Volcengine Ark, OpenAI, Ollama and every custom OpenAI-compatible endpoint.

use super::driver::{
    error_for_status, http_client, join_url, map_send_error_within, read_sse, stream_client,
    LlmError, LlmErrorCode, ProviderTarget, SseEvent, REQUEST_TIMEOUT,
};
use crate::core::llm::{
    CompletionRequest, CompletionResponse, LlmMessage, LlmRole, LlmStreamChunk, LlmUsage,
};
use reqwest::{header, RequestBuilder, Response};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::mpsc;

const CHAT_PATH: &str = "/chat/completions";

/// Runs one non-streaming completion and returns the whole answer.
pub async fn complete(
    target: &ProviderTarget,
    req: &CompletionRequest,
) -> Result<CompletionResponse, LlmError> {
    complete_within(target, req, REQUEST_TIMEOUT).await
}

/// [`complete`] with an explicit timeout, so a test can prove the mapping of a
/// provider that never answers without waiting the production timeout.
pub async fn complete_within(
    target: &ProviderTarget,
    req: &CompletionRequest,
    timeout: Duration,
) -> Result<CompletionResponse, LlmError> {
    let body = chat_body(target, req, false);
    let response = send(
        http_client(timeout).post(url(target)).json(&body),
        target,
        timeout,
    )
    .await?;
    let response = ensure_success(response).await?;
    let value: Value = response.json().await.map_err(|error| {
        LlmError::new(
            LlmErrorCode::InvalidResponse,
            format!("The provider's answer could not be read: {error}"),
        )
    })?;
    let text = message_text(&value);
    if text.is_empty() {
        return Err(LlmError::new(
            LlmErrorCode::InvalidResponse,
            "The provider answered without any message content",
        ));
    }
    Ok(CompletionResponse {
        text,
        provider: target.provider_id.clone(),
        model: answered_model(&value, target),
        usage: usage_of(&value),
    })
}

/// Starts one streaming completion, forwarding every delta to `tx` until the
/// provider sends `[DONE]` or the stream ends.
pub async fn stream(
    target: &ProviderTarget,
    req: &CompletionRequest,
    tx: mpsc::UnboundedSender<LlmStreamChunk>,
) -> Result<(), LlmError> {
    let body = chat_body(target, req, true);
    let response = send(
        stream_client(REQUEST_TIMEOUT).post(url(target)).json(&body),
        target,
        REQUEST_TIMEOUT,
    )
    .await?;
    let response = ensure_success(response).await?;
    let mut failed: Option<String> = None;
    read_sse(response, |event| {
        if failed.is_some() || event.data.trim() == "[DONE]" {
            return std::future::ready(Ok(false));
        }
        if let Some(message) = stream_error(&event) {
            failed = Some(message);
            return std::future::ready(Ok(false));
        }
        if let Some(delta) = stream_delta(&event) {
            let _ = tx.send(LlmStreamChunk {
                delta: Some(delta),
                done: false,
                error: None,
            });
        }
        std::future::ready(Ok(true))
    })
    .await?;
    match failed {
        Some(message) => Err(LlmError::new(LlmErrorCode::Provider, message)),
        None => Ok(()),
    }
}

fn url(target: &ProviderTarget) -> String {
    join_url(&target.base_url, CHAT_PATH)
}

/// Sends one request with the provider's bearer key, when it has one.
async fn send(
    request: RequestBuilder,
    target: &ProviderTarget,
    timeout: Duration,
) -> Result<Response, LlmError> {
    let key = target
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty());
    let request = match key {
        Some(key) => request.header(header::AUTHORIZATION, format!("Bearer {key}")),
        None => request,
    };
    request
        .send()
        .await
        .map_err(|error| map_send_error_within(&error, timeout))
}

async fn ensure_success(response: Response) -> Result<Response, LlmError> {
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    Err(error_for_status(status, &body))
}

/// The request body of one call, in the OpenAI Chat Completions shape.
fn chat_body(target: &ProviderTarget, req: &CompletionRequest, stream: bool) -> Value {
    let messages: Vec<Value> = req.messages.iter().map(message_json).collect();
    let mut body = json!({
        "model": target.model,
        "messages": messages,
        "stream": stream,
    });
    if let Some(temperature) = req.temperature {
        body["temperature"] = json!(temperature);
    }
    if let Some(max_tokens) = req.max_tokens {
        body["max_tokens"] = json!(max_tokens);
    }
    if stream {
        body["stream_options"] = json!({ "include_usage": true });
    }
    body
}

fn message_json(message: &LlmMessage) -> Value {
    let role = match message.role {
        LlmRole::System => "system",
        LlmRole::User => "user",
        LlmRole::Assistant => "assistant",
    };
    json!({ "role": role, "content": message.content })
}

/// The text of the first choice of a non-streaming answer.
fn message_text(value: &Value) -> String {
    value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The model the provider says answered, falling back to the requested one.
fn answered_model(value: &Value, target: &ProviderTarget) -> String {
    value
        .get("model")
        .and_then(Value::as_str)
        .filter(|model| !model.is_empty())
        .unwrap_or(&target.model)
        .to_string()
}

fn usage_of(value: &Value) -> Option<LlmUsage> {
    let usage = value.get("usage")?;
    let read = |key: &str| usage.get(key).and_then(Value::as_u64);
    Some(LlmUsage {
        prompt_tokens: read("prompt_tokens"),
        completion_tokens: read("completion_tokens"),
        total_tokens: read("total_tokens"),
    })
}

/// The text delta of one streaming frame, if it carries any.
fn stream_delta(event: &SseEvent) -> Option<String> {
    if event.data.trim().is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(&event.data).ok()?;
    let delta = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("delta"))?;
    let content = delta
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if content.is_empty() {
        None
    } else {
        Some(content.to_string())
    }
}

/// The failure a streaming frame reports in its body, if it does.
fn stream_error(event: &SseEvent) -> Option<String> {
    let value: Value = serde_json::from_str(&event.data).ok()?;
    let error = value.get("error")?;
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("The provider reported a streaming error");
    Some(message.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::llm::catalog::ProviderKind;
    use crate::core::llm::LlmPurpose;

    fn target() -> ProviderTarget {
        ProviderTarget {
            provider_id: "deepseek".to_string(),
            kind: ProviderKind::OpenaiCompat,
            base_url: "https://api.deepseek.com/v1".to_string(),
            api_key: Some("sk-test".to_string()),
            model: "deepseek-chat".to_string(),
        }
    }

    fn request() -> CompletionRequest {
        CompletionRequest {
            purpose: LlmPurpose::Assistant,
            messages: vec![
                LlmMessage {
                    role: LlmRole::System,
                    content: "Be brief".to_string(),
                },
                LlmMessage {
                    role: LlmRole::User,
                    content: "Hello".to_string(),
                },
            ],
            temperature: Some(0.2),
            max_tokens: Some(64),
            provider_override: None,
            model_override: None,
        }
    }

    #[test]
    fn body_carries_model_messages_and_options() {
        let body = chat_body(&target(), &request(), true);
        assert_eq!(body["model"], "deepseek-chat");
        assert_eq!(body["stream"], true);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][1]["content"], "Hello");
        let temperature = body["temperature"].as_f64().unwrap();
        assert!(
            (temperature - 0.2).abs() < 1e-6,
            "temperature: {temperature}"
        );
        assert_eq!(body["max_tokens"], 64);
        assert_eq!(body["stream_options"]["include_usage"], true);
    }

    #[test]
    fn non_streaming_answer_is_read() {
        let value = json!({
            "model": "deepseek-chat-2026",
            "choices": [{ "message": { "role": "assistant", "content": "Hi there" } }],
            "usage": { "prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5 }
        });
        assert_eq!(message_text(&value), "Hi there");
        assert_eq!(answered_model(&value, &target()), "deepseek-chat-2026");
        assert_eq!(usage_of(&value).unwrap().total_tokens, Some(5));
    }

    #[test]
    fn streaming_frames_yield_deltas_and_errors() {
        let delta = SseEvent {
            name: None,
            data: r#"{"choices":[{"delta":{"content":"Hel"}}]}"#.to_string(),
        };
        assert_eq!(stream_delta(&delta).as_deref(), Some("Hel"));
        let reasoning = SseEvent {
            name: None,
            data: r#"{"choices":[{"delta":{"reasoning_content":"think"}}]}"#.to_string(),
        };
        assert!(stream_delta(&reasoning).is_none());
        let usage_only = SseEvent {
            name: None,
            data: r#"{"choices":[],"usage":{"total_tokens":4}}"#.to_string(),
        };
        assert!(stream_delta(&usage_only).is_none());
        let failed = SseEvent {
            name: None,
            data: r#"{"error":{"message":"upstream exploded"}}"#.to_string(),
        };
        assert_eq!(stream_error(&failed).as_deref(), Some("upstream exploded"));
    }
}
