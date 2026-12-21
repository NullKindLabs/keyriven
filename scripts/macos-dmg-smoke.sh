#!/usr/bin/env bash
# Native macOS verification for the packaged DMG:
# 1. verifies the .dmg.sha256 sidecar;
# 2. attaches the DMG with hdiutil -readonly -nobrowse and confirms the mount
#    is read-only and rejects writes;
# 3. confirms top-level Contents = Keyriven.app + Applications -> /Applications
#    symlink for drag install;
# 4. validates Info.plist/bundle id/version, universal arm64 + x86_64 binary,
#    codesign --verify --deep --strict integrity, ad-hoc signature details and
#    statically linked Rust core (no dynamic keyriven_core);
# 5. when given the matching zip (and optionally its expected SHA256), extracts
#    the zip with ditto and proves the mounted app tree is identical;
# 6. runs Keyriven --smoke from the mounted bundle and validates the JSON report;
# 7. detaches the image.
#
# Usage: ./scripts/macos-dmg-smoke.sh [<path.dmg>] [--zip <zip>] [--zip-sha256 <hex>] [--version <version>]
# With no DMG argument, uses the newest Keyriven-*-macos-universal-unsigned.dmg
# under dist/ports/macos and compares it against its side-by-side zip if present.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST_DIR="${DIST_DIR:-$ROOT/dist/ports/macos}"
DMG=""
ZIP=""
EXPECTED_ZIP_SHA256=""
EXPECTED_VERSION=""

usage() {
    cat <<'EOF'
Usage: ./scripts/macos-dmg-smoke.sh [<path.dmg>] [--zip <zip>] [--zip-sha256 <hex>] [--version <version>]
With no DMG argument, uses the newest Keyriven-*-macos-universal-unsigned.dmg
under dist/ports/macos and compares it against its side-by-side zip if present.
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --dmg)
            [ "$#" -ge 2 ] || { echo "error: --dmg requires a path" >&2; exit 2; }
            DMG="$2"
            shift 2
            ;;
        --zip)
            [ "$#" -ge 2 ] || { echo "error: --zip requires a path" >&2; exit 2; }
            ZIP="$2"
            shift 2
            ;;
        --zip-sha256)
            [ "$#" -ge 2 ] || { echo "error: --zip-sha256 requires a value" >&2; exit 2; }
            EXPECTED_ZIP_SHA256="$2"
            shift 2
            ;;
        --version)
            [ "$#" -ge 2 ] || { echo "error: --version requires a value" >&2; exit 2; }
            EXPECTED_VERSION="$2"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        -*)
            echo "error: unknown argument: $1" >&2
            usage >&2
            exit 2
            ;;
        *)
            if [ -n "$DMG" ]; then
                echo "error: unexpected argument: $1" >&2
                exit 2
            fi
            DMG="$1"
            shift
            ;;
    esac
done

if [ -n "$EXPECTED_ZIP_SHA256" ]; then
    EXPECTED_ZIP_SHA256="$(printf '%s' "$EXPECTED_ZIP_SHA256" | tr 'A-F' 'a-f')"
    case "$EXPECTED_ZIP_SHA256" in
        *[!0-9a-f]*|"")
            echo "error: --zip-sha256 must be 64 hex characters" >&2
            exit 2
            ;;
    esac
    if [ "${#EXPECTED_ZIP_SHA256}" -ne 64 ]; then
        echo "error: --zip-sha256 must be 64 hex characters" >&2
        exit 2
    fi
fi

if [ "$(uname -s)" != "Darwin" ]; then
    echo "error: macOS DMG smoke must run on macOS (got $(uname -s))" >&2
    exit 1
fi

for tool in /usr/bin/hdiutil /usr/bin/ditto /usr/bin/plutil /usr/bin/codesign /usr/bin/lipo /usr/bin/otool /usr/bin/shasum; do
    if [ ! -x "$tool" ]; then
        echo "error: required macOS tool missing: $tool" >&2
        exit 1
    fi
done

if [ -z "$DMG" ]; then
    DMG="$(ls -1 "$DIST_DIR"/Keyriven-*-macos-universal-unsigned.dmg 2>/dev/null | tail -1 || true)"
