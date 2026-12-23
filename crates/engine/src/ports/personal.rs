//! Locally persisted launcher personalization shared by the native ports:
//! favorites, quicklink aliases, snippets and clipboard-history preferences.
//!
//! Only explicitly user-configured data is stored here. Nothing is sent over
//! the network, nothing is logged, and invalid entries are rejected without
//! echoing their content back in errors.

use crate::util::truncate_text;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const PERSONALIZATION_VERSION: u32 = 1;
pub const MAX_FAVORITES: usize = 200;
pub const MAX_QUICKLINKS: usize = 200;
pub const MAX_SNIPPETS: usize = 200;
pub const MAX_QUICKLINK_LABEL_BYTES: usize = 160;
pub const MAX_QUICKLINK_URL_BYTES: usize = 2_048;
pub const MAX_ALIAS_BYTES: usize = 32;
pub const MAX_SNIPPET_NAME_BYTES: usize = 48;
pub const MAX_SNIPPET_TEMPLATE_BYTES: usize = 16_384;
pub const MAX_SNIPPET_RENDERED_BYTES: usize = 16_384;
pub const MAX_EXCLUSIONS: usize = 32;
pub const MAX_EXCLUSION_BYTES: usize = 256;
pub const DEFAULT_CLIPBOARD_RETENTION_DAYS: u32 = 7;
pub const MIN_CLIPBOARD_RETENTION_DAYS: u32 = 1;
pub const MAX_CLIPBOARD_RETENTION_DAYS: u32 = 365;

