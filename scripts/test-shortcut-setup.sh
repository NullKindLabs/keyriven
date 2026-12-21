#!/usr/bin/env bash
# Offline tests for scripts/setup-shortcut.sh using a fake gsettings binary
# and an isolated JSON state file. Never touches the live desktop session.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

FAKE_BIN="$WORK/bin"
FAKE_STATE="$WORK/state.json"
FAKE_CMD="$WORK/installed/keyriven"
mkdir -p "$FAKE_BIN" "$(dirname "$FAKE_CMD")"
cat > "$FAKE_CMD" <<'EOF'
#!/bin/sh
exit 0
EOF
chmod +x "$FAKE_CMD"

cat > "$FAKE_BIN/gsettings" <<'PY'
#!/usr/bin/env python3
import json
import os
import sys

STATE = os.environ["FAKE_GSETTINGS_STATE"]
MEDIA = "org.gnome.settings-daemon.plugins.media-keys"
PREFIX = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:"


def load():
    with open(STATE) as f:
        return json.load(f)


def save(state):
    with open(STATE, "w") as f:
        json.dump(state, f)


def quote(s):
    return "'" + s.replace("\\", "\\\\").replace("'", "\\'") + "'"


def parse_quoted(chars, i):
    quote_ch = chars[i]
    i += 1
    out = []
    while i < len(chars):
        c = chars[i]
        if c == "\\":
            i += 1
            out.append(chars[i])
            i += 1
        elif c == quote_ch:
            return "".join(out), i + 1
        else:
            out.append(c)
            i += 1
    raise ValueError("unterminated")


def parse_array(raw):
    t = raw.strip()
    if t.startswith("@as"):
        t = t[3:].strip()
    if not (t.startswith("[") and t.endswith("]")):
        raise ValueError(raw)
    chars = list(t[1:-1])
    i = 0
    out = []
    while i < len(chars):
        while i < len(chars) and (chars[i].isspace() or chars[i] == ","):
            i += 1
        if i >= len(chars):
            break
        val, i = parse_quoted(chars, i)
        out.append(val)
    return out


def fail(msg):
    print(msg, file=sys.stderr)
    sys.exit(1)


def no_schema(schema):
    fail(f"No such schema “{schema}”")


def fmt_array(items):
    return "[" + ", ".join(quote(x) for x in items) + "]"


args = sys.argv[1:]
if len(args) < 2:
    fail("usage: gsettings COMMAND SCHEMA [KEY [VALUE]]")
cmd, schema = args[0], args[1]
state = load()
joined = " ".join(args)
fail_get = os.environ.get("FAKE_GSETTINGS_FAIL_GET")
if cmd == "get" and fail_get and fail_get in joined:
    fail("injected get failure")
fail_set = os.environ.get("FAKE_GSETTINGS_FAIL_SET")
if cmd == "set" and fail_set and fail_set in joined:
    fail("injected set failure")

if cmd == "list-recursively":
    if schema not in state["builtins"]:
        no_schema(schema)
    print(state["builtins"][schema].rstrip("\n"))
elif cmd == "get":
    key = args[2]
    if schema == MEDIA and key == "custom-keybindings":
        print(fmt_array(state["custom_paths"]))
    elif schema.startswith(PREFIX):
        path = schema[len(PREFIX):]
        entry = state["entries"].get(path, {})
        value = entry.get(key, "")
        if key not in ("name", "command", "binding"):
            no_schema(schema)
        if (
            key == "binding"
            and path.endswith("/keyriven/")
            and value
            and value != "<Control>space"
            and os.environ.get("FAKE_GSETTINGS_CORRUPT_NEW_BINDING") == "1"
        ):
            value = "<Super>bad"
        print(quote(value))
    else:
        no_schema(schema)
