//! Shared launcher search over live windows (reusing `crate::fuzzy`).
//!
//! Titles stay in memory only and are never logged or written to disk.

use crate::fuzzy;
use crate::windows::capabilities::{CapabilityReport, OperationStatus};
use crate::windows::model::{SnapAction, WindowInfo};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScoredWindow {
    pub score: i64,
    pub window: WindowInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowContextAction {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<String>,
}

/// Score a single window against `query` by title, app name, or combined text.
pub fn score_window(query: &str, window: &WindowInfo) -> Option<i64> {
    let q = query.trim();
    if q.is_empty() {
        return Some(0);
    }
    let mut best: Option<i64> = None;
    let mut consider = |text: &str, bonus: i64| {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some(score) = fuzzy::score_terms(q, trimmed) {
            let candidate = score + bonus;
            if best.is_none_or(|cur| candidate > cur) {
                best = Some(candidate);
            }
        }
    };
    consider(&window.title, 60);
    consider(&window.app_name, 50);
    if !window.app_name.trim().is_empty() && !window.title.trim().is_empty() {
        let combined = format!("{} {}", window.app_name.trim(), window.title.trim());
        consider(&combined, 20);
    }
    best
}

/// Search eligible MRU-ordered windows by title or app name.
///
/// An empty query preserves the caller's MRU ordering. Non-empty queries sort
/// deterministically by score descending, then MRU index, then title, then id.
pub fn search_windows(
    query: &str,
    ordered_windows: &[&WindowInfo],
    max_results: usize,
) -> Vec<ScoredWindow> {
    let limit = max_results.clamp(1, 32);
    let q = query.trim();
    if q.is_empty() {
        return ordered_windows
            .iter()
            .take(limit)
            .enumerate()
            .map(|(idx, win)| ScoredWindow {
                score: 1_000 - idx as i64,
                window: (*win).clone(),
            })
            .collect();
    }

    let mut matches: Vec<(i64, usize, &WindowInfo)> = ordered_windows
        .iter()
        .enumerate()
        .filter_map(|(idx, win)| score_window(q, win).map(|score| (score, idx, *win)))
        .collect();
    matches.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| {
                a.2.display_title()
                    .to_lowercase()
                    .cmp(&b.2.display_title().to_lowercase())
            })
            .then_with(|| a.2.id.cmp(&b.2.id))
    });
    matches.truncate(limit);
    matches
        .into_iter()
        .map(|(score, _, win)| ScoredWindow {
            score,
            window: win.clone(),
        })
        .collect()
}

