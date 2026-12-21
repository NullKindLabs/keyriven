#!/usr/bin/env bash
# Bind a GNOME keyboard shortcut to toggle Keyriven, preferring
# Alt+Space, Super+Space, Ctrl+Space, Ctrl+Alt+Space in that order.
#
# Uses GSettings (gsettings) only, checks built-in, custom and input-method
# conflicts, never overwrites existing bindings, and verifies every write by
# reading it back. On GNOME with Alt+Space/Super+Space already used, the
# first free preferred chord is chosen.
#
# Usage:
#   ./scripts/setup-shortcut.sh [--dry-run] [--remove]
#   BINDING='<Super>k' ./scripts/setup-shortcut.sh
#   COMMAND=/path/to/keyriven ./scripts/setup-shortcut.sh
#
# The same behavior is available in Keyriven's welcome and Settings dialogs.
set -euo pipefail

DRY_RUN=0
REMOVE=0
for a in "$@"; do
    case "$a" in
        --dry-run) DRY_RUN=1 ;;
        --remove) REMOVE=1 ;;
        --help|-h)
            sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *) echo "unknown argument: $a" >&2; exit 2 ;;
    esac
done

if ! command -v gsettings >/dev/null 2>&1; then
    echo "error: gsettings not found — this helper targets GNOME sessions." >&2
    exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
    echo "error: python3 is required to parse GSettings output safely." >&2
    exit 1
fi

COMMAND="${COMMAND:-}"
if [ "$REMOVE" = 1 ]; then
    # Removal recognises entries by verified ownership (name + executable),
    # never by path alone, so it needs no installed binary.
    if [ -z "$COMMAND" ]; then
        COMMAND="$(command -v keyriven 2>/dev/null || true)"
        [ -n "$COMMAND" ] || COMMAND="keyriven"
    fi
else
    if [ -z "$COMMAND" ]; then
        for cand in \
            "$(command -v keyriven 2>/dev/null || true)" \
            "${PREFIX:-$HOME/.local}/bin/keyriven" \
            "/usr/bin/keyriven"; do
            if [ -n "$cand" ] && [ -x "$cand" ]; then
                COMMAND="$cand"
                break
            fi
        done
    fi
    if [ -z "$COMMAND" ]; then
        echo "error: keyriven executable not found — install Keyriven or pass COMMAND=/path/to/keyriven" >&2
        exit 1
    fi
    if [ ! -x "$COMMAND" ] && ! command -v "$COMMAND" >/dev/null 2>&1; then
        echo "error: command not executable: $COMMAND" >&2
        exit 1
    fi
fi

export KEYRIVEN_SCRIPT_DRY_RUN="$DRY_RUN"
export KEYRIVEN_SCRIPT_REMOVE="$REMOVE"
export KEYRIVEN_SCRIPT_COMMAND="$COMMAND"
export KEYRIVEN_SCRIPT_BINDING="${BINDING:-}"

exec python3 - <<'PY'
import os
import shutil
import subprocess
import sys

OUR_PATH = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
MEDIA_KEYS_SCHEMA = "org.gnome.settings-daemon.plugins.media-keys"
CUSTOM_PREFIX = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:"
SCHEMAS = [
    "org.gnome.desktop.wm.keybindings",
    "org.gnome.shell.keybindings",
    "org.gnome.mutter.keybindings",
    "org.gnome.mutter.wayland.keybindings",
    MEDIA_KEYS_SCHEMA,
    "org.freedesktop.ibus.general.hotkey",
]
PREFERRED = [
    ("<Alt>space", "Alt+Space"),
    ("<Super>space", "Super+Space"),
    ("<Control>space", "Ctrl+Space"),
    ("<Control><Alt>space", "Ctrl+Alt+Space"),
]
DRY_RUN = os.environ.get("KEYRIVEN_SCRIPT_DRY_RUN") == "1"
REMOVE = os.environ.get("KEYRIVEN_SCRIPT_REMOVE") == "1"
RAW_COMMAND = os.environ.get("KEYRIVEN_SCRIPT_COMMAND", "")
REQUESTED = os.environ.get("KEYRIVEN_SCRIPT_BINDING", "").strip()


class Fail(Exception):
    pass


def die(msg):
    print(f"error: {msg}", file=sys.stderr)
    sys.exit(1)


