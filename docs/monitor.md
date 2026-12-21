# Keyriven Monitor (optional remote host dashboard)

**Keyriven — Everything within reach.**

Keyriven Monitor is an optional, **off-by-default** feature that shows a
menu-bar dashboard of the Linux machines you already own (LAN or Tailscale).
It ships no server, daemon, account system or telemetry: the Mac app runs your
existing system `ssh` client against the SSH aliases/addresses you already use,
runs a read-only JSON helper on each Linux host, and renders CPU, memory, swap,
temperature, disk, battery, network, uptime and top processes with bounded
local history graphs and opt-in alerts.

Nothing is polled or connected until you enable it in your own config file.

## What it shows

- **CPU**: usage %, load averages, core count, optional CPU temperature
  (`x86_pkg_temp`, common hwmon sensors, thermal-zone fallback).
- **Memory / swap**: used and available bytes/percent.
- **Disk**: root filesystem usage (`statvfs("/")`).
- **Battery**: charge %, charging/full status, health %, energy Wh, cycle
  count (when the host exposes a battery in `/sys/class/power_supply`).
- **Network**: receive/transmit rates and totals over non-loopback interfaces.
- **Uptime / host identity**: hostname, kernel, distro, uptime and top
  processes by CPU/RSS.
- Missing sensors are omitted/null and listed in `missing`; the UI shows
  “Unavailable” or “Not present” instead of failing or inventing zeros.

## Requirements

- **Mac**: macOS 12+ with the Keyriven app (Swift/AppKit dashboard, menu-bar
  item, `Keyriven --monitor` / `Keyriven monitor` launcher command and the
  built-in “Keyriven Monitor” palette command).
- **Monitored hosts**: Linux with OpenSSH and **key-based non-interactive SSH
  auth** already working from your Mac (`ssh-agent`, `IdentityFile`, hardware
  key or `ProxyJump` via your `~/.ssh/config`). Keyriven never asks for or
  stores passwords or passphrases.
- **Helper on each host**: the read-only `keyriven-monitor` binary is bundled
  in the Keyriven Linux `.deb` / AppImage (`/usr/bin/keyriven-monitor`) and can
  also be built from this repository:

  ```sh
  cargo build --release --manifest-path crates/engine/Cargo.toml --bin keyriven-monitor
  scp crates/engine/target/release/keyriven-monitor my-host:
  ssh my-host 'install -m 755 ~/keyriven-monitor ~/.local/bin/keyriven-monitor'
  ```

  The binary needs no root, daemon or config. It prints one JSON snapshot and
  exits. By default the Mac runs `keyriven-monitor` from the remote `PATH`; if
  it is not on `PATH`, set `remoteCommand` to an absolute path such as
  `/usr/bin/keyriven-monitor` or `/home/you/.local/bin/keyriven-monitor` (`~`
  is not expanded; use the full path).

> Remote hosts are yours: do not point Keyriven Monitor at machines you are not
> authorised to monitor.

## SSH setup (normal verification, no passwords)

Keyriven uses `/usr/bin/ssh` with a fixed argv and **no local shell**:

```text
/usr/bin/ssh -T -o BatchMode=yes -o ConnectTimeout=<2-30> -o NumberOfPasswordPrompts=0 -- <sshAlias> <remoteCommand>
```

- **Normal host verification is kept**: no `StrictHostKeyChecking=no`, no
  alternate `UserKnownHostsFile`. With `BatchMode=yes`, unknown or changed host
  keys fail closed instead of prompting. Connect once interactively (and
  verify the fingerprint out of band) or add the host key to `known_hosts` in
  your usual way before enabling monitoring.
- **No password handling**: stdin is `/dev/null`, `BatchMode=yes` disables
  password/passphrase prompts, and there is no password, key-passphrase or
  credential input anywhere in Keyriven. Use `ssh-agent`, an unencrypted
  dedicated key, or your OS keychain-backed SSH setup.