/// Build safe, capability-aware contextual actions for a live window row.
pub fn window_context_actions(
    capabilities: Option<&CapabilityReport>,
    window: &WindowInfo,
    monitor_count: usize,
    has_restore: bool,
) -> Vec<WindowContextAction> {
    let check_cap = |cap_key: &str| -> (bool, Option<String>) {
        let Some(report) = capabilities else {
            return (true, None);
        };
        match report.operation(cap_key) {
            Some(op) if op.status == OperationStatus::Supported => (true, None),
            Some(op) => (false, Some(op.reason.clone())),
            None => (true, None),
        }
    };

    let push = |out: &mut Vec<WindowContextAction>,
                id: &str,
                label: &str,
                cap_key: &str,
                extra_disabled: Option<&str>| {
        let (cap_ok, cap_reason) = check_cap(cap_key);
        let (enabled, disabled_reason) = if let Some(msg) = extra_disabled {
            (false, Some(msg.to_string()))
        } else {
            (cap_ok, cap_reason)
        };
        out.push(WindowContextAction {
            id: id.to_string(),
            label: label.to_string(),
            kind: id.to_string(),
            enabled,
            disabled_reason,
        });
    };

    let mut actions = Vec::with_capacity(15);
    push(&mut actions, "focus_window", "Focus window", "focus", None);
    let min_disabled = if window.minimizable {
        None
    } else {
        Some("Window cannot be minimized.")
    };
    push(
        &mut actions,
        "minimize_window",
        "Minimize window",
        "minimize",
        min_disabled,
    );
    let close_disabled = if window.closable {
        None
    } else {
        Some("Window cannot be closed.")
    };
    push(
        &mut actions,
        "close_window",
        "Close window",
        "close",
        close_disabled,
    );

    let resize_disabled = if window.resizable {
        None
    } else {
        Some("Window cannot be resized.")
    };
    for snap in [
        SnapAction::LeftHalf,
        SnapAction::RightHalf,
        SnapAction::TopHalf,
        SnapAction::BottomHalf,
        SnapAction::TopLeftQuarter,
        SnapAction::TopRightQuarter,
        SnapAction::BottomLeftQuarter,
        SnapAction::BottomRightQuarter,
    ] {
        push(
            &mut actions,
            snap.id(),
            snap.label(),
            "move_resize",
            resize_disabled,
        );
    }
    push(
        &mut actions,
        SnapAction::Maximize.id(),
        SnapAction::Maximize.label(),
        "maximize",
        resize_disabled,
    );
    push(
        &mut actions,
        SnapAction::Center.id(),
        SnapAction::Center.label(),
        "move_resize",
        None,
    );
    let restore_disabled = if has_restore || window.maximized || window.minimized {
        None
    } else {
        Some("No saved pre-snap position.")
    };
    push(
        &mut actions,
        SnapAction::Restore.id(),
        SnapAction::Restore.label(),
        "restore",
        restore_disabled,
    );
    let monitor_disabled = if monitor_count >= 2 {
        None
    } else {
        Some("Only one monitor is connected.")
    };
    push(
        &mut actions,
        SnapAction::NextMonitor.id(),
        SnapAction::NextMonitor.label(),
        "next_monitor",
        monitor_disabled,
    );
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::capabilities;
    use crate::windows::model::Rect;

    fn win(id: &str, app: &str, title: &str) -> WindowInfo {
        WindowInfo {
            id: id.to_string(),
            pid: Some(100),
            app_name: app.to_string(),
            title: title.to_string(),
            frame: Rect::new(0, 0, 800, 600),
            monitor_id: "m1".to_string(),
            minimized: false,
            maximized: false,
            active: false,
            normal: true,
            resizable: true,
            closable: true,
            minimizable: true,
            is_self: false,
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
    fn searches_by_title_and_app_deterministically() {
        let w1 = win("1", "Firefox", "Rust Docs — Window");
        let w2 = win("2", "Code", "geometry.rs — keyriven");
        let w3 = win("3", "Terminal", "bash");
        let refs = vec![&w1, &w2, &w3];

        let bare = search_windows("", &refs, 6);
        assert_eq!(
            bare.iter()
                .map(|r| r.window.id.as_str())
                .collect::<Vec<_>>(),
            vec!["1", "2", "3"]
        );

        let by_title = search_windows("geom", &refs, 6);
        assert_eq!(by_title[0].window.id, "2");

        let by_app = search_windows("firefox", &refs, 6);
        assert_eq!(by_app[0].window.id, "1");

        let multi = search_windows("code keyriven", &refs, 6);
        assert_eq!(multi[0].window.id, "2");

        assert!(search_windows("zzzz", &refs, 6).is_empty());
    }

    #[test]
    fn context_actions_reflect_platform_capabilities_honestly() {
        let w = win("1", "Code", "main.rs");
        let caps = capabilities::linux_wayland_generic("sway");
        let actions = window_context_actions(Some(&caps), &w, 2, true);
        assert!(actions.iter().all(|a| !a.enabled));
        assert!(actions.iter().all(|a| a.disabled_reason.is_some()));

        let ok_caps = capabilities::windows();
        let ok_actions = window_context_actions(Some(&ok_caps), &w, 1, false);
        assert!(
            ok_actions
                .iter()
                .find(|a| a.id == "focus_window")
                .unwrap()
                .enabled
        );
        assert!(
            !ok_actions
                .iter()
                .find(|a| a.id == "next_monitor")
                .unwrap()
                .enabled
        );
        assert!(
            !ok_actions
                .iter()
                .find(|a| a.id == "restore")
                .unwrap()
                .enabled
        );
    }
}
