use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Runtime locations, resolved from the environment without mutating it.
///
/// `KEYRIVEN_ENGINE_CONFIG` / `KEYRIVEN_ENGINE_DATA_DIR` override the default
/// `$XDG_CONFIG_HOME/keyriven/engine/config.json` and
/// `$XDG_DATA_HOME/keyriven/engine` locations.
#[derive(Debug, Clone)]
pub struct RuntimePaths {
    pub config_path: Option<PathBuf>,
    pub data_dir: PathBuf,
}

impl RuntimePaths {
    pub fn from_env() -> Self {
        let config_path = non_empty_env("KEYRIVEN_ENGINE_CONFIG")
            .map(PathBuf::from)
            .or_else(default_config_path);
        let data_dir = non_empty_env("KEYRIVEN_ENGINE_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(default_data_dir);
        Self {
            config_path,
            data_dir,
        }
    }
}

pub fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

fn home_dir() -> Option<PathBuf> {
    non_empty_env("HOME").map(PathBuf::from)
}

fn xdg_dir(variable: &str, fallback_suffix: &[&str]) -> Option<PathBuf> {
    if let Some(value) = non_empty_env(variable) {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            return Some(path);
        }
    }
    let home = home_dir()?;
    let mut path = home;
    for part in fallback_suffix {
        path.push(part);
    }
    Some(path)
}

fn config_path_for(product: &str) -> Option<PathBuf> {
    let mut path = xdg_dir("XDG_CONFIG_HOME", &[".config"])?;
    path.push(product);
    path.push("engine");
    path.push("config.json");
    Some(path)
}

fn data_dir_for(product: &str) -> PathBuf {
    match xdg_dir("XDG_DATA_HOME", &[".local", "share"]) {
        Some(mut path) => {
            path.push(product);
            path.push("engine");
            path
        }
        None => std::env::temp_dir().join(format!("{product}-engine")),
    }
}

pub fn default_config_path() -> Option<PathBuf> {
    config_path_for("keyriven")
}

