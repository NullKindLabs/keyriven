//! Settings, quicklinks and per-app usage counts.
//!
//! Deliberately dependency-light: a small `key=value` file under
//! `$XDG_CONFIG_HOME/keyriven/settings.conf` and a JSON usage map under
//! `$XDG_STATE_HOME/keyriven/usage.json`. Only non-sensitive data is ever
//! persisted — never queries, AI questions or API keys. The API key comes
//! from the environment (`KEYRIVEN_AI_API_KEY`, then `OPENAI_API_KEY`) and is
//! never written to disk.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorScheme {
    System,
    Light,
    Dark,
}

impl ColorScheme {
    pub fn as_str(&self) -> &'static str {
        match self {
            ColorScheme::System => "system",
            ColorScheme::Light => "light",
            ColorScheme::Dark => "dark",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "system" => Some(ColorScheme::System),
            "light" => Some(ColorScheme::Light),
            "dark" => Some(ColorScheme::Dark),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accent {
    Blue,
    Teal,
    Rose,
}

impl Accent {
    /// CSS color used for selection/focus highlights.
    pub fn css_color(&self) -> &'static str {
        match self {
            Accent::Blue => "#3584e4",
            Accent::Teal => "#12b3a6",
            Accent::Rose => "#e45a7a",
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Accent::Blue => "blue",
            Accent::Teal => "teal",
            Accent::Rose => "rose",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "blue" => Some(Accent::Blue),
            "teal" => Some(Accent::Teal),
            "rose" => Some(Accent::Rose),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickLink {
    pub label: String,
    pub url: String,
}

/// Validate a URL for a quicklink: http/https only, real host, no whitespace
/// or control characters (blocks `javascript:` style smuggling).
pub fn validate_url(url: &str) -> Result<(), String> {
    let url = url.trim();
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("URL contains whitespace or control characters".to_string());
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| "quicklinks must start with http:// or https://".to_string())?;
    let host_port = rest.split('/').next().unwrap_or("");
    let host = host_port.split(':').next().unwrap_or("");
    if host.is_empty() || (!host.contains('.') && host != "localhost") {
        return Err("quicklink URL has no valid host".to_string());
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub color_scheme: ColorScheme,
    pub accent: Accent,
    pub ai_base_url: String,
    pub ai_model: String,
    pub quicklinks: Vec<QuickLink>,
    /// First-launch desktop setup (shortcut + login autostart) has been
    /// attempted. Persisted even when setup was denied/unsupported so we
    /// never prompt or retry automatically on every launch.
    pub first_launch_complete: bool,
    /// The welcome dialog was shown and dismissed. Kept separate from
    /// `first_launch_complete` so a crash between setup and dismissal still
    /// shows the welcome once.
    pub welcome_done: bool,
    /// Whether Keyriven should own a GNOME custom-keybinding toggle shortcut.
    pub shortcut_enabled: bool,
    /// Canonical GNOME accelerator for the managed shortcut (e.g.
    /// `<Control><Alt>space`), empty when disabled/unset.
    pub shortcut_binding: String,
    /// Whether Keyriven should start hidden at login (XDG autostart).
    pub autostart_enabled: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            color_scheme: ColorScheme::System,
            accent: Accent::Blue,
            ai_base_url: "https://api.openai.com/v1".to_string(),
            ai_model: "gpt-4o-mini".to_string(),
            quicklinks: vec![
                QuickLink {
                    label: "GitHub".to_string(),
                    url: "https://github.com".to_string(),
                },
                QuickLink {
                    label: "Wikipedia".to_string(),
                    url: "https://www.wikipedia.org".to_string(),
                },
            ],
            first_launch_complete: false,
            welcome_done: false,
            shortcut_enabled: true,
            shortcut_binding: String::new(),
            autostart_enabled: true,
        }
    }
}

impl Settings {
    /// Parse the `key=value` settings file. Unknown/invalid lines are
    /// collected as warnings; valid settings still apply.
    pub fn parse(text: &str) -> (Settings, Vec<String>) {
        let mut s = Settings::default();
        let mut warnings = Vec::new();
        let mut quicklinks: Vec<QuickLink> = Vec::new();
        let mut saw_quicklink = false;
        for (lineno, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                warnings.push(format!("line {}: expected key=value, ignored", lineno + 1));
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            match key {
                "color_scheme" => match ColorScheme::parse(value) {
                    Some(v) => s.color_scheme = v,
                    None => {
                        warnings.push(format!("line {}: bad color_scheme '{value}'", lineno + 1))
                    }
                },
                "accent" => match Accent::parse(value) {
                    Some(v) => s.accent = v,
                    None => warnings.push(format!("line {}: bad accent '{value}'", lineno + 1)),
                },
                "ai_base_url" => {
                    if value.is_empty() {
                        warnings.push(format!("line {}: empty ai_base_url", lineno + 1));
                    } else {
                        s.ai_base_url = value.to_string();
                    }
                }
                "ai_model" => {
                    if value.is_empty() {
                        warnings.push(format!("line {}: empty ai_model", lineno + 1));
                    } else {
                        s.ai_model = value.to_string();
                    }
                }
                "quicklink" => {
                    saw_quicklink = true;
                    match parse_quicklink(value) {
                        Ok(ql) => quicklinks.push(ql),
                        Err(e) => warnings.push(format!("line {}: {e}", lineno + 1)),
                    }
                }
                "first_launch_complete" => match parse_bool(value) {
                    Some(v) => s.first_launch_complete = v,
                    None => warnings.push(format!(
                        "line {}: bad first_launch_complete '{value}'",
                        lineno + 1
                    )),
                },
                "welcome_done" => match parse_bool(value) {
                    Some(v) => s.welcome_done = v,
                    None => {
                        warnings.push(format!("line {}: bad welcome_done '{value}'", lineno + 1))
                    }
                },
                "shortcut_enabled" => match parse_bool(value) {
                    Some(v) => s.shortcut_enabled = v,
                    None => warnings.push(format!(
                        "line {}: bad shortcut_enabled '{value}'",
                        lineno + 1
                    )),
                },
                "shortcut_binding" => {
                    if value.chars().any(|c| c.is_control()) {
                        warnings.push(format!(
                            "line {}: shortcut_binding contains control characters",
                            lineno + 1
                        ));
                    } else {
                        s.shortcut_binding = value.to_string();
                    }
                }
                "autostart_enabled" => match parse_bool(value) {
                    Some(v) => s.autostart_enabled = v,
                    None => warnings.push(format!(
                        "line {}: bad autostart_enabled '{value}'",
                        lineno + 1
                    )),
                },
                other => warnings.push(format!("line {}: unknown key '{other}'", lineno + 1)),
            }
        }
        if saw_quicklink {
            s.quicklinks = quicklinks;
        }
        (s, warnings)
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        out.push_str("# Keyriven desktop settings.\n");
        out.push_str(
            "# The AI API key is NOT stored here: set KEYRIVEN_AI_API_KEY in the environment.\n",
        );
        out.push_str(&format!("color_scheme={}\n", self.color_scheme.as_str()));
        out.push_str(&format!("accent={}\n", self.accent.as_str()));
        out.push_str(&format!("ai_base_url={}\n", self.ai_base_url));
        out.push_str(&format!("ai_model={}\n", self.ai_model));
        for ql in &self.quicklinks {
            out.push_str(&format!("quicklink={} | {}\n", ql.label, ql.url));
        }
        out.push_str(&format!(
            "welcome_done={}\n",
            if self.welcome_done { "true" } else { "false" }
        ));
        out.push_str(&format!(
            "first_launch_complete={}\n",
            if self.first_launch_complete {
                "true"
            } else {
                "false"
            }
        ));
        out.push_str(&format!(
            "shortcut_enabled={}\n",
            if self.shortcut_enabled {
                "true"
            } else {
                "false"
            }
        ));
        out.push_str(&format!("shortcut_binding={}\n", self.shortcut_binding));
        out.push_str(&format!(
            "autostart_enabled={}\n",
            if self.autostart_enabled {
                "true"
            } else {
                "false"
            }
        ));
        out
    }

    pub fn load() -> (Settings, Vec<String>) {
        Settings::load_from(&settings_path())
    }

    pub fn load_from(path: &std::path::Path) -> (Settings, Vec<String>) {
        match std::fs::read_to_string(path) {
            Ok(text) => Settings::parse(&text),
            Err(_) => (Settings::default(), Vec::new()),
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&settings_path())
    }

    pub fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(&tmp, path)
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

pub fn parse_quicklink(value: &str) -> Result<QuickLink, String> {
    let (label, url) = value
        .split_once('|')
        .ok_or_else(|| "quicklink must be 'Label | https://…'".to_string())?;
    let (label, url) = (label.trim(), url.trim());
    if label.is_empty() {
        return Err("quicklink label is empty".to_string());
    }
    validate_url(url)?;
    Ok(QuickLink {
        label: label.to_string(),
        url: url.to_string(),
    })
}

pub fn home_dir() -> PathBuf {
    if let Some(v) = std::env::var_os("HOME") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    PathBuf::from(".")
}

pub fn config_home() -> PathBuf {
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home_dir().join(".config"),
    }
}

fn product_dir(xdg_var: &str, home_suffix: &[&str], product: &str) -> PathBuf {
    match std::env::var_os(xdg_var) {
        Some(v) if !v.is_empty() => PathBuf::from(v).join(product),
        _ => {
            let mut path = home_dir();
            for part in home_suffix {
                path.push(part);
            }
            path.join(product)
        }
    }
}

pub fn config_dir() -> PathBuf {
    product_dir("XDG_CONFIG_HOME", &[".config"], "keyriven")
}

pub fn state_dir() -> PathBuf {
    product_dir("XDG_STATE_HOME", &[".local", "state"], "keyriven")
}

pub fn settings_path() -> PathBuf {
    config_dir().join("settings.conf")
}

pub fn usage_path() -> PathBuf {
    state_dir().join("usage.json")
}

/// Per-app launch counts (app ids only). Bounded size.
pub type UsageMap = HashMap<String, u64>;
pub const MAX_USAGE_ENTRIES: usize = 512;

#[derive(Serialize, Deserialize, Default)]
struct UsageFile {
    counts: UsageMap,
}

pub fn load_usage() -> UsageMap {
    match std::fs::read_to_string(usage_path()) {
        Ok(text) => serde_json::from_str::<UsageFile>(&text)
            .map(|f| f.counts)
            .unwrap_or_default(),
        Err(_) => UsageMap::new(),
    }
}

pub fn save_usage(usage: &UsageMap) {
    // Keep the file bounded: drop the least-used entries first.
    let mut entries: Vec<(&String, &u64)> = usage.iter().collect();
    if entries.len() > MAX_USAGE_ENTRIES {
        entries.sort_by_key(|(_, c)| *c);
        let drop_n = entries.len() - MAX_USAGE_ENTRIES;
        let keep: UsageMap = entries[drop_n..]
            .iter()
            .map(|(k, v)| ((*k).clone(), **v))
            .collect();
        let _ = write_usage(&keep);
    } else {
        let _ = write_usage(usage);
    }
}

fn write_usage(usage: &UsageMap) -> std::io::Result<()> {
    let dir = state_dir();
    std::fs::create_dir_all(&dir)?;
    let text = serde_json::to_string(&UsageFile {
        counts: usage.clone(),
    })
    .unwrap_or_else(|_| "{}".to_string());
    std::fs::write(dir.join("usage.json"), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let s = Settings {
            color_scheme: ColorScheme::Dark,
            accent: Accent::Teal,
            ai_base_url: "https://example.com/v1".to_string(),
            ai_model: "m1".to_string(),
            quicklinks: vec![QuickLink {
                label: "Docs".to_string(),
                url: "https://example.com/docs".to_string(),
            }],
            first_launch_complete: true,
            welcome_done: true,
            shortcut_enabled: true,
            shortcut_binding: "<Control><Alt>space".to_string(),
            autostart_enabled: false,
        };
        let (parsed, warnings) = Settings::parse(&s.to_text());
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(parsed.color_scheme, ColorScheme::Dark);
        assert_eq!(parsed.accent, Accent::Teal);
        assert_eq!(parsed.ai_base_url, "https://example.com/v1");
        assert_eq!(parsed.quicklinks.len(), 1);
        assert_eq!(parsed.quicklinks[0].label, "Docs");
        assert!(parsed.first_launch_complete);
        assert!(parsed.welcome_done);
        assert!(parsed.shortcut_enabled);
        assert_eq!(parsed.shortcut_binding, "<Control><Alt>space");
        assert!(!parsed.autostart_enabled);
    }

    #[test]
    fn bad_lines_warn_but_good_lines_apply() {
        let text = "accent=rose\nbogus line\nunknown_key=1\ncolor_scheme=plaid\nquicklink=Bad | javascript:alert(1)\nquicklink=Ok | https://example.com\n";
        let (s, warnings) = Settings::parse(text);
        assert_eq!(s.accent, Accent::Rose);
        assert_eq!(s.color_scheme, ColorScheme::System); // default kept
        assert_eq!(s.quicklinks.len(), 1); // javascript: rejected
        assert!(warnings.len() >= 4, "{warnings:?}");
    }

    #[test]
    fn url_validation() {
        assert!(validate_url("https://example.com/x").is_ok());
        assert!(validate_url("http://localhost:8080").is_ok());
        assert!(validate_url("javascript:alert(1)").is_err());
        assert!(validate_url("https://").is_err());
        assert!(validate_url("https://exa mple.com").is_err());
        assert!(validate_url("ftp://example.com").is_err());
    }

    #[test]
    fn defaults_are_sane() {
        let s = Settings::default();
        assert_eq!(s.ai_model, "gpt-4o-mini");
        assert!(s.quicklinks.iter().all(|q| validate_url(&q.url).is_ok()));
        assert!(!s.first_launch_complete);
        assert!(!s.welcome_done);
        assert!(s.shortcut_enabled);
        assert!(s.shortcut_binding.is_empty());
        assert!(s.autostart_enabled);
    }

    #[test]
    fn settings_without_first_launch_keys_get_defaults() {
        let (s, warnings) = Settings::parse("color_scheme=dark\naccent=rose\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(s.color_scheme, ColorScheme::Dark);
        assert_eq!(s.accent, Accent::Rose);
        assert!(!s.first_launch_complete);
        assert!(s.shortcut_enabled);
        assert!(s.autostart_enabled);
    }

    #[test]
    fn new_keys_bad_values_warn() {
        let (s, warnings) = Settings::parse(
            "first_launch_complete=maybe\nshortcut_enabled=nope\nautostart_enabled=yes\nshortcut_binding=<Super>k\n",
        );
        assert!(!s.first_launch_complete);
        assert!(s.shortcut_enabled);
        assert!(s.autostart_enabled);
        assert_eq!(s.shortcut_binding, "<Super>k");
        assert_eq!(warnings.len(), 2, "{warnings:?}");
    }
}
