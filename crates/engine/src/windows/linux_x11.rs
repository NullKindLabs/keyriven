//! Dynamic `libX11.so.6` EWMH window-management adapter for Linux X11 sessions.
//!
//! Uses runtime `dlopen` (zero extra Cargo dependencies and safe when X11 is
//! not installed or unused). Installs a thread-local X11 error handler so stale
//! windows closing mid-operation never abort the process.

use crate::windows::capabilities::{self, CapabilityReport};
use crate::windows::linux_parse::{
    apply_net_workarea, parse_wm_class, parse_xrandr_monitors, FrameExtents,
};
use crate::windows::model::{MonitorInfo, Rect, WindowCommandPlan, WindowInfo, WindowSnapshot};
use std::ffi::{c_char, c_int, c_long, c_uchar, c_ulong, c_void, CString};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

const RTLD_LAZY: c_int = 1;
const ANY_PROPERTY_TYPE: c_ulong = 0;
const SUBSTRUCTURE_NOTIFY_MASK: c_long = 1 << 19;
const SUBSTRUCTURE_REDIRECT_MASK: c_long = 1 << 20;
const CLIENT_MESSAGE: c_int = 33;
const NET_WM_STATE_REMOVE: c_long = 0;
const NET_WM_STATE_ADD: c_long = 1;

static LAST_X_ERROR: AtomicBool = AtomicBool::new(false);

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

extern "C" fn x_error_handler(_display: *mut c_void, _event: *mut c_void) -> c_int {
    LAST_X_ERROR.store(true, Ordering::SeqCst);
    0
}

#[repr(C)]
struct XWindowAttributes {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    border_width: c_int,
    depth: c_int,
    visual: *mut c_void,
    root: c_ulong,
    class: c_int,
    bit_gravity: c_int,
    win_gravity: c_int,
    backing_store: c_int,
    backing_planes: c_ulong,
    backing_pixel: c_ulong,
    save_under: c_int,
    colormap: c_ulong,
    map_installed: c_int,
    map_state: c_int,
    all_event_masks: c_long,
    your_event_mask: c_long,
    do_not_propagate_mask: c_long,
    override_redirect: c_int,
    screen: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XClientMessageData {
    l: [c_long; 5],
}

#[repr(C)]
struct XClientMessageEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut c_void,
    window: c_ulong,
    message_type: c_ulong,
    format: c_int,
    data: XClientMessageData,
}

struct X11Api {
    lib: *mut c_void,
    open_display: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    close_display: unsafe extern "C" fn(*mut c_void) -> c_int,
    default_root_window: unsafe extern "C" fn(*mut c_void) -> c_ulong,
    default_screen: unsafe extern "C" fn(*mut c_void) -> c_int,
    display_width: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    display_height: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    intern_atom: unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> c_ulong,
    get_window_property: unsafe extern "C" fn(
        *mut c_void,
        c_ulong,
        c_ulong,
        c_long,
        c_long,
        c_int,
        c_ulong,
        *mut c_ulong,
        *mut c_int,
        *mut c_ulong,
        *mut c_ulong,
        *mut *mut c_uchar,
    ) -> c_int,
    get_window_attributes:
        unsafe extern "C" fn(*mut c_void, c_ulong, *mut XWindowAttributes) -> c_int,
    translate_coordinates: unsafe extern "C" fn(
        *mut c_void,
        c_ulong,
        c_ulong,
        c_int,
        c_int,
        *mut c_int,
        *mut c_int,
        *mut c_ulong,
    ) -> c_int,
    send_event: unsafe extern "C" fn(*mut c_void, c_ulong, c_int, c_long, *mut c_void) -> c_int,
    iconify_window: unsafe extern "C" fn(*mut c_void, c_ulong, c_int) -> c_int,
    flush: unsafe extern "C" fn(*mut c_void) -> c_int,
    sync: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    free: unsafe extern "C" fn(*mut c_void) -> c_int,
    set_error_handler: unsafe extern "C" fn(
        Option<extern "C" fn(*mut c_void, *mut c_void) -> c_int>,
    ) -> *mut c_void,
}

unsafe fn load_sym<T>(lib: *mut c_void, name: &str) -> Option<T> {
    let c_name = CString::new(name).ok()?;
    let ptr = dlsym(lib, c_name.as_ptr());
    if ptr.is_null() {
        return None;
    }
    Some(std::mem::transmute_copy(&ptr))
}