pub fn default_clipboard_retention_days() -> u32 {
    DEFAULT_CLIPBOARD_RETENTION_DAYS
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Quicklink {
    pub label: String,
    pub url: String,
    #[serde(default)]
    pub alias: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Snippet {
    pub name: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Favorite {
    pub kind: String,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Personalization {
    #[serde(default)]
    pub favorites: Vec<Favorite>,
    #[serde(default)]
    pub quicklinks: Vec<Quicklink>,
    #[serde(default)]
    pub snippets: Vec<Snippet>,
    #[serde(default)]
    pub clipboard_enabled: bool,
    #[serde(default)]
    pub clipboard_paused: bool,
    #[serde(default)]
    pub clipboard_exclusions: Vec<String>,
    #[serde(default = "default_clipboard_retention_days")]
    pub clipboard_retention_days: u32,
}

impl Default for Personalization {
    fn default() -> Self {
        Self {
            favorites: Vec::new(),
            quicklinks: Vec::new(),
            snippets: Vec::new(),
            clipboard_enabled: false,
            clipboard_paused: false,
            clipboard_exclusions: Vec::new(),
            clipboard_retention_days: DEFAULT_CLIPBOARD_RETENTION_DAYS,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredPersonalization {
    version: u32,
    #[serde(flatten)]
    data: Personalization,
}

fn valid_alias(alias: &str) -> bool {
    let alias = alias.trim();
    !alias.is_empty()
        && alias.len() <= MAX_ALIAS_BYTES
        && alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn valid_snippet_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.len() <= MAX_SNIPPET_NAME_BYTES
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub fn normalize_alias(alias: &str) -> String {
    alias.trim().to_ascii_lowercase()
}

/// Validate a quicklink target: http/https only, real host, no whitespace or
/// control characters. Query strings and fragments are allowed for quicklinks.
pub fn validate_quicklink_url(url: &str) -> Result<(), String> {
    let url = url.trim();
    if url.is_empty() || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("quicklink URL must not contain whitespace or control characters".to_string());
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| "quicklink URL must start with http:// or https://".to_string())?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err("quicklink URL must have a valid host".to_string());
    }
    let host = authority.split(':').next().unwrap_or("");
    if host.is_empty() || (!host.contains('.') && host != "localhost") {
        return Err("quicklink URL has no valid host".to_string());
    }
    Ok(())
}

/// Validate and normalize one quicklink. `alias` is optional and lowercase.
pub fn normalize_quicklink(label: &str, url: &str, alias: &str) -> Result<Quicklink, String> {
    let label = label.trim();
    if label.is_empty() {
        return Err("quicklink label must not be empty".to_string());
    }
    if label.len() > MAX_QUICKLINK_LABEL_BYTES {
        return Err("quicklink label is too long".to_string());
    }
    if label.chars().any(|c| c.is_control()) {
        return Err("quicklink label contains control characters".to_string());
    }
    let url = url.trim();
    if url.len() > MAX_QUICKLINK_URL_BYTES {
        return Err("quicklink URL is too long".to_string());
    }
    validate_quicklink_url(url)?;
    let alias = normalize_alias(alias);
    if !alias.is_empty() && !valid_alias(&alias) {
        return Err(
            "quicklink alias must be 1-32 letters, digits, dots, dashes or underscores".to_string(),
        );
    }
    Ok(Quicklink {
        label: label.to_string(),
        url: url.to_string(),
        alias,
    })
}

/// Validate and normalize one snippet. Text is plain text; `{date}` is
/// expanded when rendered, never while editing.
pub fn normalize_snippet(name: &str, text: &str) -> Result<Snippet, String> {
    let name = name.trim().to_ascii_lowercase();
    if !valid_snippet_name(&name) {
        return Err(
            "snippet name must be 1-48 letters, digits, dots, dashes or underscores".to_string(),
        );
    }
    if text.len() > MAX_SNIPPET_TEMPLATE_BYTES {
        return Err("snippet text is too long".to_string());
    }
    if text.trim().is_empty() {
        return Err("snippet text must not be empty".to_string());
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err("snippet text contains unsupported control characters".to_string());
    }
    Ok(Snippet {
        name,
        text: text.replace("\r\n", "\n").replace('\r', "\n"),
    })
}

/// Expand `{date}` in a snippet template with a caller-supplied local date
/// (for example `2026-12-22`). Deterministic and testable: no clock access.
pub fn expand_snippet(template: &str, date: &str) -> String {
    let date = date.trim();
    let safe_date: String = date
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '-')
        .take(10)
        .collect();
    let expanded = template.replace("{date}", &safe_date);
    truncate_text(&expanded, MAX_SNIPPET_RENDERED_BYTES)
}

/// Format a UTC Unix timestamp as `YYYY-MM-DD` (fallback when a native client
/// does not provide a local date string).
pub fn utc_date_from_epoch(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

fn sanitize_text(value: &str, max_bytes: usize) -> String {
    let mut text: String = value
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .collect();
    text = text.trim().to_string();
    truncate_text(&text, max_bytes)
}

fn sanitize_for_load(data: Personalization) -> Personalization {
    let mut favorites = Vec::new();
    let mut seen_fav = std::collections::HashSet::new();
    for fav in data.favorites.into_iter().take(MAX_FAVORITES * 2) {
        let kind = fav.kind.trim().to_ascii_lowercase();
        if !matches!(kind.as_str(), "app" | "quicklink" | "snippet") {
            continue;
        }
        let key = truncate_text(fav.key.trim(), 2_048);
        if key.is_empty() || !seen_fav.insert((kind.clone(), key.clone())) {
            continue;
        }
        favorites.push(Favorite { kind, key });
        if favorites.len() >= MAX_FAVORITES {
            break;
        }
    }

    let mut quicklinks = Vec::new();
    let mut seen_alias = std::collections::HashSet::new();
    for ql in data.quicklinks.into_iter().take(MAX_QUICKLINKS * 2) {
        let Ok(ql) = normalize_quicklink(&ql.label, &ql.url, &ql.alias) else {
            continue;
        };
        if !ql.alias.is_empty() && !seen_alias.insert(ql.alias.clone()) {
            continue;
        }
        quicklinks.push(ql);
        if quicklinks.len() >= MAX_QUICKLINKS {
            break;
        }
    }

    let mut snippets = Vec::new();
    let mut seen_name = std::collections::HashSet::new();
    for sn in data.snippets.into_iter().take(MAX_SNIPPETS * 2) {
        let Ok(sn) = normalize_snippet(&sn.name, &sn.text) else {
            continue;
        };
        if !seen_name.insert(sn.name.clone()) {
            continue;
        }
        snippets.push(sn);
        if snippets.len() >= MAX_SNIPPETS {
            break;
        }
    }

    let mut exclusions = Vec::new();
    for item in data
        .clipboard_exclusions
        .into_iter()
        .take(MAX_EXCLUSIONS * 2)
    {
        let item = item.trim().to_string();
        if item.is_empty() || item.len() > MAX_EXCLUSION_BYTES {
            continue;
        }
        if exclusions
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(&item))
        {
            continue;
        }
        exclusions.push(item);
        if exclusions.len() >= MAX_EXCLUSIONS {
            break;
        }
    }

    let clipboard_retention_days = if data.clipboard_retention_days == 0 {
        DEFAULT_CLIPBOARD_RETENTION_DAYS
    } else {
        data.clipboard_retention_days
            .clamp(MIN_CLIPBOARD_RETENTION_DAYS, MAX_CLIPBOARD_RETENTION_DAYS)
    };

    Personalization {
        favorites,
        quicklinks,
        snippets,
        clipboard_enabled: data.clipboard_enabled,
        clipboard_paused: data.clipboard_paused,
        clipboard_exclusions: exclusions,
        clipboard_retention_days,
    }
}

/// Validate a full personalization payload from the UI/API. Errors are
/// readable and never contain the invalid value's raw text beyond safe limits.
pub fn validate_personalization(data: Personalization) -> Result<Personalization, String> {
    if data.favorites.len() > MAX_FAVORITES {
        return Err(format!("at most {MAX_FAVORITES} favorites are supported"));
    }
    if data.quicklinks.len() > MAX_QUICKLINKS {
        return Err(format!("at most {MAX_QUICKLINKS} quicklinks are supported"));
    }
    if data.snippets.len() > MAX_SNIPPETS {
        return Err(format!("at most {MAX_SNIPPETS} snippets are supported"));
    }
    if data.clipboard_exclusions.len() > MAX_EXCLUSIONS {
        return Err(format!(
            "at most {MAX_EXCLUSIONS} clipboard exclusions are supported"
        ));
    }
    if !(MIN_CLIPBOARD_RETENTION_DAYS..=MAX_CLIPBOARD_RETENTION_DAYS)
        .contains(&data.clipboard_retention_days)
    {
        return Err(format!(
            "clipboard retention must be {MIN_CLIPBOARD_RETENTION_DAYS}-{MAX_CLIPBOARD_RETENTION_DAYS} days"
        ));
    }

    let mut favorites = Vec::with_capacity(data.favorites.len());
    let mut seen_fav = std::collections::HashSet::new();
    for fav in data.favorites {
        let kind = fav.kind.trim().to_ascii_lowercase();
        if !matches!(kind.as_str(), "app" | "quicklink" | "snippet") {
            return Err("favorite kind must be app, quicklink or snippet".to_string());
        }
        let key = fav.key.trim().to_string();
        if key.is_empty() || key.len() > 2_048 {
            return Err("favorite key is empty or too long".to_string());
        }
        if key.chars().any(|c| c.is_control()) {
            return Err("favorite key contains control characters".to_string());
        }
        if seen_fav.insert((kind.clone(), key.clone())) {
            favorites.push(Favorite { kind, key });
        }
    }

    let mut quicklinks = Vec::with_capacity(data.quicklinks.len());
    let mut seen_alias = std::collections::HashSet::new();
    for ql in data.quicklinks {
        let ql = normalize_quicklink(&ql.label, &ql.url, &ql.alias)?;
        if !ql.alias.is_empty() && !seen_alias.insert(ql.alias.clone()) {
            return Err(format!(
                "quicklink alias '{}' is used more than once",
                ql.alias
            ));
        }
        quicklinks.push(ql);
    }

    let mut snippets = Vec::with_capacity(data.snippets.len());
    let mut seen_name = std::collections::HashSet::new();
    for sn in data.snippets {
        let sn = normalize_snippet(&sn.name, &sn.text)?;
        if !seen_name.insert(sn.name.clone()) {
            return Err(format!("snippet name '{}' is used more than once", sn.name));
        }
        snippets.push(sn);
    }

    let mut exclusions: Vec<String> = Vec::new();
    for item in data.clipboard_exclusions {
        let item = item.trim().to_string();
        if item.is_empty() {
            continue;
        }
        if item.len() > MAX_EXCLUSION_BYTES {
            return Err("clipboard exclusion is too long".to_string());
        }
        if item.chars().any(|c| c.is_control()) {
            return Err("clipboard exclusion contains control characters".to_string());
        }
        if !exclusions
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&item))
        {
            exclusions.push(item);
        }
    }

    Ok(Personalization {
        favorites,
        quicklinks,
        snippets,
        clipboard_enabled: data.clipboard_enabled,
        clipboard_paused: data.clipboard_paused,
        clipboard_exclusions: exclusions,
        clipboard_retention_days: data.clipboard_retention_days,
    })
}

impl Personalization {
    pub fn is_favorite(&self, kind: &str, key: &str) -> bool {
        let kind = kind.trim().to_ascii_lowercase();
        self.favorites
            .iter()
            .any(|fav| fav.kind == kind && fav.key == key)
    }

    pub fn toggle_favorite(&mut self, kind: &str, key: &str) -> Result<bool, String> {
        let kind = kind.trim().to_ascii_lowercase();
        if !matches!(kind.as_str(), "app" | "quicklink" | "snippet") {
            return Err("favorite kind must be app, quicklink or snippet".to_string());
        }
        let key = key.trim();
        if key.is_empty() || key.len() > 2_048 || key.chars().any(|c| c.is_control()) {
            return Err("favorite key is invalid".to_string());
        }
        if let Some(index) = self
            .favorites
            .iter()
            .position(|fav| fav.kind == kind && fav.key == key)
        {
            self.favorites.remove(index);
            Ok(false)
        } else {
            if self.favorites.len() >= MAX_FAVORITES {
                return Err(format!("at most {MAX_FAVORITES} favorites are supported"));
            }
            self.favorites.push(Favorite {
                kind,
                key: key.to_string(),
            });
            Ok(true)
        }
    }

    pub fn snippet_by_name(&self, name: &str) -> Option<&Snippet> {
        let name = name.trim().to_ascii_lowercase();
        self.snippets.iter().find(|sn| sn.name == name)
    }

    pub fn quicklink_by_alias(&self, alias: &str) -> Option<&Quicklink> {
        let alias = normalize_alias(alias);
        if alias.is_empty() {
            return None;
        }
        self.quicklinks.iter().find(|ql| ql.alias == alias)
    }
}

fn personalization_path_for(usage_path: &Path) -> std::path::PathBuf {
    usage_path.with_file_name("personalization.json")
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("personalization directory is unavailable".to_string());
    };
    if std::fs::create_dir_all(parent).is_err() {
        return Err("personalization directory could not be created".to_string());
    }
    let counter = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp = parent.join(format!(
        ".personalization-{}-{}.tmp",
        std::process::id(),
        counter
    ));
    let write_result = (|| -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        use std::io::Write;
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        match std::fs::rename(&temp, path) {
            Ok(()) => Ok(()),
            Err(err) => {
                #[cfg(windows)]
                {
                    if path.exists() {
                        let _ = std::fs::remove_file(path);
                        return std::fs::rename(&temp, path);
                    }
                }
                Err(err)
            }
        }
    })();
    if write_result.is_err() {
        let _ = std::fs::remove_file(&temp);
        return Err("personalization could not be saved".to_string());
    }
    Ok(())
}

/// Load local personalization for `usage_path`. Missing files yield defaults;
/// corrupt or invalid data is ignored safely with a generic diagnostic.
pub fn load_personalization(usage_path: Option<&Path>) -> (Personalization, Option<String>) {
    let Some(path) = usage_path.map(personalization_path_for) else {
        return (Personalization::default(), None);
    };
    match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<StoredPersonalization>(&bytes) {
            Ok(stored) if stored.version == PERSONALIZATION_VERSION => {
                (sanitize_for_load(stored.data), None)
            }
            _ => (
                Personalization::default(),
                Some(
                    "personalization file was unreadable or incompatible; starting fresh"
                        .to_string(),
                ),
            ),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            (Personalization::default(), None)
        }
        Err(_) => (
            Personalization::default(),
            Some("personalization file could not be read; starting fresh".to_string()),
        ),
    }
}

