// Reversible opt-in Alt+Tab takeover helper for GNOME Shell (45-50 ESM).
//
// Only modifies org.gnome.desktop.wm.keybindings keys explicitly associated
// with Alt+Tab when opt-in takeover is enabled. Persists a minimal recovery
// journal (binding keys + removed accelerators + schema name only — zero
// window titles or user data) with mode 0600 before mutating any key, merges
// only removed accelerators back on restore so unrelated user edits survive,
// and uses global.display.grab_accelerator so no compiled GSettings schema is
// required.

import GLib from 'gi://GLib';
import Gio from 'gi://Gio';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const WM_KEYBINDINGS_SCHEMA = 'org.gnome.desktop.wm.keybindings';
const JOURNAL_VERSION = 1;
const ALT_TAB_KEYS = [
    'switch-applications',
    'switch-applications-backward',
    'switch-windows',
    'switch-windows-backward',
];

const MODIFIER_ALIASES = new Map([
    ['alt', 'alt'],
    ['mod1', 'alt'],
    ['ctrl', 'ctrl'],
    ['control', 'ctrl'],
    ['primary', 'ctrl'],
    ['shift', 'shift'],
    ['super', 'super'],
    ['mod4', 'super'],
    ['meta', 'meta'],
    ['hyper', 'hyper'],
    ['mod2', 'mod2'],
    ['mod3', 'mod3'],
    ['mod5', 'mod5'],
]);

export function parseAccelerator(accel) {
    if (typeof accel !== 'string')
        return null;
    const trimmed = accel.trim();
    if (trimmed.length === 0)
        return null;

    const modifiers = new Set();
    let rest = trimmed;
    while (rest.startsWith('<')) {
        const closeIdx = rest.indexOf('>');
        if (closeIdx <= 1)
            return null;
        const rawMod = rest.slice(1, closeIdx).toLowerCase();
        const canonical = MODIFIER_ALIASES.get(rawMod) || rawMod;
        if (!canonical)
            return null;
        modifiers.add(canonical);
        rest = rest.slice(closeIdx + 1);
    }

    const key = rest.trim().toLowerCase();
    if (key.length === 0 || key.includes('<') || key.includes('>') || /\s/.test(key))
        return null;

    return {modifiers, key};
}

export function isAltTabChord(accel) {
    const parsed = parseAccelerator(accel);
    if (!parsed)
        return false;
    const {modifiers, key} = parsed;
    if (key !== 'tab' && key !== 'iso_left_tab')
        return false;
    if (!modifiers.has('alt'))
        return false;
    if (modifiers.size === 1)
        return true;
    if (modifiers.size === 2 && modifiers.has('shift'))
        return true;
    return false;
}

function validateJournalPayload(parsed) {
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed))
        return 'Recovery journal is not a JSON object.';
    if (parsed.version !== JOURNAL_VERSION)
        return `Unsupported recovery journal version: ${String(parsed.version)}.`;
    if (parsed.schema !== WM_KEYBINDINGS_SCHEMA)
        return `Recovery journal schema mismatch: ${String(parsed.schema)}.`;
    if (!parsed.removed || typeof parsed.removed !== 'object' || Array.isArray(parsed.removed))
        return 'Recovery journal is missing a valid removed map.';
    for (const [key, value] of Object.entries(parsed.removed)) {
        if (typeof key !== 'string' || !ALT_TAB_KEYS.includes(key))
            return `Recovery journal contains unexpected key: ${String(key)}.`;
        if (!Array.isArray(value))
            return `Recovery journal entry for ${key} is not an array.`;
        for (const accel of value) {
            if (typeof accel !== 'string' || !isAltTabChord(accel))
                return `Recovery journal entry for ${key} contains an unexpected non-Alt+Tab accelerator.`;
        }
    }
    return null;
}

function isNotFoundError(err) {
    if (!err)
        return false;
    if (typeof err.matches === 'function' && err.matches(Gio.IOErrorEnum, Gio.IOErrorEnum.NOT_FOUND))
        return true;
    return err.code === Gio.IOErrorEnum.NOT_FOUND;
}

function journalPath() {
    const stateHome = GLib.getenv('XDG_STATE_HOME');
    const base = (stateHome && stateHome.trim().length > 0)
        ? stateHome.trim()
        : GLib.build_filenamev([GLib.get_home_dir(), '.local', 'state']);
    return GLib.build_filenamev([base, 'keyriven', 'gnome-wm-bindings-backup.json']);
}

