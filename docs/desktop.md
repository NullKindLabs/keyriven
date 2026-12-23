# Keyriven desktop (`keyriven`)

GTK4 single-instance toggle launcher for the Keyriven keyboard-first launcher.
Plain GTK4 only — no libadwaita dependency — so it builds and runs on any
stock Ubuntu GNOME setup with `libgtk-4-dev`.

## Build, install, shortcut

```sh
./scripts/build.sh                 # release build (desktop + engine if present)
PREFIX=$HOME/.local ./scripts/install.sh
./scripts/setup-shortcut.sh        # optional script: conflict-aware GNOME shortcut (--dry-run previews)
./scripts/test-mock.sh             # offline tests + mock-engine protocol smoke
```

`install.sh` installs `keyriven` and, when built, `keyriven-engine` **side by
side** in `$PREFIX/bin`, plus a `keyriven.desktop` entry with an absolute
`Exec=` path and its icon under `$PREFIX/share/icons`. It never deletes or
overwrites unrelated files (including same-named files from older installs). On a normal dev
machine just install `libgtk-4-dev` (and Rust via rustup) and run the same scripts. The scripts use `cargo`
and `pkg-config` exactly as supplied by your environment — with a
nonstandard local toolchain/sysroot, export `CARGO_HOME`/`RUSTUP_HOME`/`PATH`
and `PKG_CONFIG_PATH`/`PKG_CONFIG_SYSROOT_DIR`/`LD_LIBRARY_PATH` yourself
first; no toolchain path is hardcoded or auto-detected.

Running `keyriven` second time toggles the running instance closed/open
(GtkApplication single-instance activation). Pressing the configured
shortcut is therefore both open and close.

### First launch (Ubuntu GNOME Wayland first)

On the first normal graphical launch from a `.deb` (`/usr/bin/keyriven`), an
AppImage (using the stable outer `$APPIMAGE` path, never the temporary
mount path), or a user-local build (the actual resolved executable path),
Keyriven sets up a persistent global toggle shortcut once:

1. It reads built-in window-manager/shell/Mutter/media-keys shortcuts,
   custom GNOME keybindings, and IBus input-method hotkeys through
   `gsettings` (the supported GNOME/dconf API). Existing bindings are
   read-only: Keyriven never overwrites, rebinds, or disables them.
2. It tries **Alt+Space**, **Super+Space**, **Ctrl+Space**, then
   **Ctrl+Alt+Space** in order and uses the first chord with no conflict.
   On a stock Ubuntu GNOME install Alt+Space (`activate-window-menu`),
   Super+Space (`switch-input-source`/IBus) and Ctrl+Space (IBus trigger)
   are occupied, so the fallback is normally **Ctrl+Alt+Space**.
3. It registers a GNOME custom keybinding at
   `/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/`
   with the actual executable path, then **verifies** the write by reading
   name/command/binding and the custom-keybindings list back and re-scanning
   for conflicts. Anything less than a verified match is reported as a
   failure (partial writes are rolled back) — success is never claimed
   without verification.
4. An existing Keyriven binding is reused and its command path updated
   instead of adding a duplicate. Ownership requires content evidence (a
   "Keyriven" name and a keyriven-like command with a valid active chord), never
   the path alone: a foreign, inactive, empty or malformed entry occupying
   the canonical path is left untouched and setup fails safely with an
   actionable GNOME Settings message. User-created "Keyriven" entries at moved
   paths are still adopted. Later launches reconcile a moved AppImage/binary
   path without recreating a shortcut the user removed or changing the
   chosen chord.
5. If all four preferred chords are occupied, the welcome dialog lists the
   conflicts and offers a manual choice (including a custom GNOME
   accelerator such as `<Super>k`). Invalid, occupied, unknown or denied
   choices are rejected with a readable explanation.
6. Login autostart is enabled by default through the standard XDG autostart
   file `$XDG_CONFIG_HOME/autostart/keyriven.desktop`
   (`Exec=<keyriven> --autostart`, hidden, single-instance). The welcome
   dialog shows a "Start Keyriven with my desktop session" checkbox so it can
   be opted out immediately; changing it later removes/adds only Keyriven's
   own managed entry and never touches a foreign file at that path.

The welcome dialog shows the **actual verified shortcut** (or the manual
choice/error state) with a **Change shortcut** button. Settings (Ctrl+,)
also has a verified shortcut status, **Change shortcut…** (presets, custom
chord, or **Disable shortcut**), and the start-on-login toggle. Changes are
written through `gsettings`/XDG autostart, verified, and persisted in
`settings.conf`; duplicate custom-keybinding paths are collapsed and only
Keyriven's own binding is ever modified or removed.

