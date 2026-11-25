# M7 runner. Usage (repo root, in a normal terminal on the desktop):  pwsh tools/measure/m7-run.ps1  [-HookFirst] [-Rounds 3] [-Force]
# Needs YOU: typing, one click into Notepad per round. Overwrites the clipboard with "m7 test paste".
param(
    [int]$Rounds = 3,
    [switch]$HookFirst,
    [switch]$Force
)
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Set-Location $root
$blockers = 'Wow', 'WowVoiceProxy', 'Battle.net', 'trispr-flow'
$running = Get-Process -ErrorAction SilentlyContinue | Where-Object { $blockers -contains $_.ProcessName } | Select-Object -ExpandProperty ProcessName -Unique
if ($running -and -not $Force) {
    Write-Host "STOP. Close first: $($running -join ', ')  (the old app runs the same hooks; a game skews timings; -Force overrides)" -ForegroundColor Red
    exit 1
}
$note = if ($running) { "FORCED while running: $($running -join ', ') - INVALID TIMING" } else { 'clean: no game, no old app' }
$env:CARGO_TARGET_DIR = Join-Path $root 'spikes\m7\target'
$exe = Join-Path $env:CARGO_TARGET_DIR 'release\m7-hooks.exe'
if (-not (Test-Path $exe)) {
    Push-Location tools\measure\m7-hooks
    cargo build --release --offline
    Pop-Location
}
$stamp = Get-Date -Format 'yyyyMMdd-HHmm'
$a = @('--rounds', $Rounds, '--out-prefix', "spikes\m7\m7-$($env:COMPUTERNAME)-$stamp", '--note', $note)
if ($HookFirst) { $a += '--hook-first' }
& $exe @a
