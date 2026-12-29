//! Shared cross-platform window-management engine: geometry snapping,
//! multi-monitor placement, MRU switcher state machine, title/app search,
//! opt-in shortcut conflict planning, capability reporting and Linux adapters.
//!
//! Privacy invariant: window titles stay in transient memory only and are
//! never logged, written to disk, or sent over the network.

pub mod capabilities;
pub mod geometry;
pub mod linux_gnome;
pub mod linux_parse;
#[cfg(target_os = "linux")]
pub mod linux_x11;
pub mod model;
pub mod mru;
pub mod search;
pub mod shortcuts;

use capabilities::{detect_linux_platform, CapabilityReport, OperationStatus};
use geometry::{plan_snap_action, RestoreStore};
use model::{SnapAction, WindowAction, WindowCommandPlan, WindowSnapshot};
use mru::{
    MruTracker, SwitcherDecision, SwitcherFilterPolicy, SwitcherNavDirection, SwitcherSession,
    SwitcherView,
};
use search::{search_windows, window_context_actions, ScoredWindow, WindowContextAction};
use serde_json::{json, Value};
use shortcuts::{
    load_window_settings, plan_shortcuts, save_window_settings, settings_path_for,
    OccupiedShortcut, PlatformKind, WindowSettings,
};
use std::collections::HashSet;
use std::io::{BufRead, Write};
use std::path::PathBuf;

/// Stateful, UI-agnostic window-management session shared across C ABI ports
/// and the Linux `keyriven-engine --wm-rpc` helper.
pub struct WindowManagerSession {
    settings_path: Option<PathBuf>,
    settings: WindowSettings,
    settings_diagnostic: Option<String>,
    snapshot: WindowSnapshot,
    mru: MruTracker,
    switcher: SwitcherSession,
    restore: RestoreStore,
    capabilities: Option<CapabilityReport>,
}

impl WindowManagerSession {
    pub fn new(settings_path: Option<PathBuf>) -> Self {
        let (settings, settings_diagnostic) = load_window_settings(settings_path.as_deref());
        Self {
            settings_path,
            settings,
            settings_diagnostic,
            snapshot: WindowSnapshot::default(),
            mru: MruTracker::default(),
            switcher: SwitcherSession::default(),
            restore: RestoreStore::default(),
            capabilities: None,
        }
    }

    pub fn from_usage_path(usage_path: Option<&std::path::Path>) -> Self {
        Self::new(usage_path.map(settings_path_for))
    }

    pub fn settings(&self) -> &WindowSettings {
        &self.settings
    }

    pub fn settings_diagnostic(&self) -> Option<&str> {
        self.settings_diagnostic.as_deref()
    }

    pub fn set_settings(&mut self, settings: WindowSettings) -> Result<WindowSettings, String> {
        let validated = settings.validate()?;
        save_window_settings(self.settings_path.as_deref(), &validated)?;
        self.settings = validated.clone();
        self.settings_diagnostic = None;
        if !self.settings.enabled {
            let _ = self.switcher.cancel();
        }
        Ok(validated)
    }

    pub fn set_capabilities(&mut self, report: CapabilityReport) {
        self.capabilities = Some(report);
    }

    pub fn capabilities(&self) -> Option<&CapabilityReport> {
        self.capabilities.as_ref()
    }

    pub fn snapshot(&self) -> &WindowSnapshot {
        &self.snapshot
    }

    pub fn observe_focus(&mut self, window_id: &str) {
        self.mru.observe_focus(window_id);
    }

