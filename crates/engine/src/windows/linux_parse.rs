//! Pure parsers for Linux X11 (`xrandr`, EWMH properties) and GNOME Wayland
//! (`gdbus`) outputs. Completely I/O-free so every parser is unit-tested on
//! any runner.

use crate::windows::model::{MonitorInfo, Rect};

/// Parse `xrandr --query` output into connected monitors with negative
/// coordinates and primary detection.
///
/// Example line:
/// `DP-1 connected primary 2560x1440+0+0 (normal left inverted right x axis y axis) 597mm x 336mm`
/// `HDMI-1 connected 1920x1080+-1920+0 right (...)`
pub fn parse_xrandr_monitors(output: &str, default_scale: f64) -> Vec<MonitorInfo> {
    let scale = if default_scale.is_finite() && default_scale > 0.05 {
        default_scale
    } else {
        1.0
    };
    let mut monitors = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("Screen ") || line.starts_with(' ') {
            continue;
        }
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        if tokens.len() < 3 || tokens[1] != "connected" {
            continue;
        }
        let id = tokens[0].to_string();
        let primary = tokens.get(2).is_some_and(|t| *t == "primary");
        let geom_token = tokens
            .iter()
            .skip(2)
            .find_map(|tok| parse_xrandr_geometry(tok));
        let Some(frame) = geom_token else {
            continue;
        };
        monitors.push(MonitorInfo {
            id: id.clone(),
            name: id,
            frame,
            work_area: frame,
            scale_factor: scale,
            primary,
        });
    }
    monitors
}

/// Parse an X11 geometry string of the form `<W>x<H>+<X>+<Y>` where `X` and `Y`
/// may be negative (e.g. `1920x1080+-1920+0` or `1920x1080-1920+0`).
pub fn parse_xrandr_geometry(token: &str) -> Option<Rect> {
    let (w_str, rest) = token.split_once('x')?;
    let width: i32 = w_str.parse().ok()?;
    if width <= 0 {
        return None;
    }
    let idx = rest.find(['+', '-'])?;
    let height: i32 = rest[..idx].parse().ok()?;
    if height <= 0 {
        return None;
    }
    let coords = &rest[idx..];
    let (x, y) = parse_signed_xy(coords)?;
    Some(Rect::new(x, y, width, height))
}

fn parse_signed_xy(coords: &str) -> Option<(i32, i32)> {
    let rest = if let Some(s) = coords.strip_prefix('+') {
        s
    } else {
        coords
    };
    let search_start = if rest.starts_with('-') { 1 } else { 0 };
    let rel_sep = rest[search_start..].find(['+', '-'])?;
    let sep = search_start + rel_sep;
    let x_str = &rest[..sep];
    let y_raw = &rest[sep..];
    let y_str = y_raw.strip_prefix('+').unwrap_or(y_raw);
    let x: i32 = x_str.parse().ok()?;
    let y: i32 = y_str.parse().ok()?;
    Some((x, y))
}

/// Parse `_NET_WORKAREA` cardinals (`[x, y, w, h]` repeated per desktop) and
/// intersect the active desktop's work area into each monitor's `work_area`.
pub fn apply_net_workarea(monitors: &mut [MonitorInfo], workareas: &[u32], current_desktop: usize) {
    let base = current_desktop.saturating_mul(4);
    let Some(slice) = workareas
        .get(base..base + 4)
        .or_else(|| workareas.get(0..4))
    else {
        return;
    };
    let global = Rect::new(
        slice[0] as i32,
        slice[1] as i32,
        slice[2] as i32,
        slice[3] as i32,
    );
    if !global.is_valid() {
        return;
    }
    for mon in monitors.iter_mut() {
        let left = i64::from(mon.frame.x).max(i64::from(global.x));
        let top = i64::from(mon.frame.y).max(i64::from(global.y));
        let right = mon.frame.right().min(global.right());
        let bottom = mon.frame.bottom().min(global.bottom());
        if right > left && bottom > top {
            mon.work_area = Rect::new(
                left as i32,
                top as i32,
                (right - left) as i32,
                (bottom - top) as i32,
            );
        }
    }
}

