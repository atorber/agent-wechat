//! The Anthropic Messages API driver, used by Claude and every Anthropic-
//! compatible gateway.

use super::driver::{
    error_for_status, http_client, join_url, map_send_error_within, read_sse, stream_client,
    LlmError, LlmErrorCode, ProviderTarget, SseEvent, REQUEST_TIMEOUT,
};
use crate::core::llm::{CompletionRequest, CompletionResponse, LlmRole, LlmStreamChunk, LlmUsage};
use reqwest::{header, RequestBuilder, Response};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::mpsc;

const MESSAGES_PATH: &str = "/v1/messages";
const API_VERSION: &str = "2023-06-01";
/// Anthropic requires `max_tokens`; this is used when a caller sets none.
const DEFAULT_MAX_TOKENS: u32 = 4096;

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
    let body = messages_body(target, req, false);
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
    let text = text_blocks(&value);
    if text.is_empty() {
        return Err(LlmError::new(
            LlmErrorCode::InvalidResponse,
            "The provider answered without any text content",
        ));
    }
    Ok(CompletionResponse {
        text,
        provider: target.provider_id.clone(),
        model: answered_model(&value, target),
        usage: usage_of(&value),
    })
}

/// Starts one streaming completion, forwarding every text delta to `tx` until
/// the provider sends `message_stop` or the stream ends.
pub async fn stream(
    target: &ProviderTarget,
    req: &CompletionRequest,
    tx: mpsc::UnboundedSender<LlmStreamChunk>,
) -> Result<(), LlmError> {
    let body = messages_body(target, req, true);
    let response = send(
        stream_client(REQUEST_TIMEOUT).post(url(target)).json(&body),
        target,
        REQUEST_TIMEOUT,
    )
    .await?;
    let response = ensure_success(response).await?;
    let mut failed: Option<String> = None;
    read_sse(response, |event| {
        let name = event.name.as_deref().unwrap_or_default();
        if failed.is_some() || name == "message_stop" {
            return std::future::ready(Ok(false));
        }
        if name == "error" {
            failed = Some(stream_error(&event));
            return std::future::ready(Ok(false));
        }
        if name == "content_block_delta" {
            if let Some(delta) = stream_delta(&event) {
                let _ = tx.send(LlmStreamChunk {
                    delta: Some(delta),
                    done: false,
                    error: None,
                });
            }
        }
        std::future::ready(Ok(true))
    })
    .await?;
    match failed {
        Some(message) => Err(LlmError::new(LlmErrorCode::Provider, message)),
        None => Ok(()),
    }
}

/// The Messages endpoint of `base_url`, whether or not the user already
/// included the `/v1` version segment in it.
fn url(target: &ProviderTarget) -> String {
    let base = target.base_url.trim().trim_end_matches('/');
    if base.ends_with("/v1") {
        format!("{base}/messages")
    } else {
        join_url(base, MESSAGES_PATH)
    }
}

/// Sends one request with the provider's `x-api-key` and API version headers.
async fn send(
    request: RequestBuilder,
    target: &ProviderTarget,
    timeout: Duration,
) -> Result<Response, LlmError> {
    let request = request.header("anthropic-version", API_VERSION);
    let key = target
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty());
    let request = match key {
        Some(key) => request.header("x-api-key", key),
        None => request.header(header::CONTENT_TYPE, "application/json"),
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

/// The request body of one call, in the Anthropic Messages shape: system
/// messages become the top-level `system` field, the rest the conversation.
fn messages_body(target: &ProviderTarget, req: &CompletionRequest, stream: bool) -> Value {
    let system: Vec<&str> = req
        .messages
        .iter()
        .filter(|message| message.role == LlmRole::System)
        .map(|message| message.content.as_str())
        .collect();
    let messages: Vec<Value> = req
        .messages
        .iter()
        .filter(|message| message.role != LlmRole::System)
        .map(|message| {
            let role = if message.role == LlmRole::Assistant {
                "assistant"
            } else {
                "user"
            };
            json!({ "role": role, "content": message.content })
        })
        .collect();
    let mut body = json!({
        "model": target.model,
        "max_tokens": req.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
        "messages": messages,
        "stream": stream,
    });
    if !system.is_empty() {
        body["system"] = json!(system.join("\n\n"));
    }
    if let Some(temperature) = req.temperature {
        body["temperature"] = json!(temperature.clamp(0.0, 1.0));
    }
    body
}

/// The joined text blocks of a non-streaming answer.
fn text_blocks(value: &Value) -> String {
    value
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<&str>>()
                .join("\n")
        })
        .unwrap_or_default()
        .trim()
        .to_string()
}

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
    let input = usage.get("input_tokens").and_then(Value::as_u64);
    let output = usage.get("output_tokens").and_then(Value::as_u64);
    Some(LlmUsage {
        prompt_tokens: input,
        completion_tokens: output,
        total_tokens: match (input, output) {
            (Some(input), Some(output)) => Some(input + output),
            _ => None,
        },
    })
}

