//! Thin Linux desktop client for Keyriven's shared Rust window-management
//! engine (`keyriven-engine --wm-rpc`) plus opt-in, conflict-checked GNOME
//! custom-keybinding registration.
//!
//! No GTK types live here so this module is independently testable without a
//! display. Window titles remain strictly in transient memory and are never
//! persisted or logged.

use crate::engine::resolve_engine_path;
use crate::shortcut::{
    format_gvariant_string, format_gvariant_string_array, parse_gvariant_string,
    parse_gvariant_string_array, scan_shortcuts, Chord, GSettingsRunner, ProcessGSettings,
    CUSTOM_KEYBINDING_SCHEMA_PREFIX, MEDIA_KEYS_SCHEMA,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

pub const GNOME_WM_PATH_PREFIX: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven-wm-";
pub const GNOME_WM_NAME_PREFIX: &str = "Keyriven Window:";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WmRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WmWindow {
    pub id: String,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub frame: WmRect,
    #[serde(default)]
    pub monitor_id: String,
    #[serde(default)]
    pub minimized: bool,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub workspace_ids: Vec<String>,
    #[serde(default)]
    pub on_all_workspaces: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub fullscreen: bool,
    #[serde(default)]
    pub display_name: Option<String>,
}

impl WmWindow {
    pub fn display_title(&self) -> &str {
        let t = self.title.trim();
        if !t.is_empty() {
            t
        } else {
            let a = self.app_name.trim();
            if !a.is_empty() {
                a
            } else {
                "Untitled window"
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WmOperationCapability {
    pub op: String,
    pub status: String,
    pub reason: String,
    pub guidance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WmCapabilityReport {
    pub platform: String,
    pub session_type: String,
    pub desktop: String,
    pub backend: String,
    pub summary: String,
    pub setup_guidance: String,
    pub operations: Vec<WmOperationCapability>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WmAdvancedSwitcherSettings {
    #[serde(default = "default_layout")]
    pub layout: String,
    #[serde(default = "default_true")]
    pub show_previews: bool,
    #[serde(default = "default_true")]
    pub show_display_badges: bool,
    #[serde(default = "default_show_delay_ms")]
    pub show_delay_ms: u32,
    #[serde(default = "default_true")]
    pub include_hidden: bool,
    #[serde(default = "default_true")]
    pub include_fullscreen: bool,
    #[serde(default)]
    pub excluded_apps: Vec<String>,
    #[serde(default = "default_max_preview_cache_mb")]
    pub max_preview_cache_mb: u32,
    #[serde(default)]
    pub opt_in_alt_tab_linux: bool,
}

fn default_layout() -> String {
    "grid".to_string()
}

fn default_show_delay_ms() -> u32 {
    80
}

fn default_max_preview_cache_mb() -> u32 {
    64
}

impl Default for WmAdvancedSwitcherSettings {
    fn default() -> Self {
        Self {
            layout: default_layout(),
            show_previews: true,
            show_display_badges: true,
            show_delay_ms: default_show_delay_ms(),
            include_hidden: true,
            include_fullscreen: true,
            excluded_apps: Vec::new(),
            max_preview_cache_mb: default_max_preview_cache_mb(),
            opt_in_alt_tab_linux: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WmSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub shortcuts: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub include_minimized_in_switcher: bool,
    #[serde(default)]
    pub advanced_switcher: WmAdvancedSwitcherSettings,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WmPlannedShortcut {
    pub action: String,
    pub label: String,
    pub binding: String,
    pub display: String,
    pub gsettings: String,
    pub status: String,
    #[serde(default)]
    pub conflict_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WmSwitcherView {
    pub active: bool,
    pub selected_index: usize,
    pub selected_id: Option<String>,
    pub items: Vec<WmWindow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WmSwitcherDecision {
    pub status: String,
    #[serde(default)]
    pub window_id: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WmOccupiedShortcut {
    pub chord: String,
    pub source: String,
}

/// Persistent pipe client to `keyriven-engine --wm-rpc`.
pub struct WmClient {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
}

impl Default for WmClient {
    fn default() -> Self {
        Self::new()
    }
}

impl WmClient {
    pub fn new() -> Self {
        Self {
            child: None,
            stdin: None,
            stdout: None,
        }
    }

    fn ensure_spawned(&mut self) -> Result<(), String> {
        if let Some(child) = self.child.as_mut() {
            if matches!(child.try_wait(), Ok(None)) {
                return Ok(());
            }
            self.shutdown();
        }
        let bin = resolve_engine_path().ok_or_else(|| {
            "keyriven-engine binary not found; window management unavailable.".to_string()
        })?;
        let mut child = Command::new(bin)
            .arg("--wm-rpc")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("Could not start keyriven-engine --wm-rpc: {e}"))?;
        let stdin = child.stdin.take().ok_or("Missing engine stdin pipe")?;
        let stdout = child.stdout.take().ok_or("Missing engine stdout pipe")?;
        self.stdin = Some(stdin);
        self.stdout = Some(BufReader::new(stdout));
        self.child = Some(child);
        Ok(())
    }

    pub fn shutdown(&mut self) {
        self.stdin = None;
        self.stdout = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn call(&mut self, request: Value) -> Result<Value, String> {
        self.ensure_spawned()?;
        let stdin = self.stdin.as_mut().ok_or("Engine stdin unavailable")?;
        let stdout = self.stdout.as_mut().ok_or("Engine stdout unavailable")?;
        if let Err(err) = writeln!(stdin, "{request}").and_then(|_| stdin.flush()) {
            self.shutdown();
            return Err(format!("Window management IPC write failed: {err}"));
        }
        let mut line = String::new();
        match stdout.read_line(&mut line) {
            Ok(0) => {
                self.shutdown();
                Err("Window management engine exited unexpectedly.".to_string())
            }
            Ok(_) => serde_json::from_str(&line)
                .map_err(|_| "Malformed window management response.".to_string()),
            Err(err) => {
                self.shutdown();
                Err(format!("Window management IPC read failed: {err}"))
            }
        }
    }

    pub fn capabilities(&mut self) -> Result<WmCapabilityReport, String> {
        let resp = self.call(json!({"op": "capabilities"}))?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(resp_err(&resp, "Capabilities unavailable."));
        }
        serde_json::from_value(resp["capabilities"].clone())
            .map_err(|_| "Invalid capability report.".to_string())
    }

    pub fn settings_get(&mut self) -> Result<(WmSettings, WmSettings, Option<String>), String> {
        let resp = self.call(json!({"op": "settings_get"}))?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(resp_err(&resp, "Window settings unavailable."));
        }
        let settings: WmSettings = serde_json::from_value(resp["settings"].clone())
            .map_err(|_| "Invalid window settings.".to_string())?;
        let defaults: WmSettings = serde_json::from_value(resp["defaults"].clone())
            .map_err(|_| "Invalid default window settings.".to_string())?;
        let diag = resp
            .get("diagnostic")
            .and_then(Value::as_str)
            .map(str::to_string);
        Ok((settings, defaults, diag))
    }

    pub fn settings_set(&mut self, settings: &WmSettings) -> Result<WmSettings, String> {
        let (saved, _gnome_sync_error) = self.settings_set_with_diagnostic(settings)?;
        Ok(saved)
    }

    pub fn settings_set_with_diagnostic(
        &mut self,
        settings: &WmSettings,
    ) -> Result<(WmSettings, Option<String>), String> {
        let resp = self.call(json!({
            "op": "settings_set",
            "settings": settings,
            "selfPid": std::process::id(),
        }))?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(resp_err(&resp, "Window settings could not be saved."));
        }
        let saved = serde_json::from_value(resp["settings"].clone())
            .map_err(|_| "Invalid saved window settings.".to_string())?;
        let gnome_sync_error = resp
            .get("gnomeSyncError")
            .and_then(Value::as_str)
            .map(str::to_string);
        Ok((saved, gnome_sync_error))
    }

    pub fn gnome_begin_switcher(
        &mut self,
        reverse: bool,
        caller_pid: u32,
    ) -> Result<bool, String> {
        let resp = self.call(json!({
            "op": "gnome_begin_switcher",
            "reverse": reverse,
            "callerPid": caller_pid,
        }))?;
        if resp.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(resp.get("started").and_then(Value::as_bool).unwrap_or(true))
        } else {
            Err(resp_err(&resp, "Native GNOME switcher unavailable."))
        }
    }

    pub fn gnome_cancel_switcher(&mut self) -> Result<bool, String> {
        let resp = self.call(json!({"op": "gnome_cancel_switcher"}))?;
        Ok(resp.get("cancelled").and_then(Value::as_bool).unwrap_or(false))
    }

    pub fn plan_shortcuts(
        &mut self,
        launcher_hotkey: Option<&str>,
        occupied: &[WmOccupiedShortcut],
    ) -> Result<Vec<WmPlannedShortcut>, String> {
        let resp = self.call(json!({
            "op": "plan_shortcuts",
            "launcherHotkey": launcher_hotkey,
            "occupied": occupied,
        }))?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(resp_err(&resp, "Shortcut planning failed."));
        }
        serde_json::from_value(resp["shortcuts"].clone())
            .map_err(|_| "Invalid shortcut plan.".to_string())
    }

    pub fn snapshot(
        &mut self,
        self_pid: u32,
    ) -> Result<(Vec<WmWindow>, WmCapabilityReport), String> {
        let resp = self.call(json!({"op": "snapshot", "selfPid": self_pid}))?;
        let caps: WmCapabilityReport = serde_json::from_value(resp["capabilities"].clone())
            .map_err(|_| "Invalid capability report.".to_string())?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(resp_err(&resp, &caps.summary));
        }
        let windows: Vec<WmWindow> = serde_json::from_value(resp["windows"].clone())
            .map_err(|_| "Invalid window list.".to_string())?;
        Ok((windows, caps))
    }

    pub fn action(
        &mut self,
        window_id: Option<&str>,
        action: &str,
        self_pid: u32,
    ) -> Result<(), String> {
        let resp = self.call(json!({
            "op": "action",
            "windowId": window_id,
            "action": action,
            "selfPid": self_pid,
        }))?;
        if resp.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err(resp_err(&resp, "Window action failed."))
        }
    }

    pub fn switcher_step(
        &mut self,
        begin: bool,
        reverse: bool,
        self_pid: u32,
    ) -> Result<WmSwitcherView, String> {
        let op = if begin {
            "switcher_begin"
        } else {
            "switcher_step"
        };
        let resp = self.call(json!({"op": op, "reverse": reverse, "selfPid": self_pid}))?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(resp_err(&resp, "Window switcher unavailable."));
        }
        serde_json::from_value(resp["view"].clone())
            .map_err(|_| "Invalid switcher view.".to_string())
    }

    pub fn observe_focus(&mut self, window_id: &str) -> Result<(), String> {
        let resp = self.call(json!({"op": "observe_focus", "windowId": window_id}))?;
        if resp.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err(resp_err(&resp, "Could not observe focus."))
        }
    }

    pub fn switcher_sync(&mut self, self_pid: u32) -> Result<WmSwitcherView, String> {
        let resp = self.call(json!({"op": "switcher_sync", "selfPid": self_pid}))?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(resp_err(&resp, "Window switcher sync failed."));
        }
        serde_json::from_value(resp["view"].clone())
            .map_err(|_| "Invalid switcher view.".to_string())
    }

    pub fn switcher_select(&mut self, window_id: &str) -> Result<WmSwitcherView, String> {
        let resp = self.call(json!({"op": "switcher_select", "windowId": window_id}))?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(resp_err(&resp, "Window switcher select failed."));
        }
        serde_json::from_value(resp["view"].clone())
            .map_err(|_| "Invalid switcher view.".to_string())
    }

    pub fn switcher_navigate(
        &mut self,
        direction: &str,
        columns: usize,
    ) -> Result<WmSwitcherView, String> {
        let resp = self.call(json!({
            "op": "switcher_navigate",
            "direction": direction,
            "columns": columns,
        }))?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(resp_err(&resp, "Window switcher navigation failed."));
        }
        serde_json::from_value(resp["view"].clone())
            .map_err(|_| "Invalid switcher view.".to_string())
    }

    pub fn switcher_filter(&mut self, query: &str) -> Result<WmSwitcherView, String> {
        let resp = self.call(json!({"op": "switcher_filter", "query": query}))?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(resp_err(&resp, "Window switcher filter failed."));
        }
        serde_json::from_value(resp["view"].clone())
            .map_err(|_| "Invalid switcher view.".to_string())
    }

    pub fn switcher_action(&mut self, action: &str, window_id: Option<&str>) -> Result<(), String> {
        let resp = self.call(json!({
            "op": "switcher_action",
            "action": action,
            "windowId": window_id,
        }))?;
        if resp.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err(resp_err(&resp, "Window switcher action failed."))
        }
    }

    pub fn switcher_release(&mut self, self_pid: u32) -> Result<WmSwitcherDecision, String> {
        let resp = self.call(json!({"op": "switcher_release", "selfPid": self_pid}))?;
        let decision: WmSwitcherDecision = serde_json::from_value(resp["decision"].clone())
            .map_err(|_| "Invalid switcher decision.".to_string())?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(resp_err(&resp, "Could not activate selected window."));
        }
        Ok(decision)
    }

    pub fn switcher_cancel(&mut self) {
        let _ = self.call(json!({"op": "switcher_cancel"}));
    }
}

