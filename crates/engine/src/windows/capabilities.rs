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
    "thumbnails",
    "icons",
    "workspaces",
    "overlay_hud",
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
    macos_with_screen_recording(accessibility_granted, false)
}

pub fn macos_with_screen_recording(
    accessibility_granted: bool,
    screen_recording_granted: bool,
) -> CapabilityReport {
    macos_with_options(accessibility_granted, screen_recording_granted, true)
}

pub fn macos_with_options(
    accessibility_granted: bool,
    screen_recording_granted: bool,
    screen_capture_api_available: bool,
) -> CapabilityReport {
    let screen_guidance = "Open System Settings → Privacy & Security → Screen Recording, enable Keyriven, and restart to show live per-window preview thumbnails. Without it, the switcher falls back to crisp app icons.";
    let thumbnail_cap = if !screen_capture_api_available {
        op(
            "thumbnails",
            OperationStatus::Unsupported,
            "Requires macOS 14+ (ScreenCaptureKit per-window thumbnails are unavailable on macOS 12–13).",
            "Upgrade to macOS 14 or newer for live per-window preview thumbnails; icons-only fallback is active.",
        )
    } else if screen_recording_granted {
        op(
            "thumbnails",
            OperationStatus::Supported,
            "Per-window thumbnails use ScreenCaptureKit (macOS 14+) with memory-only caching.",
            "",
        )
    } else if accessibility_granted {
        op(
            "thumbnails",
            OperationStatus::PermissionRequired,
            "Screen Recording permission is optional; icons-only fallback is active.",
            screen_guidance,
        )
    } else {
        op(
            "thumbnails",
            OperationStatus::PermissionRequired,
            "Screen Recording permission is required for per-window thumbnails.",
            screen_guidance,
        )
    };
    if accessibility_granted {
        CapabilityReport {
            platform: PlatformKind::MacOs,
            session_type: "native".to_string(),
            desktop: "macOS".to_string(),
            backend: "macos-accessibility".to_string(),
            summary: "Window management is available via macOS Accessibility.".to_string(),
            setup_guidance:
                "Shortcuts are opt-in (default Option+Tab). Cmd+Tab and Cmd+Space are never claimed."
                    .to_string(),
            operations: ALL_OPERATIONS
                .iter()
                .map(|name| match *name {
                    "thumbnails" => thumbnail_cap.clone(),
                    "icons" => op(
                        name,
                        OperationStatus::Supported,
                        "Application icons are resolved via NSRunningApplication / NSWorkspace.",
                        "",
                    ),
                    "workspaces" => op(
                        name,
                        OperationStatus::Unsupported,
                        "Public macOS APIs do not reliably enumerate all Spaces across displays.",
                        "All windows exposed by Accessibility are shown across connected screens.",
                    ),
                    "overlay_hud" => op(
                        name,
                        OperationStatus::Supported,
                        "Floating nonactivating AppKit NSPanel switcher HUD.",
                        "",
                    ),
                    _ => op(
                        name,
                        OperationStatus::Supported,
                        "Supported via Accessibility and Carbon hotkeys.",
                        "",
                    ),
                })
                .collect(),
        }
    } else {
        let guidance = if !screen_capture_api_available || screen_recording_granted {
            "Open System Settings → Privacy & Security → Accessibility, enable Keyriven, then retry.".to_string()
        } else {
            "Open System Settings → Privacy & Security → Accessibility, enable Keyriven, then retry. Screen Recording is optional for live per-window preview thumbnails.".to_string()
        };
        CapabilityReport {
            platform: PlatformKind::MacOs,
            session_type: "native".to_string(),
            desktop: "macOS".to_string(),
            backend: "macos-accessibility".to_string(),
            summary: "Accessibility permission is required to inspect or move other apps' windows."
                .to_string(),
            setup_guidance: guidance.clone(),
            operations: ALL_OPERATIONS
                .iter()
                .map(|name| match *name {
                    "global_shortcuts" => op(
                        name,
                        OperationStatus::Supported,
                        "Carbon RegisterEventHotKey works without Accessibility.",
                        "",
                    ),
                    "icons" | "overlay_hud" => op(
                        name,
                        OperationStatus::Supported,
                        "Available natively via AppKit.",
                        "",
                    ),
                    "workspaces" => op(
                        name,
                        OperationStatus::Unsupported,
                        "Public macOS APIs do not reliably enumerate all Spaces across displays.",
                        "",
                    ),
                    "thumbnails" => thumbnail_cap.clone(),
                    _ => op(
                        name,
                        OperationStatus::PermissionRequired,
                        "macOS Accessibility permission is not granted.",
                        &guidance,
                    ),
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
            .filter(|name| !matches!(**name, "thumbnails" | "icons" | "workspaces" | "overlay_hud"))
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
            .map(|name| match *name {
                "thumbnails" | "icons" | "overlay_hud" => op(
                    name,
                    OperationStatus::Unsupported,
                    "Native live-preview overlay switcher features are not yet wired for the X11 GTK switcher.",
                    "Standard X11 EWMH window management, MRU switching, and workspace metadata are supported.",
                ),
                _ => op(
                    name,
                    OperationStatus::Supported,
                    "Supported via X11 EWMH/RandR.",
                    "",
                ),
            })
            .collect(),
    }
}

pub fn linux_wayland_gnome(
    desktop: &str,
    extension_available: bool,
    extension_version: Option<&str>,
) -> CapabilityReport {
    linux_wayland_gnome_with_features(desktop, extension_available, extension_version, false, false, false, false)
}

#[allow(clippy::too_many_arguments)]
pub fn linux_wayland_gnome_with_features(
    desktop: &str,
    extension_available: bool,
    extension_version: Option<&str>,
    thumbnails: bool,
    icons: bool,
    workspaces: bool,
    overlay_hud: bool,
) -> CapabilityReport {
    let ext_guidance = "Install and enable the optional Keyriven Window Bridge GNOME Shell extension (see docs/window-management.md), then log out and back in. Keyriven never uses unsafe Shell.Eval mode.";
    if extension_available {
        let ver = extension_version.unwrap_or("unknown");
        let v2_guidance = "Upgrade the Keyriven Window Bridge GNOME Shell extension to v2 to enable this feature.";
        let mut operations: Vec<OperationCapability> = ALL_OPERATIONS
            .iter()
            .map(|name| match *name {
                "mru_switcher" => op(
                    name,
                    OperationStatus::Supported,
                    "Window list/focus uses the opt-in GNOME Shell extension. On Wayland, releasing a modifier while another app holds focus may not reach GTK — press Enter to activate if needed.",
                    "Use the launcher switcher or GNOME custom keybindings.",
                ),
                "global_shortcuts" => op(
                    name,
                    OperationStatus::Supported,
                    "Global shortcuts use conflict-checked GNOME custom keybindings invoking keyriven --wm-action.",
                    "Taken GNOME chords (such as Ctrl+Alt+Tab or workspace arrows) are left untouched.",
                ),
                "thumbnails" => {
                    if thumbnails {
                        op(
                            name,
                            OperationStatus::Supported,
                            "Live Clutter.Clone window previews via GNOME Shell extension v2.",
                            "",
                        )
                    } else {
                        op(
                            name,
                            OperationStatus::ExtensionRequired,
                            "Live window previews require the GNOME Shell extension v2.",
                            v2_guidance,
                        )
                    }
                }
                "icons" => {
                    if icons {
                        op(
                            name,
                            OperationStatus::Supported,
                            "Native application icons via Shell.WindowTracker in extension v2.",
                            "",
                        )
                    } else {
                        op(
                            name,
                            OperationStatus::ExtensionRequired,
                            "Native icons require the GNOME Shell extension v2.",
                            v2_guidance,
                        )
                    }
                }
                "overlay_hud" => {
                    if overlay_hud {
                        op(
                            name,
                            OperationStatus::Supported,
                            "Native GNOME Shell St/Clutter overlay switcher HUD via extension v2.",
                            "",
                        )
                    } else {
                        op(
                            name,
                            OperationStatus::ExtensionRequired,
                            "Native overlay HUD requires the GNOME Shell extension v2.",
                            v2_guidance,
                        )
                    }
                }
                "workspaces" => {
                    if workspaces {
                        op(
                            name,
                            OperationStatus::Supported,
                            "Workspace metadata and switching via GNOME Shell extension v2.",
                            "",
                        )
                    } else {
                        op(
                            name,
                            OperationStatus::ExtensionRequired,
                            "Workspace metadata requires the GNOME Shell extension v2.",
                            v2_guidance,
                        )
                    }
                }
                _ => op(
                    name,
                    OperationStatus::Supported,
                    "Supported via the opt-in Keyriven Window Bridge GNOME Shell extension.",
                    "",
                ),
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
        assert!(mac_ok.is_supported("move_resize"));
        assert!(mac_ok.is_supported("icons"));
        assert!(mac_ok.is_supported("overlay_hud"));
        assert_eq!(
            mac_ok.operation("thumbnails").unwrap().status,
            OperationStatus::PermissionRequired
        );
        let mac_full = macos_with_screen_recording(true, true);
        assert!(mac_full.is_supported("thumbnails"));
        assert_eq!(
            mac_full.operation("workspaces").unwrap().status,
            OperationStatus::Unsupported
        );

        let mac_old = macos_with_options(true, false, false);
        assert_eq!(
            mac_old.operation("thumbnails").unwrap().status,
            OperationStatus::Unsupported
        );
        assert!(mac_old
            .operation("thumbnails")
            .unwrap()
            .reason
            .contains("macOS 14+"));

        let mac_ax_denied_sr_granted = macos_with_options(false, true, true);
        assert_eq!(
            mac_ax_denied_sr_granted
                .operation("thumbnails")
                .unwrap()
                .status,
            OperationStatus::Supported
        );
        assert!(!mac_ax_denied_sr_granted
            .setup_guidance
            .contains("Screen Recording is optional"));

        let win = windows();
        assert!(win.is_supported("next_monitor"));
        assert!(win
            .operations
            .iter()
            .all(|o| o.status == OperationStatus::Supported));
        assert!(win.operation("thumbnails").is_none());

        let gnome_off = linux_wayland_gnome("ubuntu:GNOME", false, None);
        assert_eq!(
            gnome_off.operation("enumerate").unwrap().status,
            OperationStatus::ExtensionRequired
        );
        assert!(!gnome_off.is_supported("focus"));

        let gnome_v1 = linux_wayland_gnome("ubuntu:GNOME", true, Some("0.1.0"));
        assert!(gnome_v1.is_supported("focus"));
        assert!(gnome_v1.is_supported("move_resize"));
        assert_eq!(
            gnome_v1.operation("thumbnails").unwrap().status,
            OperationStatus::ExtensionRequired
        );
        assert_eq!(
            gnome_v1.operation("icons").unwrap().status,
            OperationStatus::ExtensionRequired
        );
        assert_eq!(
            gnome_v1.operation("overlay_hud").unwrap().status,
            OperationStatus::ExtensionRequired
        );

        let gnome_v2 = linux_wayland_gnome_with_features(
            "ubuntu:GNOME",
            true,
            Some("0.2.0"),
            true,
            true,
            true,
            true,
        );
        assert!(gnome_v2.is_supported("thumbnails"));
        assert!(gnome_v2.is_supported("icons"));
        assert!(gnome_v2.is_supported("overlay_hud"));
        assert!(gnome_v2.is_supported("workspaces"));

        let x11_ok = linux_x11(true, true);
        assert!(x11_ok.is_supported("workspaces"));
        assert_eq!(
            x11_ok.operation("thumbnails").unwrap().status,
            OperationStatus::Unsupported
        );
        assert_eq!(
            x11_ok.operation("icons").unwrap().status,
            OperationStatus::Unsupported
        );
        assert_eq!(
            x11_ok.operation("overlay_hud").unwrap().status,
            OperationStatus::Unsupported
        );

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