fi
if [ -z "$DMG" ] || [ ! -f "$DMG" ]; then
    echo "error: macOS DMG not found (pass a path or run ./scripts/macos-dmg.sh first)" >&2
    exit 1
fi
DMG_DIR="$(cd "$(dirname "$DMG")" && pwd)"
DMG="$(cd "$DMG_DIR" && pwd)/$(basename "$DMG")"
if [ -z "$ZIP" ]; then
    CANDIDATE_ZIP="${DMG%.dmg}.zip"
    if [ -f "$CANDIDATE_ZIP" ]; then
        ZIP="$CANDIDATE_ZIP"
    fi
fi
if [ -n "$ZIP" ]; then
    if [ ! -f "$ZIP" ]; then
        echo "error: comparison zip not found: $ZIP" >&2
        exit 1
    fi
    ZIP_DIR="$(cd "$(dirname "$ZIP")" && pwd)"
    ZIP="$ZIP_DIR/$(basename "$ZIP")"
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/keyriven-macos-dmg-smoke.XXXXXX")"
MOUNT="$WORK/mnt"
MOUNTED=0
cleanup() {
    if [ "$MOUNTED" = "1" ]; then
        /usr/bin/hdiutil detach "$MOUNT" -quiet 2>/dev/null \
            || /usr/bin/hdiutil detach "$MOUNT" -force -quiet 2>/dev/null \
            || true
    fi
    rm -rf "$WORK" 2>/dev/null || true
}
trap cleanup EXIT

sha256_file() {
    /usr/bin/shasum -a 256 "$1" | awk '{print $1}'
}

write_file_manifest() {
    local dir="$1" out="$2" rel mode hash
    (
        cd "$dir"
        find . -type f -print | LC_ALL=C sort | while IFS= read -r rel; do
            mode="$(stat -f '%Sp' "$rel")"
            hash="$(/usr/bin/shasum -a 256 "$rel" | awk '{print $1}')"
            printf '%s %s %s\n' "$rel" "$mode" "$hash"
        done
    ) > "$out"
}

write_link_manifest() {
    local dir="$1" out="$2" rel
    (
        cd "$dir"
        find . -type l -print | LC_ALL=C sort | while IFS= read -r rel; do
            printf '%s -> %s\n' "$rel" "$(readlink "$rel")"
        done
    ) > "$out"
}

write_dir_manifest() {
    local dir="$1" out="$2"
    ( cd "$dir" && find . -type d -print | LC_ALL=C sort ) > "$out"
}

echo "== Verifying DMG sha256 sidecar =="
if [ ! -f "$DMG.sha256" ]; then
    echo "error: missing sha256 sidecar: $DMG.sha256" >&2
    exit 1
fi
if ! grep -Eq "^[0-9a-fA-F]{64}  $(basename "$DMG")\$" "$DMG.sha256"; then
    echo "error: sidecar does not reference $(basename "$DMG") in shasum format" >&2
    cat "$DMG.sha256" >&2
    exit 1
fi
( cd "$DMG_DIR" && /usr/bin/shasum -a 256 -c "$(basename "$DMG").sha256" )
echo "DMG sha256: $(sha256_file "$DMG")"

if [ -n "$ZIP" ]; then
    ZIP_BASE="$(basename "$ZIP")"
    if [ -n "$EXPECTED_ZIP_SHA256" ]; then
        ACTUAL_ZIP_SHA256="$(sha256_file "$ZIP")"
        if [ "$ACTUAL_ZIP_SHA256" != "$EXPECTED_ZIP_SHA256" ]; then
            echo "error: zip SHA256 mismatch: expected $EXPECTED_ZIP_SHA256, got $ACTUAL_ZIP_SHA256" >&2
            exit 1
        fi
        echo "zip matches expected sha256: $ACTUAL_ZIP_SHA256"
    fi
    if [ -f "$ZIP.sha256" ]; then
        ( cd "$ZIP_DIR" && /usr/bin/shasum -a 256 -c "$ZIP_BASE.sha256" )
    elif [ -z "$EXPECTED_ZIP_SHA256" ]; then
        echo "error: no zip sha256 verification available (need sidecar or --zip-sha256)" >&2
        exit 1
    fi
    echo "== Extracting checksum-verified zip for app identity comparison =="
    /usr/bin/ditto -x -k "$ZIP" "$WORK/zip-extracted"
    EXPECTED_APP="$WORK/zip-extracted/Keyriven.app"
    if [ ! -d "$EXPECTED_APP" ]; then
        echo "error: Keyriven.app missing from zip" >&2
        exit 1
    fi