impl Drop for WmClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn resp_err(resp: &Value, fallback: &str) -> String {
    resp.get("error")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback)
        .to_string()
}

/// Pure fuzzy/MRU filter for Linux UI rows using the already-refreshed live
/// snapshot (keeps GTK typing instantaneous with zero IPC per keystroke).
pub fn filter_windows(query: &str, windows: &[WmWindow], limit: usize) -> Vec<WmWindow> {
    let q = query.trim();
    if q.is_empty() {
        return windows.iter().take(limit).cloned().collect();
    }
    let lower = q.to_lowercase();
    let terms: Vec<&str> = lower.split_whitespace().collect();
    let mut scored: Vec<(i64, usize, &WmWindow)> = windows
        .iter()
        .enumerate()
        .filter_map(|(idx, win)| {
            let hay_title = win.title.to_lowercase();
            let hay_app = win.app_name.to_lowercase();
            let combined = format!("{hay_app} {hay_title}");
            if !terms.iter().all(|t| combined.contains(t)) {
                return None;
            }
            let mut score = 100i64;
            if hay_title.contains(&lower) {
                score += 120;
            }
            if hay_title.starts_with(&lower) {
                score += 80;
            }
            if hay_app.contains(&lower) {
                score += 90;
            }
            Some((score, idx, win))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, w)| w.clone())
        .collect()
}