def gs(*args):
    try:
        p = subprocess.run(
            ["gsettings", *args], text=True, capture_output=True, check=False
        )
    except FileNotFoundError:
        raise Fail("gsettings command not found")
    if p.returncode != 0:
        err = p.stderr.strip() or f"gsettings exited with status {p.returncode}"
        return None, err
    return p.stdout.rstrip("\n"), None


def is_no_schema(err):
    return "no such schema" in (err or "").lower()


def is_denied(err):
    e = (err or "").lower()
    return any(
        needle in e
        for needle in (
            "permission denied",
            "not authorized",
            "access denied",
            "read-only",
            "readonly",
            "failed to commit changes to dconf",
            "dconf",
        )
    )


def write_error(err):
    if is_no_schema(err):
        return f"GNOME custom shortcut schema unavailable ({err})"
    if is_denied(err):
        return f"permission denied ({err})"
    return err


def parse_quoted(chars, i, quote):
    i += 1
    out = []
    escapes = {"n": "\n", "t": "\t", "r": "\r", "\\": "\\", "'": "'", '"': '"'}
    while i < len(chars):
        c = chars[i]
        if c == "\\":
            i += 1
            if i >= len(chars):
                raise ValueError("truncated escape")
            out.append(escapes.get(chars[i], "\\" + chars[i]))
            i += 1
        elif c == quote:
            return "".join(out), i + 1
        else:
            out.append(c)
            i += 1
    raise ValueError("unterminated string")


def parse_array(raw):
    t = raw.strip()
    if t.startswith("@as"):
        t = t[3:].strip()
    if not (t.startswith("[") and t.endswith("]")):
        raise ValueError(f"not a string array: {raw}")
    chars = list(t[1:-1])
    i = 0
    out = []
    while i < len(chars):
        while i < len(chars) and (chars[i].isspace() or chars[i] == ","):
            i += 1
        if i >= len(chars):
            break
        if chars[i] not in ("'", '"'):
            raise ValueError(f"unexpected character in array: {raw}")
        value, i = parse_quoted(chars, i, chars[i])
        out.append(value)
    return out


def parse_string(raw):
    t = raw.strip()
    if t.startswith("@s"):
        t = t[2:].strip()
    if not t or t[0] not in ("'", '"'):
        raise ValueError(f"not a string: {raw}")
    value, _ = parse_quoted(list(t), 0, t[0])
    return value


def gvariant_quote(value):
    escaped = (
        value.replace("\\", "\\\\")
        .replace("'", "\\'")
        .replace("\n", "\\n")
        .replace("\t", "\\t")
        .replace("\r", "\\r")
    )
    return "'" + escaped + "'"


def format_array(items):
    return "[" + ", ".join(gvariant_quote(x) for x in items) + "]"


def needs_quoting(arg):
    special = set("\"'\\$`#~|&;<>()*?[]{}!")
    return (not arg) or any(c.isspace() or c in special for c in arg)


def quote_command(arg):
    if not needs_quoting(arg):
        return arg
    escaped = (
        arg.replace("\\", "\\\\")
        .replace('"', '\\"')
        .replace("$", "\\$")
        .replace("`", "\\`")
    )
    return f'"{escaped}"'


# Resolve to an absolute path when we were handed one that exists, so the
# shortcut survives PATH differences in the GNOME session.
if os.path.sep in RAW_COMMAND:
    if os.path.exists(RAW_COMMAND):
        RESOLVED = os.path.realpath(RAW_COMMAND)
    else:
        RESOLVED = RAW_COMMAND
else:
    found = shutil.which(RAW_COMMAND)
    RESOLVED = os.path.realpath(found) if found else RAW_COMMAND
COMMAND = quote_command(RESOLVED)


def apply_modifier(chord, token):
    t = token.strip().lower()
    if t in ("ctrl", "control", "primary", "ctl"):
        chord["ctrl"] = True
    elif t in ("alt", "mod1"):
        chord["alt"] = True
    elif t == "shift":
        chord["shift"] = True
    elif t in ("super", "mod4", "win", "meta"):
        chord["super"] = True
    else:
        return False
    return True