elif cmd == "set":
    key, value = args[2], args[3]
    if os.environ.get("FAKE_GSETTINGS_DENY") == "1":
        fail("Permission denied: dconf is read-only")
    if schema == MEDIA and key == "custom-keybindings":
        state["custom_paths"] = parse_array(value)
    elif schema.startswith(PREFIX):
        path = schema[len(PREFIX):]
        parsed = parse_array("[" + value + "]")[0]
        entry = state["entries"].setdefault(path, {"name": "", "command": "", "binding": ""})
        if key not in ("name", "command", "binding"):
            no_schema(schema)
        entry[key] = parsed
    else:
        no_schema(schema)
    save(state)
elif cmd == "reset":
    key = args[2]
    if schema.startswith(PREFIX):
        path = schema[len(PREFIX):]
        entry = state["entries"].get(path)
        if entry and key in entry:
            entry[key] = ""
            save(state)
    else:
        no_schema(schema)
else:
    fail(f"unknown command {cmd}")
PY
chmod +x "$FAKE_BIN/gsettings"

python3 - "$FAKE_STATE" <<'PY'
import json
import sys

state = {
    "builtins": {
        "org.gnome.desktop.wm.keybindings": (
            "org.gnome.desktop.wm.keybindings activate-window-menu ['<Alt>space']\n"
            "org.gnome.desktop.wm.keybindings switch-input-source ['<Super>space', 'XF86Keyboard']\n"
            "org.gnome.desktop.wm.keybindings switch-windows ['<Alt>Tab']\n"
        ),
        "org.gnome.shell.keybindings": (
            "org.gnome.shell.keybindings toggle-overview @as []\n"
            "org.gnome.shell.keybindings toggle-quick-settings ['<Super>s']\n"
        ),
        "org.gnome.mutter.keybindings": (
            "org.gnome.mutter.keybindings switch-monitor ['<Super>p']\n"
        ),
        "org.gnome.mutter.wayland.keybindings": (
            "org.gnome.mutter.wayland.keybindings restore-shortcuts ['<Super>Escape']\n"
        ),
        "org.gnome.settings-daemon.plugins.media-keys": (
            "org.gnome.settings-daemon.plugins.media-keys help ['']\n"
        ),
        "org.freedesktop.ibus.general.hotkey": (
            "org.freedesktop.ibus.general.hotkey trigger ['Control+space']\n"
            "org.freedesktop.ibus.general.hotkey triggers ['<Super>space']\n"
        ),
    },
    "custom_paths": [],
    "entries": {},
}
with open(sys.argv[1], "w") as f:
    json.dump(state, f)
PY
cp "$FAKE_STATE" "$WORK/base-state.json"

run_script() {
    PATH="$FAKE_BIN:$PATH" \
        FAKE_GSETTINGS_STATE="$FAKE_STATE" \
        COMMAND="$FAKE_CMD" \
        HOME="$WORK/home" \
        XDG_CONFIG_HOME="$WORK/config" \
        "$ROOT/scripts/setup-shortcut.sh" "$@"
}

# 1. Dry run on the laptop-like fixture: Alt/Super/Ctrl occupied -> Ctrl+Alt.
dry="$(run_script --dry-run)"
printf '%s\n' "$dry" | grep -q "Ctrl+Alt+Space" || { echo "dry run did not choose Ctrl+Alt+Space: $dry" >&2; exit 1; }
printf '%s\n' "$dry" | grep -q "nothing changed" || { echo "dry run missing notice" >&2; exit 1; }
python3 - "$FAKE_STATE" <<'PY'
import json, os, sys
state = json.load(open(sys.argv[1]))
assert state["custom_paths"] == [], state
assert state["entries"] == {}, state
assert not os.path.exists(os.path.join(os.path.dirname(sys.argv[1]), "config")), "dry run must not write config"
PY
echo "script dry-run fallback OK"

