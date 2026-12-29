//! Ubuntu GNOME Wayland adapter talking to the opt-in Keyriven Window Bridge
//! GNOME Shell extension over the session DBus via `gdbus`.
//!
//! Never uses unsafe/private `org.gnome.Shell.Eval` APIs. When the extension is
//! absent or disabled, every call returns an explicit `ExtensionRequired` error.

use crate::windows::capabilities::{self, CapabilityReport};
use crate::windows::linux_parse::{parse_gdbus_bool, parse_gdbus_ping, parse_gdbus_string};
use crate::windows::model::{MonitorInfo, WindowCommandPlan, WindowInfo, WindowSnapshot};
use std::process::Command;

pub const GNOME_BRIDGE_DEST: &str = "io.github.prakhar-1005.keyriven.WindowBridge";
pub const GNOME_BRIDGE_PATH: &str = "/io/github/prakhar_1005/keyriven/WindowBridge";
pub const GNOME_BRIDGE_IFACE: &str = "io.github.prakhar_1005.keyriven.WindowBridge";

/// Seam for `gdbus call` execution so unit tests can mock DBus replies cleanly.
pub trait GdbusRunner {
    fn call(&self, method: &str, args: &[String]) -> Result<String, String>;
}

/// Encode a Rust string as a safe single-quoted GVariant string literal for `gdbus call`.
pub fn encode_gvariant_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                for u in c.encode_utf8(&mut [0; 4]).bytes() {
                    out.push_str(&format!("\\x{u:02x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

pub struct ProcessGdbus;

impl GdbusRunner for ProcessGdbus {
    fn call(&self, method: &str, args: &[String]) -> Result<String, String> {
        let fq_method = format!("{GNOME_BRIDGE_IFACE}.{method}");
        let mut cmd = Command::new("gdbus");
        cmd.args([
            "call",
            "--session",
            "--timeout",
            "2",
            "--dest",
            GNOME_BRIDGE_DEST,
            "--object-path",
            GNOME_BRIDGE_PATH,
            "--method",
            &fq_method,
        ]);
        for arg in args {
            cmd.arg(arg);
        }
        let output = cmd.output().map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                "gdbus command not found; GNOME Wayland window bridge is unavailable.".to_string()
            } else {
                format!("Could not invoke gdbus: {err}")
            }
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(classify_gdbus_error(&stderr));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}

fn classify_gdbus_error(stderr: &str) -> String {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("serviceunknown")
        || lower.contains("name has no owner")
        || lower.contains("was not provided by any .service")
    {
        "Optional Keyriven Window Bridge GNOME Shell extension is not installed or enabled."
            .to_string()
    } else if lower.contains("timeout") || lower.contains("timed out") {
        "Timed out waiting for Keyriven Window Bridge GNOME Shell extension.".to_string()
    } else if stderr.is_empty() {
        "GNOME Wayland window bridge call failed.".to_string()
    } else {
        stderr.to_string()
    }
}

pub struct GnomeWaylandAdapter<R: GdbusRunner = ProcessGdbus> {
    runner: R,
    desktop: String,
    self_pid: Option<u32>,
}

impl GnomeWaylandAdapter<ProcessGdbus> {
    pub fn new(desktop: String, self_pid: Option<u32>) -> Self {
        Self {
            runner: ProcessGdbus,
            desktop,
            self_pid,
        }
    }
}

impl<R: GdbusRunner> GnomeWaylandAdapter<R> {
    pub fn with_runner(runner: R, desktop: String, self_pid: Option<u32>) -> Self {
        Self {
            runner,
            desktop,
            self_pid,
        }
    }

    pub fn probe_capabilities(&self) -> CapabilityReport {
        // Prefer v2 GetCapabilities handshake, falling back to v1 Ping.
        if let Ok(out) = self.runner.call("GetCapabilities", &[]) {
            if let Some(json_str) = parse_gdbus_string(&out) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&json_str) {
                    let version = val
                        .get("version")
                        .and_then(|v| v.as_str())
                        .unwrap_or("0.2.0");
                    let thumbnails = val
                        .get("thumbnails")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let icons = val.get("icons").and_then(|v| v.as_bool()).unwrap_or(false);
                    let workspaces = val
                        .get("workspaces")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let overlay_hud = val
                        .get("overlayHud")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    return capabilities::linux_wayland_gnome_with_features(
                        &self.desktop,
                        true,
                        Some(version),
                        thumbnails,
                        icons,
                        workspaces,
                        overlay_hud,
                    );
                }
            }
        }
        match self.runner.call("Ping", &[]) {
            Ok(out) => match parse_gdbus_ping(&out) {
                Some((true, version)) => {
                    capabilities::linux_wayland_gnome(&self.desktop, true, Some(&version))
                }
                _ => capabilities::linux_wayland_gnome(&self.desktop, false, None),
            },
            Err(_) => capabilities::linux_wayland_gnome(&self.desktop, false, None),
        }
    }

    pub fn configure_switcher(
        &self,
        config: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let payload = encode_gvariant_string(&config.to_string());
        let out = self.runner.call("ConfigureSwitcher", &[payload])?;
        let json_str = parse_gdbus_string(&out)
            .ok_or_else(|| "Malformed ConfigureSwitcher response from GNOME bridge.".to_string())?;
        let val: serde_json::Value = serde_json::from_str(&json_str)
            .map_err(|_| "Could not decode ConfigureSwitcher response from GNOME bridge.".to_string())?;
        if val.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            let err = val
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("ConfigureSwitcher failed.");
            return Err(err.to_string());
        }
        Ok(val)
    }

    pub fn begin_switcher(&self, reverse: bool) -> Result<bool, String> {
        let out = self
            .runner
            .call("BeginSwitcher", &[if reverse { "true" } else { "false" }.to_string()])?;
        parse_gdbus_bool(&out)
            .ok_or_else(|| "Malformed BeginSwitcher response from GNOME bridge.".to_string())
    }

    pub fn cancel_switcher(&self) -> Result<bool, String> {
        let out = self.runner.call("CancelSwitcher", &[])?;
        parse_gdbus_bool(&out)
            .ok_or_else(|| "Malformed CancelSwitcher response from GNOME bridge.".to_string())
    }

    pub fn snapshot(&self) -> Result<WindowSnapshot, String> {
        // Prefer v2 GetSwitcherSnapshot which returns windows, monitors, and active workspace context.
        if let Ok(snap_out) = self.runner.call("GetSwitcherSnapshot", &[]) {
            if let Some(snap_json) = parse_gdbus_string(&snap_out) {
                if let Ok(mut snap) = serde_json::from_str::<WindowSnapshot>(&snap_json) {
                    snap.self_pid = self.self_pid;
                    snap.physical_coordinates = false;
                    if snap.active_window_id.is_none() {
                        snap.active_window_id =
                            snap.windows.iter().find(|w| w.active).map(|w| w.id.clone());
                    }
                    return Ok(snap);
                }
            }
        }

        let win_out = self.runner.call("ListWindows", &[])?;
        let win_json = parse_gdbus_string(&win_out)
            .ok_or_else(|| "Malformed ListWindows response from GNOME bridge.".to_string())?;
        let windows: Vec<WindowInfo> = serde_json::from_str(&win_json)
            .map_err(|_| "Could not decode window list from GNOME bridge.".to_string())?;

        let mon_out = self.runner.call("ListMonitors", &[])?;
        let mon_json = parse_gdbus_string(&mon_out)
            .ok_or_else(|| "Malformed ListMonitors response from GNOME bridge.".to_string())?;
        let monitors: Vec<MonitorInfo> = serde_json::from_str(&mon_json)
            .map_err(|_| "Could not decode monitor list from GNOME bridge.".to_string())?;

        let active_window_id = windows.iter().find(|w| w.active).map(|w| w.id.clone());
        Ok(WindowSnapshot {
            windows,
            monitors,
            active_window_id,
            self_pid: self.self_pid,
            self_window_ids: Vec::new(),
            // GNOME Shell's Meta/Clutter stage reports unified logical coordinates.
            physical_coordinates: false,
            active_workspace_ids: Vec::new(),
            active_monitor_id: None,
        })
    }

    pub fn apply_plan(&self, plan: &WindowCommandPlan) -> Result<(), String> {
        match plan {
            WindowCommandPlan::Focus { window_id } => {
                self.call_bool("FocusWindow", std::slice::from_ref(window_id))
            }
            WindowCommandPlan::Minimize { window_id } => {
                self.call_bool("MinimizeWindow", std::slice::from_ref(window_id))
            }
            WindowCommandPlan::Close { window_id } => {
                self.call_bool("CloseWindow", std::slice::from_ref(window_id))
            }
            WindowCommandPlan::Maximize {
                window_id,
                unminimize,
                ..
            } => {
                if *unminimize {
                    let _ = self.call_bool("FocusWindow", std::slice::from_ref(window_id));
                }
                self.call_bool("MaximizeWindow", std::slice::from_ref(window_id))
            }
            WindowCommandPlan::MoveResize {
                window_id,
                target_frame,
                unmaximize,
                unminimize,
                ..
            }
            | WindowCommandPlan::Restore {
                window_id,
                target_frame,
                unmaximize,
                unminimize,
                ..
            } => {
                if *unminimize {
                    let _ = self.call_bool("FocusWindow", std::slice::from_ref(window_id));
                }
                if *unmaximize {
                    let _ = self.call_bool("UnmaximizeWindow", std::slice::from_ref(window_id));
                }
                self.call_bool(
                    "MoveResizeWindow",
                    &[
                        window_id.clone(),
                        target_frame.x.to_string(),
                        target_frame.y.to_string(),
                        target_frame.width.to_string(),
                        target_frame.height.to_string(),
                    ],
                )
            }
        }
    }

    fn call_bool(&self, method: &str, args: &[String]) -> Result<(), String> {
        let out = self.runner.call(method, args)?;
        match parse_gdbus_bool(&out) {
            Some(true) => Ok(()),
            Some(false) => {
                Err("Target window is no longer available or refused the operation.".to_string())
            }
            None => Err(format!("Malformed {method} response from GNOME bridge.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::capabilities::OperationStatus;
    use crate::windows::model::Rect;
    use std::cell::RefCell;

    struct MockGdbus {
        responses: RefCell<Vec<Result<String, String>>>,
        calls: RefCell<Vec<(String, Vec<String>)>>,
    }

    impl GdbusRunner for MockGdbus {
        fn call(&self, method: &str, args: &[String]) -> Result<String, String> {
            self.calls
                .borrow_mut()
                .push((method.to_string(), args.to_vec()));
            self.responses.borrow_mut().remove(0)
        }
    }

    #[test]
    fn missing_extension_reports_extension_required() {
        let mock = MockGdbus {
            responses: RefCell::new(vec![
                Err(classify_gdbus_error(
                    "Error: GDBus.Error:org.freedesktop.DBus.Error.ServiceUnknown: The name has no owner",
                )),
                Err(classify_gdbus_error(
                    "Error: GDBus.Error:org.freedesktop.DBus.Error.ServiceUnknown: The name has no owner",
                )),
            ]),
            calls: RefCell::new(vec![]),
        };
        let adapter = GnomeWaylandAdapter::with_runner(mock, "ubuntu:GNOME".to_string(), Some(42));
        let caps = adapter.probe_capabilities();
        assert_eq!(
            caps.operation("enumerate").unwrap().status,
            OperationStatus::ExtensionRequired
        );
    }

    #[test]
    fn active_extension_snapshots_and_applies_move_resize() {
        let win_json = r#"[{"id":"101","pid":77,"appName":"Files","title":"Home","frame":{"x":10,"y":40,"width":800,"height":600},"monitorId":"0","minimized":false,"maximized":true,"active":true,"normal":true,"resizable":true,"closable":true,"minimizable":true,"isSelf":false}]"#;
        let mon_json = r#"[{"id":"0","name":"eDP-1","frame":{"x":0,"y":0,"width":1920,"height":1080},"workArea":{"x":0,"y":32,"width":1920,"height":1048},"scaleFactor":1.5,"primary":true}]"#;
        let gdbus_win = format!("('{}',)", win_json.replace('\'', "\\'"));
        let gdbus_mon = format!("('{}',)", mon_json.replace('\'', "\\'"));
        let mock = MockGdbus {
            responses: RefCell::new(vec![
                Err("UnknownMethod".to_string()),
                Ok("(true, '0.1.0')".to_string()),
                Err("UnknownMethod".to_string()),
                Ok(gdbus_win),
                Ok(gdbus_mon),
                Ok("(true,)".to_string()),
                Ok("(true,)".to_string()),
            ]),
            calls: RefCell::new(vec![]),
        };
        let adapter = GnomeWaylandAdapter::with_runner(mock, "ubuntu:GNOME".to_string(), Some(42));
        let caps = adapter.probe_capabilities();
        assert!(caps.is_supported("move_resize"));
        let snap = adapter.snapshot().unwrap();
        assert_eq!(snap.windows.len(), 1);
        assert_eq!(snap.monitors[0].scale_factor, 1.5);
        assert_eq!(snap.active_window_id.as_deref(), Some("101"));

        adapter
            .apply_plan(&WindowCommandPlan::MoveResize {
                window_id: "101".to_string(),
                target_frame: Rect::new(0, 32, 960, 1048),
                target_monitor_id: "0".to_string(),
                target_scale: 1.5,
                unmaximize: true,
                unminimize: false,
            })
            .unwrap();
        let calls = adapter.runner.calls.borrow();
        assert_eq!(calls[5].0, "UnmaximizeWindow");
        assert_eq!(calls[6].0, "MoveResizeWindow");
        assert_eq!(calls[6].1, vec!["101", "0", "32", "960", "1048"]);
    }

    #[test]
    fn encode_gvariant_string_escapes_special_chars() {
        assert_eq!(encode_gvariant_string("plain"), "'plain'");
        assert_eq!(
            encode_gvariant_string(r#"{"k":"a'b\c\nd"}"#),
            r#"'{"k":"a\'b\\c\\nd"}'"#
        );
        assert_eq!(
            encode_gvariant_string("line1\nline2\t'q'\\"),
            r#"'line1\nline2\t\'q\'\\'"#
        );
    }
}
