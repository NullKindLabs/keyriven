//! Editable, opt-in, persisted per-action window-management shortcuts with
//! OS-reservation guards and conflict planning.
//!
//! Registration is disabled by default (`enabled: false`). Keyriven never
//! steals OS shortcuts or overwrites existing bindings.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub const WM_SETTINGS_VERSION: u32 = 1;
pub const WM_SETTINGS_FILENAME: &str = "window-management.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlatformKind {
    #[serde(rename = "macos")]
    MacOs,
    Windows,
    LinuxX11,
    LinuxWaylandGnome,
    LinuxWaylandGeneric,
}

impl PlatformKind {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "macos" | "darwin" | "mac" => Self::MacOs,
            "windows" | "win32" | "win" => Self::Windows,
            "linux_x11" | "x11" => Self::LinuxX11,
            "linux_wayland_gnome" | "wayland_gnome" | "gnome_wayland" => Self::LinuxWaylandGnome,
            _ => Self::LinuxWaylandGeneric,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::MacOs => "macos",
            Self::Windows => "windows",
            Self::LinuxX11 => "linux_x11",
            Self::LinuxWaylandGnome => "linux_wayland_gnome",
            Self::LinuxWaylandGeneric => "linux_wayland_generic",
        }
    }
}

/// Every configurable window-management shortcut action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowShortcutAction {
    SwitcherNext,
    SwitcherPrev,
    SnapLeft,
    SnapRight,
    SnapTop,
    SnapBottom,
    SnapTopLeft,
    SnapTopRight,
    SnapBottomLeft,
    SnapBottomRight,
    Maximize,
    Center,
    Restore,
    NextMonitor,
}

impl WindowShortcutAction {
    pub const ALL: &'static [Self] = &[
        Self::SwitcherNext,
        Self::SwitcherPrev,
        Self::SnapLeft,
        Self::SnapRight,
        Self::SnapTop,
        Self::SnapBottom,
        Self::SnapTopLeft,
        Self::SnapTopRight,
        Self::SnapBottomLeft,
        Self::SnapBottomRight,
        Self::Maximize,
        Self::Center,
        Self::Restore,
        Self::NextMonitor,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::SwitcherNext => "switcher_next",
            Self::SwitcherPrev => "switcher_prev",
            Self::SnapLeft => "snap_left",
            Self::SnapRight => "snap_right",
            Self::SnapTop => "snap_top",
            Self::SnapBottom => "snap_bottom",
            Self::SnapTopLeft => "snap_top_left",
            Self::SnapTopRight => "snap_top_right",
            Self::SnapBottomLeft => "snap_bottom_left",
            Self::SnapBottomRight => "snap_bottom_right",
            Self::Maximize => "maximize",
            Self::Center => "center",
            Self::Restore => "restore",
            Self::NextMonitor => "next_monitor",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::SwitcherNext => "Switch window (next)",
            Self::SwitcherPrev => "Switch window (previous)",
            Self::SnapLeft => "Snap left half",
            Self::SnapRight => "Snap right half",
            Self::SnapTop => "Snap top half",
            Self::SnapBottom => "Snap bottom half",
            Self::SnapTopLeft => "Snap top-left quarter",
            Self::SnapTopRight => "Snap top-right quarter",
            Self::SnapBottomLeft => "Snap bottom-left quarter",
            Self::SnapBottomRight => "Snap bottom-right quarter",
            Self::Maximize => "Maximize window",
            Self::Center => "Center window",
            Self::Restore => "Restore window",
            Self::NextMonitor => "Move to next monitor",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let lower = raw.trim().to_ascii_lowercase();
        Self::ALL.iter().copied().find(|a| a.id() == lower)
    }

    pub fn default_chord(self, platform: PlatformKind) -> Option<&'static str> {
        match (platform, self) {
            (PlatformKind::MacOs, Self::SwitcherNext) => Some("option+tab"),
            (PlatformKind::MacOs, Self::SwitcherPrev) => Some("option+shift+tab"),
            (_, Self::SwitcherNext) => Some("ctrl+alt+tab"),
            (_, Self::SwitcherPrev) => Some("ctrl+alt+shift+tab"),
            (_, Self::SnapLeft) => Some("ctrl+alt+left"),
            (_, Self::SnapRight) => Some("ctrl+alt+right"),
            (_, Self::Maximize) => Some("ctrl+alt+up"),
            (_, Self::Restore) => Some("ctrl+alt+down"),
            _ => None,
        }
    }
}

