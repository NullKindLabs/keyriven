//! Settings, quicklinks, snippets and clipboard preferences.
//!
//! Deliberately dependency-light: a small `key=value` file under
//! `$XDG_CONFIG_HOME/keyriven/settings.conf`. Usage state lives in
//! `usage.rs` under `$XDG_STATE_HOME/keyriven/usage.json`. Only non-sensitive
//! data is ever persisted — never queries, clipboard text, AI questions or
//! API keys. The API key comes from the environment (`KEYRIVEN_AI_API_KEY`,
//! then `OPENAI_API_KEY`) and is never written to disk.

use crate::snippets::{parse_snippet_line, snippet_to_line, Snippet, MAX_SNIPPETS};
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
    /// Optional lowercase invocation alias (for example `gh`).
    pub alias: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FavoriteRef {
    pub kind: String,
    pub key: String,
}

pub const MAX_QUICKLINKS: usize = 200;
pub const MAX_FAVORITES: usize = 200;
pub const MAX_ALIAS_BYTES: usize = 32;
pub const MAX_CLIPBOARD_EXCLUSIONS: usize = 32;
pub const DEFAULT_CLIPBOARD_RETENTION_DAYS: u32 = 7;
pub const MIN_CLIPBOARD_RETENTION_DAYS: u32 = 1;
pub const MAX_CLIPBOARD_RETENTION_DAYS: u32 = 365;

