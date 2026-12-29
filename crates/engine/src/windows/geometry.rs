//! Deterministic window snapping, multi-monitor placement, mixed-scale
//! conversion, negative-coordinate handling and bounded restore history.

use crate::windows::model::{MonitorInfo, Rect, SnapAction, WindowCommandPlan, WindowInfo};
use std::collections::{BTreeMap, HashSet};

pub const MAX_RESTORE_ENTRIES: usize = 256;
const MIN_WINDOW_DIM: i32 = 120;

/// Convert a rectangle from logical points to physical pixels using `scale`.
pub fn logical_to_physical(rect: Rect, scale: f64) -> Rect {
    let s = normalize_scale(scale);
    Rect {
        x: round_clamped(f64::from(rect.x) * s),
        y: round_clamped(f64::from(rect.y) * s),
        width: round_clamped((f64::from(rect.width.max(0)) * s).max(0.0)),
        height: round_clamped((f64::from(rect.height.max(0)) * s).max(0.0)),
    }
}

/// Convert a rectangle from physical pixels to logical points using `scale`.
pub fn physical_to_logical(rect: Rect, scale: f64) -> Rect {
    let s = normalize_scale(scale);
    Rect {
        x: round_clamped(f64::from(rect.x) / s),
        y: round_clamped(f64::from(rect.y) / s),
        width: round_clamped((f64::from(rect.width.max(0)) / s).max(0.0)),
        height: round_clamped((f64::from(rect.height.max(0)) / s).max(0.0)),
    }
}

fn normalize_scale(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.05 && scale <= 16.0 {
        scale
    } else {
        1.0
    }
}

fn round_clamped(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    value
        .round()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

fn add_i32(base: i32, delta: i32) -> i32 {
    base.saturating_add(delta)
}

/// Order monitors deterministically left-to-right, top-to-bottom, then id.
pub fn sort_monitors(monitors: &[MonitorInfo]) -> Vec<&MonitorInfo> {
    let mut sorted: Vec<&MonitorInfo> = monitors
        .iter()
        .filter(|m| m.usable_area().is_valid())
        .collect();
    sorted.sort_by(|a, b| {
        let wa = a.usable_area();
        let wb = b.usable_area();
        wa.x.cmp(&wb.x)
            .then_with(|| wa.y.cmp(&wb.y))
            .then_with(|| wa.width.cmp(&wb.width))
            .then_with(|| wa.height.cmp(&wb.height))
            .then_with(|| a.id.cmp(&b.id))
    });
    sorted
}

/// Select the monitor currently hosting `window`.
///
/// Preference order:
/// 1. Explicit matching `window.monitor_id` if the window center falls inside
///    that monitor or no monitor has greater overlap;
/// 2. Monitor containing the window's center point;
/// 3. Monitor with the largest overlap area with the window;
/// 4. Primary monitor, then first deterministically sorted monitor.
pub fn select_monitor_for_window<'a>(
    window: &WindowInfo,
    monitors: &'a [MonitorInfo],
) -> Option<&'a MonitorInfo> {
    let sorted = sort_monitors(monitors);
    if sorted.is_empty() {
        return None;
    }
    if window.frame.is_valid() {
        let cx = window.frame.center_x();
        let cy = window.frame.center_y();
        if let Some(m) = sorted
            .iter()
            .copied()
            .find(|m| m.usable_area().contains_point(cx, cy))
        {
            return Some(m);
        }
        if let Some(m) = sorted
            .iter()
            .copied()
            .find(|m| m.frame.contains_point(cx, cy))
        {
            return Some(m);
        }
        let best_overlap = sorted
            .iter()
            .copied()
            .map(|m| (m.usable_area().overlap_area(window.frame), m))
            .max_by_key(|(area, _)| *area);
        if let Some((area, m)) = best_overlap {
            if area > 0 {
                return Some(m);
            }
        }
    }
    if !window.monitor_id.trim().is_empty() {
        if let Some(m) = sorted.iter().copied().find(|m| m.id == window.monitor_id) {
            return Some(m);
        }
    }
    sorted
        .iter()
        .copied()
        .find(|m| m.primary)
        .or_else(|| sorted.first().copied())
}