/// Normalized cross-platform shortcut chord (at least one modifier + key).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ShortcutChord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool, // Command on macOS, Super/Win on Windows/Linux
    pub key: String,
}

impl ShortcutChord {
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let mut chord = Self {
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
            key: String::new(),
        };
        let key_token = if raw.contains('<') && raw.contains('>') {
            let mut rest = raw;
            while let Some(stripped) = rest.strip_prefix('<') {
                let end = stripped.find('>')?;
                if !chord.apply_modifier(&stripped[..end]) {
                    return None;
                }
                rest = &stripped[end + 1..];
            }
            if rest.is_empty() || rest.contains('<') || rest.contains('>') {
                return None;
            }
            rest
        } else if raw.contains('+') {
            let parts: Vec<&str> = raw.split('+').collect();
            let (mods, tail) = parts.split_at(parts.len() - 1);
            for m in mods {
                if !chord.apply_modifier(m) {
                    return None;
                }
            }
            tail.first().copied().unwrap_or("")
        } else {
            return None;
        };

        if !chord.ctrl && !chord.alt && !chord.shift && !chord.meta {
            return None;
        }
        let key = normalize_key_token(key_token)?;
        chord.key = key;
        Some(chord)
    }

    fn apply_modifier(&mut self, token: &str) -> bool {
        match token.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "ctl" | "primary" => self.ctrl = true,
            "alt" | "opt" | "option" | "mod1" => self.alt = true,
            "shift" => self.shift = true,
            "cmd" | "command" | "super" | "win" | "meta" | "mod4" => self.meta = true,
            _ => return false,
        }
        true
    }

    pub fn to_canonical(&self) -> String {
        let mut parts = Vec::with_capacity(5);
        if self.ctrl {
            parts.push("ctrl");
        }
        if self.alt {
            parts.push("alt");
        }
        if self.shift {
            parts.push("shift");
        }
        if self.meta {
            parts.push("meta");
        }
        parts.push(&self.key);
        parts.join("+")
    }

    pub fn to_display(&self, platform: PlatformKind) -> String {
        if platform == PlatformKind::MacOs {
            let mut out = String::new();
            if self.ctrl {
                out.push('⌃');
            }
            if self.alt {
                out.push('⌥');
            }
            if self.shift {
                out.push('⇧');
            }
            if self.meta {
                out.push('⌘');
            }
            out.push_str(display_key_mac(&self.key));
            return out;
        }
        let mut parts = Vec::with_capacity(5);
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.meta {
            parts.push(if platform == PlatformKind::Windows {
                "Win".to_string()
            } else {
                "Super".to_string()
            });
        }
        parts.push(display_key_generic(&self.key));
        parts.join("+")
    }

    pub fn to_gsettings(&self) -> String {
        let mut out = String::new();
        if self.ctrl {
            out.push_str("<Control>");
        }
        if self.alt {
            out.push_str("<Alt>");
        }
        if self.shift {
            out.push_str("<Shift>");
        }
        if self.meta {
            out.push_str("<Super>");
        }
        out.push_str(gsettings_key_name(&self.key));
        out
    }
}

fn normalize_key_token(raw: &str) -> Option<String> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let normalized = match lower.as_str() {
        "left" | "leftarrow" => "left",
        "right" | "rightarrow" => "right",
        "up" | "uparrow" => "up",
        "down" | "downarrow" => "down",
        "tab" | "iso_left_tab" => "tab",
        "space" => "space",
        "return" | "enter" => "return",
        "escape" | "esc" => "escape",
        "home" => "home",
        "end" => "end",
        "pageup" | "page_up" | "prior" => "pageup",
        "pagedown" | "page_down" | "next" => "pagedown",
        "delete" | "del" => "delete",
        "backspace" => "backspace",
        "leftbracket" | "bracketleft" | "[" => "leftbracket",
        "rightbracket" | "bracketright" | "]" => "rightbracket",
        "grave" | "backtick" | "`" => "grave",
        "minus" | "-" => "minus",
        "equal" | "=" => "equal",
        "comma" | "," => "comma",
        "period" | "." => "period",
        "slash" | "/" => "slash",
        "backslash" | "\\" => "backslash",
        "semicolon" | ";" => "semicolon",
        "quote" | "'" => "quote",
        other => {
            let valid_single = other.len() == 1 && other.bytes().all(|b| b.is_ascii_alphanumeric());
            let valid_fn = other.starts_with('f')
                && other.len() >= 2
                && other.len() <= 3
                && other[1..]
                    .parse::<u8>()
                    .is_ok_and(|n| (1..=12).contains(&n));
            if valid_single || valid_fn {
                return Some(other.to_string());
            }
            return None;
        }
    };
    Some(normalized.to_string())
}