fi

echo "== Mounting DMG read-only =="
mkdir -p "$MOUNT"
if ! /usr/bin/hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$MOUNT" "$DMG" > "$WORK/attach.log"; then
    cat "$WORK/attach.log" >&2
    echo "error: hdiutil attach failed for $DMG" >&2
    exit 1
fi
MOUNTED=1
cat "$WORK/attach.log"
MOUNT_REAL="$(cd "$MOUNT" && pwd -P)"

echo "== Verifying read-only mount =="
MOUNT_LINE="$(mount | grep -m 1 -F "$MOUNT_REAL" || true)"
if [ -z "$MOUNT_LINE" ]; then
    MOUNT_LINE="$(mount | grep -m 1 -F "$MOUNT (" || true)"
fi
if [ -z "$MOUNT_LINE" ]; then
    echo "error: could not find mount entry for $MOUNT_REAL" >&2
    mount >&2
    exit 1
fi
case "$MOUNT_LINE" in
    *read-only*) ;;
    *)
        echo "error: DMG mount is not read-only: $MOUNT_LINE" >&2
        exit 1
        ;;
esac
echo "read-only mount verified: $MOUNT_LINE"
if touch "$MOUNT_REAL/.keyriven-write-test" 2>/dev/null; then
    rm -f "$MOUNT_REAL/.keyriven-write-test" 2>/dev/null || true
    echo "error: read-only DMG mount accepted a write" >&2
    exit 1
fi
echo "write rejection verified on read-only mount"

echo "== Verifying drag-install layout =="
TOP_ENTRIES="$(cd "$MOUNT_REAL" && for p in *; do printf '%s\n' "$p"; done | LC_ALL=C sort | tr '\n' ' ')"
if [ "$TOP_ENTRIES" != "Applications Keyriven.app " ]; then
    echo "error: unexpected top-level DMG contents: $TOP_ENTRIES" >&2
    exit 1
fi
if [ ! -L "$MOUNT_REAL/Applications" ]; then
    echo "error: Applications symlink missing from DMG" >&2
    exit 1
fi
APPS_TARGET="$(readlink "$MOUNT_REAL/Applications")"
if [ "$APPS_TARGET" != "/Applications" ]; then
    echo "error: Applications symlink points to '$APPS_TARGET' instead of /Applications" >&2
    exit 1
fi
echo "drag-install layout verified: Keyriven.app + Applications -> $APPS_TARGET"

APP="$MOUNT_REAL/Keyriven.app"
BINARY="$APP/Contents/MacOS/Keyriven"
PLIST="$APP/Contents/Info.plist"
ICON="$APP/Contents/Resources/AppIcon.icns"
if [ ! -d "$APP" ] || [ ! -x "$BINARY" ] || [ ! -f "$PLIST" ] || [ ! -f "$ICON" ]; then
    echo "error: incomplete Keyriven.app bundle inside DMG" >&2
    exit 1
fi

echo "== Verifying mounted app bundle =="
/usr/bin/plutil -lint "$PLIST"
BUNDLE_ID="$(/usr/bin/plutil -extract CFBundleIdentifier raw -o - "$PLIST")"
if [ "$BUNDLE_ID" != "io.github.prakhar-1005.keyriven.macos" ]; then
    echo "error: unexpected bundle identifier: $BUNDLE_ID" >&2
    exit 1
fi
BUNDLE_VERSION="$(/usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$PLIST")"
if [ -n "$EXPECTED_VERSION" ] && [ "$BUNDLE_VERSION" != "$EXPECTED_VERSION" ]; then
    echo "error: bundle version '$BUNDLE_VERSION' does not match expected '$EXPECTED_VERSION'" >&2
    exit 1
fi
echo "bundle identifier: $BUNDLE_ID, version: $BUNDLE_VERSION"