/// Collect GNOME occupied shortcuts (excluding Keyriven's own `keyriven-wm-*`
/// entries) for conflict-safe planning.
pub fn collect_gnome_occupied<R: GSettingsRunner>(runner: &R) -> Vec<WmOccupiedShortcut> {
    let Ok(scan) = scan_shortcuts(runner) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for b in scan.builtin {
        out.push(WmOccupiedShortcut {
            chord: b.chord.to_gsettings(),
            source: format!("GNOME shortcut '{}'", b.key),
        });
    }
    for c in scan.custom {
        if c.path.starts_with(GNOME_WM_PATH_PREFIX) && is_keyriven_wm_custom(&c.name, &c.command) {
            continue;
        }
        if let Some(chord) = c.chord {
            let label = if c.name.trim().is_empty() {
                c.path
            } else {
                c.name
            };
            out.push(WmOccupiedShortcut {
                chord: chord.to_gsettings(),
                source: format!("custom shortcut '{label}'"),
            });
        }
    }
    out
}

fn is_keyriven_wm_custom(name: &str, command: &str) -> bool {
    name.starts_with(GNOME_WM_NAME_PREFIX)
        && command.to_ascii_lowercase().contains("keyriven")
        && (command.contains("--wm-action") || command.contains("--wm-switch"))
}