fn display_key_mac(key: &str) -> &str {
    match key {
        "left" => "←",
        "right" => "→",
        "up" => "↑",
        "down" => "↓",
        "tab" => "⇥",
        "space" => "Space",
        "return" => "↩",
        "escape" => "⎋",
        "leftbracket" => "[",
        "rightbracket" => "]",
        "grave" => "`",
        "minus" => "-",
        "equal" => "=",
        "comma" => ",",
        "period" => ".",
        "slash" => "/",
        "backslash" => "\\",
        "semicolon" => ";",
        "quote" => "'",
        other => other,
    }
}

fn display_key_generic(key: &str) -> String {
    match key {
        "left" => "Left".to_string(),
        "right" => "Right".to_string(),
        "up" => "Up".to_string(),
        "down" => "Down".to_string(),
        "tab" => "Tab".to_string(),
        "space" => "Space".to_string(),
        "return" => "Enter".to_string(),
        "escape" => "Esc".to_string(),
        "pageup" => "PageUp".to_string(),
        "pagedown" => "PageDown".to_string(),
        "leftbracket" => "[".to_string(),
        "rightbracket" => "]".to_string(),
        "grave" => "`".to_string(),
        "minus" => "-".to_string(),
        "equal" => "=".to_string(),
        "comma" => ",".to_string(),
        "period" => ".".to_string(),
        "slash" => "/".to_string(),
        "backslash" => "\\".to_string(),
        "semicolon" => ";".to_string(),
        "quote" => "'".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

fn gsettings_key_name(key: &str) -> &str {
    match key {
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        "tab" => "Tab",
        "space" => "space",
        "return" => "Return",
        "escape" => "Escape",
        "home" => "Home",
        "end" => "End",
        "pageup" => "Page_Up",
        "pagedown" => "Page_Down",
        "delete" => "Delete",
        "backspace" => "BackSpace",
        "leftbracket" => "bracketleft",
        "rightbracket" => "bracketright",
        "grave" => "grave",
        "minus" => "minus",
        "equal" => "equal",
        "comma" => "comma",
        "period" => "period",
        "slash" => "slash",
        "backslash" => "backslash",
        "semicolon" => "semicolon",
        "quote" => "apostrophe",
        other => other,
    }
}

/// Conservative OS-reserved chord guard. Keyriven never registers these.
pub fn os_reserved_reason(platform: PlatformKind, chord: &ShortcutChord) -> Option<&'static str> {
    os_reserved_reason_for(platform, chord, false)
}

/// OS-reserved chord guard honoring explicit Linux `opt_in_alt_tab_linux`.
/// `cmd+tab` on macOS and `alt+tab` on Windows are ALWAYS reserved.
pub fn os_reserved_reason_for(
    platform: PlatformKind,
    chord: &ShortcutChord,
    opt_in_alt_tab_linux: bool,
) -> Option<&'static str> {
    match platform {
        PlatformKind::MacOs => {
            if chord.meta && !chord.ctrl && !chord.alt && chord.key == "tab" {
                return Some("Reserved by macOS app switcher (Cmd+Tab).");
            }
            if chord.meta && !chord.ctrl && !chord.alt && !chord.shift && chord.key == "space" {
                return Some("Reserved by macOS Spotlight (Cmd+Space).");
            }
            if chord.meta
                && !chord.ctrl
                && !chord.alt
                && !chord.shift
                && matches!(chord.key.as_str(), "q" | "h" | "w")
            {
                return Some("Reserved by macOS application/window shortcut.");
            }
            if chord.ctrl
                && !chord.meta
                && !chord.alt
                && !chord.shift
                && matches!(chord.key.as_str(), "left" | "right" | "up" | "down")
            {
                return Some("Typically reserved by macOS Mission Control / Spaces.");
            }
        }
        PlatformKind::Windows => {
            if chord.meta {
                return Some("Reserved by Windows shell (Win key shortcut).");
            }
            if chord.alt && !chord.ctrl && chord.key == "tab" {
                return Some("Reserved by Windows task switcher (Alt+Tab).");
            }
            if chord.alt && !chord.ctrl && !chord.shift && chord.key == "f4" {
                return Some("Reserved by Windows close-window shortcut (Alt+F4).");
            }
            if chord.alt && !chord.ctrl && !chord.shift && chord.key == "space" {
                return Some("Reserved by Windows system window menu (Alt+Space).");
            }
            if chord.ctrl && chord.alt && !chord.shift && chord.key == "delete" {
                return Some("Reserved by Windows security screen (Ctrl+Alt+Delete).");
            }
        }
        PlatformKind::LinuxX11
        | PlatformKind::LinuxWaylandGnome
        | PlatformKind::LinuxWaylandGeneric => {
            if !opt_in_alt_tab_linux && chord.alt && !chord.ctrl && chord.key == "tab" {
                return Some("Reserved by desktop window switcher (Alt+Tab).");
            }
            if chord.meta
                && !chord.ctrl
                && !chord.alt
                && matches!(
                    chord.key.as_str(),
                    "tab" | "space" | "left" | "right" | "up" | "down" | "l"
                )
            {
                return Some("Reserved by desktop shell shortcut (Super).");
            }
            if chord.alt
                && !chord.ctrl
                && !chord.shift
                && matches!(chord.key.as_str(), "f4" | "f10" | "space")
            {
                return Some("Reserved by desktop window-menu shortcut.");
            }
            if chord.ctrl && chord.alt && !chord.shift && chord.key == "delete" {
                return Some("Reserved by desktop session shortcut (Ctrl+Alt+Delete).");
            }
        }
    }
    None
}

