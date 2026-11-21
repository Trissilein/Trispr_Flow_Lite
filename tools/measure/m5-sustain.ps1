# M5 sustain run: the always-open microphone with a ring buffer (T5 decision). Usage (repo root):
#   pwsh tools/measure/m5-sustain.ps1 [-Device RODE] [-Secs 120]
# One process per variant (clean memory numbers), 6 variants x Secs. No window, no input needed.
# Only values of the own process are measured, so other apps may run; the note records which ones did.
param([string]$Device = 'RODE', [int]$Secs = 120)
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Set-Location $root
$env:CARGO_TARGET_DIR = Join-Path $root 'spikes\m5\target'
Push-Location tools\measure\m5-mic; cargo build --release --offline; Pop-Location
$exe = Join-Path $env:CARGO_TARGET_DIR 'release\m5-mic.exe'
$others = (Get-Process -ErrorAction SilentlyContinue | Where-Object { 'Wow','WowVoiceProxy','Battle.net','trispr-flow','whisper-server','ollama','llama-server' -contains $_.ProcessName } | Select-Object -ExpandProperty ProcessName -Unique) -join ','
$note = "others running: $(if ($others) { $others } else { 'none' })"
$stamp = Get-Date -Format 'yyyyMMdd-HHmm'
foreach ($v in 'none','empty','ring_native_2s','ring_native_5s','ring_16k_2s','ring_16k_5s') {
    Write-Host "=== $v ($Secs s)"
    & $exe --device $Device --sustain $v --secs $Secs --out "spikes\m5\sustain\$($env:COMPUTERNAME)-$stamp" --note $note
}