/// Clamp `rect` strictly inside `work_area`, preserving size up to the work
/// area dimensions and respecting negative origins.
pub fn clamp_to_work_area(rect: Rect, work_area: Rect) -> Rect {
    if !work_area.is_valid() {
        return rect;
    }
    let min_w = MIN_WINDOW_DIM.min(work_area.width);
    let min_h = MIN_WINDOW_DIM.min(work_area.height);
    let width = if rect.width > 0 {
        rect.width.clamp(min_w, work_area.width)
    } else {
        work_area.width
    };
    let height = if rect.height > 0 {
        rect.height.clamp(min_h, work_area.height)
    } else {
        work_area.height
    };
    let max_x = add_i32(work_area.x, work_area.width.saturating_sub(width));
    let max_y = add_i32(work_area.y, work_area.height.saturating_sub(height));
    let x = rect.x.clamp(work_area.x, max_x);
    let y = rect.y.clamp(work_area.y, max_y);
    Rect::new(x, y, width, height)
}

/// Compute target frame for a snap/center/maximize action inside `work_area`.
///
/// Odd dimensions assign the remainder pixel to the right/bottom region so
/// halves and quarters tile completely with zero gaps or overlaps.
pub fn compute_snap_rect(action: SnapAction, work_area: Rect, current: Rect) -> Option<Rect> {
    if !work_area.is_valid() {
        return None;
    }
    let w = work_area.width;
    let h = work_area.height;
    let left_w = w / 2;
    let right_w = w - left_w;
    let top_h = h / 2;
    let bottom_h = h - top_h;
    let mid_x = add_i32(work_area.x, left_w);
    let mid_y = add_i32(work_area.y, top_h);

    let rect = match action {
        SnapAction::LeftHalf => Rect::new(work_area.x, work_area.y, left_w, h),
        SnapAction::RightHalf => Rect::new(mid_x, work_area.y, right_w, h),
        SnapAction::TopHalf => Rect::new(work_area.x, work_area.y, w, top_h),
        SnapAction::BottomHalf => Rect::new(work_area.x, mid_y, w, bottom_h),
        SnapAction::TopLeftQuarter => Rect::new(work_area.x, work_area.y, left_w, top_h),
        SnapAction::TopRightQuarter => Rect::new(mid_x, work_area.y, right_w, top_h),
        SnapAction::BottomLeftQuarter => Rect::new(work_area.x, mid_y, left_w, bottom_h),
        SnapAction::BottomRightQuarter => Rect::new(mid_x, mid_y, right_w, bottom_h),
        SnapAction::Maximize => work_area,
        SnapAction::Center => {
            let target_w = if current.is_valid() {
                current.width.min(w)
            } else {
                (w * 2 / 3).max(MIN_WINDOW_DIM.min(w))
            };
            let target_h = if current.is_valid() {
                current.height.min(h)
            } else {
                (h * 2 / 3).max(MIN_WINDOW_DIM.min(h))
            };
            let x = add_i32(work_area.x, (w - target_w) / 2);
            let y = add_i32(work_area.y, (h - target_h) / 2);
            Rect::new(x, y, target_w, target_h)
        }
        SnapAction::Restore | SnapAction::NextMonitor => return None,
    };
    Some(rect)
}

/// Move `window` to the next monitor in deterministic spatial order.
///
/// Respects work areas (docks/panels/taskbars), negative monitor coordinates,
/// and mixed scale factors. When `physical_coordinates` is true, window size
/// is scaled via logical points (source scale -> target scale) so the window
/// maintains a comfortable physical-vs-logical size when crossing e.g. a 1.0x
/// monitor onto a 2.0x HiDPI monitor.
pub fn next_monitor_target<'a>(
    window: &WindowInfo,
    monitors: &'a [MonitorInfo],
    physical_coordinates: bool,
) -> Option<(&'a MonitorInfo, Rect)> {
    let sorted = sort_monitors(monitors);
    if sorted.len() < 2 {
        return None;
    }
    let current_mon = select_monitor_for_window(window, monitors)?;
    let current_idx = sorted.iter().position(|m| m.id == current_mon.id)?;
    let target_mon = sorted[(current_idx + 1) % sorted.len()];
    let src = current_mon.usable_area();
    let dst = target_mon.usable_area();
    let target_rect = map_rect_between_work_areas(
        window.frame,
        src,
        current_mon.normalized_scale(),
        dst,
        target_mon.normalized_scale(),
        physical_coordinates,
    );
    Some((target_mon, target_rect))
}