function writeJournalAtomic(path, payload) {
    const dir = GLib.path_get_dirname(path);
    if (GLib.mkdir_with_parents(dir, 0o700) !== 0)
        throw new Error(`Could not create journal directory: ${dir}`);

    const tmpPath = `${path}.tmp-${GLib.get_monotonic_time()}`;
    const bytes = new TextEncoder().encode(JSON.stringify(payload, null, 2));
    const file = Gio.File.new_for_path(tmpPath);
    const stream = file.replace(null, false, Gio.FileCreateFlags.PRIVATE, null);
    stream.write_all(bytes, null);
    stream.close(null);

    try {
        // Ensure 0600 permissions even if umask was permissive.
        const info = new Gio.FileInfo();
        info.set_attribute_uint32('unix::mode', 0o600);
        file.set_attributes_from_info(info, Gio.FileQueryInfoFlags.NONE, null);
    } catch (_e) {
        // Best-effort; Gio.FileCreateFlags.PRIVATE already restricts creation.
    }

    const dest = Gio.File.new_for_path(path);
    file.move(dest, Gio.FileCopyFlags.OVERWRITE, null, null);
}

function readJournal(path) {
    try {
        const file = Gio.File.new_for_path(path);
        const [ok, contents] = file.load_contents(null);
        if (!ok || !contents)
            return {state: 'error', error: 'Recovery journal could not be read.'};
        const text = new TextDecoder().decode(contents);
        const parsed = JSON.parse(text);
        const validationError = validateJournalPayload(parsed);
        if (validationError)
            return {state: 'error', error: validationError};
        return {state: 'ok', journal: parsed};
    } catch (err) {
        if (isNotFoundError(err))
            return {state: 'missing'};
        return {state: 'error', error: `Recovery journal is unreadable or malformed: ${String(err)}`};
    }
}

function deleteJournal(path) {
    const file = Gio.File.new_for_path(path);
    try {
        file.delete(null);
    } catch (err) {
        if (!isNotFoundError(err))
            throw err;
    }
}

function mergeRestoredAccelerators(currentArr, removedArr) {
    const out = Array.isArray(currentArr) ? currentArr.slice() : [];
    const seen = new Set(out);
    for (const accel of (Array.isArray(removedArr) ? removedArr : [])) {
        if (typeof accel === 'string' && !seen.has(accel)) {
            out.push(accel);
            seen.add(accel);
        }
    }
    return out;
}

export class AltTabBindingManager {
    constructor(onActivate = null) {
        this._settings = null;
        this._journalPath = journalPath();
        this._removed = null;
        this._active = false;
        this._pending = false;
        this._pendingCallbacks = [];
        this._lastError = null;
        this._onActivate = onActivate;
        this._grabActions = [];
        this._accelSignalId = 0;
        this._grabIdleId = 0;
        this._generation = 0;
    }

    setOnActivate(fn) {
        this._onActivate = fn;
    }

    getStatus() {
        return {
            active: this._active,
            pending: this._pending,
            hasBackup: this._removed !== null,
            lastError: this._lastError,
        };
    }

    _resolvePendingCallbacks(result) {
        const callbacks = this._pendingCallbacks;
        this._pendingCallbacks = [];
        for (const cb of callbacks) {
            try {
                cb(result);
            } catch (_e) {
                // ignore callback errors
            }
        }
    }

    _ensureSettings() {
        if (!this._settings)
            this._settings = new Gio.Settings({schema_id: WM_KEYBINDINGS_SCHEMA});
        return this._settings;
    }

    recoverStaleJournal() {
        const result = readJournal(this._journalPath);
        if (result.state === 'missing')
            return {ok: true, recovered: false};
        if (result.state === 'error') {
            this._lastError = result.error;
            return {ok: false, recovered: false, error: result.error};
        }
        this._removed = result.journal.removed;
        const restored = this.restore();
        if (!restored.ok)
            this._lastError = restored.error || 'Failed to recover stale GNOME Alt+Tab journal.';
        return restored;
    }

    _cancelPendingGrab() {
        if (this._grabIdleId) {
            GLib.source_remove(this._grabIdleId);
            this._grabIdleId = 0;
        }
    }

