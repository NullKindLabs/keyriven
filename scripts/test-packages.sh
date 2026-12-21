#!/usr/bin/env bash
# Validate the generated .deb and AppImage without any network access:
# checksums, package metadata, extracted contents, engine protocol smoke,
# and (when passwordless sudo is available, or KEYRIVEN_REQUIRE_INSTALL=1)
# an actual dpkg install test.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST_DIR="${DIST_DIR:-$ROOT/dist}"
REQUIRE_INSTALL="${KEYRIVEN_REQUIRE_INSTALL:-0}"

shopt -s nullglob
debs=("$DIST_DIR"/keyriven_*_amd64.deb)
appimages=("$DIST_DIR"/keyriven-*-x86_64.AppImage)
if [ "${#debs[@]}" -ne 1 ] || [ "${#appimages[@]}" -ne 1 ]; then
    echo "error: expected one .deb and one .AppImage in $DIST_DIR" >&2
    exit 1
fi
if [ ! -f "$DIST_DIR/SHA256SUMS" ]; then
    echo "error: missing $DIST_DIR/SHA256SUMS" >&2
    exit 1
fi

for asset in "${debs[@]}" "${appimages[@]}"; do
    name="$(basename "$asset")"
    case "$name" in
        *"~"*)
            echo "error: published asset filename must not contain '~': $name" >&2
            exit 1
            ;;
    esac
done

echo "== Verifying SHA256SUMS =="
(cd "$DIST_DIR" && sha256sum -c SHA256SUMS)

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

smoke_engine() {
    local bin="$1"
    local work="$2"
    mkdir -p "$work/home" "$work/data" "$work/xdg-config" "$work/xdg-data"
    cat > "$work/config.json" <<'JSON'
{"search":{"roots":[],"timeout_ms":500},"history":{"enabled":false},"mcp":{"servers":[]}}
JSON
    python3 - "$bin" "$work" <<'PY'
import json
import os
import subprocess
import sys

bin_path, work = sys.argv[1], sys.argv[2]
env = os.environ.copy()
env.update({
    "HOME": os.path.join(work, "home"),
    "KEYRIVEN_ENGINE_CONFIG": os.path.join(work, "config.json"),
    "KEYRIVEN_ENGINE_DATA_DIR": os.path.join(work, "data"),
    "XDG_CONFIG_HOME": os.path.join(work, "xdg-config"),
    "XDG_DATA_HOME": os.path.join(work, "xdg-data"),
})
proc = subprocess.Popen(
    [bin_path], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    stderr=subprocess.PIPE, text=True, env=env,
)

def request(obj):
    proc.stdin.write(json.dumps(obj) + "\n")
    proc.stdin.flush()
    line = proc.stdout.readline()
    assert line, proc.stderr.read()
    return json.loads(line)

calc = request({"id": 1, "op": "search", "query": "= 6*7"})
assert calc["id"] == 1 and calc["error"] is None, calc
assert calc["items"] == [{
    "title": "42", "subtitle": "Calculator", "action": "copy", "value": "42"
}], calc
confirm = request({"id": 2, "op": "search", "query": "> printf package-smoke"})
assert confirm["id"] == 2 and confirm["error"] is None, confirm
item = confirm["items"][0]
assert item["action"] == "confirm" and item["value"].startswith("act_"), confirm
run = request({"id": 3, "op": "run", "value": item["value"]})
assert run["id"] == 3 and run["error"] is None, run
assert run["items"] == [{
    "title": "Command output", "subtitle": "Shell",
    "action": "display", "value": "package-smoke"
}], run
proc.stdin.close()
assert proc.wait(timeout=5) == 0, proc.stderr.read()
PY
}

assert_libs_resolve() {
    if ldd "$1" | grep -q "not found"; then
        ldd "$1" >&2
        echo "error: unresolved shared libraries in $1" >&2
        exit 1
    fi
}

smoke_monitor() {
    local bin="$1"
    local fixture="$ROOT/crates/engine/tests/fixtures/monitor/root"
    python3 - "$bin" "$fixture" <<'PY'
import json
import subprocess
import sys

bin_path, fixture = sys.argv[1], sys.argv[2]
fixture_run = subprocess.run(
    [bin_path, "--root", fixture, "--interval-ms", "10", "--top", "2", "--json"],
    capture_output=True,
    text=True,
    check=True,
)
snapshot = json.loads(fixture_run.stdout)
assert snapshot["schemaVersion"] == 1, snapshot
assert snapshot["host"]["hostname"] == "demo-workstation", snapshot["host"]
assert snapshot["battery"]["capacityPercent"] == 82.0, snapshot.get("battery")
assert snapshot["battery"]["cycleCount"] == 123, snapshot.get("battery")
assert snapshot["cpu"]["temperatureC"] == 54.0, snapshot["cpu"]
assert len(snapshot["processes"]) == 2, snapshot["processes"]

live_run = subprocess.run(
    [bin_path, "--interval-ms", "10", "--top", "3"],
    capture_output=True,
    text=True,
    check=True,
)
live = json.loads(live_run.stdout)
assert live["schemaVersion"] == 1, live
assert live["cpu"]["cores"] >= 1, live["cpu"]
assert 0.0 <= live["cpu"]["usagePercent"] <= 100.0, live["cpu"]
PY
}

