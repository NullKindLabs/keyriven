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
/// Maximum question length after `?`.
pub const MAX_QUESTION_BYTES: usize = 64 * 1024;
pub const AI_TIMEOUT_SECS: u64 = 30;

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

/// `POST {base}/chat/completions` endpoint for a validated base URL.
pub fn chat_url(base_url: &str) -> Result<String, String> {
    let normalized = normalize_base_url(base_url)?;
    Ok(format!(
        "{}/chat/completions",
        normalized.trim_end_matches('/')
    ))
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
    })
}

#[derive(Debug, Deserialize)]
struct ChatResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatMessage,
}

#[derive(Debug, Deserialize)]
struct ChatMessage {
    content: String,
}

/// Parse an OpenAI-compatible chat-completion response body. Errors never
/// include the body, the question or any secret.
pub fn parse_answer(body: &str) -> Result<String, AiError> {
    if body.len() > MAX_AI_BYTES {
        return Err(AiError::BadResponse("response is too large".to_string()));
    }
    let parsed: ChatResponse = serde_json::from_str(body)
        .map_err(|e| AiError::BadResponse(format!("not a chat completion ({e})")))?;
    let content = parsed
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| AiError::BadResponse("no choices in response".to_string()))?
        .message
        .content
        .trim()
        .to_string();
    if content.is_empty() {
        return Err(AiError::BadResponse("empty answer".to_string()));
    }
    Ok(content)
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