    _installAccelHandler() {
        if (this._accelSignalId)
            return;
        this._accelSignalId = global.display.connect('accelerator-activated', (_display, action) => {
            const match = this._grabActions.find(g => g.action === action);
            if (match && this._onActivate)
                this._onActivate(match.reverse, 'alt');
        });
    }

    _allowGrabbedAction(action) {
        if (typeof Meta.external_binding_name_for_action !== 'function')
            throw new Error('Meta.external_binding_name_for_action is unavailable.');
        if (!Main.wm || typeof Main.wm.allowKeybinding !== 'function')
            throw new Error('Main.wm.allowKeybinding is unavailable.');
        const name = Meta.external_binding_name_for_action(action);
        if (!name)
            throw new Error(`No external binding name returned for action ${String(action)}.`);
        Main.wm.allowKeybinding(name, Shell.ActionMode.NORMAL);
    }

    _ungrabAll() {
        this._cancelPendingGrab();
        if (this._accelSignalId) {
            try {
                global.display.disconnect(this._accelSignalId);
            } catch (_e) {
                // ignore
            }
            this._accelSignalId = 0;
        }
        for (const item of this._grabActions) {
            try {
                global.display.ungrab_accelerator(item.action);
            } catch (_e) {
                // ignore
            }
        }
        this._grabActions = [];
    }

    _grabAltTabHandlers() {
        const flags = Meta.KeyBindingFlags ? Meta.KeyBindingFlags.NONE : 0;
        const specs = [
            {accel: '<Alt>Tab', reverse: false},
            {accel: '<Alt><Shift>Tab', reverse: true},
            {accel: '<Alt>ISO_Left_Tab', reverse: true},
        ];
        const grabbed = [];
        try {
            for (const spec of specs) {
                const action = global.display.grab_accelerator(spec.accel, flags);
                if (action === Meta.KeyBindingAction.NONE) {
                    if (spec.accel === '<Alt>ISO_Left_Tab')
                        continue;
                    throw new Error(`Could not register replacement accelerator ${spec.accel}`);
                }
                grabbed.push({action, reverse: spec.reverse, accel: spec.accel});
                this._allowGrabbedAction(action);
            }
            this._grabActions = grabbed;
        } catch (err) {
            for (const item of grabbed) {
                try {
                    global.display.ungrab_accelerator(item.action);
                } catch (_e) {
                    // ignore
                }
            }
            this._grabActions = [];
            throw err;
        }
    }

