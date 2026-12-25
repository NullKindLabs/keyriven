//! Explicit per-platform window-management capability matrix and setup copy.
//!
//! Unsupported or permission-gated operations are reported honestly instead of
//! pretending to succeed or using private/unsafe compositor APIs.

use crate::windows::shortcuts::PlatformKind;
use serde::{Deserialize, Serialize};

pub const ALL_OPERATIONS: &[&str] = &[
    "enumerate",
    "focus",
    "minimize",
    "close",
    "move_resize",
    "maximize",
    "restore",
    "next_monitor",
    "mru_switcher",
    "global_shortcuts",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    Supported,
    PermissionRequired,
    ExtensionRequired,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationCapability {
    pub op: String,
    pub status: OperationStatus,
    pub reason: String,
    pub guidance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityReport {
    pub platform: PlatformKind,
    pub session_type: String,
    pub desktop: String,
    pub backend: String,
    pub summary: String,
    pub setup_guidance: String,
    pub operations: Vec<OperationCapability>,
}

impl CapabilityReport {
    pub fn operation(&self, op: &str) -> Option<&OperationCapability> {
        self.operations.iter().find(|item| item.op == op)
    }

    pub fn is_supported(&self, op: &str) -> bool {
        self.operation(op)
            .is_some_and(|item| item.status == OperationStatus::Supported)
    }
}

fn op(op: &str, status: OperationStatus, reason: &str, guidance: &str) -> OperationCapability {
    OperationCapability {
        op: op.to_string(),
        status,
        reason: reason.to_string(),
        guidance: guidance.to_string(),
    }
}

pub fn macos(accessibility_granted: bool) -> CapabilityReport {
    if accessibility_granted {
        CapabilityReport {
            platform: PlatformKind::MacOs,
            session_type: "native".to_string(),
            desktop: "macOS".to_string(),
            backend: "macos-accessibility".to_string(),
            summary: "Window management is available via macOS Accessibility.".to_string(),
            setup_guidance:
                "Shortcuts are opt-in. Cmd+Tab and Cmd+Space are never claimed automatically."
                    .to_string(),
            operations: ALL_OPERATIONS
                .iter()
                .map(|name| {
                    op(
                        name,
                        OperationStatus::Supported,
                        "Supported via Accessibility and Carbon hotkeys.",
                        "",
                    )
                })
                .collect(),
        }
    } else {
        let guidance = "Open System Settings → Privacy & Security → Accessibility, enable Keyriven, then retry. Screen Recording is not required (no live previews).";
        CapabilityReport {
            platform: PlatformKind::MacOs,
            session_type: "native".to_string(),
            desktop: "macOS".to_string(),
            backend: "macos-accessibility".to_string(),
            summary: "Accessibility permission is required to inspect or move other apps' windows."
                .to_string(),
            setup_guidance: guidance.to_string(),
            operations: ALL_OPERATIONS
                .iter()
                .map(|name| {
                    if *name == "global_shortcuts" {
                        op(
                            name,
                            OperationStatus::Supported,
                            "Carbon RegisterEventHotKey works without Accessibility.",
                            "",
                        )
                    } else {
                        op(
                            name,
                            OperationStatus::PermissionRequired,
                            "macOS Accessibility permission is not granted.",
                            guidance,
                        )
                    }
                })
                .collect(),
        }
    }
}

pub fn windows() -> CapabilityReport {
    CapabilityReport {
        platform: PlatformKind::Windows,
        session_type: "native".to_string(),
        desktop: "Windows".to_string(),
        backend: "win32".to_string(),
        summary: "Window management is available via Win32 (elevated/UIPI windows cannot be controlled from a standard process)."
            .to_string(),
        setup_guidance: "Shortcuts are opt-in via RegisterHotKey. Win+* chords and Alt+Tab are never claimed."
            .to_string(),
        operations: ALL_OPERATIONS
            .iter()
            .map(|name| {
                op(
                    name,
                    OperationStatus::Supported,
                    "Supported via Win32 APIs (standard-integrity windows).",
                    "Windows running as Administrator require matching elevation due to UIPI.",
                )
            })
            .collect(),
    }
}

pub fn linux_x11(display_available: bool, ewmh_supported: bool) -> CapabilityReport {
    if !display_available {
        return CapabilityReport {
            platform: PlatformKind::LinuxX11,
            session_type: "x11".to_string(),
            desktop: "X11".to_string(),
            backend: "x11-ewmh".to_string(),
            summary: "No X11 display is available.".to_string(),
            setup_guidance: "Run Keyriven inside an active X11 graphical session.".to_string(),
            operations: ALL_OPERATIONS
                .iter()
                .map(|name| {
                    op(
                        name,
                        OperationStatus::Unsupported,
                        "DISPLAY is not set or X11 could not be opened.",
                        "Launch Keyriven from a desktop session.",
                    )
                })
                .collect(),
        };
    }
    if !ewmh_supported {
        return CapabilityReport {
            platform: PlatformKind::LinuxX11,
            session_type: "x11".to_string(),
            desktop: "X11".to_string(),
            backend: "x11-ewmh".to_string(),
            summary: "The running X11 window manager does not expose EWMH window-management atoms."
                .to_string(),
            setup_guidance: "Use an EWMH-compliant window manager (e.g. Mutter, KWin, Xfwm4, Openbox)."
                .to_string(),
            operations: ALL_OPERATIONS
                .iter()
                .map(|name| {
                    op(
                        name,
                        OperationStatus::Unsupported,
                        "Window manager does not advertise _NET_CLIENT_LIST/_NET_SUPPORTING_WM_CHECK.",
                        "Switch to an EWMH-compliant X11 window manager.",
                    )
                })
                .collect(),
        };
    }
    CapabilityReport {
        platform: PlatformKind::LinuxX11,
        session_type: "x11".to_string(),
        desktop: "X11".to_string(),
        backend: "x11-ewmh".to_string(),
        summary: "Window management is available via X11 EWMH and RandR.".to_string(),
        setup_guidance:
            "Shortcuts are opt-in and never overwrite GNOME or desktop-reserved bindings."
                .to_string(),
        operations: ALL_OPERATIONS
            .iter()
            .map(|name| {
                op(
                    name,
                    OperationStatus::Supported,
                    "Supported via X11 EWMH/RandR.",
                    "",
                )
            })
            .collect(),
    }
}

pub fn linux_wayland_gnome(
    desktop: &str,
    extension_available: bool,
    extension_version: Option<&str>,
) -> CapabilityReport {
    let ext_guidance = "Install and enable the optional Keyriven Window Bridge GNOME Shell extension (see docs/window-management.md), then log out and back in. Keyriven never uses unsafe Shell.Eval mode.";
    if extension_available {
        let ver = extension_version.unwrap_or("unknown");
        let mut operations: Vec<OperationCapability> = ALL_OPERATIONS
            .iter()
            .map(|name| {
                if *name == "mru_switcher" {
                    op(
                        name,
                        OperationStatus::Supported,
                        "Window list/focus uses the opt-in GNOME Shell extension. On Wayland, releasing a modifier while another app holds focus may not reach GTK — press Enter to activate if needed.",
                        "Use the launcher switcher or GNOME custom keybindings.",
                    )
                } else if *name == "global_shortcuts" {
                    op(
                        name,
                        OperationStatus::Supported,
                        "Global shortcuts use conflict-checked GNOME custom keybindings invoking keyriven --wm-action.",
                        "Taken GNOME chords (such as Ctrl+Alt+Tab or workspace arrows) are left untouched.",
                    )
                } else {
                    op(
                        name,
                        OperationStatus::Supported,
                        "Supported via the opt-in Keyriven Window Bridge GNOME Shell extension.",
                        "",
                    )
                }
            })
            .collect();
        operations.shrink_to_fit();
        CapabilityReport {
            platform: PlatformKind::LinuxWaylandGnome,
            session_type: "wayland".to_string(),
            desktop: desktop.to_string(),
            backend: format!("gnome-wayland-bridge/{ver}"),
            summary: format!(
                "Ubuntu GNOME Wayland window management is active via the optional Keyriven Window Bridge extension (v{ver})."
            ),
            setup_guidance:
                "Global shortcuts use conflict-checked GNOME custom keybindings; existing workspace and panel shortcuts are preserved."
                    .to_string(),
            operations,
        }
    } else {
        let operations = ALL_OPERATIONS
            .iter()
            .map(|name| {
                if *name == "global_shortcuts" {
                    op(
                        name,
                        OperationStatus::Supported,
                        "Conflict-checked GNOME custom keybindings can be registered, but window actions require the optional GNOME Shell extension.",
                        ext_guidance,
                    )
                } else {
                    op(
                        name,
                        OperationStatus::ExtensionRequired,
                        "Wayland blocks direct window inspection/control; the optional Keyriven Window Bridge GNOME Shell extension is not active.",
                        ext_guidance,
                    )
                }
            })
            .collect();
        CapabilityReport {
            platform: PlatformKind::LinuxWaylandGnome,
            session_type: "wayland".to_string(),
            desktop: desktop.to_string(),
            backend: "gnome-wayland-bridge (not active)".to_string(),
            summary:
                "GNOME Wayland requires the optional Keyriven Window Bridge extension to list, focus, snap, or move windows."
                    .to_string(),
            setup_guidance: ext_guidance.to_string(),
            operations,
        }
    }
}

pub fn linux_wayland_generic(desktop: &str) -> CapabilityReport {
    let display_name = if desktop.trim().is_empty() {
        "Wayland"
    } else {
        desktop.trim()
    };
    let guidance = format!(
        "This Wayland desktop ({display_name}) does not expose a Keyriven window-control adapter yet. Standard Wayland isolates clients from enumerating, focusing, or moving other apps' windows. Ubuntu GNOME Wayland (with the optional bridge extension) and Linux X11 are supported."
    );
    CapabilityReport {
        platform: PlatformKind::LinuxWaylandGeneric,
        session_type: "wayland".to_string(),
        desktop: display_name.to_string(),
        backend: "wayland-unsupported".to_string(),
        summary: format!("Window management is disabled on {display_name} (Wayland)."),
        setup_guidance: guidance.clone(),
        operations: ALL_OPERATIONS
            .iter()
            .map(|name| {
                op(
                    name,
                    OperationStatus::Unsupported,
                    "No desktop-specific Wayland adapter is available for this compositor.",
                    &guidance,
                )
            })
            .collect(),
    }
}

pub fn desktop_is_gnome(desktop: &str) -> bool {
    desktop.split(':').any(|part| {
        let p = part.trim().to_ascii_lowercase();
        matches!(
            p.as_str(),
            "gnome" | "ubuntu" | "gnome-classic" | "gnome-wayland"
        )
    })
}

/// Detect Linux session kind purely from environment values.
pub fn detect_linux_platform(
    session_type: &str,
    wayland_display: &str,
    x11_display: &str,
    desktop: &str,
) -> PlatformKind {
    let is_wayland =
        session_type.eq_ignore_ascii_case("wayland") || !wayland_display.trim().is_empty();
    if is_wayland {
        if desktop_is_gnome(desktop) {
            PlatformKind::LinuxWaylandGnome
        } else {
            PlatformKind::LinuxWaylandGeneric
        }
    } else if !x11_display.trim().is_empty() || session_type.eq_ignore_ascii_case("x11") {
        PlatformKind::LinuxX11
    } else {
        PlatformKind::LinuxWaylandGeneric
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_reports_are_honest_per_platform() {
        let mac_denied = macos(false);
        assert_eq!(
            mac_denied.operation("move_resize").unwrap().status,
            OperationStatus::PermissionRequired
        );
        assert_eq!(
            mac_denied.operation("global_shortcuts").unwrap().status,
            OperationStatus::Supported
        );

        let mac_ok = macos(true);
        assert!(mac_ok
            .operations
            .iter()
            .all(|o| o.status == OperationStatus::Supported));

        let win = windows();
        assert!(win.is_supported("next_monitor"));

        let gnome_off = linux_wayland_gnome("ubuntu:GNOME", false, None);
        assert_eq!(
            gnome_off.operation("enumerate").unwrap().status,
            OperationStatus::ExtensionRequired
        );
        assert!(!gnome_off.is_supported("focus"));

        let gnome_on = linux_wayland_gnome("ubuntu:GNOME", true, Some("0.1.0"));
        assert!(gnome_on.is_supported("focus"));
        assert!(gnome_on.is_supported("move_resize"));

        let generic = linux_wayland_generic("Hyprland");
        assert!(!generic.is_supported("enumerate"));
        assert_eq!(
            generic.operation("enumerate").unwrap().status,
            OperationStatus::Unsupported
        );

        let x11_no_ewmh = linux_x11(true, false);
        assert!(!x11_no_ewmh.is_supported("enumerate"));
    }

    #[test]
    fn detect_linux_platform_handles_sessions() {
        assert_eq!(
            detect_linux_platform("wayland", "wayland-0", ":0", "ubuntu:GNOME"),
            PlatformKind::LinuxWaylandGnome
        );
        assert_eq!(
            detect_linux_platform("wayland", "wayland-0", "", "KDE"),
            PlatformKind::LinuxWaylandGeneric
        );
        assert_eq!(
            detect_linux_platform("x11", "", ":0", "ubuntu:GNOME"),
            PlatformKind::LinuxX11
        );
    }
}
