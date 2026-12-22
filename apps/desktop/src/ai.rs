//! BYOK AI questions, handled entirely on the desktop side.
//!
//! Contract: only on explicit submission (Enter on a `?` query), never
//! while typing, never forwarded to the engine, and the key comes from
//! the environment (`KEYRIVEN_AI_API_KEY`, then `OPENAI_API_KEY`) — never
//! from disk, never
//! logged, never included in history (Keyriven keeps no query history at
//! all). The provider endpoint is OpenAI-compatible:
//! `POST {base}/chat/completions`.

use crate::settings::Settings;
use serde_json::Value;
use std::fmt::Write as _;
use std::sync::OnceLock;
use std::time::Duration;

/// Response size bound for AI answers.
pub const MAX_AI_BYTES: u64 = 256 * 1024;
/// Provider error bodies larger than this are not inspected for diagnostics.
pub const MAX_ERROR_BODY_BYTES: u64 = 8 * 1024;
pub const AI_TIMEOUT: Duration = Duration::from_secs(30);
/// Documented client identification sent only to the official OpenCode Go
/// Chat Completions endpoint.
pub const USER_AGENT: &str = concat!("Keyriven/", env!("CARGO_PKG_VERSION"));
/// Header required by OpenCode Go for stable conversation routing/caching.
pub const GO_SESSION_HEADER: &str = "x-opencode-session";
pub const OFFICIAL_GO_CHAT_BASE_PATH: &str = "/inference/go/openai/v1";
const MAX_DIAGNOSTIC_TOKEN_BYTES: usize = 64;

/// Generation counter for in-flight AI requests. Every query change and
/// every hide invalidates ([`AiTracker::invalidate`]); submitting begins a
/// new generation. A result (or error) arriving for an old generation is
/// stale and must be dropped — it must neither be shown nor clear a newer
/// pending request. Pure and thread-free so the invalidation policy is
/// unit-testable without GTK.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AiTracker {
    generation: u64,
    pending: Option<u64>,
}

impl AiTracker {
    pub fn new() -> AiTracker {
        AiTracker::default()
    }

