// Interactive modal switcher session controller for GNOME Shell.
// Keeps one stable modal root actor for the entire session, preserves 0ms
// showDelayMs, tracks the exact initiating modifier mask, verifies pushModal
// success with full cleanup on failure, and advances selection when minimizing
// so modifier release does not immediately undo minimize.

import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';
import Shell from 'gi://Shell';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {SwitcherView} from './switcherView.js';

function modifierMaskForKind(kind) {
    switch (kind) {
    case 'ctrl':
        return Clutter.ModifierType.CONTROL_MASK;
    case 'super':
        return Clutter.ModifierType.SUPER_MASK | Clutter.ModifierType.MOD4_MASK;
    case 'alt':
    default:
        return Clutter.ModifierType.MOD1_MASK;
    }
}

function parseAcceleratorModifierMask(accelerator) {
    if (typeof accelerator !== 'string' || accelerator.trim().length === 0)
        return null;
    const lower = accelerator.toLowerCase();
    let mask = 0;
    if (lower.includes('<super>') || lower.includes('<mod4>') || lower.includes('super+'))
        mask |= Clutter.ModifierType.SUPER_MASK | Clutter.ModifierType.MOD4_MASK;
    if (lower.includes('<ctrl>') || lower.includes('<control>') || lower.includes('<primary>') || lower.includes('ctrl+'))
        mask |= Clutter.ModifierType.CONTROL_MASK;
    if (lower.includes('<alt>') || lower.includes('<mod1>') || lower.includes('alt+'))
        mask |= Clutter.ModifierType.MOD1_MASK;
    return mask > 0 ? mask : null;
}

function maskMatchesKeySymbol(symbol, mask) {
    if (!mask)
        return false;
    if ((mask & Clutter.ModifierType.CONTROL_MASK) !== 0 &&
        (symbol === Clutter.KEY_Control_L || symbol === Clutter.KEY_Control_R))
        return true;
    if ((mask & (Clutter.ModifierType.SUPER_MASK | Clutter.ModifierType.MOD4_MASK)) !== 0 &&
        (symbol === Clutter.KEY_Super_L || symbol === Clutter.KEY_Super_R))
        return true;
    if ((mask & Clutter.ModifierType.MOD1_MASK) !== 0 &&
        (symbol === Clutter.KEY_Alt_L || symbol === Clutter.KEY_Alt_R))
        return true;
    return false;
}

export class SwitcherController {
    constructor(collectEntriesFn) {
        this._collectEntries = collectEntriesFn;
        this._active = false;
        this._entries = [];
        this._selectedIndex = 0;
        this._view = null;
        this._grab = null;
        this._signalIds = [];
        this._showTimeoutId = 0;
        this._modifierKind = 'alt';
        this._holdMask = Clutter.ModifierType.MOD1_MASK;
        this._config = {
            layout: 'grid',
            showPreviews: true,
            showDisplayBadges: true,
            showDelayMs: 80,
            includeHidden: true,
            includeFullscreen: true,
            includeMinimized: true,
            holdMask: 0,
            accelerator: null,
        };
    }

    get isActive() {
        return this._active;
    }

    configure(partial) {
        if (!partial || typeof partial !== 'object')
            return;
        this._config = {...this._config, ...partial};
    }

    _resolveHoldMask(modifierKind) {
        if (typeof modifierKind === 'string' && modifierKind.length > 0 && modifierKind !== 'configured')
            return modifierMaskForKind(modifierKind);
        if (typeof this._config.holdMask === 'number' && this._config.holdMask > 0)
            return this._config.holdMask;
        const parsedMask = parseAcceleratorModifierMask(this._config.accelerator);
        if (parsedMask)
            return parsedMask;
        return modifierMaskForKind(modifierKind || 'alt');
    }