Outcomes are persisted (`first_launch_complete`, `welcome_done`) so
automatic setup and the welcome dialog are not repeated on every launch,
including after denial, unsupported desktops, unknown conflict state, or
"all taken". Unsupported desktops, missing GNOME schemas/gsettings,
unreadable conflict sources (unknowns), permission/dconf denials and
verification failures are reported gracefully without claiming success or
changing existing bindings. Hidden `--autostart` launches, headless
invocations (no `DISPLAY`/`WAYLAND_DISPLAY`), CI, and
`KEYRIVEN_SKIP_FIRST_RUN_SETUP=1` perform no shortcut/autostart writes, so
tests and scripted launches cannot surprise the live session.

### `scripts/setup-shortcut.sh` (optional, same rules)

The script uses the same GSettings conflict detection, preference order
(Alt+Space, Super+Space, Ctrl+Space, Ctrl+Alt+Space), conflict refusal,
ownership checks, read-back verification and actual executable path
resolution. It never overwrites existing bindings, refuses to update or
remove foreign/inactive/ambiguous entries at the canonical path, reuses or
updates a verified Keyriven-owned binding, and verifies `gsettings` writes
before reporting success. Requires `gsettings` and `python3` (both stock
Ubuntu); with a nonstandard session, wire the real desktop bus as usual.

```sh
./scripts/setup-shortcut.sh --dry-run          # preview chosen chord and gsettings writes
./scripts/setup-shortcut.sh                    # first free preferred chord, verified
BINDING='<Super>k' COMMAND=/path/to/keyriven ./scripts/setup-shortcut.sh
./scripts/setup-shortcut.sh --remove           # remove only Keyriven's custom binding
```

The script only manages the shortcut; first launch/Settings owns the
login autostart entry (both use the same XDG path). If all preferred
shortcuts are in use it exits with the conflict list and suggests
`BINDING=...` or Keyriven Settings. `scripts/test-shortcut-setup.sh` tests
the script against a fake `gsettings` and isolated state file.

### Manual GNOME setup (what the app/script automate)

Run `command -v keyriven` to get the actual path, then use the same canonical
path/key names (substitute `/path/to/keyriven`; do not overwrite existing
bindings):

```sh
gsettings set org.gnome.settings-daemon.plugins.media-keys custom-keybindings "['/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/']"
gsettings set org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/ name 'Keyriven'
gsettings set org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/ command '/path/to/keyriven'
gsettings set org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/ binding '<Control><Alt>space'
```

Keep any other paths already in `custom-keybindings` when editing manually.
The app's Settings text no longer hardcodes Super+Space; use Change shortcut
or the commands above. No portal permission dialog is involved on GNOME for
GSettings custom keybindings; using GSettings respects dconf policy/denial.

## Keyboard

| Key | Action |
|---|---|
| ↑ / ↓, Ctrl+P / Ctrl+N | move selection |
| PageUp / PageDown | move by five |
| Tab | open the contextual action panel for the selected result (when actions exist) |
| action panel: ↑ / ↓, Tab / Shift+Tab | move between safe actions; Esc closes; Enter runs the selected action |
| Enter | open selected result (default action); on a `?` query, submit it to AI; on a snippet/clipboard row, copy |
| Esc or Ctrl+Q | close (clears the query) |
| Ctrl+, | open Settings |
| mouse click | activate that row |

The **contextual action panel** keeps safe defaults and exposes explicit
clipboard management only on clipboard-history rows. Apps offer Open and
Add/Remove Favorites; quicklinks offer Open link, Copy URL and Add/Remove
Favorites; file results offer Open, Reveal in folder and Copy path; calculator
results offer Copy result; AI answers offer Copy answer; snippets offer Copy
snippet, Preview and Add/Remove Favorites; built-in command rows offer Open;
clipboard rows offer Copy item, Preview, Pin/Unpin, Delete item and **Clear
history…**. Clearing opens a confirmation dialog and removes **all** saved
entries, including pinned entries (pinned entries only survive automatic
retention/eviction, not Clear). `>` command confirmations, MCP tools and
`status` rows do not add quick actions; shell confirmations still require the
existing explicit dialog.

The launcher also hides when it loses focus (unless a dialog is open).

## Query routing (decided locally, before any I/O)