impl X11Api {
    fn load() -> Result<Self, String> {
        let soname = CString::new("libX11.so.6").map_err(|_| "Invalid library name".to_string())?;
        // SAFETY: loading standard system libX11.so.6 with RTLD_LAZY.
        let lib = unsafe { dlopen(soname.as_ptr(), RTLD_LAZY) };
        if lib.is_null() {
            return Err("libX11.so.6 is not available on this system.".to_string());
        }
        // SAFETY: each symbol signature matches libX11's stable C ABI.
        unsafe {
            let loaded = (|| -> Option<Self> {
                Some(Self {
                    lib,
                    open_display: load_sym(lib, "XOpenDisplay")?,
                    close_display: load_sym(lib, "XCloseDisplay")?,
                    default_root_window: load_sym(lib, "XDefaultRootWindow")?,
                    default_screen: load_sym(lib, "XDefaultScreen")?,
                    display_width: load_sym(lib, "XDisplayWidth")?,
                    display_height: load_sym(lib, "XDisplayHeight")?,
                    intern_atom: load_sym(lib, "XInternAtom")?,
                    get_window_property: load_sym(lib, "XGetWindowProperty")?,
                    get_window_attributes: load_sym(lib, "XGetWindowAttributes")?,
                    translate_coordinates: load_sym(lib, "XTranslateCoordinates")?,
                    send_event: load_sym(lib, "XSendEvent")?,
                    iconify_window: load_sym(lib, "XIconifyWindow")?,
                    flush: load_sym(lib, "XFlush")?,
                    sync: load_sym(lib, "XSync")?,
                    free: load_sym(lib, "XFree")?,
                    set_error_handler: load_sym(lib, "XSetErrorHandler")?,
                })
            })();
            match loaded {
                Some(api) => Ok(api),
                None => {
                    dlclose(lib);
                    Err("Required libX11 symbols could not be loaded.".to_string())
                }
            }
        }
    }
}

impl Drop for X11Api {
    fn drop(&mut self) {
        if !self.lib.is_null() {
            // SAFETY: lib was returned by dlopen in load().
            unsafe {
                dlclose(self.lib);
            }
        }
    }
}

struct X11Session {
    api: X11Api,
    display: *mut c_void,
    root: c_ulong,
    screen: c_int,
    prev_handler: *mut c_void,
}

impl X11Session {
    fn open() -> Result<Self, String> {
        let display_env = std::env::var("DISPLAY").unwrap_or_default();
        if display_env.trim().is_empty() {
            return Err("DISPLAY is not set.".to_string());
        }
        let api = X11Api::load()?;
        // SAFETY: NULL asks XOpenDisplay to read DISPLAY.
        let display = unsafe { (api.open_display)(std::ptr::null()) };
        if display.is_null() {
            return Err(format!("Could not open X11 display '{display_env}'."));
        }
        LAST_X_ERROR.store(false, Ordering::SeqCst);
        // SAFETY: display is live and valid.
        let (root, screen, prev_handler) = unsafe {
            let prev = (api.set_error_handler)(Some(x_error_handler));
            (
                (api.default_root_window)(display),
                (api.default_screen)(display),
                prev,
            )
        };
        Ok(Self {
            api,
            display,
            root,
            screen,
            prev_handler,
        })
    }

    fn atom(&self, name: &str) -> Option<c_ulong> {
        let c_name = CString::new(name).ok()?;
        // SAFETY: display is live.
        let value = unsafe { (self.api.intern_atom)(self.display, c_name.as_ptr(), 0) };
        (value != 0).then_some(value)
    }

    fn get_property_bytes(&self, window: c_ulong, atom: c_ulong) -> Option<(c_int, Vec<u8>)> {
        let mut actual_type: c_ulong = 0;
        let mut actual_format: c_int = 0;
        let mut nitems: c_ulong = 0;
        let mut bytes_after: c_ulong = 0;
        let mut prop: *mut c_uchar = std::ptr::null_mut();
        // SAFETY: XGetWindowProperty writes valid out pointers and allocates prop via X11.
        let status = unsafe {
            (self.api.get_window_property)(
                self.display,
                window,
                atom,
                0,
                16384,
                0,
                ANY_PROPERTY_TYPE,
                &mut actual_type,
                &mut actual_format,
                &mut nitems,
                &mut bytes_after,
                &mut prop,
            )
        };
        if status != 0 || prop.is_null() {
            if !prop.is_null() {
                unsafe { (self.api.free)(prop as *mut c_void) };
            }
            return None;
        }
        let unit = match actual_format {
            8 => 1usize,
            16 => 2usize,
            32 => std::mem::size_of::<c_long>(),
            _ => {
                unsafe { (self.api.free)(prop as *mut c_void) };
                return None;
            }
        };
        let byte_len = (nitems as usize).saturating_mul(unit);
        // SAFETY: prop contains byte_len valid bytes allocated by libX11.
        let data = unsafe { std::slice::from_raw_parts(prop, byte_len).to_vec() };
        unsafe { (self.api.free)(prop as *mut c_void) };
        Some((actual_format, data))
    }

