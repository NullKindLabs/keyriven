#!/usr/bin/env bash
# Build the Keyriven desktop launcher (and the engine when its sources are
# present on this branch). Release profile by default; pass --debug for a
# debug build. Extra args are forwarded to cargo build.
#
# Uses cargo/pkg-config exactly as supplied by the caller's environment.
# With a nonstandard local toolchain or sysroot, export CARGO_HOME,
# RUSTUP_HOME, PATH, PKG_CONFIG_PATH, PKG_CONFIG_SYSROOT_DIR and
# LD_LIBRARY_PATH yourself before running; no path is hardcoded here.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROFILE=release
ARGS=()
for a in "$@"; do
    if [ "$a" = "--debug" ]; then PROFILE=debug; else ARGS+=("$a"); fi
done

export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

if [ ! -d "$ROOT/apps/desktop/src" ]; then
    echo "error: apps/desktop not found under $ROOT" >&2
    exit 1
fi

CARGO_FLAGS=()
[ "$PROFILE" = release ] && CARGO_FLAGS+=(--release)

echo "== Building keyriven (desktop) [$PROFILE] =="
cargo build "${CARGO_FLAGS[@]}" --manifest-path "$ROOT/apps/desktop/Cargo.toml" -j "$CARGO_BUILD_JOBS" "${ARGS[@]}"

if [ -d "$ROOT/crates/engine" ] && [ -f "$ROOT/crates/engine/Cargo.toml" ]; then
    echo "== Building keyriven-engine =="
    cargo build "${CARGO_FLAGS[@]}" --manifest-path "$ROOT/crates/engine/Cargo.toml" -j "$CARGO_BUILD_JOBS" "${ARGS[@]}"
else
    echo "== keyriven-engine sources not on this branch; skipping (install sibling binary next to keyriven) =="
fi

echo "Built: $ROOT/apps/desktop/target/$PROFILE/keyriven"
