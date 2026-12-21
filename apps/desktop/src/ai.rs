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
use serde::Deserialize;
use std::time::Duration;

/// Response size bound for AI answers.
pub const MAX_AI_BYTES: u64 = 256 * 1024;
pub const AI_TIMEOUT: Duration = Duration::from_secs(30);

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
    HttpStatus(u16),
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
            AiError::HttpStatus(code) => {
                write!(
                    f,
                    "AI provider returned HTTP {code} — check base URL, model and key"
                )
            }
            AiError::Transport(msg) => write!(f, "AI request failed: {msg}"),
            AiError::BadResponse(msg) => write!(f, "Unexpected AI response: {msg}"),
        }
    }
}

impl std::error::Error for AiError {}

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

/// Parse an OpenAI-compatible chat-completion response body.
pub fn parse_answer(body: &str) -> Result<String, AiError> {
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

/// Ask the provider. Blocking — call this from a worker thread only.
/// Never logs the key or the question.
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
        .build()
        .new_agent();
    let mut response = agent
        .post(&chat_url(&config.base_url))
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .send_json(request_body(&config.model, question))
        .map_err(|e| match e {
            ureq::Error::StatusCode(code) => AiError::HttpStatus(code),
            ureq::Error::Timeout(_) => AiError::Transport("timed out after 30s".to_string()),
            other => AiError::Transport(other.to_string()),
        })?;
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_AI_BYTES)
        .read_to_string()
        .map_err(|e| AiError::BadResponse(e.to_string()))?;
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