| Query | Behaviour |
|---|---|
| plain text | local app search + quicklinks only. Nothing leaves the machine. |
| `/ report` | engine plain search (local files/commands). The `/` is stripped locally and the remainder is sent as a **plain** engine query — this is the only way plain engine search is reachable. `/` alone, or a remainder starting with `=`, `>`, `@`, `?` or `/` (e.g. `/=2+2`), is **not** forwarded; a hint row is shown instead. |
| `= 2+2` | engine `search` (calculator). Results are copyable. Forwarded unchanged. |
| `> ls -la` | engine `search` (explicit shell). Results ask for confirmation first. Forwarded unchanged. |
| `@tool {"x":1}` | engine `search` (configured MCP tool). Forwarded unchanged. |
| `? what is …` | BYOK AI — **only when Enter is pressed**, handled locally, never sent to the engine. |
| `!sig` | local snippet (`!` lists snippets). Expands `{date}` locally and copies plain text on Enter; never forwarded to the engine. |
| `~ note` | search opt-in local clipboard history (copy, preview, pin/unpin, delete, clear with confirmation). Never forwarded to the engine. |
| `Clipboard History` / `cb` | explicit searchable launcher command; Enter switches to the `~` clipboard-history search mode (no clipboard text is returned in ordinary search). |
| `Snippets` / `sn` | explicit searchable launcher command; Enter switches to the `!` snippet search mode. |

While typing, `?` queries show only a hint row. No network and no command
execution happen while typing anywhere in the launcher. Engine searches
(including `/`) are debounced (150 ms); only the validated query produced by
the routing helpers is ever sent.

## Engine bridge (exact contract)

The desktop starts one persistent sibling `keyriven-engine` (env override
`KEYRIVEN_ENGINE_PATH`, then sibling of the `keyriven` executable, then
`PATH`), lazily on the first `=`/`>`/`@`/`/` query, via pipes — never a shell.

- UTF-8 JSON Lines, one response per request id, stdout flushed by the
  engine, diagnostics only on stderr (inherited, never parsed).
- Requests: `{"id":1,"op":"search","query":"= 2+2"}` and
  `{"id":2,"op":"run","value":"opaque engine token"}`. A `/report.txt`
  query is sent as `{"id":3,"op":"search","query":"report.txt"}` — the
  slash stripped, no other prefix added.
- Responses: `{"id":1,"items":[{"title":"4","subtitle":"Calculator","action":"copy","value":"4"}],"error":null}`.
- Actions: `copy` copies `value`; `display` shows `value` as plain text;
  `confirm` prompts with `title`+`subtitle` and only then sends `run`
  with the unchanged `value`.
- Responses with stale ids are ignored. Desktop deadlines sit beyond the
  engine's bounded maxima (engine `config.rs` clamps `search.timeout_ms`
  to 5 s, `mcp.timeout_ms` to 60 s and `shell.timeout_ms` to 120 s): a
  `search` waits 15 s and a confirmed `run` waits 130 s, so a legitimate
  at-the-limit response — including the engine's own timeout/error at its
  5 s default shell bound — arrives first instead of racing a fixed 5 s
  desktop deadline and dropping longer confirmed operations. If a `run`
  exceeds even that, the notice warns it may have run or may still be
  running and must be checked before repeating (never suggesting a blind
  rerun), and the confirm row is withdrawn. Output lines over 1 MiB are
  discarded; items are bounded to 20 per response.
- If the engine is missing or dies, the launcher keeps working, shows a
  readable notice, and respawns it on the next engine query.
- A reader thread feeds an mpsc channel that the UI polls, so the
  interface never blocks on the engine.

## App discovery, ranking, launch

Apps are discovered once at startup via `gio::AppInfo::all()` (filtered by
`should_show()`), enriched with GenericName/Keywords/Categories parsed
from the `.desktop` file. Matching is a case-insensitive subsequence
fuzzy score with prefix/exact/word-boundary/consecutive bonuses, weighted
by field (name > generic name > keywords > comment/exec > categories),
plus a modest bounded usage/favorite boost. Exact user quicklink aliases
(and exact app names) win over built-in command shortcuts. An empty query
shows favorite/most-used apps first, then quicklinks. Launching looks the
`AppInfo` up by desktop id and launches it directly (no shell).

### Explicit launcher commands and local usage ranking