# 2. Actual run picks and verifies Ctrl+Alt+Space, then is idempotent.
out="$(run_script)"
printf '%s\n' "$out" | grep -q "Ctrl+Alt+Space" || { echo "unexpected output: $out" >&2; exit 1; }
printf '%s\n' "$out" | grep -q "verified" || { echo "missing verification: $out" >&2; exit 1; }
python3 - "$FAKE_STATE" "$FAKE_CMD" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
path = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
assert state["custom_paths"] == [path], state
entry = state["entries"][path]
assert entry["name"] == "Keyriven", entry
assert entry["binding"] == "<Control><Alt>space", entry
assert entry["command"] == sys.argv[2], entry
PY
out2="$(run_script)"
printf '%s\n' "$out2" | grep -q "Ctrl+Alt+Space" || { echo "idempotent output: $out2" >&2; exit 1; }
printf '%s\n' "$out2" | grep -q "existing Keyriven binding" || { echo "did not adopt existing: $out2" >&2; exit 1; }
python3 - "$FAKE_STATE" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
path = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
assert state["custom_paths"].count(path) == 1, state
PY
echo "script setup/idempotency OK"

# 3. All preferred taken: refuse and preserve custom Firefox binding.
python3 - "$FAKE_STATE" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
firefox = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/firefox/"
state["custom_paths"].append(firefox)
state["entries"][firefox] = {"name": "Firefox", "command": "firefox", "binding": "<Super>k"}
state["entries"]["/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"]["binding"] = "<Control><Alt>space"
# Occupy Ctrl+Alt+Space with another custom binding.
term = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/term/"
state["custom_paths"].append(term)
state["entries"][term] = {"name": "Terminal", "command": "gnome-terminal", "binding": "<Control><Alt>space"}
# Remove keyriven to simulate fresh launch.
ray = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
state["custom_paths"] = [p for p in state["custom_paths"] if p != ray]
state["entries"].pop(ray, None)
json.dump(state, open(sys.argv[1], "w"))
PY
if run_script >"$WORK/all-taken.out" 2>"$WORK/all-taken.err"; then
    echo "expected all-taken failure" >&2; exit 1
fi
grep -q "all preferred shortcuts are in use" "$WORK/all-taken.err" || { cat "$WORK/all-taken.err" >&2; exit 1; }
python3 - "$FAKE_STATE" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
ray = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
assert ray not in state["custom_paths"], state
term = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/term/"
assert state["entries"][term] == {"name": "Terminal", "command": "gnome-terminal", "binding": "<Control><Alt>space"}, state
PY
echo "script all-taken refusal OK"

# 4. Explicit conflicting BINDING is rejected without overwrite.
if BINDING='<Alt>space' run_script >"$WORK/conflict.out" 2>"$WORK/conflict.err"; then
    echo "expected explicit conflict failure" >&2; exit 1
fi
grep -q "already in use" "$WORK/conflict.err" || { cat "$WORK/conflict.err" >&2; exit 1; }
python3 - "$FAKE_STATE" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
ray = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
assert ray not in state["custom_paths"], state
PY
echo "script conflict refusal OK"

# 5. Explicit free custom binding works; remove only Keyriven binding.
BINDING='<Super>j' run_script >"$WORK/custom.out"
grep -q "Super+J" "$WORK/custom.out" || { cat "$WORK/custom.out" >&2; exit 1; }
python3 - "$FAKE_STATE" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
ray = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
term = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/term/"
assert ray in state["custom_paths"], state
assert state["entries"][ray]["binding"] == "<Super>j", state
assert state["entries"][term]["binding"] == "<Control><Alt>space", state
PY
run_script --remove >"$WORK/remove.out"
grep -q "Removed Keyriven" "$WORK/remove.out" || { cat "$WORK/remove.out" >&2; exit 1; }
python3 - "$FAKE_STATE" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
ray = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
term = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/term/"
firefox = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/firefox/"
assert ray not in state["custom_paths"], state
assert term in state["custom_paths"] and firefox in state["custom_paths"], state
assert state["entries"][term]["binding"] == "<Control><Alt>space", state
assert state["entries"][firefox]["binding"] == "<Super>k", state
PY
echo "script custom/remove OK"

