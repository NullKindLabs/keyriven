use serde::{Deserialize, Serialize};

pub const KIND_APP: &str = "app";
pub const KIND_FILE: &str = "file";
pub const KIND_CALCULATOR: &str = "calculator";
pub const KIND_AI: &str = "ai";
pub const KIND_SNIPPET: &str = "snippet";
pub const KIND_QUICKLINK: &str = "quicklink";
pub const KIND_CLIPBOARD: &str = "clipboard";
pub const KIND_COMMAND: &str = "command";
pub const KIND_WINDOW: &str = "window";
pub const KIND_HINT: &str = "hint";

/// Built-in Keyriven Monitor launcher command catalog id. On an empty query
/// the core keeps this actionable command pinned as the second row behind a
/// meaningful first app (native clients provide an Applications fallback when
/// their app catalog is still empty).
pub const MONITOR_COMMAND_ID: &str = "io.github.prakhar-1005.keyriven.monitor-command";

pub const ACTION_LAUNCH_APP: &str = "launch_app";
pub const ACTION_OPEN_FILE: &str = "open_file";
pub const ACTION_ASK_AI: &str = "ask_ai";
pub const ACTION_OPEN_URL: &str = "open_url";
pub const ACTION_OPEN_COMMAND: &str = "open_command";
pub const ACTION_FOCUS_WINDOW: &str = "focus_window";
pub const ACTION_COPY: &str = "copy";
pub const ACTION_NONE: &str = "none";

pub const MODE_LAUNCHER: &str = "launcher";
pub const MODE_CALCULATOR: &str = "calculator";
pub const MODE_FILE_ONLY: &str = "file_only";
pub const MODE_AI: &str = "ai";
pub const MODE_SNIPPET: &str = "snippet";
pub const MODE_CLIPBOARD: &str = "clipboard";
pub const MODE_WINDOW: &str = "window";
pub const MODE_HINT: &str = "hint";
pub const MODE_ERROR: &str = "error";

fn default_max_results() -> usize {
    6
}

fn default_files_ready() -> bool {
    true
}

/// A native-discovered application offered to the shared ranker.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppCandidate {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub icon_ref: String,
    #[serde(default)]
    pub launch_target: String,
}

/// Native-supplied file candidate (Spotlight result or local index entry).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct FileCandidate {
    pub path: String,
    #[serde(default)]
    pub subtitle: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogRequest {
    #[serde(default)]
    pub apps: Vec<AppCandidate>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileIndexRequest {
    #[serde(default)]
    pub files: Vec<FileCandidate>,
}

/// One search from a native palette. `files` are ephemeral candidates (for
/// example an NSMetadataQuery batch) unless `use_indexed_files` is set, in
/// which case the session's cached native index is searched.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchRequest {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub files: Vec<FileCandidate>,
    #[serde(default = "default_files_ready")]
    pub files_ready: bool,
    #[serde(default)]
    pub use_indexed_files: bool,
    #[serde(default = "default_max_results")]
    pub max_results: usize,
    #[serde(default)]
    pub now: u64,
    /// Optional local date (`YYYY-MM-DD`) for `{date}` snippet expansion.
    /// When empty the core derives a deterministic UTC date from `now`.
    #[serde(default)]
    pub date: String,
}

/// A row ready for native rendering and activation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LaunchResult {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub action: String,
    pub value: String,
    pub icon_ref: String,
    pub score: i64,
    pub actionable: bool,
    /// Present only for clipboard rows so contextual management actions can
    /// label Pin/Unpin accurately without guessing from display text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
}

/// Result envelope returned to the native clients.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub mode: String,
    pub query: String,
    pub results: Vec<LaunchResult>,
    pub file_query: Option<String>,
    pub files_ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl SearchResponse {
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            mode: MODE_ERROR.to_string(),
            query: String::new(),
            results: Vec::new(),
            file_query: None,
            files_ready: true,
            error: Some(message.into()),
        }
    }
}
