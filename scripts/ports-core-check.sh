#!/usr/bin/env bash
# Shared Rust core regression checks (Linux): formatting, strict Clippy, full
# existing engine tests, the portable ports layer + C ABI, and header sync.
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
cargo clippy --manifest-path "$MANIFEST" --all-targets --locked -j "$CARGO_BUILD_JOBS" -- -D warnings

echo "== cargo test --locked (Linux engine + shared core) =="
cargo test --manifest-path "$MANIFEST" --locked -j "$CARGO_BUILD_JOBS"

echo "== cargo build --lib --release --locked (rlib + staticlib + cdylib) =="
cargo build --manifest-path "$MANIFEST" --lib --release --locked -j "$CARGO_BUILD_JOBS"

echo "Shared core and Linux engine checks passed."