/// Default per-action shortcut map for `platform`.
pub fn default_shortcut_map(platform: PlatformKind) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for action in WindowShortcutAction::ALL {
        let value = action
            .default_chord(platform)
            .map(str::to_string)
            .unwrap_or_default();
        map.insert(action.id().to_string(), value);
    }
    map
}

fn default_switcher_layout() -> String {
    "grid".to_string()
}

fn default_show_delay_ms() -> u32 {
    80
}

fn default_max_preview_cache_mb() -> u32 {
    64
}

/// Configuration for the AltTab-style individual-window preview switcher.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdvancedSwitcherSettings {
    /// `"grid"` | `"strip"` | `"list"`
    #[serde(default = "default_switcher_layout")]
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
    /// Case-insensitive app names or bundle/desktop IDs excluded from the switcher.
    #[serde(default)]
    pub excluded_apps: Vec<String>,
    #[serde(default = "default_max_preview_cache_mb")]
    pub max_preview_cache_mb: u32,
    /// Explicit Linux opt-in to allow `Alt+Tab` takeover (never applies to macOS/Windows).
    #[serde(default)]
    pub opt_in_alt_tab_linux: bool,
}

impl Default for AdvancedSwitcherSettings {
    fn default() -> Self {
        Self {
            layout: default_switcher_layout(),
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

impl AdvancedSwitcherSettings {
    pub fn normalized(&self) -> Self {
        let layout = match self.layout.trim().to_ascii_lowercase().as_str() {
            "strip" => "strip".to_string(),
            "list" => "list".to_string(),
            _ => "grid".to_string(),
        };
        let mut excluded_apps = Vec::new();
        for item in &self.excluded_apps {
            let trimmed = item.trim();
            if !trimmed.is_empty()
                && !excluded_apps
                    .iter()
                    .any(|e: &String| e.eq_ignore_ascii_case(trimmed))
            {
                excluded_apps.push(trimmed.to_string());
            }
        }
        Self {
            layout,
            show_previews: self.show_previews,
            show_display_badges: self.show_display_badges,
            show_delay_ms: self.show_delay_ms.clamp(0, 1000),
            include_hidden: self.include_hidden,
            include_fullscreen: self.include_fullscreen,
            excluded_apps,
            max_preview_cache_mb: self.max_preview_cache_mb.clamp(16, 512),
            opt_in_alt_tab_linux: self.opt_in_alt_tab_linux,
        }
    }

    pub fn is_app_excluded(&self, app_name: &str, app_id: Option<&str>) -> bool {
        if self.excluded_apps.is_empty() {
            return false;
        }
        let name_lower = app_name.trim().to_ascii_lowercase();
        let id_lower = app_id.map(|s| s.trim().to_ascii_lowercase());
        self.excluded_apps.iter().any(|pattern| {
            let pat = pattern.trim().to_ascii_lowercase();
            !pat.is_empty()
                && ((!name_lower.is_empty() && name_lower == pat)
                    || id_lower.as_deref().is_some_and(|id| !id.is_empty() && id == pat))
        })
    }
}

/// Persisted window-management settings (opt-in; zero window titles stored).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowSettings {
    /// Opt-in master switch. Disabled by default so Keyriven never registers
    /// extra global shortcuts or enumerates windows unexpectedly.
    #[serde(default)]
    pub enabled: bool,
    /// Per-action chord tokens (`""` means unbound).
    #[serde(default)]
    pub shortcuts: BTreeMap<String, String>,
    /// Whether minimized windows appear in the MRU switcher.
    #[serde(default = "default_true")]
    pub include_minimized_in_switcher: bool,
    /// AltTab-style individual-window preview switcher settings.
    #[serde(default)]
    pub advanced_switcher: AdvancedSwitcherSettings,
}

fn default_true() -> bool {
    true
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            shortcuts: BTreeMap::new(),
            include_minimized_in_switcher: true,
            advanced_switcher: AdvancedSwitcherSettings::default(),
        }
    }
}