    fn switcher_candidates<'a>(
        mru: &MruTracker,
        snapshot: &'a WindowSnapshot,
        settings: &WindowSettings,
    ) -> Vec<&'a model::WindowInfo> {
        let policy = SwitcherFilterPolicy {
            include_minimized: settings.include_minimized_in_switcher,
            include_hidden: settings.advanced_switcher.include_hidden,
            include_fullscreen: settings.advanced_switcher.include_fullscreen,
            excluded_apps: settings.advanced_switcher.excluded_apps.clone(),
        };
        mru.ordered_windows(snapshot, true)
            .into_iter()
            .filter(|w| policy.allows(w))
            .collect()
    }

    pub fn set_snapshot(&mut self, snapshot: WindowSnapshot) {
        let live_ids: HashSet<String> = snapshot
            .eligible_windows()
            .into_iter()
            .map(|w| w.id.clone())
            .collect();
        self.restore.prune_stale(&live_ids);
        self.mru.sync_snapshot(&snapshot);
        self.snapshot = snapshot;
        if self.switcher.is_active() {
            let ordered = Self::switcher_candidates(&self.mru, &self.snapshot, &self.settings);
            let _ = self.switcher.sync(&ordered);
        }
    }

    pub fn has_restore(&self, window_id: &str) -> bool {
        self.restore.peek(window_id).is_some()
    }

    pub fn ordered_windows(&self, include_minimized: bool) -> Vec<&model::WindowInfo> {
        self.mru.ordered_windows(&self.snapshot, include_minimized)
    }

    pub fn search(&self, query: &str, max_results: usize) -> Vec<ScoredWindow> {
        let ordered = self.ordered_windows(true);
        search_windows(query, &ordered, max_results)
    }

    pub fn context_actions(&self, window_id: &str) -> Result<Vec<WindowContextAction>, String> {
        let win = self.snapshot.find_target(window_id)?;
        Ok(window_context_actions(
            self.capabilities.as_ref(),
            win,
            self.snapshot.monitors.len(),
            self.has_restore(window_id),
        ))
    }

    pub fn plan_action(
        &mut self,
        window_id: Option<&str>,
        action: WindowAction,
    ) -> Result<WindowCommandPlan, String> {
        if let Some(caps) = self.capabilities.as_ref() {
            let cap_key = action.capability_key();
            if let Some(op) = caps.operation(cap_key) {
                if op.status != OperationStatus::Supported {
                    return Err(format!("{} {}", op.reason, op.guidance).trim().to_string());
                }
            }
        }
        let target_id = match window_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => id.to_string(),
            None => self
                .snapshot
                .effective_active_id()
                .map(str::to_string)
                .ok_or_else(|| "No active non-Keyriven window is available.".to_string())?,
        };
        let target = self.snapshot.find_target(&target_id)?.clone();
        match action {
            WindowAction::Focus => {
                self.mru.observe_focus(&target.id);
                Ok(WindowCommandPlan::Focus {
                    window_id: target.id,
                })
            }
            WindowAction::Minimize => {
                if !target.minimizable {
                    return Err("That window cannot be minimized.".to_string());
                }
                Ok(WindowCommandPlan::Minimize {
                    window_id: target.id,
                })
            }
            WindowAction::Close => {
                if !target.closable {
                    return Err("That window cannot be closed.".to_string());
                }
                Ok(WindowCommandPlan::Close {
                    window_id: target.id,
                })
            }
            WindowAction::Snap(snap) => {
                let plan = plan_snap_action(
                    snap,
                    &target,
                    &self.snapshot.monitors,
                    self.snapshot.physical_coordinates,
                    &mut self.restore,
                )?;
                if matches!(snap, SnapAction::NextMonitor) || !target.minimized {
                    self.mru.observe_focus(&target.id);
                }
                Ok(plan)
            }
        }
    }

    pub fn switcher_begin(&mut self, reverse: bool) -> SwitcherView {
        let ordered = Self::switcher_candidates(&self.mru, &self.snapshot, &self.settings);
        self.switcher
            .begin(&ordered, self.snapshot.effective_active_id(), reverse)
    }

    pub fn switcher_step(&mut self, reverse: bool) -> SwitcherView {
        let ordered = Self::switcher_candidates(&self.mru, &self.snapshot, &self.settings);
        self.switcher.step(&ordered, reverse)
    }

    pub fn switcher_sync(&mut self) -> SwitcherView {
        let ordered = Self::switcher_candidates(&self.mru, &self.snapshot, &self.settings);
        self.switcher.sync(&ordered)
    }

    pub fn switcher_select(&mut self, window_id: &str) -> SwitcherView {
        let ordered = Self::switcher_candidates(&self.mru, &self.snapshot, &self.settings);
        self.switcher.select(&ordered, window_id)
    }

    pub fn switcher_navigate(
        &mut self,
        direction: SwitcherNavDirection,
        columns: usize,
    ) -> SwitcherView {
        let ordered = Self::switcher_candidates(&self.mru, &self.snapshot, &self.settings);
        self.switcher.navigate(&ordered, direction, columns)
    }

    pub fn switcher_filter(&mut self, query: &str) -> SwitcherView {
        let ordered = Self::switcher_candidates(&self.mru, &self.snapshot, &self.settings);
        self.switcher.apply_filter(&ordered, query)
    }

    pub fn switcher_action(
        &mut self,
        action: WindowAction,
        window_id: Option<&str>,
    ) -> Result<WindowCommandPlan, String> {
        if !self.switcher.is_active() {
            return Err("No active switcher session.".to_string());
        }
        let target_id = match window_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => id.to_string(),
            None => self
                .switcher
                .selected_id()
                .map(str::to_string)
                .ok_or_else(|| "No window is currently selected in the switcher.".to_string())?,
        };
        if !self.switcher.is_visible_candidate(&target_id) {
            return Err("Target window is not in the visible switcher candidates.".to_string());
        }
        self.plan_action(Some(&target_id), action)
    }

    pub fn switcher_release(&mut self) -> SwitcherDecision {
        let decision = self.switcher.release(&self.snapshot);
        if let SwitcherDecision::Activate { ref window_id } = decision {
            self.mru.observe_focus(window_id);
        }
        decision
    }

    pub fn switcher_cancel(&mut self) -> SwitcherDecision {
        self.switcher.cancel()
    }

    pub fn plan_shortcuts(
        &self,
        platform: PlatformKind,
        launcher_hotkey: Option<&str>,
        occupied: &[OccupiedShortcut],
    ) -> Vec<shortcuts::PlannedShortcut> {
        plan_shortcuts(platform, &self.settings, launcher_hotkey, occupied)
    }
}

