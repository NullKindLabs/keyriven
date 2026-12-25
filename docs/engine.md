# Keyriven engine (`keyriven-engine`)

**Everything within reach.**

`crates/engine/` is the local, offline capability engine for Keyriven. It is a
standalone Rust package with its own `Cargo.lock`, tests and binary
(`keyriven-engine`). It owns:

- the JSON Lines protocol and validation,
- arithmetic calculation (`=`),
- local fuzzy file search and privacy-preserving history ranking,
- explicit, confirmed shell commands (`>`),
- configuration and persistent storage,
- local stdio MCP tool discovery and confirmed invocation (`@`),
- bounded input, results, output, memory and timeouts.

## Boundaries

- **Desktop owns** the window, app catalog/ranking, quicklinks, icons, launch,
  clipboard/display handling and `?` BYOK AI queries. AI requests are never
  forwarded to the engine; if a `?` query reaches the engine it is rejected
  with a readable error and no network activity.
- **Engine owns** only the features listed above. It never opens a network
  connection and never executes anything during `search`: calculator and file
  search are local and side-effect free, while shell and MCP actions require an
  explicit `run` of an opaque confirmation token.
- Desktop starts one persistent `keyriven-engine` process asynchronously over
  pipes, sends UTF-8 JSON Lines on stdin and reads responses on stdout.
  Diagnostics go only to stderr. Desktop ignores stale response IDs and keeps
  working if the engine is missing.

## Build and test

From `crates/engine/`:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

The binary is `target/release/keyriven-engine` (or `target/debug/keyriven-engine`).
With no arguments it serves the JSON Lines protocol described below. It also
exposes `--wm-rpc` (newline-delimited JSON RPC for Linux optional window
management) and `--wm-action <action> [--window-id <id>]` for one-shot
window actions; see [`window-management.md`](window-management.md). Configure
the JSON Lines engine with files/environment described
below. A development iteration uses `cargo test` which also builds and runs the
mock MCP fixture tests.

## Protocol

### Framing

- One JSON object per line on stdin, UTF-8, newline (`\n`) terminated. A final
  line without a trailing newline is processed at EOF.
- Exactly one compact JSON response line is written and flushed per non-empty
  input line, in request order. Blank/whitespace-only lines are ignored.
- stdout carries only protocol responses. All diagnostics are written to
  stderr.
- Invalid UTF-8, overlong lines, invalid JSON and invalid request shapes produce
  an error response and do not terminate the engine.
- Input lines are capped by `limits.max_line_bytes` (default 262144). Overlong
  lines are drained and answered with ID `0`.
- EOF on stdin exits with status `0`; a broken stdout pipe exits cleanly.

### Envelopes

Request:

```json
{"id":1,"op":"search","query":"= 2+2"}
{"id":2,"op":"run","value":"opaque engine token"}
```

Response:

```json
{"id":1,"items":[{"title":"4","subtitle":"Calculator","action":"copy","value":"4"}],"error":null}
{"id":2,"items":[],"error":"Readable message"}
```

- `id` is a JSON unsigned integer. Missing, negative, fractional, string or null
  IDs are rejected with response ID `0`. Valid envelopes with errors echo their
  ID.
- Every response has exactly `id`, `items`, `error`. `error` is `null` on
  success or a bounded readable string on failure.
- Every item has exactly four string fields: `title`, `subtitle`, `action`,
  `value`. Actions are `copy`, `display` and `confirm`.
- `search` requires a string `query`; `run` requires a string `value`. Fields
  are bounded by `limits.max_query_bytes` / `limits.max_value_bytes`. Unknown
  extra fields are ignored.
- Protocol fields are never interpolated into shell commands. The only shell
  execution path is a confirmed `>` action passed unchanged as the single
  script argument to the configured shell.
- All text fields and errors are truncated on UTF-8 boundaries within their
  configured byte bounds.

### Actions

| Action | Desktop behavior |
| --- | --- |
| `copy` | Copy `value` to the clipboard. |
| `display` | Show `value` as plain text. |
| `confirm` | Prompt with `title` and `subtitle`; only after explicit user confirmation send `run` with the unchanged `value` token. |

