#!/usr/bin/env bash
# Keyriven Monitor core checks (Linux): shared header sync, formatting, strict
# Clippy, full Rust tests (fixtures, failure cases, helper CLI), helper build
# and JSON smoke for fixture, empty and live hosts. Uses caller-supplied cargo.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MANIFEST="$ROOT/crates/engine/Cargo.toml"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}"

echo "== Shared core header sync =="
cmp "$ROOT/crates/engine/include/keyriven_core.h" \
    "$ROOT/apps/macos/Sources/CKeyrivenCore/include/keyriven_core.h"
echo "header copies match"

echo "== cargo fmt --check =="
cargo fmt --manifest-path "$MANIFEST" --check

echo "== cargo clippy --all-targets --locked -D warnings =="
cargo clippy --manifest-path "$MANIFEST" --all-targets --locked \
    -j "$CARGO_BUILD_JOBS" -- -D warnings

echo "== cargo test --locked (engine + monitor) =="
cargo test --manifest-path "$MANIFEST" --locked -j "$CARGO_BUILD_JOBS"

echo "== keyriven-monitor helper build and JSON smoke =="
cargo build --manifest-path "$MANIFEST" --locked --bin keyriven-monitor \
    -j "$CARGO_BUILD_JOBS"
HELPER="$ROOT/crates/engine/target/debug/keyriven-monitor"
FIXTURE="$ROOT/crates/engine/tests/fixtures/monitor/root"
python3 - "$HELPER" "$FIXTURE" <<'PY'
import json
import subprocess
import sys

helper, fixture = sys.argv[1], sys.argv[2]


def run(args):
    proc = subprocess.run([helper, *args], capture_output=True, text=True, check=True)
    return json.loads(proc.stdout)


snap = run(["--root", fixture, "--interval-ms", "10", "--top", "3", "--json"])
assert snap["schemaVersion"] == 1, snap
assert snap["host"]["hostname"] == "demo-workstation", snap["host"]
assert snap["battery"]["capacityPercent"] == 82.0, snap["battery"]
assert snap["battery"]["cycleCount"] == 123, snap["battery"]
assert snap["cpu"]["temperatureC"] == 54.0, snap["cpu"]
assert 0 <= snap["cpu"]["usagePercent"] <= 100, snap["cpu"]
assert len(snap["processes"]) == 3, snap["processes"]
assert snap["memory"]["totalBytes"] > 0, snap["memory"]

# Missing-sensor simulation: a root without proc/sys/etc still yields valid JSON
# with graceful nulls and a missing list instead of failing.
empty = run(["--root", fixture + "/does-not-exist", "--interval-ms", "10"])
assert empty["schemaVersion"] == 1 and empty["cpu"]["cores"] >= 1, empty
assert empty.get("memory") is None and empty.get("battery") is None, empty
assert "battery" in empty["missing"] and "memory" in empty["missing"], empty

live = run(["--interval-ms", "10", "--top", "3"])
assert live["schemaVersion"] == 1 and live["cpu"]["cores"] >= 1, live["cpu"]
assert 0.0 <= live["cpu"]["usagePercent"] <= 100.0, live["cpu"]
print("keyriven-monitor JSON smoke OK")
PY

echo "Keyriven Monitor core checks passed."