fn command_for_wm_action(exe_command: &str, action: &str) -> String {
    match action {
        "switcher_next" => format!("{exe_command} --wm-switch"),
        "switcher_prev" => format!("{exe_command} --wm-switch-prev"),
        other => format!("{exe_command} --wm-action {other}"),
    }
}

/// Synchronize opt-in, conflict-checked GNOME custom keybindings strictly for
/// `status == "ready"` window-management actions. Existing GNOME and foreign
/// custom shortcuts are never modified or deleted.
pub fn sync_gnome_wm_shortcuts<R: GSettingsRunner>(
    runner: &R,
    exe_path: &str,
    enabled: bool,
    planned: &[WmPlannedShortcut],
) -> Result<(), String> {
    let raw_paths = runner
        .get(MEDIA_KEYS_SCHEMA, "custom-keybindings")
        .map_err(|e| e.message())?;
    let mut paths = parse_gvariant_string_array(&raw_paths)?;

    let desired_paths: Vec<(String, &WmPlannedShortcut)> = if enabled {
        planned
            .iter()
            .filter(|p| p.status == "ready" && !p.gsettings.is_empty())
            .map(|p| (format!("{GNOME_WM_PATH_PREFIX}{}/", p.action), p))
            .collect()
    } else {
        Vec::new()
    };

    // Remove only Keyriven-owned wm paths that are no longer desired.
    let mut kept = Vec::with_capacity(paths.len());
    for path in paths.drain(..) {
        if path.starts_with(GNOME_WM_PATH_PREFIX) && !desired_paths.iter().any(|(d, _)| d == &path)
        {
            let schema = format!("{CUSTOM_KEYBINDING_SCHEMA_PREFIX}{path}");
            let name = runner
                .get(&schema, "name")
                .ok()
                .and_then(|r| parse_gvariant_string(&r).ok())
                .unwrap_or_default();
            let cmd = runner
                .get(&schema, "command")
                .ok()
                .and_then(|r| parse_gvariant_string(&r).ok())
                .unwrap_or_default();
            if is_keyriven_wm_custom(&name, &cmd) {
                let _ = runner.reset(&schema, "name");
                let _ = runner.reset(&schema, "command");
                let _ = runner.reset(&schema, "binding");
                continue;
            }
        }
        kept.push(path);
    }

    // Write each ready Keyriven wm binding (skipping any path owned by something foreign).
    for (path, item) in &desired_paths {
        let schema = format!("{CUSTOM_KEYBINDING_SCHEMA_PREFIX}{path}");
        if kept.contains(path) {
            let name = runner
                .get(&schema, "name")
                .ok()
                .and_then(|r| parse_gvariant_string(&r).ok())
                .unwrap_or_default();
            let cmd = runner
                .get(&schema, "command")
                .ok()
                .and_then(|r| parse_gvariant_string(&r).ok())
                .unwrap_or_default();
            if !name.is_empty() && !is_keyriven_wm_custom(&name, &cmd) {
                continue;
            }
        }
        let name = format!("{GNOME_WM_NAME_PREFIX} {}", item.label);
        let cmd = command_for_wm_action(exe_path, &item.action);
        if Chord::parse(&item.gsettings).is_none() {
            continue;
        }
        runner
            .set(&schema, "name", &format_gvariant_string(&name))
            .map_err(|e| e.message())?;
        runner
            .set(&schema, "command", &format_gvariant_string(&cmd))
            .map_err(|e| e.message())?;
        runner
            .set(&schema, "binding", &format_gvariant_string(&item.gsettings))
            .map_err(|e| e.message())?;
        if !kept.contains(path) {
            kept.push(path.clone());
        }
    }

    runner
        .set(
            MEDIA_KEYS_SCHEMA,
            "custom-keybindings",
            &format_gvariant_string_array(&kept),
        )
        .map_err(|e| e.message())
}