/// Persist validated personalization atomically beside the usage file.
pub fn save_personalization(
    usage_path: Option<&Path>,
    data: &Personalization,
) -> Result<(), String> {
    let Some(path) = usage_path.map(personalization_path_for) else {
        return Ok(());
    };
    let stored = StoredPersonalization {
        version: PERSONALIZATION_VERSION,
        data: data.clone(),
    };
    let bytes = serde_json::to_vec(&stored)
        .map_err(|_| "personalization could not be serialized".to_string())?;
    atomic_write(&path, &bytes)
}

/// Bounded human preview for snippets: collapse whitespace to single spaces.
pub fn snippet_preview(rendered: &str, max_bytes: usize) -> String {
    let collapsed = rendered.split_whitespace().collect::<Vec<_>>().join(" ");
    sanitize_text(&collapsed, max_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_usage(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-personal-{}-{}-{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("usage.json")
    }

    #[test]
    fn validation_normalizes_quicklinks_aliases_and_snippets() {
        let ok = normalize_quicklink(" GitHub ", "https://github.com", " GH ").unwrap();
        assert_eq!(ok.label, "GitHub");
        assert_eq!(ok.alias, "gh");
        assert!(normalize_quicklink("Bad", "javascript:alert(1)", "").is_err());
        assert!(normalize_quicklink("Bad", "https://example.com", "has space").is_err());
        assert!(normalize_quicklink("", "https://example.com", "").is_err());

        let sn = normalize_snippet(" Sig ", "Best,\r\nme {date}\r\n").unwrap();
        assert_eq!(sn.name, "sig");
        assert_eq!(sn.text, "Best,\nme {date}\n");
        assert!(normalize_snippet("bad name", "x").is_err());
        assert!(normalize_snippet("sig", "   ").is_err());
        assert!(normalize_snippet("sig", &"x".repeat(MAX_SNIPPET_TEMPLATE_BYTES + 1)).is_err());
    }

    #[test]
    fn prefs_roundtrip_private_and_bounded() {
        let usage = temp_usage("roundtrip");
        let data = validate_personalization(Personalization {
            favorites: vec![Favorite {
                kind: "app".to_string(),
                key: "/Applications/Safari.app".to_string(),
            }],
            quicklinks: vec![Quicklink {
                label: "GitHub".to_string(),
                url: "https://github.com".to_string(),
                alias: "gh".to_string(),
            }],
            snippets: vec![Snippet {
                name: "sig".to_string(),
                text: "Regards {date}".to_string(),
            }],
            clipboard_enabled: true,
            clipboard_paused: false,
            clipboard_exclusions: vec!["secret-marker".to_string()],
            clipboard_retention_days: 30,
        })
        .unwrap();
        save_personalization(Some(&usage), &data).unwrap();
        let path = usage.with_file_name("personalization.json");
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("gh"));
        let (loaded, diag) = load_personalization(Some(&usage));
        assert!(diag.is_none());
        assert_eq!(loaded, data);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::remove_dir_all(usage.parent().unwrap()).unwrap();
    }

    #[test]
    fn corrupt_or_oversized_prefs_are_safely_ignored_and_sanitized() {
        let usage = temp_usage("corrupt");
        let path = usage.with_file_name("personalization.json");
        std::fs::write(&path, b"{not json").unwrap();
        let (loaded, diag) = load_personalization(Some(&usage));
        assert_eq!(loaded, Personalization::default());
        assert!(diag.is_some());

        let mut raw = Personalization::default();
        raw.quicklinks.push(Quicklink {
            label: "Bad".to_string(),
            url: "javascript:alert(1)".to_string(),
            alias: "bad".to_string(),
        });
        raw.snippets.push(Snippet {
            name: "ok".to_string(),
            text: "hello".to_string(),
        });
        save_personalization(Some(&usage), &raw).unwrap();
        let (loaded, diag) = load_personalization(Some(&usage));
        assert!(diag.is_none());
        assert!(loaded.quicklinks.is_empty());
        assert_eq!(loaded.snippets.len(), 1);
        assert!(validate_personalization(raw).is_err());
        std::fs::remove_dir_all(usage.parent().unwrap()).unwrap();
    }

    #[test]
    fn favorites_toggle_and_limits() {
        let mut prefs = Personalization::default();
        assert!(prefs
            .toggle_favorite("app", "/Applications/Safari.app")
            .unwrap());
        assert!(prefs.is_favorite("app", "/Applications/Safari.app"));
        assert!(!prefs
            .toggle_favorite("app", "/Applications/Safari.app")
            .unwrap());
        assert!(prefs.toggle_favorite("app", "x").is_ok());
        assert!(prefs.toggle_favorite("other", "x").is_err());
        for index in 0..MAX_FAVORITES {
            prefs.favorites.push(Favorite {
                kind: "app".to_string(),
                key: format!("k{index}"),
            });
        }
        assert!(prefs.toggle_favorite("app", "overflow").is_err());
    }

    #[test]
    fn snippet_expansion_and_utc_date_are_deterministic() {
        assert_eq!(
            expand_snippet("Hello, {date}!\nBye {date}", "2026-12-22"),
            "Hello, 2026-12-22!\nBye 2026-12-22"
        );
        assert_eq!(expand_snippet("plain", "2026-12-22"), "plain");
        assert_eq!(expand_snippet("{date}", "2026-12-22"), "2026-12-22");
        assert_eq!(utc_date_from_epoch(0), "1970-01-01");
        assert_eq!(utc_date_from_epoch(1_760_000_000), "2025-10-09");
        assert_eq!(utc_date_from_epoch(1_798_000_000), "2026-12-23");
        assert_eq!(snippet_preview("  a\n b  ", 100), "a b");
    }
    #[test]
    fn clipboard_retention_defaults_loads_old_files_validates_and_persists() {
        let usage = temp_usage("retention");
        let path = usage.with_file_name("personalization.json");
        // Old alpha.8 file shape has no clipboardRetentionDays field.
        std::fs::write(
            &path,
            br#"{"version":1,"favorites":[],"quicklinks":[],"snippets":[],"clipboardEnabled":true,"clipboardPaused":false,"clipboardExclusions":[]}"#,
        )
        .unwrap();
        let (old, diag) = load_personalization(Some(&usage));
        assert!(diag.is_none());
        assert_eq!(
            old.clipboard_retention_days,
            DEFAULT_CLIPBOARD_RETENTION_DAYS
        );

        assert_eq!(Personalization::default().clipboard_retention_days, 7);
        for invalid in [0u32, 366, 10_000] {
            let data = Personalization {
                clipboard_retention_days: invalid,
                ..Personalization::default()
            };
            assert!(validate_personalization(data).is_err(), "{invalid}");
        }
        let configured = Personalization {
            clipboard_retention_days: 30,
            ..Personalization::default()
        };
        let validated = validate_personalization(configured).unwrap();
        assert_eq!(validated.clipboard_retention_days, 30);
        save_personalization(Some(&usage), &validated).unwrap();
        let (loaded, diag) = load_personalization(Some(&usage));
        assert!(diag.is_none());
        assert_eq!(loaded.clipboard_retention_days, 30);

        // Out-of-range persisted values are sanitized on load.
        std::fs::write(&path, br#"{"version":1,"clipboardRetentionDays":0}"#).unwrap();
        let (clamped, _) = load_personalization(Some(&usage));
        assert_eq!(
            clamped.clipboard_retention_days,
            DEFAULT_CLIPBOARD_RETENTION_DAYS
        );
        std::fs::remove_dir_all(usage.parent().unwrap()).unwrap();
    }
}