    begin(reverse = false, modifierKind = 'alt') {
        if (this._active) {
            this.step(reverse);
            return true;
        }

        const entries = this._collectEntries(this._config);
        if (!entries || entries.length === 0)
            return false;

        this._entries = entries;
        this._modifierKind = modifierKind || 'alt';
        this._holdMask = this._resolveHoldMask(modifierKind);
        this._active = true;
        if (entries.length === 1)
            this._selectedIndex = 0;
        else if (reverse)
            this._selectedIndex = entries.length - 1;
        else
            this._selectedIndex = 1;

        try {
            this._view = new SwitcherView(this._config, {
                onActivate: index => {
                    this._selectedIndex = index;
                    this._commit();
                },
            });
            const actor = this._view.build(this._entries, this._selectedIndex);
            const grab = Main.pushModal(actor, {actionMode: Shell.ActionMode.POPUP});
            if (!grab)
                throw new Error('Main.pushModal failed to acquire modal grab.');
            this._grab = grab;

            // Verify keyboard grab when supported (preserve GNOME 50 compatibility if API differs).
            if (typeof grab.get_seat_state === 'function' && Clutter.GrabState?.KEYBOARD !== undefined) {
                const seatState = grab.get_seat_state();
                if ((seatState & Clutter.GrabState.KEYBOARD) === 0) {
                    try {
                        Main.popModal(grab);
                    } catch (_e) {
                        // ignore
                    }
                    this._grab = null;
                    throw new Error('Main.pushModal did not acquire keyboard grab.');
                }
            }

            const keyPressId = actor.connect('key-press-event', (_obj, event) => this._onKeyPress(event));
            const keyReleaseId = actor.connect('key-release-event', (_obj, event) => this._onKeyRelease(event));
            this._signalIds.push({obj: actor, id: keyPressId});
            this._signalIds.push({obj: actor, id: keyReleaseId});

            // Preserve explicit 0ms delay (do NOT treat 0 as falsy).
            const rawDelay = Number(this._config.showDelayMs);
            const delay = Number.isFinite(rawDelay) ? Math.max(0, Math.min(1000, rawDelay)) : 80;
            if (delay > 0) {
                actor.opacity = 0;
                this._showTimeoutId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, delay, () => {
                    this._showTimeoutId = 0;
                    if (this._active && actor)
                        actor.opacity = 255;
                    return GLib.SOURCE_REMOVE;
                });
            } else {
                actor.opacity = 255;
            }

            // Handle immediate release that raced before modal grab completed.
            const [, , mods] = global.get_pointer();
            if ((mods & this._holdMask) === 0) {
                this._commit();
                return true;
            }

            return true;
        } catch (_err) {
            this._teardown();
            return false;
        }
    }

    step(reverse = false) {
        if (!this._active || this._entries.length === 0)
            return;
        const len = this._entries.length;
        this._selectedIndex = reverse
            ? (this._selectedIndex + len - 1) % len
            : (this._selectedIndex + 1) % len;
        this._view?.updateSelection(this._selectedIndex);
    }

    cancel() {
        this._teardown();
    }

    _navigate(direction) {
        const len = this._entries.length;
        if (len === 0)
            return;
        const cols = Math.max(1, Math.min(this._view?.columnCount || 1, len));
        const cur = this._selectedIndex;
        if (direction === 'left')
            this._selectedIndex = (cur + len - 1) % len;
        else if (direction === 'right')
            this._selectedIndex = (cur + 1) % len;
        else if (direction === 'up') {
            if (cur >= cols)
                this._selectedIndex = cur - cols;
            else {
                const col = cur % cols;
                const lastRowStart = Math.floor((len - 1) / cols) * cols;
                const candidate = lastRowStart + col;
                this._selectedIndex = candidate < len ? candidate : Math.max(0, lastRowStart - cols + col);
            }
        } else if (direction === 'down') {
            this._selectedIndex = (cur + cols < len) ? (cur + cols) : (cur % cols);
        }
        this._view?.updateSelection(this._selectedIndex);
    }

    _onKeyPress(event) {
        const symbol = event.get_key_symbol();
        const state = event.get_state();
        const shift = (state & Clutter.ModifierType.SHIFT_MASK) !== 0;

        if (symbol === Clutter.KEY_Escape) {
            this.cancel();
            return Clutter.EVENT_STOP;
        }
        if (symbol === Clutter.KEY_Return || symbol === Clutter.KEY_KP_Enter) {
            this._commit();
            return Clutter.EVENT_STOP;
        }
        if (symbol === Clutter.KEY_Tab || symbol === Clutter.KEY_ISO_Left_Tab) {
            this.step(shift || symbol === Clutter.KEY_ISO_Left_Tab);
            return Clutter.EVENT_STOP;
        }
        if (symbol === Clutter.KEY_Left) {
            this._navigate('left');
            return Clutter.EVENT_STOP;
        }
        if (symbol === Clutter.KEY_Right) {
            this._navigate('right');
            return Clutter.EVENT_STOP;
        }
        if (symbol === Clutter.KEY_Up) {
            this._navigate('up');
            return Clutter.EVENT_STOP;
        }
        if (symbol === Clutter.KEY_Down) {
            this._navigate('down');
            return Clutter.EVENT_STOP;
        }
        if (symbol === Clutter.KEY_w || symbol === Clutter.KEY_W) {
            this._closeSelected();
            return Clutter.EVENT_STOP;
        }
        if (symbol === Clutter.KEY_m || symbol === Clutter.KEY_M) {
            this._minimizeSelected();
            return Clutter.EVENT_STOP;
        }
        return Clutter.EVENT_PROPAGATE;
    }

    _onKeyRelease(event) {
        const symbol = event.get_key_symbol();
        if (maskMatchesKeySymbol(symbol, this._holdMask)) {
            this._commit();
            return Clutter.EVENT_STOP;
        }
        return Clutter.EVENT_PROPAGATE;
    }

    _closeSelected() {
        const entry = this._entries[this._selectedIndex];
        if (entry?.metaWindow && entry.metaWindow.can_close()) {
            entry.metaWindow.delete(global.get_current_time());
            this._entries.splice(this._selectedIndex, 1);
            if (this._entries.length === 0)
                this._teardown();
            else {
                this._selectedIndex = Math.min(this._selectedIndex, this._entries.length - 1);
                this._view?.build(this._entries, this._selectedIndex);
            }
        }
    }

    _minimizeSelected() {
        const entry = this._entries[this._selectedIndex];
        if (!entry?.metaWindow || !entry.metaWindow.can_minimize())
            return;
        entry.metaWindow.minimize();
        entry.minimized = true;

        // Advance selection to the next non-minimized candidate so releasing
        // the modifier does not immediately undo minimize and re-activate it.
        const len = this._entries.length;
        let nextIdx = -1;
        for (let step = 1; step < len; step++) {
            const candidate = (this._selectedIndex + step) % len;
            if (!this._entries[candidate].minimized) {
                nextIdx = candidate;
                break;
            }
        }
        if (nextIdx >= 0) {
            this._selectedIndex = nextIdx;
            this._view?.updateSelection(this._selectedIndex);
        } else {
            this._teardown();
        }
    }

    _commit() {
        const entry = this._entries[this._selectedIndex];
        this._teardown();
        const win = entry?.metaWindow;
        if (!win)
            return;
        try {
            const ws = win.get_workspace();
            if (ws && ws !== global.workspace_manager.get_active_workspace())
                ws.activate(global.get_current_time());
            if (win.minimized)
                win.unminimize();
            win.activate(global.get_current_time());
        } catch (_e) {
            // window may have closed right before commit
        }
    }

    _teardown() {
        this._active = false;
        if (this._showTimeoutId) {
            GLib.source_remove(this._showTimeoutId);
            this._showTimeoutId = 0;
        }
        for (const sig of this._signalIds) {
            try {
                sig.obj.disconnect(sig.id);
            } catch (_e) {
                // ignore already-destroyed actors
            }
        }
        this._signalIds = [];
        if (this._grab) {
            try {
                Main.popModal(this._grab);
            } catch (_e) {
                // ignore modal teardown errors
            }
            this._grab = null;
        }
        if (this._view) {
            this._view.destroy();
            this._view = null;
        }
        this._entries = [];
        this._selectedIndex = 0;
    }

    destroy() {
        this._teardown();
    }
}