ARCHS="$(/usr/bin/lipo -archs "$BINARY" | tr '\n' ' ')"
echo "DMG app architectures: $ARCHS"
case " $ARCHS " in
    *" arm64 "*) ;;
    *)
        echo "error: DMG app binary is not arm64: $ARCHS" >&2
        exit 1
        ;;
esac
case " $ARCHS " in
    *" x86_64 "*) ;;
    *)
        echo "error: DMG app binary is not x86_64: $ARCHS" >&2
        exit 1
        ;;
esac

/usr/bin/codesign --verify --deep --strict "$APP"
CODESIGN_INFO="$(/usr/bin/codesign -dv --verbose=2 "$APP" 2>&1)"
printf '%s\n' "$CODESIGN_INFO" | grep -E '^(Identifier|Format|Signature|TeamIdentifier)=' || true
if /usr/bin/otool -L "$BINARY" | grep -q 'keyriven_core'; then
    echo "error: DMG app links a dynamic keyriven_core library instead of the statically linked core" >&2
    exit 1
fi
if ! printf '%s\n' "$CODESIGN_INFO" | grep -q '^Signature=adhoc$'; then
    echo "error: expected ad-hoc signature (unsigned distribution build)" >&2
    exit 1
fi
echo "universal binary, codesign integrity (ad-hoc, not Developer ID/notarized) and static Rust core verified"

if [ -n "$ZIP" ]; then
    echo "== Comparing mounted app with checksum-verified zip app =="
    write_dir_manifest "$EXPECTED_APP" "$WORK/zip-app-dirs.txt"
    write_dir_manifest "$APP" "$WORK/dmg-app-dirs.txt"
    diff -u "$WORK/zip-app-dirs.txt" "$WORK/dmg-app-dirs.txt"
    write_file_manifest "$EXPECTED_APP" "$WORK/zip-app-files.txt"
    write_file_manifest "$APP" "$WORK/dmg-app-files.txt"
    diff -u "$WORK/zip-app-files.txt" "$WORK/dmg-app-files.txt"
    write_link_manifest "$EXPECTED_APP" "$WORK/zip-app-links.txt"
    write_link_manifest "$APP" "$WORK/dmg-app-links.txt"
    diff -u "$WORK/zip-app-links.txt" "$WORK/dmg-app-links.txt"
    echo "mounted Keyriven.app is identical to the checksum-verified zip app (directories, file modes, file SHA256s, symlinks)"
fi

echo "== Running packaged --smoke checks from read-only DMG mount =="
REPORT="$WORK/smoke-report.json"
STDOUT_REPORT="$WORK/smoke-stdout.json"
"$BINARY" --smoke --smoke-report "$REPORT" > "$STDOUT_REPORT"
if [ ! -f "$REPORT" ]; then
    cat "$STDOUT_REPORT" >&2
    echo "error: packaged smoke did not write a report" >&2
    exit 1
fi
SMOKE_OK="$(/usr/bin/plutil -extract ok raw -o - "$REPORT")"
APP_COUNT="$(/usr/bin/plutil -extract appCount raw -o - "$REPORT")"
REPORT_BUNDLE_ID="$(/usr/bin/plutil -extract bundleIdentifier raw -o - "$REPORT")"
if [ "$SMOKE_OK" != "true" ]; then
    cat "$REPORT" >&2
    echo "error: packaged DMG smoke checks failed" >&2
    exit 1
fi
if [ "$APP_COUNT" -le 0 ]; then
    cat "$REPORT" >&2
    echo "error: packaged DMG smoke discovered no installed apps" >&2
    exit 1
fi
if [ "$REPORT_BUNDLE_ID" != "io.github.prakhar-1005.keyriven.macos" ]; then
    cat "$REPORT" >&2
    echo "error: packaged DMG smoke reported unexpected bundle identifier: $REPORT_BUNDLE_ID" >&2
    exit 1
fi
cat "$REPORT"

echo "== Detaching DMG =="
if ! /usr/bin/hdiutil detach "$MOUNT" -quiet; then
    echo "error: failed to detach $MOUNT" >&2
    exit 1
fi
MOUNTED=0
echo "macOS DMG verification passed: $DMG (apps discovered: $APP_COUNT)"