- **Aliases and addresses**: `sshAlias` can be an existing `~/.ssh/config`
  `Host` alias, `user@host`, an IPv6/LAN address, or a Tailscale MagicDNS name.
  Whitespace, shell metacharacters and leading `-` are rejected. `remoteCommand`
  is restricted to a bare executable name/path (letters, digits, `.`, `_`, `/`,
  `-`, no `..` segments, no arguments), so configuration cannot inject shell
  syntax. Host keys, `ProxyJump`, `IdentityFile`, Tailscale routing and
  `ssh_config` behaviour stay under your normal OpenSSH configuration.

Quick check on the Mac (uses your normal SSH config and key agent):

```sh
ssh -o BatchMode=yes workstation /usr/bin/keyriven-monitor | head -c 200
```

## Configuration

Place a JSON file at:

```text
~/Library/Application Support/Keyriven/monitor.json
```

or set `KEYRIVEN_MONITOR_CONFIG=/path/to/monitor.json` in the environment of the
Keyriven app (for example when launching from a terminal).

Start from [monitor-config.example.json](monitor-config.example.json):

```json
{
  "enabled": false,
  "pollIntervalSeconds": 10,
  "sshTimeoutSeconds": 8,
  "historyPoints": 60,
  "topProcessCount": 5,
  "hosts": [
    {
      "id": "workstation",
      "name": "Workstation",
      "sshAlias": "workstation",
      "remoteCommand": "keyriven-monitor"
    }
  ],
  "alerts": {
    "overheating": { "enabled": false, "temperatureC": 85 },
    "memory": { "enabled": false, "usedPercent": 90 },
    "disconnect": { "enabled": false }
  }
}
```

Replace the placeholder host entries with your own SSH aliases/addresses. Do
not commit real hostnames, addresses or keys to the repository.

### Fields and bounds

All fields are optional and fall back to safe defaults; `enabled` defaults to
`false`, `hosts` to `[]` and every alert to disabled. Values are clamped by the
shared Rust core:

| Field | Default | Allowed range | Notes |
| --- | --- | --- | --- |
| `enabled` | `false` | boolean | Master switch. Off means no SSH is ever spawned. |
| `pollIntervalSeconds` | `10` | `5`–`300` | Normal polling interval. Failures back off exponentially (`base`, `2x`, `4x`, … capped at 120 s, never faster than the base interval) and reset on success. |
| `sshTimeoutSeconds` | `8` | `2`–`30` | `ConnectTimeout` and the local watchdog that terminates a hung `ssh` process. |
| `historyPoints` | `60` | `10`–`240` | Per-host bounded in-memory history for the graphs. |
| `topProcessCount` | `5` | `1`–`10` | Number of top processes shown. |
| `hosts` | `[]` | max 16 | Each host: `id` (1–64 chars `[A-Za-z0-9._-]`, unique), `name` (optional, defaults to alias), `sshAlias` (required), `remoteCommand` (default `keyriven-monitor`). |
| `alerts.overheating` | disabled, 85 °C | 30–110 °C | Opt-in. Triggers at `temperatureC`, clears with 3 °C hysteresis. |
| `alerts.memory` | disabled, 90 % | 50–100 % | Opt-in. Triggers at `usedPercent`, clears with 2 percentage-point hysteresis. |
| `alerts.disconnect` | disabled | boolean | Opt-in. Raises when a poll fails and clears on the next success. |

Invalid configuration (bad JSON, duplicate host ids, shell characters in an
alias/command, more than 16 hosts) shows a configuration error in the
dashboard and **keeps monitoring off** until fixed — no connection is attempted.

Reload after editing: open the dashboard (or the menu-bar menu) and press
**⌘R** / **Refresh**, or click **Reload Configuration** in the empty/error
state. Matching hosts keep their in-memory snapshot/history across a reload.

## Using the dashboard

When enabled, a gauge icon appears in the macOS menu bar (it switches to a
warning triangle if an opt-in alert is active). Left-click toggles the
dashboard; right-click shows host statuses, **Refresh Now** (⌘R) and **Quit**.

- **Launcher command**: on an empty launcher **Keyriven Monitor** is pinned
  exactly once as the second actionable row (a fallback **Applications** folder
  row is first if the app catalog is still loading), and typing `key` or
  `monitor` matches it through normal ranking. Press Enter or click the row to
  open the dashboard; the search field footer shows **Open monitor**.
