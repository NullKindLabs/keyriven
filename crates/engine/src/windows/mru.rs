//! Individual-window MRU ordering and hold/cycle/release switcher state.
//!
//! Strictly avoids self-selection and stale targets: every snapshot sync and
//! commit validates the target against currently eligible open windows.
//! Window titles are never persisted to disk.

use crate::windows::model::{WindowInfo, WindowSnapshot};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const MAX_MRU_IDS: usize = 512;

/// Tracks most-recently-used order for eligible windows by opaque ID only.
#[derive(Debug, Clone, Default)]
pub struct MruTracker {
    order: Vec<String>,
}

impl MruTracker {
    pub fn observe_focus(&mut self, window_id: &str) {
        let id = window_id.trim();
        if id.is_empty() {
            return;
        }
        self.order.retain(|existing| existing != id);
        self.order.insert(0, id.to_string());
        if self.order.len() > MAX_MRU_IDS {
            self.order.truncate(MAX_MRU_IDS);
        }
    }

    /// Synchronize MRU order with a fresh snapshot, pruning closed/self IDs
    /// and promoting the snapshot's active window to index 0.
    pub fn sync_snapshot(&mut self, snapshot: &WindowSnapshot) {
        let eligible = snapshot.eligible_windows();
        let live_ids: HashSet<&str> = eligible.iter().map(|w| w.id.as_str()).collect();
        self.order.retain(|id| live_ids.contains(id.as_str()));

        for w in &eligible {
            if !self.order.iter().any(|existing| existing == &w.id) {
                self.order.push(w.id.clone());
            }
        }
        if self.order.len() > MAX_MRU_IDS {
            self.order.truncate(MAX_MRU_IDS);
        }
        if let Some(active_id) = snapshot.effective_active_id() {
            self.observe_focus(active_id);
        }
    }

    /// Return eligible windows from `snapshot` ordered by MRU.
    pub fn ordered_windows<'a>(
        &self,
        snapshot: &'a WindowSnapshot,
        include_minimized: bool,
    ) -> Vec<&'a WindowInfo> {
        let eligible: Vec<&WindowInfo> = snapshot
            .eligible_windows()
            .into_iter()
            .filter(|w| include_minimized || !w.minimized)
            .collect();
        let mut out: Vec<&WindowInfo> = Vec::with_capacity(eligible.len());
        let mut seen: HashSet<&str> = HashSet::new();

        for id in &self.order {
            if let Some(win) = eligible.iter().copied().find(|w| w.id == *id) {
                if seen.insert(win.id.as_str()) {
                    out.push(win);
                }
            }
        }
        for win in eligible {
            if seen.insert(win.id.as_str()) {
                out.push(win);
            }
        }
        out
    }

    pub fn ids(&self) -> &[String] {
        &self.order
    }
}

/// View rendered by the native MRU switcher HUD while active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitcherView {
    pub active: bool,
    pub selected_index: usize,
    pub selected_id: Option<String>,
    pub items: Vec<WindowInfo>,
}

/// Outcome of ending a switcher cycle (release modifier or Escape cancel).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SwitcherDecision {
    Activate {
        #[serde(rename = "windowId")]
        window_id: String,
    },
    Cancelled,
    Unavailable {
        reason: String,
    },
}

/// Direction for spatial keyboard navigation inside the switcher HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitcherNavDirection {
    Left,
    Right,
    Up,
    Down,
}

impl SwitcherNavDirection {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            _ => None,
        }
    }
}

/// Filtering policy for switcher candidates (never groups windows of the same app).
#[derive(Debug, Clone, Default)]
pub struct SwitcherFilterPolicy {
    pub include_minimized: bool,
    pub include_hidden: bool,
    pub include_fullscreen: bool,
    pub excluded_apps: Vec<String>,
}

impl SwitcherFilterPolicy {
    pub fn allows(&self, window: &WindowInfo) -> bool {
        if !self.include_minimized && window.minimized {
            return false;
        }
        if !self.include_hidden && window.hidden {
            return false;
        }
        if !self.include_fullscreen && window.fullscreen {
            return false;
        }
        if !self.excluded_apps.is_empty() {
            let name_lower = window.app_name.trim().to_ascii_lowercase();
            let id_lower = window.app_id.as_deref().map(|s| s.trim().to_ascii_lowercase());
            let excluded = self.excluded_apps.iter().any(|pattern| {
                let pat = pattern.trim().to_ascii_lowercase();
                !pat.is_empty()
                    && ((!name_lower.is_empty() && name_lower == pat)
                        || id_lower
                            .as_deref()
                            .is_some_and(|id| !id.is_empty() && id == pat))
            });
            if excluded {
                return false;
            }
        }
        true
    }
}