/// Detect the active Linux window backend and probe its live capabilities.
pub enum LinuxBackend {
    #[cfg(target_os = "linux")]
    X11(linux_x11::X11Adapter),
    GnomeWayland(linux_gnome::GnomeWaylandAdapter),
    Unsupported(String),
}

impl LinuxBackend {
    pub fn detect(self_pid: Option<u32>) -> Self {
        let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
        let wayland_display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
        let x11_display = std::env::var("DISPLAY").unwrap_or_default();
        let desktop = std::env::var("XDG_CURRENT_DESKTOP")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| std::env::var("XDG_SESSION_DESKTOP").ok())
            .unwrap_or_default();
        match detect_linux_platform(&session_type, &wayland_display, &x11_display, &desktop) {
            #[cfg(target_os = "linux")]
            PlatformKind::LinuxX11 => Self::X11(linux_x11::X11Adapter::new(self_pid)),
            PlatformKind::LinuxWaylandGnome => {
                Self::GnomeWayland(linux_gnome::GnomeWaylandAdapter::new(desktop, self_pid))
            }
            _ => Self::Unsupported(desktop),
        }
    }

    pub fn capabilities(&self) -> CapabilityReport {
        match self {
            #[cfg(target_os = "linux")]
            Self::X11(adapter) => adapter.probe_capabilities(),
            Self::GnomeWayland(adapter) => adapter.probe_capabilities(),
            Self::Unsupported(desktop) => capabilities::linux_wayland_generic(desktop),
        }
    }

    pub fn snapshot(&self) -> Result<WindowSnapshot, String> {
        match self {
            #[cfg(target_os = "linux")]
            Self::X11(adapter) => adapter.snapshot(),
            Self::GnomeWayland(adapter) => adapter.snapshot(),
            Self::Unsupported(desktop) => Err(capabilities::linux_wayland_generic(desktop).summary),
        }
    }

    pub fn apply_plan(&self, plan: &WindowCommandPlan) -> Result<(), String> {
        match self {
            #[cfg(target_os = "linux")]
            Self::X11(adapter) => adapter.apply_plan(plan),
            Self::GnomeWayland(adapter) => adapter.apply_plan(plan),
            Self::Unsupported(desktop) => Err(capabilities::linux_wayland_generic(desktop).summary),
        }
    }

    pub fn configure_switcher(&self, config: &Value) -> Result<Value, String> {
        match self {
            Self::GnomeWayland(adapter) => adapter.configure_switcher(config),
            _ => Ok(json!({"ok": false, "unsupported": true})),
        }
    }

    pub fn begin_switcher(&self, reverse: bool) -> Result<bool, String> {
        match self {
            Self::GnomeWayland(adapter) => adapter.begin_switcher(reverse),
            _ => Err("Native GNOME switcher is unavailable on this session.".to_string()),
        }
    }

    pub fn cancel_switcher(&self) -> Result<bool, String> {
        match self {
            Self::GnomeWayland(adapter) => adapter.cancel_switcher(),
            _ => Ok(false),
        }
    }
}