impl WindowSettings {
    pub fn defaults_for(platform: PlatformKind) -> Self {
        Self {
            enabled: false,
            shortcuts: default_shortcut_map(platform),
            include_minimized_in_switcher: true,
            advanced_switcher: AdvancedSwitcherSettings::default(),
        }
    }

    pub fn filled_with_defaults(&self, platform: PlatformKind) -> Self {
        let mut shortcuts = default_shortcut_map(platform);
        for (key, value) in &self.shortcuts {
            if WindowShortcutAction::parse(key).is_some() {
                shortcuts.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
            }
        }
        Self {
            enabled: self.enabled,
            shortcuts,
            include_minimized_in_switcher: self.include_minimized_in_switcher,
            advanced_switcher: self.advanced_switcher.normalized(),
        }
    }

    pub fn validate(&self) -> Result<Self, String> {
        let mut shortcuts = BTreeMap::new();
        for (action_id, raw_chord) in &self.shortcuts {
            let Some(action) = WindowShortcutAction::parse(action_id) else {
                return Err(format!("Unknown window action '{action_id}'."));
            };
            let trimmed = raw_chord.trim();
            if trimmed.is_empty() {
                shortcuts.insert(action.id().to_string(), String::new());
                continue;
            }
            let Some(chord) = ShortcutChord::parse(trimmed) else {
                return Err(format!(
                    "Invalid shortcut '{trimmed}' for {}. Use modifiers + key (e.g. ctrl+alt+left).",
                    action.label()
                ));
            };
            shortcuts.insert(action.id().to_string(), chord.to_canonical());
        }
        Ok(Self {
            enabled: self.enabled,
            shortcuts,
            include_minimized_in_switcher: self.include_minimized_in_switcher,
            advanced_switcher: self.advanced_switcher.normalized(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OccupiedShortcut {
    pub chord: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedShortcut {
    pub action: String,
    pub label: String,
    pub binding: String,
    pub display: String,
    pub gsettings: String,
    /// `"disabled"` | `"unbound"` | `"ready"` | `"conflict"`
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_reason: Option<String>,
}

/// Evaluate every action shortcut against opt-in state, OS reservations,
/// Keyriven's own launcher hotkey, external occupied chords, and duplicates.
pub fn plan_shortcuts(
    platform: PlatformKind,
    settings: &WindowSettings,
    launcher_hotkey: Option<&str>,
    occupied: &[OccupiedShortcut],
) -> Vec<PlannedShortcut> {
    let effective = settings.filled_with_defaults(platform);
    let launcher_chord = launcher_hotkey.and_then(ShortcutChord::parse);
    let occupied_map: HashMap<ShortcutChord, &str> = occupied
        .iter()
        .filter_map(|item| ShortcutChord::parse(&item.chord).map(|c| (c, item.source.as_str())))
        .collect();
    let mut claimed: HashMap<ShortcutChord, &'static str> = HashMap::new();
    let mut out = Vec::with_capacity(WindowShortcutAction::ALL.len());

    for action in WindowShortcutAction::ALL {
        let raw = effective
            .shortcuts
            .get(action.id())
            .map(String::as_str)
            .unwrap_or("")
            .trim();
        if raw.is_empty() {
            out.push(PlannedShortcut {
                action: action.id().to_string(),
                label: action.label().to_string(),
                binding: String::new(),
                display: "Unbound".to_string(),
                gsettings: String::new(),
                status: if settings.enabled {
                    "unbound".to_string()
                } else {
                    "disabled".to_string()
                },
                conflict_reason: None,
            });
            continue;
        }
        let Some(chord) = ShortcutChord::parse(raw) else {
            out.push(PlannedShortcut {
                action: action.id().to_string(),
                label: action.label().to_string(),
                binding: raw.to_string(),
                display: raw.to_string(),
                gsettings: String::new(),
                status: "conflict".to_string(),
                conflict_reason: Some("Invalid shortcut syntax.".to_string()),
            });
            continue;
        };

        let conflict_reason = if let Some(reason) = os_reserved_reason_for(
            platform,
            &chord,
            effective.advanced_switcher.opt_in_alt_tab_linux,
        ) {
            Some(reason.to_string())
        } else if launcher_chord.as_ref() == Some(&chord) {
            Some("Conflicts with Keyriven's launcher shortcut.".to_string())
        } else if let Some(source) = occupied_map.get(&chord) {
            Some(format!("Already used by {source}."))
        } else if let Some(prev_label) = claimed.get(&chord) {
            Some(format!(
                "Duplicate shortcut (also assigned to {prev_label})."
            ))
        } else {
            claimed.insert(chord.clone(), action.label());
            None
        };

        let status = if conflict_reason.is_some() {
            "conflict".to_string()
        } else if settings.enabled {
            "ready".to_string()
        } else {
            "disabled".to_string()
        };

        out.push(PlannedShortcut {
            action: action.id().to_string(),
            label: action.label().to_string(),
            binding: chord.to_canonical(),
            display: chord.to_display(platform),
            gsettings: chord.to_gsettings(),
            status,
            conflict_reason,
        });
    }
    out
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredWindowSettings {
    version: u32,
    #[serde(flatten)]
    data: WindowSettings,
}

pub fn settings_path_for(usage_path: &Path) -> PathBuf {
    usage_path.with_file_name(WM_SETTINGS_FILENAME)
}

pub fn load_window_settings(path: Option<&Path>) -> (WindowSettings, Option<String>) {
    let Some(path) = path else {
        return (WindowSettings::default(), None);
    };
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<StoredWindowSettings>(&bytes) {
            Ok(stored) if stored.version == WM_SETTINGS_VERSION => {
                let mut valid = WindowSettings {
                    enabled: stored.data.enabled,
                    shortcuts: BTreeMap::new(),
                    include_minimized_in_switcher: stored.data.include_minimized_in_switcher,
                    advanced_switcher: stored.data.advanced_switcher.normalized(),
                };
                for (k, v) in stored.data.shortcuts {
                    if let Some(action) = WindowShortcutAction::parse(&k) {
                        let trimmed = v.trim();
                        if trimmed.is_empty() {
                            valid
                                .shortcuts
                                .insert(action.id().to_string(), String::new());
                        } else if let Some(chord) = ShortcutChord::parse(trimmed) {
                            valid
                                .shortcuts
                                .insert(action.id().to_string(), chord.to_canonical());
                        }
                    }
                }
                (valid, None)
            }
            _ => (
                WindowSettings::default(),
                Some("window-management settings were unreadable; using defaults".to_string()),
            ),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (WindowSettings::default(), None),
        Err(_) => (
            WindowSettings::default(),
            Some("window-management settings could not be read; using defaults".to_string()),
        ),
    }
}

pub fn save_window_settings(path: Option<&Path>, settings: &WindowSettings) -> Result<(), String> {
    let validated = settings.validate()?;
    let Some(path) = path else {
        return Ok(());
    };
    let Some(parent) = path.parent() else {
        return Err("window-management settings directory is unavailable".to_string());
    };
    if std::fs::create_dir_all(parent).is_err() {
        return Err("window-management settings directory could not be created".to_string());
    }
    let stored = StoredWindowSettings {
        version: WM_SETTINGS_VERSION,
        data: validated,
    };
    let bytes = serde_json::to_vec_pretty(&stored)
        .map_err(|_| "window-management settings could not be serialized".to_string())?;
    let counter = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp = parent.join(format!(
        ".wm-settings-{}-{}.tmp",
        std::process::id(),
        counter
    ));
    let write_res = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        match std::fs::rename(&temp, path) {
            Ok(()) => Ok(()),
            Err(err) => {
                #[cfg(windows)]
                {
                    if path.exists() {
                        let _ = std::fs::remove_file(path);
                        return std::fs::rename(&temp, path);
                    }
                }
                Err(err)
            }
        }
    })();
    if write_res.is_err() {
        let _ = std::fs::remove_file(&temp);
        return Err("window-management settings could not be saved".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_platform_and_are_opt_in() {
        let mac = WindowSettings::defaults_for(PlatformKind::MacOs);
        assert!(!mac.enabled);
        assert_eq!(mac.shortcuts["switcher_next"], "option+tab");
        assert_eq!(mac.shortcuts["switcher_prev"], "option+shift+tab");
        assert_eq!(mac.shortcuts["snap_left"], "ctrl+alt+left");
        assert_eq!(mac.shortcuts["snap_right"], "ctrl+alt+right");
        assert_eq!(mac.shortcuts["maximize"], "ctrl+alt+up");
        assert_eq!(mac.shortcuts["restore"], "ctrl+alt+down");

        let win = WindowSettings::defaults_for(PlatformKind::Windows);
        assert!(!win.enabled);
        assert_eq!(win.shortcuts["switcher_next"], "ctrl+alt+tab");
        assert_eq!(win.shortcuts["switcher_prev"], "ctrl+alt+shift+tab");
        assert_eq!(win.shortcuts["snap_left"], "ctrl+alt+left");
        assert_eq!(win.shortcuts["maximize"], "ctrl+alt+up");

        let linux = WindowSettings::defaults_for(PlatformKind::LinuxWaylandGnome);
        assert!(!linux.enabled);
        assert_eq!(linux.shortcuts["switcher_next"], "ctrl+alt+tab");
        assert_eq!(linux.shortcuts["restore"], "ctrl+alt+down");
    }

    #[test]
    fn chord_parsing_normalizes_gnome_and_generic_tokens() {
        let c1 = ShortcutChord::parse("<Control><Alt>Left").unwrap();
        let c2 = ShortcutChord::parse("ctrl+alt+left").unwrap();
        assert_eq!(c1, c2);
        assert_eq!(c1.to_canonical(), "ctrl+alt+left");
        assert_eq!(c1.to_gsettings(), "<Control><Alt>Left");
        assert_eq!(c1.to_display(PlatformKind::MacOs), "⌃⌥←");
        assert_eq!(c1.to_display(PlatformKind::Windows), "Ctrl+Alt+Left");

        // Bare keys without modifiers are rejected.
        assert!(ShortcutChord::parse("left").is_none());
        assert!(ShortcutChord::parse("").is_none());
    }

    #[test]
    fn conflict_planner_respects_os_reserved_launcher_external_and_duplicates() {
        let mut settings = WindowSettings::defaults_for(PlatformKind::LinuxWaylandGnome);
        settings.enabled = true;
        settings
            .shortcuts
            .insert("snap_top".to_string(), "super+left".to_string());
        settings
            .shortcuts
            .insert("snap_bottom".to_string(), "ctrl+alt+space".to_string());
        settings
            .shortcuts
            .insert("center".to_string(), "ctrl+alt+right".to_string());
        let occupied = vec![
            OccupiedShortcut {
                chord: "<Control><Alt>Tab".to_string(),
                source: "GNOME shortcut 'switch-panels'".to_string(),
            },
            OccupiedShortcut {
                chord: "<Control><Alt>Left".to_string(),
                source: "GNOME shortcut 'switch-to-workspace-left'".to_string(),
            },
        ];
        let plan = plan_shortcuts(
            PlatformKind::LinuxWaylandGnome,
            &settings,
            Some("ctrl+alt+space"),
            &occupied,
        );
        let find = |id: &str| plan.iter().find(|p| p.action == id).unwrap();
        assert_eq!(find("switcher_next").status, "conflict");
        assert!(find("switcher_next")
            .conflict_reason
            .as_deref()
            .unwrap()
            .contains("switch-panels"));
        assert_eq!(find("snap_left").status, "conflict");
        assert_eq!(find("snap_top").status, "conflict");
        assert_eq!(find("snap_bottom").status, "conflict");
        assert_eq!(find("snap_right").status, "ready");
        assert_eq!(find("center").status, "conflict");
        assert!(find("center")
            .conflict_reason
            .as_deref()
            .unwrap()
            .contains("Duplicate"));
    }

    #[test]
    fn mac_and_windows_os_reserved_chords_are_blocked() {
        assert!(os_reserved_reason(
            PlatformKind::MacOs,
            &ShortcutChord::parse("cmd+tab").unwrap()
        )
        .is_some());
        assert!(os_reserved_reason(
            PlatformKind::MacOs,
            &ShortcutChord::parse("cmd+space").unwrap()
        )
        .is_some());
        assert!(os_reserved_reason(
            PlatformKind::MacOs,
            &ShortcutChord::parse("option+tab").unwrap()
        )
        .is_none());
        assert!(os_reserved_reason(
            PlatformKind::Windows,
            &ShortcutChord::parse("win+left").unwrap()
        )
        .is_some());
        assert!(os_reserved_reason(
            PlatformKind::Windows,
            &ShortcutChord::parse("alt+tab").unwrap()
        )
        .is_some());
        assert!(os_reserved_reason(
            PlatformKind::Windows,
            &ShortcutChord::parse("ctrl+alt+left").unwrap()
        )
        .is_none());
    }

    #[test]
    fn settings_persist_atomically_and_recover_from_corruption() {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-wm-settings-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join(WM_SETTINGS_FILENAME);
        let mut s = WindowSettings::defaults_for(PlatformKind::MacOs);
        s.enabled = true;
        s.shortcuts
            .insert("center".to_string(), "ctrl+option+c".to_string());
        save_window_settings(Some(&path), &s).unwrap();
        let (loaded, diag) = load_window_settings(Some(&path));
        assert!(diag.is_none());
        assert!(loaded.enabled);
        assert_eq!(loaded.shortcuts["center"], "ctrl+alt+c");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        std::fs::write(&path, b"{corrupt").unwrap();
        let (fallback, diag) = load_window_settings(Some(&path));
        assert!(!fallback.enabled);
        assert!(diag.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_settings_deserialize_with_advanced_defaults_and_opt_in_linux_alt_tab() {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-wm-legacy-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(WM_SETTINGS_FILENAME);
        let legacy = r#"{"version":1,"enabled":true,"shortcuts":{"switcher_next":"option+tab"},"includeMinimizedInSwitcher":false}"#;
        std::fs::write(&path, legacy).unwrap();
        let (loaded, diag) = load_window_settings(Some(&path));
        assert!(diag.is_none());
        assert!(loaded.enabled);
        assert!(!loaded.include_minimized_in_switcher);
        assert_eq!(loaded.advanced_switcher.layout, "grid");
        assert!(loaded.advanced_switcher.show_previews);
        assert!(loaded.advanced_switcher.show_display_badges);
        assert_eq!(loaded.advanced_switcher.show_delay_ms, 80);
        assert_eq!(loaded.advanced_switcher.max_preview_cache_mb, 64);
        assert!(!loaded.advanced_switcher.opt_in_alt_tab_linux);

        // macOS Cmd+Tab and Windows Alt+Tab stay ALWAYS reserved even if opt_in_alt_tab_linux is true.
        assert!(os_reserved_reason_for(
            PlatformKind::MacOs,
            &ShortcutChord::parse("cmd+tab").unwrap(),
            true
        )
        .is_some());
        assert!(os_reserved_reason_for(
            PlatformKind::Windows,
            &ShortcutChord::parse("alt+tab").unwrap(),
            true
        )
        .is_some());
        // Linux Alt+Tab is blocked by default and allowed ONLY with explicit opt-in.
        let alt_tab = ShortcutChord::parse("alt+tab").unwrap();
        assert!(os_reserved_reason_for(PlatformKind::LinuxX11, &alt_tab, false).is_some());
        assert!(os_reserved_reason_for(PlatformKind::LinuxX11, &alt_tab, true).is_none());
        assert!(
            os_reserved_reason_for(PlatformKind::LinuxWaylandGnome, &alt_tab, true).is_none()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn advanced_switcher_clamps_and_matches_excluded_apps() {
        let adv = AdvancedSwitcherSettings {
            layout: "INVALID".to_string(),
            show_delay_ms: 9999,
            max_preview_cache_mb: 1,
            excluded_apps: vec!["  OBS ".to_string(), "obs".to_string(), "com.example.App".to_string()],
            ..Default::default()
        }
        .normalized();
        assert_eq!(adv.layout, "grid");
        assert_eq!(adv.show_delay_ms, 1000);
        assert_eq!(adv.max_preview_cache_mb, 16);
        assert_eq!(adv.excluded_apps.len(), 2);
        assert!(adv.is_app_excluded("obs", None));
        assert!(adv.is_app_excluded("Other", Some("COM.EXAMPLE.APP")));
        assert!(!adv.is_app_excluded("VS Code", Some("com.microsoft.VSCode")));
    }
}