pub fn valid_quicklink_alias(alias: &str) -> bool {
    let alias = alias.trim();
    !alias.is_empty()
        && alias.len() <= MAX_ALIAS_BYTES
        && alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub fn normalize_alias(alias: &str) -> String {
    alias.trim().to_ascii_lowercase()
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
    pub snippets: Vec<Snippet>,
    pub favorites: Vec<FavoriteRef>,
    pub clipboard_history_enabled: bool,
    pub clipboard_history_paused: bool,
    pub clipboard_exclusions: Vec<String>,
    /// Retention window for unpinned clipboard entries (days, 1..=365).
    pub clipboard_retention_days: u32,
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
                    alias: "gh".to_string(),
                },
                QuickLink {
                    label: "Wikipedia".to_string(),
                    url: "https://www.wikipedia.org".to_string(),
                    alias: "wiki".to_string(),
                },
            ],
            snippets: Vec::new(),
            favorites: Vec::new(),
            clipboard_history_enabled: false,
            clipboard_history_paused: false,
            clipboard_exclusions: Vec::new(),
            clipboard_retention_days: DEFAULT_CLIPBOARD_RETENTION_DAYS,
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
        let mut snippets: Vec<Snippet> = Vec::new();
        let mut favorites: Vec<FavoriteRef> = Vec::new();
        let mut clipboard_exclusions: Vec<String> = Vec::new();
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
                    if quicklinks.len() >= MAX_QUICKLINKS {
                        warnings.push(format!(
                            "line {}: at most {MAX_QUICKLINKS} quicklinks are supported",
                            lineno + 1
                        ));
                        continue;
                    }
                    match parse_quicklink(value) {
                        Ok(ql) => {
                            if !ql.alias.is_empty()
                                && quicklinks.iter().any(|existing| existing.alias == ql.alias)
                            {
                                warnings.push(format!(
                                    "line {}: quicklink alias '{}' is used more than once",
                                    lineno + 1,
                                    ql.alias
                                ));
                            } else {
                                quicklinks.push(ql);
                            }
                        }
                        Err(e) => warnings.push(format!("line {}: {e}", lineno + 1)),
                    }
                }
                "snippet" => match parse_snippet_line(value) {
                    Ok(snippet) => {
                        if snippets.len() >= MAX_SNIPPETS {
                            warnings.push(format!(
                                "line {}: at most {MAX_SNIPPETS} snippets are supported",
                                lineno + 1
                            ));
                        } else if snippets
                            .iter()
                            .any(|existing| existing.name == snippet.name)
                        {
                            warnings.push(format!(
                                "line {}: snippet name '{}' is used more than once",
                                lineno + 1,
                                snippet.name
                            ));
                        } else {
                            snippets.push(snippet);
                        }
                    }
                    Err(e) => warnings.push(format!("line {}: {e}", lineno + 1)),
                },
                "favorite" => match parse_favorite_ref(value) {
                    Ok(favorite) => {
                        if favorites.len() >= MAX_FAVORITES {
                            warnings.push(format!(
                                "line {}: at most {MAX_FAVORITES} favorites are supported",
                                lineno + 1
                            ));
                        } else if !favorites.iter().any(|existing| {
                            existing.kind == favorite.kind && existing.key == favorite.key
                        }) {
                            favorites.push(favorite);
                        }
                    }
                    Err(e) => warnings.push(format!("line {}: {e}", lineno + 1)),
                },
                "clipboard_history_enabled" => match parse_bool(value) {
                    Some(v) => s.clipboard_history_enabled = v,
                    None => warnings.push(format!(
                        "line {}: bad clipboard_history_enabled '{value}'",
                        lineno + 1
                    )),
                },
                "clipboard_history_paused" => match parse_bool(value) {
                    Some(v) => s.clipboard_history_paused = v,
                    None => warnings.push(format!(
                        "line {}: bad clipboard_history_paused '{value}'",
                        lineno + 1
                    )),
                },
                "clipboard_retention_days" => match value.parse::<u32>() {
                    Ok(days)
                        if (MIN_CLIPBOARD_RETENTION_DAYS..=MAX_CLIPBOARD_RETENTION_DAYS)
                            .contains(&days) =>
                    {
                        s.clipboard_retention_days = days;
                    }
                    _ => warnings.push(format!(
                        "line {}: bad clipboard_retention_days '{value}' (expected {MIN_CLIPBOARD_RETENTION_DAYS}-{MAX_CLIPBOARD_RETENTION_DAYS})",
                        lineno + 1
                    )),
                },
                "clipboard_exclude" => {
                    let item = value.trim();
                    if item.is_empty() || item.len() > 256 || item.chars().any(|c| c.is_control()) {
                        warnings.push(format!(
                            "line {}: invalid clipboard_exclude value",
                            lineno + 1
                        ));
                    } else if clipboard_exclusions
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(item))
                    {
                        // Duplicate exclusion: harmless, keep first.
                    } else if clipboard_exclusions.len() >= MAX_CLIPBOARD_EXCLUSIONS {
                        warnings.push(format!(
                            "line {}: at most {MAX_CLIPBOARD_EXCLUSIONS} clipboard exclusions are supported",
                            lineno + 1
                        ));
                    } else {
                        clipboard_exclusions.push(item.to_string());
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
        s.snippets = snippets;
        s.favorites = favorites;
        s.clipboard_exclusions = clipboard_exclusions;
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
            if ql.alias.is_empty() {
                out.push_str(&format!("quicklink={} | {}\n", ql.label, ql.url));
            } else {
                out.push_str(&format!(
                    "quicklink={} | {} | {}\n",
                    ql.label, ql.url, ql.alias
                ));
            }
        }
        for snippet in &self.snippets {
            out.push_str(&format!("snippet={}\n", snippet_to_line(snippet)));
        }
        for favorite in &self.favorites {
            out.push_str(&format!("favorite={} | {}\n", favorite.kind, favorite.key));
        }
        out.push_str(&format!(
            "clipboard_history_enabled={}\n",
            if self.clipboard_history_enabled {
                "true"
            } else {
                "false"
            }
        ));
        out.push_str(&format!(
            "clipboard_history_paused={}\n",
            if self.clipboard_history_paused {
                "true"
            } else {
                "false"
            }
        ));
        for exclusion in &self.clipboard_exclusions {
            out.push_str(&format!("clipboard_exclude={}\n", exclusion));
        }
        out.push_str(&format!(
            "clipboard_retention_days={}\n",
            self.clipboard_retention_days
        ));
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
    let parts: Vec<&str> = value.split('|').map(str::trim).collect();
    if parts.len() < 2 || parts.len() > 3 {
        return Err("quicklink must be 'Label | https://…' or 'Label | URL | alias'".to_string());
    }
    let (label, url) = (parts[0], parts[1]);
    if label.is_empty() {
        return Err("quicklink label is empty".to_string());
    }
    if label.chars().any(|c| c.is_control()) {
        return Err("quicklink label contains control characters".to_string());
    }
    validate_url(url)?;
    let alias = normalize_alias(parts.get(2).copied().unwrap_or(""));
    if !alias.is_empty() && !valid_quicklink_alias(&alias) {
        return Err(
            "quicklink alias must be 1-32 letters, digits, dots, dashes or underscores".to_string(),
        );
    }
    Ok(QuickLink {
        label: label.to_string(),
        url: url.to_string(),
        alias,
    })
}

