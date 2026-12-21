# Reproducible Windows port build on a native Windows x64 host.
#
# 1. builds the shared Rust core DLL (x86_64-pc-windows-msvc) and runs the
#    portable Rust core/FFI tests;
# 2. runs the .NET bridge integration tests against the real DLL;
# 3. publishes a self-contained single-file WPF Keyriven.exe (win-x64);
# 4. packages Keyriven.exe + keyriven_core.dll + README.txt into
#    dist/ports/windows/Keyriven-<version>-windows-x64-unsigned.zip with SHA256.
#
# Requires: Rust stable (x86_64-pc-windows-msvc), .NET SDK 8.0.428 (global.json).
param(
    [string]$Version = $(if ($env:VERSION) { $env:VERSION } else { "0.1.0" }),
    [string]$Configuration = "Release"
)

$ErrorActionPreference = "Stop"
$Version = $Version.TrimStart("v")
if ($Version -notmatch '^[0-9][0-9A-Za-z.+~-]*$') {
    throw "VERSION must start with a digit and contain only [0-9A-Za-z.+~-] (got '$Version')"
}
if ([System.Environment]::OSVersion.Platform -ne [System.PlatformID]::Win32NT) {
    throw "Windows build must run on Windows"
}

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$CoreDir = Join-Path $Root "crates/engine"
$WinDir = Join-Path $Root "apps/windows"
$DistDir = if ($env:DIST_DIR) { $env:DIST_DIR } else { Join-Path $Root "dist/ports/windows" }
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = "1" }
$RustTarget = "x86_64-pc-windows-msvc"

New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

Write-Host "== Shared core header sync =="
$coreHeader = Get-Content -Raw (Join-Path $CoreDir "include/keyriven_core.h")
$swiftHeader = Get-Content -Raw (Join-Path $WinDir "../macos/Sources/CKeyrivenCore/include/keyriven_core.h")
if ($coreHeader -cne $swiftHeader) {
    throw "keyriven_core.h copies differ between crates/engine and apps/macos"
}

Write-Host "== Building shared Rust core DLL ($RustTarget) =="
cargo build --manifest-path (Join-Path $CoreDir "Cargo.toml") --lib --release --locked `
    --target $RustTarget -j $env:CARGO_BUILD_JOBS
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
$CoreDll = Join-Path $CoreDir "target/$RustTarget/release/keyriven_core.dll"
if (-not (Test-Path $CoreDll)) { throw "missing built core DLL: $CoreDll" }

Write-Host "== Running portable Rust core and C ABI tests =="
cargo test --manifest-path (Join-Path $CoreDir "Cargo.toml") --lib ports --locked `
    -j $env:CARGO_BUILD_JOBS
if ($LASTEXITCODE -ne 0) { throw "cargo test --lib ports failed" }

Write-Host "== Running .NET bridge integration tests against keyriven_core.dll =="
$env:KEYRIVEN_CORE_LIBRARY = $CoreDll
dotnet test (Join-Path $WinDir "tests/Keyriven.Core.Tests/Keyriven.Core.Tests.csproj") `
    -c $Configuration --nologo
if ($LASTEXITCODE -ne 0) { throw "dotnet test failed" }

Write-Host "== Publishing self-contained WPF Keyriven.exe (win-x64) =="
$PublishDir = Join-Path $DistDir "publish"
if (Test-Path $PublishDir) { Remove-Item -Recurse -Force $PublishDir }
dotnet publish (Join-Path $WinDir "src/Keyriven.App/Keyriven.App.csproj") `
    -c $Configuration -r win-x64 --self-contained true --nologo `
    -p:PublishSingleFile=true `
    -p:IncludeNativeLibrariesForSelfExtract=true `
    -p:EnableCompressionInSingleFile=true `
    -p:DebugType=None -p:DebugSymbols=false `
    -p:Version=$Version `
    -o $PublishDir
if ($LASTEXITCODE -ne 0) { throw "dotnet publish failed" }
$Exe = Join-Path $PublishDir "Keyriven.exe"
if (-not (Test-Path $Exe)) { throw "missing published executable: $Exe" }

Write-Host "== Staging unsigned zip =="
$StageDir = Join-Path $DistDir "stage"
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null
Copy-Item $Exe (Join-Path $StageDir "Keyriven.exe")
Copy-Item $CoreDll (Join-Path $StageDir "keyriven_core.dll")
Copy-Item (Join-Path $Root "LICENSE") (Join-Path $StageDir "LICENSE.txt")
$Readme = @"
Keyriven $Version for Windows (x64) - unsigned local build

Contents:
  Keyriven.exe       Self-contained WPF launcher (no .NET install required)
  keyriven_core.dll  Shared Rust core; keep it beside Keyriven.exe
  LICENSE.txt        MIT license

This build is NOT code-signed. Windows SmartScreen may warn on first launch;
choose "More info" -> "Run anyway" only if you trust the source.

Run Keyriven.exe. It stays resident in the notification area. The footer shows
the active global shortcut (Ctrl+Space when available, otherwise a fallback).
Right-click the tray icon to open, open Settings, or exit; Ctrl+Q also exits
while open.

Optional BYOK AI: type ? question and press Enter to ask your own
OpenAI-compatible provider. Configure endpoint/model and a securely stored key
via tray Settings... or Ctrl+, (or set KEYRIVEN_AI_API_KEY). Local search stays
offline; no key or query is logged or written to plaintext settings.
"@
[System.IO.File]::WriteAllText((Join-Path $StageDir "README.txt"), $Readme + "`n", (New-Object System.Text.UTF8Encoding($false)))

$ZipName = "Keyriven-$Version-windows-x64-unsigned.zip"
$ZipPath = Join-Path $DistDir $ZipName
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $ZipPath -CompressionLevel Optimal
$Hash = (Get-FileHash -Algorithm SHA256 -Path $ZipPath).Hash.ToLowerInvariant()
[System.IO.File]::WriteAllText("$ZipPath.sha256", "$Hash  $ZipName`n", (New-Object System.Text.UTF8Encoding($false)))
Remove-Item -Recurse -Force $StageDir

Write-Host "Built: $ZipPath"
Write-Host "$Hash  $ZipName"
Write-Host "Run ./scripts/windows-smoke.ps1 -ZipPath `"$ZipPath`" to smoke test the extracted zip."