# 6. Denied writes fail gracefully without changing bindings.
if FAKE_GSETTINGS_DENY=1 BINDING='<Super>j' run_script >"$WORK/deny.out" 2>"$WORK/deny.err"; then
    echo "expected denial failure" >&2; exit 1
fi
grep -qi "permission denied" "$WORK/deny.err" || { cat "$WORK/deny.err" >&2; exit 1; }
python3 - "$FAKE_STATE" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
ray = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
assert ray not in state["custom_paths"], state
PY
echo "script denial OK"

# 7. Foreign shortcut at the canonical path is never overwritten or removed.
cp "$WORK/base-state.json" "$FAKE_STATE"
python3 - "$FAKE_STATE" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
ray = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
state["custom_paths"] = [ray]
state["entries"][ray] = {"name": "Firefox", "command": "firefox", "binding": "<Control><Alt>space"}
json.dump(state, open(sys.argv[1], "w"))
PY
cp "$FAKE_STATE" "$WORK/foreign-before.json"
if run_script >"$WORK/foreign-setup.out" 2>"$WORK/foreign-setup.err"; then
    echo "expected foreign canonical setup failure" >&2; exit 1
fi
grep -q "occupied" "$WORK/foreign-setup.err" || { cat "$WORK/foreign-setup.err" >&2; exit 1; }
grep -q "GNOME Settings" "$WORK/foreign-setup.err" || { cat "$WORK/foreign-setup.err" >&2; exit 1; }
cmp "$FAKE_STATE" "$WORK/foreign-before.json" || { echo "foreign canonical state changed on setup" >&2; exit 1; }
if BINDING='<Super>j' run_script >"$WORK/foreign-manual.out" 2>"$WORK/foreign-manual.err"; then
    echo "expected foreign canonical manual-choice failure" >&2; exit 1
fi
grep -q "occupied" "$WORK/foreign-manual.err" || { cat "$WORK/foreign-manual.err" >&2; exit 1; }
cmp "$FAKE_STATE" "$WORK/foreign-before.json" || { echo "foreign canonical state changed on manual choice" >&2; exit 1; }
if run_script --remove >"$WORK/foreign-remove.out" 2>"$WORK/foreign-remove.err"; then
    echo "expected foreign canonical remove failure" >&2; exit 1
fi
grep -q "occupied" "$WORK/foreign-remove.err" || { cat "$WORK/foreign-remove.err" >&2; exit 1; }
cmp "$FAKE_STATE" "$WORK/foreign-before.json" || { echo "foreign canonical state changed on remove" >&2; exit 1; }
echo "script foreign canonical protection OK"

# 8. Inactive and ambiguous/malformed canonical entries are protected too.
while IFS='|' read -r tag listed name command binding; do
    cp "$WORK/base-state.json" "$FAKE_STATE"
    python3 - "$FAKE_STATE" "$listed" "$name" "$command" "$binding" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
listed, name, command, binding = sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5]
ray = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
if listed == "1":
    state["custom_paths"].append(ray)
state["entries"][ray] = {"name": name, "command": command, "binding": binding}
json.dump(state, open(sys.argv[1], "w"))
PY
    cp "$FAKE_STATE" "$WORK/canonical-before.json"
    if run_script >"$WORK/canonical.out" 2>"$WORK/canonical.err"; then
        echo "expected canonical protection failure ($tag)" >&2; exit 1
    fi
    grep -q "occupied" "$WORK/canonical.err" || { echo "$tag missing occupied message" >&2; cat "$WORK/canonical.err" >&2; exit 1; }
    cmp "$FAKE_STATE" "$WORK/canonical-before.json" || { echo "$tag state changed on setup" >&2; exit 1; }
    if run_script --remove >"$WORK/canonical-rm.out" 2>"$WORK/canonical-rm.err"; then
        echo "expected canonical protection remove failure ($tag)" >&2; exit 1
    fi
    grep -q "occupied" "$WORK/canonical-rm.err" || { echo "$tag remove missing occupied message" >&2; cat "$WORK/canonical-rm.err" >&2; exit 1; }
    cmp "$FAKE_STATE" "$WORK/canonical-before.json" || { echo "$tag state changed on remove" >&2; exit 1; }