/// Pure state machine for the hold-and-cycle MRU window switcher.
#[derive(Debug, Clone, Default)]
pub struct SwitcherSession {
    active: bool,
    /// Full frozen candidate order captured on `begin` (never grouped by app).
    all_items: Vec<String>,
    /// Filtered view of `all_items` matching the transient `filter_query`.
    items: Vec<String>,
    selected_index: usize,
    intended_target_id: Option<String>,
    selection_lost: bool,
    filter_query: String,
}

impl SwitcherSession {
    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn filter_query(&self) -> &str {
        &self.filter_query
    }

    pub fn selected_id(&self) -> Option<&str> {
        if !self.active || self.selection_lost {
            return None;
        }
        self.items.get(self.selected_index).map(String::as_str)
    }

    /// Start cycling over `ordered_windows` (MRU order).
    ///
    /// When `>= 2` windows are open and index 0 is the currently active window,
    /// forward starts at index 1 (previous window) and reverse starts at the
    /// last window. If only one window exists, it selects index 0.
    pub fn begin(
        &mut self,
        ordered_windows: &[&WindowInfo],
        active_window_id: Option<&str>,
        reverse: bool,
    ) -> SwitcherView {
        if ordered_windows.is_empty() {
            self.reset();
            return SwitcherView {
                active: false,
                selected_index: 0,
                selected_id: None,
                items: Vec::new(),
            };
        }
        self.filter_query.clear();
        self.all_items = ordered_windows.iter().map(|w| w.id.clone()).collect();
        self.items = self.all_items.clone();
        self.active = true;
        let len = self.items.len();
        if len == 1 {
            self.selected_index = 0;
        } else if reverse {
            self.selected_index = len - 1;
        } else {
            let first_is_active = active_window_id
                .map(|id| self.items[0] == id)
                .unwrap_or(true);
            self.selected_index = if first_is_active { 1 } else { 0 };
        }
        self.selection_lost = false;
        self.intended_target_id = self.items.get(self.selected_index).cloned();
        self.build_view(ordered_windows)
    }

    /// Advance forward or backward through the active switcher list (wrapping).
    pub fn step(&mut self, ordered_windows: &[&WindowInfo], reverse: bool) -> SwitcherView {
        if !self.active {
            return self.begin(ordered_windows, None, reverse);
        }
        self.prune_with_slice(ordered_windows);
        if self.items.is_empty() {
            return SwitcherView {
                active: self.active && !self.all_items.is_empty(),
                selected_index: 0,
                selected_id: None,
                items: Vec::new(),
            };
        }
        let len = self.items.len();
        self.selected_index = if reverse {
            (self.selected_index + len - 1) % len
        } else {
            (self.selected_index + 1) % len
        };
        self.selection_lost = false;
        self.intended_target_id = self.items.get(self.selected_index).cloned();
        self.build_view(ordered_windows)
    }

    /// Select a specific candidate by stable window ID.
    pub fn select(&mut self, ordered_windows: &[&WindowInfo], window_id: &str) -> SwitcherView {
        if !self.active {
            return SwitcherView {
                active: false,
                selected_index: 0,
                selected_id: None,
                items: Vec::new(),
            };
        }
        self.prune_with_slice(ordered_windows);
        let id = window_id.trim();
        if let Some(idx) = self.items.iter().position(|existing| existing == id) {
            self.selected_index = idx;
            self.selection_lost = false;
            self.intended_target_id = Some(id.to_string());
        }
        self.build_view(ordered_windows)
    }