/// Map a window rectangle from one monitor's work area into another's,
/// preserving relative anchor position and optionally adjusting size for
/// mixed DPI scales in physical-pixel coordinate spaces.
pub fn map_rect_between_work_areas(
    current: Rect,
    src_work: Rect,
    src_scale: f64,
    dst_work: Rect,
    dst_scale: f64,
    physical_coordinates: bool,
) -> Rect {
    if !dst_work.is_valid() {
        return current;
    }
    if !current.is_valid() || !src_work.is_valid() {
        let w = (dst_work.width * 2 / 3).max(MIN_WINDOW_DIM.min(dst_work.width));
        let h = (dst_work.height * 2 / 3).max(MIN_WINDOW_DIM.min(dst_work.height));
        return clamp_to_work_area(
            Rect::new(
                add_i32(dst_work.x, (dst_work.width - w) / 2),
                add_i32(dst_work.y, (dst_work.height - h) / 2),
                w,
                h,
            ),
            dst_work,
        );
    }

    let ratio = if physical_coordinates {
        normalize_scale(dst_scale) / normalize_scale(src_scale)
    } else {
        1.0
    };
    let scaled_w = round_clamped(f64::from(current.width) * ratio);
    let scaled_h = round_clamped(f64::from(current.height) * ratio);

    // Keep exact relative fractions if the window filled half/full width or height.
    let src_w = f64::from(src_work.width);
    let src_h = f64::from(src_work.height);
    let width = if (current.width - src_work.width).abs() <= 2 {
        dst_work.width
    } else if current.width.saturating_mul(2).abs_diff(src_work.width) <= 2 {
        if current.x <= src_work.x + 2 {
            dst_work.width / 2
        } else {
            dst_work.width - dst_work.width / 2
        }
    } else {
        scaled_w
    };
    let height = if (current.height - src_work.height).abs() <= 2 {
        dst_work.height
    } else if current.height.saturating_mul(2).abs_diff(src_work.height) <= 2 {
        if current.y <= src_work.y + 2 {
            dst_work.height / 2
        } else {
            dst_work.height - dst_work.height / 2
        }
    } else {
        scaled_h
    };

    let width = width.clamp(MIN_WINDOW_DIM.min(dst_work.width), dst_work.width);
    let height = height.clamp(MIN_WINDOW_DIM.min(dst_work.height), dst_work.height);

    let free_src_x = (src_w - f64::from(current.width)).max(0.0);
    let free_src_y = (src_h - f64::from(current.height)).max(0.0);
    let rel_x = if free_src_x > 0.5 {
        (f64::from(current.x) - f64::from(src_work.x)) / free_src_x
    } else {
        0.0
    }
    .clamp(0.0, 1.0);
    let rel_y = if free_src_y > 0.5 {
        (f64::from(current.y) - f64::from(src_work.y)) / free_src_y
    } else {
        0.0
    }
    .clamp(0.0, 1.0);

    let free_dst_x = f64::from(dst_work.width.saturating_sub(width));
    let free_dst_y = f64::from(dst_work.height.saturating_sub(height));
    let x = add_i32(dst_work.x, round_clamped(rel_x * free_dst_x));
    let y = add_i32(dst_work.y, round_clamped(rel_y * free_dst_y));
    clamp_to_work_area(Rect::new(x, y, width, height), dst_work)
}

#[derive(Debug, Clone, PartialEq)]
pub struct RestoreEntry {
    pub frame: Rect,
    pub monitor_id: String,
    pub was_maximized: bool,
}

/// Bounded in-memory record of pre-snap window frames (no titles stored).
#[derive(Debug, Clone, Default)]
pub struct RestoreStore {
    entries: BTreeMap<String, RestoreEntry>,
}

impl RestoreStore {
    pub fn record_if_absent(&mut self, window: &WindowInfo, monitor_id: &str) {
        if self.entries.contains_key(&window.id) {
            return;
        }
        if !window.frame.is_valid() && !window.maximized {
            return;
        }
        if self.entries.len() >= MAX_RESTORE_ENTRIES {
            if let Some(oldest_key) = self.entries.keys().next().cloned() {
                self.entries.remove(&oldest_key);
            }
        }
        self.entries.insert(
            window.id.clone(),
            RestoreEntry {
                frame: window.frame,
                monitor_id: monitor_id.to_string(),
                was_maximized: window.maximized,
            },
        );
    }

    pub fn peek(&self, window_id: &str) -> Option<&RestoreEntry> {
        self.entries.get(window_id)
    }

