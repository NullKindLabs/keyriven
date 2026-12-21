#!/usr/bin/env bash
# Install keyriven (and keyriven-engine when built) side by side.
#   PREFIX=$HOME/.local ./scripts/install.sh
# Defaults to ~/.local. The engine binary is installed next to keyriven
# because the desktop looks for a sibling `keyriven-engine` first.
# Existing unrelated files (including same-named files from older installs)
# are never deleted or overwritten outside Keyriven's own installed files.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
PROFILE="${PROFILE:-release}"

KEYRIVEN_BIN="$ROOT/apps/desktop/target/$PROFILE/keyriven"
if [ ! -x "$KEYRIVEN_BIN" ]; then
    echo "error: $KEYRIVEN_BIN not built — run ./scripts/build.sh first" >&2
    exit 1
fi

mkdir -p "$PREFIX/bin" "$PREFIX/share/applications" \
    "$PREFIX/share/icons/hicolor/scalable/apps"
install -m 0755 "$KEYRIVEN_BIN" "$PREFIX/bin/keyriven"
echo "installed $PREFIX/bin/keyriven"

ENGINE_BIN=""
for cand in \
    "$ROOT/crates/engine/target/$PROFILE/keyriven-engine" \
    "$ROOT/apps/desktop/target/$PROFILE/keyriven-engine"; do
    if [ -x "$cand" ]; then ENGINE_BIN="$cand"; break; fi
done
if [ -n "$ENGINE_BIN" ]; then
    install -m 0755 "$ENGINE_BIN" "$PREFIX/bin/keyriven-engine"
    echo "installed $PREFIX/bin/keyriven-engine (from $ENGINE_BIN)"
else
    echo "note: no keyriven-engine binary found — desktop will run without calculation/command/tool features until one is installed next to keyriven or on PATH"
fi

# Desktop entry with an absolute Exec path so app grids launch the right binary.
sed "s|^Exec=keyriven$|Exec=$PREFIX/bin/keyriven|" \
    "$ROOT/apps/desktop/data/keyriven.desktop" > "$PREFIX/share/applications/keyriven.desktop"
install -m 0644 "$ROOT/apps/desktop/data/keyriven.svg" \
    "$PREFIX/share/icons/hicolor/scalable/apps/keyriven.svg"
echo "installed $PREFIX/share/applications/keyriven.desktop"
echo "installed $PREFIX/share/icons/hicolor/scalable/apps/keyriven.svg"

echo "Next: launch keyriven once — it sets up a free GNOME toggle shortcut and login autostart."
echo "      Optional script: ./scripts/setup-shortcut.sh --dry-run (conflict-aware; never overwrites bindings)"