def parse_chord(raw):
    raw = (raw or "").strip()
    if not raw:
        return None
    chord = {"ctrl": False, "alt": False, "shift": False, "super": False, "key": ""}
    if "<" in raw and ">" in raw:
        rest = raw
        while rest.startswith("<"):
            end = rest.find(">")
            if end < 0:
                return None
            if not apply_modifier(chord, rest[1:end]):
                return None
            rest = rest[end + 1 :]
        if not rest or "<" in rest or ">" in rest:
            return None
        key = rest
    elif "+" in raw:
        parts = raw.split("+")
        mods, key = parts[:-1], parts[-1]
        for m in mods:
            if not apply_modifier(chord, m):
                return None
        if not key:
            return None
    else:
        key = raw
    key = key.strip().lower()
    if not key:
        return None
    chord["key"] = key
    return tuple(chord[k] for k in ("ctrl", "alt", "shift", "super", "key"))


def to_gsettings(chord):
    ctrl, alt, shift, sup, key = chord
    out = ""
    if ctrl:
        out += "<Control>"
    if alt:
        out += "<Alt>"
    if shift:
        out += "<Shift>"
    if sup:
        out += "<Super>"
    return out + key


def display(chord):
    ctrl, alt, shift, sup, key = chord
    parts = []
    if ctrl:
        parts.append("Ctrl")
    if alt:
        parts.append("Alt")
    if shift:
        parts.append("Shift")
    if sup:
        parts.append("Super")
    parts.append(key.capitalize() if len(key) > 1 else key.upper())
    return "+".join(parts)


def first_command_token(c):
    c = (c or "").strip()
    if not c:
        return ""
    if c[0] in ("'", '"'):
        quote = c[0]
        escaped = False
        out = []
        for ch in c[1:]:
            if escaped:
                out.append(ch)
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == quote:
                break
            else:
                out.append(ch)
        return "".join(out)
    return c.split()[0]


def command_looks_like_keyriven(cmd):
    c = (cmd or "").strip()
    if c in (RESOLVED, COMMAND, RAW_COMMAND):
        return True
    first = first_command_token(c)
    base = first.rsplit("/", 1)[-1].lower()
    return base == "keyriven" or (base.startswith("keyriven") and base.endswith(".appimage"))


def scan():
    builtin = []
    custom = []
    unknown = []
    for schema in SCHEMAS:
        out, err = gs("list-recursively", schema)
        if out is None:
            if is_no_schema(err):
                continue
            if "command not found" in (err or "").lower():
                raise Fail("gsettings command not found")
            unknown.append(f"{schema}: {err}")
            continue
        for line in out.splitlines():
            line = line.strip()
            if not line:
                continue
            parts = line.split(" ", 2)
            if len(parts) < 3:
                continue
            _schema, key, raw_value = parts
            if key == "custom-keybindings":
                continue
            val = raw_value.strip()
            if not (val.startswith("[") or val.startswith("@as")):
                continue
            try:
                items = parse_array(val)
            except ValueError as exc:
                unknown.append(f"{schema} {key}: {exc}")
                continue
            for item in items:
                if not item.strip():
                    continue
                chord = parse_chord(item)
                if chord is None:
                    if "space" in item.lower():
                        unknown.append(f"{schema} {key}: unrecognized binding '{item}'")
                    continue
                builtin.append((chord, f"GNOME shortcut '{key}'" if schema != "org.freedesktop.ibus.general.hotkey" else f"input-method shortcut '{key}' (IBus)"))
    out, err = gs("get", MEDIA_KEYS_SCHEMA, "custom-keybindings")
    if out is None:
        if is_no_schema(err):
            raise Fail("GNOME custom shortcut schema is not available on this desktop")
        if "command not found" in (err or "").lower():
            raise Fail("gsettings command not found")
        unknown.append(f"custom-keybindings: {err}")
    else:
        try:
            paths = parse_array(out)
        except ValueError as exc:
            unknown.append(f"custom-keybindings: {exc}")
            paths = []
            # preserve unknown; don't overwrite list later
        seen = set()
        for path in paths:
            if path in seen:
                continue
            seen.add(path)
            schema = CUSTOM_PREFIX + path
            values = {}
            ok = True
            for key in ("name", "command", "binding"):
                vraw, verr = gs("get", schema, key)
                if vraw is None:
                    unknown.append(f"custom shortcut {path} {key}: {verr}")
                    ok = False
                    break
                try:
                    values[key] = parse_string(vraw)
                except ValueError as exc:
                    unknown.append(f"custom shortcut {path} {key}: {exc}")
                    ok = False
                    break
            if not ok:
                continue
            binding = values["binding"]
            chord = parse_chord(binding) if binding.strip() else None
            if binding.strip() and chord is None and "space" in binding.lower():
                unknown.append(f"custom shortcut {path}: unrecognized binding '{binding}'")
                continue
            custom.append(
                {
                    "path": path,
                    "name": values["name"],
                    "command": values["command"],
                    "binding": binding,
                    "chord": chord,
                }
            )
    return builtin, custom, unknown