    fn get_property_longs(&self, window: c_ulong, atom: c_ulong) -> Vec<c_long> {
        let Some((32, bytes)) = self.get_property_bytes(window, atom) else {
            return Vec::new();
        };
        let step = std::mem::size_of::<c_long>();
        bytes
            .chunks_exact(step)
            .map(|chunk| {
                let mut arr = [0u8; std::mem::size_of::<c_long>()];
                arr.copy_from_slice(chunk);
                c_long::from_ne_bytes(arr)
            })
            .collect()
    }

    fn get_property_string(&self, window: c_ulong, atom: c_ulong) -> String {
        let Some((8, bytes)) = self.get_property_bytes(window, atom) else {
            return String::new();
        };
        let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).trim().to_string()
    }

    fn send_client_message(&self, window: c_ulong, msg_type: c_ulong, data: [c_long; 5]) -> bool {
        LAST_X_ERROR.store(false, Ordering::SeqCst);
        let mut ev = XClientMessageEvent {
            type_: CLIENT_MESSAGE,
            serial: 0,
            send_event: 1,
            display: self.display,
            window,
            message_type: msg_type,
            format: 32,
            data: XClientMessageData { l: data },
        };
        // SAFETY: XClientMessageEvent matches XEvent layout for ClientMessage.
        unsafe {
            let sent = (self.api.send_event)(
                self.display,
                self.root,
                0,
                SUBSTRUCTURE_REDIRECT_MASK | SUBSTRUCTURE_NOTIFY_MASK,
                (&mut ev as *mut XClientMessageEvent) as *mut c_void,
            );
            (self.api.flush)(self.display);
            (self.api.sync)(self.display, 0);
            sent != 0 && !LAST_X_ERROR.load(Ordering::SeqCst)
        }
    }

    fn window_frame(&self, window: c_ulong, extents: FrameExtents) -> Option<Rect> {
        let mut attrs = std::mem::MaybeUninit::<XWindowAttributes>::zeroed();
        LAST_X_ERROR.store(false, Ordering::SeqCst);
        // SAFETY: attrs is valid writable memory.
        let ok =
            unsafe { (self.api.get_window_attributes)(self.display, window, attrs.as_mut_ptr()) };
        if ok == 0 || LAST_X_ERROR.load(Ordering::SeqCst) {
            return None;
        }
        let attrs = unsafe { attrs.assume_init() };
        let mut rx: c_int = 0;
        let mut ry: c_int = 0;
        let mut child: c_ulong = 0;
        // SAFETY: out pointers are valid.
        let translated = unsafe {
            (self.api.translate_coordinates)(
                self.display,
                window,
                self.root,
                0,
                0,
                &mut rx,
                &mut ry,
                &mut child,
            )
        };
        let (cx, cy) = if translated != 0 {
            (rx, ry)
        } else {
            (attrs.x, attrs.y)
        };
        let client = Rect::new(cx, cy, attrs.width.max(0), attrs.height.max(0));
        Some(extents.expand_from_client(client))
    }

    fn supports_ewmh(&self) -> bool {
        let Some(wm_check) = self.atom("_NET_SUPPORTING_WM_CHECK") else {
            return false;
        };
        let Some(client_list) = self.atom("_NET_CLIENT_LIST") else {
            return false;
        };
        let _ = client_list;
        !self.get_property_longs(self.root, wm_check).is_empty()
    }

    fn monitors(&self) -> Vec<MonitorInfo> {
        let default_scale = std::env::var("GDK_SCALE")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(1.0);
        let mut monitors = Command::new("xrandr")
            .arg("--query")
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| parse_xrandr_monitors(&String::from_utf8_lossy(&out.stdout), default_scale))
            .unwrap_or_default();

        if monitors.is_empty() {
            // SAFETY: live display and valid screen index.
            let (w, h) = unsafe {
                (
                    (self.api.display_width)(self.display, self.screen),
                    (self.api.display_height)(self.display, self.screen),
                )
            };
            if w > 0 && h > 0 {
                monitors.push(MonitorInfo {
                    id: "default".to_string(),
                    name: "Default display".to_string(),
                    frame: Rect::new(0, 0, w, h),
                    work_area: Rect::new(0, 0, w, h),
                    scale_factor: default_scale,
                    primary: true,
                });
            }
        }

        if let Some(work_atom) = self.atom("_NET_WORKAREA") {
            let workareas: Vec<u32> = self
                .get_property_longs(self.root, work_atom)
                .into_iter()
                .map(|v| v as u32)
                .collect();
            let desktop_idx = self
                .atom("_NET_CURRENT_DESKTOP")
                .and_then(|a| self.get_property_longs(self.root, a).first().copied())
                .unwrap_or(0)
                .max(0) as usize;
            apply_net_workarea(&mut monitors, &workareas, desktop_idx);
        }
        monitors
    }

    fn frame_extents(&self, window: c_ulong) -> FrameExtents {
        let Some(atom) = self.atom("_NET_FRAME_EXTENTS") else {
            return FrameExtents::default();
        };
        let vals: Vec<u32> = self
            .get_property_longs(window, atom)
            .into_iter()
            .map(|v| v.max(0) as u32)
            .collect();
        FrameExtents::from_cardinals(&vals)
    }

    fn parse_window_id(id: &str) -> Result<c_ulong, String> {
        let trimmed = id.trim();
        let raw = if let Some(hex) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
        {
            c_ulong::from_str_radix(hex, 16)
        } else {
            trimmed.parse::<c_ulong>()
        };
        raw.map_err(|_| "Invalid X11 window identifier.".to_string())
    }
}

