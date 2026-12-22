//! Portable BYOK AI request/response shaping shared by the native ports.
//!
//! This module stays offline: it only routes `?` queries, validates the
//! OpenAI-compatible endpoint, builds the chat-completion body and parses the
//! response. Native clients perform the HTTP request asynchronously and own
//! the API key (environment or OS secure storage), so secrets never cross the
//! shared core or the C ABI and never appear in errors or logs.

use serde::Deserialize;
use serde_json::{json, Value};

pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_MODEL: &str = "gpt-4o-mini";
/// Maximum accepted response body / answer size (256 KiB).
pub const MAX_AI_BYTES: usize = 256 * 1024;
/// Maximum provider error body inspected for bounded failure diagnostics.
pub const MAX_ERROR_BODY_BYTES: usize = 8 * 1024;
/// Maximum question length after `?`.
pub const MAX_QUESTION_BYTES: usize = 64 * 1024;
pub const AI_TIMEOUT_SECS: u64 = 30;
/// Documented client identification sent only to the official OpenCode Go
/// Chat Completions endpoint. Never reused for other providers.
pub const USER_AGENT: &str = concat!("Keyriven/", env!("CARGO_PKG_VERSION"));
/// Header required by OpenCode Go for stable conversation routing/caching.
pub const GO_SESSION_HEADER: &str = "x-opencode-session";
/// Official OpenCode Go Chat Completions base URL path.
pub const OFFICIAL_GO_CHAT_BASE_PATH: &str = "/inference/go/openai/v1";
const MAX_DIAGNOSTIC_TOKEN_BYTES: usize = 64;

/// Extract the question text after `?`. Bare `?` (or whitespace) is invalid.
pub fn extract_question(query: &str) -> Option<&str> {
    let rest = query.strip_prefix('?')?.trim();
    if rest.is_empty() {
        None
    } else {
        Some(rest)
    }
}

/// Validate and normalize an OpenAI-compatible base URL. Only `http://` and
/// `https://` endpoints with a real host are accepted; whitespace, control
/// characters, embedded credentials, query strings and fragments are rejected
/// so the API key can only be sent to the configured endpoint.
pub fn normalize_base_url(base_url: &str) -> Result<String, String> {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return Err("AI base URL must not be empty".to_string());
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("AI base URL must not contain whitespace or control characters".to_string());
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err("AI base URL must start with http:// or https://".to_string());
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err("AI base URL must start with http:// or https://".to_string());
    }
    if rest.is_empty() {
        return Err("AI base URL has no valid host".to_string());
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return Err("AI base URL has no valid host".to_string());
    }
    if authority.contains('@') {
        return Err("AI base URL must not contain credentials".to_string());
    }
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        let Some(end) = bracketed.find(']') else {
            return Err("AI base URL has no valid host".to_string());
        };
        &bracketed[..end]
    } else {
        authority.split(':').next().unwrap_or("")
    };
    if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("AI base URL has no valid host".to_string());
    }
    if rest[authority_end..].contains(['?', '#']) {
        return Err("AI base URL must not include a query or fragment".to_string());
    }
    Ok(trimmed.to_string())
}

/// Whether `base_url` is the official OpenCode Go Chat Completions base URL
/// (`https://opencode.ai/inference/go/openai/v1`). Only HTTPS, the exact host
/// (optionally with port 443), no credentials/query/fragment, and that exact
/// path (with optional trailing slash) match.
pub fn is_official_go_base_url(base_url: &str) -> bool {
    let Ok(normalized) = normalize_base_url(base_url) else {
        return false;
    };
    let Some((scheme, rest)) = normalized.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') || authority.starts_with('[') {
        return false;
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => {
            if host.contains(':') || port.is_empty() {
                return false;
            }
            (host, Some(port))
        }
        None => (authority, None),
    };
    if !host.eq_ignore_ascii_case("opencode.ai") {
        return false;
    }
    if !matches!(port, None | Some("443")) {
        return false;
    }
    let tail = &rest[authority_end..];
    if tail.contains('?') || tail.contains('#') {
        return false;
    }
    tail.trim_end_matches('/') == OFFICIAL_GO_CHAT_BASE_PATH
}

