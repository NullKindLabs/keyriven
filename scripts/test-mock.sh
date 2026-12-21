#!/usr/bin/env bash
# Offline verification: desktop unit/integration tests (mock engine +
# mock AI provider fixtures included) plus a direct protocol smoke
# against the mock engine. No network, no API key needed.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

# Uses cargo/pkg-config exactly as supplied by the caller's environment.
# With a nonstandard local toolchain or sysroot, export CARGO_HOME,
# RUSTUP_HOME, PATH, PKG_CONFIG_PATH, PKG_CONFIG_SYSROOT_DIR and
# LD_LIBRARY_PATH yourself before running; no path is hardcoded here.
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

echo "== cargo test (apps/desktop) =="
cargo test --manifest-path "$ROOT/apps/desktop/Cargo.toml" -j "$CARGO_BUILD_JOBS"

echo "== mock engine protocol smoke =="
SMOKE="$(printf '%s\n%s\n%s\n%s\n' \
    '{"id":1,"op":"search","query":"= 2+2"}' \
    '{"id":2,"op":"search","query":">echo hi"}' \
    '{"id":3,"op":"run","value":"mock-run:echo hi"}' \
    '{"id":4,"op":"search","query":"notes.txt"}' \
    | python3 "$ROOT/apps/desktop/tests/fixtures/mock_engine.py")"
echo "$SMOKE"
printf '%s' "$SMOKE" | grep -q '"value": "4"' || { echo "smoke failed: calculator"; exit 1; }
printf '%s' "$SMOKE" | grep -q 'mock-run:echo hi' || { echo "smoke failed: confirm token"; exit 1; }
printf '%s' "$SMOKE" | grep -q 'mock ran: echo hi' || { echo "smoke failed: run"; exit 1; }
# Plain search on the wire is what the desktop sends for a `/notes.txt` query
# (slash stripped locally); the mock must answer it as a file search.
printf '%s' "$SMOKE" | grep -q 'file:notes.txt' || { echo "smoke failed: plain file search"; exit 1; }
echo "mock engine smoke OK"

echo "== setup-shortcut.sh tests (fake gsettings, isolated) =="
"$ROOT/scripts/test-shortcut-setup.sh"
