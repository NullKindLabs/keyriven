// Optional, opt-in GNOME Shell extension (45-50 ESM) exposing a minimal
// local session DBus bridge (v1 compatible + v2 live-preview switcher) for
// Keyriven window management on Wayland.
//
// Privacy: window titles and live previews stay strictly local in memory and
// are never logged, persisted, or transmitted.
// Safety: never enables Unsafe Mode or org.gnome.Shell.Eval.

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {AltTabBindingManager} from './bindings.js';
import {SwitcherController} from './switcher.js';

const BRIDGE_VERSION = '0.2.0';
const BUS_NAME = 'io.github.prakhar-1005.keyriven.WindowBridge';
const OBJECT_PATH = '/io/github/prakhar_1005/keyriven/WindowBridge';

const IFACE_XML = `
<node>
  <interface name="io.github.prakhar_1005.keyriven.WindowBridge">
    <method name="Ping">
      <arg type="b" direction="out" name="ok"/>
      <arg type="s" direction="out" name="version"/>
    </method>
    <method name="ListWindows">
      <arg type="s" direction="out" name="json"/>
    </method>
    <method name="ListMonitors">
      <arg type="s" direction="out" name="json"/>
    </method>
    <method name="FocusWindow">
      <arg type="s" direction="in" name="id"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="MinimizeWindow">
      <arg type="s" direction="in" name="id"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="CloseWindow">
      <arg type="s" direction="in" name="id"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="MoveResizeWindow">
      <arg type="s" direction="in" name="id"/>
      <arg type="i" direction="in" name="x"/>
      <arg type="i" direction="in" name="y"/>
      <arg type="i" direction="in" name="width"/>
      <arg type="i" direction="in" name="height"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="MaximizeWindow">
      <arg type="s" direction="in" name="id"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="UnmaximizeWindow">
      <arg type="s" direction="in" name="id"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="GetCapabilities">
      <arg type="s" direction="out" name="json"/>
    </method>
    <method name="GetSwitcherSnapshot">
      <arg type="s" direction="out" name="json"/>
    </method>
    <method name="ConfigureSwitcher">
      <arg type="s" direction="in" name="configJson"/>
      <arg type="s" direction="out" name="json"/>
    </method>
    <method name="BeginSwitcher">
      <arg type="b" direction="in" name="reverse"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="CancelSwitcher">
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="GetSwitcherStatus">
      <arg type="s" direction="out" name="json"/>
    </method>
  </interface>
</node>
`;

function windowId(metaWin) {
    return String(metaWin.get_stable_sequence());
}

function isNormalWindow(metaWin) {
    const type = metaWin.get_window_type();
    return type === Meta.WindowType.NORMAL && !metaWin.is_skip_taskbar();
}

function findWindow(id) {
    const actors = global.get_window_actors();
    for (const actor of actors) {
        const metaWin = actor.get_meta_window();
        if (metaWin && isNormalWindow(metaWin) && windowId(metaWin) === id)
            return metaWin;
    }
    return null;
}

function collectMonitorData() {
    const monitors = Main.layoutManager.monitors || [];
    const primaryIndex = Main.layoutManager.primaryIndex;
    return monitors.map((mon, idx) => {
        const work = Main.layoutManager.getWorkAreaForMonitor(idx);
        const scale = typeof mon.geometry_scale === 'number' && mon.geometry_scale > 0
            ? mon.geometry_scale
            : 1.0;
        return {
            id: String(idx),
            name: mon.connector || `Monitor ${idx + 1}`,
            frame: {
                x: Math.round(mon.x),
                y: Math.round(mon.y),
                width: Math.round(mon.width),
                height: Math.round(mon.height),
            },
            workArea: {
                x: Math.round(work.x),
                y: Math.round(work.y),
                width: Math.round(work.width),
                height: Math.round(work.height),
            },
            scaleFactor: scale,
            primary: idx === primaryIndex,
        };
    });
}

function isMaximized(win) {
    if (typeof win.is_maximized === 'function')
        return Boolean(win.is_maximized());
    return win.get_maximized() === Meta.MaximizeFlags.BOTH;
}