def conflict(builtin, custom, chord, own_path):
    for bchord, source in builtin:
        if bchord == chord:
            return ("taken", source)
    for entry in custom:
        if entry["path"] == own_path:
            continue
        if entry["chord"] == chord:
            label = entry["name"] or entry["path"]
            return ("taken", f"custom shortcut '{label}'")
    return ("free", None)


def is_keyriven_identity(name, command):
    # Content evidence of ownership; the path alone (even OUR_PATH) never
    # proves an entry belongs to Keyriven.
    return (name or "").strip().lower() == "keyriven" and command_looks_like_keyriven(command)


def detect_existing(custom):
    for entry in custom:
        if entry["path"] == OUR_PATH and entry["chord"] is not None and is_keyriven_identity(entry["name"], entry["command"]):
            return entry
    for entry in custom:
        if entry["path"] == OUR_PATH:
            continue
        if entry["chord"] is not None and is_keyriven_identity(entry["name"], entry["command"]):
            return entry
    return None


def is_keyriven_entry(entry):
    # Inactive/malformed entries (empty or unparseable binding) are ambiguous
    # and must not be overwritten or removed on path/name evidence alone.
    return is_keyriven_identity(entry["name"], entry["command"]) and entry["chord"] is not None


def read_paths():
    out, err = gs("get", MEDIA_KEYS_SCHEMA, "custom-keybindings")
    if out is None:
        raise Fail(write_error(err))
    try:
        return parse_array(out)
    except ValueError as exc:
        raise Fail(f"could not parse existing custom shortcuts: {exc}")


def read_scalar(path, key):
    out, err = gs("get", CUSTOM_PREFIX + path, key)
    if out is None:
        raise Fail(write_error(err))
    try:
        return parse_string(out)
    except ValueError as exc:
        raise Fail(f"could not parse GNOME {key}: {exc}")


def describe_values(values):
    parts = []
    for key in ("name", "command", "binding"):
        value = (values.get(key) or "").strip()
        if value:
            parts.append(f"{key} '{value}'")
    if not parts:
        return "an ambiguous empty custom shortcut entry"
    return "a custom shortcut (" + ", ".join(parts) + ")"


def occupied_message(detail):
    return (
        f"GNOME shortcut path {OUR_PATH} is occupied by {detail}; "
        "refusing to overwrite or disable it. No changes were made. "
        "Remove or rename that custom shortcut in GNOME Settings, then try again."
    )


def canonical_unknown(unknown):
    colon = f"custom shortcut {OUR_PATH}:"
    space = f"custom shortcut {OUR_PATH} "
    for item in unknown:
        if item.startswith(colon) or item.startswith(space):
            return item
    return None


def read_stored_canonical_values():
    schema = CUSTOM_PREFIX + OUR_PATH
    values = {}
    for key in ("name", "command", "binding"):
        out, err = gs("get", schema, key)
        if out is None:
            if is_no_schema(err):
                raise Fail(f"GNOME custom shortcut schema unavailable ({err})")
            if "command not found" in (err or "").lower():
                raise Fail("gsettings command not found")
            if is_denied(err):
                raise Fail(f"permission denied ({err})")
            raise Fail(occupied_message(f"an unreadable custom shortcut ({key}: {err})"))
        try:
            values[key] = parse_string(out)
        except ValueError as exc:
            raise Fail(occupied_message(f"an unreadable or malformed custom shortcut ({key}: {exc})"))
    return values


