//! Local, privacy-preserving launch usage for Linux.
//!
//! The persisted file remains `$XDG_STATE_HOME/keyriven/usage.json` and stays
//! backward compatible with the existing `{"counts":{...}}` shape. New writes
//! add `last_used` timestamps so ranking can apply a modest bounded
//! frequency/recency bonus (max 50) without storing queries, selections, or
//! clipboard text. Only identifiers for successful app launches and built-in
//! command invocations are recorded.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

pub const MAX_USAGE_ENTRIES: usize = 512;
const BOOST_PER_USE: i64 = 4;
const MAX_USES_COUNTED: u64 = 10;
const MAX_BOOST: i64 = 50;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageStore {
    pub counts: HashMap<String, u64>,
    pub last_used: HashMap<String, u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct UsageFile {
    #[serde(default)]
    counts: HashMap<String, u64>,
    #[serde(default)]
    last_used: HashMap<String, u64>,
}

impl UsageStore {
    pub fn load(path: &Path) -> UsageStore {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let file = serde_json::from_str::<UsageFile>(&text).unwrap_or_default();
                let mut store = UsageStore {
                    counts: file.counts,
                    last_used: file.last_used,
                };
                store.enforce_limit();
                store
            }
            Err(_) => UsageStore::default(),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut store = self.clone();
        store.enforce_limit();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = UsageFile {
            counts: store.counts,
            last_used: store.last_used,
        };
        let text = serde_json::to_string(&file).unwrap_or_else(|_| "{}".to_string());
        std::fs::write(path, text)
    }

    /// Record one successful app launch or built-in command invocation.
    pub fn record_success(&mut self, identifier: &str, now: u64) {
        if identifier.trim().is_empty() {
            return;
        }
        let count = self.counts.entry(identifier.to_string()).or_insert(0);
        *count = count.saturating_add(1);
        self.last_used.insert(identifier.to_string(), now);
        self.enforce_limit();
    }

    /// Deterministic bounded frequency/recency bonus in `0..=50`.
    pub fn boost(&self, identifier: &str, now: u64) -> i64 {
        let uses = self.counts.get(identifier).copied().unwrap_or(0);
        if uses == 0 {
            return 0;
        }
        let base = (uses.min(MAX_USES_COUNTED) as i64) * BOOST_PER_USE;
        let last = self.last_used.get(identifier).copied().unwrap_or(0);
        let age = now.saturating_sub(last);
        let recency = if age <= 3_600 {
            10
        } else if age <= 86_400 {
            7
        } else if age <= 7 * 86_400 {
            4
        } else if age <= 30 * 86_400 {
            1
        } else {
            0
        };
        (base + recency).min(MAX_BOOST)
    }

    pub fn len(&self) -> usize {
        self.counts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.counts.is_empty()
    }

    fn enforce_limit(&mut self) {
        if self.counts.len() <= MAX_USAGE_ENTRIES {
            self.last_used
                .retain(|identifier, _| self.counts.contains_key(identifier));
            return;
        }
        let mut ordered: Vec<(String, u64, u64)> = self
            .counts
            .iter()
            .map(|(identifier, count)| {
                (
                    identifier.clone(),
                    *count,
                    self.last_used.get(identifier).copied().unwrap_or(0),
                )
            })
            .collect();
        // Drop least-used first, then oldest, then deterministic identifier.
        ordered.sort_by(|a, b| {
            a.1.cmp(&b.1)
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.0.cmp(&b.0))
        });
        let drop_n = self.counts.len() - MAX_USAGE_ENTRIES;
        for (identifier, _, _) in ordered.into_iter().take(drop_n) {
            self.counts.remove(&identifier);
            self.last_used.remove(&identifier);
        }
        self.last_used
            .retain(|identifier, _| self.counts.contains_key(identifier));
    }
}

pub fn load_usage() -> UsageStore {
    UsageStore::load(&crate::settings::usage_path())
}

pub fn save_usage(usage: &UsageStore) {
    let _ = usage.save(&crate::settings::usage_path());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_usage(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-desktop-usage-{}-{}-{}",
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
    fn loads_legacy_counts_and_persists_recency_without_query_data() {
        let path = temp_usage("legacy");
        std::fs::write(&path, r#"{"counts":{"org.gnome.Calculator.desktop":4}}"#).unwrap();
        let mut store = UsageStore::load(&path);
        assert_eq!(store.counts.get("org.gnome.Calculator.desktop"), Some(&4));
        assert_eq!(
            store.boost("org.gnome.Calculator.desktop", 1_760_000_010),
            16
        );

        store.record_success("command:clipboard-history", 1_760_000_000);
        store.record_success("org.gnome.Calculator.desktop", 1_760_000_000);
        store.save(&path).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("secret query"));
        assert!(raw.contains("last_used"));
        let reloaded = UsageStore::load(&path);
        assert_eq!(
            reloaded.boost("command:clipboard-history", 1_760_000_010),
            14
        );
        assert_eq!(
            reloaded.counts.get("org.gnome.Calculator.desktop"),
            Some(&5)
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn bonus_is_bounded_by_frequency_recency_and_capacity() {
        let path = temp_usage("bounds");
        let mut store = UsageStore::default();
        let now = 1_760_000_000u64;
        assert_eq!(store.boost("missing", now), 0);
        for _ in 0..100 {
            store.record_success("app-a", now);
            store.record_success("app-b", now);
        }
        assert_eq!(store.boost("app-a", now + 10), 50);
        assert_eq!(store.boost("app-a", now + 2 * 86_400), 44);
        assert_eq!(store.boost("app-a", now + 45 * 86_400), 40);
        for index in 0..(MAX_USAGE_ENTRIES + 20) {
            store.record_success(&format!("app-{index}"), now + index as u64);
        }
        assert_eq!(store.len(), MAX_USAGE_ENTRIES);
        assert!(store.last_used.len() <= MAX_USAGE_ENTRIES);
        store.save(&path).unwrap();
        let reloaded = UsageStore::load(&path);
        assert_eq!(reloaded.len(), MAX_USAGE_ENTRIES);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