/// The text of one `content_block_delta` frame, if it carries any.
fn stream_delta(event: &SseEvent) -> Option<String> {
    let value: Value = serde_json::from_str(&event.data).ok()?;
    let delta = value.get("delta")?;
    if delta.get("type").and_then(Value::as_str) != Some("text_delta") {
        return None;
    }
    let text = delta
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

/// The message of one `error` frame of a stream.
fn stream_error(event: &SseEvent) -> String {
    serde_json::from_str::<Value>(&event.data)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "The provider reported a streaming error".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::llm::catalog::ProviderKind;
    use crate::core::llm::{LlmMessage, LlmPurpose};

    fn target() -> ProviderTarget {
        ProviderTarget {
            provider_id: "anthropic".to_string(),
            kind: ProviderKind::Anthropic,
            base_url: "https://api.anthropic.com".to_string(),
            api_key: Some("sk-ant-test".to_string()),
            model: "claude-sonnet-4".to_string(),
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
                LlmMessage {
                    role: LlmRole::Assistant,
                    content: "Hi".to_string(),
                },
            ],
            temperature: Some(1.7),
            max_tokens: None,
            provider_override: None,
            model_override: None,
        }
    }

    #[test]
    fn body_separates_system_from_the_conversation() {
        let body = messages_body(&target(), &request(), true);
        assert_eq!(body["model"], "claude-sonnet-4");
        assert_eq!(body["system"], "Be brief");
        assert_eq!(body["max_tokens"], DEFAULT_MAX_TOKENS);
        assert_eq!(body["messages"].as_array().unwrap().len(), 2);
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][1]["role"], "assistant");
        assert_eq!(body["temperature"], 1.0);
        assert_eq!(body["stream"], true);
    }

    #[test]
    fn url_tolerates_a_base_that_already_has_the_version() {
        let mut with_version = target();
        with_version.base_url = "https://gateway.example/v1/".to_string();
        assert_eq!(url(&with_version), "https://gateway.example/v1/messages");
        assert_eq!(url(&target()), "https://api.anthropic.com/v1/messages");
    }

    #[test]
    fn non_streaming_answer_is_read() {
        let value = json!({
            "model": "claude-sonnet-4-20260101",
            "content": [
                { "type": "thinking", "thinking": "hidden" },
                { "type": "text", "text": "Hello there" }
            ],
            "usage": { "input_tokens": 4, "output_tokens": 3 }
        });
        assert_eq!(text_blocks(&value), "Hello there");
        assert_eq!(
            answered_model(&value, &target()),
            "claude-sonnet-4-20260101"
        );
        assert_eq!(usage_of(&value).unwrap().total_tokens, Some(7));
    }

    #[test]
    fn streaming_frames_yield_text_deltas_only() {
        let delta = SseEvent {
            name: Some("content_block_delta".to_string()),
            data: r#"{"delta":{"type":"text_delta","text":"Hel"}}"#.to_string(),
        };
        assert_eq!(stream_delta(&delta).as_deref(), Some("Hel"));
        let thinking = SseEvent {
            name: Some("content_block_delta".to_string()),
            data: r#"{"delta":{"type":"thinking_delta","thinking":"hmm"}}"#.to_string(),
        };
        assert!(stream_delta(&thinking).is_none());
        let failed = SseEvent {
            name: Some("error".to_string()),
            data: r#"{"error":{"message":"overloaded"}}"#.to_string(),
        };
        assert_eq!(stream_error(&failed), "overloaded");
    }
}
