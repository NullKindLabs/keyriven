//! Opt-in, local, text-only clipboard history for the native ports.
//!
//! No networking or telemetry. Text is bounded per item, in total size, in
//! entry count and by age. Pinned entries are protected from automatic
//! retention/eviction up to their own bounded limits. Platform-sensitive
//! clipboard markers are checked natively before text is read; this module
//! also rejects explicitly flagged sensitive content and user exclusions.

use crate::ports::model::{LaunchResult, ACTION_COPY, KIND_CLIPBOARD};
use crate::util::truncate_text;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CLIPBOARD_VERSION: u32 = 1;
pub const MAX_CLIPBOARD_ENTRIES: usize = 100;
pub const MAX_PINNED_ENTRIES: usize = 50;
pub const MAX_CLIPBOARD_ITEM_BYTES: usize = 64 * 1024;
pub const MAX_CLIPBOARD_TOTAL_BYTES: usize = 1024 * 1024;
pub const CLIPBOARD_RETENTION_SECS: u64 = 7 * 86_400;
const MAX_SOURCE_BYTES: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardEntry {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredClipboard {
    version: u32,
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    entries: Vec<ClipboardEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordOutcome {
    pub recorded: bool,
    pub reason: Option<&'static str>,
    pub id: Option<String>,
}

impl RecordOutcome {
    fn skipped(reason: &'static str) -> Self {
        Self {
            recorded: false,
            reason: Some(reason),
            id: None,
        }
    }
}

#[derive(Debug, Default)]
pub struct ClipboardStore {
    path: Option<PathBuf>,
    entries: Vec<ClipboardEntry>,
    next_id: u64,
    dirty: bool,
}

fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn sanitize_source(source: &str) -> String {
    let filtered: String = source
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(MAX_SOURCE_BYTES)
        .collect();
    if filtered.is_empty() {
        "clipboard".to_string()
    } else {
        filtered
    }
}

fn sanitize_exclusions(exclusions: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in exclusions {
        let item = item.trim();
        if item.is_empty() || item.len() > 256 {
            continue;
        }
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(item))
        {
            out.push(item.to_string());
        }
        if out.len() >= 32 {
            break;
        }
    }
    out
}

fn is_excluded(text: &str, exclusions: &[String]) -> bool {
    if exclusions.is_empty() {
        return false;
    }
    let lower = text.to_lowercase();
    exclusions.iter().any(|pattern| {
        let pattern = pattern.trim().to_lowercase();
        !pattern.is_empty() && lower.contains(&pattern)
    })
}

impl ClipboardStore {
    pub fn load(path: Option<PathBuf>) -> (Self, Option<String>) {
        let mut store = Self {
            path,
            entries: Vec::new(),
            next_id: 1,
            dirty: false,
        };
        let Some(path) = store.path.clone() else {
            return (store, None);
        };
        match std::fs::read(&path) {
            Ok(bytes) => {
                let parsed = serde_json::from_slice::<StoredClipboard>(&bytes);
                match parsed {
                    Ok(stored) if stored.version == CLIPBOARD_VERSION => {
                        let mut seen = std::collections::HashSet::new();
                        let mut max_id = stored.next_id.max(1);
                        for mut entry in stored.entries {
                            if entry.text.is_empty()
                                || entry.text.len() > MAX_CLIPBOARD_ITEM_BYTES
                                || entry.text.contains('\0')
                            {
                                continue;
                            }
                            entry.source = sanitize_source(&entry.source);
                            if entry.id.is_empty() || !seen.insert(entry.id.clone()) {
                                entry.id = format!("c{max_id}");
                                max_id = max_id.saturating_add(1);
                                seen.insert(entry.id.clone());
                            }
                            for suffix in entry.id.strip_prefix('c').into_iter() {
                                if let Ok(value) = suffix.parse::<u64>() {
                                    max_id = max_id.max(value.saturating_add(1));
                                }
                            }
                            store.entries.push(entry);
                        }
                        store.next_id = max_id;
                        store.enforce_limits();
                        (store, None)
                    }
                    _ => (
                        store,
                        Some(
                            "clipboard history was unreadable or incompatible; starting fresh"
                                .to_string(),
                        ),
                    ),
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (store, None),
            Err(_) => (
                store,
                Some("clipboard history could not be read; starting fresh".to_string()),
            ),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn total_bytes(&self) -> usize {
        self.entries.iter().map(|entry| entry.text.len()).sum()
    }

    fn pinned_count_and_bytes(&self) -> (usize, usize) {
        self.entries
            .iter()
            .filter(|entry| entry.pinned)
            .fold((0usize, 0usize), |(count, bytes), entry| {
                (count + 1, bytes + entry.text.len())
            })
    }

    fn remove_expired(&mut self, now: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| {
            entry.pinned || now.saturating_sub(entry.created_at) < CLIPBOARD_RETENTION_SECS
        });
        before != self.entries.len()
    }

    fn eviction_candidate(&self) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.pinned)
            .min_by(|(_, a), (_, b)| {
                a.created_at
                    .cmp(&b.created_at)
                    .then_with(|| a.id.cmp(&b.id))
            })
            .map(|(index, _)| index)
    }

    fn enforce_limits(&mut self) {
        while self.entries.len() > MAX_CLIPBOARD_ENTRIES
            || self.total_bytes() > MAX_CLIPBOARD_TOTAL_BYTES
        {
            let Some(index) = self.eviction_candidate() else {
                break;
            };
            self.entries.remove(index);
            self.dirty = true;
        }
    }

    /// Record one clipboard text sample. All privacy/bounds decisions happen
    /// here so every platform behaves identically.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        text: &str,
        source: &str,
        sensitive: bool,
        enabled: bool,
        paused: bool,
        exclusions: &[String],
        now: u64,
    ) -> RecordOutcome {
        if sensitive {
            return RecordOutcome::skipped("platform-sensitive");
        }
        if !enabled {
            return RecordOutcome::skipped("disabled");
        }
        if paused {
            return RecordOutcome::skipped("paused");
        }
        if text.trim().is_empty() {
            return RecordOutcome::skipped("empty");
        }
        if text.len() > MAX_CLIPBOARD_ITEM_BYTES {
            return RecordOutcome::skipped("too_large");
        }
        if text.contains('\0') {
            return RecordOutcome::skipped("not_text");
        }
        let exclusions = sanitize_exclusions(exclusions);
        if is_excluded(text, &exclusions) {
            return RecordOutcome::skipped("excluded");
        }

        let now = if now == 0 { now_epoch_secs() } else { now };
        let source = sanitize_source(source);
        if self.remove_expired(now) {
            self.dirty = true;
        }

        if let Some(existing) = self.entries.iter_mut().find(|entry| entry.text == text) {
            existing.created_at = now;
            existing.source = source;
            let id = existing.id.clone();
            self.dirty = true;
            let _ = self.save();
            return RecordOutcome {
                recorded: true,
                reason: None,
                id: Some(id),
            };
        }

        // Make room before inserting so pinned entries are never evicted and
        // failed inserts leave the store untouched.
        while self.entries.len() >= MAX_CLIPBOARD_ENTRIES
            || self.total_bytes() + text.len() > MAX_CLIPBOARD_TOTAL_BYTES
        {
            let Some(index) = self.eviction_candidate() else {
                return RecordOutcome::skipped("bounds");
            };
            self.entries.remove(index);
            self.dirty = true;
        }

        let mut id = format!("c{}", self.next_id.max(1));
        while self.entries.iter().any(|entry| entry.id == id) {
            self.next_id = self.next_id.saturating_add(1);
            id = format!("c{}", self.next_id);
        }
        self.next_id = self.next_id.max(1).saturating_add(1);
        self.entries.push(ClipboardEntry {
            id: id.clone(),
            text: text.to_string(),
            pinned: false,
            created_at: now,
            source,
        });
        self.dirty = true;
        let _ = self.save();
        RecordOutcome {
            recorded: true,
            reason: None,
            id: Some(id),
        }
    }

    pub fn set_pinned(&mut self, id: &str, pinned: bool, now: u64) -> Result<(), String> {
        let now = if now == 0 { now_epoch_secs() } else { now };
        if self.remove_expired(now) {
            self.dirty = true;
        }
        let Some(index) = self.entries.iter().position(|entry| entry.id == id) else {
            let _ = self.save();
            return Err("clipboard entry was not found".to_string());
        };
        if self.entries[index].pinned == pinned {
            let _ = self.save();
            return Ok(());
        }
        if pinned {
            let (count, bytes) = self.pinned_count_and_bytes();
            if count >= MAX_PINNED_ENTRIES {
                return Err("pinned clipboard entry limit reached".to_string());
            }
            if bytes + self.entries[index].text.len() > MAX_CLIPBOARD_TOTAL_BYTES {
                return Err("pinned clipboard size limit reached".to_string());
            }
        }
        self.entries[index].pinned = pinned;
        self.dirty = true;
        self.enforce_limits();
        self.save()
    }

    pub fn delete(&mut self, id: &str) -> Result<bool, String> {
        let Some(index) = self.entries.iter().position(|entry| entry.id == id) else {
            return Ok(false);
        };
        self.entries.remove(index);
        self.dirty = true;
        self.save()?;
        Ok(true)
    }

    pub fn clear(&mut self) -> Result<usize, String> {
        let removed = self.entries.len();
        self.entries.clear();
        self.dirty = true;
        self.save()?;
        Ok(removed)
    }

    pub fn prune(&mut self, now: u64) -> Result<usize, String> {
        let now = if now == 0 { now_epoch_secs() } else { now };
        let before = self.entries.len();
        let removed = self.remove_expired(now);
        let before_limits = self.entries.len();
        self.enforce_limits();
        let evicted = before != before_limits;
        if removed || evicted {
            self.dirty = true;
            self.save()?;
        }
        Ok(before.saturating_sub(self.entries.len()))
    }

    /// Stable view: pinned first, then newest first. Entries outside the
    /// retention window (and unpinned) are hidden even before the next prune.
    pub fn visible_entries(&self, query: &str, now: u64) -> Vec<&ClipboardEntry> {
        let now = if now == 0 { now_epoch_secs() } else { now };
        let terms: Vec<String> = query
            .split_whitespace()
            .map(|term| term.to_lowercase())
            .collect();
        let mut entries: Vec<&ClipboardEntry> = self
            .entries
            .iter()
            .filter(|entry| {
                entry.pinned || now.saturating_sub(entry.created_at) < CLIPBOARD_RETENTION_SECS
            })
            .filter(|entry| {
                if terms.is_empty() {
                    return true;
                }
                let lower = entry.text.to_lowercase();
                terms.iter().all(|term| lower.contains(term))
            })
            .collect();
        entries.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.created_at.cmp(&a.created_at))
                .then_with(|| b.id.cmp(&a.id))
        });
        entries
    }

    pub fn search_results(&self, query: &str, now: u64, limit: usize) -> Vec<LaunchResult> {
        self.visible_entries(query, now)
            .into_iter()
            .take(limit.clamp(1, 200))
            .map(|entry| {
                let first_line = entry
                    .text
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or(&entry.text);
                let title = truncate_text(first_line.trim(), 160);
                let subtitle = if entry.pinned {
                    "Clipboard · pinned".to_string()
                } else {
                    format!("Clipboard · {}", entry.source)
                };
                LaunchResult {
                    id: format!("clipboard:{}", entry.id),
                    kind: KIND_CLIPBOARD.to_string(),
                    title,
                    subtitle,
                    action: ACTION_COPY.to_string(),
                    value: entry.text.clone(),
                    icon_ref: "symbol:doc.on.clipboard".to_string(),
                    score: if entry.pinned { 20 } else { 0 },
                    actionable: true,
                }
            })
            .collect()
    }

    pub fn save(&mut self) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        let Some(path) = self.path.clone() else {
            self.dirty = false;
            return Ok(());
        };
        let Some(parent) = path.parent() else {
            return Err("clipboard history directory is unavailable".to_string());
        };
        if std::fs::create_dir_all(parent).is_err() {
            return Err("clipboard history directory could not be created".to_string());
        }
        let stored = StoredClipboard {
            version: CLIPBOARD_VERSION,
            next_id: self.next_id,
            entries: self.entries.clone(),
        };
        let bytes = serde_json::to_vec(&stored)
            .map_err(|_| "clipboard history could not be serialized".to_string())?;
        write_private_file(&path, &bytes)?;
        self.dirty = false;
        Ok(())
    }
}