/// Frame decoration extents `(left, right, top, bottom)` from
/// `_NET_FRAME_EXTENTS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameExtents {
    pub left: i32,
    pub right: i32,
    pub top: i32,
    pub bottom: i32,
}

impl FrameExtents {
    pub fn from_cardinals(vals: &[u32]) -> Self {
        if vals.len() < 4 {
            return Self::default();
        }
        let clamp = |v: u32| v.min(512) as i32;
        Self {
            left: clamp(vals[0]),
            right: clamp(vals[1]),
            top: clamp(vals[2]),
            bottom: clamp(vals[3]),
        }
    }

    /// Convert an outer desired frame rect into the inner client rect expected
    /// by `_NET_MOVERESIZE_WINDOW` / `XMoveResizeWindow`.
    pub fn inset_to_client(self, outer: Rect) -> Rect {
        Rect::new(
            outer.x.saturating_add(self.left),
            outer.y.saturating_add(self.top),
            outer
                .width
                .saturating_sub(self.left.saturating_add(self.right))
                .max(1),
            outer
                .height
                .saturating_sub(self.top.saturating_add(self.bottom))
                .max(1),
        )
    }

    /// Expand a client rect to its outer decorated rect.
    pub fn expand_from_client(self, client: Rect) -> Rect {
        Rect::new(
            client.x.saturating_sub(self.left),
            client.y.saturating_sub(self.top),
            client
                .width
                .saturating_add(self.left.saturating_add(self.right)),
            client
                .height
                .saturating_add(self.top.saturating_add(self.bottom)),
        )
    }
}

/// Sticky / "on all desktops" value defined by EWMH `_NET_WM_DESKTOP`.
pub const NET_WM_DESKTOP_STICKY: u32 = 0xFFFF_FFFF;

/// Parse `_NET_WM_DESKTOP` values into `(workspace_ids, on_all_workspaces)`.
pub fn parse_net_wm_desktop(values: &[u32]) -> (Vec<String>, bool) {
    let Some(&desktop) = values.first() else {
        return (Vec::new(), false);
    };
    if desktop == NET_WM_DESKTOP_STICKY {
        (Vec::new(), true)
    } else {
        (vec![desktop.to_string()], false)
    }
}

/// Parse `_NET_CURRENT_DESKTOP` into active workspace IDs.
pub fn parse_net_current_desktop(values: &[u32]) -> Vec<String> {
    match values.first() {
        Some(&desktop) if desktop != NET_WM_DESKTOP_STICKY => vec![desktop.to_string()],
        _ => Vec::new(),
    }
}

/// Decoded RGBA icon extracted from `_NET_WM_ICON`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedIcon {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decode the best-matching icon from EWMH `_NET_WM_ICON` ARGB32 cardinals.
///
/// Format: repeated `[width, height, pixel_0, ..., pixel_(w*h - 1)]` entries
/// where each pixel is packed `0xAARRGGBB`. Strictly validates lengths and
/// guards against integer overflow and oversized buffers (>512x512).
pub fn parse_net_wm_icon(data: &[u32], preferred_size: u32) -> Option<DecodedIcon> {
    const MAX_DIM: u32 = 512;
    let mut offset = 0usize;
    let mut best: Option<(u32, u32, usize, u32)> = None;

    while offset + 2 <= data.len() {
        let width = data[offset];
        let height = data[offset + 1];
        if width == 0 || height == 0 || width > MAX_DIM || height > MAX_DIM {
            return None;
        }
        let pixel_count = width.checked_mul(height)? as usize;
        let pixels_start = offset.checked_add(2)?;
        let pixels_end = pixels_start.checked_add(pixel_count)?;
        if pixels_end > data.len() {
            return None;
        }
        let dim = width.max(height);
        let distance = dim.abs_diff(preferred_size);
        let replace = match best {
            None => true,
            Some((_, _, _, best_dist)) => distance < best_dist,
        };
        if replace {
            best = Some((width, height, pixels_start, distance));
        }
        offset = pixels_end;
    }

    let (width, height, pixels_start, _) = best?;
    let pixel_count = (width as usize).checked_mul(height as usize)?;
    let pixels = data.get(pixels_start..pixels_start.checked_add(pixel_count)?)?;
    let mut rgba = Vec::with_capacity(pixel_count.checked_mul(4)?);
    for &argb in pixels {
        let a = ((argb >> 24) & 0xFF) as u8;
        let r = ((argb >> 16) & 0xFF) as u8;
        let g = ((argb >> 8) & 0xFF) as u8;
        let b = (argb & 0xFF) as u8;
        rgba.extend_from_slice(&[r, g, b, a]);
    }
    Some(DecodedIcon {
        width,
        height,
        rgba,
    })
}