def canonical_slot(custom, unknown):
    bad = canonical_unknown(unknown)
    if bad is not None:
        return "occupied", f"an unreadable or malformed custom shortcut ({bad})"
    for entry in custom:
        if entry["path"] == OUR_PATH:
            if is_keyriven_entry(entry):
                return "owned", entry
            return "occupied", describe_values(entry)
    values = read_stored_canonical_values()
    if not any((values["name"].strip(), values["command"].strip(), values["binding"].strip())):
        return "free", None
    binding = values["binding"].strip()
    if is_keyriven_identity(values["name"], values["command"]) and binding and parse_chord(binding) is not None:
        return "owned", values
    return "occupied", describe_values(values)


def snapshot(path):
    try:
        return (
            read_scalar(path, "name"),
            read_scalar(path, "command"),
            read_scalar(path, "binding"),
        )
    except Fail:
        return None


def rollback(path, snap, list_before):
    schema = CUSTOM_PREFIX + path
    if snap is not None:
        name, command, binding = snap
        gs("set", schema, "name", gvariant_quote(name))
        gs("set", schema, "command", gvariant_quote(command))
        gs("set", schema, "binding", gvariant_quote(binding))
    else:
        gs("reset", schema, "name")
        gs("reset", schema, "command")
        gs("reset", schema, "binding")
    gs("set", MEDIA_KEYS_SCHEMA, "custom-keybindings", format_array(list_before))


def verify(path, chord, check_conflicts, builtin, custom):
    schema = CUSTOM_PREFIX + path
    name = read_scalar(path, "name")
    command = read_scalar(path, "command")
    binding = read_scalar(path, "binding")
    if name != "Keyriven":
        raise Fail(f"verification failed: shortcut name is '{name}', expected Keyriven")
    if command != COMMAND:
        raise Fail(f"verification failed: shortcut command is '{command}', expected '{COMMAND}'")
    if parse_chord(binding) != chord:
        raise Fail(f"verification failed: GNOME stored binding '{binding}' instead of '{to_gsettings(chord)}'")
    paths = read_paths()
    if paths.count(path) != 1:
        raise Fail(f"verification failed: Keyriven shortcut path appears {paths.count(path)} times")
    if check_conflicts:
        builtin2, custom2, unknown2 = scan()
        if unknown2:
            raise Fail("verification failed: could not rule out conflicts: " + "; ".join(unknown2))
        state, source = conflict(builtin2, custom2, chord, path)
        if state == "taken":
            raise Fail(f"verification failed: {display(chord)} now conflicts with {source}")


def apply_chord(chord, path, list_before, check_conflicts):
    schema = CUSTOM_PREFIX + path
    snap = snapshot(path)
    binding_text = to_gsettings(chord)
    try:
        for key, value in (
            ("name", "Keyriven"),
            ("command", COMMAND),
            ("binding", binding_text),
        ):
            out, err = gs("set", schema, key, gvariant_quote(value))
            if out is None:
                raise Fail(write_error(err))
        new_paths = [p for p in list_before if p != path] + [path]
        if new_paths != list_before:
            out, err = gs("set", MEDIA_KEYS_SCHEMA, "custom-keybindings", format_array(new_paths))
            if out is None:
                raise Fail(write_error(err))
        verify(path, chord, check_conflicts, [], [])
    except Fail:
        rollback(path, snap, list_before)
        raise


def preview(gsettings_args):
    print("+" + "".join(" " + (f"'{a}'" if any(c.isspace() for c in a) else a) for a in gsettings_args))


