#!/usr/bin/env bash
# Reproducible universal macOS port build on a native macOS host.
#
# 1. builds the shared Rust core static library for arm64 + x86_64 and lipos
#    them into one universal libkeyriven_core.a;
# 2. runs the Swift bridge tests (which call the real Rust core) on the host;
# 3. builds Keyriven.app with SwiftPM (arm64 + x86_64);
# 4. ad-hoc signs the bundle (still unsigned/unnotarized for distribution);
# 5. creates dist/ports/macos/Keyriven-<version>-macos-universal-unsigned.zip
#    plus a read-only drag-install DMG
#    (dist/ports/macos/Keyriven-<version>-macos-universal-unsigned.dmg) and
#    sha256 sidecars for both, keeping zip support alongside the DMG.
#
# Requires: Xcode command line tools (Swift 5.9+), Rust stable with targets
#   rustup target add aarch64-apple-darwin x86_64-apple-darwin
# CI runner: macos-15 arm64 (GitHub retired macos-14 on 2026-11-02; the Intel
# counterpart is macos-15-intel). Both architectures are built, so the script
# works on either an Apple silicon or Intel macOS host.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="${VERSION:-0.1.0}"
VERSION="${VERSION#v}"
DIST_DIR="${DIST_DIR:-$ROOT/dist/ports/macos}"
CORE_DIR="$ROOT/crates/engine"
CORE_INCLUDE="$CORE_DIR/include/keyriven_core.h"
SWIFT_INCLUDE="$ROOT/apps/macos/Sources/CKeyrivenCore/include/keyriven_core.h"
SWIFT_PACKAGE="$ROOT/apps/macos"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}"

case "$VERSION" in
    [0-9]*) ;;
    *)
        echo "error: VERSION must start with a digit (got '$VERSION')" >&2
        exit 2
        ;;
esac
case "$VERSION" in
    *[!0-9A-Za-z.+~-]*)
        echo "error: VERSION contains unsupported characters: '$VERSION'" >&2
        exit 2
        ;;
esac

if [ "$(uname -s)" != "Darwin" ]; then
    echo "error: macOS build must run on macOS (got $(uname -s))" >&2
    exit 1
fi

for tool in cargo rustup swift lipo plutil codesign ditto hdiutil shasum; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: required tool not found on PATH: $tool" >&2
        exit 1
    fi
done

echo "== Shared core header sync =="
cmp "$CORE_INCLUDE" "$SWIFT_INCLUDE"

echo "== Building Rust core static libraries (arm64 + x86_64) =="
INSTALLED_TARGETS="$(rustup target list --installed)"
for target in aarch64-apple-darwin x86_64-apple-darwin; do
    if ! printf '%s\n' "$INSTALLED_TARGETS" | grep -qx "$target"; then
        echo "error: missing Rust target $target; run: rustup target add aarch64-apple-darwin x86_64-apple-darwin" >&2
        exit 1
    fi
    cargo build --manifest-path "$CORE_DIR/Cargo.toml" --lib --release --locked \
        --target "$target" -j "$CARGO_BUILD_JOBS"
done

UNIVERSAL_DIR="$DIST_DIR/core"
mkdir -p "$UNIVERSAL_DIR"
UNIVERSAL_LIB="$UNIVERSAL_DIR/libkeyriven_core.a"
lipo -create \
    "$CORE_DIR/target/aarch64-apple-darwin/release/libkeyriven_core.a" \
    "$CORE_DIR/target/x86_64-apple-darwin/release/libkeyriven_core.a" \
    -output "$UNIVERSAL_LIB"
rm -f "$UNIVERSAL_DIR"/libkeyriven_core.dylib "$UNIVERSAL_DIR"/libkeyriven_core.so

echo "== Swift bridge tests against the real Rust core =="
export LIBRARY_PATH="$UNIVERSAL_DIR${LIBRARY_PATH:+:$LIBRARY_PATH}"
swift test --package-path "$SWIFT_PACKAGE" -Xlinker -L"$UNIVERSAL_DIR"

echo "== Building universal Keyriven.app =="
swift build --package-path "$SWIFT_PACKAGE" -c release --arch arm64 --arch x86_64 \
    -Xlinker -L"$UNIVERSAL_DIR"
BIN_DIR="$(swift build --package-path "$SWIFT_PACKAGE" -c release --arch arm64 --arch x86_64 --show-bin-path)"
APP_BIN="$BIN_DIR/Keyriven"
if [ ! -x "$APP_BIN" ]; then
    echo "error: built executable not found at $APP_BIN" >&2
    exit 1
fi

STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/keyriven-macos-stage.XXXXXX")"
trap 'rm -rf "$STAGE_DIR"' EXIT
APP="$STAGE_DIR/Keyriven.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$APP_BIN" "$APP/Contents/MacOS/Keyriven"
chmod 755 "$APP/Contents/MacOS/Keyriven"
cp "$SWIFT_PACKAGE/Resources/Info.plist" "$APP/Contents/Info.plist"
cp "$SWIFT_PACKAGE/Resources/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"
cp "$ROOT/LICENSE" "$APP/Contents/Resources/LICENSE"
plutil -replace CFBundleShortVersionString -string "$VERSION" "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"

ARCHS="$(lipo -archs "$APP/Contents/MacOS/Keyriven")"
printf '%s\n' "$ARCHS" | grep -q 'arm64'
printf '%s\n' "$ARCHS" | grep -q 'x86_64'
echo "universal binary architectures: $ARCHS"

# Ensure the Rust component is statically linked (no missing dylib at runtime).
if otool -L "$APP/Contents/MacOS/Keyriven" | grep -q 'keyriven_core'; then
    echo "error: Keyriven unexpectedly links a dynamic keyriven_core library" >&2
    exit 1
fi

# Ad-hoc signature only: required for local Apple Silicon execution, not a
# Developer ID signature and not notarized.
codesign --force --sign - "$APP"
codesign --verify --deep --strict "$APP"

echo "== Packaging unsigned zip =="
ZIP_NAME="Keyriven-${VERSION}-macos-universal-unsigned.zip"
ZIP_PATH="$DIST_DIR/$ZIP_NAME"
rm -f "$ZIP_PATH" "$ZIP_PATH.sha256"
( cd "$STAGE_DIR" && ditto -c -k --keepParent --norsrc Keyriven.app "$ZIP_PATH" )
( cd "$DIST_DIR" && shasum -a 256 "$ZIP_NAME" > "$ZIP_NAME.sha256" )

echo "== Packaging read-only drag-install DMG =="
"$ROOT/scripts/macos-dmg.sh" --app "$APP" --version "$VERSION" --dist-dir "$DIST_DIR"
DMG_NAME="Keyriven-${VERSION}-macos-universal-unsigned.dmg"
DMG_PATH="$DIST_DIR/$DMG_NAME"

echo "Built zip: $ZIP_PATH"
cat "$ZIP_PATH.sha256"
echo "Built dmg: $DMG_PATH"
cat "$DMG_PATH.sha256"
echo "Run ./scripts/macos-smoke.sh \"$ZIP_PATH\" and ./scripts/macos-dmg-smoke.sh \"$DMG_PATH\" to smoke test both artifacts."
