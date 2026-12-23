//! Opt-in local text-only clipboard history for the Linux launcher.
//!
//! No networking or telemetry. Text is bounded per item, in total size, entry
//! count and retention age; pinned entries survive automatic eviction up to
//! their own bounds. On GNOME Wayland background clipboard capture is not
//! available, so Keyriven only captures explicitly while focused (Settings →
//! Capture current clipboard) and says so in the UI and docs.

use crate::settings::{
    DEFAULT_CLIPBOARD_RETENTION_DAYS, MAX_CLIPBOARD_RETENTION_DAYS, MIN_CLIPBOARD_RETENTION_DAYS,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CLIPBOARD_VERSION: u32 = 1;
pub const MAX_CLIPBOARD_ENTRIES: usize = 100;
pub const MAX_PINNED_ENTRIES: usize = 50;
pub const MAX_CLIPBOARD_ITEM_BYTES: usize = 64 * 1024;
pub const MAX_CLIPBOARD_TOTAL_BYTES: usize = 1024 * 1024;
pub const CLIPBOARD_RETENTION_SECS: u64 = DEFAULT_CLIPBOARD_RETENTION_DAYS as u64 * 86_400;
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

pub fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Whether the current session is Wayland (where GNOME does not permit
/// background clipboard monitoring by regular apps).
pub fn is_wayland_session() -> bool {
    is_wayland_values(
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
    )
}

pub fn is_wayland_values(session_type: Option<&str>, wayland_display: Option<&str>) -> bool {
    session_type
        .map(|value| value.trim().eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
        || wayland_display
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false)
}

/// Platform clipboard formats that indicate sensitive/private content.
/// Skipping these before reading text avoids capturing passwords or transient
/// values even when history is enabled.
pub fn sensitive_formats(mime_types: &[String]) -> bool {
    mime_types.iter().any(|mime| {
        let lower = mime.to_lowercase();
        lower.contains("password")
            || lower.contains("secret")
            || lower.contains("concealed")
            || lower.contains("private")
    })
}

/// Filter stored entries by retention and query terms (pinned first, newest
/// first). Pure so the presentation model can be unit-tested headless.
pub fn visible_entries<'a>(
    entries: &'a [ClipboardEntry],
    query: &str,
    now: u64,
    retention_days: u32,
) -> Vec<&'a ClipboardEntry> {
    let now = if now == 0 { now_epoch_secs() } else { now };
    let retention_secs =
        u64::from(retention_days.clamp(MIN_CLIPBOARD_RETENTION_DAYS, MAX_CLIPBOARD_RETENTION_DAYS))
            * 86_400;
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|term| term.to_lowercase())
        .collect();
    let mut visible: Vec<&ClipboardEntry> = entries
        .iter()
        .filter(|entry| entry.pinned || now.saturating_sub(entry.created_at) < retention_secs)
        .filter(|entry| {
            if terms.is_empty() {
                return true;
            }
            let lower = entry.text.to_lowercase();
            terms.iter().all(|term| lower.contains(term))
        })
        .collect();
    visible.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.created_at.cmp(&a.created_at))
            .then_with(|| b.id.cmp(&a.id))
    });
    visible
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

