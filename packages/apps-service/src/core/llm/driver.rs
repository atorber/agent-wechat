//! Shared HTTP plumbing for the BYOK provider drivers: request timeouts, error
//! mapping and Server-Sent Events reading.

use crate::core::{error::ApiError, llm::catalog::ProviderKind};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::{future::Future, time::Duration};

/// How long one provider request may take before it is abandoned. It stays
/// below the 45 s the desktop proxy allows for a connection test.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Why one provider call failed, in a form the settings screen can show.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LlmErrorCode {
    /// No enabled provider is configured, or the stored key cannot be read.
    Unconfigured,
    /// The provider rejected the API key.
    Unauthorized,
    /// The provider refused the request because of its rate limit.
    RateLimited,
    /// The provider did not answer in time.
    Timeout,
    /// The provider could not be reached at all.
    Network,
    /// The provider rejected the request itself.
    BadRequest,
    /// The provider failed while answering.
    Provider,
    /// The answer could not be read as the provider's documented format.
    InvalidResponse,
}

impl LlmErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unconfigured => "unconfigured",
            Self::Unauthorized => "unauthorized",
            Self::RateLimited => "rate_limited",
            Self::Timeout => "timeout",
            Self::Network => "network",
            Self::BadRequest => "bad_request",
            Self::Provider => "provider_error",
            Self::InvalidResponse => "invalid_response",
        }
    }
}

/// One failed provider call: a stable code and a message for the user.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmError {
    pub code: LlmErrorCode,
    pub message: String,
}

impl LlmError {
    pub fn new(code: LlmErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn unconfigured(message: impl Into<String>) -> Self {
        Self::new(LlmErrorCode::Unconfigured, message)
    }
}

impl From<LlmError> for ApiError {
    fn from(error: LlmError) -> Self {
        ApiError::unavailable(error.message)
    }
}

/// Everything one driver needs to call one provider with one model.
#[derive(Clone)]
pub struct ProviderTarget {
    pub provider_id: String,
    pub kind: ProviderKind,
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
}

impl std::fmt::Debug for ProviderTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderTarget")
            .field("provider_id", &self.provider_id)
            .field("kind", &self.kind)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("model", &self.model)
            .finish()
    }
}

/// Builds the client used for one-shot calls: the whole exchange, body
/// included, must finish inside `timeout`. TLS comes from rustls, never OpenSSL.
pub fn http_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .expect("the default reqwest client configuration is valid")
}

/// Builds the client used for streaming calls. A stream may legitimately run
/// for minutes, so only connecting and each individual read are bounded.
pub fn stream_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(timeout)
        .read_timeout(timeout)
        .build()
        .expect("the default reqwest client configuration is valid")
}

/// Joins a base URL and a path without doubling the separator.
pub fn join_url(base: &str, path: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    if base.ends_with(path) {
        return base.to_string();
    }
    format!("{base}{path}")
}

/// Maps a transport failure to the code the settings screen shows.
pub fn map_send_error(error: &reqwest::Error) -> LlmError {
    map_send_error_within(error, REQUEST_TIMEOUT)
}

/// [`map_send_error`] for a call that was given `timeout` to answer in.
pub fn map_send_error_within(error: &reqwest::Error, timeout: Duration) -> LlmError {
    if error.is_timeout() {
        LlmError::new(
            LlmErrorCode::Timeout,
            format!(
                "The provider did not answer within {} seconds",
                timeout.as_secs().max(1)
            ),
        )
    } else if error.is_connect() {
        LlmError::new(
            LlmErrorCode::Network,
            format!("The provider could not be reached: {error}"),
        )
    } else {
        LlmError::new(
            LlmErrorCode::Network,
            format!("The request to the provider failed: {error}"),
        )
    }
}

/// Maps a non-success status to an error, keeping the provider's own message.
pub fn error_for_status(status: reqwest::StatusCode, body: &str) -> LlmError {
    let detail = provider_message(body);
    let code = match status.as_u16() {
        401 | 403 => LlmErrorCode::Unauthorized,
        429 => LlmErrorCode::RateLimited,
        400 | 404 | 422 => LlmErrorCode::BadRequest,
        _ => LlmErrorCode::Provider,
    };
    let lead = match code {
        LlmErrorCode::Unauthorized => "The provider rejected the API key",
        LlmErrorCode::RateLimited => "The provider rate limit was reached",
        LlmErrorCode::BadRequest => "The provider rejected the request",
        _ => "The provider failed while answering",
    };
    let message = if detail.is_empty() {
        format!("{lead} (HTTP {}).", status.as_u16())
    } else {
        format!("{lead} (HTTP {}): {detail}", status.as_u16())
    };
    LlmError::new(code, message)
}