    /// Navigate spatially across a grid/strip/list layout with `columns` items per row.
    pub fn navigate(
        &mut self,
        ordered_windows: &[&WindowInfo],
        direction: SwitcherNavDirection,
        columns: usize,
    ) -> SwitcherView {
        if !self.active {
            return SwitcherView {
                active: false,
                selected_index: 0,
                selected_id: None,
                items: Vec::new(),
            };
        }
        self.prune_with_slice(ordered_windows);
        let len = self.items.len();
        if len == 0 {
            return SwitcherView {
                active: self.active && !self.all_items.is_empty(),
                selected_index: 0,
                selected_id: None,
                items: Vec::new(),
            };
        }
        let cols = columns.max(1).min(len);
        let cur = self.selected_index.min(len - 1);
        self.selected_index = match direction {
            SwitcherNavDirection::Left => (cur + len - 1) % len,
            SwitcherNavDirection::Right => (cur + 1) % len,
            SwitcherNavDirection::Up => {
                if cur >= cols {
                    cur - cols
                } else {
                    let col = cur % cols;
                    let last_row_start = ((len - 1) / cols) * cols;
                    let candidate = last_row_start + col;
                    if candidate < len {
                        candidate
                    } else if last_row_start >= cols {
                        (last_row_start - cols) + col
                    } else {
                        len - 1
                    }
                }
            }
            SwitcherNavDirection::Down => {
                if cur + cols < len {
                    cur + cols
                } else {
                    cur % cols
                }
            }
        };
        self.selection_lost = false;
        self.intended_target_id = self.items.get(self.selected_index).cloned();
        self.build_view(ordered_windows)
    }

    /// Apply a transient in-memory filter query (matches title, app name, app ID,
    /// or display name) while keeping the full candidate list intact and preserving
    /// deterministic MRU ordering.
    pub fn apply_filter(&mut self, ordered_windows: &[&WindowInfo], query: &str) -> SwitcherView {
        if !self.active {
            return SwitcherView {
                active: false,
                selected_index: 0,
                selected_id: None,
                items: Vec::new(),
            };
        }
        self.filter_query = query.trim().to_string();
        self.prune_with_slice(ordered_windows);
        self.selection_lost = false;
        self.intended_target_id = self.items.get(self.selected_index).cloned();
        self.build_view(ordered_windows)
    }

    pub fn is_visible_candidate(&self, window_id: &str) -> bool {
        self.active && self.items.iter().any(|id| id == window_id)
    }

    /// Refresh an open switcher against a newer snapshot without losing selection.
    pub fn sync(&mut self, ordered_windows: &[&WindowInfo]) -> SwitcherView {
        if !self.active {
            return SwitcherView {
                active: false,
                selected_index: 0,
                selected_id: None,
                items: Vec::new(),
            };
        }
        let prev_selected = self
            .intended_target_id
            .clone()
            .or_else(|| self.items.get(self.selected_index).cloned());
        self.prune_with_slice(ordered_windows);
        if self.all_items.is_empty() {
            self.reset();
            return SwitcherView {
                active: false,
                selected_index: 0,
                selected_id: None,
                items: Vec::new(),
            };
        }
        if let Some(prev) = prev_selected {
            if !self.items.iter().any(|id| id == &prev) {
                self.selection_lost = true;
                self.intended_target_id = Some(prev);
            } else {
                self.selection_lost = false;
                self.intended_target_id = Some(prev);
            }
        }
        self.build_view(ordered_windows)
    }

    /// Activate the currently selected window when the modifier key is released,
    /// validating against both the current visible filtered candidates and
    /// `live_snapshot` so stale, invisible, or self windows are rejected.
    pub fn release(&mut self, live_snapshot: &WindowSnapshot) -> SwitcherDecision {
        if !self.active {
            return SwitcherDecision::Cancelled;
        }
        let lost = self.selection_lost;
        let visible_selected = self.items.get(self.selected_index).cloned();
        let selected = self
            .intended_target_id
            .clone()
            .or_else(|| visible_selected.clone());
        let is_visible = selected
            .as_deref()
            .is_some_and(|id| self.items.iter().any(|item| item == id));
        let matches_displayed = selected.is_some() && selected == visible_selected;
        self.reset();
        if lost {
            return SwitcherDecision::Unavailable {
                reason: "The selected window was closed or is no longer available.".to_string(),
            };
        }
        let Some(id) = selected else {
            return SwitcherDecision::Unavailable {
                reason: "No window was selected.".to_string(),
            };
        };
        if !is_visible || !matches_displayed {
            return SwitcherDecision::Unavailable {
                reason: "The selected window is no longer visible in the switcher.".to_string(),
            };
        }
        match live_snapshot.find_target(&id) {
            Ok(target) => SwitcherDecision::Activate {
                window_id: target.id.clone(),
            },
            Err(reason) => SwitcherDecision::Unavailable { reason },
        }
    }

    /// Cancel the active switcher (Escape).
    pub fn cancel(&mut self) -> SwitcherDecision {
        self.reset();
        SwitcherDecision::Cancelled
    }

    fn reset(&mut self) {
        self.active = false;
        self.all_items.clear();
        self.items.clear();
        self.selected_index = 0;
        self.intended_target_id = None;
        self.selection_lost = false;
        self.filter_query.clear();
    }