pub fn sanitize_exclusions(exclusions: &[String]) -> Vec<String> {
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
    pub fn load(path: PathBuf) -> (Self, Option<String>) {
        let mut store = Self {
            path: Some(path.clone()),
            entries: Vec::new(),
            next_id: 1,
            dirty: false,
        };
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<StoredClipboard>(&bytes) {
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
                        if let Some(suffix) = entry.id.strip_prefix('c') {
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
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (store, None),
            Err(_) => (
                store,
                Some("clipboard history could not be read; starting fresh".to_string()),
            ),
        }
    }

    pub fn entries(&self) -> &[ClipboardEntry] {
        &self.entries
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

    fn remove_expired(&mut self, now: u64, retention_days: u32) -> bool {
        let retention_secs = u64::from(
            retention_days.clamp(MIN_CLIPBOARD_RETENTION_DAYS, MAX_CLIPBOARD_RETENTION_DAYS),
        ) * 86_400;
        let before = self.entries.len();
        self.entries
            .retain(|entry| entry.pinned || now.saturating_sub(entry.created_at) < retention_secs);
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
        retention_days: u32,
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
        if self.remove_expired(now, retention_days) {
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

    pub fn set_pinned(
        &mut self,
        id: &str,
        pinned: bool,
        now: u64,
        retention_days: u32,
    ) -> Result<(), String> {
        let now = if now == 0 { now_epoch_secs() } else { now };
        if self.remove_expired(now, retention_days) {
            self.dirty = true;
        }
        let Some(index) = self.entries.iter().position(|entry| entry.id == id) else {
            let _ = self.save();
            return Err("Clipboard entry was not found".to_string());
        };
        if self.entries[index].pinned == pinned {
            let _ = self.save();
            return Ok(());
        }
        if pinned {
            let (count, bytes) = self.pinned_count_and_bytes();
            if count >= MAX_PINNED_ENTRIES {
                let _ = self.save();
                return Err("Pinned clipboard entry limit reached".to_string());
            }
            if bytes + self.entries[index].text.len() > MAX_CLIPBOARD_TOTAL_BYTES {
                let _ = self.save();
                return Err("Pinned clipboard size limit reached".to_string());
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

    pub fn prune(&mut self, now: u64, retention_days: u32) -> Result<usize, String> {
        let now = if now == 0 { now_epoch_secs() } else { now };
        let before = self.entries.len();
        let expired = self.remove_expired(now, retention_days);
        let before_limits = self.entries.len();
        self.enforce_limits();
        let evicted = before_limits != self.entries.len();
        if expired || evicted {
            self.dirty = true;
        }
        // Retry a save left dirty by an earlier failed write even when this
        // call removed nothing new; surface the error again if it still fails.
        if self.dirty {
            self.save()?;
        }
        Ok(before.saturating_sub(self.entries.len()))
    }

    /// Changing retention uses the stricter of the previous and new windows
    /// so entries that expired under either period can never resurface if the
    /// user later increases retention.
    pub fn prune_for_retention_change(
        &mut self,
        previous_days: u32,
        new_days: u32,
        now: u64,
    ) -> Result<usize, String> {
        self.prune(now, previous_days.min(new_days))
    }

    pub fn visible_entries(
        &self,
        query: &str,
        now: u64,
        retention_days: u32,
    ) -> Vec<&ClipboardEntry> {
        visible_entries(&self.entries, query, now, retention_days)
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
            return Err("Clipboard history directory is unavailable".to_string());
        };
        if std::fs::create_dir_all(parent).is_err() {
            return Err("Clipboard history directory could not be created".to_string());
        }
        let stored = StoredClipboard {
            version: CLIPBOARD_VERSION,
            next_id: self.next_id,
            entries: self.entries.clone(),
        };
        let bytes = serde_json::to_vec(&stored)
            .map_err(|_| "Clipboard history could not be serialized".to_string())?;
        write_private_file(&path, &bytes)?;
        self.dirty = false;
        Ok(())
    }
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let Some(parent) = path.parent() else {
        return Err("Clipboard history directory is unavailable".to_string());
    };
    let temp = parent.join(format!(
        ".clipboard-history-{}-{}.tmp",
        std::process::id(),
        now_epoch_secs()
    ));
    let result = (|| -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true).mode(0o600);
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
        return Err("Clipboard history could not be saved".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RETENTION: u32 = DEFAULT_CLIPBOARD_RETENTION_DAYS;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-desktop-clipboard-{}-{}-{}",
            name,
            std::process::id(),
            now_epoch_secs()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("clipboard-history.json")
    }

    #[test]
    fn opt_in_pause_exclusion_sensitive_and_fallback_detection() {
        let (mut store, diag) = ClipboardStore::load(temp_path("opt"));
        assert!(diag.is_none());
        assert_eq!(
            store
                .record("hello", "x11", false, false, false, &[], 100, RETENTION)
                .reason,
            Some("disabled")
        );
        assert_eq!(
            store
                .record("hello", "x11", false, true, true, &[], 100, RETENTION)
                .reason,
            Some("paused")
        );
        assert_eq!(
            store
                .record("hello", "x11", true, true, false, &[], 100, RETENTION)
                .reason,
            Some("platform-sensitive")
        );
        assert_eq!(
            store
                .record(
                    "password=hunter2",
                    "x11",
                    false,
                    true,
                    false,
                    &["password=".to_string()],
                    100,
                    RETENTION
                )
                .reason,
            Some("excluded")
        );
        assert!(store.is_empty());

        assert!(!sensitive_formats(&["text/plain".to_string()]));
        assert!(sensitive_formats(&[
            "text/plain".to_string(),
            "x-kde-passwordManagerHint".to_string()
        ]));
        assert!(is_wayland_values(Some("wayland"), None));
        assert!(is_wayland_values(None, Some("wayland-0")));
        assert!(!is_wayland_values(Some("x11"), None));
        assert!(!is_wayland_values(None, Some("")));
    }

    #[test]
    fn bounds_retention_pin_and_persistence() {
        let path = temp_path("bounds");
        let (mut store, _) = ClipboardStore::load(path.clone());
        for index in 0..(MAX_CLIPBOARD_ENTRIES + 5) {
            let outcome = store.record(
                &format!("item-{index}"),
                "x11",
                false,
                true,
                false,
                &[],
                1_760_000_000 + index as u64,
                RETENTION,
            );
            assert!(outcome.recorded);
        }
        assert_eq!(store.len(), MAX_CLIPBOARD_ENTRIES);
        assert!(store.total_bytes() <= MAX_CLIPBOARD_TOTAL_BYTES);
        let id = store
            .record(
                "pin-this",
                "x11",
                false,
                true,
                false,
                &[],
                1_760_000_900,
                RETENTION,
            )
            .id
            .unwrap();
        store
            .set_pinned(&id, true, 1_760_000_900, RETENTION)
            .unwrap();
        for index in 0..20 {
            store.record(
                &format!("later-{index}"),
                "x11",
                false,
                true,
                false,
                &[],
                1_760_001_000 + index as u64,
                RETENTION,
            );
        }
        assert!(store
            .visible_entries("", 1_760_002_000, RETENTION)
            .iter()
            .any(|entry| entry.id == id));

        // Retention hides expired unpinned entries but keeps pinned ones.
        let later = 1_760_002_000 + CLIPBOARD_RETENTION_SECS + 1;
        let visible = store.visible_entries("", later, RETENTION);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].id, id);
        assert!(store.prune(later, RETENTION).unwrap() >= 1);
        assert_eq!(store.len(), 1);

        let (reloaded, diag) = ClipboardStore::load(path.clone());
        assert!(diag.is_none());
        assert!(!reloaded.is_empty());

        // Oversized and NUL items are rejected; file is private.
        assert_eq!(
            store
                .record(
                    &"x".repeat(MAX_CLIPBOARD_ITEM_BYTES + 1),
                    "x11",
                    false,
                    true,
                    false,
                    &[],
                    1_760_000_000,
                    RETENTION
                )
                .reason,
            Some("too_large")
        );
        assert_eq!(
            store
                .record(
                    "a\0b",
                    "x11",
                    false,
                    true,
                    false,
                    &[],
                    1_760_000_000,
                    RETENTION
                )
                .reason,
            Some("not_text")
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // Clear and delete work; corrupt file recovers safely.
        let before_clear = store.len();
        assert_eq!(store.clear().unwrap(), before_clear);
        assert!(store.is_empty());
        std::fs::write(&path, b"{bad").unwrap();
        let (fresh, diag) = ClipboardStore::load(path.clone());
        assert!(diag.is_some());
        assert!(fresh.is_empty());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn retention_change_prunes_strictly_persists_and_retries_failed_save() {
        let path = temp_path("retention-change");
        let (mut store, _) = ClipboardStore::load(path.clone());
        let old = store
            .record(
                "old unpinned secret",
                "x11",
                false,
                true,
                false,
                &[],
                1_000,
                30,
            )
            .id
            .unwrap();
        let pinned = store
            .record("pinned keep", "x11", false, true, false, &[], 1_000, 30)
            .id
            .unwrap();
        store.set_pinned(&pinned, true, 1_000, 30).unwrap();

        // Shortening 30 -> 1 day uses the stricter window and persists.
        let ten_days = 1_000 + 10 * 86_400 + 1;
        assert_eq!(
            store.prune_for_retention_change(30, 1, ten_days).unwrap(),
            1
        );
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("old unpinned secret"));
        assert!(raw.contains("pinned keep"));
        assert!(store
            .visible_entries("", ten_days, 30)
            .iter()
            .all(|entry| entry.id != old));

        // Extending 1 -> 30 days must not resurrect it, even after reload
        // with no new captures.
        assert_eq!(
            store.prune_for_retention_change(1, 30, ten_days).unwrap(),
            0
        );
        let (reloaded, diag) = ClipboardStore::load(path.clone());
        assert!(diag.is_none());
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded.visible_entries("", ten_days, 30)[0].id, pinned);
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("old unpinned secret"));

        // Failed prune saves keep dirty state and retry even when nothing new
        // is removed; the error is surfaced on both attempts.
        store.clear().unwrap();
        store
            .record("retry secret", "x11", false, true, false, &[], ten_days, 30)
            .id
            .unwrap();
        let dir = path.parent().unwrap().to_path_buf();
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, b"blocked").unwrap();
        let later = ten_days + 31 * 86_400 + 1;
        assert!(store.prune(later, 30).is_err());
        assert!(store.is_empty());
        assert!(store.prune(later, 30).is_err());
        std::fs::remove_file(&dir).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(store.prune(later, 30).unwrap(), 0);
        let (empty, diag) = ClipboardStore::load(path.clone());
        assert!(diag.is_none());
        assert!(empty.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn configurable_retention_and_clear_including_pinned_persist() {
        let path = temp_path("configurable");
        let (mut store, _) = ClipboardStore::load(path.clone());
        let old = store
            .record("old", "x11", false, true, false, &[], 1_000, RETENTION)
            .id
            .unwrap();
        let pinned = store
            .record("pinned", "x11", false, true, false, &[], 1_000, RETENTION)
            .id
            .unwrap();
        store.set_pinned(&pinned, true, 1_000, RETENTION).unwrap();
        let two_days = 1_000 + 2 * 86_400 + 1;
        let one_day = store.visible_entries("", two_days, 1);
        assert_eq!(one_day.len(), 1);
        assert_eq!(one_day[0].id, pinned);
        assert!(one_day.iter().all(|entry| entry.id != old));
        assert_eq!(store.visible_entries("", two_days, 30).len(), 2);

        // Clearing removes pinned entries too and persists across reload.
        assert_eq!(store.clear().unwrap(), 2);
        let (reloaded, diag) = ClipboardStore::load(path.clone());
        assert!(diag.is_none());
        assert!(reloaded.is_empty());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
