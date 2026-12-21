#!/usr/bin/env bash
# Native macOS smoke test for the packaged artifact: extract the zip into a
# temporary directory, verify bundle structure/signature/architecture, ensure
# the shared Rust core is statically linked, then run the bundle's `--smoke`
# checks against real installed apps and the bundled core.
# Verified tool layout: only standard /usr/bin tools available on macos-15
# hosted images (ditto, plutil, codesign, lipo, otool, shasum) are required.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST_DIR="${DIST_DIR:-$ROOT/dist/ports/macos}"
ZIP="${1:-}"
if [ -z "$ZIP" ]; then
    ZIP="$(ls -1 "$DIST_DIR"/Keyriven-*-macos-universal-unsigned.zip 2>/dev/null | tail -1 || true)"
fi
if [ -z "$ZIP" ] || [ ! -f "$ZIP" ]; then
    echo "error: macOS zip not found (pass a path or run ./scripts/macos-build.sh first)" >&2
    exit 1
fi
if [ "$(uname -s)" != "Darwin" ]; then
    echo "error: macOS smoke must run on macOS (got $(uname -s))" >&2
    exit 1
fi

# ditto/plutil/codesign/lipo/otool live in /usr/bin on macOS; fail clearly if absent.
for tool in /usr/bin/ditto /usr/bin/plutil /usr/bin/codesign /usr/bin/lipo /usr/bin/otool /usr/bin/shasum; do
    if [ ! -x "$tool" ]; then
        echo "error: required macOS tool missing: $tool" >&2
        exit 1
    fi
done

echo "== Verifying sha256 sidecar =="
if [ -f "$ZIP.sha256" ]; then
    ( cd "$(dirname "$ZIP")" && shasum -a 256 -c "$(basename "$ZIP").sha256" )
else
    echo "warning: no sha256 sidecar next to $ZIP" >&2
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/keyriven-macos-smoke.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
/usr/bin/ditto -x -k "$ZIP" "$WORK/extracted"
APP="$WORK/extracted/Keyriven.app"
if [ ! -d "$APP" ]; then
    echo "error: Keyriven.app missing from zip" >&2
    exit 1
fi
BINARY="$APP/Contents/MacOS/Keyriven"
PLIST="$APP/Contents/Info.plist"
if [ ! -x "$BINARY" ] || [ ! -f "$PLIST" ] || [ ! -f "$APP/Contents/Resources/AppIcon.icns" ]; then
    echo "error: incomplete app bundle in zip" >&2
    exit 1
fi
/usr/bin/plutil -lint "$PLIST"
BUNDLE_ID="$(/usr/bin/plutil -extract CFBundleIdentifier raw -o - "$PLIST")"
if [ "$BUNDLE_ID" != "io.github.prakhar-1005.keyriven.macos" ]; then
    echo "error: unexpected bundle identifier: $BUNDLE_ID" >&2
    exit 1
fi

ARCHS="$(/usr/bin/lipo -archs "$BINARY")"
echo "zip binary architectures: $ARCHS"
printf '%s\n' "$ARCHS" | grep -q 'arm64'
printf '%s\n' "$ARCHS" | grep -q 'x86_64'
/usr/bin/codesign --verify --deep --strict "$APP"
if /usr/bin/otool -L "$BINARY" | grep -q 'keyriven_core'; then
    echo "error: bundle links a dynamic keyriven_core instead of the statically linked core" >&2
    exit 1
fi
echo "bundle structure, ad-hoc signature and static Rust core verified"

echo "== Running packaged --smoke checks =="
REPORT="$WORK/smoke-report.json"
STDOUT_REPORT="$WORK/smoke-stdout.json"
"$BINARY" --smoke --smoke-report "$REPORT" > "$STDOUT_REPORT"
SMOKE_OK="$(/usr/bin/plutil -extract ok raw -o - "$REPORT")"
APP_COUNT="$(/usr/bin/plutil -extract appCount raw -o - "$REPORT")"
if [ "$SMOKE_OK" != "true" ]; then
    cat "$REPORT" >&2
    echo "error: packaged smoke checks failed" >&2
    exit 1
fi
if [ "$APP_COUNT" -le 0 ]; then
    cat "$REPORT" >&2
    echo "error: packaged smoke discovered no installed apps" >&2
    exit 1
fi
cat "$REPORT"
echo "macOS packaged smoke passed: $ZIP (apps discovered: $APP_COUNT)"