pub fn default_data_dir() -> PathBuf {
    data_dir_for("keyriven")
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub search: SearchConfig,
    pub history: HistoryConfig,
    pub shell: ShellConfig,
    pub mcp: McpConfig,
    pub limits: LimitsConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SearchConfig {
    pub roots: Vec<String>,
    pub max_results: usize,
    pub max_files: usize,
    pub max_depth: usize,
    pub timeout_ms: u64,
    pub include_hidden: bool,
    pub exclude: Vec<String>,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            roots: vec![
                "~/Desktop".to_owned(),
                "~/Documents".to_owned(),
                "~/Downloads".to_owned(),
            ],
            max_results: 12,
            max_files: 4_000,
            max_depth: 5,
            timeout_ms: 250,
            include_hidden: false,
            exclude: vec![
                ".git".to_owned(),
                "node_modules".to_owned(),
                "target".to_owned(),
                ".cache".to_owned(),
                ".venv".to_owned(),
                "venv".to_owned(),
                "__pycache__".to_owned(),
            ],
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct HistoryConfig {
    pub enabled: bool,
    pub max_entries: usize,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_entries: 200,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ShellConfig {
    pub enabled: bool,
    pub program: String,
    pub timeout_ms: u64,
    pub max_output_bytes: usize,
    pub max_command_bytes: usize,
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            program: "/bin/sh".to_owned(),
            timeout_ms: 5_000,
            max_output_bytes: 65_536,
            max_command_bytes: 8_192,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct McpConfig {
    pub timeout_ms: u64,
    pub max_output_bytes: usize,
    pub servers: Vec<McpServerConfig>,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            timeout_ms: 1_500,
            max_output_bytes: 65_536,
            servers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub timeout_ms: Option<u64>,
    pub enabled: bool,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            command: String::new(),
            args: Vec::new(),
            env: BTreeMap::new(),
            timeout_ms: None,
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct LimitsConfig {
    pub max_line_bytes: usize,
    pub max_query_bytes: usize,
    pub max_value_bytes: usize,
    pub max_title_bytes: usize,
    pub max_subtitle_bytes: usize,
    pub max_error_bytes: usize,
    pub pending_actions: usize,
    pub pending_ttl_ms: u64,
}

impl Default for LimitsConfig {
    fn default() -> Self {
        Self {
            max_line_bytes: 262_144,
            max_query_bytes: 32_768,
            max_value_bytes: 32_768,
            max_title_bytes: 160,
            max_subtitle_bytes: 280,
            max_error_bytes: 1_024,
            pending_actions: 64,
            pending_ttl_ms: 300_000,
        }
    }
}

fn clamp_usize(value: usize, min: usize, max: usize) -> usize {
    value.clamp(min, max)
}

fn clamp_u64(value: u64, min: u64, max: u64) -> u64 {
    value.clamp(min, max)
}

impl Config {
    /// Parse config JSON, filling omitted fields with defaults.
    pub fn from_json_str(text: &str) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|err| err.to_string())?;
        if !value.is_object() {
            return Err("config root must be a JSON object".to_owned());
        }
        let config: Config = serde_json::from_value(value).map_err(|err| err.to_string())?;
        Ok(config.sanitized())
    }

    /// Load config from a file. A missing file means defaults; a malformed or
    /// unreadable file is reported as an error so the caller can fall back.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|err| err.to_string())?;
        Self::from_json_str(&text)
    }

    /// Clamp all configurable bounds so misconfiguration cannot cause
    /// unbounded work, output, memory or waits.
    pub fn sanitized(mut self) -> Self {
        let search = &mut self.search;
        let roots = std::mem::take(&mut search.roots);
        search.roots = roots
            .into_iter()
            .map(|root| root.trim().to_owned())
            .filter(|root| !root.is_empty())
            .collect();
        search.max_results = clamp_usize(search.max_results, 1, 100);
        search.max_files = clamp_usize(search.max_files, 1, 100_000);
        search.max_depth = clamp_usize(search.max_depth, 0, 32);
        search.timeout_ms = clamp_u64(search.timeout_ms, 10, 5_000);
        let exclude = std::mem::take(&mut search.exclude);
        search.exclude = exclude
            .into_iter()
            .filter(|entry| !entry.is_empty())
            .collect();

        self.history.max_entries = clamp_usize(self.history.max_entries, 0, 5_000);

        self.shell.timeout_ms = clamp_u64(self.shell.timeout_ms, 20, 120_000);
        self.shell.max_output_bytes = clamp_usize(self.shell.max_output_bytes, 64, 4 * 1024 * 1024);
        self.shell.max_command_bytes = clamp_usize(self.shell.max_command_bytes, 1, 65_536);
        if self.shell.program.trim().is_empty() {
            self.shell.program = "/bin/sh".to_owned();
        }

        self.mcp.timeout_ms = clamp_u64(self.mcp.timeout_ms, 20, 60_000);
        self.mcp.max_output_bytes = clamp_usize(self.mcp.max_output_bytes, 64, 4 * 1024 * 1024);
        for server in &mut self.mcp.servers {
            server.name = server.name.trim().to_owned();
            server.command = server.command.trim().to_owned();
            if let Some(timeout) = server.timeout_ms.as_mut() {
                *timeout = clamp_u64(*timeout, 20, 60_000);
            }
        }

        let limits = &mut self.limits;
        limits.max_line_bytes = clamp_usize(limits.max_line_bytes, 256, 4 * 1024 * 1024);
        limits.max_query_bytes = clamp_usize(limits.max_query_bytes, 64, 1024 * 1024);
        limits.max_value_bytes = clamp_usize(limits.max_value_bytes, 64, 1024 * 1024);
        limits.max_title_bytes = clamp_usize(limits.max_title_bytes, 16, 1024);
        limits.max_subtitle_bytes = clamp_usize(limits.max_subtitle_bytes, 16, 2048);
        limits.max_error_bytes = clamp_usize(limits.max_error_bytes, 32, 8192);
        limits.pending_actions = clamp_usize(limits.pending_actions, 1, 1024);
        limits.pending_ttl_ms = clamp_u64(limits.pending_ttl_ms, 50, 3_600_000);
        self
    }

    pub fn error_limit(&self) -> usize {
        self.limits.max_error_bytes
    }
}

/// Expand `~` and `~/...` using HOME. Other forms are returned unchanged; no
/// shell expansion or environment interpolation is performed.
pub fn expand_tilde(input: &str, home: Option<&Path>) -> PathBuf {
    if input == "~" {
        if let Some(home) = home {
            return home.to_path_buf();
        }
    } else if let Some(rest) = input.strip_prefix("~/") {
        if let Some(home) = home {
            return home.join(rest);
        }
    }
    PathBuf::from(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let config = Config::default();
        assert_eq!(config.search.max_results, 12);
        assert!(config.shell.enabled);
        assert!(config.history.enabled);
        assert!(config.mcp.servers.is_empty());
        assert_eq!(config.limits.max_line_bytes, 262_144);
    }

    #[test]
    fn partial_config_keeps_defaults() {
        let config = Config::from_json_str(
            r#"{"search":{"roots":["/tmp/demo"],"max_results":3},"shell":{"enabled":false}}"#,
        )
        .unwrap();
        assert_eq!(config.search.roots, vec!["/tmp/demo"]);
        assert_eq!(config.search.max_results, 3);
        assert_eq!(config.search.max_depth, 5);
        assert!(!config.shell.enabled);
        assert_eq!(config.shell.program, "/bin/sh");
        assert!(config.history.enabled);
    }

    #[test]
    fn values_are_clamped() {
        let config = Config::from_json_str(
            r#"{"search":{"max_results":0,"max_files":999999999,"timeout_ms":1},
                "limits":{"max_line_bytes":1,"pending_actions":0,"pending_ttl_ms":1},
                "mcp":{"servers":[{"name":" x ","command":" y ","timeout_ms":1}]}}"#,
        )
        .unwrap();
        assert_eq!(config.search.max_results, 1);
        assert_eq!(config.search.max_files, 100_000);
        assert_eq!(config.search.timeout_ms, 10);
        assert_eq!(config.limits.max_line_bytes, 256);
        assert_eq!(config.limits.pending_actions, 1);
        assert_eq!(config.limits.pending_ttl_ms, 50);
        assert_eq!(config.mcp.servers[0].name, "x");
        assert_eq!(config.mcp.servers[0].command, "y");
        assert_eq!(config.mcp.servers[0].timeout_ms, Some(20));
    }

    #[test]
    fn malformed_json_is_rejected() {
        assert!(Config::from_json_str("{not json").is_err());
        assert!(Config::from_json_str("[]").is_err());
    }

    #[test]
    fn tilde_expansion_has_no_shell_behavior() {
        let home = Path::new("/home/demo");
        assert_eq!(
            expand_tilde("~/docs", Some(home)),
            PathBuf::from("/home/demo/docs")
        );
        assert_eq!(expand_tilde("~", Some(home)), PathBuf::from("/home/demo"));
        assert_eq!(
            expand_tilde("$HOME/x", Some(home)),
            PathBuf::from("$HOME/x")
        );
        assert_eq!(expand_tilde("/abs", Some(home)), PathBuf::from("/abs"));
    }

    #[test]
    fn example_config_lists_servers() {
        let config = Config::from_json_str(
            r#"{"mcp":{"timeout_ms":900,"servers":[{"name":"mock","command":"python3","args":["server.py"],"env":{"A":"B"}}]}}"#,
        )
        .unwrap();
        assert_eq!(config.mcp.timeout_ms, 900);
        assert_eq!(config.mcp.servers.len(), 1);
        assert_eq!(config.mcp.servers[0].args, vec!["server.py"]);
        assert_eq!(
            config.mcp.servers[0].env.get("A").map(String::as_str),
            Some("B")
        );
        assert!(config.mcp.servers[0].enabled);
    }
}