function hasAnyMaximized(win) {
    if (typeof win.is_maximized === 'function')
        return Boolean(win.is_maximized());
    return Boolean(win.get_maximized());
}

function maximizeWindow(win) {
    if (typeof win.is_maximized === 'function')
        win.maximize();
    else
        win.maximize(Meta.MaximizeFlags.BOTH);
}

function unmaximizeWindow(win) {
    if (typeof win.is_maximized === 'function')
        win.unmaximize();
    else
        win.unmaximize(Meta.MaximizeFlags.BOTH);
}

const SELF_APP_IDS = [
    'keyriven',
    'io.github.prakhar-1005.keyriven',
    'io.github.prakhar-1005.keyriven.desktop',
];

function isKeyrivenApp(entry) {
    const appName = (entry.appName || '').toLowerCase();
    const appId = (entry.appId || '').toLowerCase();
    const wmClass = (entry._wmClass || '').toLowerCase();
    return SELF_APP_IDS.some(id => appName === id || appId === id || wmClass === id);
}

function matchesExclusion(entry, filterConfig) {
    if (isKeyrivenApp(entry))
        return true;
    if (!filterConfig)
        return false;
    if (typeof filterConfig.selfPid === 'number' && filterConfig.selfPid > 0 && entry.pid === filterConfig.selfPid)
        return true;
    if (Array.isArray(filterConfig.selfPids) && entry.pid > 0 && filterConfig.selfPids.includes(entry.pid))
        return true;
    const excluded = Array.isArray(filterConfig.excludedApps) ? filterConfig.excludedApps : [];
    if (excluded.length === 0)
        return false;
    const appName = (entry.appName || '').toLowerCase();
    const appId = (entry.appId || '').toLowerCase();
    const wmClass = (entry._wmClass || '').toLowerCase();
    return excluded.some(raw => {
        const pat = String(raw || '').trim().toLowerCase();
        if (!pat)
            return false;
        return appName === pat || appId === pat || wmClass === pat;
    });
}

function collectWindowEntries(filterConfig = null) {
    const tracker = Shell.WindowTracker.get_default();
    const focused = global.display.get_focus_window();
    const tabOrder = global.display.get_tab_list(Meta.TabList.NORMAL, null);
    const rank = new Map();
    tabOrder.forEach((win, idx) => rank.set(windowId(win), idx));
    const monitors = collectMonitorData();
    const monitorNames = new Map(monitors.map(m => [m.id, m.name]));

    const entries = [];
    for (const actor of global.get_window_actors()) {
        const win = actor.get_meta_window();
        if (!win || !isNormalWindow(win))
            continue;
        const rect = win.get_frame_rect();
        const app = tracker.get_window_app(win);
        const wmClass = win.get_wm_class() || '';
        const appName = app ? app.get_name() : wmClass;
        const appId = app ? (app.get_id() || null) : null;
        const id = windowId(win);
        const pid = win.get_pid();
        const maximized = isMaximized(win);
        const monitorId = String(win.get_monitor());
        const onAllWorkspaces = Boolean(win.is_on_all_workspaces && win.is_on_all_workspaces());
        const ws = win.get_workspace();
        const wsIndex = (!onAllWorkspaces && ws) ? ws.index() : null;
        const fullscreen = Boolean(win.is_fullscreen && win.is_fullscreen());
        const entry = {
            id,
            pid: pid > 0 ? pid : null,
            appName: appName || '',
            appId,
            title: win.get_title() || '',
            frame: {
                x: Math.round(rect.x),
                y: Math.round(rect.y),
                width: Math.round(rect.width),
                height: Math.round(rect.height),
            },
            monitorId,
            displayName: monitorNames.get(monitorId) || `Monitor ${Number(monitorId) + 1}`,
            workspaceIds: wsIndex !== null ? [String(wsIndex)] : [],
            workspaceLabel: wsIndex !== null ? `WS ${wsIndex + 1}` : null,
            onAllWorkspaces,
            hidden: false,
            fullscreen,
            windowKind: 'standard',
            minimized: Boolean(win.minimized),
            maximized,
            active: Boolean(focused && windowId(focused) === id),
            normal: true,
            resizable: Boolean(win.allows_resize()),
            closable: Boolean(win.can_close()),
            minimizable: Boolean(win.can_minimize()),
            isSelf: false,
            actor,
            metaWindow: win,
            _wmClass: wmClass,
            _rank: rank.has(id) ? rank.get(id) : 10000,
        };
        if (matchesExclusion(entry, filterConfig))
            continue;
        entries.push(entry);
    }
    entries.sort((a, b) => a._rank - b._rank);
    return entries;
}