- **CLI / launcher shortcut**: `Keyriven --monitor` or `Keyriven monitor`
  launches straight into the dashboard; if Keyriven is already running it
  brings the dashboard forward.

Dashboard layout:

- **Sidebar**: configured hosts with connectivity dot, CPU/RAM summary and
  alert indicator; alert count/online summary at the top.
- **Header**: host name, status pill (Online / Offline / Checking), last
  update (or offline error tooltip), Refresh.
- **Active alert banners** for the selected host.
- **Metric cards**: CPU, Memory, Swap, Temperature, Disk, Battery, Network,
  Uptime. Missing sensors show “Unavailable” / “Not present”.
- **History graphs**: CPU %, Memory %, Temperature °C and Network RX/TX rates,
  drawn from the bounded local history (gaps, never fake zeros, for missing
  samples).
- **Top processes**: name, PID, CPU%, memory% and RSS.

### Keyboard and accessibility

- <kbd>↑</kbd>/<kbd>↓</kbd> or <kbd>Ctrl</kbd>+<kbd>N</kbd>/<kbd>Ctrl</kbd>+<kbd>P</kbd>:
  select previous/next host.
- <kbd>1</kbd>–<kbd>9</kbd>: jump to host.
- <kbd>⌘R</kbd>: reload config and refresh immediately.
- <kbd>Esc</kbd> or <kbd>⌘W</kbd>: close the dashboard (monitoring continues
  in the menu bar while enabled).
- Host rows are accessible buttons; cards, graphs, banners and process rows
  expose combined VoiceOver labels/values; switching hosts and new alerts post
  `announcementRequested`. The UI follows the palette's light/dark colors,
  fonts and translucent card style.

### Alerts (opt-in)

All alert types are disabled by default. Enable only the ones you want in
`alerts`. When an enabled alert becomes active:

- A banner appears in the dashboard for that host and the host row shows a
  warning icon.
- The menu-bar icon switches to a warning/critical triangle and its tooltip
  counts active alerts.
- VoiceOver announces the alert, and the bundled app asks for notification
  permission the first time an opt-in alert actually fires (never at startup).
- A failed poll clears temperature/memory alerts (no fresh sensor data) and,
  if `disconnect.enabled`, raises the disconnect alert instead; recovery clears
  it. There is no alert state persisted across app restarts.

## Privacy and security

- **No telemetry, no new server**: the Mac talks directly to your hosts over the
  system SSH client. Nothing is uploaded, and no Keyriven server is involved.
- **Local-only data**: metrics, history and alerts live in memory on the Mac;
  Keyriven Monitor writes no metrics/history files. Only the user-owned config
  file is read.
- **Read-only helper**: `keyriven-monitor` reads `/proc`, `/sys`,
  `/etc/os-release` and root `statvfs`; it never writes files, opens sockets,
  executes commands or needs root. Output is bounded (256 KiB snapshot limit).
- **No shell interpolation**: SSH is spawned directly as `/usr/bin/ssh` with an
  argv array; host aliases and remote commands are validated in both Rust and
  Swift; remote commands accept no arguments. There is no local shell.
- **Timeouts and bounds**: `ConnectTimeout` + local watchdog kill hung `ssh`
  processes; stdout/stderr reads are capped; backoff prevents tight retry loops;
  polling is per-host asynchronous and never overlaps for the same host;
  history length, host count, process count, strings and numeric ranges are
  bounded; stale results after stop/reload/disable are ignored.

## Testing and CI

- **Rust core and helper** (`crates/engine/tests/monitor.rs` + fixtures in
  `crates/engine/tests/fixtures/monitor/`): fixture `/proc`/`/sys`/`/etc` tree,
  missing-sensor and malformed-file cases, hwmon/charge-battery/thermal
  fallbacks, config defaults/clamping/rejection, snapshot validation and
  sanitization, opt-in alert thresholds/hysteresis/disconnect transitions,
  C ABI envelopes, and the `keyriven-monitor` CLI (including real Linux host
  collection). No test opens a network connection.
