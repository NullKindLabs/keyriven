# Keyriven native desktop ports

**Keyriven — Everything within reach.**

This document covers the native macOS (Swift/AppKit) and Windows (C#/WPF)
ports of the keyboard-first launcher. The Linux GTK launcher and the
`keyriven-engine` binary are separate; their existing build, packaging and
workflows are intentionally untouched by this work.

## Architecture

```
┌──────────────────────────┐      ┌──────────────────────────┐
│ macOS  apps/macos        │      │ Windows  apps/windows    │
│ Swift + AppKit           │      │ C# + WPF                 │
│ windows, hotkey, focus,  │      │ windows, hotkey, focus,  │
│ Spotlight, NSWorkspace,  │      │ Win32 search/index,      │
│ icons, clipboard, tray   │      │ shell icons, clipboard   │
└────────────┬─────────────┘      └────────────┬─────────────┘
             │  keyriven_core C ABI (JSON)     │
             └───────────────┬─────────────────┘
                             ▼
          ┌──────────────────────────────────────────┐
          │ Shared Rust core: crates/engine          │
          │ `ports` + existing `fuzzy`, `calculator`,│
          │ `protocol`, `history`; routing, ranking, │
          │ frecency, hints, BYOK AI request shaping,│
          │ response parsing, privacy-safe storage   │
          └──────────────────────────────────────────┘
```

One shared Rust core provides **all** common logic from the first version:

- query routing (`=`, `/`, `>`, `@`, `?`, plain) and hint copy;
- calculator evaluation (reuses `calculator::evaluate`);
- deterministic fuzzy app/file ranking (reuses `fuzzy::score_terms`);
- frecency scoring and privacy-preserving persistence (hashed keys only);
- BYOK AI `?` routing, endpoint validation, request body construction,
  response parsing and readable error shaping (the shared core stays offline
  and never receives the API key);
- result shaping and envelope JSON returned to the native clients.

Swift and C# contain **no calculator, fuzzy matcher, ranker, frecency or AI
request/response shaping implementation**. They discover apps/files, render
rows, extract real icons, register OS hotkeys, manage windows/focus, perform
native open/copy actions, run the async HTTP request through the platform
networking stack and keep the API key in the OS secure store or environment.

The core lives inside the existing `crates/engine` package as library
`keyriven_core` with crate types `rlib`, `staticlib` and `cdylib`:

- macOS links `libkeyriven_core.a` statically into `Keyriven.app/Contents/MacOS/Keyriven`
  (universal arm64 + x86_64). There is no runtime Rust library dependency.
- Windows bundles `keyriven_core.dll` beside `Keyriven.exe` (loaded via
  `NativeLibrary` / P/Invoke; no shell or external process).

### Compatibility with the base engine

- The base Linux package (`name = "keyriven-engine"`), binary
  `keyriven-engine`, JSON Lines engine module and engine tests still build and
  pass. `src/main.rs` merely imports the renamed library crate
  (`keyriven_core`). Remaining shared internal names are left for integration
  reconciliation.
- The engine's JSON Lines contract is preserved unchanged in
  `crates/engine/src/protocol.rs` and covered by the existing protocol/feature
  tests. `keyriven_core_version()` reports `keyriven-core 0.1.0
  (jsonl-protocol-1)`, and native smoke/bridge tests assert that marker.
- The ports do not yet connect a line-oriented engine process. MCP tools,
  workflows and shell execution remain absent or non-actionable hints. No
  arbitrary shell execution exists in either native port; `>` always shows a
  disabled hint. Optional BYOK AI is now wired natively (see below) while the
  shared Rust core remains local/offline for routing and shaping.
- C ABI: [`crates/engine/include/keyriven_core.h`](../crates/engine/include/keyriven_core.h)
  (mirrored byte-for-byte at
  `apps/macos/Sources/CKeyrivenCore/include/keyriven_core.h`; CI and build
  scripts run `cmp`). Entry points: `keyriven_core_new`, `_free`,
  `_version`, `_set_catalog`, `_set_files`, `_search`, `_record_use`,
  `_ai_defaults`, `_ai_prepare`, `_ai_parse_response`, `_string_free`.
  Every entry point catches panics; returned strings must be freed with
  `_string_free`.

### JSON sent across the C ABI

```json
// set_catalog
{"apps":[{"id":"com.apple.Safari","name":"Safari","subtitle":"Application",
          "keywords":["browser"],"iconRef":"/Applications/Safari.app",
          "launchTarget":"/Applications/Safari.app"}]}

// set_files (cached native file index, used by Windows)
{"files":[{"path":"C:\\Users\\ada\\Documents\\report.pdf","subtitle":"File · Documents"}]}

// search request
{"query":"report","files":[],"filesReady":true,"useIndexedFiles":true,
 "maxResults":6,"now":1760000000}

// search response (one row per result; hints have actionable=false)
{"mode":"launcher","query":"report","results":[
  {"id":"file:C:\\Users\\ada\\Documents\\report.pdf","kind":"file",
   "title":"report.pdf","subtitle":"File · Documents","action":"open_file",
   "value":"C:\\Users\\ada\\Documents\\report.pdf","iconRef":"...","score":286,
   "actionable":true}],
 "fileQuery":"report","filesReady":true}
```

`mode` is `launcher`, `calculator`, `file_only`, `hint` or `error`. Result
`kind` is `app`, `file`, `calculator` or `hint`; `action` is `launch_app`,
`open_file`, `copy` or `none`. `fileQuery` tells the native side what to look
up (Spotlight on macOS; the cached index is already inside the core on
Windows). `filesReady=false` lets the core render an immediate app/calculator
result while native file candidates are still loading.

## Product behaviour (both platforms)

### P0

- **Resident single instance**: macOS uses an `flock` lock under
  `~/Library/Application Support/Keyriven` plus a distributed notification; a
  second launch waits for the first instance's `ready` marker, toggles the
  running palette (or opens Monitor), and exits. Launch notifications that
  arrive during startup are queued instead of being dropped, and Finder/Dock
  reopen focuses/shows the palette. Windows uses
  `Local\Keyriven.Ports.SingleInstance` + `Local\Keyriven.Ports.Toggle` named
  objects; a second launch signals the resident instance and exits.
- **Global hotkey toggle without stealing**:
  - macOS defaults to `⌃Space` (Control+Space), then tries `⌥Space`,
    `⇧⌘Space`, `⌥⇧Space`, `⌃⌥Space`. **`⌘Space` is never an automatic
    candidate, even as a fallback**, so Keyriven cannot fight Spotlight for
    it. Before registering it consults enabled symbolic hotkeys via
    `CopySymbolicHotKeys`, merges enabled `com.apple.symbolichotkeys` entries
    (Spotlight/Finder search/input sources/etc. — parsing `[characterCode,
    virtualKeyCode, modifierFlags]`), normalizes NSEvent flags to Carbon
    masks, and skips occupied chords. Reading both sources means input-source
    shortcuts are honored even when the live Carbon list is partial. It then
    calls `RegisterEventHotKey`; failure falls through to the next chord. No
    event taps or low-level hooks are used. If neither occupancy source can be
    read, `⌘Space` is conservatively reserved. Presses are gated by key
    release so Carbon auto-repeat cannot flicker the palette.
  - macOS **Settings** are accessible from both the app menu bar (`Keyriven` →
    `Settings…`, `⌘,`) and the menu-bar status menu. The native shortcut
    recorder captures a chord with at least one modifier, persists the choice
    in `UserDefaults` (`KeyrivenHotkey`), and offers **Reset to Default**.
    Updating registers the new chord before releasing the old one; an occupied
    or system-reserved chord reports a conflict, keeps the prior registration
    active, and does not overwrite the stored choice. Footer badge, menu-bar
    tooltip/status title and Settings display update immediately on success.
    Explicitly recorded `⌘Space` still yields when Spotlight or another owner
    occupies it.
  - Windows never registers `Win+Space` or any `Win` chord (reserved for the
    input-language switcher), and avoids `Alt+Space` (window system menu). It
    tries `Ctrl+Space`, `Ctrl+Shift+Space`, `Ctrl+Alt+Space`,
    `Ctrl+Alt+Shift+Space` with `RegisterHotKey` + `MOD_NOREPEAT`; collisions
    fall through. No keyboard hook is installed. (`Alt+Space` remains available
    as an explicit `KEYRIVEN_HOTKEY=alt+space` override.)
  - The active chord (or `No shortcut` when every candidate is occupied) is
    always visible in the footer badge and in the macOS menu-bar status menu.
  - Optional override: `KEYRIVEN_HOTKEY=option+space` (modifiers joined with
    `+` followed by a key token such as `space` or `k`; supported modifiers
    `cmd`/`command`, `opt`/`option`/`alt`, `ctrl`/`control`, `shift`). It is
    tried before a persisted Settings choice, still respecting occupancy; Win
    chords are never registered on Windows. On macOS, `KEYRIVEN_HOTKEY=cmd+space`
    or an explicit Settings recording is the only way to request `⌘Space`, and
    it is still skipped when Spotlight (or another occupied chord) owns it.
- **Immediate focus, active-display centering**: both palettes are borderless,
  floating, fixed-size and centered on the display containing the mouse
  pointer using that monitor's work area. macOS activates with
  `NSApp.activate` + `makeKeyAndOrderFront` + first-responder focus; Windows
  activates with `Activate()` + input-priority `Keyboard.Focus(SearchBox)`.
  Losing key/activation hides the palette and clears the query.
- **Keyboard**: Up/Down (wrap), PageUp/PageDown (±5), Enter activate,
  Esc hide/clear, Ctrl+N/Ctrl+P, Ctrl+Q (exit; `⌘Q` on macOS via menu and local
  monitor). IME composition is left untouched (`hasMarkedText` / `Key.ImeProcessed`).
  Clicking an actionable row selects and activates it.
- **Real installed apps + icons**: macOS scans `~/Applications`, `/Applications`,
  `/Applications/Utilities`, `/System/Applications` and its `Utilities`, reads
  `Contents/Info.plist` and uses `NSWorkspace.icon(forFile:)`. Windows scans
  the user and common Start Menu `Programs` folders for `.lnk`/`.exe`
  shortcuts, skips uninstall/readme/startup entries, and extracts real shell
  icons with `SHGetFileInfo`. Icons are cached in memory. Calculator/hint rows
  use native symbol/glyph treatments (SF Symbols on macOS, glyph badge on
  Windows), never fake app icons.
- **Cached background index**: app catalogs are loaded synchronously from
  JSON caches (`apps-cache.json`) and refreshed on a background thread/queue on
  every launch; parsed entries are sent to the core. Windows also caches a
  bounded file index (`files-cache.json`). macOS file search uses the OS index
  directly.
- **Fast deterministic results and launch**: identical input, catalog, file
  candidates, usage state and `now` yield identical order. Ties break by
  lowercased title then id. Launching uses `NSWorkspace.open` (macOS) or
  `Process.Start` with `UseShellExecute=true` (Windows, ShellExecuteEx) on
  `.app` paths / `.lnk` paths / files. No shell command text is ever executed.
- **Clean exit**: macOS Quit menu (`⌘Q`), menu-bar status item menu, or
  termination saves nothing extra, unregisters the hotkey, cancels Spotlight,
  removes the observer and releases the lock. Windows tray menu → Exit,
  `Ctrl+Q`, or completion of `--smoke`; exit unregisters the hotkey, disposes
  tray + core and releases the single-instance mutex.

### macOS first-class file search (Spotlight APIs)

`SpotlightSearch.swift` uses `NSMetadataQuery` on the current user's home
scope with parameterized `%K CONTAINS[cd] %@` predicates on
`kMDItemFSName` ANDed for multiple whitespace terms (a single term is passed
as a leaf predicate because `NSMetadataQuery` raises
`NSInvalidArgumentException` for a one-subpredicate `NSCompoundPredicate`),
requesting `kMDItemFSName`/`kMDItemPath` and posting notifications on the
main queue. It
is debounced 140 ms, bounded to 200 candidates and 650 ms, and stops early on
update notifications once 200 candidates are available. Before reading any
results it calls `disableUpdates()` + `stop()`, removes observers, then reads
bounded entries via `resultCount` / `result(at:)` instead of traversing the
binding-oriented `results` array while Spotlight may still be mutating it.
It filters hidden path components, `Library`, `node_modules`, `Caches` and
`.app` bundles, sorts paths lexicographically for determinism, then hands
paths to the Rust ranker. Every query change, hide, new search, and `deinit`
calls `cancel()`, which removes observers, stops the query and invalidates
in-flight completions; late results can never overwrite a newer query.
Single-character file queries are intentionally skipped (native returns
`filesReady=true` immediately) to avoid huge Spotlight scans.

### Routing

| Query | Behaviour |
|---|---|
| plain text | Rust core ranks apps immediately; native file candidates are merged when ready. Empty query lists frecent apps, then alphabetical apps. |
| `= expression` | Shared `calculator::evaluate`. Valid result is a copy row (Enter copies and hides); incomplete/invalid shows a quiet hint. |
| `/ name` | Files only. On macOS uses Spotlight; on Windows uses the cached local index. `filesReady=false` shows “Searching files…”. |
| `>`, `@` | Non-actionable hint rows; nothing is executed or sent. Shell execution is disabled by policy; MCP tool calls are not wired in the native ports. |
| `? question` | Optional BYOK AI. Typing shows only an **Ask AI** submit row; **only pressing Enter** (or clicking the row) sends the request to the configured OpenAI-compatible provider, never to the engine or local file search. Bare `?` shows a hint. |
| `!name` | Local snippet (plain text; `{date}` expands to today's local `YYYY-MM-DD`). `!` lists snippets; Enter copies the expanded text. Never leaves the machine. |
| `~ query` | Search opt-in local text-only clipboard history. Enter copies; `Tab` opens management actions. Never leaves the machine. |
| `Clipboard History` / `cb` | Explicit searchable launcher command; Enter opens `~` search mode. `cb` applies only as the exact trimmed query and is suppressed if a user quicklink alias or exact app name claims it; prefixes like `cbm`/`cb report` remain normal app searches. |
| `Snippets` / `sn` | Explicit searchable launcher command; Enter opens `!` snippet mode. `sn` is exact-only and respects user aliases/app names; `snap`/`sn ...` stay normal app searches. |

### Contextual actions, favorites/aliases, snippets and clipboard history (both ports)

- **Contextual action panel**: press **Tab** while a result is selected to
  open an accessible action panel over the palette. Up/Down (and Tab/Shift-Tab)
  move between actions, Enter runs the selected action, Esc/Tab closes, and
  typing closes the panel and continues in the search field. **Enter remains
  the row's default action.** Actions are non-destructive except explicit
  clipboard management on clipboard rows: files expose Open,
  Reveal (Finder/Explorer) and Copy path; calculator exposes Copy result; AI
  answers and snippets expose Copy (snippets also Preview and favorite toggle);
  apps expose Open and Add/Remove Favorites; quicklinks expose Open link, Copy
  URL and Add/Remove Favorites; built-in command rows expose Open; clipboard
  rows expose Copy item, Preview, Pin/Unpin, Delete item and **Clear history…**
  (native confirmation explicitly states that Clear removes all saved entries,
  including pinned ones). Shell `>` and MCP `@` hints remain non-actionable.
  Footer hints advertise `Tab Actions` when actions exist.
- **Local favorites, quicklinks and aliases**: `personalization.json` sits
  beside `usage.json` in the app data directory (never uploaded) and includes
  `clipboardRetentionDays` (default 7 for existing files). Favorite apps
  are listed first on an empty palette using the existing usage/name ordering
  (`Keyriven Monitor` stays exactly second on macOS even alongside favorites);
  favorite matches get a small boost in typed ranking; favorites toggle through
  the action panel. Quicklinks use `Label | URL | alias` lines in
  **Snippets & Quicklinks…** (app menu and status/tray menu); aliases such as
  `gh` resolve locally and open only validated `http://`/`https://` URLs.
- **Usage ranking**: apps and built-in commands use the local shared Rust
  `UsageStore` (hashed 128-bit keys only; no raw queries, clipboard text or
  snippet text). Only successful app launches and command openings record use.
  The deterministic bounded bonus is 0–50 (`min(uses,10)*4` plus recency
  buckets ≤1 h +10, ≤1 day +7, ≤7 days +4, ≤30 days +1), small next to strong
  text matches; exact user quicklink aliases are an explicit top priority tier
  before truncation, unclaimed built-in `cb`/`sn` outranks normal app matches,
  ties break deterministically, and the store is capped at 512 hashed entries.
  Commands record their stable
  result id (`command:clipboard-history` / `command:snippets`).
- **Snippets**: managed in **Snippets & Quicklinks…** as `name | text` lines
  (plain text; `\n` escape for newlines; `{date}` expands locally at query time).
  `!sig` shows a preview (bounded subtitle; full text in the action panel's
  Preview dialog) and Enter copies the expanded text. There is no system-wide
  expansion or automatic paste.
- **Opt-in clipboard history**: disabled by default; enable in **Clipboard
  History…** (app/status menu on macOS, tray menu on Windows). Local, text-only
  JSON (`clipboard-history.json` beside `usage.json`), bounded to 100 entries,
  64 KiB per entry, 1 MiB total and configurable retention for unpinned entries
  (`clipboardRetentionDays` in `personalization.json`, 1–365 days, default 7;
  old files without the field load with 7). Expired unpinned entries are pruned
  and persisted on startup, history access and retention changes (the stricter
  of old/new windows, even while paused) with write errors surfaced. Pinned
  entries (max 50, bounded by total size) skip automatic retention/eviction,
  but **Clear history** removes all saved entries including pinned entries
  after confirmation; both contextual actions and Settings use the same
  semantics. No network calls or telemetry. The accessible manager provides
  search, copy, pin/unpin, delete,
  clear (confirmation), pause/resume, retention field, exclusions
  (case-insensitive substrings, max 32), manual **Capture current clipboard**,
  and live counts.
  - **macOS**: polling is a 0.5 s `changeCount` timer that runs only while
    enabled and unpaused (no timer when off/paused). Platform sensitive markers
    (`org.nspasteboard.ConcealedType`, `TransientType`, `AutoGeneratedType`,
    and password/secret/concealed-like custom types) are checked before text is
    read; matching clipboard content is skipped without reading its text.
  - **Windows**: uses `AddClipboardFormatListener` (`WM_CLIPBOARDUPDATE`; no
    polling) only while enabled and unpaused. Before reading text it skips
    `ExcludeClipboardContentFromMonitorProcessing`, `Clipboard Viewer Ignore`,
    password/secret formats, and `CanIncludeInClipboardHistory` /
    `CanUploadToCloudClipboard` DWORD 0 markers. Clipboard access goes through
    the OS clipboard APIs only; permissions are never bypassed.
  - **Honest limitations**: apps that don't mark secrets can still be copied;
    pause capture when copying secrets. macOS background capture only works
    while Keyriven is running; Windows capture runs while Keyriven is resident.
    History is local plaintext on disk (protect your user account); clear it
    when needed.

On an empty launcher (open or after clearing), the built-in **Keyriven
Monitor** command appears exactly once as the second actionable row. If the
native app catalog is still empty before background discovery finishes, the
first row is a meaningful fallback **Applications** folder command targeting
`/Applications`; as soon as apps arrive the fallback is replaced by ranked
apps while Monitor stays second. Typing uses normal Rust ranking with no
pinning, and Enter or clicking the Monitor row opens the built-in dashboard
without attempting a filesystem launch.

### BYOK AI (`?` queries, macOS and Windows)

Optional "bring your own key" AI matches the Linux UX and requires no Keyriven
account or subscription:

- **Explicit submission only**: a `?` query shows an "Ask AI" row while typing
  (a hint for bare `?`). Nothing is sent while typing; pressing Enter on the
  Ask AI row (or clicking it) sends exactly one request. `?` queries never go
  to the engine or local file search, and the shared Rust core performs no
  network I/O.
- **OpenAI-compatible provider**: `POST {base}/chat/completions` with the same
  concise-assistant system prompt as Linux. Base URL/model default to
  `https://api.openai.com/v1` and `gpt-4o-mini`; any compatible HTTPS endpoint
  (or local HTTP server) can be configured. No account is mandatory; BYOK is
  entirely optional and local search/calculator/files continue offline.
  [OpenCode Go](opencode-go.md) is supported at
  `https://opencode.ai/inference/go/openai/v1` for its documented Chat
  Completions models. Only requests to that official endpoint send
  `User-Agent: Keyriven/0.1.0` and a stable per-session opaque
  `x-opencode-session`; Keyriven does not impersonate another client, and
  Responses-only models remain unsupported unless that protocol is explicitly
  implemented and tested.
- **Key configuration**: API key comes from `KEYRIVEN_AI_API_KEY`, falling back
  to `OPENAI_API_KEY`, then the OS secure store. `KEYRIVEN_AI_BASE_URL` and
  `KEYRIVEN_AI_MODEL` override settings. Keys are never written to settings,
  caches, usage files, command lines, logs or error messages. At startup the
  app captures environment config into memory and removes the secret variables
  (`KEYRIVEN_AI_API_KEY`, `OPENAI_API_KEY`) from its process environment so
  child processes (Monitor SSH on macOS, shell-opened files/apps on Windows)
  never inherit them; Monitor SSH also sanitizes its child environment again.
  - **macOS**: Settings (`⌘,`, app menu, or status menu) has an accessible AI
    Provider section (Base URL, Model, secure API key field, Save AI Settings,
    Remove Stored Key, status). Non-secret endpoint/model are persisted in
    `UserDefaults` (`KeyrivenAiBaseURL`, `KeyrivenAiModel`); the key is stored
    as a generic password in the user's Keychain (`KeychainAiSecretStore`,
    service `io.github.prakhar-1005.keyriven.ai`). Stored keys are never
    displayed back; the field is only for replacing one. The app/status menus
    also open **Snippets & Quicklinks…** and **Clipboard History…** windows with
    accessible text fields, checkboxes, search and per-entry Copy/Pin/Delete
    actions.
  - **Windows**: accessible WPF Settings window (tray menu → Settings… or
    Ctrl+, while the palette is open) has Base URL, Model, password-box API
    key, Save AI Settings, Remove Stored Key and live status with
    automation names, plus scrollable **Snippets & Quicklinks** and **Clipboard
    History** sections (search, Copy/Pin/Delete, pause, capture, clear, live
    status). Non-secret endpoint/model are persisted in
    `%LOCALAPPDATA%\Keyriven\settings.json`; the key is stored in Windows
    Credential Manager (`Keyriven.AI.ApiKey` generic credential) or supplied
    via environment variables.
- **Async, cancellable, stale-safe**: native URLSession (macOS) and HttpClient
  (Windows) run the request off the UI thread with a 30 s timeout, 256 KiB
  response bound, no cookies/cache and redirects refused so the Authorization
  header can never be forwarded to an unrelated endpoint. Editing the query or
  hiding the palette invalidates the request generation and cancels the
  in-flight task; late answers/errors are dropped and cannot replace a newer
  query or clear a newer pending request. While pending, the palette shows
  "Asking AI provider…".
- **Answers and failures**: a successful answer becomes an actionable
  `AI answer` row (copy action: Enter copies the full answer and hides;
  accessible label includes the snippet). Failures become readable
  non-actionable rows (missing key, invalid URL/question, HTTP status, timeout,
  unreachable provider, malformed/oversized response) that never contain the
  key, the question text, free-form provider messages or raw response body.
  HTTP failures may append only a short machine-style provider `error.type` /
  `error.code` token from a bounded JSON error object (8 KiB maximum inspected)
  for safe diagnostics; malformed responses use fixed categories. Missing
  key/invalid config fail before any network request.

### Frecency and privacy

`UsageStore` (Rust `ports/usage.rs`) persists only 128-bit FNV-1a keys
(`"<kind>:<identifier>"` hashed), use counts and last-used timestamps to
`usage.json` (max 512 entries). Raw queries, file paths, app names and launch
targets never appear in that file. Boost is deterministic in `now`:
`min(uses,10)*4` plus recency buckets (≤1 h +10, ≤1 day +7, ≤7 days +4, ≤30
days +1), capped at 50. File paths are hashed as `file:<absolute path>`, apps
as `app:<launch target>` (built-in commands without a launch target use their
catalog id). Usage is recorded only after a native open succeeds
(file/app/Monitor dashboard); queries are never stored. App/file caches contain
only names/paths needed to render and index; nothing is uploaded.

BYOK AI keeps **no query/answer history** on either platform; favorite
apps/quicklinks/snippets and clipboard preferences (including retention days)
are stored locally in `personalization.json`, and clipboard text only when the
user explicitly opts in (clearable including pinned entries, bounded, local
file only). Usage records only hashed app/file/command identifiers, counts and
recency timestamps — never queries, clipboard text or snippet text. Secrets live only in the
environment or the OS secure store (Keychain / Windows Credential Manager);
settings files contain only endpoint/model. Nothing is sent to any AI endpoint
until Enter is pressed on an explicit `?` submission, and only to the
configured endpoint. Clipboard history performs no networking and no telemetry.

## UI specification

The native palettes share one visual system aligned with the redesign brief:

- Refined compact floating palette: 680 × 424 card with 18 px corner radius,
  hairline border and soft shadow. macOS uses `NSVisualEffectView` (`.popover`,
  behind-window blending); Windows uses a rounded translucent-safe solid card
  with drop shadow (no acrylic interop).
- Search-first 64 px header: leading search glyph, 22 px native input, no
  wordmark bar or settings controls. Placeholder: “Search apps, files, and =
  math”.
- Six whole fixed-height result rows (54 px each) with 32 px icon, 14/14.5 px
  medium title, 11.5 px secondary subtitle. No scrolling, no partial row, no
  extra fake buttons.
- One soft lavender selection fill and a slim 3 px lavender leading accent bar;
  no hover highlight, no competing selection states. Hover/disabled rows never
  mimic controls. Rows are real clickable/accessible targets.
- Minimal contextual footer: navigation/action/escape hints change with the
  selected row (`Open app`, `Open file`, `Copy result`, `Open monitor`), and a
  lavender badge always shows the active global shortcut.
- Native fonts: macOS system SF font + monospaced digits; Windows Segoe UI +
  Consolas badge. High-DPI aware on both (Retina AppKit, WPF PerMonitorV2
  manifest). Appearance follows macOS effective appearance (light/dark,
  increase-contrast friendly alpha) and Windows `AppsUseLightTheme` (reapplied
  on show and system parameter changes, with a Windows High Contrast palette
  built from system colors).
- Accessibility: macOS rows expose button/static-text roles, labels and press
  actions; search field has label/help; arrow navigation posts
  `announcementRequested` via `NSAccessibility`. Windows uses a `ListBox` with
  per-row automation names, a labelled search box, and a hidden polite live
  region announcing selection changes. All keyboard flows keep focus in the
  search field while row selection is visual.

## Repository layout

```
apps/macos/
  Package.swift                 SwiftPM: CKeyrivenCore, KeyrivenBridge, tests, KeyrivenApp/Keyriven (macOS only)
  Sources/CKeyrivenCore/        module.modulemap + keyriven_core.h mirror
  Sources/KeyrivenBridge/       thin Swift C-ABI wrapper + Codable models
  Sources/Keyriven/             KeyrivenApp: AppKit palette, catalog, Spotlight, hotkey, single-instance,
                                LauncherFeatures (snippets/quicklinks/clipboard/settings UI), smoke
  Sources/KeyrivenMain/         thin executable main.swift
  Tests/KeyrivenBridgeTests/    XCTest integration against the real Rust core
  Tests/KeyrivenAppTests/       hosted macOS AppKit/NSMetadataQuery/hotkey/single-instance regression tests
  Resources/                    Info.plist, AppIcon.icns
apps/windows/
  global.json                   .NET SDK 8.0.428
  Keyriven.sln
  src/Keyriven.Core/            P/Invoke + managed bridge + DTOs (net8.0)
  tests/Keyriven.Core.Tests/    xUnit integration against the real core library
  src/Keyriven.App/             WPF palette, catalog, file index, hotkey, tray, smoke
crates/engine/src/ports/        shared Rust session, usage, models, C ABI
crates/engine/include/keyriven_core.h
scripts/ports-core-check.sh     Linux regression + header sync
scripts/macos-build.sh          universal build, Swift tests, app bundle, zip + DMG
scripts/macos-smoke.sh          extracted zip bundle checks + --smoke
scripts/macos-dmg.sh            read-only drag-install DMG packaging with hdiutil
scripts/macos-dmg-smoke.sh      DMG checksum, read-only mount, app identity + --smoke
scripts/windows-build.ps1       DLL, Rust ports tests, .NET tests, publish, zip
scripts/windows-smoke.ps1       extracted zip checks + --smoke
scripts/ports-icons.py          deterministic icon generator (icns + ico)
.github/workflows/ports.yml     standalone least-privilege PR/manual workflow
.github/workflows/macos-dmg-repackage.yml
                                read-only repackage of an existing release zip
docs/ports.md                   this document
```

## Build, test and package

### macOS (native, Xcode command line tools + Rust)

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
./scripts/macos-build.sh          # VERSION=0.1.0 by default; builds zip + DMG
./scripts/macos-smoke.sh          # verifies zip, signature, static core, --smoke
./scripts/macos-dmg-smoke.sh      # verifies DMG checksum, read-only mount, app identity, --smoke
```

`macos-build.sh` builds the Rust static library for both architectures, lipos
them, runs all SwiftPM tests on macOS — `KeyrivenBridgeTests` against the real
core (including the app-prefixed Monitor result/usage identity) plus
`KeyrivenAppTests` (hosted AppKit palette/controller typing, empty-launcher
Monitor pinning, keyboard/mouse Monitor activation callback, ordinary app
launch preservation, async file-search cancellation, real `NSMetadataQuery`
lifecycle, hotkey planning/conflict preservation, Settings recorder,
persistence/reset/display refresh, AI settings/keychain-mock/mocked
URLSession request/cancellation/stale-result tests, key-repeat gating, and
single-instance locking) — builds a universal
`Keyriven.app` via SwiftPM, ad-hoc signs it, and writes both the existing zip
and a read-only drag-install DMG:

- `dist/ports/macos/Keyriven-0.1.0-macos-universal-unsigned.zip`
- `dist/ports/macos/Keyriven-0.1.0-macos-universal-unsigned.zip.sha256`
- `dist/ports/macos/Keyriven-0.1.0-macos-universal-unsigned.dmg`
- `dist/ports/macos/Keyriven-0.1.0-macos-universal-unsigned.dmg.sha256`

`macos-dmg.sh` (invoked by `macos-build.sh`, or directly with `--app`/`--zip`)
stages `Keyriven.app` beside an `Applications -> /Applications` symlink and
creates the compressed read-only HFS+ DMG with `hdiutil` (`-format UDZO`,
deterministic volume name `Keyriven`), keeping the app byte-for-byte intact
(no re-signing). With `--zip` it requires a checksum-verified released zip
(`--expected-sha256` and/or the `.sha256` sidecar) before extracting with
`ditto`. `macos-dmg-smoke.sh` verifies the `.dmg.sha256` sidecar, attaches the
DMG read-only (`hdiutil attach -readonly -nobrowse`), checks the mount is
read-only and rejects writes, confirms the exact top-level layout
(`Keyriven.app` + `Applications -> /Applications`), validates Info.plist,
universal arm64 + x86_64 archs, `codesign --verify --deep --strict` (ad-hoc
signature, not Developer ID/notarized), static Rust core, proves mounted app
directories/modes/file hashes/symlinks are identical to the checksum-verified
zip app, runs packaged `--smoke` from the mounted bundle, and detaches.
Repackaging an already released zip:

```sh
./scripts/macos-dmg.sh --zip Keyriven-0.1.0-macos-universal-unsigned.zip \
  --expected-sha256 <released-sha256> --version 0.1.0
./scripts/macos-dmg-smoke.sh \
  --dmg dist/ports/macos/Keyriven-0.1.0-macos-universal-unsigned.dmg \
  --zip Keyriven-0.1.0-macos-universal-unsigned.zip \
  --zip-sha256 <released-sha256> --version 0.1.0
```

`macos-smoke.sh` extracts the zip with `ditto`, checks `Info.plist`, universal
architecture, `/usr/bin/codesign --verify --deep --strict`, static linking of
the Rust core (`otool -L` must not mention `keyriven_core`), then runs
`Keyriven.app/Contents/MacOS/Keyriven --smoke --smoke-report ...` and reads
the JSON with `plutil`. `--smoke` verifies the bundle identifier, core version
marker, calculator, blocked shell hint, AI `?` routing and portable
prepare/parse shaping (offline), ranking, pending file routing, indexed
file ranking, real installed app discovery, real-app ranking/frecency
round-trip, app cache round-trip, Monitor command result/empty-query second
row, Control+Space default with Option+Space fallback/no-Cmd+Space automatic
candidate, Spotlight candidate filtering, and single-instance lock/ready
handshake.

Data written by the app: `~/Library/Application Support/Keyriven/usage.json`,
`personalization.json` (favorites/quicklinks/aliases/snippets/clipboard
preferences including `clipboardRetentionDays`), `clipboard-history.json` only when clipboard history is opted in
(local plaintext; bounded/private file permissions), `apps-cache.json`,
`instance.lock`; non-secret AI endpoint/model in `UserDefaults`
(`KeyrivenAiBaseURL`, `KeyrivenAiModel`); the chosen global shortcut token in
`UserDefaults` (`KeyrivenHotkey` in the app bundle preference domain). The API
key is stored only in Keychain (or environment), never in files/preferences.

### Windows (native Windows x64 + Rust + .NET SDK 8.0.428)

```powershell
./scripts/windows-build.ps1
./scripts/windows-smoke.ps1
```

`windows-build.ps1` builds `keyriven_core.dll` for `x86_64-pc-windows-msvc`,
runs `cargo test --lib ports` (the Unix-only shell/MCP fixtures are not run on
Windows), runs `dotnet test` for `Keyriven.Core.Tests` against the real DLL
(including mocked HTTP/secure-store/env AI tests), publishes a self-contained
single-file WPF `Keyriven.exe` for `win-x64`, and creates:

- `dist/ports/windows/Keyriven-0.1.0-windows-x64-unsigned.zip` containing
  `Keyriven.exe`, `keyriven_core.dll` and `README.txt`
- `dist/ports/windows/Keyriven-0.1.0-windows-x64-unsigned.zip.sha256`

`windows-smoke.ps1` checks SHA256, extracts the zip to a temporary folder,
runs `Keyriven.exe --smoke --smoke-report ...` with `Start-Process -Wait`,
verifies every check (including AI `?` routing and portable prepare/parse,
offline) and `appCount > 0`, and prints Authenticode status
(expected `NotSigned` for the unsigned artifact).

Data written by the app: `%LOCALAPPDATA%\Keyriven\usage.json`,
`personalization.json` (favorites/quicklinks/aliases/snippets/clipboard
preferences including `clipboardRetentionDays`), `clipboard-history.json` only when clipboard history is opted in
(local plaintext, bounded), `apps-cache.json`, `files-cache.json`; non-secret AI
endpoint/model in `%LOCALAPPDATA%\Keyriven\settings.json`. The API key is stored
only in Windows Credential Manager (or environment), never in
files/settings/caches.

### Shared core on Linux (also CI `core` job)

```sh
./scripts/ports-core-check.sh
```

Runs header sync, `cargo fmt --check`, strict Clippy (`--all-targets --locked
-D warnings`), the full existing engine test suite plus the new `ports` tests,
and builds the library in all crate types (`rlib`, `staticlib`, `cdylib`).

Bridge tests can also be run on Linux against a locally built shared library
(this is how part of the local validation below was performed):

```sh
cargo build --manifest-path crates/engine/Cargo.toml --lib --release --locked
# SwiftPM bridge tests link libkeyriven_core.so (needs a Swift 5.9+ Linux toolchain)
swift test --package-path apps/macos -Xlinker -L"$PWD/crates/engine/target/release"
# .NET bridge tests
KEYRIVEN_CORE_LIBRARY="$PWD/crates/engine/target/release/libkeyriven_core.so" \
  dotnet test apps/windows/tests/Keyriven.Core.Tests/Keyriven.Core.Tests.csproj -c Release
```

## CI workflow and artifacts

[`.github/workflows/ports.yml`](../.github/workflows/ports.yml) is standalone
and triggers on `pull_request` and `workflow_dispatch` only. It has
`permissions: contents: read`, no secrets, no write token, no release/publish
job, concurrency cancellation and per-job timeouts.

- `core` (`ubuntu-latest`): runs `scripts/ports-core-check.sh` (shared core +
  Linux base engine regression).
- `macos` (`macos-15`): installs both Apple Rust targets, logs the runner
  architecture plus Xcode/Swift versions, runs `scripts/macos-build.sh` (which
  runs all SwiftPM tests including mocked AI network/keychain-settings tests),
  `scripts/macos-smoke.sh` and `scripts/macos-dmg-smoke.sh`, and uploads the
  unsigned zip + read-only DMG with their `.sha256` sidecars as
  `keyriven-macos-unsigned`. `macos-14` was retired by GitHub on
  2026-11-02, so the job targets `macos-15` instead.
- `windows` (`windows-2022`): installs Rust and .NET 8.0.428 from
  `apps/windows/global.json`, runs `scripts/windows-build.ps1` (including
  Rust core FFI and `.NET` mocked AI/bridge tests) and
  `scripts/windows-smoke.ps1`, uploads `keyriven-windows-unsigned`.

Both artifacts are unsigned local builds (see limitations). CI runs the native
builds, packaged smoke checks, and hosted macOS AppKit/SwiftPM regression tests
that exercise the real palette window/field editor, async search/AI
cancellation and stale-result protection, mocked OpenAI-compatible HTTP
requests (no live keys/network), scoped OpenCode Go header/session regression
checks, bounded safe failure diagnostics, `NSMetadataQuery` lifecycle, hotkey
planning and single-instance locking.
Hosted runners still cannot validate the user's live Spotlight index/TCC
prompts, physical global-hotkey delivery, real app launch/clipboard, multi-
display or VoiceOver behaviour; those remain hardware runbook checks.
The separate read-only `macos-dmg-repackage.yml` workflow is manual
(`workflow_dispatch`) and repackages an existing public release macOS zip on
hosted macOS (supply tag/asset/SHA256/version) and uploads
`keyriven-macos-dmg-repackage` without any release write permission. Release
tags also build and publish the unsigned macOS zip + DMG in `release.yml` for
future releases; no Apple credentials or notarization are involved.

Runner compatibility for the macOS job:

- `macos-15` is used because GitHub retired `macos-14` on 2026-11-02. On
  GitHub-hosted Actions, `macos-15` is an arm64 (Apple silicon) image; its
  Intel counterpart is `macos-15-intel`. The job logs `uname -m` so the host
  architecture is recorded, and produces a universal arm64 + x86_64 bundle on
  either host: both Rust Apple targets are installed explicitly and SwiftPM is
  invoked with `--arch arm64 --arch x86_64`.
- `scripts/macos-build.sh` and `scripts/macos-smoke.sh` need only Xcode command
  line tools (Swift 5.9+ / SwiftPM), Rust stable, and standard macOS tools
  present in `/usr/bin` on the hosted image (`ditto`, `plutil`, `codesign`,
  `lipo`, `otool`, `shasum`). They do not use Homebrew, version-pinned Xcode
  paths, Intel-only utilities, or `macos-14`-specific behaviour.
- Current `macos-15` images carry Xcode 16.x (Swift 6.x), which supports the
  package's `swift-tools-version:5.9` manifest and macOS 12.0 deployment
  target. Per GitHub's published schedule, `macos-15` deprecation starts
  2027-08-02 and retirement is 2027-11-29, so it is supported for this work;
  the Windows job remains on `windows-2022` and is unaffected.

## Hardware testing runbook (required after CI/build)

These steps must be performed on real Mac and Windows hardware. They have
**not** been executed on native Mac/Windows hardware during this change.

### Unsigned artifact install

- **macOS**: verify the `.dmg.sha256` sidecar, open
  `Keyriven-<version>-macos-universal-unsigned.dmg` and drag `Keyriven.app` to
  the `Applications` shortcut (or unzip the `.zip` and move `Keyriven.app` to
  `/Applications`). The app is ad-hoc signed for local execution only, not
  Developer ID signed or notarized. Gatekeeper warnings are expected for this
  unsigned build; follow the standard macOS prompt or use Finder's per-app
  Open action without disabling Gatekeeper or removing quarantine attributes.
- **Windows**: extract the zip to a folder (keep `keyriven_core.dll` beside
  `Keyriven.exe`), verify SHA256, run `Keyriven.exe`. SmartScreen may show
  “Windows protected your PC”; use More info → Run anyway only for a trusted
  build. No admin rights are requested (`asInvoker`). The zip is not signed.

### Functional acceptance checklist

1. Launch; verify one palette appears centered on the display with the mouse
   cursor and the search field has focus immediately. Type immediately without
   clicking.
2. Launch a second time (Finder/Explorer double-click or `open -n`): the
   existing instance toggles, the second process exits, no duplicate tray/menu
   icon or hotkey.
3. Hotkey visibility/occupancy:
   - macOS with Spotlight enabled: footer and menu-bar status menu must show a
     free chord (normally `⌃Space`, or `⌥Space` when Control+Space is occupied
     by an input-source/system shortcut or another app), never an automatic
     `⌘Space`. Press it to toggle and hold it briefly to confirm auto-repeat
     does not flicker the palette. Disabling Spotlight is not required; if you
     deliberately want `⌘Space` on a personal Mac, disable Spotlight’s shortcut
     first and launch with the explicit `KEYRIVEN_HOTKEY=cmd+space` override or
     record it in Settings. Do not change shortcuts on shared machines. Open
     Settings via the app menu (`⌘,`) and status menu, record a new chord, test
     Reset to Default, and verify a conflicting chord (for example Spotlight’s
     `⌘Space`) reports an error while keeping the previous working shortcut
     visible in the footer and status menu.
   - Windows: footer must never show `Win+Space`; normally `Ctrl+Space`. Hold
     another app with a registered `Ctrl+Space` hotkey and relaunch to observe
     fallback to `Ctrl+Shift+Space` / `Ctrl+Alt+Space` / `Ctrl+Alt+Shift+Space`
     or `No shortcut`.
   - Test `KEYRIVEN_HOTKEY=option+space` (macOS) / `alt+space` (Windows) for
     override parsing and occupancy fallback. Also confirm
     `KEYRIVEN_HOTKEY=cmd+space` on macOS is skipped while Spotlight owns it.
4. Keyboard: Up/Down wrap, PageUp/PageDown ±5, Ctrl+N/P, Enter, Esc; verify
   IME composition (e.g. Japanese/Chinese input) is not broken. Verify clicking
   a row activates it, clicking outside hides, Cmd+Tab / Alt+Tab hides, and
   reopening starts empty, focused and centered on the newly active display.
5. Apps: find common apps by name prefix, fuzzy subsequence, keyword; verify
   real icons render. Launch several; verify frecency moves them up on an empty
   query after reopening. Check `usage.json` contains no raw app names/paths.
6. Files: macOS search for a known file under `~/Documents` (Spotlight enabled)
   and confirm quick results; type another query immediately to verify stale
   Spotlight results are cancelled; test `/` files-only. Windows confirm files
   under Desktop/Documents/Downloads appear from cache after first index, and
   that `/` restricts to files only.
7. Calculator: `= 2+2`, `= sqrt(16)`, `= 2^10`, `= 0.1+0.2`, invalid `= 2+`;
   Enter copies the value and hides. Clipboard content should match exactly.
8. Hints: `> echo hi`, `@tool {}` show non-actionable hints and never launch
   anything or open a shell. Bare `?` shows a hint; `? question` shows the
   Ask AI row without any network activity while typing.
9. BYOK AI (optional, BYOK): open Settings (macOS `⌘,`/menu/status menu;
   Windows tray → Settings… or Ctrl+,) and verify accessible fields, Save
   Settings validation, key entry via secure field/password box, stored-key
   status without revealing the key, Remove Stored Key, and environment
   override status. On Enter over `? question`, verify the pending row, async
   answer row (Enter copies the full answer), readable error for a wrong key or
   unreachable provider (no key/question leakage), cancellation/stale-result
   behavior when editing the query or hiding, and that missing key fails
   offline before any network request. A reachable provider/key is optional for
   this check (do not use shared/live keys on shared machines).
10. Accessibility: VoiceOver (macOS) / Narrator (Windows) reads search field,
    result labels, AI status announcements and arrow-selection announcements;
    keyboard-only operation works; verify light, dark, high-contrast/
    increase-contrast, 100–200% display scaling and a secondary display. macOS:
    enable “Show scroll bars”/larger accessibility display text if available
    and check clipping; report issues.
11. Clean exit: macOS Quit from menu bar item and `⌘Q` while open; Windows tray
    right-click → Exit and `Ctrl+Q`. Confirm process disappears, hotkey is
    released (other apps can register it), and relaunch works.

### Latency and resource measurement

No performance numbers are claimed yet. Measure on each target machine and
record hardware, OS build, display scaling and whether Spotlight/Windows index
is warm:

- **Cold start**: time from executing `Keyriven.app`/`Keyriven.exe` until the
  palette is visible and accepts key input (Instruments App Launch on macOS;
  ETW/Xperf or a high-speed camera on Windows). Record app-count and cache
  presence.
- **Warm open-to-paint**: time from hotkey press to palette + first six rows
  visible. Use Instruments Time Profiler / `os_signpost` (macOS; add
  signposts around `showPalette`, core `search`, row render) or ETW/WPA +
  `QueryPerformanceCounter` log points (Windows), or 240 fps screen capture
  with frame counting. Report p50/p95 over ≥30 toggles.
- **Keystroke-to-results**: time from key event to re-rendered rows for app
  query and calculator (expect sub-frame; measure via signposts/ETW or camera).
  On macOS measure file results separately (debounce 140 ms + Spotlight gather
  up to 650 ms timeout, first display usually earlier); on Windows measure the
  immediate core-indexed merge.
- **Idle footprint**: RSS and CPU after 60 s hidden with core loaded (macOS
  `ps -o rss,%cpu -p <pid>` / Activity Monitor; Windows
  `Get-Process Keyriven | Select WorkingSet64,CPU` / Task Manager), plus energy
  impact in Activity Monitor / Energy Impact. Also record visible-idle memory.
- Suggested lightweight timing hooks to add during hardware validation:
  signposts in `LauncherController` (macOS) and ETW/Stopwatch logs around
  `ShowLauncher`/`RefreshResults` (Windows). Do not claim targets until these
  are measured; hosted CI runners are not valid latency hardware.

## Local validation performed (Linux host)

This repository was prepared on a Linux host. The following checks were run
locally with isolated tooling outside the repository (no sudo, no global
installs, `CARGO_BUILD_JOBS=1`):

- `cargo fmt --check`, strict Clippy (`--all-targets --locked -- -D warnings`)
  and `cargo test --locked` passed: 74 library unit tests (including the new
  portable AI routing/prepare/parse/shape tests and Monitor command
  prefix/pin/usage regression), 6 feature integration tests, 4 MCP fixture
  tests, 19 monitor tests and 6 protocol tests (109 total). The shared core
  release library also builds in `rlib` + `staticlib` + `cdylib` forms.
- `swift test` on Linux with Swift 6.0.3 linked the locally built
  `libkeyriven_core.so`: 34 tests passed — 6 `KeyrivenBridgeTests` (including
  real C ABI Monitor command result ID/value and usage identity plus offline
  AI `?` routing/prepare/parse shaping) and 28 `KeyrivenMonitorKitTests`
  (including SSH child-environment secret scrubbing).
  `swiftc -parse` passed for all macOS Swift sources, including the new
  AI/Settings/AppKit tests; hosted `macos-15` CI runs the AppKit/URLProtocol
  tests against the real Rust static library.
- All workflow YAML files parse locally, including the updated three-platform
  release pipeline (`meta` → Linux packages + macOS + Windows → tag-only
  publish).
- `Keyriven.Core.Tests` (xUnit, SDK 8.0.428) on Linux with
  `KEYRIVEN_CORE_LIBRARY` pointing at the locally built shared library: 14
  tests passed, exercising real P/Invoke for core paths, disposed handles and
  mocked HTTP AI transport/cancellation/timeout/redirect/bounds, config
  precedence and stale-result protection (no live keys or network).
- `dotnet build src/Keyriven.App` on Linux with `EnableWindowsTargeting=true`:
  WPF XAML/C# compilation (including the accessible AI settings window and
  palette AI integration) succeeded with 0 warnings and 0 errors. `dotnet
  publish -r win-x64 --self-contained -p:PublishSingleFile=true` also
  completed and produced `Keyriven.exe`; neither was executed locally (no
  Windows runtime here).
- Not validated locally: AppKit type-checking/runtime (no macOS SDK), WPF
  runtime behaviour, interactive UI flows, actual hotkey/Spotlight/icon/
  clipboard/tray behaviour, latency or memory numbers. Native hosted CI jobs
  in `ports.yml` and `release.yml` cover the native builds and packaged
  `--smoke` checks, but interactive behaviour still requires the hardware
  runbook above.

## Limitations (first usable ports)

- **Unsigned builds**: macOS bundles are ad-hoc signed only (not Developer ID,
  not notarized); Windows zips are not Authenticode signed. SmartScreen and
  Gatekeeper warnings are expected. No installer, auto-update, or
  notarized/Developer ID macOS signing.
- **Clipboard limitations**: text-only, opt-in history runs while the app is
  resident; sensitive markers are best-effort only (apps that do not mark
  secrets can still be copied). Hosted CI cannot exercise physical clipboard
  permissions/sensitive-marker behavior end-to-end; verify on real hardware.
  Snippets are plain text copied from the palette (no global expansion or auto
  paste). Favorites/quicklinks/snippets are edited via the local settings
  windows and persisted as plaintext config.
- **Shell/MCP not wired**: `>` and `@` remain hints; shell execution and MCP
  tools are intentionally unavailable in the native ports. Optional BYOK AI is
  wired via the shared Rust shaping helpers + native async HTTP; provider
  reachability, key validity, endpoint compatibility, streaming and full
  multi-line answer display are not included (answers show a snippet and copy
  the full bounded text). Error messages are deliberately generic so they
  never echo secrets or question text.
- **macOS file search** depends on Spotlight being enabled for the home scope;
  it searches filenames only, excludes hidden/Library/node_modules/Caches/`.app`
  paths, skips one-character queries, caps candidates at 200 and waits at most
  650 ms (partial results are ranked). Remote/dataless iCloud files and
  Spotlight-disabled volumes are not covered. `NSMetadataQuery` runs on the
  main run loop and cancellation stops the active query. macOS Files & Folders
  privacy consent (TCC) and iCloud “Desktop & Documents” layouts can change
  which items Spotlight returns for an unsigned, non-sandboxed app; verify on
  hardware and grant access if prompted.
- **Windows file search** is a background filename index of Desktop, Documents
  and Downloads only (depth 4, 12k files, skips hidden/system/reparse/
  node_modules/etc.), not the Windows Search index. `%LOCALAPPDATA%`/`AppData`
  and other drives are excluded; stale entries disappear only after refresh.
- **Windows apps** are discovered from Start Menu `.lnk`/`.exe` files; packaged
  Store/UWP entries exposed only through the virtual `AppsFolder` are not
  enumerated, and custom Start Menu locations are not scanned. Start Menu
  startup entries and uninstall/readme shortcuts are skipped.
- **macOS apps** skip nested helper bundles inside `.app` packages and depths
  greater than 4; apps without readable `Info.plist` names are skipped.
  Localized `InfoPlist.strings` names are not resolved.
- **Preferences**: macOS Settings supports global-shortcut recording, reset,
  persistence and conflict handling plus BYOK AI endpoint/model/secure-key
  settings; Windows has an accessible AI settings window (tray menu / Ctrl+,)
  while global shortcut remains env-overridable only. Appearance follows OS
  light/dark (macOS effective appearance, Windows registry theme read on
  show/system change). Environment overrides (`KEYRIVEN_HOTKEY`,
  `KEYRIVEN_AI_*`, `OPENAI_API_KEY`) remain available on both platforms.
- **Tooling**: Windows CI runs only `cargo test --lib ports`; the existing
  Unix-only engine tests remain in the Linux `core` job. The SwiftPM executable
  target exists only on macOS (Linux builds just the bridge + tests).
- **Peak behaviour unmeasured**: no latency/memory numbers are claimed before
  hardware runs described above. Accessibility behaviours are designed in but
  need VoiceOver/Narrator sign-off.