    pub fn take(&mut self, window_id: &str) -> Option<RestoreEntry> {
        self.entries.remove(window_id)
    }

    pub fn prune_stale(&mut self, live_ids: &HashSet<String>) {
        self.entries.retain(|id, _| live_ids.contains(id));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Compute a concrete native command plan for a snap/geometry action and
/// maintain the in-memory restore stack.
pub fn plan_snap_action(
    action: SnapAction,
    window: &WindowInfo,
    monitors: &[MonitorInfo],
    physical_coordinates: bool,
    restore_store: &mut RestoreStore,
) -> Result<WindowCommandPlan, String> {
    if !window.resizable && action != SnapAction::Center && action != SnapAction::NextMonitor {
        return Err("That window cannot be resized.".to_string());
    }
    let current_mon = select_monitor_for_window(window, monitors)
        .ok_or_else(|| "No monitor information is available.".to_string())?;
    let work_area = current_mon.usable_area();
    if !work_area.is_valid() {
        return Err("Monitor work area is unavailable.".to_string());
    }

    match action {
        SnapAction::Restore => {
            if let Some(entry) = restore_store.take(&window.id) {
                let target_mon = monitors
                    .iter()
                    .find(|m| m.id == entry.monitor_id && m.usable_area().is_valid())
                    .unwrap_or(current_mon);
                let safe_frame = clamp_to_work_area(entry.frame, target_mon.usable_area());
                if entry.was_maximized {
                    return Ok(WindowCommandPlan::Maximize {
                        window_id: window.id.clone(),
                        target_monitor_id: target_mon.id.clone(),
                        unminimize: window.minimized,
                    });
                }
                return Ok(WindowCommandPlan::Restore {
                    window_id: window.id.clone(),
                    target_frame: safe_frame,
                    target_monitor_id: target_mon.id.clone(),
                    target_scale: target_mon.normalized_scale(),
                    unmaximize: window.maximized,
                    unminimize: window.minimized,
                });
            }
            if window.maximized || window.minimized {
                let fallback_w = (work_area.width * 2 / 3).max(MIN_WINDOW_DIM.min(work_area.width));
                let fallback_h =
                    (work_area.height * 2 / 3).max(MIN_WINDOW_DIM.min(work_area.height));
                let centered = Rect::new(
                    add_i32(work_area.x, (work_area.width - fallback_w) / 2),
                    add_i32(work_area.y, (work_area.height - fallback_h) / 2),
                    fallback_w,
                    fallback_h,
                );
                return Ok(WindowCommandPlan::Restore {
                    window_id: window.id.clone(),
                    target_frame: centered,
                    target_monitor_id: current_mon.id.clone(),
                    target_scale: current_mon.normalized_scale(),
                    unmaximize: window.maximized,
                    unminimize: window.minimized,
                });
            }
            Err("No saved pre-snap position is available for this window.".to_string())
        }
        SnapAction::Maximize => {
            restore_store.record_if_absent(window, &current_mon.id);
            Ok(WindowCommandPlan::Maximize {
                window_id: window.id.clone(),
                target_monitor_id: current_mon.id.clone(),
                unminimize: window.minimized,
            })
        }
        SnapAction::NextMonitor => {
            let Some((target_mon, target_frame)) =
                next_monitor_target(window, monitors, physical_coordinates)
            else {
                return Err("Only one monitor is connected.".to_string());
            };
            restore_store.record_if_absent(window, &current_mon.id);
            Ok(WindowCommandPlan::MoveResize {
                window_id: window.id.clone(),
                target_frame,
                target_monitor_id: target_mon.id.clone(),
                target_scale: target_mon.normalized_scale(),
                unmaximize: window.maximized,
                unminimize: window.minimized,
            })
        }
        other => {
            let target_frame = compute_snap_rect(other, work_area, window.frame)
                .ok_or_else(|| "Could not compute window geometry.".to_string())?;
            restore_store.record_if_absent(window, &current_mon.id);
            Ok(WindowCommandPlan::MoveResize {
                window_id: window.id.clone(),
                target_frame,
                target_monitor_id: current_mon.id.clone(),
                target_scale: current_mon.normalized_scale(),
                unmaximize: window.maximized,
                unminimize: window.minimized,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(id: &str, x: i32, y: i32, w: i32, h: i32, work: Rect, scale: f64) -> MonitorInfo {
        MonitorInfo {
            id: id.to_string(),
            name: id.to_string(),
            frame: Rect::new(x, y, w, h),
            work_area: work,
            scale_factor: scale,
            primary: x == 0 && y == 0,
        }
    }

    fn win(id: &str, frame: Rect, monitor_id: &str) -> WindowInfo {
        WindowInfo {
            id: id.to_string(),
            pid: Some(1234),
            app_name: "Demo".to_string(),
            title: "Doc".to_string(),
            frame,
            monitor_id: monitor_id.to_string(),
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
        }
    }

    #[test]
    fn halves_and_quarters_tile_odd_work_area_with_no_gaps() {
        let work = Rect::new(0, 32, 1921, 1049);
        let current = Rect::new(100, 100, 800, 600);
        let l = compute_snap_rect(SnapAction::LeftHalf, work, current).unwrap();
        let r = compute_snap_rect(SnapAction::RightHalf, work, current).unwrap();
        assert_eq!(l.x, work.x);
        assert_eq!(r.x, l.x + l.width);
        assert_eq!(l.width + r.width, work.width);
        assert_eq!(l.height, work.height);
        assert_eq!(r.height, work.height);

        let t = compute_snap_rect(SnapAction::TopHalf, work, current).unwrap();
        let b = compute_snap_rect(SnapAction::BottomHalf, work, current).unwrap();
        assert_eq!(t.y, work.y);
        assert_eq!(b.y, t.y + t.height);
        assert_eq!(t.height + b.height, work.height);

        let tl = compute_snap_rect(SnapAction::TopLeftQuarter, work, current).unwrap();
        let tr = compute_snap_rect(SnapAction::TopRightQuarter, work, current).unwrap();
        let bl = compute_snap_rect(SnapAction::BottomLeftQuarter, work, current).unwrap();
        let br = compute_snap_rect(SnapAction::BottomRightQuarter, work, current).unwrap();
        assert_eq!(tl.width + tr.width, work.width);
        assert_eq!(bl.width + br.width, work.width);
        assert_eq!(tl.height + bl.height, work.height);
        assert_eq!(tr.height + br.height, work.height);
        assert_eq!(br.right(), work.right());
        assert_eq!(br.bottom(), work.bottom());
        assert_eq!(
            compute_snap_rect(SnapAction::Maximize, work, current),
            Some(work)
        );
    }

    #[test]
    fn negative_coordinates_and_work_area_insets_are_respected() {
        let work = Rect::new(-1920, -1080 + 28, 1920, 1080 - 28 - 48);
        let current = Rect::new(-1500, -800, 900, 600);
        let left = compute_snap_rect(SnapAction::LeftHalf, work, current).unwrap();
        assert_eq!(left, Rect::new(-1920, -1052, 960, 1004));
        let right = compute_snap_rect(SnapAction::RightHalf, work, current).unwrap();
        assert_eq!(right, Rect::new(-960, -1052, 960, 1004));
        let center = compute_snap_rect(SnapAction::Center, work, current).unwrap();
        assert_eq!(center, Rect::new(-1410, -850, 900, 600));
        assert!(center.x >= work.x && center.right() <= work.right());
        assert!(center.y >= work.y && center.bottom() <= work.bottom());
    }

    #[test]
    fn next_monitor_cycles_with_mixed_scales_and_negative_coords() {
        let left_neg = mon(
            "left",
            -1920,
            0,
            1920,
            1080,
            Rect::new(-1920, 0, 1920, 1040),
            1.0,
        );
        let primary_hidpi = mon(
            "primary",
            0,
            0,
            3840,
            2160,
            Rect::new(0, 64, 3840, 2096),
            2.0,
        );
        let monitors = vec![primary_hidpi.clone(), left_neg.clone()];
        let w = win("w1", Rect::new(-1820, 100, 900, 600), "left");

        // In physical-pixel coordinate mode, 900x600 on 1.0x becomes 1800x1200 on 2.0x.
        let (target, rect) = next_monitor_target(&w, &monitors, true).unwrap();
        assert_eq!(target.id, "primary");
        assert_eq!(rect.width, 1800);
        assert_eq!(rect.height, 1200);
        assert!(rect.x >= primary_hidpi.usable_area().x);
        assert!(rect.y >= primary_hidpi.usable_area().y);
        assert!(rect.right() <= primary_hidpi.usable_area().right());
        assert!(rect.bottom() <= primary_hidpi.usable_area().bottom());

        // Wrapping back from primary lands on negative-x monitor and scales back down.
        let w_on_hidpi = win("w1", rect, "primary");
        let (back, back_rect) = next_monitor_target(&w_on_hidpi, &monitors, true).unwrap();
        assert_eq!(back.id, "left");
        assert_eq!(back_rect.width, 900);
        assert_eq!(back_rect.height, 600);
        assert!(back_rect.x >= left_neg.usable_area().x);
        assert!(back_rect.right() <= left_neg.usable_area().right());

        // Snapped left half stays left half on destination monitor.
        let snapped_left = win("w1", Rect::new(-1920, 0, 960, 1040), "left");
        let (_, dst_left) = next_monitor_target(&snapped_left, &monitors, true).unwrap();
        assert_eq!(dst_left, Rect::new(0, 64, 1920, 2096));
    }

    #[test]
    fn restore_remembers_original_frame_across_repeated_snaps_and_unplugged_monitor() {
        let m1 = mon("m1", 0, 0, 1920, 1080, Rect::new(0, 32, 1920, 1048), 1.0);
        let m2 = mon(
            "m2",
            -1600,
            0,
            1600,
            900,
            Rect::new(-1600, 0, 1600, 860),
            1.0,
        );
        let original = Rect::new(-1400, 100, 800, 500);
        let mut store = RestoreStore::default();
        let w = win("w1", original, "m2");

        let p1 = plan_snap_action(
            SnapAction::LeftHalf,
            &w,
            &[m1.clone(), m2.clone()],
            false,
            &mut store,
        )
        .unwrap();
        assert!(matches!(p1, WindowCommandPlan::MoveResize { .. }));
        // Subsequent snap must not overwrite the pre-snap frame.
        let w_snapped = win("w1", Rect::new(-1600, 0, 800, 860), "m2");
        let _ = plan_snap_action(
            SnapAction::TopRightQuarter,
            &w_snapped,
            &[m1.clone(), m2.clone()],
            false,
            &mut store,
        )
        .unwrap();

        // Simulate monitor m2 unplugged: restore clamps safely into m1's work area.
        let w_now = win("w1", Rect::new(0, 32, 960, 1048), "m1");
        let restored = plan_snap_action(
            SnapAction::Restore,
            &w_now,
            std::slice::from_ref(&m1),
            false,
            &mut store,
        )
        .unwrap();
        match restored {
            WindowCommandPlan::Restore {
                target_frame,
                target_monitor_id,
                ..
            } => {
                assert_eq!(target_monitor_id, "m1");
                assert_eq!(target_frame.width, 800);
                assert_eq!(target_frame.height, 500);
                assert!(target_frame.x >= m1.usable_area().x);
                assert!(target_frame.y >= m1.usable_area().y);
                assert!(target_frame.right() <= m1.usable_area().right());
            }
            other => panic!("expected Restore, got {other:?}"),
        }
        assert!(store.is_empty());
    }

    #[test]
    fn scale_conversions_round_cleanly() {
        let logical = Rect::new(100, 50, 800, 600);
        let physical = logical_to_physical(logical, 1.5);
        assert_eq!(physical, Rect::new(150, 75, 1200, 900));
        assert_eq!(physical_to_logical(physical, 1.5), logical);
        assert_eq!(logical_to_physical(logical, 0.0), logical);
    }

    #[test]
    fn single_monitor_next_monitor_returns_clear_error() {
        let m1 = mon("m1", 0, 0, 1920, 1080, Rect::new(0, 0, 1920, 1080), 1.0);
        let w = win("w1", Rect::new(10, 10, 500, 400), "m1");
        let mut store = RestoreStore::default();
        let err =
            plan_snap_action(SnapAction::NextMonitor, &w, &[m1], false, &mut store).unwrap_err();
        assert!(err.contains("Only one monitor"));
    }

    #[test]
    fn prune_stale_removes_closed_windows() {
        let mut store = RestoreStore::default();
        store.record_if_absent(&win("a", Rect::new(0, 0, 500, 400), "m1"), "m1");
        store.record_if_absent(&win("b", Rect::new(0, 0, 500, 400), "m1"), "m1");
        let mut live = HashSet::new();
        live.insert("b".to_string());
        store.prune_stale(&live);
        assert_eq!(store.len(), 1);
        assert!(store.peek("a").is_none());
        assert!(store.peek("b").is_some());
    }
}