impl Drop for X11Session {
    fn drop(&mut self) {
        if !self.display.is_null() {
            // SAFETY: restoring previous error handler and closing display once.
            unsafe {
                if !self.prev_handler.is_null() {
                    let prev: Option<extern "C" fn(*mut c_void, *mut c_void) -> c_int> =
                        std::mem::transmute_copy(&self.prev_handler);
                    let _ = (self.api.set_error_handler)(prev);
                } else {
                    let _ = (self.api.set_error_handler)(None);
                }
                let _ = (self.api.close_display)(self.display);
            }
        }
    }
}

pub struct X11Adapter {
    self_pid: Option<u32>,
}

impl X11Adapter {
    pub fn new(self_pid: Option<u32>) -> Self {
        Self { self_pid }
    }

    pub fn probe_capabilities(&self) -> CapabilityReport {
        match X11Session::open() {
            Ok(session) => capabilities::linux_x11(true, session.supports_ewmh()),
            Err(_) => capabilities::linux_x11(false, false),
        }
    }

    pub fn snapshot(&self) -> Result<WindowSnapshot, String> {
        let session = X11Session::open()?;
        if !session.supports_ewmh() {
            return Err("Running X11 window manager does not support EWMH.".to_string());
        }
        let monitors = session.monitors();
        let list_atom = session
            .atom("_NET_CLIENT_LIST_STACKING")
            .or_else(|| session.atom("_NET_CLIENT_LIST"))
            .ok_or_else(|| "EWMH client list atom unavailable.".to_string())?;
        let mut client_ids = session.get_property_longs(session.root, list_atom);
        // Stacking list is bottom-to-top; reverse so index 0 is most-recently-raised.
        client_ids.reverse();

        let active_id = session
            .atom("_NET_ACTIVE_WINDOW")
            .and_then(|a| session.get_property_longs(session.root, a).first().copied())
            .filter(|v| *v > 0)
            .map(|v| format!("0x{v:x}"));

        let atom_name = session.atom("_NET_WM_NAME");
        let atom_wm_name = session.atom("WM_NAME");
        let atom_class = session.atom("WM_CLASS");
        let atom_pid = session.atom("_NET_WM_PID");
        let atom_state = session.atom("_NET_WM_STATE");
        let atom_hidden = session.atom("_NET_WM_STATE_HIDDEN");
        let atom_fullscreen = session.atom("_NET_WM_STATE_FULLSCREEN");
        let atom_max_v = session.atom("_NET_WM_STATE_MAXIMIZED_VERT");
        let atom_max_h = session.atom("_NET_WM_STATE_MAXIMIZED_HORZ");
        let atom_skip_tb = session.atom("_NET_WM_STATE_SKIP_TASKBAR");
        let atom_type = session.atom("_NET_WM_WINDOW_TYPE");
        let atom_type_normal = session.atom("_NET_WM_WINDOW_TYPE_NORMAL");
        let atom_desktop = session.atom("_NET_WM_DESKTOP");
        let atom_current_desktop = session.atom("_NET_CURRENT_DESKTOP");
        let active_workspace_ids = atom_current_desktop
            .map(|a| {
                let vals: Vec<u32> = session
                    .get_property_longs(session.root, a)
                    .into_iter()
                    .map(|v| v as u32)
                    .collect();
                crate::windows::linux_parse::parse_net_current_desktop(&vals)
            })
            .unwrap_or_default();

        let mut windows = Vec::new();
        for raw_win in client_ids {
            if raw_win <= 0 {
                continue;
            }
            let win = raw_win as c_ulong;
            let id = format!("0x{win:x}");
            let states = atom_state
                .map(|a| session.get_property_longs(win, a))
                .unwrap_or_default();
            let skip_tb = atom_skip_tb.is_some_and(|a| states.contains(&(a as c_long)));
            if skip_tb {
                continue;
            }
            let win_types = atom_type
                .map(|a| session.get_property_longs(win, a))
                .unwrap_or_default();
            let normal = if win_types.is_empty() {
                true
            } else {
                atom_type_normal.is_some_and(|a| win_types.contains(&(a as c_long)))
            };
            let title = atom_name
                .map(|a| session.get_property_string(win, a))
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    atom_wm_name
                        .map(|a| session.get_property_string(win, a))
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or_default();
            let app_name = atom_class
                .and_then(|a| session.get_property_bytes(win, a))
                .map(|(_, bytes)| parse_wm_class(&bytes))
                .unwrap_or_default();
            let pid = atom_pid
                .and_then(|a| session.get_property_longs(win, a).first().copied())
                .filter(|p| *p > 0)
                .map(|p| p as u32);
            let extents = session.frame_extents(win);
            let frame = session.window_frame(win, extents).unwrap_or_default();
            let minimized = atom_hidden.is_some_and(|a| states.contains(&(a as c_long)));
            let fullscreen = atom_fullscreen.is_some_and(|a| states.contains(&(a as c_long)));
            let max_v = atom_max_v.is_some_and(|a| states.contains(&(a as c_long)));
            let max_h = atom_max_h.is_some_and(|a| states.contains(&(a as c_long)));
            let (workspace_ids, on_all_workspaces) = atom_desktop
                .map(|a| {
                    let vals: Vec<u32> = session
                        .get_property_longs(win, a)
                        .into_iter()
                        .map(|v| v as u32)
                        .collect();
                    crate::windows::linux_parse::parse_net_wm_desktop(&vals)
                })
                .unwrap_or_default();
            let active = active_id.as_deref() == Some(id.as_str());
            let is_self = self.self_pid.is_some() && pid == self.self_pid;

            let matched_monitor = crate::windows::geometry::select_monitor_for_window(
                &WindowInfo {
                    id: id.clone(),
                    pid,
                    app_name: app_name.clone(),
                    title: title.clone(),
                    frame,
                    monitor_id: String::new(),
                    minimized,
                    maximized: max_v && max_h,
                    active,
                    normal,
                    resizable: true,
                    closable: true,
                    minimizable: true,
                    is_self,
                    app_id: None,
                    workspace_ids: workspace_ids.clone(),
                    on_all_workspaces,
                    hidden: false,
                    fullscreen,
                    window_kind: None,
                    display_name: None,
                },
                &monitors,
            );
            let monitor_id = matched_monitor
                .map(|m| m.id.clone())
                .unwrap_or_default();
            let display_name = matched_monitor
                .map(|m| m.name.clone())
                .filter(|n| !n.trim().is_empty());

            windows.push(WindowInfo {
                id,
                pid,
                app_name,
                title,
                frame,
                monitor_id,
                minimized,
                maximized: max_v && max_h,
                active,
                normal,
                resizable: true,
                closable: true,
                minimizable: true,
                is_self,
                app_id: None,
                workspace_ids,
                on_all_workspaces,
                hidden: false,
                fullscreen,
                window_kind: None,
                display_name,
            });
        }

        Ok(WindowSnapshot {
            windows,
            monitors,
            active_window_id: active_id,
            self_pid: self.self_pid,
            self_window_ids: Vec::new(),
            physical_coordinates: true,
            active_workspace_ids,
            active_monitor_id: None,
        })
    }

