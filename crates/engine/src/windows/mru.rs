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

/// Pure state machine for the hold-and-cycle MRU window switcher.
#[derive(Debug, Clone, Default)]
pub struct SwitcherSession {
    active: bool,
    items: Vec<String>,
    selected_index: usize,
}

impl SwitcherSession {
    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn selected_id(&self) -> Option<&str> {
        if !self.active {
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
        self.items = ordered_windows.iter().map(|w| w.id.clone()).collect();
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
        self.build_view(ordered_windows)
    }

    /// Advance forward or backward through the active switcher list (wrapping).
    pub fn step(&mut self, ordered_windows: &[&WindowInfo], reverse: bool) -> SwitcherView {
        if !self.active {
            return self.begin(ordered_windows, None, reverse);
        }
        self.prune_with_slice(ordered_windows);
        if self.items.is_empty() {
            self.reset();
            return SwitcherView {
                active: false,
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
        self.build_view(ordered_windows)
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
        self.prune_with_slice(ordered_windows);
        if self.items.is_empty() {
            self.reset();
            return SwitcherView {
                active: false,
                selected_index: 0,
                selected_id: None,
                items: Vec::new(),
            };
        }
        self.build_view(ordered_windows)
    }

    /// Activate the currently selected window when the modifier key is released,
    /// validating against `live_snapshot` so stale or self windows are rejected.
    pub fn release(&mut self, live_snapshot: &WindowSnapshot) -> SwitcherDecision {
        if !self.active {
            return SwitcherDecision::Cancelled;
        }
        let selected = self.items.get(self.selected_index).cloned();
        self.reset();
        let Some(id) = selected else {
            return SwitcherDecision::Unavailable {
                reason: "No window was selected.".to_string(),
            };
        };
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
        self.items.clear();
        self.selected_index = 0;
    }

    fn prune_with_slice(&mut self, ordered_windows: &[&WindowInfo]) {
        let live: HashSet<&str> = ordered_windows.iter().map(|w| w.id.as_str()).collect();
        let old_selected = self.items.get(self.selected_index).cloned();
        self.items.retain(|id| live.contains(id.as_str()));
        for w in ordered_windows {
            if !self.items.iter().any(|existing| existing == &w.id) {
                self.items.push(w.id.clone());
            }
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
        let selected_id = items.get(selected_index).map(|w| w.id.clone());
        SwitcherView {
            active: self.active && !items.is_empty(),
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
        };
        let decision = sw.release(&snap2);
        assert!(matches!(decision, SwitcherDecision::Unavailable { .. }));
        assert!(!sw.is_active());
    }
}
