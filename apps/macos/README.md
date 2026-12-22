# Keyriven for macOS (native Swift/AppKit)

**Keyriven — Everything within reach.**

Native macOS presentation/OS integration plus the shared Rust core
(`crates/engine`, library `keyriven_core`) linked statically. Search, ranking,
calculator and frecency live in Rust; this package owns AppKit UI, Spotlight
file search, app discovery/icons, hotkeys, single-instance, focus and launch.

## Build and smoke (on macOS)

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
./scripts/macos-build.sh
./scripts/macos-smoke.sh
./scripts/macos-dmg-smoke.sh
```

Outputs:

- `dist/ports/macos/Keyriven-0.1.0-macos-universal-unsigned.zip`
- `dist/ports/macos/Keyriven-0.1.0-macos-universal-unsigned.zip.sha256`
- `dist/ports/macos/Keyriven-0.1.0-macos-universal-unsigned.dmg`
- `dist/ports/macos/Keyriven-0.1.0-macos-universal-unsigned.dmg.sha256`

The DMG is a read-only compressed HFS+ image created with `hdiutil`
containing `Keyriven.app` and an `Applications -> /Applications` symlink for
drag-install. `macos-dmg-smoke.sh` verifies the checksum sidecar, mounts the
DMG read-only with `hdiutil`, confirms writes are rejected and the
Applications symlink/layout is present, checks the universal arm64 + x86_64
binary, ad-hoc `codesign --verify --deep --strict` integrity and statically
linked Rust core, proves the mounted app matches the checksum-verified zip
app, runs the packaged `--smoke` checks from the mounted bundle and detaches.

To repackage an existing released zip without rebuilding:

```sh
./scripts/macos-dmg.sh --zip Keyriven-0.1.0-macos-universal-unsigned.zip \
  --expected-sha256 <released-sha256> --version 0.1.0
./scripts/macos-dmg-smoke.sh --dmg dist/ports/macos/Keyriven-0.1.0-macos-universal-unsigned.dmg \
  --zip Keyriven-0.1.0-macos-universal-unsigned.zip \
  --zip-sha256 <released-sha256> --version 0.1.0
```

Requires macOS 12+, Xcode command line tools (Swift 5.9+) and Rust stable.
CI builds the universal arm64 + x86_64 zip and DMG on GitHub's `macos-15`
arm64 runner (`macos-14` was retired on 2026-11-02); the scripts use only
Xcode/SwiftPM, Rust, and standard `/usr/bin` macOS tools, so the same build
also works on an Intel host (e.g. `macos-15-intel`) or local Mac. The bundle
is ad-hoc signed for local execution only; it is not Developer ID signed or
notarized. Gatekeeper warnings are expected for the unsigned DMG/zip; no
security settings are bypassed or disabled by the scripts or CI. See
[docs/ports.md](../../docs/ports.md) for hotkey policy, Spotlight
cancellation, architecture, hardware test runbook, limitations and
validation status.

## Package layout

- `Sources/CKeyrivenCore` — module map + `keyriven_core.h` C ABI mirror.
- `Sources/KeyrivenBridge` — thin Swift wrapper (`KeyrivenCore`) over the C ABI.
- `Sources/KeyrivenMonitorKit` — Foundation-only monitor config/snapshot/alert
  bridge, system-SSH transport, polling engine/backoff, bounded history and
  formatting (tested on Linux and macOS).
- `Sources/Keyriven` — `KeyrivenApp` library: AppKit palette, catalog cache,
  Spotlight, hotkeys (Control+Space default, Option+Space fallback; Cmd+Space
  never automatic), accessible Settings (`⌘,` / menu bar / status menu) with
  native shortcut recorder, persistence/reset/conflict preservation, AI
  Provider settings (base URL/model in UserDefaults, key in macOS Keychain or
  environment), explicit `?` BYOK AI with async cancellable URLSession requests
  and stale-result protection, empty launcher Monitor command pinned second
  with Applications fallback, single-instance lock, status item, optional
  Monitor menu-bar dashboard (`--monitor` / `monitor` command), `--smoke`.
- `Sources/KeyrivenMain` — thin executable `main.swift`.
- `Tests/KeyrivenBridgeTests` — XCTest integration tests against the real
  Rust core, including the app-prefixed Monitor command result/usage identity
  and offline AI `?` routing/prepare/parse shaping.
- `Tests/KeyrivenAppTests` — hosted macOS tests for real AppKit palette
  typing/search/cancel/backspace/close, explicit AI submission/async
  cancellation/stale-result protection/mocked URLProtocol requests and
  errors, keychain-mocked AI settings save/remove/validation, Monitor
  keyboard/mouse activation callbacks, empty-launcher pinning, ordinary app
  launch, async file results, `NSMetadataQuery` lifecycle/cancellation, hotkey
  occupancy/conflicts/key-repeat gating, Settings
  recorder/persistence/reset/display updates, and single-instance lock/ready
  handshake.
- `Tests/KeyrivenMonitorKitTests` — monitor fixtures, mocked SSH failure cases,
  polling/alert tests against the real Rust core.

See [docs/monitor.md](../../docs/monitor.md) for Monitor setup, sample config
and limitations.

`--smoke --smoke-report <path>` runs headless packaged checks (bundle id, core
FFI, calculator/hints/ranking/file routing, offline AI `?` routing and
prepare/parse shaping, Monitor result/empty-query second row, real
`/Applications` discovery, cache round-trip, Control+Space default with
Option+Space fallback/no-Cmd+Space automatic candidate, Spotlight candidate
filtering, and single-instance lock/ready handshake) and exits 0 only when
every check passes.

## BYOK AI and privacy

`? question` shows an "Ask AI" row while typing; nothing is sent until you
press Enter or click it. Configure an OpenAI-compatible endpoint/model and key
in Settings (`⌘,`, app menu, or status menu) — the key is stored in macOS
Keychain (never displayed back) and endpoint/model in UserDefaults — or use
`KEYRIVEN_AI_API_KEY`/`OPENAI_API_KEY` and optional
`KEYRIVEN_AI_BASE_URL`/`KEYRIVEN_AI_MODEL` environment overrides. OpenCode Go
Chat Completions models are supported at
`https://opencode.ai/inference/go/openai/v1` with documented `Keyriven` User-Agent
and per-session `x-opencode-session` headers sent only to that official
endpoint; see [OpenCode Go](../../docs/opencode-go.md) for supported models,
Responses-only limitations and safe failure diagnostics. Requests are
async, cancellable, bounded (30 s / 256 KiB), refuse redirects so the Bearer
key is only sent to the configured endpoint, and late results/errors are
dropped after query changes or hiding. Keyriven keeps no query/answer history
and never logs secrets, question text or provider bodies; local search stays
offline.