- **Swift `KeyrivenMonitorKit`** (`apps/macos/Tests/KeyrivenMonitorKitTests/`):
  JSON fixtures (full + missing sensors), Rust FFI config/snapshot/alert
  checks, SSH argv/host-verification assertions, validation against shell/option
  injection, **mocked SSH executable tests** (success with captured argv,
  non-zero exit with bounded stderr, empty/oversized output, launch failure,
  timeout with kill, cancellation), engine scheduling/backoff/no-overlap/
  stale-result/config-reload tests, history bounds and formatting. Runs on
  Linux and macOS via `swift test`.
- **CI**: `.github/workflows/monitor.yml` runs `scripts/monitor-check.sh` on
  Ubuntu (formatting, strict Clippy, all Rust tests, helper JSON smoke against
  fixtures/empty/live root) and the native macOS job (`scripts/macos-build.sh`
  builds the universal core/app, runs all Swift tests including the mocked SSH
  tests, packages, then `scripts/macos-smoke.sh` verifies the bundle and runs
  `--smoke`, which now includes monitor config/snapshot/alert/SSH-command
  checks). Existing packaging tests also verify `keyriven-monitor` is installed
  in the `.deb` and AppImage.

Local helper commands:

```sh
./scripts/monitor-check.sh
cargo test --manifest-path crates/engine/Cargo.toml --locked
cargo run --manifest-path crates/engine/Cargo.toml --bin keyriven-monitor -- --pretty --interval-ms 100
# Swift tests on Linux against the built shared library:
cargo build --manifest-path crates/engine/Cargo.toml --lib --locked
swift test --package-path apps/macos -Xlinker -L"$PWD/crates/engine/target/debug"
```

## Limitations

- The dashboard is macOS-only (AppKit). The Linux package ships the
  `keyriven-monitor` helper; there is no Linux/Windows dashboard UI in this
  change.
- Monitoring is Linux-only on the remote side (`/proc`, `/sys`, `statvfs`).
  Non-Linux hosts return a valid snapshot with missing sensors, not an error.
- The helper must already exist on each remote host (bundled in the Keyriven
  Linux package or copied manually); there is no auto-upload/install. `~` is
  not expanded in `remoteCommand`; use an absolute path.
- SSH auth must be non-interactive (key/agent or available SSH key). Encrypted
  keys requiring an interactive passphrase prompt fail under `BatchMode=yes`
  unless unlocked in `ssh-agent`; passwords are never supported. Host keys must
  already be trusted in `known_hosts`; first-time trust is intentionally not
  bypassed.
- Each poll spawns one short-lived local `ssh` process per host (no daemon on
  the Mac or Linux host). Intervals below 5 s are clamped to avoid hammering
  hosts.
- History and alert state are in memory only and reset when the app quits.
  Graphs show only samples collected while the app is running (up to
  `historyPoints`).
- CPU/network/process rates come from a short sampling window inside the helper
  (default 250 ms) plus the previous poll for graph history; top-process CPU is
  a share of total machine capacity and is sampled from `/proc/<pid>/stat`.
  Page size is assumed 4096 bytes on supported 64-bit Linux targets.
- Disk monitoring covers the root filesystem only; network totals aggregate all
  non-loopback interfaces; battery/thermal sensors depend on kernel drivers
  and sysfs layout (missing sensors degrade gracefully). GPU, fan, per-mount,
  per-interface, container and SMART data are not collected.
- Host key verification, Tailscale routing and authentication are exactly
  OpenSSH's behaviour and your SSH config; Keyriven does not manage keys,
  `known_hosts`, Tailscale or firewall rules.
- macOS user notifications require permission and a bundled app; while
  permission is not granted, alerts are still shown in the dashboard, menu-bar
  icon and VoiceOver announcements.
- Interactive AppKit/VoiceOver/notification behaviour and actual remote SSH
  sessions require testing on real macOS hardware with your own hosts; CI
  covers compilation, core logic, mocked SSH scripts/fixtures and headless
  `--smoke` checks only.
