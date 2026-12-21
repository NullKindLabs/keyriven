#!/usr/bin/env bash
# Build optimized, locked-dependency binaries and package both keyriven and
# keyriven-engine as an installable .deb and an AppImage, plus SHA256SUMS.
#
# Usage:
#   APPIMAGETOOL=/path/to/appimagetool VERSION=0.1.0-alpha.4 ./scripts/package.sh
#
# VERSION is the package version without a leading "v". DIST_DIR defaults to
# ./dist. The caller supplies an already-downloaded executable appimagetool
# (the workflows pin one and verify its checksum before calling this script).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="${VERSION:-0.1.0}"
VERSION="${VERSION#v}"
DIST_DIR="${DIST_DIR:-$ROOT/dist}"
APPIMAGETOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
APPIMAGE_RUNTIME="${APPIMAGE_RUNTIME:-}"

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
if [ "$(uname -m)" != "x86_64" ]; then
    echo "error: packaging targets x86_64 (running on $(uname -m))" >&2
    exit 1
fi
if [ -z "$APPIMAGETOOL" ] || [ ! -x "$APPIMAGETOOL" ]; then
    echo "error: APPIMAGETOOL must point to an executable appimagetool" >&2
    exit 1
fi
if [ -n "$APPIMAGE_RUNTIME" ] && [ ! -f "$APPIMAGE_RUNTIME" ]; then
    echo "error: APPIMAGE_RUNTIME does not exist: $APPIMAGE_RUNTIME" >&2
    exit 1
fi

export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
DESKTOP_BIN="$ROOT/apps/desktop/target/release/keyriven"
ENGINE_BIN="$ROOT/crates/engine/target/release/keyriven-engine"
MONITOR_BIN="$ROOT/crates/engine/target/release/keyriven-monitor"
DESKTOP_ENTRY="$ROOT/apps/desktop/data/keyriven.desktop"
ICON="$ROOT/apps/desktop/data/keyriven.svg"

echo "== Building release binaries with locked dependencies =="
cargo build --release --locked --manifest-path "$ROOT/apps/desktop/Cargo.toml" \
    -j "$CARGO_BUILD_JOBS"
cargo build --release --locked --manifest-path "$ROOT/crates/engine/Cargo.toml" \
    -j "$CARGO_BUILD_JOBS"
[ -x "$DESKTOP_BIN" ] || { echo "error: missing $DESKTOP_BIN" >&2; exit 1; }
[ -x "$ENGINE_BIN" ] || { echo "error: missing $ENGINE_BIN" >&2; exit 1; }
[ -x "$MONITOR_BIN" ] || { echo "error: missing $MONITOR_BIN" >&2; exit 1; }

mkdir -p "$DIST_DIR"
rm -f "$DIST_DIR"/keyriven_*_amd64.deb "$DIST_DIR"/keyriven-*-x86_64.AppImage \
    "$DIST_DIR/SHA256SUMS"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# Debian control versions use '~' for prereleases so alpha/beta sort before
# final. Published asset filenames avoid '~' (which some URL/shell consumers
# mishandle), so keep the tag-style version for filenames while retaining the
# Debian-normalized version in the .deb metadata.
DEB_VERSION="${VERSION//-/'~'}"
ASSET_VERSION="${VERSION//\~/-}"
DEB_ROOT="$WORK/keyriven_${ASSET_VERSION}_amd64"
install -Dm755 "$DESKTOP_BIN" "$DEB_ROOT/usr/bin/keyriven"
install -Dm755 "$ENGINE_BIN" "$DEB_ROOT/usr/bin/keyriven-engine"
install -Dm755 "$MONITOR_BIN" "$DEB_ROOT/usr/bin/keyriven-monitor"
install -Dm644 "$DESKTOP_ENTRY" "$DEB_ROOT/usr/share/applications/keyriven.desktop"
install -Dm644 "$ICON" "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps/keyriven.svg"
install -Dm644 "$ROOT/README.md" "$DEB_ROOT/usr/share/doc/keyriven/README.md"
install -Dm644 "$ROOT/LICENSE" "$DEB_ROOT/usr/share/doc/keyriven/LICENSE"
mkdir -p "$DEB_ROOT/DEBIAN"
cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: keyriven
Version: ${DEB_VERSION}
Section: utils
Priority: optional
Architecture: amd64
Maintainer: Prakhar Pandey <94559623+prakhar-1005@users.noreply.github.com>
Depends: libgtk-4-1, libc6 (>= 2.34)
Homepage: https://github.com/prakhar-1005/keyriven
Installed-Size: $(du -sk "$DEB_ROOT" | cut -f1)
Description: Everything within reach. Keyboard-first Linux launcher
 Keyriven is a keyboard-first desktop launcher for Ubuntu GNOME.
 The package installs keyriven (GTK4 launcher), keyriven-engine
 (local calculator, file search, confirmed shell and MCP tools) and
 keyriven-monitor (read-only JSON metrics helper for Keyriven Monitor).
EOF
(cd "$DEB_ROOT" && find usr -type f -print0 | sort -z | xargs -0 md5sum) \
    > "$DEB_ROOT/DEBIAN/md5sums"
chmod 0644 "$DEB_ROOT/DEBIAN/control" "$DEB_ROOT/DEBIAN/md5sums"
DEB_PATH="$DIST_DIR/keyriven_${ASSET_VERSION}_amd64.deb"
dpkg-deb --build --root-owner-group "$DEB_ROOT" "$DEB_PATH" >/dev/null
echo "built $DEB_PATH"

APPDIR="$WORK/keyriven.AppDir"
install -Dm755 "$DESKTOP_BIN" "$APPDIR/usr/bin/keyriven"
install -Dm755 "$ENGINE_BIN" "$APPDIR/usr/bin/keyriven-engine"
install -Dm755 "$MONITOR_BIN" "$APPDIR/usr/bin/keyriven-monitor"
install -Dm644 "$DESKTOP_ENTRY" "$APPDIR/keyriven.desktop"
install -Dm644 "$DESKTOP_ENTRY" "$APPDIR/usr/share/applications/keyriven.desktop"
install -Dm644 "$ICON" "$APPDIR/keyriven.svg"
install -Dm644 "$ICON" "$APPDIR/usr/share/icons/hicolor/scalable/apps/keyriven.svg"
install -Dm644 "$ROOT/LICENSE" "$APPDIR/usr/share/doc/keyriven/LICENSE"
cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
set -eu
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/keyriven" "$@"
EOF
chmod 0755 "$APPDIR/AppRun"
APPIMAGE_PATH="$DIST_DIR/keyriven-${ASSET_VERSION}-x86_64.AppImage"
APPIMAGETOOL_ARGS=(--no-appstream)
if [ -n "$APPIMAGE_RUNTIME" ]; then
    APPIMAGETOOL_ARGS+=(--runtime-file "$APPIMAGE_RUNTIME")
fi
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 "$APPIMAGETOOL" "${APPIMAGETOOL_ARGS[@]}" \
    "$APPDIR" "$APPIMAGE_PATH"
chmod 0755 "$APPIMAGE_PATH"
echo "built $APPIMAGE_PATH"

(
    cd "$DIST_DIR"
    sha256sum "$(basename "$DEB_PATH")" "$(basename "$APPIMAGE_PATH")" > SHA256SUMS
)
echo "wrote $DIST_DIR/SHA256SUMS"
