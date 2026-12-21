//! Privacy-preserving frecency storage for the native ports.
//!
//! Only opaque 128-bit FNV-1a keys (`kind:identifier` hashed), use counts and
//! last-used timestamps are persisted. Raw queries, file paths, app names and
//! launch targets never appear in the file.

use crate::history::path_key;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const USAGE_VERSION: u32 = 1;
pub const MAX_USAGE_ENTRIES: usize = 512;
const BOOST_PER_USE: i64 = 4;
const MAX_USES_COUNTED: u32 = 10;
const MAX_BOOST: i64 = 50;

static SAVE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredEntry {
    key: String,
    uses: u32,
    last_used: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredUsage {
    version: u32,
    entries: Vec<StoredEntry>,
}

#[derive(Debug, Default)]
pub struct UsageStore {
    path: Option<PathBuf>,
    entries: HashMap<String, StoredEntry>,
    dirty: bool,
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn replacement_file(path: &Path, temp: &Path) -> std::io::Result<()> {
    match std::fs::rename(temp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            // Windows cannot atomically rename over an existing file.
            #[cfg(windows)]
            {
                if path.exists() {
                    let _ = std::fs::remove_file(path);
                    return std::fs::rename(temp, path);
                }
            }
            Err(err)
        }
    }
}

impl UsageStore {
    /// Load usage from `path`. `None` keeps an in-memory store (tests, smoke).
    pub fn load(path: Option<PathBuf>) -> (Self, Option<String>) {
        let mut store = Self {
            path,
            entries: HashMap::new(),
            dirty: false,
        };
        let Some(path) = store.path.clone() else {
            return (store, None);
        };
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<StoredUsage>(&bytes) {
                Ok(stored) if stored.version == USAGE_VERSION => {
                    for entry in stored.entries {
                        if entry.key.len() == 32
                            && entry.key.chars().all(|c| c.is_ascii_hexdigit())
                            && entry.uses > 0
                        {
                            store.entries.insert(entry.key.clone(), entry);
                        }
                    }
                    store.enforce_limit();
                    (store, None)
                }
                Ok(_) | Err(_) => (
                    store,
                    Some("usage file was unreadable or incompatible; starting fresh".to_owned()),
                ),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (store, None),
            Err(_) => (
                store,
                Some("usage file could not be read; starting fresh".to_owned()),
            ),
        }
    }

    pub fn key(kind: &str, identifier: &str) -> String {
        path_key(&format!("{kind}:{identifier}"))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn enforce_limit(&mut self) -> bool {
        if self.entries.len() <= MAX_USAGE_ENTRIES {
            return false;
        }
        let mut ordered: Vec<(String, u64, u32)> = self
            .entries
            .iter()
            .map(|(key, entry)| (key.clone(), entry.last_used, entry.uses))
            .collect();
        ordered.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.cmp(&b.2)).then(a.0.cmp(&b.0)));
        let to_remove = self.entries.len() - MAX_USAGE_ENTRIES;
        for (key, _, _) in ordered.into_iter().take(to_remove) {
            self.entries.remove(&key);
        }
        true
    }

    /// Frecency boost in `0..=50`, deterministic for a given `now`.
    pub fn boost(&self, kind: &str, identifier: &str, now: u64) -> i64 {
        let key = Self::key(kind, identifier);
        let Some(entry) = self.entries.get(&key) else {
            return 0;
        };
        let base = (entry.uses.min(MAX_USES_COUNTED) as i64) * BOOST_PER_USE;
        let age = now.saturating_sub(entry.last_used);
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

    /// Record one successful open/copy and persist best-effort.
    pub fn record(&mut self, kind: &str, identifier: &str, now: u64) -> Result<(), String> {
        let kind = kind.trim();
        if kind.is_empty() || identifier.trim().is_empty() {
            return Err("usage key is empty".to_owned());
        }
        if kind.len() > 32 || identifier.len() > 8_192 {
            return Err("usage key is too long".to_owned());
        }
        // Hash the exact identifier so boosting and recording use one identity.
        let key = Self::key(kind, identifier);
        let entry = self
            .entries
            .entry(key.clone())
            .or_insert_with(|| StoredEntry {
                key,
                uses: 0,
                last_used: 0,
            });
        entry.uses = entry.uses.saturating_add(1);
        entry.last_used = now;
        self.enforce_limit();
        self.dirty = true;
        self.save()
    }

    /// Persist atomically when dirty. Error strings never contain file paths or
    /// user identifiers.
    pub fn save(&mut self) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        let Some(path) = self.path.clone() else {
            self.dirty = false;
            return Ok(());
        };
        let mut entries: Vec<StoredEntry> = self.entries.values().cloned().collect();
        entries.sort_by(|a, b| a.key.cmp(&b.key));
        let stored = StoredUsage {
            version: USAGE_VERSION,
            entries,
        };
        let bytes =
            serde_json::to_vec(&stored).map_err(|_| "usage could not be serialized".to_owned())?;
        let Some(parent) = path.parent() else {
            return Err("usage directory is unavailable".to_owned());
        };
        if std::fs::create_dir_all(parent).is_err() {
            return Err("usage directory could not be created".to_owned());
        }
        let counter = SAVE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = parent.join(format!(
            ".usage-{}-{}-{}.tmp",
            std::process::id(),
            now_epoch_secs(),
            counter
        ));
        let result = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&temp_path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            replacement_file(&path, &temp_path)?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.dirty = false;
                Ok(())
            }
            Err(err) => {
                let _ = std::fs::remove_file(&temp_path);
                Err(format!("usage could not be saved: {}", err.kind()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-core-usage-{}-{}-{}-{}",
            name,
            std::process::id(),
            now_epoch_secs(),
            SAVE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn boost_is_bounded_and_decays_with_age() {
        let dir = temp_dir("boost");
        let path = dir.join("usage.json");
        let (mut store, diag) = UsageStore::load(Some(path.clone()));
        assert!(diag.is_none());
        let now = 1_760_000_000u64;
        assert_eq!(store.boost("app", "Calculator", now), 0);
        store.record("app", "Calculator", now).unwrap();
        let fresh = store.boost("app", "Calculator", now + 10);
        let day = store.boost("app", "Calculator", now + 2 * 86_400);
        let old = store.boost("app", "Calculator", now + 40 * 86_400);
        assert!(fresh > day && day > old && old > 0);
        for _ in 0..100 {
            store.record("app", "Calculator", now).unwrap();
        }
        assert_eq!(store.boost("app", "Calculator", now), MAX_BOOST);

        let reloaded = UsageStore::load(Some(path)).0;
        assert!(reloaded.boost("app", "Calculator", now) > 0);
        assert_eq!(reloaded.boost("file", "Calculator", now), 0);
    }

    #[test]
    fn file_is_hashed_and_never_contains_identifiers() {
        let dir = temp_dir("privacy");
        let path = dir.join("usage.json");
        let (mut store, _) = UsageStore::load(Some(path.clone()));
        let secret = "/Users/demo/Documents/private-notes.txt";
        store.record("file", secret, 1_760_000_000).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("private-notes"));
        assert!(!raw.contains("Documents"));
        assert!(!raw.contains("file:"));
        assert!(raw.contains(&UsageStore::key("file", secret)));
        assert!(serde_json::from_str::<serde_json::Value>(&raw).is_ok());
    }

    #[test]
    fn store_is_bounded_and_recovers_from_corruption() {
        let dir = temp_dir("bounds");
        let path = dir.join("usage.json");
        let (mut store, _) = UsageStore::load(Some(path.clone()));
        for index in 0..(MAX_USAGE_ENTRIES + 20) {
            store
                .record("app", &format!("app-{index}"), 1_760_000_000 + index as u64)
                .unwrap();
        }
        assert_eq!(store.len(), MAX_USAGE_ENTRIES);
        let raw = std::fs::read_to_string(&path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            parsed["entries"].as_array().unwrap().len(),
            MAX_USAGE_ENTRIES
        );

        std::fs::write(&path, b"{definitely not json").unwrap();
        let (fresh, diag) = UsageStore::load(Some(path));
        assert!(fresh.is_empty());
        assert!(diag.is_some());
    }

    #[test]
    fn empty_keys_are_rejected() {
        let (mut store, _) = UsageStore::load(None);
        assert!(store.record("", "x", 1).is_err());
        assert!(store.record("app", "   ", 1).is_err());
        assert!(store.save().is_ok());
    }
}
