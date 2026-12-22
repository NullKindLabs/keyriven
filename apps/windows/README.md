# Keyriven for Windows (native C#/WPF)

**Keyriven — Everything within reach.**

Native WPF presentation/Win32 integration plus the shared Rust core
(`crates/engine`, library `keyriven_core`, output `keyriven_core.dll`).
Search, ranking, calculator, frecency and hints live in Rust; this package
owns the WPF palette, Start Menu discovery, shell icons, cached file index,
hotkey registration, single-instance, tray, positioning and file/URL open.

## Build and smoke (on Windows x64)

```powershell
./scripts/windows-build.ps1
./scripts/windows-smoke.ps1
```

Outputs:

- `dist/ports/windows/Keyriven-0.1.0-windows-x64-unsigned.zip` containing
  `Keyriven.exe`, `keyriven_core.dll`, `README.txt`
- `dist/ports/windows/Keyriven-0.1.0-windows-x64-unsigned.zip.sha256`

Requires Windows 10/11 x64, Rust stable (`x86_64-pc-windows-msvc`) and the
.NET SDK selected by `global.json` (8.0.428). `Keyriven.exe` is published
self-contained/single-file; keep `keyriven_core.dll` beside it. The zip is
unsigned (no Authenticode certificate). See [docs/ports.md](../../docs/ports.md)
for architecture, hotkey policy, file-index bounds, hardware runbook and
limitations.

## Projects

- `src/Keyriven.Core` (`net8.0`) — P/Invoke resolver,
  `KeyrivenCoreBridge`/JSON DTOs, portable AI FFI wrapper, async `AiClient`
  (no redirects, bounded, cancellable), non-secret `AiSettingsStore`,
  `AiCredentialStore` (Windows Credential Manager), config resolver
  (environment/secure-store precedence) and stale-result tracker.
- `src/Keyriven.App` (`net8.0-windows`, WPF + WinForms tray) — palette,
  discovery, icons, file index, hotkey, tray, accessible AI settings window
  (tray → Settings… or Ctrl+,), explicit `?` BYOK AI submission/pending/
  answer/error rows, `--smoke`.
- `tests/Keyriven.Core.Tests` — xUnit integration tests against the real
  shared core library (`KEYRIVEN_CORE_LIBRARY` or beside test binaries),
  including mocked HTTP AI transport, cancellation/timeout/redirect/bounds,
  config env precedence, fake secure store and stale-result tests (no live
  keys or network).

`Keyriven.exe --smoke --smoke-report <path>` runs headless packaged checks
(core FFI, calculator/hints/ranking/file routing, AI `?` routing and
prepare/parse shaping, real Start Menu discovery, cache round-trips) without
opening a window and exits 0 only when all pass.

## BYOK AI and privacy

`? question` shows an "Ask AI" row while typing; nothing is sent until you
press Enter or click it. Configure an OpenAI-compatible endpoint/model and key
in Settings (tray menu → Settings… or Ctrl+, while open) — the key is stored
in Windows Credential Manager (`Keyriven.AI.ApiKey`) and never displayed
again, endpoint/model in `%LOCALAPPDATA%\Keyriven\settings.json` — or use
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
