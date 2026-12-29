//! Core platform-neutral data types for optional window management.
//!
//! Coordinates live in the adapter's unified desktop space (typically logical
//! points on macOS/GNOME Wayland or physical virtual-screen pixels on Win32/X11)
//! with full support for negative monitor origins and per-monitor scale
//! factors. Window titles are kept strictly in memory and are never persisted.

use serde::{Deserialize, Serialize};

/// Rectangle in unified desktop coordinates (may have negative `x` or `y`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn is_valid(self) -> bool {
        self.width > 0 && self.height > 0
    }

    pub fn right(self) -> i64 {
        i64::from(self.x) + i64::from(self.width.max(0))
    }

    pub fn bottom(self) -> i64 {
        i64::from(self.y) + i64::from(self.height.max(0))
    }

    pub fn center_x(self) -> i64 {
        i64::from(self.x) + i64::from(self.width.max(0)) / 2
    }

    pub fn center_y(self) -> i64 {
        i64::from(self.y) + i64::from(self.height.max(0)) / 2
    }

    pub fn contains_point(self, px: i64, py: i64) -> bool {
        self.is_valid()
            && px >= i64::from(self.x)
            && px < self.right()
            && py >= i64::from(self.y)
            && py < self.bottom()
    }

    pub fn overlap_area(self, other: Rect) -> i64 {
        if !self.is_valid() || !other.is_valid() {
            return 0;
        }
        let left = i64::from(self.x).max(i64::from(other.x));
        let top = i64::from(self.y).max(i64::from(other.y));
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= left || bottom <= top {
            return 0;
        }
        (right - left).saturating_mul(bottom - top)
    }

    pub fn effective_work_area(frame: Rect, work_area: Rect) -> Rect {
        if work_area.is_valid() {
            work_area
        } else {
            frame
        }
    }
}

fn default_scale() -> f64 {
    1.0
}

fn default_true() -> bool {
    true
}

/// Monitor metadata reported by a native adapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub frame: Rect,
    #[serde(default)]
    pub work_area: Rect,
    #[serde(default = "default_scale")]
    pub scale_factor: f64,
    #[serde(default)]
    pub primary: bool,
}

impl MonitorInfo {
    pub fn usable_area(&self) -> Rect {
        Rect::effective_work_area(self.frame, self.work_area)
    }

    pub fn normalized_scale(&self) -> f64 {
        if self.scale_factor.is_finite() && self.scale_factor > 0.05 && self.scale_factor <= 16.0 {
            self.scale_factor
        } else {
            1.0
        }
    }
}

/// One live top-level window reported by a native adapter.
///
/// Titles stay in transient memory only; never persist them to disk or logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub id: String,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub frame: Rect,
    #[serde(default)]
    pub monitor_id: String,
    #[serde(default)]
    pub minimized: bool,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default = "default_true")]
    pub normal: bool,
    #[serde(default = "default_true")]
    pub resizable: bool,
    #[serde(default = "default_true")]
    pub closable: bool,
    #[serde(default = "default_true")]
    pub minimizable: bool,
    #[serde(default)]
    pub is_self: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_ids: Vec<String>,
    #[serde(default)]
    pub on_all_workspaces: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub fullscreen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

impl WindowInfo {
    /// Returns true if this window may be shown, switched to, or acted upon.
    /// Excludes non-normal windows, empty IDs, and Keyriven's own windows.
    pub fn is_eligible_target(&self, self_pid: Option<u32>, self_window_ids: &[String]) -> bool {
        if self.id.trim().is_empty() || !self.normal || self.is_self {
            return false;
        }
        if let (Some(own_pid), Some(win_pid)) = (self_pid, self.pid) {
            if own_pid != 0 && own_pid == win_pid {
                return false;
            }
        }
        !self_window_ids.iter().any(|own| own == &self.id)
    }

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

/// Ephemeral desktop state sent from a native adapter.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowSnapshot {
    #[serde(default)]
    pub windows: Vec<WindowInfo>,
    #[serde(default)]
    pub monitors: Vec<MonitorInfo>,
    #[serde(default)]
    pub active_window_id: Option<String>,
    #[serde(default)]
    pub self_pid: Option<u32>,
    #[serde(default)]
    pub self_window_ids: Vec<String>,
    /// True when `MonitorInfo` and `WindowInfo` coordinates are in physical
    /// virtual-screen pixels and monitors may have mixed DPI scales (so moving
    /// across monitors converts via logical sizes using each monitor's scale).
    #[serde(default)]
    pub physical_coordinates: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_workspace_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_monitor_id: Option<String>,
}

impl WindowSnapshot {
    pub fn eligible_windows(&self) -> Vec<&WindowInfo> {
        self.windows
            .iter()
            .filter(|w| w.is_eligible_target(self.self_pid, &self.self_window_ids))
            .collect()
    }

    pub fn find_target(&self, window_id: &str) -> Result<&WindowInfo, String> {
        let id = window_id.trim();
        if id.is_empty() {
            return Err("No target window was specified.".to_string());
        }
        let Some(window) = self.windows.iter().find(|w| w.id == id) else {
            return Err("That window is no longer open.".to_string());
        };
        if !window.is_eligible_target(self.self_pid, &self.self_window_ids) {
            return Err("Keyriven will not target its own or non-normal windows.".to_string());
        }
        Ok(window)
    }