/// Extract a friendly application name from X11 `WM_CLASS` bytes
/// (`instance\0class\0`). Prefers the second (class) string.
pub fn parse_wm_class(bytes: &[u8]) -> String {
    let parts: Vec<String> = bytes
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if let Some(class) = parts.get(1) {
        class.clone()
    } else {
        parts.first().cloned().unwrap_or_default()
    }
}

/// Parse a `gdbus call` output containing a single GVariant boolean tuple,
/// e.g. `(true,)` or `(false,)`.
pub fn parse_gdbus_bool(output: &str) -> Option<bool> {
    let trimmed = output.trim();
    let inner = trimmed.strip_prefix('(')?.strip_suffix(')')?;
    let val = inner.trim().trim_end_matches(',').trim();
    match val {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Parse a `gdbus call` output for `Ping() -> (b ok, s version)`,
/// e.g. `(true, '0.1.0')`.
pub fn parse_gdbus_ping(output: &str) -> Option<(bool, String)> {
    let trimmed = output.trim();
    let inner = trimmed.strip_prefix('(')?.strip_suffix(')')?;
    let (bool_part, ver_part) = inner.split_once(',')?;
    let ok = match bool_part.trim() {
        "true" => true,
        "false" => false,
        _ => return None,
    };
    let ver = unquote_gvariant_string(ver_part.trim())?;
    Some((ok, ver))
}

/// Parse a `gdbus call` output containing a single GVariant string tuple,
/// e.g. `('{"windows":[]}',)`.
pub fn parse_gdbus_string(output: &str) -> Option<String> {
    let trimmed = output.trim();
    let inner = trimmed.strip_prefix('(')?.strip_suffix(')')?;
    let raw = inner
        .trim()
        .strip_suffix(',')
        .unwrap_or(inner.trim())
        .trim();
    unquote_gvariant_string(raw)
}

fn unquote_gvariant_string(raw: &str) -> Option<String> {
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() < 2 {
        return None;
    }
    let quote = chars[0];
    if quote != '\'' && quote != '"' {
        return None;
    }
    let mut i = 1;
    let mut out = String::new();
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' {
            i += 1;
            let esc = *chars.get(i)?;
            match esc {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                '\\' => out.push('\\'),
                '\'' => out.push('\''),
                '"' => out.push('"'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
            i += 1;
        } else if ch == quote {
            return (i + 1 == chars.len()).then_some(out);
        } else {
            out.push(ch);
            i += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xrandr_with_negative_origins_and_primary() {
        let sample = "\
Screen 0: minimum 8 x 8, current 4480 x 1440, maximum 32767 x 32767
DP-1 connected primary 2560x1440+0+0 (normal left inverted right x axis y axis) 597mm x 336mm
   2560x1440     60.00*+
HDMI-1 connected 1920x1080+-1920+0 (normal left inverted right x axis y axis) 509mm x 286mm
   1920x1080     60.00*+
DP-2 disconnected (normal left inverted right x axis y axis)
";
        let mut monitors = parse_xrandr_monitors(sample, 1.0);
        assert_eq!(monitors.len(), 2);
        assert_eq!(monitors[0].id, "DP-1");
        assert!(monitors[0].primary);
        assert_eq!(monitors[0].frame, Rect::new(0, 0, 2560, 1440));
        assert_eq!(monitors[1].id, "HDMI-1");
        assert!(!monitors[1].primary);
        assert_eq!(monitors[1].frame, Rect::new(-1920, 0, 1920, 1080));

        // Work area with 32px top bar across desktop spanning -1920..2560.
        apply_net_workarea(&mut monitors, &[0, 32, 2560, 1408], 0);
        assert_eq!(monitors[0].work_area, Rect::new(0, 32, 2560, 1408));
        // Negative monitor doesn't intersect [0,32,2560,1408], so it retains its own frame.
        assert_eq!(monitors[1].work_area, Rect::new(-1920, 0, 1920, 1080));
    }

    #[test]
    fn parses_xrandr_with_minus_offset_without_plus() {
        assert_eq!(
            parse_xrandr_geometry("1920x1080-1920-1080"),
            Some(Rect::new(-1920, -1080, 1920, 1080))
        );
        assert_eq!(
            parse_xrandr_geometry("1920x1080+-1920+100"),
            Some(Rect::new(-1920, 100, 1920, 1080))
        );
    }

    #[test]
    fn frame_extents_roundtrip_and_wm_class() {
        let ext = FrameExtents::from_cardinals(&[2, 2, 30, 4]);
        let outer = Rect::new(100, 50, 800, 600);
        let client = ext.inset_to_client(outer);
        assert_eq!(client, Rect::new(102, 80, 796, 566));
        assert_eq!(ext.expand_from_client(client), outer);
        assert_eq!(
            parse_wm_class(b"gnome-terminal\0Gnome-terminal\0"),
            "Gnome-terminal"
        );
        assert_eq!(parse_wm_class(b"xterm\0"), "xterm");
    }

    #[test]
    fn parses_gdbus_replies_cleanly() {
        assert_eq!(parse_gdbus_bool("(true,)"), Some(true));
        assert_eq!(parse_gdbus_bool("(false,)"), Some(false));
        assert_eq!(
            parse_gdbus_ping("(true, '0.1.0')"),
            Some((true, "0.1.0".to_string()))
        );
        assert_eq!(
            parse_gdbus_string(r#"('{"windows":[{"title":"It\'s ok"}]}',)"#),
            Some(r#"{"windows":[{"title":"It's ok"}]}"#.to_string())
        );
    }

    #[test]
    fn parses_desktops_and_sticky_flag() {
        assert_eq!(parse_net_wm_desktop(&[]), (Vec::new(), false));
        assert_eq!(parse_net_wm_desktop(&[2]), (vec!["2".to_string()], false));
        assert_eq!(
            parse_net_wm_desktop(&[NET_WM_DESKTOP_STICKY]),
            (Vec::new(), true)
        );
        assert_eq!(parse_net_current_desktop(&[1]), vec!["1".to_string()]);
        assert!(parse_net_current_desktop(&[NET_WM_DESKTOP_STICKY]).is_empty());
    }

    #[test]
    fn parses_net_wm_icon_and_rejects_malformed_buffers() {
        // 1x1 red opaque + 2x2 blue semi-transparent; prefer 2px.
        let data = vec![
            1, 1, 0xFFFF_0000,
            2, 2, 0x8000_00FF, 0x8000_00FF, 0x8000_00FF, 0x8000_00FF,
        ];
        let icon = parse_net_wm_icon(&data, 2).unwrap();
        assert_eq!((icon.width, icon.height), (2, 2));
        assert_eq!(&icon.rgba[0..4], &[0x00, 0x00, 0xFF, 0x80]);

        let small = parse_net_wm_icon(&data, 1).unwrap();
        assert_eq!((small.width, small.height), (1, 1));
        assert_eq!(small.rgba, vec![0xFF, 0x00, 0x00, 0xFF]);

        // Truncated buffer must return None safely.
        assert!(parse_net_wm_icon(&[2, 2, 0xFFFF_0000], 2).is_none());
        // Zero dimensions rejected.
        assert!(parse_net_wm_icon(&[0, 4], 4).is_none());
        // Oversized dimensions rejected (prevents huge allocation / overflow).
        assert!(parse_net_wm_icon(&[u32::MAX, u32::MAX], 32).is_none());
    }
}
