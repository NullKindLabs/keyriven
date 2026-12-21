//! Privacy-preserving history storage and frecency ranking.
//!
//! Desktop never reports copy/display selections back to the engine, and raw
//! queries, shell commands and MCP arguments must never be recorded. History
//! therefore stores only opaque 128-bit FNV-1a hashes of file paths that the
//! engine itself returned, plus usage counts and timestamps. This allows
//! previously useful files to rank higher on later searches without storing
//! any user input or path text.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const HISTORY_VERSION: u32 = 1;
const MAX_BOOST: i64 = 50;
const BOOST_PER_USE: i64 = 5;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredEntry {
    /// Hex-encoded 128-bit hash of the file path.
    key: String,
    uses: u32,
    last_used: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredFile {
    version: u32,
    entries: Vec<StoredEntry>,
}

impl Default for StoredFile {
    fn default() -> Self {
        Self {
            version: HISTORY_VERSION,
            entries: Vec::new(),
        }
    }
}

#[derive(Debug, Default)]
pub struct History {
    path: Option<PathBuf>,
    enabled: bool,
    max_entries: usize,
    entries: HashMap<String, StoredEntry>,
    dirty: bool,
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Stable 128-bit FNV-1a hash, returned as 32 lowercase hex characters.
pub fn path_key(path: &str) -> String {
    const OFFSET_BASIS: u128 = 0x6c62272e07bb014262b821756295c58d;
    const PRIME: u128 = 0x0000000001000000000000000000013b;
    let mut hash = OFFSET_BASIS;
    for byte in path.as_bytes() {
        hash ^= *byte as u128;
        hash = hash.wrapping_mul(PRIME);
    }
    format!("{hash:032x}")
}

impl History {
    pub fn disabled() -> Self {
        Self::default()
    }

    pub fn load(path: PathBuf, enabled: bool, max_entries: usize) -> (Self, Option<String>) {
        let mut history = Self {
            path: Some(path.clone()),
            enabled,
            max_entries,
            entries: HashMap::new(),
            dirty: false,
        };
        if !enabled || max_entries == 0 {
            return (history, None);
        }
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<StoredFile>(&bytes) {
                Ok(stored) if stored.version == HISTORY_VERSION => {
                    for entry in stored.entries {
                        if entry.key.len() == 32 && entry.uses > 0 {
                            history.entries.insert(entry.key.clone(), entry);
                        }
                    }
                    history.enforce_limit();
                    (history, None)
                }
                Ok(_) | Err(_) => (
                    history,
                    Some("history file was unreadable or incompatible; starting fresh".to_owned()),
                ),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (history, None),
            Err(_) => (
                history,
                Some("history file could not be read; starting fresh".to_owned()),
            ),
        }
    }

    fn enforce_limit(&mut self) -> bool {
        if self.entries.len() <= self.max_entries {
            return false;
        }
        let mut ordered: Vec<(String, u64, u32)> = self
            .entries
            .iter()
            .map(|(key, entry)| (key.clone(), entry.last_used, entry.uses))
            .collect();
        ordered.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.cmp(&b.2)).then(a.0.cmp(&b.0)));
        let to_remove = self.entries.len() - self.max_entries;
        for (key, _, _) in ordered.into_iter().take(to_remove) {
            self.entries.remove(&key);
        }
        true
    }

    /// Frecency boost in the range 0..=50 for a filesystem path.
    pub fn boost(&self, path: &Path) -> i64 {
        if !self.enabled || self.max_entries == 0 {
            return 0;
        }
        let key = path_key(&path.to_string_lossy());
        match self.entries.get(&key) {
            Some(entry) => {
                let base = (entry.uses as i64)
                    .saturating_mul(BOOST_PER_USE)
                    .min(MAX_BOOST);
                let recency = if now_epoch_secs().saturating_sub(entry.last_used) < 86_400 {
                    5
                } else {
                    0
                };
                (base + recency).min(MAX_BOOST)
            }
            None => 0,
        }
    }

    /// Record an engine-discovered file path (stored hashed) and persist the
    /// history best-effort. Raw query strings and paths are never written.
    pub fn record_file(&mut self, path: &Path) -> Option<String> {
        if !self.enabled || self.max_entries == 0 {
            return None;
        }
        let key = path_key(&path.to_string_lossy());
        let now = now_epoch_secs();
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

    /// Persist to disk atomically. Returns a diagnostic message on failure;
    /// never includes file contents or paths.
    pub fn save(&mut self) -> Option<String> {
        if !self.dirty {
            return None;
        }
        let path = self.path.clone()?;
        if !self.enabled || self.max_entries == 0 {
            return None;
        }
        let mut entries: Vec<StoredEntry> = self.entries.values().cloned().collect();
        entries.sort_by(|a, b| a.key.cmp(&b.key));
        let stored = StoredFile {
            version: HISTORY_VERSION,
            entries,
        };
        let bytes = match serde_json::to_vec(&stored) {
            Ok(bytes) => bytes,
            Err(_) => return Some("history could not be serialized".to_owned()),
        };
        let Some(parent) = path.parent() else {
            return Some("history directory is unavailable".to_owned());
        };
        if std::fs::create_dir_all(parent).is_err() {
            return Some("history directory could not be created".to_owned());
        }
        let temp_name = format!(".history-{}-{}.tmp", std::process::id(), now_epoch_secs());
        let temp_path = parent.join(temp_name);
        let write_result = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&temp_path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            std::fs::rename(&temp_path, &path)?;
            Ok(())
        })();
        match write_result {
            Ok(()) => {
                self.dirty = false;
                None
            }
            Err(err) => {
                let _ = std::fs::remove_file(&temp_path);
                Some(format!("history could not be saved: {}", err.kind()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-engine-history-{}-{}-{}",
            name,
            std::process::id(),
            now_epoch_secs()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn hashes_are_stable_and_hide_input() {
        let key = path_key("/home/demo/secret-file.txt");
        assert_eq!(key.len(), 32);
        assert_eq!(key, path_key("/home/demo/secret-file.txt"));
        assert_ne!(key, path_key("/home/demo/other.txt"));
        assert!(!key.contains("secret"));
        assert!(key.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn records_boost_and_persists_without_raw_text() {
        let dir = temp_dir("persist");
        let history_file = dir.join("history.json");
        let target = Path::new("/tmp/example/private-notes.txt");
        let (mut history, diag) = History::load(history_file.clone(), true, 10);
        assert!(diag.is_none());
        assert_eq!(history.boost(target), 0);
        assert!(history.record_file(target).is_none());
        assert!(history.boost(target) > 0);
        let raw = std::fs::read_to_string(&history_file).unwrap();
        assert!(!raw.contains("private-notes"));
        assert!(!raw.contains("example"));
        assert!(raw.contains(&path_key("/tmp/example/private-notes.txt")));

        let (reloaded, diag) = History::load(history_file.clone(), true, 10);
        assert!(diag.is_none());
        assert_eq!(reloaded.boost(target), history.boost(target));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_and_zero_limit_do_not_write() {
        let dir = temp_dir("disabled");
        let history_file = dir.join("history.json");
        let (mut disabled, _) = History::load(history_file.clone(), false, 10);
        assert!(disabled.record_file(Path::new("/tmp/x")).is_none());
        assert!(!history_file.exists());
        assert_eq!(disabled.boost(Path::new("/tmp/x")), 0);

        let (mut zero, _) = History::load(history_file.clone(), true, 0);
        assert!(zero.record_file(Path::new("/tmp/x")).is_none());
        assert_eq!(zero.boost(Path::new("/tmp/x")), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn evicts_oldest_entries_when_full() {
        let dir = temp_dir("evict");
        let history_file = dir.join("history.json");
        let (mut history, _) = History::load(history_file, true, 2);
        let p1 = Path::new("/tmp/a");
        let p2 = Path::new("/tmp/b");
        let p3 = Path::new("/tmp/c");
        history.record_file(p1);
        history.record_file(p2);
        history.record_file(p3);
        assert_eq!(history.entries.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_recovers() {
        let dir = temp_dir("corrupt");
        let history_file = dir.join("history.json");
        std::fs::write(&history_file, b"{not json").unwrap();
        let (history, diag) = History::load(history_file, true, 10);
        assert!(diag.is_some());
        assert_eq!(history.entries.len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