pub fn collect_system_occupied() -> Vec<WmOccupiedShortcut> {
    let runner = ProcessGSettings::new();
    collect_gnome_occupied(&runner)
}

/// Run a single window action from the CLI (`keyriven --wm-action <action>`).
pub fn run_action_cli(action: &str, window_id: Option<&str>) -> Result<(), String> {
    let mut client = WmClient::new();
    client.action(window_id, action, std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_windows_matches_title_and_app_and_preserves_mru() {
        let windows = vec![
            WmWindow {
                id: "1".to_string(),
                pid: Some(10),
                app_name: "Firefox".to_string(),
                title: "Docs — Keyriven".to_string(),
                frame: WmRect::default(),
                monitor_id: String::new(),
                minimized: false,
                maximized: false,
                active: false,
                app_id: None,
                workspace_ids: Vec::new(),
                on_all_workspaces: false,
                hidden: false,
                fullscreen: false,
                display_name: None,
            },
            WmWindow {
                id: "2".to_string(),
                pid: Some(20),
                app_name: "Terminal".to_string(),
                title: "cargo test".to_string(),
                frame: WmRect::default(),
                monitor_id: String::new(),
                minimized: false,
                maximized: false,
                active: false,
                app_id: None,
                workspace_ids: Vec::new(),
                on_all_workspaces: false,
                hidden: false,
                fullscreen: false,
                display_name: None,
            },
        ];
        assert_eq!(filter_windows("", &windows, 6).len(), 2);
        assert_eq!(filter_windows("firefox", &windows, 6)[0].id, "1");
        assert_eq!(filter_windows("cargo", &windows, 6)[0].id, "2");
        assert!(filter_windows("missing", &windows, 6).is_empty());
    }

    #[test]
    fn command_generation_matches_switcher_and_actions() {
        assert_eq!(
            command_for_wm_action("/usr/bin/keyriven", "switcher_next"),
            "/usr/bin/keyriven --wm-switch"
        );
        assert_eq!(
            command_for_wm_action("/usr/bin/keyriven", "switcher_prev"),
            "/usr/bin/keyriven --wm-switch-prev"
        );
        assert_eq!(
            command_for_wm_action("\"/opt/My Apps/keyriven\"", "snap_left"),
            "\"/opt/My Apps/keyriven\" --wm-action snap_left"
        );
    }
}
