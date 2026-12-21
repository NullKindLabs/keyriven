#!/usr/bin/env bash
# Reproducible read-only macOS DMG packaging on a native macOS host.
#
# Takes either an already ad-hoc-signed Keyriven.app (fresh build) or an exact
# released macOS zip (verified against its SHA256 before unpacking), stages
# Keyriven.app beside an Applications -> /Applications symlink for drag-install,
# and creates dist/ports/macos/Keyriven-<version>-macos-universal-unsigned.dmg
# plus a .dmg.sha256 sidecar with hdiutil (UDZO, read-only HFS+ image).
#
# The app bundle is copied byte-for-byte (ditto) and validated before imaging:
# universal arm64 + x86_64, bundle id/version, ad-hoc codesign integrity and
# statically linked Rust core. Nothing is re-signed or modified.
#
# Usage:
#   ./scripts/macos-dmg.sh --app <path/to/Keyriven.app> [--version <version>]
#   ./scripts/macos-dmg.sh --zip <released.zip> (--expected-sha256 <hex> | sidecar)
# Options: --dist-dir <dir>, --version <version>, --expected-sha256 <hex>
# Then verify the result with ./scripts/macos-dmg-smoke.sh <dmg>.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST_DIR="${DIST_DIR:-$ROOT/dist/ports/macos}"
VERSION="${VERSION:-}"
APP_SRC="${APP:-}"
ZIP_SRC="${ZIP:-}"
EXPECTED_SHA256="${EXPECTED_SHA256:-}"

usage() {
    cat <<'EOF'
Usage:
  ./scripts/macos-dmg.sh --app <path/to/Keyriven.app> [--version <version>]
  ./scripts/macos-dmg.sh --zip <released.zip> [--expected-sha256 <hex>]
Options: --dist-dir <dir>, --version <version>, --expected-sha256 <hex>
With --zip, the zip must be verified by --expected-sha256 and/or a .sha256 sidecar.
Then verify the result with ./scripts/macos-dmg-smoke.sh <dmg>.
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --app)
            [ "$#" -ge 2 ] || { echo "error: --app requires a path" >&2; exit 2; }
            APP_SRC="$2"
            shift 2
            ;;
        --zip)
            [ "$#" -ge 2 ] || { echo "error: --zip requires a path" >&2; exit 2; }
            ZIP_SRC="$2"
            shift 2
            ;;
        --version)
            [ "$#" -ge 2 ] || { echo "error: --version requires a value" >&2; exit 2; }
            VERSION="$2"
            shift 2
            ;;
        --dist-dir)
            [ "$#" -ge 2 ] || { echo "error: --dist-dir requires a path" >&2; exit 2; }
            DIST_DIR="$2"
            shift 2
            ;;
        --expected-sha256)
            [ "$#" -ge 2 ] || { echo "error: --expected-sha256 requires a value" >&2; exit 2; }
            EXPECTED_SHA256="$2"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "error: unknown argument: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

if [ -n "$APP_SRC" ] && [ -n "$ZIP_SRC" ]; then
    echo "error: pass exactly one of --app or --zip" >&2
    exit 2
fi
if [ -z "$APP_SRC" ] && [ -z "$ZIP_SRC" ]; then
    echo "error: pass --app <Keyriven.app> or --zip <released.zip>" >&2
    usage >&2
    exit 2
fi
if [ -n "$EXPECTED_SHA256" ]; then
    EXPECTED_SHA256="$(printf '%s' "$EXPECTED_SHA256" | tr 'A-F' 'a-f')"
    case "$EXPECTED_SHA256" in
        *[!0-9a-f]*|"")
            echo "error: --expected-sha256 must be 64 hex characters" >&2
            exit 2
            ;;
    esac
    if [ "${#EXPECTED_SHA256}" -ne 64 ]; then
        echo "error: --expected-sha256 must be 64 hex characters" >&2
        exit 2
    fi
fi

if [ "$(uname -s)" != "Darwin" ]; then
    echo "error: macOS DMG packaging must run on macOS (got $(uname -s))" >&2
    exit 1
fi

for tool in hdiutil ditto plutil codesign lipo otool shasum; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: required tool not found on PATH: $tool" >&2
        exit 1
    fi
done

sha256_file() {
    shasum -a 256 "$1" | awk '{print $1}'
}

WORK="$(mktemp -d "${TMPDIR:-/tmp}/keyriven-macos-dmg.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