class BridgeService {
    constructor(bindings, switcher, getFilterConfig) {
        this._bindings = bindings;
        this._switcher = switcher;
        this._getFilterConfig = getFilterConfig;
        this._filterConfig = {};
    }

    setFilterConfig(cfg) {
        this._filterConfig = cfg || {};
    }

    Ping() {
        return [true, BRIDGE_VERSION];
    }

    GetCapabilities() {
        return JSON.stringify({
            version: BRIDGE_VERSION,
            apiLevel: 2,
            thumbnails: true,
            icons: true,
            workspaces: true,
            overlayHud: true,
            optInAltTab: true,
            altTabTakeover: this._bindings.getStatus(),
        });
    }

    GetSwitcherSnapshot() {
        const monitors = collectMonitorData();
        const entries = collectWindowEntries(this._getFilterConfig());
        const activeWs = global.workspace_manager.get_active_workspace();
        const activeMonitorIdx = Main.layoutManager.currentIndex;
        const windows = entries.map(({actor, metaWindow, workspaceLabel, _wmClass, _rank, ...rest}) => rest);
        const activeWin = windows.find(w => w.active);
        return JSON.stringify({
            windows,
            monitors,
            activeWindowId: activeWin ? activeWin.id : null,
            activeWorkspaceIds: activeWs ? [String(activeWs.index())] : [],
            activeMonitorId: typeof activeMonitorIdx === 'number' ? String(activeMonitorIdx) : null,
            physicalCoordinates: false,
        });
    }

    ConfigureSwitcherAsync([configJson], invocation) {
        const reply = payload => {
            invocation.return_value(new GLib.Variant('(s)', [JSON.stringify(payload)]));
        };
        try {
            const parsed = JSON.parse(configJson || '{}');
            this._switcher.configure(parsed);
            if (typeof parsed.selfPid === 'number' || Array.isArray(parsed.selfPids) || Array.isArray(parsed.excludedApps)) {
                this._filterConfig = {
                    ...this._filterConfig,
                    ...(typeof parsed.selfPid === 'number' ? {selfPid: parsed.selfPid} : {}),
                    ...(Array.isArray(parsed.selfPids) ? {selfPids: parsed.selfPids} : {}),
                    ...(Array.isArray(parsed.excludedApps) ? {excludedApps: parsed.excludedApps} : {}),
                };
            }
            if (parsed.optInAltTabLinux === true) {
                let replied = false;
                this._bindings.enableTakeover(bindingResult => {
                    if (replied)
                        return;
                    replied = true;
                    if (bindingResult && bindingResult.ok === false)
                        reply({ok: false, error: bindingResult.error || 'Alt+Tab takeover failed.', altTabTakeover: bindingResult});
                    else
                        reply({ok: true, altTabTakeover: bindingResult});
                });
                return;
            }
            let bindingResult = this._bindings.getStatus();
            if (parsed.optInAltTabLinux === false)
                bindingResult = this._bindings.restore();
            if (bindingResult && bindingResult.ok === false)
                reply({ok: false, error: bindingResult.error || 'Alt+Tab takeover failed.', altTabTakeover: bindingResult});
            else
                reply({ok: true, altTabTakeover: bindingResult});
        } catch (err) {
            reply({ok: false, error: String(err)});
        }
    }