    fn next_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.generation = 1;
        }
        self.generation
    }

    /// Begin a request. Returns its generation; tag the eventual
    /// `(generation, result)` message with it.
    pub fn begin(&mut self) -> u64 {
        let generation = self.next_generation();
        self.pending = Some(generation);
        generation
    }

    /// Invalidate any in-flight request (query changed, launcher hidden).
    pub fn invalidate(&mut self) {
        let _ = self.next_generation();
        self.pending = None;
    }

    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether `generation` is still the live request.
    pub fn is_current(&self, generation: u64) -> bool {
        self.pending == Some(generation) && generation == self.generation
    }

    /// Complete `generation`. Returns `true` only if it was current (its
    /// result may be shown); a stale completion returns `false` and leaves
    /// any newer pending request untouched.
    pub fn complete(&mut self, generation: u64) -> bool {
        if self.is_current(generation) {
            self.pending = None;
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone)]
pub struct AiConfig {
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

impl AiConfig {
    /// Settings provide base URL/model; environment provides overrides and
    /// the key. `KEYRIVEN_AI_BASE_URL` / `KEYRIVEN_AI_MODEL` win over
    /// settings. For the key, `KEYRIVEN_AI_API_KEY` wins over
    /// `OPENAI_API_KEY`.
    pub fn from_settings(settings: &Settings) -> AiConfig {
        let key = non_empty_env("KEYRIVEN_AI_API_KEY").or_else(|| non_empty_env("OPENAI_API_KEY"));
        AiConfig {
            base_url: non_empty_env("KEYRIVEN_AI_BASE_URL")
                .unwrap_or_else(|| settings.ai_base_url.clone()),
            model: non_empty_env("KEYRIVEN_AI_MODEL").unwrap_or_else(|| settings.ai_model.clone()),
            api_key: key,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiError {
    MissingKey,
    EmptyQuestion,
    /// HTTP status plus a safe, bounded diagnostic message (never the raw body).
    HttpStatus(u16, String),
    Transport(String),
    BadResponse(String),
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Deliberately contains no secret material and no question text.
            AiError::MissingKey => write!(
                f,
                "No AI API key: set KEYRIVEN_AI_API_KEY in the environment (Keyriven never stores it)"
            ),
            AiError::EmptyQuestion => write!(f, "Type a question after '?', then press Enter"),
            AiError::HttpStatus(_, diagnostic) => write!(f, "{diagnostic}"),
            AiError::Transport(msg) => write!(f, "AI request failed: {msg}"),
            AiError::BadResponse(msg) => write!(f, "Unexpected AI response: {msg}"),
        }
    }
}

impl std::error::Error for AiError {}

/// Whether `base_url` is exactly the official OpenCode Go Chat Completions
/// base URL (`https://opencode.ai/inference/go/openai/v1`). Only HTTPS, the
/// exact host (optionally with port 443), no credentials/query/fragment, and
/// that exact path (with optional trailing slash) match.
pub fn is_official_go_endpoint(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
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

fn generate_opaque_session_id() -> String {
    let mut bytes = [0u8; 16];
    let read_ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut file| {
            use std::io::Read;
            file.read_exact(&mut bytes)
        })
        .is_ok();
    if !read_ok {
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        for (index, chunk) in bytes.chunks_mut(8).enumerate() {
            let mut hasher = RandomState::new().build_hasher();
            hasher.write_u64(now);
            hasher.write_u64(counter);
            hasher.write_u64(index as u64);
            chunk.copy_from_slice(&hasher.finish().to_le_bytes());
        }
    }
    let mut id = String::with_capacity(32);
    for byte in bytes {
        let _ = write!(id, "{byte:02x}");
    }
    id
}

/// Opaque, random session identifier for the current app session/conversation
/// boundary. Generated once per process, never persisted or logged.
pub fn go_session_id() -> &'static str {
    static SESSION_ID: OnceLock<String> = OnceLock::new();
    SESSION_ID.get_or_init(generate_opaque_session_id)
}

/// Headers required by the official OpenCode Go endpoint, or `None` for every
/// other provider (including lookalike hosts and non-HTTPS URLs).
pub fn go_headers(base_url: &str) -> Option<[(&'static str, &'static str); 2]> {
    if !is_official_go_endpoint(base_url) {
        return None;
    }
    Some([
        ("User-Agent", USER_AGENT),
        (GO_SESSION_HEADER, go_session_id()),
    ])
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
/// object are included; raw response text, provider messages, keys and
/// questions are never echoed.
pub fn http_error_message(status: u16, body: &str) -> String {
    let base = format!("AI provider returned HTTP {status} — check base URL, model and key");
    if body.is_empty() || body.len() as u64 > MAX_ERROR_BODY_BYTES {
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

pub fn chat_url(base_url: &str) -> String {
    format!("{}/chat/completions", base_url.trim_end_matches('/'))
}

pub fn request_body(model: &str, question: &str) -> serde_json::Value {
    serde_json::json!({
        "model": model,
        "temperature": 0.2,
        "messages": [
            {"role": "system", "content": "You are Keyriven's concise assistant inside a desktop launcher. Answer briefly in plain text unless code or a list is clearly better. No markdown headings."},
            {"role": "user", "content": question}
        ]
    })
}

/// Parse an OpenAI-compatible chat-completion response body. Errors are fixed,
/// bounded categories and never include response text, the key or the question.
pub fn parse_answer(body: &str) -> Result<String, AiError> {
    if body.len() as u64 > MAX_AI_BYTES {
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

/// Ask the provider. Blocking — call this from a worker thread only.
/// Never logs the key or the question. Redirects are not followed.
pub fn ask(config: &AiConfig, question: &str) -> Result<String, AiError> {
    let question = question.trim();
    if question.is_empty() {
        return Err(AiError::EmptyQuestion);
    }
    let Some(key) = config.api_key.as_deref() else {
        return Err(AiError::MissingKey);
    };
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(AI_TIMEOUT))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut request = agent
        .post(&chat_url(&config.base_url))
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json");
    if let Some(headers) = go_headers(&config.base_url) {
        for (name, value) in headers {
            request = request.header(name, value);
        }
    }
    let mut response = request
        .send_json(request_body(&config.model, question))
        .map_err(|e| match e {
            ureq::Error::StatusCode(code) => {
                AiError::HttpStatus(code, http_error_message(code, ""))
            }
            ureq::Error::Timeout(_) => AiError::Transport("timed out after 30s".to_string()),
            _ => AiError::Transport("could not reach provider".to_string()),
        })?;
    let status = response.status().as_u16();
    if !(200..=299).contains(&status) {
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_ERROR_BODY_BYTES)
            .read_to_string()
            .unwrap_or_default();
        return Err(AiError::HttpStatus(
            status,
            http_error_message(status, &body),
        ));
    }
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_AI_BYTES)
        .read_to_string()
        .map_err(|e| match e {
            ureq::Error::BodyExceedsLimit(_) => {
                AiError::BadResponse("response is too large".to_string())
            }
            _ => AiError::BadResponse("could not read response".to_string()),
        })?;
    parse_answer(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> AiConfig {
        AiConfig {
            base_url: "https://api.example.com/v1/".to_string(),
            model: "m".to_string(),
            api_key: Some("test-key-not-real".to_string()),
        }
    }

    #[test]
    fn url_and_body_shape() {
        assert_eq!(
            chat_url("https://api.example.com/v1/"),
            "https://api.example.com/v1/chat/completions"
        );
        let body = request_body("m", "hi");
        assert_eq!(body["model"], "m");
        assert_eq!(body["messages"][1]["content"], "hi");
        assert_eq!(body["messages"][1]["role"], "user");
    }

    #[test]
    fn parse_openai_shape() {
        let body = r#"{"choices":[{"message":{"role":"assistant","content":"  hello  "}}]}"#;
        assert_eq!(parse_answer(body).unwrap(), "hello");
        assert!(matches!(parse_answer("{}"), Err(AiError::BadResponse(_))));
        assert!(matches!(
            parse_answer("not json"),
            Err(AiError::BadResponse(_))
        ));
        assert!(matches!(
            parse_answer(r#"{"choices":[]}"#),
            Err(AiError::BadResponse(_))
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
        let huge = "x".repeat(MAX_AI_BYTES as usize + 1);
        assert!(matches!(
            parse_answer(&huge),
            Err(AiError::BadResponse(msg)) if msg.contains("too large")
        ));
    }

    #[test]
    fn go_headers_are_scoped_to_official_endpoint_and_session_is_stable() {
        for official in [
            "https://opencode.ai/inference/go/openai/v1",
            "https://opencode.ai/inference/go/openai/v1/",
            "https://OPENCODE.AI:443/inference/go/openai/v1",
        ] {
            let headers = go_headers(official).expect("official Go endpoint should match");
            assert_eq!(headers[0].0, "User-Agent");
            assert!(headers[0].1.starts_with("Keyriven/"));
            assert_eq!(headers[1].0, "x-opencode-session");
            assert_eq!(headers[1].1.len(), 32);
            assert!(headers[1].1.bytes().all(|b| b.is_ascii_hexdigit()));
            assert_eq!(headers[1].1, go_session_id());
        }
        assert_eq!(
            go_headers("https://opencode.ai/inference/go/openai/v1/"),
            go_headers("https://opencode.ai/inference/go/openai/v1")
        );

        for other in [
            "http://opencode.ai/inference/go/openai/v1",
            "https://opencode.ai.evil.example/inference/go/openai/v1",
            "https://evil.example/opencode.ai/inference/go/openai/v1",
            "https://user@opencode.ai/inference/go/openai/v1",
            "https://opencode.ai:8443/inference/go/openai/v1",
            "https://opencode.ai/inference/go/openai/v2",
            "https://opencode.ai/inference/go/openai/v1/chat/completions",
            "https://api.example.com/v1/",
        ] {
            assert_eq!(go_headers(other), None, "unexpected headers for {other}");
        }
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
        assert_eq!(
            http_error_message(401, r#"{"error":"bad key secret question"}"#),
            "AI provider returned HTTP 401 — check base URL, model and key"
        );
        assert_eq!(
            http_error_message(400, &"x".repeat(MAX_ERROR_BODY_BYTES as usize + 1)),
            "AI provider returned HTTP 400 — check base URL, model and key"
        );
    }

    #[test]
    fn stale_generation_results_are_dropped_after_query_change() {
        let mut tracker = AiTracker::new();
        let first = tracker.begin();
        assert!(tracker.is_pending());
        assert!(tracker.is_current(first));
        // Editing the query (or hiding) invalidates the in-flight request.
        tracker.invalidate();
        assert!(!tracker.is_pending());
        assert!(!tracker.is_current(first));
        assert!(!tracker.complete(first), "stale result must be dropped");
    }

    #[test]
    fn stale_completion_does_not_clear_newer_pending_request() {
        let mut tracker = AiTracker::new();
        let first = tracker.begin();
        tracker.invalidate(); // query changed
        let second = tracker.begin(); // new submission
        assert_ne!(first, second);
        // The first request finally returns (success or error): dropped,
        // and the second request is still pending.
        assert!(!tracker.complete(first));
        assert!(tracker.is_pending());
        assert!(tracker.is_current(second));
        assert!(tracker.complete(second));
        assert!(!tracker.is_pending());
        // Re-delivery of the same generation is stale too.
        assert!(!tracker.complete(second));
    }

    #[test]
    fn missing_key_and_empty_question_never_touch_network() {
        let mut c = cfg();
        c.api_key = None;
        assert_eq!(ask(&c, "anything"), Err(AiError::MissingKey));
        assert_eq!(ask(&cfg(), "  "), Err(AiError::EmptyQuestion));
        // Error rendering must not leak the key if one is configured.
        assert!(!AiError::MissingKey.to_string().contains("test-key"));
    }

    #[test]
    fn ai_env_vars_override_settings_and_fallback_to_openai() {
        let vars = [
            "KEYRIVEN_AI_API_KEY",
            "OPENAI_API_KEY",
            "KEYRIVEN_AI_BASE_URL",
            "KEYRIVEN_AI_MODEL",
        ];
        let saved: Vec<(&str, Option<std::ffi::OsString>)> = vars
            .iter()
            .map(|name| (*name, std::env::var_os(name)))
            .collect();
        for name in vars {
            std::env::remove_var(name);
        }

        let settings = Settings::default();
        std::env::set_var("KEYRIVEN_AI_API_KEY", "key");
        std::env::set_var("KEYRIVEN_AI_BASE_URL", "https://example.test/v1");
        std::env::set_var("KEYRIVEN_AI_MODEL", "model-x");
        let from_env = AiConfig::from_settings(&settings);
        assert_eq!(from_env.api_key.as_deref(), Some("key"));
        assert_eq!(from_env.base_url, "https://example.test/v1");
        assert_eq!(from_env.model, "model-x");

        std::env::remove_var("KEYRIVEN_AI_API_KEY");
        std::env::set_var("OPENAI_API_KEY", "openai-key");
        let from_openai = AiConfig::from_settings(&settings);
        assert_eq!(from_openai.api_key.as_deref(), Some("openai-key"));

        for (name, value) in saved {
            match value {
                Some(v) => std::env::set_var(name, v),
                None => std::env::remove_var(name),
            }
        }
    }
}