def main():
    try:
        builtin, custom, unknown = scan()
    except Fail as exc:
        die(str(exc))
    if unknown:
        bad = canonical_unknown(unknown)
        if bad is not None:
            die(occupied_message(f"an unreadable or malformed custom shortcut ({bad})"))
        die("could not verify existing shortcuts (no changes made): " + "; ".join(unknown))

    try:
        slot_state, slot_value = canonical_slot(custom, unknown)
    except Fail as exc:
        die(str(exc))

    if REMOVE:
        targets = [e["path"] for e in custom if is_keyriven_entry(e)]
        try:
            list_before = read_paths()
        except Fail as exc:
            die(str(exc))
        if not targets:
            if slot_state == "occupied":
                die(occupied_message(slot_value))
            print("No Keyriven shortcut found; nothing to remove.")
            return
        new_paths = [p for p in list_before if p not in targets]
        if new_paths == list_before:
            print("No Keyriven shortcut found; nothing to remove.")
            return
        if DRY_RUN:
            preview(["gsettings", "set", MEDIA_KEYS_SCHEMA, "custom-keybindings", format_array(new_paths)])
            print("would remove Keyriven shortcut(s): " + ", ".join(targets))
            print("(dry run — nothing changed)")
            return
        out, err = gs("set", MEDIA_KEYS_SCHEMA, "custom-keybindings", format_array(new_paths))
        if out is None:
            die(write_error(err))
        readback, rerr = gs("get", MEDIA_KEYS_SCHEMA, "custom-keybindings")
        if readback is None:
            die(f"verification failed: {rerr}")
        try:
            actual = parse_array(readback)
        except ValueError as exc:
            die(f"verification failed: {exc}")
        if actual != new_paths or any(p in actual for p in targets):
            die("verification failed: Keyriven shortcut is still registered")
        for path in targets:
            schema = CUSTOM_PREFIX + path
            gs("reset", schema, "name")
            gs("reset", schema, "command")
            gs("reset", schema, "binding")
        print("Removed Keyriven shortcut (verified).")
        return

    existing = detect_existing(custom)
    if existing is None and slot_state == "occupied":
        die(occupied_message(slot_value))
    target_path = existing["path"] if existing else OUR_PATH
    # Only exclude a verified Keyriven-owned entry from conflict checks; a
    # foreign/ambiguous entry at OUR_PATH must still count as taken.
    own_path = existing["path"] if existing else None
    chosen = None
    chosen_source = None
    if REQUESTED:
        chord = parse_chord(REQUESTED)
        if chord is None:
            die(f"invalid BINDING '{REQUESTED}' (expected e.g. '<Super>k' or '<Control><Alt>space')")
        state, source = conflict(builtin, custom, chord, own_path)
        if state == "taken":
            die(f"{display(chord)} is already in use by {source}; refusing to overwrite existing bindings")
        chosen = chord
    elif existing is not None:
        chosen = existing["chord"]
        chosen_source = "existing Keyriven binding"
        state, source = conflict(builtin, custom, chosen, own_path)
        if state == "taken":
            print(
                f"note: existing Keyriven shortcut {display(chosen)} also overlaps {source}; left unchanged.",
                file=sys.stderr,
            )
    else:
        conflicts = []
        for raw, label in PREFERRED:
            chord = parse_chord(raw)
            state, source = conflict(builtin, custom, chord, own_path)
            if state == "free":
                chosen = chord
                break
            conflicts.append(f"{label} ({source})")
        if chosen is None:
            die(
                "all preferred shortcuts are in use: "
                + ", ".join(conflicts)
                + ". Choose another manually with BINDING='<Super>k' ./scripts/setup-shortcut.sh or Keyriven Settings."
            )

    try:
        list_before = read_paths()
    except Fail as exc:
        die(str(exc))
    check_conflicts = not (existing is not None and not REQUESTED)
    if chosen_source == "existing Keyriven binding" and REQUESTED and parse_chord(REQUESTED) == existing["chord"]:
        check_conflicts = True
    binding_text = to_gsettings(chosen)
    label = display(chosen)
    if DRY_RUN:
        preview(["gsettings", "set", CUSTOM_PREFIX + target_path, "name", "Keyriven"])
        preview(["gsettings", "set", CUSTOM_PREFIX + target_path, "command", COMMAND])
        preview(["gsettings", "set", CUSTOM_PREFIX + target_path, "binding", binding_text])
        new_paths = [p for p in list_before if p != target_path] + [target_path]
        if new_paths != list_before:
            preview(["gsettings", "set", MEDIA_KEYS_SCHEMA, "custom-keybindings", format_array(new_paths)])
        print(f"would bind {label} ({binding_text}) to '{COMMAND}' (not verified in dry-run)")
        print("(dry run — nothing changed)")
        return

    try:
        apply_chord(chosen, target_path, list_before, check_conflicts)
    except Fail as exc:
        die(str(exc))
    if chosen_source:
        print(f"Bound {label} ({binding_text}) to '{COMMAND}' ({chosen_source}, verified).")
    else:
        print(f"Bound {label} ({binding_text}) to '{COMMAND}' (verified).")


main()
PY
