# M5 runner. Usage (repo root):  pwsh tools/measure/m5-run.ps1   [-Device 'RODE','']  [-Force]
# Builds m5-mic if needed (offline, cpal is in the cargo cache), refuses to run while a
# game or the old app is open, runs once per device, writes spikes/m5/m5-<pc>-<time>-<n>.csv.
param(
    [string[]]$Device = @('', 'RODE'),   # '' = default input device
    [int]$Cold = 10,
    [switch]$Force
)
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Set-Location $root
$blockers = 'Wow', 'WowVoiceProxy', 'Battle.net', 'trispr-flow'
$running = Get-Process -ErrorAction SilentlyContinue | Where-Object { $blockers -contains $_.ProcessName } | Select-Object -ExpandProperty ProcessName -Unique
if ($running -and -not $Force) {
    Write-Host "STOP. Close first: $($running -join ', ')  (timings would be invalid; -Force overrides, then the note says so)" -ForegroundColor Red
    exit 1
}
$note = if ($running) { "FORCED while running: $($running -join ', ') - INVALID TIMING" } else { 'clean: no game, no old app' }
$env:CARGO_TARGET_DIR = Join-Path $root 'spikes\m5\target'
$exe = Join-Path $env:CARGO_TARGET_DIR 'release\m5-mic.exe'
if (-not (Test-Path $exe)) {
    Push-Location tools\measure\m5-mic
    cargo build --release --offline
    if ($LASTEXITCODE -ne 0) { cargo build --release }   # online fallback (needs crates.io)
    Pop-Location
}
& $exe --list
$stamp = Get-Date -Format 'yyyyMMdd-HHmm'
$n = 0
foreach ($d in $Device) {
    $n++
    $out = "spikes\m5\m5-$($env:COMPUTERNAME)-$stamp-$n.csv"
    $args2 = @('--cold', $Cold, '--out', $out, '--note', $note)
    if ($d) { $args2 += @('--device', $d) }
    Write-Host "`n=== run $n, device filter '$d' ===" -ForegroundColor Cyan
    & $exe @args2
    if ($LASTEXITCODE -ne 0) { Write-Host "run $n failed (device not found?)" -ForegroundColor Yellow }
}
Write-Host "`nDone. Raw files: spikes\m5\m5-$($env:COMPUTERNAME)-$stamp-*.csv"