Opaque `confirm` tokens start with `act_` and are single-use, expire after
`limits.pending_ttl_ms`, and are capped at `limits.pending_actions` (oldest
evicted). Tokens are not commands or arguments and are never persisted.
Replaying, guessing, expiring or passing a raw command/argument as `run` value
returns `"Unknown or expired action token"`.

### Search prefixes

| Prefix | Behavior |
| --- | --- |
| `=` | Calculator. Returns a `copy` item with `title`/`value` = result and `subtitle` = `Calculator`. Incomplete/invalid expressions return no items and `error: null` so typing stays quiet. |
| `>` | Explicit shell command. Discovery of confirmation item only; never executes during `search`. |
| `@` | Configured MCP tool with JSON arguments. Validates tool and arguments; returns a `confirm` item; never invokes during `search`. |
| `?` | Rejected locally with a readable error; AI belongs to desktop. |
| none | Local fuzzy file search with history ranking. |

Leading/trailing whitespace is trimmed before prefix detection. Empty queries
return no items.

#### Calculator examples

Supported grammar (no `eval`, no dynamic code):

- decimal and `0x` hex numbers, scientific notation (`1e-3`),
- binary `+ - * / % ^` (`^` right-associative), unary `+ -`, parentheses,
- constants `pi`, `e`, `tau`,
- functions: `sqrt abs ln log log10 exp sin cos tan asin acos atan floor ceil
  round min max pow hypot` (one or two numeric arguments as appropriate),
- expression length <= 4096 bytes, <= 512 tokens, nesting depth <= 64.

Division/modulo by zero and non-finite results produce no item. Results are
formatted without trailing zeroes (`2+2` -> `4`, `0.1+0.2` -> `0.3`, very
large/small values in `1.23e-7` style).

#### Plain file search

```json
{"id":3,"op":"search","query":"project notes"}
{"id":3,"items":[{"title":"notes.md","subtitle":"File · projects","action":"display","value":"/home/ada/projects/notes.md"}],"error":null}
```

- Searches configured `search.roots` (default `~/Desktop`, `~/Documents`,
  `~/Downloads`; `~/` expansion only, no variables or shell expansion).
- Skips symlinks, hidden entries unless `search.include_hidden` is true, names
  in `search.exclude`, unreadable directories and missing roots.
- Fuzzy matching is case-insensitive and multi-term: every whitespace-separated
  term must match as an ordered subsequence; filename matches and contiguous
  word-boundary matches score higher, then relative-path matches; shallower
  paths get a small preference.
- Bounded by `search.max_results` (12), `search.max_files` entries examined
  (4000), `search.max_depth` (5) and `search.timeout_ms` (250). Results are
  sorted deterministically by score then path/title.
- Items use `action: "display"` with `value` = absolute path. Paths longer than
  `limits.max_value_bytes` are skipped.

#### Shell commands

Search `> command` returns one `confirm` item (`action: "confirm"`) whose title
shows the command and whose subtitle notes confirmation and timeout. Nothing
runs yet. After user confirmation, desktop sends:

```json
{"id":4,"op":"run","value":"act_..."}
{"id":4,"items":[{"title":"Command output","subtitle":"Shell","action":"display","value":"hello"}],"error":null}
```

Execution details:

- Runs `<shell.program> -c <command>` (default `/bin/sh -c`) with stdin closed,
  stdout and stderr captured, and no additional interpolation.
- Child is placed in its own process group. On timeout or after shell exit the
  whole process group is killed so descendants cannot linger or hold pipes
  open. Non-interactive commands only; no PTY.
- `shell.timeout_ms` default 5000; timeout returns
  `"Shell command timed out after N ms"`.
- `shell.max_output_bytes` default 65536; stdout and stderr are combined
  (`out\nerr`), trailing newlines trimmed, and overflow is cut on a UTF-8
  boundary with `… [output truncated]`.
- Non-zero exit/signal returns an error containing the status and a bounded
  excerpt of stderr/stdout. Exit 0 output is a single `display` item.
- `shell.enabled: false` rejects `>` searches with a readable error.
- Commands/arguments are never stored in history or logged.

#### MCP tools

