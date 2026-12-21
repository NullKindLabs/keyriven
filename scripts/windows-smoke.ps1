# Native Windows smoke test for the packaged artifact: verify the sha256
# sidecar, extract the zip into a temporary folder, run Keyriven.exe --smoke
# (which loads keyriven_core.dll and discovers real Start Menu shortcuts), check
# the report, and report Authenticode status (expected: NotSigned).
param(
    [string]$ZipPath = ""
)

$ErrorActionPreference = "Stop"
if ([System.Environment]::OSVersion.Platform -ne [System.PlatformID]::Win32NT) {
    throw "Windows smoke must run on Windows"
}
$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$DistDir = if ($env:DIST_DIR) { $env:DIST_DIR } else { Join-Path $Root "dist/ports/windows" }
if (-not $ZipPath) {
    $candidate = Get-ChildItem -Path $DistDir -Filter "Keyriven-*-windows-x64-unsigned.zip" -ErrorAction SilentlyContinue |
        Sort-Object Name | Select-Object -Last 1
    if ($null -ne $candidate) { $ZipPath = $candidate.FullName }
}
if (-not $ZipPath -or -not (Test-Path $ZipPath)) {
    throw "Windows zip not found (pass -ZipPath or run ./scripts/windows-build.ps1 first)"
}

Write-Host "== Verifying sha256 sidecar =="
$Sidecar = "$ZipPath.sha256"
if (Test-Path $Sidecar) {
    $expected = ((Get-Content -Raw $Sidecar).Trim() -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash -Algorithm SHA256 -Path $ZipPath).Hash.ToLowerInvariant()
    if ($expected -ne $actual) { throw "sha256 mismatch: expected $expected, got $actual" }
    Write-Host "sha256 ok: $actual"
} else {
    Write-Warning "no sha256 sidecar next to $ZipPath"
}

$Work = Join-Path ([System.IO.Path]::GetTempPath()) ("keyriven-win-smoke-" + [Guid]::NewGuid().ToString("N"))
try {
    New-Item -ItemType Directory -Force -Path $Work | Out-Null
    Expand-Archive -Path $ZipPath -DestinationPath $Work
    $Exe = Join-Path $Work "Keyriven.exe"
    $Dll = Join-Path $Work "keyriven_core.dll"
    if (-not (Test-Path $Exe)) { throw "Keyriven.exe missing from zip" }
    if (-not (Test-Path $Dll)) { throw "keyriven_core.dll missing from zip" }

    Write-Host "== Running packaged Keyriven.exe --smoke =="
    $ReportPath = Join-Path $Work "smoke-report.json"
    $process = Start-Process -FilePath $Exe `
        -ArgumentList @("--smoke", "--smoke-report", "`"$ReportPath`"") `
        -Wait -PassThru -WindowStyle Hidden
    if ($process.ExitCode -ne 0) {
        throw "Keyriven.exe --smoke exited with code $($process.ExitCode)"
    }
    if (-not (Test-Path $ReportPath)) { throw "smoke report was not written" }
    $report = Get-Content -Raw $ReportPath | ConvertFrom-Json
    foreach ($check in $report.checks) {
        Write-Host ("  [{0}] {1}: {2}" -f $(if ($check.ok) { "ok" } else { "FAIL" }), $check.name, $check.detail)
    }
    if (-not $report.ok) { throw "smoke report is not ok" }
    if ($report.appCount -le 0) { throw "smoke discovered no Start Menu shortcuts" }

    $signature = Get-AuthenticodeSignature -FilePath $Exe
    Write-Host "Authenticode status (unsigned artifact expected): $($signature.Status)"
    Write-Host "Windows packaged smoke passed: $ZipPath (apps discovered: $($report.appCount))"
}
finally {
    if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
}