/// Default Linux window-management settings path (`$XDG_CONFIG_HOME/keyriven/window-management.json`).
pub fn linux_default_settings_path() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg)
            .join("keyriven")
            .join(shortcuts::WM_SETTINGS_FILENAME);
    }
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".config")
        .join("keyriven")
        .join(shortcuts::WM_SETTINGS_FILENAME)
}

/// Handle one JSON RPC request line for `keyriven-engine --wm-rpc`.
pub fn handle_wm_rpc_line(
    session: &mut WindowManagerSession,
    backend: &LinuxBackend,
    line: &str,
) -> Value {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return json!({"ok": false, "error": "Invalid JSON request."}),
    };
    let op = req.get("op").and_then(Value::as_str).unwrap_or("");
    match op {
        "capabilities" => {
            let caps = backend.capabilities();
            session.set_capabilities(caps.clone());
            json!({"ok": true, "capabilities": caps})
        }
        "settings_get" => {
            let caps = backend.capabilities();
            let defaults = WindowSettings::defaults_for(caps.platform);
            let effective = session.settings().filled_with_defaults(caps.platform);
            json!({
                "ok": true,
                "settings": effective,
                "defaults": defaults,
                "diagnostic": session.settings_diagnostic(),
            })
        }
        "settings_set" => {
            let Some(raw) = req.get("settings") else {
                return json!({"ok": false, "error": "Missing settings object."});
            };
            let parsed: WindowSettings = match serde_json::from_value(raw.clone()) {
                Ok(v) => v,
                Err(_) => return json!({"ok": false, "error": "Invalid settings payload."}),
            };
            match session.set_settings(parsed) {
                Ok(saved) => {
                    let self_pid = req.get("selfPid").and_then(Value::as_u64);
                    let mut cfg = json!({
                        "layout": saved.advanced_switcher.layout,
                        "showPreviews": saved.advanced_switcher.show_previews,
                        "showDisplayBadges": saved.advanced_switcher.show_display_badges,
                        "showDelayMs": saved.advanced_switcher.show_delay_ms,
                        "includeHidden": saved.advanced_switcher.include_hidden,
                        "includeFullscreen": saved.advanced_switcher.include_fullscreen,
                        "includeMinimized": saved.include_minimized_in_switcher,
                        "excludedApps": saved.advanced_switcher.excluded_apps,
                        "optInAltTabLinux": saved.enabled && saved.advanced_switcher.opt_in_alt_tab_linux,
                    });
                    if let Some(pid) = self_pid {
                        cfg["selfPid"] = json!(pid);
                    }
                    let takeover_requested =
                        saved.enabled && saved.advanced_switcher.opt_in_alt_tab_linux;
                    let (gnome_sync, gnome_sync_error) = match backend.configure_switcher(&cfg) {
                        Ok(val) => {
                            let ok = val.get("ok").and_then(Value::as_bool) == Some(true);
                            if takeover_requested && !ok {
                                let err = val
                                    .get("error")
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                                    .unwrap_or_else(|| {
                                        if val.get("unsupported").and_then(Value::as_bool)
                                            == Some(true)
                                        {
                                            "GNOME Alt+Tab takeover is unsupported on this session."
                                                .to_string()
                                        } else {
                                            "GNOME Alt+Tab takeover failed.".to_string()
                                        }
                                    });
                                (Some(val), Some(err))
                            } else {
                                (Some(val), None)
                            }
                        }
                        Err(err) => {
                            if takeover_requested {
                                (None, Some(err))
                            } else {
                                (Some(json!({"ok": false, "error": err})), Some(err))
                            }
                        }
                    };
                    let mut resp = json!({"ok": true, "settings": saved, "gnomeSwitcher": gnome_sync});
                    if let Some(err) = gnome_sync_error {
                        resp["gnomeSyncError"] = json!(err);
                    }
                    resp
                }
                Err(error) => json!({"ok": false, "error": error}),
            }
        }
        "plan_shortcuts" => {
            let caps = backend.capabilities();
            let launcher_hotkey = req.get("launcherHotkey").and_then(Value::as_str);
            let occupied: Vec<OccupiedShortcut> = req
                .get("occupied")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let planned = session.plan_shortcuts(caps.platform, launcher_hotkey, &occupied);
            json!({"ok": true, "platform": caps.platform, "shortcuts": planned})
        }
        "snapshot" => {
            let caps = backend.capabilities();
            session.set_capabilities(caps.clone());
            if let Some(pid) = req.get("selfPid").and_then(Value::as_u64) {
                let _ = pid;
            }
            match backend.snapshot() {
                Ok(mut snap) => {
                    if let Some(pid) = req.get("selfPid").and_then(Value::as_u64) {
                        snap.self_pid = Some(pid as u32);
                    }
                    if let Some(ids) = req.get("selfWindowIds").and_then(Value::as_array) {
                        snap.self_window_ids = ids
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect();
                    }
                    session.set_snapshot(snap);
                    let windows: Vec<model::WindowInfo> =
                        session.ordered_windows(true).into_iter().cloned().collect();
                    json!({
                        "ok": true,
                        "capabilities": caps,
                        "monitors": session.snapshot().monitors,
                        "windows": windows,
                    })
                }
                Err(error) => json!({
                    "ok": false,
                    "capabilities": caps,
                    "error": error,
                }),
            }
        }
        "search" => {
            let query = req.get("query").and_then(Value::as_str).unwrap_or("");
            let limit = req.get("maxResults").and_then(Value::as_u64).unwrap_or(8) as usize;
            let results = session.search(query, limit);
            json!({"ok": true, "results": results})
        }
        "context_actions" => {
            let window_id = req.get("windowId").and_then(Value::as_str).unwrap_or("");
            match session.context_actions(window_id) {
                Ok(actions) => json!({"ok": true, "actions": actions}),
                Err(error) => json!({"ok": false, "error": error}),
            }
        }
        "action" => {
            let action_str = req.get("action").and_then(Value::as_str).unwrap_or("");
            let Some(action) = WindowAction::parse(action_str) else {
                return json!({"ok": false, "error": format!("Unknown window action '{action_str}'.")});
            };
            let window_id = req.get("windowId").and_then(Value::as_str);
            let caps = backend.capabilities();
            session.set_capabilities(caps);
            if let Ok(mut snap) = backend.snapshot() {
                if let Some(pid) = req.get("selfPid").and_then(Value::as_u64) {
                    snap.self_pid = Some(pid as u32);
                }
                session.set_snapshot(snap);
            }
            match session.plan_action(window_id, action) {
                Ok(plan) => match backend.apply_plan(&plan) {
                    Ok(()) => json!({"ok": true, "plan": plan}),
                    Err(error) => json!({"ok": false, "error": error}),
                },
                Err(error) => json!({"ok": false, "error": error}),
            }
        }
        "observe_focus" => {
            let window_id = req.get("windowId").and_then(Value::as_str).unwrap_or("");
            session.observe_focus(window_id);
            json!({"ok": true})
        }
        "switcher_begin" | "switcher_step" => {
            let reverse = req.get("reverse").and_then(Value::as_bool).unwrap_or(false);
            let caps = backend.capabilities();
            session.set_capabilities(caps);
            if let Ok(mut snap) = backend.snapshot() {
                if let Some(pid) = req.get("selfPid").and_then(Value::as_u64) {
                    snap.self_pid = Some(pid as u32);
                }
                session.set_snapshot(snap);
            }
            let view = if op == "switcher_begin" {
                session.switcher_begin(reverse)
            } else {
                session.switcher_step(reverse)
            };
            json!({"ok": true, "view": view})
        }
        "switcher_sync" => {
            if let Ok(mut snap) = backend.snapshot() {
                if let Some(pid) = req.get("selfPid").and_then(Value::as_u64) {
                    snap.self_pid = Some(pid as u32);
                }
                session.set_snapshot(snap);
            }
            json!({"ok": true, "view": session.switcher_sync()})
        }
        "switcher_select" => {
            let window_id = req.get("windowId").and_then(Value::as_str).unwrap_or("");
            json!({"ok": true, "view": session.switcher_select(window_id)})
        }
        "switcher_navigate" => {
            let dir_raw = req.get("direction").and_then(Value::as_str).unwrap_or("");
            let Some(direction) = SwitcherNavDirection::parse(dir_raw) else {
                return json!({"ok": false, "error": format!("Unknown navigation direction '{dir_raw}'.")});
            };
            let columns = req.get("columns").and_then(Value::as_u64).unwrap_or(1) as usize;
            json!({"ok": true, "view": session.switcher_navigate(direction, columns)})
        }
        "switcher_filter" => {
            let query = req.get("query").and_then(Value::as_str).unwrap_or("");
            json!({"ok": true, "view": session.switcher_filter(query)})
        }
        "switcher_action" => {
            let action_str = req.get("action").and_then(Value::as_str).unwrap_or("");
            let Some(action) = WindowAction::parse(action_str) else {
                return json!({"ok": false, "error": format!("Unknown switcher action '{action_str}'.")});
            };
            let mut snap = match backend.snapshot() {
                Ok(snap) => snap,
                Err(error) => {
                    return json!({"ok": false, "error": format!("Could not refresh window snapshot: {error}")});
                }
            };
            if let Some(pid) = req.get("selfPid").and_then(Value::as_u64) {
                snap.self_pid = Some(pid as u32);
            }
            session.set_snapshot(snap);
            let window_id = req.get("windowId").and_then(Value::as_str);
            match session.switcher_action(action, window_id) {
                Ok(plan) => match backend.apply_plan(&plan) {
                    Ok(()) => json!({"ok": true, "plan": plan}),
                    Err(error) => json!({"ok": false, "error": error}),
                },
                Err(error) => json!({"ok": false, "error": error}),
            }
        }
        "gnome_configure_switcher" => {
            let mut cfg = req.get("config").cloned().unwrap_or_else(|| json!({}));
            if let Some(pid) = req.get("selfPid").and_then(Value::as_u64) {
                cfg["selfPid"] = json!(pid);
            }
            match backend.configure_switcher(&cfg) {
                Ok(result) => json!({"ok": true, "result": result}),
                Err(error) => json!({"ok": false, "error": error}),
            }
        }
        "gnome_begin_switcher" => {
            let reverse = req.get("reverse").and_then(Value::as_bool).unwrap_or(false);
            let caller_pid = req.get("callerPid").and_then(Value::as_u64);
            let self_pid = req.get("selfPid").and_then(Value::as_u64);
            let caps = backend.capabilities();
            let settings = session.settings().clone();
            let effective = settings.filled_with_defaults(caps.platform);
            let action_key = if reverse {
                "switcher_prev"
            } else {
                "switcher_next"
            };
            let accelerator = effective
                .shortcuts
                .get(action_key)
                .and_then(|raw| shortcuts::ShortcutChord::parse(raw))
                .map(|chord| chord.to_gsettings());
            let mut cfg = json!({
                "layout": settings.advanced_switcher.layout,
                "showPreviews": settings.advanced_switcher.show_previews,
                "showDisplayBadges": settings.advanced_switcher.show_display_badges,
                "showDelayMs": settings.advanced_switcher.show_delay_ms,
                "includeHidden": settings.advanced_switcher.include_hidden,
                "includeFullscreen": settings.advanced_switcher.include_fullscreen,
                "includeMinimized": settings.include_minimized_in_switcher,
                "excludedApps": settings.advanced_switcher.excluded_apps,
            });
            if let Some(accel) = accelerator {
                cfg["accelerator"] = json!(accel);
            }
            if let Some(pid) = self_pid {
                cfg["selfPid"] = json!(pid);
            }
            if let Some(pid) = caller_pid {
                cfg["selfPids"] = json!([pid]);
            }
            if let Err(error) = backend.configure_switcher(&cfg) {
                return json!({"ok": false, "error": error});
            }
            match backend.begin_switcher(reverse) {
                Ok(started) => json!({"ok": started, "started": started}),
                Err(error) => json!({"ok": false, "error": error}),
            }
        }
        "gnome_cancel_switcher" => match backend.cancel_switcher() {
            Ok(cancelled) => json!({"ok": true, "cancelled": cancelled}),
            Err(error) => json!({"ok": false, "error": error}),
        },
        "switcher_release" => {
            match backend.snapshot() {
                Ok(mut snap) => {
                    if let Some(pid) = req.get("selfPid").and_then(Value::as_u64) {
                        snap.self_pid = Some(pid as u32);
                    }
                    session.set_snapshot(snap);
                }
                Err(error) => {
                    let _ = session.switcher_cancel();
                    let decision = SwitcherDecision::Unavailable {
                        reason: error.clone(),
                    };
                    return json!({"ok": false, "decision": decision, "error": error});
                }
            }
            let decision = session.switcher_release();
            if let SwitcherDecision::Activate { ref window_id } = decision {
                if let Err(error) = backend.apply_plan(&WindowCommandPlan::Focus {
                    window_id: window_id.clone(),
                }) {
                    return json!({"ok": false, "decision": decision, "error": error});
                }
            }
            json!({"ok": true, "decision": decision})
        }
        "switcher_cancel" => {
            let decision = session.switcher_cancel();
            json!({"ok": true, "decision": decision})
        }
        other => json!({"ok": false, "error": format!("Unsupported wm-rpc op '{other}'.")}),
    }
}