Configured local stdio MCP servers are discovered at engine startup using
newline-delimited JSON-RPC 2.0:

1. spawn command with configured args/env (stderr is suppressed; server is put
   in its own process group),
2. `initialize` with protocol version `2025-03-26`,
3. notification `notifications/initialized`,
4. paginated `tools/list` (up to 16 pages).

Each server has a bounded timeout (`mcp.timeout_ms` default 1500, or per-server
`timeout_ms`); a missing, hung, crashed or invalid server produces a stderr
diagnostic and is skipped while other servers and offline features keep
working. If a server exposes no tools it is shut down. Discovery failures never
kill the engine.

Search syntax: `@<identifier> <json-object>` where `<identifier>` is either a
unique tool name (`echo`) or qualified `server.tool` (`mock.echo`). Omitted
arguments mean `{}`. Non-object or invalid JSON arguments return a readable
error. Ambiguous bare tool names require `server.tool`. Config loads at
startup; restart the engine after changing MCP config.

A valid `@` search returns a `confirm` item showing the qualified tool, its
description and a bounded arguments preview. Nothing is invoked until desktop
sends `run` with the token. Then the engine sends `tools/call` with
`{"name": ..., "arguments": {...}}`, bounded by the server timeout and
`mcp.max_output_bytes` (default 65536, truncation marker like shell output).

- Text content items are joined with newlines; image/audio/resource/link items
  become readable placeholders; if no text exists `structuredContent` is
  compact JSON.
- `isError: true` and JSON-RPC errors become protocol errors with a readable
  message; empty items.
- A timed-out/hung server is killed (process group). The next invocation
  restarts and re-handshakes the server if needed. A server that dies between
  calls is restarted before the next confirmed invocation; requests known not
  to have been delivered may be retried once, while unanswered writes are not
  retried to avoid duplicate side effects.
- Only MCP `tools` are supported (no prompts, resources, sampling, roots, or
  Content-Length framing; MCP stdio uses newline-delimited JSON).

## Configuration

Resolution order and locations:

- Config file: `$KEYRIVEN_ENGINE_CONFIG` if non-empty, else
  `$XDG_CONFIG_HOME/keyriven/engine/config.json` (absolute XDG path only), else
  `$HOME/.config/keyriven/engine/config.json`. Missing file means defaults;
  malformed/unreadable file logs a bounded diagnostic to stderr and falls back
  to defaults.
- Data directory: `$KEYRIVEN_ENGINE_DATA_DIR` if non-empty, else
  `$XDG_DATA_HOME/keyriven/engine` (absolute XDG path only), else
  `$HOME/.local/share/keyriven/engine`, else a temp directory when `HOME` is
  absent. History lives at `<data-dir>/history.json`.
- Config is read-only and loaded once at startup. Partial JSON objects are
  merged with defaults field-by-field. The root must be a JSON object.
- All numeric/time/size values are clamped to safe ranges (for example line
  limit 256..4MiB, query/value limit 64B..1MiB, pending actions 1..1024, TTL
  50ms..1h, shell timeout 20ms..120s, MCP timeout 20ms..60s, output 64B..4MiB).
  Invalid negative/zero values are clamped rather than causing unbounded work.

Complete example (all shown values are defaults unless noted):

```json
{
  "search": {
    "roots": ["~/Desktop", "~/Documents", "~/Downloads"],
    "max_results": 12,
    "max_files": 4000,
    "max_depth": 5,
    "timeout_ms": 250,
    "include_hidden": false,
    "exclude": [".git", "node_modules", "target", ".cache", ".venv", "venv", "__pycache__"]
  },
  "history": {
    "enabled": true,
    "max_entries": 200
  },
  "shell": {
    "enabled": true,
    "program": "/bin/sh",
    "timeout_ms": 5000,
    "max_output_bytes": 65536,
    "max_command_bytes": 8192
  },
  "mcp": {
    "timeout_ms": 1500,
    "max_output_bytes": 65536,
    "servers": [
      {
        "name": "mock",
        "command": "python3",
        "args": ["/opt/keyriven/mock_mcp.py"],
        "env": {},
        "timeout_ms": 1000,
        "enabled": true
      }
    ]
  },
  "limits": {
    "max_line_bytes": 262144,
    "max_query_bytes": 32768,
    "max_value_bytes": 32768,
    "max_title_bytes": 160,
    "max_subtitle_bytes": 280,
    "max_error_bytes": 1024,
    "pending_actions": 64,
    "pending_ttl_ms": 300000
  }
}
```