done <<'EOF'
inactive-foreign|0|Firefox|firefox|<Control><Alt>space>
inactive-partial|0|Other||<Alt>space>
inactive-keyriven-inactive|0|Keyriven|keyriven|
inactive-keyriven-malformed|0|Keyriven|keyriven|Alt+Release+Alt_R
listed-empty|1|||
listed-malformed|1|Other|other|Alt+Release+Alt_R
listed-keyriven-inactive|1|Keyriven|keyriven|
listed-keyriven-malformed|1|Keyriven|keyriven|Alt+Release+Alt_R
listed-keyriven-malformed-space|1|Keyriven|keyriven|<Bogus>space
listed-mismatched|1|Keyriven|firefox|<Super>k
EOF
echo "script inactive/ambiguous canonical protection OK"

# 9. Existing legitimate Keyriven on Ctrl+Space is adopted with a warning.
cp "$WORK/base-state.json" "$FAKE_STATE"
python3 - "$FAKE_STATE" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
ray = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
state["custom_paths"] = [ray]
state["entries"][ray] = {"name": "Keyriven", "command": "keyriven", "binding": "<Control>space"}
json.dump(state, open(sys.argv[1], "w"))
PY
run_script >"$WORK/ctrl-space.out" 2>"$WORK/ctrl-space.err"
grep -q "Ctrl+Space" "$WORK/ctrl-space.out" || { cat "$WORK/ctrl-space.out" >&2; exit 1; }
grep -q "existing Keyriven binding" "$WORK/ctrl-space.out" || { cat "$WORK/ctrl-space.out" >&2; exit 1; }
grep -qi "overlaps" "$WORK/ctrl-space.err" || { cat "$WORK/ctrl-space.err" >&2; exit 1; }
python3 - "$FAKE_STATE" "$FAKE_CMD" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
ray = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
assert state["custom_paths"] == [ray], state
entry = state["entries"][ray]
assert entry["name"] == "Keyriven", entry
assert entry["command"] == sys.argv[2], entry
assert entry["binding"] == "<Control>space", entry
PY
echo "script existing Ctrl+Space warning OK"

# 10. Moved legitimate Keyriven entry is adopted; foreign canonical stays intact.
cp "$WORK/base-state.json" "$FAKE_STATE"
python3 - "$FAKE_STATE" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
ray = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
other = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/my-keyriven/"
state["custom_paths"] = [ray, other]
state["entries"][ray] = {"name": "Firefox", "command": "firefox", "binding": "<Alt>space"}
state["entries"][other] = {"name": "Keyriven", "command": "keyriven", "binding": "<Super>j"}
json.dump(state, open(sys.argv[1], "w"))
PY
run_script >"$WORK/moved-foreign.out"
grep -q "Super+J" "$WORK/moved-foreign.out" || { cat "$WORK/moved-foreign.out" >&2; exit 1; }
python3 - "$FAKE_STATE" "$FAKE_CMD" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
ray = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
other = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/my-keyriven/"
assert state["custom_paths"] == [ray, other], state
assert state["entries"][ray] == {"name": "Firefox", "command": "firefox", "binding": "<Alt>space"}, state
assert state["entries"][other]["command"] == sys.argv[2], state
assert state["entries"][other]["binding"] == "<Super>j", state
PY
run_script --remove >"$WORK/moved-remove.out"
grep -q "Removed Keyriven" "$WORK/moved-remove.out" || { cat "$WORK/moved-remove.out" >&2; exit 1; }
python3 - "$FAKE_STATE" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
ray = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
other = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/my-keyriven/"
assert state["custom_paths"] == [ray], state
assert state["entries"][ray] == {"name": "Firefox", "command": "firefox", "binding": "<Alt>space"}, state
assert state["entries"][other]["name"] == "", state
PY
echo "script moved Keyriven adoption + foreign canonical preserve OK"