pub fn clipboard_path_for(usage_path: &Path) -> PathBuf {
    usage_path.with_file_name("clipboard-history.json")
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("clipboard history directory is unavailable".to_string());
    };
    let counter = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp = parent.join(format!(
        ".clipboard-history-{}-{}.tmp",
        std::process::id(),
        counter
    ));
    let result = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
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
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
        return Err("clipboard history could not be saved".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-clipboard-{}-{}-{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("clipboard-history.json")
    }

    #[test]
    fn opt_in_and_pause_gate_capture() {
        let (mut store, diag) = ClipboardStore::load(None);
        assert!(diag.is_none());
        let out = store.record("hello", "test", false, false, false, &[], 1_760_000_000);
        assert!(!out.recorded);
        assert_eq!(out.reason, Some("disabled"));
        assert!(store.is_empty());

        let out = store.record("hello", "test", false, true, true, &[], 1_760_000_000);
        assert_eq!(out.reason, Some("paused"));
        assert!(store.is_empty());

        let out = store.record("hello", "test", false, true, false, &[], 1_760_000_000);
        assert!(out.recorded);
        assert_eq!(out.reason, None);
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn sensitive_markers_exclusions_and_invalid_text_are_skipped() {
        let (mut store, _) = ClipboardStore::load(None);
        let out = store.record("secret", "test", true, true, false, &[], 1_760_000_000);
        assert_eq!(out.reason, Some("platform-sensitive"));
        let out = store.record(
            "my API_KEY=123",
            "test",
            false,
            true,
            false,
            &["api_key".to_string()],
            1_760_000_000,
        );
        assert_eq!(out.reason, Some("excluded"));
        let out = store.record("nul\0text", "test", false, true, false, &[], 1_760_000_000);
        assert_eq!(out.reason, Some("not_text"));
        assert_eq!(store.len(), 0);
    }

    #[test]
    fn bounds_dedup_pin_and_eviction_are_enforced() {
        let path = temp_path("bounds");
        let (mut store, _) = ClipboardStore::load(Some(path.clone()));
        for index in 0..(MAX_CLIPBOARD_ENTRIES + 10) {
            let out = store.record(
                &format!("entry-{index}"),
                "test",
                false,
                true,
                false,
                &[],
                1_760_000_000 + index as u64,
            );
            assert!(out.recorded);
        }
        assert_eq!(store.len(), MAX_CLIPBOARD_ENTRIES);
        assert!(store.total_bytes() <= MAX_CLIPBOARD_TOTAL_BYTES);

        // Pinned oldest entry survives eviction.
        let out = store.record("pin-me", "test", false, true, false, &[], 1_760_000_500);
        let pin_id = out.id.unwrap();
        store.set_pinned(&pin_id, true, 1_760_000_500).unwrap();
        for index in 0..(MAX_CLIPBOARD_ENTRIES + 5) {
            store.record(
                &format!("later-{index}"),
                "test",
                false,
                true,
                false,
                &[],
                1_760_001_000 + index as u64,
            );
        }
        assert!(store
            .visible_entries("", 1_760_002_000)
            .iter()
            .any(|e| e.id == pin_id));

        // Oversized items are rejected; total size never exceeds the bound.
        let huge = "x".repeat(MAX_CLIPBOARD_ITEM_BYTES + 1);
        let out = store.record(&huge, "test", false, true, false, &[], 1_760_002_000);
        assert_eq!(out.reason, Some("too_large"));
        assert!(store.total_bytes() <= MAX_CLIPBOARD_TOTAL_BYTES);

        // Duplicate moves to newest without growing.
        let count = store.len();
        store.record("later-0", "test", false, true, false, &[], 1_760_003_000);
        assert_eq!(store.len(), count);
        let entries = store.visible_entries("later-0", 1_760_003_000);
        assert_eq!(entries[0].text, "later-0");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn retention_hides_and_prunes_unpinned_but_keeps_pinned() {
        let path = temp_path("retention");
        let (mut store, _) = ClipboardStore::load(Some(path.clone()));
        let old = store.record("old", "test", false, true, false, &[], 1_000);
        let pinned = store.record("pinned", "test", false, true, false, &[], 1_000);
        store
            .set_pinned(&pinned.id.clone().unwrap(), true, 1_000)
            .unwrap();
        let later = 1_000 + CLIPBOARD_RETENTION_SECS + 10;
        let visible = store.visible_entries("", later);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].text, "pinned");
        assert!(visible
            .iter()
            .all(|entry| entry.id != old.id.clone().unwrap()));
        assert_eq!(store.prune(later).unwrap(), 1);
        assert_eq!(store.len(), 1);
        assert_eq!(store.visible_entries("pin", later).len(), 1);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn persistence_search_pin_clear_and_privacy_file() {
        let path = temp_path("persist");
        let (mut store, _) = ClipboardStore::load(Some(path.clone()));
        let out = store.record(
            "line one secret-token\nline two",
            "test",
            false,
            true,
            false,
            &[],
            1_760_000_000,
        );
        let id = out.id.unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("secret-token"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let (mut reloaded, diag) = ClipboardStore::load(Some(path.clone()));
        assert!(diag.is_none());
        assert_eq!(reloaded.len(), 1);
        let results = reloaded.search_results("line two", 1_760_000_001, 6);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].value, "line one secret-token\nline two");
        assert_eq!(results[0].kind, KIND_CLIPBOARD);
        assert_eq!(results[0].action, ACTION_COPY);
        reloaded.set_pinned(&id, true, 1_760_000_001).unwrap();
        assert!(!reloaded
            .search_results("secret", 1_760_000_002, 6)
            .is_empty());
        assert!(reloaded.delete(&id).unwrap());
        assert!(reloaded.is_empty());
        reloaded.record("a", "test", false, true, false, &[], 1_760_000_003);
        assert_eq!(reloaded.clear().unwrap(), 1);
        assert!(reloaded.is_empty());

        std::fs::write(&path, b"{broken").unwrap();
        let (fresh, diag) = ClipboardStore::load(Some(path.clone()));
        assert!(fresh.is_empty());
        assert!(diag.is_some());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