Built-in commands are static, searchable rows: **Clipboard History**
(`cb` or `~`; switches to clipboard-history search) and **Snippets** (`sn`
or `!`; switches to snippet search). `cb`/`sn` shortcuts apply only when the
whole trimmed query equals that token and are suppressed when a user quicklink
alias or exact app name claims it. Exact user quicklink aliases are an
explicit top priority tier before truncation; an unclaimed built-in `cb`/`sn`
outranks normal app matches. Queries that merely start with `cb`/`sn` or
include extra words (for example `cbm`, `cb report`, `snap`, `sn some`) remain
ordinary app searches; command rows never contain clipboard or snippet
content.

Usage for **apps and built-in commands** is stored locally in
`$XDG_STATE_HOME/keyriven/usage.json`, backward compatible with the existing
`{"counts":{...}}` file (new writes add `last_used` timestamps). Only successful
app launches and command openings are recorded; identifiers are app desktop ids
or static command ids (`command:clipboard-history`, `command:snippets`), never
queries, clipboard text, snippet text or AI prompts. The deterministic bonus is
modest and bounded to 50: `min(uses, 10) * 4` plus recency buckets (≤1 h +10,
≤1 day +7, ≤7 days +4, ≤30 days +1). Text relevance remains primary, ties break
by name/title then id, and the store is capped at 512 entries.

## Settings & themes

Settings live in `$XDG_CONFIG_HOME/keyriven/settings.conf` (plain
`key=value`, editable by hand or via Settings → Ctrl+,):

```ini
color_scheme=system        # system | light | dark
accent=blue                # blue | teal | rose
ai_base_url=https://api.openai.com/v1
ai_model=gpt-4o-mini
quicklink=GitHub | https://github.com | gh
quicklink=Docs | https://example.com/docs | docs
snippet=sig | Best regards,\nPrakhar {date}
favorite=app | org.gnome.Calculator.desktop
favorite=quicklink | https://github.com
clipboard_history_enabled=false # opt-in local text-only clipboard history
clipboard_history_paused=false  # pause capture while keeping history searchable
clipboard_exclude=password=      # one case-insensitive substring per line (max 32)
clipboard_retention_days=7       # unpinned retention, 1..365 days (default 7)
welcome_done=false         # first-launch welcome dismissed
first_launch_complete=false # automatic first-launch setup attempted
shortcut_enabled=true      # GNOME toggle shortcut managed by Keyriven
shortcut_binding=          # canonical GNOME chord, e.g. <Control><Alt>space
autostart_enabled=true     # XDG login autostart entry enabled
```

- Themes: Light/Dark set GTK's prefer-dark flag; System leaves the GTK
  theme in charge. Accent colours recolour selection/focus highlights.
- Quicklinks appear on the empty-query screen and match the typed query
  by label/URL/alias. Only `http://`/`https://` URLs with a valid host open.
  Aliases are optional lowercase tokens (`quicklink=GitHub | https://github.com | gh`);
  typing `gh` resolves the quicklink locally. The defaults include GitHub (`gh`)
  and Wikipedia (`wiki`).
- Favorites are persisted locally in `settings.conf` (`favorite=app | <desktop id>`,
  `favorite=quicklink | <url>`, `favorite=snippet | <name>`). On an empty query
  favorites are listed first, still ranked with the existing usage/name ordering;
  favorite app/quicklink matches receive a small boost in typed results. Toggle
  favorites from the contextual action panel (Tab) or edit `favorite=` lines.