pub fn parse_favorite_ref(value: &str) -> Result<FavoriteRef, String> {
    let (kind, key) = value
        .split_once('|')
        .ok_or_else(|| "favorite must be 'app|quicklink|snippet | key'".to_string())?;
    let kind = kind.trim().to_ascii_lowercase();
    if !matches!(kind.as_str(), "app" | "quicklink" | "snippet") {
        return Err("favorite kind must be app, quicklink or snippet".to_string());
    }
    let key = key.trim();
    if key.is_empty() || key.len() > 2048 || key.chars().any(|c| c.is_control()) {
        return Err("favorite key is empty, too long or contains control characters".to_string());
    }
    Ok(FavoriteRef {
        kind,
        key: key.to_string(),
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
                alias: "docs".to_string(),
            }],
            snippets: vec![Snippet {
                name: "sig".to_string(),
                text: "Best,\nPrakhar {date}".to_string(),
            }],
            favorites: vec![
                FavoriteRef {
                    kind: "app".to_string(),
                    key: "org.gnome.Calculator.desktop".to_string(),
                },
                FavoriteRef {
                    kind: "quicklink".to_string(),
                    key: "https://example.com/docs".to_string(),
                },
            ],
            clipboard_history_enabled: true,
            clipboard_history_paused: true,
            clipboard_exclusions: vec!["password=".to_string()],
            clipboard_retention_days: 30,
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
        assert_eq!(parsed.quicklinks[0].alias, "docs");
        assert_eq!(parsed.snippets.len(), 1);
        assert_eq!(parsed.snippets[0].name, "sig");
        assert_eq!(parsed.snippets[0].text, "Best,\nPrakhar {date}");
        assert_eq!(parsed.favorites.len(), 2);
        assert_eq!(parsed.favorites[0].kind, "app");
        assert!(parsed.clipboard_history_enabled);
        assert!(parsed.clipboard_history_paused);
        assert_eq!(parsed.clipboard_exclusions, vec!["password=".to_string()]);
        assert_eq!(parsed.clipboard_retention_days, 30);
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
        assert_eq!(s.quicklinks[0].alias, "");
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
    #[test]
    fn quicklink_alias_snippet_and_favorite_validation() {
        let ql = parse_quicklink("GitHub | https://github.com | GH").unwrap();
        assert_eq!(ql.alias, "gh");
        assert!(parse_quicklink("GitHub | https://github.com | bad alias").is_err());
        assert!(parse_quicklink("GitHub | https://github.com | a | b").is_err());
        // Backward-compatible quicklink without alias.
        let legacy = parse_quicklink("Docs | https://example.com").unwrap();
        assert_eq!(legacy.alias, "");
        assert_eq!(
            parse_favorite_ref("App | /Applications/Safari.app")
                .unwrap()
                .kind,
            "app"
        );
        assert!(parse_favorite_ref("tool | x").is_err());
        let text = "quicklink=GitHub | https://github.com | gh\nquicklink=Mirror | https://example.com | gh\nsnippet=sig | Hi {date}\nsnippet=bad name | x\nfavorite=app | org.gnome.Calculator.desktop\nfavorite=snippet | sig\nclipboard_history_enabled=true\nclipboard_history_paused=yes\nclipboard_exclude=secret\nclipboard_exclude=secret\n";
        let (s, warnings) = Settings::parse(text);
        assert_eq!(s.quicklinks.len(), 1);
        assert_eq!(s.snippets.len(), 1);
        assert!(warnings
            .iter()
            .any(|w| w.contains("used more than once") && w.contains("alias")));
        assert!(warnings.iter().any(|w| w.contains("snippet name")));
        assert_eq!(s.favorites.len(), 2);
        assert!(s.clipboard_history_enabled);
        assert!(s.clipboard_history_paused);
        assert_eq!(s.clipboard_exclusions, vec!["secret".to_string()]);
        let (legacy, warnings) = Settings::parse("quicklink=Docs | https://example.com\n");
        assert!(warnings.is_empty());
        assert_eq!(legacy.quicklinks[0].alias, "");
    }
    #[test]
    fn clipboard_retention_defaults_backcompat_and_validation() {
        let (legacy, warnings) = Settings::parse("clipboard_history_enabled=true\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            legacy.clipboard_retention_days,
            DEFAULT_CLIPBOARD_RETENTION_DAYS
        );
        let (configured, warnings) =
            Settings::parse("clipboard_retention_days=45\nclipboard_history_enabled=true\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(configured.clipboard_retention_days, 45);
        let text = configured.to_text();
        assert!(text.contains("clipboard_retention_days=45"));
        for bad in ["0", "366", "abc", "-1"] {
            let (s, warnings) = Settings::parse(&format!("clipboard_retention_days={bad}\n"));
            assert_eq!(s.clipboard_retention_days, DEFAULT_CLIPBOARD_RETENTION_DAYS);
            assert_eq!(warnings.len(), 1, "{bad}: {warnings:?}");
        }
    }
}
