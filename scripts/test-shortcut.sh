#!/usr/bin/env bash
# Isolated regression test for scripts/setup-shortcut.sh using a fake
# gsettings binary. Never touches the live GNOME/dconf session.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
exec "$ROOT/scripts/test-shortcut-setup.sh" "$@"