    fn matches_filter(query_lower: &str, window: &WindowInfo) -> bool {
        if query_lower.is_empty() {
            return true;
        }
        window
            .title
            .to_ascii_lowercase()
            .contains(query_lower)
            || window
                .app_name
                .to_ascii_lowercase()
                .contains(query_lower)
            || window
                .app_id
                .as_deref()
                .is_some_and(|id| id.to_ascii_lowercase().contains(query_lower))
            || window
                .display_name
                .as_deref()
                .is_some_and(|d| d.to_ascii_lowercase().contains(query_lower))
            || window
                .monitor_id
                .to_ascii_lowercase()
                .contains(query_lower)
    }

    fn prune_with_slice(&mut self, ordered_windows: &[&WindowInfo]) {
        let live: HashSet<&str> = ordered_windows.iter().map(|w| w.id.as_str()).collect();
        let old_selected = self.items.get(self.selected_index).cloned();

        // Keep frozen order for surviving windows; append newly opened windows at the end.
        self.all_items.retain(|id| live.contains(id.as_str()));
        for w in ordered_windows {
            if !self.all_items.iter().any(|existing| existing == &w.id) {
                self.all_items.push(w.id.clone());
            }
        }

        let query_lower = self.filter_query.to_ascii_lowercase();
        if query_lower.is_empty() {
            self.items = self.all_items.clone();
        } else {
            self.items = self
                .all_items
                .iter()
                .filter(|id| {
                    ordered_windows
                        .iter()
                        .copied()
                        .find(|w| w.id == **id)
                        .is_some_and(|w| Self::matches_filter(&query_lower, w))
                })
                .cloned()
                .collect();
        }

        if self.items.is_empty() {
            self.selected_index = 0;
            return;
        }
        if let Some(prev) = old_selected {
            if let Some(idx) = self.items.iter().position(|id| id == &prev) {
                self.selected_index = idx;
                return;
            }
        }
        self.selected_index = self.selected_index.min(self.items.len() - 1);
    }