/// Serve newline-delimited JSON RPC requests on stdin/stdout for Linux desktop.
pub fn serve_wm_rpc<R: BufRead, W: Write>(
    session: &mut WindowManagerSession,
    backend: &LinuxBackend,
    reader: &mut R,
    writer: &mut W,
) -> std::io::Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        let bytes = reader.read_line(&mut line)?;
        if bytes == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = handle_wm_rpc_line(session, backend, trimmed);
        writeln!(writer, "{response}")?;
        writer.flush()?;
    }
    Ok(())
}

/// One-shot helper invoked by `keyriven-engine --wm-action <action>` (used by
/// opt-in GNOME custom keybindings or CLI scripting).
pub fn run_one_shot_action(action_str: &str, window_id: Option<&str>) -> Result<Value, String> {
    let action = WindowAction::parse(action_str)
        .ok_or_else(|| format!("Unknown window action '{action_str}'."))?;
    let mut session = WindowManagerSession::new(Some(linux_default_settings_path()));
    let backend = LinuxBackend::detect(None);
    let caps = backend.capabilities();
    session.set_capabilities(caps);
    let snap = backend.snapshot()?;
    session.set_snapshot(snap);
    let plan = session.plan_action(window_id, action)?;
    backend.apply_plan(&plan)?;
    Ok(json!({"ok": true, "plan": plan}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::{MonitorInfo, Rect, WindowInfo};

    fn sample_snapshot() -> WindowSnapshot {
        WindowSnapshot {
            windows: vec![
                WindowInfo {
                    id: "w1".to_string(),
                    pid: Some(10),
                    app_name: "Firefox".to_string(),
                    title: "Secret Draft — Local Only".to_string(),
                    frame: Rect::new(0, 32, 800, 600),
                    monitor_id: "m1".to_string(),
                    minimized: false,
                    maximized: false,
                    active: true,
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
                },
                WindowInfo {
                    id: "w2".to_string(),
                    pid: Some(20),
                    app_name: "Terminal".to_string(),
                    title: "shell".to_string(),
                    frame: Rect::new(100, 100, 700, 500),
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
                },
                WindowInfo {
                    id: "self".to_string(),
                    pid: Some(99),
                    app_name: "Keyriven".to_string(),
                    title: "Keyriven".to_string(),
                    frame: Rect::new(300, 300, 600, 400),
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
                },
            ],
            monitors: vec![MonitorInfo {
                id: "m1".to_string(),
                name: "Primary".to_string(),
                frame: Rect::new(0, 0, 1920, 1080),
                work_area: Rect::new(0, 32, 1920, 1048),
                scale_factor: 1.0,
                primary: true,
            }],
            active_window_id: Some("w1".to_string()),
            self_pid: Some(99),
            self_window_ids: vec![],
            physical_coordinates: false,
            active_workspace_ids: Vec::new(),
            active_monitor_id: None,
        }
    }

    #[test]
    fn session_keeps_titles_out_of_persisted_settings_and_blocks_self_target() {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-wm-session-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("window-management.json");
        let mut session = WindowManagerSession::new(Some(path.clone()));
        session.set_snapshot(sample_snapshot());
        let mut settings = WindowSettings::defaults_for(PlatformKind::LinuxX11);
        settings.enabled = true;
        session.set_settings(settings).unwrap();

        let disk = std::fs::read_to_string(&path).unwrap();
        assert!(!disk.contains("Secret Draft"));
        assert!(!disk.contains("Firefox"));

        // Self target is rejected.
        assert!(session
            .plan_action(Some("self"), WindowAction::Focus)
            .is_err());
        // Search finds window by title/app without returning self.
        let found = session.search("secret", 6);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].window.id, "w1");
        assert!(session.search("keyriven", 6).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rpc_handles_settings_capabilities_and_errors() {
        let mut session = WindowManagerSession::new(None);
        let backend = LinuxBackend::Unsupported("TestCompositor".to_string());
        let caps = handle_wm_rpc_line(&mut session, &backend, r#"{"op":"capabilities"}"#);
        assert_eq!(caps["ok"], true);
        assert_eq!(caps["capabilities"]["platform"], "linux_wayland_generic");

        let plan = handle_wm_rpc_line(
            &mut session,
            &backend,
            r#"{"op":"plan_shortcuts","launcherHotkey":"ctrl+space","occupied":[]}"#,
        );
        assert_eq!(plan["ok"], true);
        assert!(plan["shortcuts"].as_array().unwrap().len() >= 10);

        let bad = handle_wm_rpc_line(
            &mut session,
            &backend,
            r#"{"op":"action","action":"snap_left"}"#,
        );
        assert_eq!(bad["ok"], false);
    }

    #[test]
    fn set_snapshot_removing_selected_window_prevents_wrong_activation() {
        let mut session = WindowManagerSession::new(None);
        let mut snap = sample_snapshot();
        snap.windows.push(model::WindowInfo {
            id: "w3".to_string(),
            pid: Some(30),
            app_name: "Terminal".to_string(),
            title: "Shell".to_string(),
            frame: model::Rect::new(20, 20, 800, 600),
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
        });
        session.set_snapshot(snap.clone());
        let begin = session.switcher_begin(false);
        assert_eq!(begin.selected_id.as_deref(), Some("w2"));

        // Close selected window w2 right before modifier release.
        let mut snap_after_close = snap;
        snap_after_close.windows.retain(|w| w.id != "w2");
        session.set_snapshot(snap_after_close);

        // Must NOT silently shift selection to w3 and activate it!
        match session.switcher_release() {
            SwitcherDecision::Unavailable { .. } => {}
            other => panic!("Expected Unavailable after selected window closed, got {other:?}"),
        }
    }

    #[test]
    fn switcher_action_rejects_inactive_or_empty_filter() {
        let mut session = WindowManagerSession::new(None);
        session.set_snapshot(sample_snapshot());

        // Inactive switcher must reject close without targeting the focused OS window.
        assert!(session.switcher_action(WindowAction::Close, None).is_err());

        // Active switcher with a filter matching nothing must reject close.
        let _ = session.switcher_begin(false);
        let filtered = session.switcher_filter("no-such-window-xyz");
        assert!(filtered.items.is_empty());
        assert!(session.switcher_action(WindowAction::Close, None).is_err());

        // Explicit window_id outside filtered items must be rejected.
        let filtered_one = session.switcher_filter("Docs");
        let hidden_id = sample_snapshot()
            .windows
            .into_iter()
            .map(|w| w.id)
            .find(|id| !filtered_one.items.iter().any(|item| &item.id == id))
            .expect("snapshot has a window outside filter");
        assert!(session
            .switcher_action(WindowAction::Close, Some(&hidden_id))
            .is_err());
    }

    #[test]
    fn switcher_action_rpc_fails_closed_when_snapshot_fails() {
        let mut session = WindowManagerSession::new(None);
        session.set_snapshot(sample_snapshot());
        let _ = session.switcher_begin(false);
        let failing_backend = LinuxBackend::Unsupported("Hyprland".to_string());
        let resp = handle_wm_rpc_line(
            &mut session,
            &failing_backend,
            r#"{"op":"switcher_action","action":"close"}"#,
        );
        assert_eq!(resp["ok"], false);
        assert!(resp["error"]
            .as_str()
            .unwrap_or("")
            .contains("Could not refresh window snapshot"));
    }

    #[test]
    fn switcher_release_rpc_fails_closed_when_snapshot_fails() {
        let mut session = WindowManagerSession::new(None);
        session.set_snapshot(sample_snapshot());
        let begin = session.switcher_begin(false);
        assert!(begin.active);
        let failing_backend = LinuxBackend::Unsupported("Hyprland".to_string());
        let resp = handle_wm_rpc_line(&mut session, &failing_backend, r#"{"op":"switcher_release"}"#);
        assert_eq!(resp["ok"], false);
        assert_eq!(resp["decision"]["status"], "unavailable");
    }

    #[test]
    fn settings_set_reports_error_for_unsupported_gnome_takeover() {
        let mut session = WindowManagerSession::new(None);
        let backend = LinuxBackend::Unsupported("Hyprland".to_string());
        let resp = handle_wm_rpc_line(
            &mut session,
            &backend,
            r#"{"op":"settings_set","settings":{"enabled":true,"shortcuts":{},"includeMinimizedInSwitcher":true,"advancedSwitcher":{"optInAltTabLinux":true}}}"#,
        );
        assert_eq!(resp["ok"], true);
        assert!(resp["gnomeSyncError"]
            .as_str()
            .unwrap_or("")
            .to_lowercase()
            .contains("unsupported"));
    }
}