    enableTakeover(onComplete = null) {
        const finish = result => {
            if (onComplete)
                onComplete(result);
            return result;
        };

        if (this._active && !this._pending)
            return finish({ok: true, active: true});

        if (this._pending) {
            if (onComplete)
                this._pendingCallbacks.push(onComplete);
            return {ok: true, pending: true, active: false};
        }

        // Block takeover if a pending or malformed recovery journal already exists.
        const existingJournal = readJournal(this._journalPath);
        if (existingJournal.state === 'error') {
            this._lastError = existingJournal.error;
            return finish({ok: false, active: false, error: this._lastError});
        }
        if (existingJournal.state === 'ok') {
            this._removed = existingJournal.journal.removed;
            this._lastError = 'Pending GNOME keybinding recovery journal exists; restore before enabling takeover.';
            return finish({ok: false, active: false, error: this._lastError});
        }

        const generation = ++this._generation;
        if (onComplete)
            this._pendingCallbacks.push(onComplete);
        try {
            // 1. Install accelerator-activated handler FIRST.
            this._installAccelHandler();

            const settings = this._ensureSettings();
            const removed = {};
            const plannedUpdates = [];
            for (const key of ALT_TAB_KEYS) {
                const current = settings.get_strv(key);
                const stripped = current.filter(accel => isAltTabChord(accel));
                const kept = current.filter(accel => !isAltTabChord(accel));
                if (stripped.length > 0) {
                    removed[key] = stripped;
                    plannedUpdates.push({key, kept});
                }
            }

            // 2. Persist minimal recovery journal atomically BEFORE mutating any key.
            if (Object.keys(removed).length > 0) {
                writeJournalAtomic(this._journalPath, {
                    version: JOURNAL_VERSION,
                    schema: WM_KEYBINDINGS_SCHEMA,
                    removed,
                });
            }
            this._removed = removed;

            // 3. Apply updates and check every boolean return value.
            const appliedKeys = [];
            try {
                for (const {key, kept} of plannedUpdates) {
                    const ok = settings.set_strv(key, kept);
                    if (!ok)
                        throw new Error(`GSettings rejected update for ${key}`);
                    appliedKeys.push(key);
                }
                Gio.Settings.sync();
            } catch (writeErr) {
                // Roll back partial edits immediately by merging back removed accelerators.
                let rollbackOk = true;
                for (const key of appliedKeys) {
                    try {
                        const current = settings.get_strv(key);
                        if (!settings.set_strv(key, mergeRestoredAccelerators(current, removed[key])))
                            rollbackOk = false;
                    } catch (_rollbackErr) {
                        rollbackOk = false;
                    }
                }
                if (rollbackOk) {
                    try {
                        Gio.Settings.sync();
                    } catch (_syncErr) {
                        // preserve journal if sync failed
                    }
                }
                throw writeErr;
            }

            // 4. Defer grab acquisition until Mutter releases the original binding.
            // Do NOT report active/ok until both mandatory grabs and allowKeybinding succeed.
            this._active = false;
            this._pending = true;
            this._lastError = null;
            this._cancelPendingGrab();
            this._grabIdleId = GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
                this._grabIdleId = 0;
                if (generation !== this._generation || !this._pending)
                    return GLib.SOURCE_REMOVE;
                try {
                    this._grabAltTabHandlers();
                    this._active = true;
                    this._pending = false;
                    this._lastError = null;
                    this._resolvePendingCallbacks({ok: true, active: true});
                } catch (grabErr) {
                    const message = String(grabErr);
                    this._lastError = message;
                    this._active = false;
                    this._pending = false;
                    const restored = this.restore({preserveError: true});
                    const fullError = restored.ok
                        ? message
                        : `${message} (restore failed: ${restored.error || 'unknown error'})`;
                    this._lastError = fullError;
                    this._resolvePendingCallbacks({ok: false, active: false, error: fullError});
                }
                return GLib.SOURCE_REMOVE;
            });

            return {ok: true, pending: true, active: false};
        } catch (err) {
            const message = String(err);
            this._lastError = message;
            this._active = false;
            this._pending = false;
            this._ungrabAll();
            const restored = this.restore({preserveError: true});
            const fullError = restored.ok
                ? message
                : `${message} (restore failed: ${restored.error || 'unknown error'})`;
            this._lastError = fullError;
            const failure = {ok: false, active: false, error: fullError};
            this._resolvePendingCallbacks(failure);
            return failure;
        }
    }

    restore({preserveError = false} = {}) {
        const previousError = this._lastError;
        const hadPending = this._pending;
        this._generation++;
        this._pending = false;
        this._ungrabAll();
        this._active = false;
        if (hadPending) {
            this._resolvePendingCallbacks({
                ok: false,
                active: false,
                error: previousError || 'Alt+Tab takeover was cancelled before completion.',
            });
        }

        let removed = this._removed;
        if (!removed) {
            const journalResult = readJournal(this._journalPath);
            if (journalResult.state === 'error') {
                this._lastError = preserveError && previousError ? previousError : journalResult.error;
                return {ok: false, restored: false, error: this._lastError};
            }
            if (journalResult.state === 'ok')
                removed = journalResult.journal.removed;
        }

        if (!removed) {
            if (!preserveError)
                this._lastError = null;
            return {ok: true, restored: false};
        }

        try {
            const settings = this._ensureSettings();
            let allOk = true;
            for (const key of ALT_TAB_KEYS) {
                if (Object.prototype.hasOwnProperty.call(removed, key)) {
                    const current = settings.get_strv(key);
                    const merged = mergeRestoredAccelerators(current, removed[key]);
                    if (!settings.set_strv(key, merged))
                        allOk = false;
                }
            }
            if (!allOk) {
                const msg = 'One or more GNOME keybindings could not be restored; recovery journal preserved.';
                this._lastError = preserveError && previousError ? previousError : msg;
                return {ok: false, restored: false, error: this._lastError};
            }
            Gio.Settings.sync();
            deleteJournal(this._journalPath);
            this._removed = null;
            if (!preserveError)
                this._lastError = null;
            return {ok: true, restored: true};
        } catch (err) {
            const msg = String(err);
            this._lastError = preserveError && previousError ? previousError : msg;
            return {ok: false, restored: false, error: this._lastError};
        }
    }
}