echo "== Checking .deb metadata =="
deb="${debs[0]}"
deb_name="$(basename "$deb")"
deb_asset_version="${deb_name#keyriven_}"
deb_asset_version="${deb_asset_version%_amd64.deb}"
expected_deb_version="${deb_asset_version//-/'~'}"
deb_package="$(dpkg-deb -f "$deb" Package)"
deb_version="$(dpkg-deb -f "$deb" Version)"
[ "$deb_package" = "keyriven" ] || {
    echo "error: unexpected Debian package name: $deb_package" >&2
    exit 1
}
[ "$deb_version" = "$expected_deb_version" ] || {
    echo "error: Debian Version '$deb_version' != expected '$expected_deb_version'" >&2
    exit 1
}
echo "package=$deb_package version=$deb_version (asset version $deb_asset_version)"

echo "== Checking .deb =="
dpkg-deb --info "$deb" >/dev/null
contents="$(dpkg-deb --contents "$deb")"
for path in \
    ./usr/bin/keyriven \
    ./usr/bin/keyriven-engine \
    ./usr/bin/keyriven-monitor \
    ./usr/share/applications/keyriven.desktop \
    ./usr/share/icons/hicolor/scalable/apps/keyriven.svg; do
    grep -Fq "$path" <<< "$contents" || {
        echo "error: .deb is missing $path" >&2
        exit 1
    }
done
DEB_EXTRACT="$WORK/deb-extract"
dpkg-deb -x "$deb" "$DEB_EXTRACT"
test -x "$DEB_EXTRACT/usr/bin/keyriven"
test -x "$DEB_EXTRACT/usr/bin/keyriven-engine"
test -x "$DEB_EXTRACT/usr/bin/keyriven-monitor"
grep -qx "Exec=keyriven" "$DEB_EXTRACT/usr/share/applications/keyriven.desktop"
grep -qx "Icon=keyriven" "$DEB_EXTRACT/usr/share/applications/keyriven.desktop"
assert_libs_resolve "$DEB_EXTRACT/usr/bin/keyriven"
assert_libs_resolve "$DEB_EXTRACT/usr/bin/keyriven-engine"
assert_libs_resolve "$DEB_EXTRACT/usr/bin/keyriven-monitor"
smoke_engine "$DEB_EXTRACT/usr/bin/keyriven-engine" "$WORK/smoke-extracted-deb"
smoke_monitor "$DEB_EXTRACT/usr/bin/keyriven-monitor"
echo "extracted .deb OK"

SUDO=()
CAN_INSTALL=0
if [ "$(id -u)" -eq 0 ]; then
    CAN_INSTALL=1
elif command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
    SUDO=(sudo)
    CAN_INSTALL=1
fi
if [ "$CAN_INSTALL" -eq 1 ]; then
    "${SUDO[@]}" dpkg -i "$deb"
    test -x /usr/bin/keyriven
    test -x /usr/bin/keyriven-engine
    test -x /usr/bin/keyriven-monitor
    test -f /usr/share/applications/keyriven.desktop
    test -f /usr/share/icons/hicolor/scalable/apps/keyriven.svg
    assert_libs_resolve /usr/bin/keyriven
    smoke_engine /usr/bin/keyriven-engine "$WORK/smoke-installed-deb"
    smoke_monitor /usr/bin/keyriven-monitor
    echo "installed .deb OK"
elif [ "$REQUIRE_INSTALL" = "1" ]; then
    echo "error: dpkg install test required but passwordless sudo is unavailable" >&2
    exit 1
else
    echo "note: skipping dpkg install test (passwordless sudo unavailable)"
fi

echo "== Checking AppImage =="
appimage="${appimages[0]}"
test -x "$appimage"
"$appimage" --appimage-version >/dev/null
APPIMAGE_EXTRACT_DIR="$WORK/appimage-extract"
mkdir -p "$APPIMAGE_EXTRACT_DIR"
(cd "$APPIMAGE_EXTRACT_DIR" && "$appimage" --appimage-extract >/dev/null)
APPROOT="$APPIMAGE_EXTRACT_DIR/squashfs-root"
test -x "$APPROOT/AppRun"
test -x "$APPROOT/usr/bin/keyriven"
test -x "$APPROOT/usr/bin/keyriven-engine"
test -x "$APPROOT/usr/bin/keyriven-monitor"
grep -qx "Exec=keyriven" "$APPROOT/keyriven.desktop"
grep -qx "Icon=keyriven" "$APPROOT/keyriven.desktop"
test -f "$APPROOT/keyriven.svg"
grep -qx "Exec=keyriven" "$APPROOT/usr/share/applications/keyriven.desktop"
test -f "$APPROOT/usr/share/icons/hicolor/scalable/apps/keyriven.svg"
assert_libs_resolve "$APPROOT/usr/bin/keyriven"
assert_libs_resolve "$APPROOT/usr/bin/keyriven-engine"
assert_libs_resolve "$APPROOT/usr/bin/keyriven-monitor"
smoke_engine "$APPROOT/usr/bin/keyriven-engine" "$WORK/smoke-appimage"
smoke_monitor "$APPROOT/usr/bin/keyriven-monitor"
echo "extracted AppImage OK"