/// Reads the provider's own error text out of a JSON error body, or falls back
/// to a short excerpt of the raw body.
fn provider_message(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        let nested = value
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(|message| message.as_str());
        let flat = value.get("message").and_then(|message| message.as_str());
        if let Some(message) = nested.or(flat) {
            return truncate_chars(message, 400);
        }
    }
    truncate_chars(trimmed, 200)
}

/// Keeps at most `max_chars` characters of `text`, adding an ellipsis when cut.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// One Server-Sent Event of a streaming response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SseEvent {
    pub name: Option<String>,
    pub data: String,
}

/// Reads the SSE frames of a streaming response, handing each one to
/// `on_event`. The callback returns `Ok(false)` to stop reading early.
pub async fn read_sse<F, Fut>(response: reqwest::Response, mut on_event: F) -> Result<(), LlmError>
where
    F: FnMut(SseEvent) -> Fut + Send,
    Fut: Future<Output = Result<bool, LlmError>> + Send,
{
    let mut stream = response.bytes_stream();
    let mut buffer: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| map_send_error(&error))?;
        buffer.extend_from_slice(&chunk);
        while let Some((frame, rest)) = take_sse_frame(&buffer) {
            buffer = rest;
            if let Some(event) = parse_sse_frame(&frame) {
                if !on_event(event).await? {
                    return Ok(());
                }
            }
        }
    }
    if let Some(event) = parse_sse_frame(&buffer) {
        on_event(event).await?;
    }
    Ok(())
}

/// Splits the first complete SSE frame off `buffer`, if there is one.
fn take_sse_frame(buffer: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let plain = find_subslice(buffer, b"\n\n");
    let crlf = find_subslice(buffer, b"\r\n\r\n");
    let (index, width) = match (plain, crlf) {
        (Some(a), Some(b)) if b < a => (b, 4),
        (Some(a), _) => (a, 2),
        (None, Some(b)) => (b, 4),
        (None, None) => return None,
    };
    Some((buffer[..index].to_vec(), buffer[index + width..].to_vec()))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Parses one SSE frame: its `event:` name and its joined `data:` lines.
fn parse_sse_frame(frame: &[u8]) -> Option<SseEvent> {
    let text = String::from_utf8_lossy(frame);
    let mut name = None;
    let mut data = String::new();
    let mut seen = false;
    for raw_line in text.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        let Some((field, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => name = Some(value.to_string()),
            "data" => {
                seen = true;
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(value);
            }
            _ => {}
        }
    }
    if !seen {
        return None;
    }
    Some(SseEvent { name, data })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_join_without_doubling_separators() {
        assert_eq!(
            join_url("https://api.deepseek.com/v1/", "/chat/completions"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(
            join_url(
                "https://api.openai.com/v1/chat/completions",
                "/chat/completions"
            ),
            "https://api.openai.com/v1/chat/completions"
        );
    }

    #[test]
    fn statuses_map_to_stable_codes() {
        let unauthorized = error_for_status(reqwest::StatusCode::UNAUTHORIZED, "");
        assert_eq!(unauthorized.code, LlmErrorCode::Unauthorized);
        assert!(unauthorized.message.contains("401"));

        let limited = error_for_status(
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            r#"{"error":{"message":"slow down"}}"#,
        );
        assert_eq!(limited.code, LlmErrorCode::RateLimited);
        assert!(limited.message.contains("slow down"));

        let failed = error_for_status(reqwest::StatusCode::INTERNAL_SERVER_ERROR, "boom");
        assert_eq!(failed.code, LlmErrorCode::Provider);
        assert!(failed.message.contains("boom"));
    }

    #[test]
    fn frames_split_and_parse() {
        let buffer = b"event: delta\ndata: {\"a\":1}\n\ndata: [DONE]\n\n".to_vec();
        let (first, rest) = take_sse_frame(&buffer).unwrap();
        let event = parse_sse_frame(&first).unwrap();
        assert_eq!(event.name.as_deref(), Some("delta"));
        assert_eq!(event.data, "{\"a\":1}");
        let (second, rest) = take_sse_frame(&rest).unwrap();
        assert_eq!(parse_sse_frame(&second).unwrap().data, "[DONE]");
        assert!(take_sse_frame(&rest).is_none());
        assert!(parse_sse_frame(b": keep-alive comment").is_none());
    }

    #[test]
    fn truncation_counts_characters() {
        assert_eq!(truncate_chars("short", 10), "short");
        assert_eq!(truncate_chars("一二三四五", 3), "一二三…");
    }

    #[test]
    fn provider_target_debug_redacts_api_key() {
        let target = ProviderTarget {
            provider_id: "p1".into(),
            kind: ProviderKind::OpenaiCompat,
            base_url: "https://api.example.invalid/v1".into(),
            api_key: Some("sk-secret-value".into()),
            model: "model-a".into(),
        };
        let rendered = format!("{target:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("sk-secret-value"));
        assert!(format!(
            "{:?}",
            ProviderTarget {
                api_key: None,
                ..target
            }
        )
        .contains("None"));
    }
}
