# Optional Window Management

Keyriven includes an optional, cross-platform window-management feature powered
by one shared Rust core (`crates/engine/src/windows/`) with native OS adapters
and UI on macOS, Windows, and Linux.

It is **off by default** (`enabled: false` in `window-management.json`). No
global shortcuts are registered and no window titles are inspected until you
explicitly opt in through Settings.

## Features

- **Individual-window MRU switcher**:
  - Defaults: `Option+Tab` (macOS) and `Ctrl+Alt+Tab` (Windows/Linux **where free**).
  - Reverse cycle with `Shift` (`Option+Shift+Tab` / `Ctrl+Alt+Shift+Tab`).
  - Release the held modifier to activate the selected window, or press `Esc` to
    cancel. (On Wayland compositors, modifier release may not reach GTK while
    another client owns focus; `Enter` also activates immediately.)
- **Launcher search & actions**:
  - Open the `Windows` command (`win` exact unclaimed alias) or prefix with `:`
    (bare `:` lists MRU windows; `:query` searches by title and app name).
  - When enabled, matching open windows also appear in plain launcher search.
  - Press `Tab` on any window row for **Focus**, **Minimize**, **Close**,
    halves (**Left / Right / Top / Bottom**), quarters (**Top-Left / Top-Right /
    Bottom-Left / Bottom-Right**), **Maximize**, **Center**, **Restore**, and
    **Move to next monitor**.
- **Geometry & multi-monitor placement**:
  - Exact integer tiling with remainder pixels assigned to right/bottom so odd
    dimensions leave no gaps.
  - Respects monitor **work areas** (docks, panels, menu bars, taskbars),
    **negative coordinates** (monitors left/above primary), and **mixed DPI
    scales** (physical-pixel adapters scale sizes logically across displays).
  - In-memory pre-snap restore history survives repeated snaps and clamps safely
    when a previous monitor has been disconnected.

## Shortcuts & conflict policy

All window-management shortcuts are editable and persisted locally in
`window-management.json` (permissions `0600` on Unix; no window titles stored).
Leave any slot blank to unbind it.

| Action | macOS default | Windows / Linux default |
| --- | --- | --- |
| Switch window (next / prev) | `Option+Tab` / `Option+Shift+Tab` | `Ctrl+Alt+Tab` / `Ctrl+Alt+Shift+Tab` (where free) |
| Snap left / right half | `Ctrl+Alt+Left` / `Ctrl+Alt+Right` | `Ctrl+Alt+Left` / `Ctrl+Alt+Right` (where free) |
| Maximize / Restore | `Ctrl+Alt+Up` / `Ctrl+Alt+Down` | `Ctrl+Alt+Up` / `Ctrl+Alt+Down` (where free) |
| Top/bottom halves, quarters, center, next monitor | Unbound (editable) | Unbound (editable) |

Keyriven **preserves OS and existing shortcuts**:

- Conservative OS-reserved chords are refused (`Cmd+Tab`, `Cmd+Space`,
  `Alt+Tab`, `Alt+F4`, `Alt+Space`, `Win+*`, `Super+Tab/Arrows/Space`,
  `Ctrl+Alt+Delete`).
- Collisions with Keyriven's launcher shortcut, duplicate window actions, and
  already-registered system/custom shortcuts are reported visibly as
  `Conflict` and skipped without overwriting anything.
- On default **Ubuntu GNOME**, `<Control><Alt>Tab` (`switch-panels`) and
  `<Control><Alt>Left/Right/Up/Down` (workspace switching) are often occupied;
  Keyriven detects them via `gsettings` and leaves them untouched.

## Platform support

| Platform / session | Adapter | Status & setup |
| --- | --- | --- |
| **macOS** | Accessibility (`AXUIElement`) + `NSScreen` + Carbon `RegisterEventHotKey` | Requires user-granted **System Settings → Privacy & Security → Accessibility** (no Screen Recording needed). Without it, window operations report `permission_required` with setup guidance. |
| **Windows** | Win32 (`EnumWindows`, `DwmGetWindowAttribute`, `GetDpiForMonitor`, `SetWindowPos`, `RegisterHotKey`) | Works on standard-integrity windows; elevated/UIPI windows cannot be controlled from a non-elevated process. Zero low-level keyboard hooks. |
| **Linux X11** | Dynamic `libX11.so.6` EWMH + `xrandr --query` | Works without `wmctrl`/`xdotool`. Accounts for `_NET_FRAME_EXTENTS` and `_NET_WORKAREA`; installs an X11 error handler to survive stale targets. |
| **Ubuntu GNOME Wayland** | Opt-in GNOME Shell extension (`keyriven-window-bridge@keyriven.github.io`) over session DBus | Without the extension, window ops are honestly disabled (`extension_required`). Install/enable the extension from `apps/desktop/gnome-shell-extension/keyriven-window-bridge@keyriven.github.io/` (supports GNOME Shell 45–50) and log out/in. Never uses `org.gnome.Shell.Eval` or Unsafe Mode. |
| **Other Wayland compositors** | None yet | Honestly disabled (`unsupported`) with explanation; Wayland isolates clients unless a compositor-specific protocol/adapter exists. |

### Installing the optional GNOME Shell extension (Ubuntu GNOME Wayland)

```sh
EXT_DIR="$HOME/.local/share/gnome-shell/extensions/keyriven-window-bridge@keyriven.github.io"
mkdir -p "$EXT_DIR"
cp apps/desktop/gnome-shell-extension/keyriven-window-bridge@keyriven.github.io/* "$EXT_DIR/"
# Log out and back in on Wayland, then:
gnome-extensions enable keyriven-window-bridge@keyriven.github.io
```

Uninstall with `gnome-extensions disable keyriven-window-bridge@keyriven.github.io && rm -rf "$EXT_DIR"`.

## Privacy & safety invariants

- Window titles live strictly in transient memory; they are never written to
  `usage.json`, `personalization.json`, `window-management.json`, logs, or AI
  requests.
- Keyriven excludes its own PID and window IDs from MRU lists, search results,
  and action targets.
- Targets are validated against a fresh live snapshot before activation or
  geometry updates so stale/closed windows cannot be acted upon.
- No shell command execution, event taps, low-level keyboard hooks, or
  `org.gnome.Shell.Eval` are used.

## Deferred items

Out of scope for this release:

- Live window thumbnail previews
- Saved workspace/window layouts
- Automatic per-app/per-display placement rules

## Verification limits

On this Linux development host (`ubuntu:GNOME` Wayland, Rust toolchain only):

- **Verified locally**: `crates/engine` unit + integration tests (132 unit
  tests + protocol/features/mcp/monitor/`wm_rpc`), release `keyriven_core`
  library build (`rlib`, `staticlib`, `cdylib`), C header byte-for-byte sync,
  GNOME extension `metadata.json` + DBus XML validation.
- **Not verified locally (covered by CI / hardware runbook)**:
  - `apps/desktop` GTK4 compilation and tests (`libgtk-4-dev` not installed
    locally; run by `ci.yml` `desktop` job).
  - macOS Swift/AppKit compilation, `KeyrivenBridgeTests`, Accessibility
    prompts, and live multi-display behavior (`swift` not installed locally;
    build/bridge tests run by `ports.yml` `macos` job on `macos-26`).
  - Windows C#/WPF compilation, `Keyriven.Core.Tests`, DPI/UIPI behavior
    (`dotnet` not installed locally; build/tests run by `ports.yml` `windows`
    job on `windows-2022`).
  - Live GNOME Shell 50.1 extension enablement (not installed into the user's
    session) and live X11 EWMH window manipulation.