    pub fn effective_active_id(&self) -> Option<&str> {
        if let Some(id) = self.active_window_id.as_deref() {
            if self.find_target(id).is_ok() {
                return Some(id);
            }
        }
        self.eligible_windows()
            .into_iter()
            .find(|w| w.active)
            .map(|w| w.id.as_str())
    }
}

/// Geometry and placement actions supported by the shared planner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapAction {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    TopLeftQuarter,
    TopRightQuarter,
    BottomLeftQuarter,
    BottomRightQuarter,
    Maximize,
    Center,
    Restore,
    NextMonitor,
}

impl SnapAction {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "left_half" | "snap_left" | "left" => Some(Self::LeftHalf),
            "right_half" | "snap_right" | "right" => Some(Self::RightHalf),
            "top_half" | "snap_top" | "top" => Some(Self::TopHalf),
            "bottom_half" | "snap_bottom" | "bottom" => Some(Self::BottomHalf),
            "top_left_quarter" | "snap_top_left" | "top_left" => Some(Self::TopLeftQuarter),
            "top_right_quarter" | "snap_top_right" | "top_right" => Some(Self::TopRightQuarter),
            "bottom_left_quarter" | "snap_bottom_left" | "bottom_left" => {
                Some(Self::BottomLeftQuarter)
            }
            "bottom_right_quarter" | "snap_bottom_right" | "bottom_right" => {
                Some(Self::BottomRightQuarter)
            }
            "maximize" => Some(Self::Maximize),
            "center" => Some(Self::Center),
            "restore" => Some(Self::Restore),
            "next_monitor" => Some(Self::NextMonitor),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::LeftHalf => "snap_left",
            Self::RightHalf => "snap_right",
            Self::TopHalf => "snap_top",
            Self::BottomHalf => "snap_bottom",
            Self::TopLeftQuarter => "snap_top_left",
            Self::TopRightQuarter => "snap_top_right",
            Self::BottomLeftQuarter => "snap_bottom_left",
            Self::BottomRightQuarter => "snap_bottom_right",
            Self::Maximize => "maximize",
            Self::Center => "center",
            Self::Restore => "restore",
            Self::NextMonitor => "next_monitor",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LeftHalf => "Snap left half",
            Self::RightHalf => "Snap right half",
            Self::TopHalf => "Snap top half",
            Self::BottomHalf => "Snap bottom half",
            Self::TopLeftQuarter => "Snap top-left quarter",
            Self::TopRightQuarter => "Snap top-right quarter",
            Self::BottomLeftQuarter => "Snap bottom-left quarter",
            Self::BottomRightQuarter => "Snap bottom-right quarter",
            Self::Maximize => "Maximize",
            Self::Center => "Center",
            Self::Restore => "Restore",
            Self::NextMonitor => "Move to next monitor",
        }
    }

    pub fn modifies_geometry(self) -> bool {
        true
    }
}

/// High-level action requested on one specific window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowAction {
    Focus,
    Minimize,
    Close,
    Snap(SnapAction),
}

impl WindowAction {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "focus" | "focus_window" => Some(Self::Focus),
            "minimize" | "minimize_window" => Some(Self::Minimize),
            "close" | "close_window" => Some(Self::Close),
            other => SnapAction::parse(other).map(Self::Snap),
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Focus => "focus_window",
            Self::Minimize => "minimize_window",
            Self::Close => "close_window",
            Self::Snap(s) => s.id(),
        }
    }

    pub fn capability_key(self) -> &'static str {
        match self {
            Self::Focus => "focus",
            Self::Minimize => "minimize",
            Self::Close => "close",
            Self::Snap(SnapAction::Maximize) => "maximize",
            Self::Snap(SnapAction::Restore) => "restore",
            Self::Snap(SnapAction::NextMonitor) => "next_monitor",
            Self::Snap(_) => "move_resize",
        }
    }
}

/// Concrete command computed by the shared core for a native adapter to execute.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WindowCommandPlan {
    Focus {
        #[serde(rename = "windowId")]
        window_id: String,
    },
    Minimize {
        #[serde(rename = "windowId")]
        window_id: String,
    },
    Close {
        #[serde(rename = "windowId")]
        window_id: String,
    },
    MoveResize {
        #[serde(rename = "windowId")]
        window_id: String,
        #[serde(rename = "targetFrame")]
        target_frame: Rect,
        #[serde(rename = "targetMonitorId")]
        target_monitor_id: String,
        #[serde(rename = "targetScale")]
        target_scale: f64,
        unmaximize: bool,
        unminimize: bool,
    },
    Maximize {
        #[serde(rename = "windowId")]
        window_id: String,
        #[serde(rename = "targetMonitorId")]
        target_monitor_id: String,
        unminimize: bool,
    },
    Restore {
        #[serde(rename = "windowId")]
        window_id: String,
        #[serde(rename = "targetFrame")]
        target_frame: Rect,
        #[serde(rename = "targetMonitorId")]
        target_monitor_id: String,
        #[serde(rename = "targetScale")]
        target_scale: f64,
        unmaximize: bool,
        unminimize: bool,
    },
}

impl WindowCommandPlan {
    pub fn window_id(&self) -> &str {
        match self {
            Self::Focus { window_id }
            | Self::Minimize { window_id }
            | Self::Close { window_id }
            | Self::MoveResize { window_id, .. }
            | Self::Maximize { window_id, .. }
            | Self::Restore { window_id, .. } => window_id,
        }
    }
}