Notes:

- `search.roots` accept absolute paths and `~` / `~/...` only.
- MCP server `name` must be unique and non-empty; duplicate/empty names, empty
  commands and disabled (`enabled: false`) servers are skipped appropriately.
- MCP `env` entries are added to the inherited environment for that child
  process only; env values are never logged or stored.
- `history.max_entries: 0` or `history.enabled: false` disables history
  reads/writes.
- `limits.max_output_bytes` for shell is `shell.max_output_bytes`; for MCP it is
  `mcp.max_output_bytes`.

## Storage and privacy

Only `<data-dir>/history.json` is persisted. History is written atomically
(temp file + rename) best-effort; write failures produce a bounded stderr
diagnostic and never fail a request.

Because desktop never reports `copy`/`display` selections back to the engine,
history ranks files by recording the **top result returned for a plain search**.
To guarantee no sensitive input is recorded, the file stores only:

```json
{
  "version": 1,
  "entries": [
    {"key": "<32 hex chars: 128-bit FNV-1a of path>", "uses": 2, "last_used": 1760000000}
  ]
}
```

- No raw queries, file paths, shell commands, MCP arguments, action tokens,
  tool results, env values or config values are written to history or logs.
- Matching history entries add a bounded frecency boost (up to 50) to fuzzy
  scores. Entries are capped at `history.max_entries` (oldest/lowest usage
  evicted). Corrupt/incompatible history is ignored with a stderr diagnostic and
  rebuilt.
- Diagnostics avoid request content; only generic categories, server names
  from config, statuses and bounded error kinds are emitted.

## Tests

- `src/` unit tests cover protocol parsing/serialization, config
  defaults/merging/clamping/tilde expansion, calculator, fuzzy scoring, history
  hashing/eviction/persistence/corruption recovery, file search ranking/depth,
  shell execution/truncation/timeout/process-group cleanup, MCP result parsing
  and missing-server isolation, bounded line reading and UTF-8-safe truncation.
- `tests/protocol.rs` spawns the real binary and exercises the exact contract
  fixture, invalid JSON/IDs/shapes with recovery, framing limits, invalid UTF-8,
  blank lines, final line without newline, malformed config fallback, missing
  config, flushing and clean EOF.
- `tests/features.rs` covers calculator boundaries/AI rejection, file search
  fuzzy ranking/bounds/history privacy/restart persistence, shell confirmation
  (no execution before `run`), single-use tokens, capacity/expiry, timeouts,
  output bounds, non-zero exits, disabled shell, schema diagnostics and secret
  non-persistence.
- `tests/mcp.rs` uses `tests/fixtures/mock_mcp.py` (standard-library Python
  newline JSON-RPC server) to cover pagination, confirmation, qualified/unique
  tool resolution, argument validation, tool errors, large output truncation,
  server timeouts, crash/restart recovery, ambiguous names and missing/hung
  server isolation at startup.
- `shell` timeout tests use real `/bin/sh`; the MCP fixture requires `python3`
  on PATH (present in the target Ubuntu GNOME environment).

## Limitations

- Unix/Linux only process-group handling (`setpgid`/`kill`); the binary is
  targeted at Ubuntu GNOME.
- File search is a bounded scan per query, not an index, and does not read file
  contents or follow symlinks.
- History records returned file paths (hashed), not user selections, because
  copy/display actions have no feedback envelope.
- Shell commands are non-interactive (stdin is `/dev/null`, no PTY); background
  descendants are terminated with the process group.
- MCP support is tools-only over newline-delimited stdio. Server configuration
  is loaded once at startup. Startup discovery is sequential, so many broken
  servers can delay startup by the sum of their per-server timeouts (each
  bounded).
- No AI, no network, no dynamic code evaluation, no file-content search.