    fn build_view(&self, ordered_windows: &[&WindowInfo]) -> SwitcherView {
        let items: Vec<WindowInfo> = self
            .items
            .iter()
            .filter_map(|id| ordered_windows.iter().copied().find(|w| w.id == *id))
            .cloned()
            .collect();
        let selected_index = if items.is_empty() {
            0
        } else {
            self.selected_index.min(items.len() - 1)
        };
        let selected_id = if self.selection_lost {
            None
        } else {
            items.get(selected_index).map(|w| w.id.clone())
        };
        SwitcherView {
            active: self.active && !self.all_items.is_empty(),
            selected_index,
            selected_id,
            items,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::model::Rect;

    fn make_win(
        id: &str,
        app: &str,
        title: &str,
        pid: u32,
        active: bool,
        is_self: bool,
    ) -> WindowInfo {
        WindowInfo {
            id: id.to_string(),
            pid: Some(pid),
            app_name: app.to_string(),
            title: title.to_string(),
            frame: Rect::new(0, 0, 800, 600),
            monitor_id: "m1".to_string(),
            minimized: false,
            maximized: false,
            active,
            normal: true,
            resizable: true,
            closable: true,
            minimizable: true,
            is_self,
            app_id: None,
            workspace_ids: Vec::new(),
            on_all_workspaces: false,
            hidden: false,
            fullscreen: false,
            window_kind: None,
            display_name: None,
        }
    }

    #[test]
    fn mru_excludes_self_and_promotes_active_window() {
        let snap = WindowSnapshot {
            windows: vec![
                make_win("w1", "Editor", "main.rs", 10, true, false),
                make_win("self1", "Keyriven", "Palette", 99, false, false),
                make_win("self2", "Keyriven", "Settings", 100, false, true),
                make_win("w2", "Browser", "Docs", 20, false, false),
                make_win("w3", "Terminal", "Shell", 30, false, false),
            ],
            monitors: vec![],
            active_window_id: Some("w1".to_string()),
            self_pid: Some(99),
            self_window_ids: vec!["self2".to_string()],
            physical_coordinates: false,
            active_workspace_ids: Vec::new(),
            active_monitor_id: None,
        };
        let mut tracker = MruTracker::default();
        tracker.sync_snapshot(&snap);
        let ids: Vec<&str> = tracker
            .ordered_windows(&snap, true)
            .iter()
            .map(|w| w.id.as_str())
            .collect();
        assert_eq!(ids, vec!["w1", "w2", "w3"]);

        tracker.observe_focus("w3");
        let ids: Vec<&str> = tracker
            .ordered_windows(&snap, true)
            .iter()
            .map(|w| w.id.as_str())
            .collect();
        assert_eq!(ids, vec!["w3", "w1", "w2"]);
    }

    #[test]
    fn switcher_forward_reverse_release_and_escape_cancel() {
        let snap = WindowSnapshot {
            windows: vec![
                make_win("w1", "Editor", "main.rs", 10, true, false),
                make_win("w2", "Browser", "Docs", 20, false, false),
                make_win("w3", "Terminal", "Shell", 30, false, false),
            ],
            monitors: vec![],
            active_window_id: Some("w1".to_string()),
            self_pid: Some(99),
            self_window_ids: vec![],
            physical_coordinates: false,
            active_workspace_ids: Vec::new(),
            active_monitor_id: None,
        };
        let mut tracker = MruTracker::default();
        tracker.sync_snapshot(&snap);
        let ordered = tracker.ordered_windows(&snap, true);
        let mut sw = SwitcherSession::default();

        // Forward starts on w2 (previous MRU window).
        let v1 = sw.begin(&ordered, snap.effective_active_id(), false);
        assert!(v1.active);
        assert_eq!(v1.selected_id.as_deref(), Some("w2"));

        let v2 = sw.step(&ordered, false);
        assert_eq!(v2.selected_id.as_deref(), Some("w3"));

        // Wrap forward -> w1.
        let v3 = sw.step(&ordered, false);
        assert_eq!(v3.selected_id.as_deref(), Some("w1"));

        // Reverse -> w3.
        let v4 = sw.step(&ordered, true);
        assert_eq!(v4.selected_id.as_deref(), Some("w3"));

        // Release activates w3.
        assert_eq!(
            sw.release(&snap),
            SwitcherDecision::Activate {
                window_id: "w3".to_string()
            }
        );
        assert!(!sw.is_active());

        // Reverse begin lands on last (w3), then Escape cancels.
        let rv = sw.begin(&ordered, snap.effective_active_id(), true);
        assert_eq!(rv.selected_id.as_deref(), Some("w3"));
        assert_eq!(sw.cancel(), SwitcherDecision::Cancelled);
        assert!(!sw.is_active());
    }

    #[test]
    fn switcher_handles_stale_window_closing_before_release() {
        let snap1 = WindowSnapshot {
            windows: vec![
                make_win("w1", "Editor", "main.rs", 10, true, false),
                make_win("w2", "Browser", "Docs", 20, false, false),
            ],
            monitors: vec![],
            active_window_id: Some("w1".to_string()),
            self_pid: Some(99),
            self_window_ids: vec![],
            physical_coordinates: false,
            active_workspace_ids: Vec::new(),
            active_monitor_id: None,
        };
        let mut tracker = MruTracker::default();
        tracker.sync_snapshot(&snap1);
        let ordered1 = tracker.ordered_windows(&snap1, true);
        let mut sw = SwitcherSession::default();
        let v = sw.begin(&ordered1, snap1.effective_active_id(), false);
        assert_eq!(v.selected_id.as_deref(), Some("w2"));

        // w2 closes before modifier release.
        let snap2 = WindowSnapshot {
            windows: vec![make_win("w1", "Editor", "main.rs", 10, true, false)],
            monitors: vec![],
            active_window_id: Some("w1".to_string()),
            self_pid: Some(99),
            self_window_ids: vec![],
            physical_coordinates: false,
            active_workspace_ids: Vec::new(),
            active_monitor_id: None,
        };
        let decision = sw.release(&snap2);
        assert!(matches!(decision, SwitcherDecision::Unavailable { .. }));
        assert!(!sw.is_active());
    }

    #[test]
    fn switcher_select_navigate_filter_and_frozen_order() {
        let mut w1 = make_win("v1", "VS Code", "repo-a", 10, true, false);
        w1.display_name = Some("Built-in".to_string());
        let mut w2 = make_win("v2", "VS Code", "repo-b", 10, false, false);
        w2.display_name = Some("DELL".to_string());
        let w3 = make_win("b1", "Safari", "Docs", 20, false, false);
        let w4 = make_win("t1", "Terminal", "zsh", 30, false, false);
        let snap = WindowSnapshot {
            windows: vec![w1, w2, w3, w4],
            monitors: vec![],
            active_window_id: Some("v1".to_string()),
            self_pid: Some(99),
            self_window_ids: vec![],
            physical_coordinates: false,
            active_workspace_ids: Vec::new(),
            active_monitor_id: None,
        };
        let mut tracker = MruTracker::default();
        tracker.sync_snapshot(&snap);
        let ordered = tracker.ordered_windows(&snap, true);
        let mut sw = SwitcherSession::default();

        // All 4 windows appear individually (two VS Code windows NOT grouped).
        let v = sw.begin(&ordered, Some("v1"), false);
        assert_eq!(v.items.len(), 4);
        assert_eq!(v.selected_id.as_deref(), Some("v2"));

        // Spatial grid nav (2x2): index 1 (v2) -> down -> index 3 (t1) -> left -> index 2 (b1).
        let down = sw.navigate(&ordered, SwitcherNavDirection::Down, 2);
        assert_eq!(down.selected_id.as_deref(), Some("t1"));
        let left = sw.navigate(&ordered, SwitcherNavDirection::Left, 2);
        assert_eq!(left.selected_id.as_deref(), Some("b1"));

        // Direct select by ID.
        let sel = sw.select(&ordered, "v1");
        assert_eq!(sel.selected_id.as_deref(), Some("v1"));

        // Filter keeps full list intact; clearing restores all 4.
        let filtered = sw.apply_filter(&ordered, "DELL");
        assert_eq!(filtered.items.len(), 1);
        assert_eq!(filtered.selected_id.as_deref(), Some("v2"));
        let restored = sw.apply_filter(&ordered, "");
        assert_eq!(restored.items.len(), 4);

        // Frozen order preserved across sync even when MRU changes underneath.
        tracker.observe_focus("t1");
        let reordered = tracker.ordered_windows(&snap, true);
        let synced = sw.sync(&reordered);
        let synced_ids: Vec<&str> = synced.items.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(synced_ids, vec!["v1", "v2", "b1", "t1"]);
        assert_eq!(synced.selected_id.as_deref(), Some("v2"));
    }

    #[test]
    fn filter_updates_intended_target_and_blocks_invisible_release() {
        let snap = WindowSnapshot {
            windows: vec![
                make_win("A", "AppA", "Alpha", 1, true, false),
                make_win("B", "AppB", "Beta", 2, false, false),
                make_win("C", "AppC", "Gamma", 3, false, false),
            ],
            monitors: vec![],
            active_window_id: Some("A".to_string()),
            self_pid: Some(99),
            self_window_ids: vec![],
            physical_coordinates: false,
            active_workspace_ids: Vec::new(),
            active_monitor_id: None,
        };
        let mut tracker = MruTracker::default();
        tracker.sync_snapshot(&snap);
        let ordered = tracker.ordered_windows(&snap, true);

        // (a) begin [A,B,C] selecting B -> filter to C -> release activates C.
        let mut sw = SwitcherSession::default();
        assert_eq!(sw.begin(&ordered, Some("A"), false).selected_id.as_deref(), Some("B"));
        let filt_c = sw.apply_filter(&ordered, "Gamma");
        assert_eq!(filt_c.items.len(), 1);
        assert_eq!(filt_c.selected_id.as_deref(), Some("C"));
        assert_eq!(
            sw.release(&snap),
            SwitcherDecision::Activate {
                window_id: "C".to_string()
            }
        );

        // (b) filter to empty -> release does NOT activate B.
        let mut sw = SwitcherSession::default();
        assert_eq!(sw.begin(&ordered, Some("A"), false).selected_id.as_deref(), Some("B"));
        let filt_empty = sw.apply_filter(&ordered, "does-not-exist-xyz");
        assert!(filt_empty.items.is_empty());
        assert_eq!(filt_empty.selected_id, None);
        match sw.release(&snap) {
            SwitcherDecision::Unavailable { .. } => {}
            other => panic!("Expected Unavailable on empty filter release, got {other:?}"),
        }

        // (c) clear filter -> selection & release work cleanly.
        let mut sw = SwitcherSession::default();
        assert_eq!(sw.begin(&ordered, Some("A"), false).selected_id.as_deref(), Some("B"));
        assert!(sw.apply_filter(&ordered, "does-not-exist-xyz").items.is_empty());
        let cleared = sw.apply_filter(&ordered, "");
        assert_eq!(cleared.items.len(), 3);
        let target = cleared.selected_id.clone().expect("selection restored after clearing filter");
        assert_eq!(
            sw.release(&snap),
            SwitcherDecision::Activate { window_id: target }
        );
    }
}