# 11. Failed reads/writes and failed verification fail closed without
# altering existing Keyriven or unrelated shortcuts.
existing_fixture() {
    cp "$WORK/base-state.json" "$FAKE_STATE"
    python3 - "$FAKE_STATE" "$FAKE_CMD" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
new = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/"
other = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/other/"
state["custom_paths"] = [other, new]
state["entries"] = {
    other: {"name": "Other", "command": "other", "binding": "<Super>o"},
    new: {"name": "Keyriven", "command": sys.argv[2], "binding": "<Control>space"},
}
json.dump(state, open(sys.argv[1], "w"))
PY
}
for fail in "custom-keybindings" "/keyriven/ binding"; do
    existing_fixture
    cp "$FAKE_STATE" "$WORK/fail-before.json"
    if FAKE_GSETTINGS_FAIL_GET="$fail" run_script >"$WORK/fail.out" 2>"$WORK/fail.err"; then
        echo "setup succeeded despite failed read: $fail" >&2; exit 1
    fi
    cmp "$FAKE_STATE" "$WORK/fail-before.json" || { echo "failed read changed state: $fail" >&2; exit 1; }
    if FAKE_GSETTINGS_FAIL_GET="$fail" run_script --remove >"$WORK/fail-rm.out" 2>"$WORK/fail-rm.err"; then
        echo "remove succeeded despite failed read: $fail" >&2; exit 1
    fi
    cmp "$FAKE_STATE" "$WORK/fail-before.json" || { echo "failed remove read changed state: $fail" >&2; exit 1; }
done
existing_fixture
cp "$FAKE_STATE" "$WORK/writefail-before.json"
if FAKE_GSETTINGS_FAIL_SET="command" run_script >"$WORK/writefail.out" 2>"$WORK/writefail.err"; then
    echo "setup succeeded despite failed write" >&2; exit 1
fi
python3 - "$FAKE_STATE" "$WORK/writefail-before.json" <<'PY'
import json, sys
assert json.load(open(sys.argv[1])) == json.load(open(sys.argv[2]))
PY
existing_fixture
cp "$FAKE_STATE" "$WORK/verifyfail-before.json"
if BINDING='<Super>j' FAKE_GSETTINGS_CORRUPT_NEW_BINDING=1 run_script >"$WORK/verifyfail.out" 2>"$WORK/verifyfail.err"; then
    echo "setup succeeded despite corrupt new binding verification" >&2; exit 1
fi
grep -qi "verification failed" "$WORK/verifyfail.err" || { cat "$WORK/verifyfail.err" >&2; exit 1; }
python3 - "$FAKE_STATE" "$WORK/verifyfail-before.json" <<'PY'
import json, sys
assert json.load(open(sys.argv[1])) == json.load(open(sys.argv[2]))
PY
existing_fixture
cp "$FAKE_STATE" "$WORK/removefail-before.json"
if FAKE_GSETTINGS_FAIL_SET="custom-keybindings" run_script --remove >"$WORK/removefail.out" 2>"$WORK/removefail.err"; then
    echo "remove succeeded despite failed write" >&2; exit 1
fi
python3 - "$FAKE_STATE" "$WORK/removefail-before.json" <<'PY'
import json, sys
assert json.load(open(sys.argv[1])) == json.load(open(sys.argv[2]))
PY
echo "script failure/rollback protection OK"

echo "setup-shortcut.sh tests OK"