    pub fn apply_plan(&self, plan: &WindowCommandPlan) -> Result<(), String> {
        let session = X11Session::open()?;
        let win = X11Session::parse_window_id(plan.window_id())?;
        let state_atom = session
            .atom("_NET_WM_STATE")
            .ok_or_else(|| "EWMH _NET_WM_STATE unavailable.".to_string())?;
        let max_v = session.atom("_NET_WM_STATE_MAXIMIZED_VERT");
        let max_h = session.atom("_NET_WM_STATE_MAXIMIZED_HORZ");

        let focus = || -> Result<(), String> {
            let atom = session
                .atom("_NET_ACTIVE_WINDOW")
                .ok_or_else(|| "_NET_ACTIVE_WINDOW unavailable.".to_string())?;
            if session.send_client_message(win, atom, [2, 0, 0, 0, 0]) {
                Ok(())
            } else {
                Err("X11 refused to focus the window (it may have closed).".to_string())
            }
        };

        let set_maximized = |add: bool| -> Result<(), String> {
            let (Some(v), Some(h)) = (max_v, max_h) else {
                return Err("EWMH maximize atoms unavailable.".to_string());
            };
            let op = if add {
                NET_WM_STATE_ADD
            } else {
                NET_WM_STATE_REMOVE
            };
            if session.send_client_message(win, state_atom, [op, v as c_long, h as c_long, 2, 0]) {
                Ok(())
            } else {
                Err("X11 refused to update maximize state.".to_string())
            }
        };

        match plan {
            WindowCommandPlan::Focus { .. } => focus(),
            WindowCommandPlan::Minimize { .. } => {
                LAST_X_ERROR.store(false, Ordering::SeqCst);
                // SAFETY: display is live; window error is trapped by x_error_handler.
                let ok = unsafe {
                    let sent = (session.api.iconify_window)(session.display, win, session.screen);
                    (session.api.flush)(session.display);
                    (session.api.sync)(session.display, 0);
                    sent != 0 && !LAST_X_ERROR.load(Ordering::SeqCst)
                };
                if ok {
                    Ok(())
                } else {
                    Err("X11 could not minimize the window (it may have closed).".to_string())
                }
            }
            WindowCommandPlan::Close { .. } => {
                let atom = session
                    .atom("_NET_CLOSE_WINDOW")
                    .ok_or_else(|| "_NET_CLOSE_WINDOW unavailable.".to_string())?;
                if session.send_client_message(win, atom, [0, 2, 0, 0, 0]) {
                    Ok(())
                } else {
                    Err("X11 could not close the window (it may have closed).".to_string())
                }
            }
            WindowCommandPlan::Maximize { unminimize, .. } => {
                if *unminimize {
                    let _ = focus();
                }
                set_maximized(true)
            }
            WindowCommandPlan::MoveResize {
                target_frame,
                unmaximize,
                unminimize,
                ..
            }
            | WindowCommandPlan::Restore {
                target_frame,
                unmaximize,
                unminimize,
                ..
            } => {
                if *unminimize {
                    let _ = focus();
                }
                if *unmaximize {
                    let _ = set_maximized(false);
                }
                let extents = session.frame_extents(win);
                let client = extents.inset_to_client(*target_frame);
                let atom = session
                    .atom("_NET_MOVERESIZE_WINDOW")
                    .ok_or_else(|| "_NET_MOVERESIZE_WINDOW unavailable.".to_string())?;
                // Flags: StaticGravity(10) | X(1<<8) | Y(1<<9) | W(1<<10) | H(1<<11) | source=2(<<12).
                let flags: c_long = 10 | (0x0F << 8) | (2 << 12);
                if session.send_client_message(
                    win,
                    atom,
                    [
                        flags,
                        client.x as c_long,
                        client.y as c_long,
                        client.width as c_long,
                        client.height as c_long,
                    ],
                ) {
                    Ok(())
                } else {
                    Err("X11 could not move or resize the window (it may have closed).".to_string())
                }
            }
        }
    }
}