if [ -n "$ZIP_SRC" ]; then
    if [ ! -f "$ZIP_SRC" ]; then
        echo "error: macOS zip not found: $ZIP_SRC" >&2
        exit 1
    fi
    ZIP_DIR="$(cd "$(dirname "$ZIP_SRC")" && pwd)"
    ZIP_BASE="$(basename "$ZIP_SRC")"
    if [ -n "$EXPECTED_SHA256" ]; then
        ACTUAL_ZIP_SHA256="$(sha256_file "$ZIP_SRC")"
        if [ "$ACTUAL_ZIP_SHA256" != "$EXPECTED_SHA256" ]; then
            echo "error: zip SHA256 mismatch: expected $EXPECTED_SHA256, got $ACTUAL_ZIP_SHA256" >&2
            exit 1
        fi
        echo "zip matches expected sha256: $ACTUAL_ZIP_SHA256"
    fi
    if [ -f "$ZIP_SRC.sha256" ]; then
        ( cd "$ZIP_DIR" && shasum -a 256 -c "$ZIP_BASE.sha256" )
    elif [ -z "$EXPECTED_SHA256" ]; then
        echo "error: --zip requires --expected-sha256 or a $ZIP_BASE.sha256 sidecar" >&2
        exit 1
    fi

    echo "== Extracting checksum-verified zip =="
    /usr/bin/ditto -x -k "$ZIP_SRC" "$WORK/extracted"
    APP_SRC="$WORK/extracted/Keyriven.app"
fi

if [ ! -d "$APP_SRC" ]; then
    echo "error: Keyriven.app not found at $APP_SRC" >&2
    exit 1
fi
APP_SRC="$(cd "$APP_SRC" && pwd -P)"
BINARY="$APP_SRC/Contents/MacOS/Keyriven"
PLIST="$APP_SRC/Contents/Info.plist"
ICON="$APP_SRC/Contents/Resources/AppIcon.icns"
if [ ! -x "$BINARY" ] || [ ! -f "$PLIST" ] || [ ! -f "$ICON" ]; then
    echo "error: incomplete Keyriven.app bundle at $APP_SRC" >&2
    exit 1
fi

/usr/bin/plutil -lint "$PLIST"
BUNDLE_ID="$(/usr/bin/plutil -extract CFBundleIdentifier raw -o - "$PLIST")"
if [ "$BUNDLE_ID" != "io.github.prakhar-1005.keyriven.macos" ]; then
    echo "error: unexpected bundle identifier: $BUNDLE_ID" >&2
    exit 1
fi
PLIST_VERSION="$(/usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$PLIST")"
if [ -z "$VERSION" ]; then
    VERSION="$PLIST_VERSION"
fi
if [ "$PLIST_VERSION" != "$VERSION" ]; then
    echo "error: Info.plist CFBundleShortVersionString '$PLIST_VERSION' does not match version '$VERSION'" >&2
    exit 1
fi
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

echo "== Verifying source app bundle (universal, signature, static core) =="
ARCHS="$(/usr/bin/lipo -archs "$BINARY" | tr '\n' ' ')"
echo "source app architectures: $ARCHS"
case " $ARCHS " in
    *" arm64 "*) ;;
    *)
        echo "error: app binary is not arm64: $ARCHS" >&2
        exit 1
        ;;
esac
case " $ARCHS " in
    *" x86_64 "*) ;;
    *)
        echo "error: app binary is not x86_64: $ARCHS" >&2
        exit 1
        ;;
esac
/usr/bin/codesign --verify --deep --strict "$APP_SRC"
CODESIGN_INFO="$(/usr/bin/codesign -dv --verbose=2 "$APP_SRC" 2>&1)"
printf '%s\n' "$CODESIGN_INFO" | grep -E '^(Identifier|Format|Signature|TeamIdentifier)=' || true
if /usr/bin/otool -L "$BINARY" | grep -q 'keyriven_core'; then
    echo "error: app links a dynamic keyriven_core library instead of the static core" >&2
    exit 1
fi
echo "source app bundle verified (ad-hoc signed, not Developer ID signed or notarized)"

echo "== Staging Keyriven.app and Applications symlink =="
STAGE="$WORK/stage"
mkdir -p "$STAGE"
/usr/bin/ditto --norsrc "$APP_SRC" "$STAGE/Keyriven.app"
ln -s /Applications "$STAGE/Applications"
if [ ! -L "$STAGE/Applications" ] || [ "$(readlink "$STAGE/Applications")" != "/Applications" ]; then
    echo "error: failed to create Applications -> /Applications symlink in staging" >&2
    exit 1
fi

echo "== Creating read-only compressed DMG with hdiutil =="
mkdir -p "$DIST_DIR"
DIST_DIR="$(cd "$DIST_DIR" && pwd -P)"
DMG_NAME="Keyriven-${VERSION}-macos-universal-unsigned.dmg"
DMG_PATH="$DIST_DIR/$DMG_NAME"
DMG_TMP="$WORK/$DMG_NAME"
/usr/bin/hdiutil create \
    -volname "Keyriven" \
    -srcfolder "$STAGE" \
    -fs HFS+ \
    -format UDZO \
    -imagekey zlib-level=9 \
    -ov \
    "$DMG_TMP"

rm -f "$DMG_PATH" "$DMG_PATH.sha256"
mv "$DMG_TMP" "$DMG_PATH"
( cd "$DIST_DIR" && shasum -a 256 "$DMG_NAME" > "$DMG_NAME.sha256" )

echo "Built: $DMG_PATH"
cat "$DMG_PATH.sha256"
echo "Run ./scripts/macos-dmg-smoke.sh \"$DMG_PATH\" to verify the mounted image."
