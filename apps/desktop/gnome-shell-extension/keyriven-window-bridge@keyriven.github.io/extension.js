// Optional, opt-in GNOME Shell extension (45-50 ESM) exposing a minimal
// local session DBus bridge for Keyriven window management on Wayland.
//
// Privacy: window titles are returned only to local session-bus callers
// invoking ListWindows and are never logged, persisted, or sent anywhere.
// Safety: never enables Unsafe Mode or org.gnome.Shell.Eval.

import Gio from 'gi://Gio';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const BRIDGE_VERSION = '0.1.0';
const BUS_NAME = 'io.github.prakhar-1005.keyriven.WindowBridge';
const OBJECT_PATH = '/io/github/prakhar-1005/keyriven/WindowBridge';

const IFACE_XML = `
<node>
  <interface name="io.github.prakhar-1005.keyriven.WindowBridge">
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

class BridgeService {
    Ping() {
        return [true, BRIDGE_VERSION];
    }

    ListWindows() {
        const tracker = Shell.WindowTracker.get_default();
        const focused = global.display.get_focus_window();
        const tabOrder = global.display.get_tab_list(Meta.TabList.NORMAL, null);
        const rank = new Map();
        tabOrder.forEach((win, idx) => rank.set(windowId(win), idx));

        const items = [];
        for (const actor of global.get_window_actors()) {
            const win = actor.get_meta_window();
            if (!win || !isNormalWindow(win))
                continue;
            const rect = win.get_frame_rect();
            const app = tracker.get_window_app(win);
            const appName = app ? app.get_name() : (win.get_wm_class() || '');
            const id = windowId(win);
            const pid = win.get_pid();
            const maximized = win.get_maximized() === Meta.MaximizeFlags.BOTH;
            items.push({
                id,
                pid: pid > 0 ? pid : null,
                appName: appName || '',
                title: win.get_title() || '',
                frame: {
                    x: Math.round(rect.x),
                    y: Math.round(rect.y),
                    width: Math.round(rect.width),
                    height: Math.round(rect.height),
                },
                monitorId: String(win.get_monitor()),
                minimized: Boolean(win.minimized),
                maximized,
                active: Boolean(focused && windowId(focused) === id),
                normal: true,
                resizable: Boolean(win.allows_resize()),
                closable: Boolean(win.can_close()),
                minimizable: Boolean(win.can_minimize()),
                isSelf: false,
                _rank: rank.has(id) ? rank.get(id) : 10000,
            });
        }
        items.sort((a, b) => a._rank - b._rank);
        const cleaned = items.map(({_rank, ...rest}) => rest);
        return JSON.stringify(cleaned);
    }

    ListMonitors() {
        const monitors = Main.layoutManager.monitors || [];
        const primaryIndex = Main.layoutManager.primaryIndex;
        const result = monitors.map((mon, idx) => {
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
        return JSON.stringify(result);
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
        if (win.get_maximized())
            win.unmaximize(Meta.MaximizeFlags.BOTH);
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
        win.maximize(Meta.MaximizeFlags.BOTH);
        return true;
    }

    UnmaximizeWindow(id) {
        const win = findWindow(id);
        if (!win)
            return false;
        win.unmaximize(Meta.MaximizeFlags.BOTH);
        return true;
    }
}

export default class KeyrivenWindowBridgeExtension extends Extension {
    enable() {
        this._service = new BridgeService();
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