/// `POST {base}/chat/completions` endpoint for a validated base URL.
pub fn chat_url(base_url: &str) -> Result<String, String> {
    let normalized = normalize_base_url(base_url)?;
    Ok(format!(
        "{}/chat/completions",
        normalized.trim_end_matches('/')
    ))
}

fn safe_error_token(value: &Value) -> Option<&str> {
    let token = value.as_str()?;
    if token.is_empty() || token.len() > MAX_DIAGNOSTIC_TOKEN_BYTES {
        return None;
    }
    if token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
    {
        Some(token)
    } else {
        None
    }
}

/// Safe, bounded failure message for a non-2xx provider response. Only short
/// machine-style `error.type` / `error.code` tokens from a bounded JSON error
/// object are included; the raw response body, provider message, API key and
/// question are never echoed.
pub fn http_error_message(status: u16, body: &str) -> String {
    let base = format!("AI provider returned HTTP {status} — check base URL, model and key");
    if body.is_empty() || body.len() > MAX_ERROR_BODY_BYTES {
        return base;
    }
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return base;
    };
    let Some(error) = value.get("error").and_then(Value::as_object) else {
        return base;
    };
    let kind = error.get("type").and_then(safe_error_token);
    let code = error.get("code").and_then(safe_error_token);
    let mut parts = Vec::new();
    if let Some(kind) = kind {
        parts.push(format!("type: {kind}"));
    }
    if let Some(code) = code {
        parts.push(format!("code: {code}"));
    }
    if parts.is_empty() {
        return base;
    }
    format!("{base} (provider error {})", parts.join(", "))
}

/// Normalize a model name. Kept bounded and free of control characters.
pub fn normalize_model(model: &str) -> Result<String, String> {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return Err("AI model must not be empty".to_string());
    }
    if trimmed.len() > 200 || trimmed.chars().any(|c| c.is_control()) {
        return Err("AI model is invalid".to_string());
    }
    Ok(trimmed.to_string())
}