    BeginSwitcher(reverse) {
        return this._switcher.begin(Boolean(reverse), 'configured');
    }

    CancelSwitcher() {
        this._switcher.cancel();
        return true;
    }

    GetSwitcherStatus() {
        return JSON.stringify({
            active: this._switcher.isActive,
            altTabTakeover: this._bindings.getStatus(),
            recoveryError: this._recoveryError || null,
        });
    }

    ListWindows() {
        const entries = collectWindowEntries();
        const cleaned = entries.map(({actor, metaWindow, workspaceLabel, _wmClass, _rank, ...rest}) => rest);
        return JSON.stringify(cleaned);
    }

    ListMonitors() {
        return JSON.stringify(collectMonitorData());
    }

    FocusWindow(id) {
        const win = findWindow(id);
        if (!win)
            return false;
        const ws = win.get_workspace();
        if (ws && ws !== global.workspace_manager.get_active_workspace())
            ws.activate(global.get_current_time());
        if (win.minimized)
            win.unminimize();
        win.activate(global.get_current_time());
        return true;
    }

    MinimizeWindow(id) {
        const win = findWindow(id);
        if (!win || !win.can_minimize())
            return false;
        win.minimize();
        return true;
    }

    CloseWindow(id) {
        const win = findWindow(id);
        if (!win || !win.can_close())
            return false;
        win.delete(global.get_current_time());
        return true;
    }

    MoveResizeWindow(id, x, y, width, height) {
        const win = findWindow(id);
        if (!win || width <= 0 || height <= 0)
            return false;
        if (hasAnyMaximized(win))
            unmaximizeWindow(win);
        if (win.minimized)
            win.unminimize();
        win.move_resize_frame(true, x, y, width, height);
        return true;
    }

    MaximizeWindow(id) {
        const win = findWindow(id);
        if (!win || !win.can_maximize())
            return false;
        if (win.minimized)
            win.unminimize();
        maximizeWindow(win);
        return true;
    }

    UnmaximizeWindow(id) {
        const win = findWindow(id);
        if (!win)
            return false;
        unmaximizeWindow(win);
        return true;
    }
}

export default class KeyrivenWindowBridgeExtension extends Extension {
    enable() {
        this._switcher = new SwitcherController(cfg => {
            const entries = collectWindowEntries(cfg);
            return entries.filter(e => {
                if (cfg.includeMinimized === false && e.minimized)
                    return false;
                if (cfg.includeHidden === false && e.hidden)
                    return false;
                if (cfg.includeFullscreen === false && e.fullscreen)
                    return false;
                return true;
            });
        });
        this._bindings = new AltTabBindingManager((reverse, modifierKind) => {
            this._switcher?.begin(reverse, modifierKind);
        });
        // Reconcile any stale Alt+Tab recovery journal from an unclean shutdown.
        const recovery = this._bindings.recoverStaleJournal();
        this._recoveryError = (recovery && recovery.ok === false)
            ? (recovery.error || 'Failed to recover stale Alt+Tab recovery journal.')
            : null;
        this._service = new BridgeService(
            this._bindings,
            this._switcher,
            () => this._service?._filterConfig || {},
        );
        this._service._recoveryError = this._recoveryError;
        this._dbus = Gio.DBusExportedObject.wrapJSObject(IFACE_XML, this._service);
        this._dbus.export(Gio.DBus.session, OBJECT_PATH);
        this._ownerId = Gio.bus_own_name_on_connection(
            Gio.DBus.session,
            BUS_NAME,
            Gio.BusNameOwnerFlags.NONE,
            null,
            null,
        );
    }

    disable() {
        if (this._switcher) {
            this._switcher.destroy();
            this._switcher = null;
        }
        if (this._bindings) {
            this._bindings.restore();
            this._bindings = null;
        }
        if (this._ownerId) {
            Gio.bus_unown_name(this._ownerId);
            this._ownerId = null;
        }
        if (this._dbus) {
            this._dbus.unexport();
            this._dbus = null;
        }
        this._service = null;
    }
}