- Snippets are local plain text stored in `settings.conf` as
  `snippet=name | text` (one per line; use `\n` for newlines and `{date}` for
  today's local date). `!` lists them; `!name` shows a bounded preview and Enter
  copies the expanded text. There is no system-wide text expansion or automatic
  paste.
- Settings also edits quicklinks (with aliases), snippets, and clipboard history
  settings (`Save` applies them). Clipboard history is off by default. When
  enabled it stores local text only under
  `$XDG_STATE_HOME/keyriven/clipboard-history.json` (mode 0600), bounded to 100
  entries, 64 KiB per entry, 1 MiB total, and configurable retention for unpinned
  entries (`clipboard_retention_days`, 1–365 days, default 7; old files without
  the key keep 7). Expired unpinned entries are pruned and persisted on startup,
  history access and retention changes (using the stricter old/new window, even
  while capture is paused) and write errors are surfaced; pinned entries (max
  50, bounded by total size) survive automatic retention/eviction but **Clear
  history** removes all entries including pinned ones. Settings and the
  clipboard-row contextual actions
  support search, copy, pin/unpin, delete, clear (with confirmation), capture
  current clipboard, pause, and exclusions. No networking or telemetry is
  involved.
- On GNOME Wayland background clipboard monitoring is unavailable by design;
  Keyriven does **not** try to bypass compositor permissions. Instead Settings
  shows the limitation and offers **Capture current clipboard** while Keyriven is
  focused. On X11, clipboard changes are captured event-driven (only while
  Keyriven is running, history enabled and not paused); sensitive MIME hints and
  configured exclusions are skipped. Apps that do not mark secrets cannot be
  detected, so pause capture when copying secrets. Background capture is not
  available when the app is not running.
- Toggle shortcut / Start on login: shown with verified status in Settings;
  Change shortcut opens the conflict-aware chooser (or Disable shortcut)
  and login autostart is toggled independently. These two controls apply
  and persist immediately; Save still applies theme/AI/quicklinks. Legacy
  settings files without the new keys get safe defaults (first launch
  pending, shortcut enabled, autostart enabled).

## BYOK AI (`?` queries)

- Triggered **only** by pressing Enter on a `?` query (or choosing the
  "Ask AI" row). Nothing is sent while typing, and `?` queries are never
  forwarded to the engine.
- Provider: any OpenAI-compatible `POST {base}/chat/completions`
  (`choices[0].message.content` is displayed as selectable plain text),
  including [OpenCode Go](opencode-go.md) at
  `https://opencode.ai/inference/go/openai/v1` with its documented Chat
  Completions models. Requests to that official Go endpoint send
  `User-Agent: Keyriven/0.1.0` and a stable per-session opaque
  `x-opencode-session`; no other provider receives those headers, and
  Keyriven does not impersonate another client. Responses-only models remain
  unsupported unless a Responses protocol path is explicitly implemented and
  tested; see [OpenCode Go](opencode-go.md).
- Key comes from the environment: `KEYRIVEN_AI_API_KEY`, falling back to
  `OPENAI_API_KEY`. It is never stored on disk, never logged, and error
  messages contain neither the key, your question, nor raw provider response
  text. Missing key shows a readable hint row.
- Overrides: `KEYRIVEN_AI_BASE_URL`, `KEYRIVEN_AI_MODEL` (win over settings).
- Answers are bounded (256 KiB, 30 s timeout); redirects are refused.
  Provider failures show the HTTP status and, when present in a bounded JSON
  error object, only short machine-style `error.type`/`error.code` tokens
  (8 KiB inspection cap; free-form provider messages are never echoed).
  Keyriven keeps **no query
  history at all**, so nothing sensitive is recorded.
- Stale-result protection: each submission carries a monotonically
  increasing generation. Editing the query or hiding the launcher
  invalidates the in-flight generation, so a late answer **or error** for
  an older question is dropped — never displayed over a newer query and
  never clearing a newer pending request.

## Privacy summary

No telemetry, no query logging, and no clipboard networking. Persisted data:
settings (theme, AI endpoint/model, quicklinks/aliases, snippets, favorites,
first-launch/shortcut/autostart state, clipboard preferences/exclusions), per-app
launch/command usage counts and timestamps (app desktop ids and static command
ids only; never queries, clipboard text or snippet text), and — only when opted
in — local clipboard history text in a private (`0600`) state file. AI
questions remain unpersisted; secrets exist only in the environment of the
running process. Clipboard history is local plaintext on disk; clear it or
pause capture when handling secrets. Clear removes pinned entries too. Linux
sensitive-clipboard hints are best-effort (Wayland background capture is not
attempted; X11 hints vary by toolkit).

## Tests

```sh
./scripts/test-mock.sh        # cargo test + mock protocol smoke + shortcut script tests
./scripts/test-shortcut-setup.sh  # isolated fake-gsettings tests for setup-shortcut.sh
cargo test --manifest-path apps/desktop/Cargo.toml
cargo clippy --manifest-path apps/desktop/Cargo.toml --all-targets -- -D warnings
cargo fmt --check --manifest-path apps/desktop/Cargo.toml
```

Coverage: fuzzy ranking/routing (including `/` stripping to a plain engine
query, local `!` snippet and `~` clipboard routes that never reach the engine,
and refusal to forward empty or `= > @ ? /`-prefixed remainders),
first-launch shortcut setup with an in-memory GSettings mock and isolated
temp config (recorded laptop fixture where Alt+Space/Super+Space and IBus
Ctrl+Space are occupied so Ctrl+Alt+Space is chosen; fallback ordering;
custom/IBus conflicts preserved; all-taken manual choice; unknown source,
denial and failed-verification rollback never claim success; unsupported
desktop and headless/CI/hidden skip with no writes; existing install/path
adoption without duplicates; moved-executable reconcile; disable removes
only Keyriven and persists; autostart opt-out/foreign-file protection;
settings persistence round-trip; foreign and inactive/malformed canonical
path entries protected on setup, manual apply, reconcile and disable; existing
Ctrl+Space adopted with warning; moved Keyriven adopted beside a foreign
canonical entry), plus fake-gsettings tests for `setup-shortcut.sh`
(dry-run, fallback, idempotency, all-taken refusal, explicit conflict refusal,
remove, denial, foreign/inactive/malformed canonical protection, existing
Ctrl+Space warning, moved Keyriven adoption beside foreign canonical),
presentation tests for explicit commands/aliases (`cb`/`sn` exact-only, user
alias precedence, normal `cb*`/`sn*` app searches, command usage boost/restart),
clipboard management actions/retention/clear-including-pinned, favorites/quicklink
aliases, snippets (`{date}` preview
and copy), contextual actions (files open/reveal/copy path, calculator/AI copy, command
open, clipboard Pin/Unpin/Delete/Clear only on clipboard rows; shell/MCP rows
never expose destructive actions), settings validation/persistence for aliases, snippets,
favorites and clipboard exclusions, clipboard opt-in/pause/retention/size/pin
bounds and private-file persistence; deadline alignment (search/run desktop deadlines exceed the engine's
clamped maxima from `config.rs`; run-timeout feedback warns the operation
may have run and must be checked before repeating, never suggesting a
blind rerun),
AI generation invalidation (stale results/errors dropped after a query
change; stale completions do not clear newer pending requests), settings
parsing + URL validation, catalog discovery (headless), engine protocol
fixtures (valid, error, malformed, unknown actions, bounds), a Python
mock engine end-to-end (calculator copy, confirm→run token, `@` display,
plain `/`-stripped file search, readable errors, missing-engine recovery),
and a local mock OpenAI-compatible HTTP provider (request shape, Bearer
key, 401 handling without leaking the key, redirect refusal, bounded safe
failure diagnostics, missing-key offline path, and scoped Go-header helper
checks).

## Limitations (first release)

- Window positioning is a normal centered GTK window (no layer-shell
  anchoring); focus-out hide approximates launcher behaviour.
- "System" colour scheme follows the GTK theme rather than the portal
  colour-scheme; Light/Dark are exact.
- App discovery is startup-time; newly installed apps appear next launch.
- `?` AI needs a reachable HTTPS provider (or a local OpenAI-compatible
  server via base URL); there is no offline model.
- Engine features (`=`, `>`, `@`, and plain file search via `/`) need a
  `keyriven-engine` binary built from `crates/engine` installed next to
  `keyriven` or on `PATH`; without one those queries show a readable notice
  and everything else works.
- Performance claims are not made yet: measure warm-open latency/idle
  memory on target hardware before quoting numbers (see README.md).
- Shortcut setup targets Ubuntu GNOME (GSettings custom keybindings); other
  desktops (KDE, XFCE, wlroots compositors, etc.) are reported unsupported
  gracefully rather than configured. Portal-registered global shortcuts
  from other apps cannot be enumerated through GSettings, so conflict
  checks cover GNOME built-ins, GNOME custom keybindings and IBus hotkeys
  that are visible to GSettings; GNOME's own shell/extension internals that
  are not exposed there are likewise not enumerable. Verification confirms
  the stored GSettings values and conflict re-scan, not a physical key-press
  end-to-end test. If GNOME/dconf is read-only or denies writes, setup
  reports denial and changes nothing. AppImage autostart/shortcut entries
  embed the outer `$APPIMAGE` path, so moving/renaming the AppImage requires
  one normal launch to reconcile the stored command path. Hidden
  `--autostart` instances stay running until logout; disabling autostart
  affects the next login. On unsupported desktops, first-launch autostart
  is not auto-installed and the stored preference starts disabled (the
  welcome/settings toggle can still opt in to the XDG autostart entry).
- **Clipboard history**: Linux background capture is only attempted on X11 while
  Keyriven is running; on GNOME Wayland background monitoring is unavailable by
  design, so use Settings → Capture current clipboard while focused. Sensitive
  hints are best-effort (X11 toolkit hints vary); configured exclusions and
  pausing are the reliable controls for secrets. History is stored locally as
  plaintext under your user state directory (mode 0600) and is not encrypted.
- **Snippets**: plain-text local copy only (`{date}` expands locally); no
  system-wide expansion, auto-paste or rich formatting.