/// OpenAI-compatible chat-completion request body. Matches the Linux desktop
/// prompt so every Keyriven front end asks the provider in the same shape.
pub fn request_body(model: &str, question: &str) -> Value {
    json!({
        "model": model,
        "temperature": 0.2,
        "messages": [
            {"role": "system", "content": "You are Keyriven's concise assistant inside a desktop launcher. Answer briefly in plain text unless code or a list is clearly better. No markdown headings."},
            {"role": "user", "content": question}
        ]
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedAi {
    pub question: String,
    pub endpoint: String,
    pub body_json: String,
    /// True only when the request targets the official OpenCode Go Chat
    /// Completions endpoint; native clients add Go identification headers only
    /// in that case.
    pub go_endpoint: bool,
}

/// C ABI JSON request for `keyriven_core_ai_prepare`. The API key is never
/// part of this request.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareRequest {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiError {
    MissingKey,
    EmptyQuestion,
    HttpStatus(u16),
    Timeout,
    Transport,
    BadResponse(String),
    InvalidConfig(String),
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Deliberately contains no secret material and no question text.
            AiError::MissingKey => write!(
                f,
                "No AI API key: set KEYRIVEN_AI_API_KEY in the environment or add one in Settings (Keyriven never stores it in plaintext)"
            ),
            AiError::EmptyQuestion => write!(f, "Type a question after '?', then press Enter"),
            AiError::HttpStatus(code) => {
                write!(
                    f,
                    "AI provider returned HTTP {code} — check base URL, model and key"
                )
            }
            AiError::Timeout => write!(f, "AI request failed: timed out after 30s"),
            AiError::Transport => write!(f, "AI request failed: could not reach provider"),
            AiError::BadResponse(msg) => write!(f, "Unexpected AI response: {msg}"),
            AiError::InvalidConfig(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for AiError {}

/// Validate one submitted `?` query and build the request endpoint/body. The
/// API key is intentionally not an input and never appears in the result.
pub fn prepare(query: &str, base_url: &str, model: &str) -> Result<PreparedAi, AiError> {
    let question = extract_question(query).ok_or(AiError::EmptyQuestion)?;
    if question.len() > MAX_QUESTION_BYTES {
        return Err(AiError::InvalidConfig(
            "AI question is too long (limit 64 KiB)".to_string(),
        ));
    }
    let base_url = if base_url.trim().is_empty() {
        DEFAULT_BASE_URL
    } else {
        base_url
    };
    let model = if model.trim().is_empty() {
        DEFAULT_MODEL
    } else {
        model
    };
    let endpoint = chat_url(base_url).map_err(AiError::InvalidConfig)?;
    let model = normalize_model(model).map_err(AiError::InvalidConfig)?;
    let body = request_body(&model, question);
    let body_json = serde_json::to_string(&body)
        .map_err(|_| AiError::InvalidConfig("Could not encode AI request".to_string()))?;
    Ok(PreparedAi {
        question: question.to_string(),
        endpoint,
        body_json,
        go_endpoint: is_official_go_base_url(base_url),
    })
}

/// Parse an OpenAI-compatible chat-completion response body. Errors are fixed,
/// bounded categories and never include the body, the question or any secret.
pub fn parse_answer(body: &str) -> Result<String, AiError> {
    if body.len() > MAX_AI_BYTES {
        return Err(AiError::BadResponse("response is too large".to_string()));
    }
    let parsed: Value = serde_json::from_str(body)
        .map_err(|_| AiError::BadResponse("not a chat completion".to_string()))?;
    let choices = parsed
        .get("choices")
        .and_then(Value::as_array)
        .ok_or_else(|| AiError::BadResponse("no choices in response".to_string()))?;
    let content = choices
        .first()
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .ok_or_else(|| AiError::BadResponse("missing assistant message content".to_string()))?
        .trim();
    if content.is_empty() {
        return Err(AiError::BadResponse("empty answer".to_string()));
    }
    Ok(content.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_only_non_empty_questions() {
        assert_eq!(extract_question("? what is 2+2"), Some("what is 2+2"));
        assert_eq!(extract_question("?   spaced   "), Some("spaced"));
        assert_eq!(extract_question("?"), None);
        assert_eq!(extract_question("?   "), None);
        assert_eq!(extract_question("what is 2+2"), None);
    }

    #[test]
    fn validates_endpoint_and_builds_chat_url() {
        assert_eq!(
            chat_url("https://api.example.com/v1/").unwrap(),
            "https://api.example.com/v1/chat/completions"
        );
        assert_eq!(
            chat_url("http://127.0.0.1:1234/v1").unwrap(),
            "http://127.0.0.1:1234/v1/chat/completions"
        );
        assert!(chat_url("ftp://example.com/v1").is_err());
        assert!(chat_url("https://user:pass@example.com/v1").is_err());
        assert!(chat_url("https://exa mple.com/v1").is_err());
        assert!(chat_url("https://").is_err());
        assert!(chat_url("https://example.com/v1?x=1").is_err());
        assert!(chat_url("https://example.com/v1#frag").is_err());
    }

    #[test]
    fn scopes_official_go_endpoint_exactly() {
        assert!(is_official_go_base_url(
            "https://opencode.ai/inference/go/openai/v1"
        ));
        assert!(is_official_go_base_url(
            "https://opencode.ai/inference/go/openai/v1/"
        ));
        assert!(is_official_go_base_url(
            "https://OPENCODE.AI:443/inference/go/openai/v1"
        ));

        for other in [
            "http://opencode.ai/inference/go/openai/v1",
            "https://opencode.ai.evil.example/inference/go/openai/v1",
            "https://evil.example/opencode.ai/inference/go/openai/v1",
            "https://user@opencode.ai/inference/go/openai/v1",
            "https://opencode.ai:8443/inference/go/openai/v1",
            "https://opencode.ai/inference/go/openai/v2",
            "https://opencode.ai/inference/go/openai/v1/chat/completions",
            "https://opencode.ai/inference/pay-as-you-go/openai/v1",
            "https://api.openai.com/v1",
            "not a url",
        ] {
            assert!(!is_official_go_base_url(other), "unexpected match: {other}");
        }

        let prepared = prepare(
            "? hi",
            "https://opencode.ai/inference/go/openai/v1",
            "deepseek-v4.1-flash",
        )
        .unwrap();
        assert!(prepared.go_endpoint);
        assert!(
            !prepare("? hi", "https://api.example.com/v1", "m")
                .unwrap()
                .go_endpoint
        );
    }

    #[test]
    fn http_failure_diagnostics_are_bounded_and_never_echo_body_text() {
        let body = r#"{"type":"error","error":{"type":"invalid_request_error","code":"missing_required_parameter","message":"secret question test-key-do-not-leak arbitrary response text"}}"#;
        let message = http_error_message(400, body);
        assert!(message.contains("HTTP 400"));
        assert!(message.contains("type: invalid_request_error"));
        assert!(message.contains("code: missing_required_parameter"));
        assert!(message.len() < 256);
        assert!(!message.contains("secret question"));
        assert!(!message.contains("test-key-do-not-leak"));
        assert!(!message.contains("arbitrary response text"));

        let string_error = http_error_message(401, r#"{"error":"bad key secret question"}"#);
        assert_eq!(
            string_error,
            "AI provider returned HTTP 401 — check base URL, model and key"
        );
        let unsafe_token = http_error_message(
            400,
            r#"{"error":{"type":"bad token with spaces","code":"x"}}"#,
        );
        assert!(!unsafe_token.contains("bad token"));
        assert!(unsafe_token.contains("code: x"));
        assert_eq!(
            http_error_message(400, &"x".repeat(MAX_ERROR_BODY_BYTES + 1)),
            "AI provider returned HTTP 400 — check base URL, model and key"
        );
    }

    #[test]
    fn prepare_matches_linux_body_and_requires_question() {
        let prepared = prepare("? what is 2+2?", "https://api.example.com/v1/", "m").unwrap();
        assert_eq!(prepared.question, "what is 2+2?");
        assert_eq!(
            prepared.endpoint,
            "https://api.example.com/v1/chat/completions"
        );
        let body: Value = serde_json::from_str(&prepared.body_json).unwrap();
        assert_eq!(body["model"], "m");
        assert_eq!(body["temperature"], 0.2);
        assert_eq!(body["messages"][1]["role"], "user");
        assert_eq!(body["messages"][1]["content"], "what is 2+2?");
        assert!(body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("concise assistant"));

        assert_eq!(
            prepare("?", "https://api.example.com/v1", "m").unwrap_err(),
            AiError::EmptyQuestion
        );
        assert!(matches!(
            prepare("? hi", "not a url", "m").unwrap_err(),
            AiError::InvalidConfig(_)
        ));
        assert!(matches!(
            prepare("? hi", "https://api.example.com/v1", &"x".repeat(201)).unwrap_err(),
            AiError::InvalidConfig(_)
        ));
    }

    #[test]
    fn prepare_defaults_when_settings_are_empty() {
        let prepared = prepare("? hi", "", "").unwrap();
        assert_eq!(
            prepared.endpoint,
            "https://api.openai.com/v1/chat/completions"
        );
        let body: Value = serde_json::from_str(&prepared.body_json).unwrap();
        assert_eq!(body["model"], DEFAULT_MODEL);
    }

    #[test]
    fn parses_openai_shape_and_bounds_errors_without_echoing_body() {
        let body = r#"{"choices":[{"message":{"role":"assistant","content":"  hello  "}}]}"#;
        assert_eq!(parse_answer(body).unwrap(), "hello");
        assert!(matches!(parse_answer("{}"), Err(AiError::BadResponse(_))));
        assert!(matches!(
            parse_answer("not json secret-question"),
            Err(AiError::BadResponse(msg)) if !msg.contains("secret-question")
        ));
        assert!(matches!(
            parse_answer(r#"{"choices":"secret-question test-key"}"#),
            Err(AiError::BadResponse(msg))
                if !msg.contains("secret-question") && !msg.contains("test-key")
        ));
        assert!(matches!(
            parse_answer(r#"{"choices":[{"message":{"content":123}}]}"#),
            Err(AiError::BadResponse(_))
        ));
        assert!(matches!(
            parse_answer(r#"{"choices":[]}"#),
            Err(AiError::BadResponse(_))
        ));
        let huge = "x".repeat(MAX_AI_BYTES + 1);
        assert_eq!(
            parse_answer(&huge).unwrap_err(),
            AiError::BadResponse("response is too large".to_string())
        );
        assert!(!AiError::MissingKey.to_string().contains("key-"));
    }
}
