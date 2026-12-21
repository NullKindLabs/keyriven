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

- `src/Keyriven.Core` (`net8.0`) — P/Invoke resolver + `KeyrivenCoreBridge`
  and JSON DTOs.
- `src/Keyriven.App` (`net8.0-windows`, WPF + WinForms tray) — palette,
  discovery, icons, file index, hotkey, tray, `--smoke`.
- `tests/Keyriven.Core.Tests` — xUnit integration tests against the real
  shared core library (`KEYRIVEN_CORE_LIBRARY` or beside test binaries).

`Keyriven.exe --smoke --smoke-report <path>` runs headless packaged checks
(core FFI, calculator/hints/ranking/file routing, real Start Menu discovery,
cache round-trips) without opening a window and exits 0 only when all pass.
