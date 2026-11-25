# Measure brief (Trispr Flow Lite, home PC)

Shared rules for every measurement agent. The single task message only adds goal, file ownership and proof.

## Context

- Repo `D:\GIT\Trispr_Flow_Lite`. Planning phase, no app code yet. Old app `D:\GIT\Trispr_Flow` is a read-only reference.
- Read first: `docs/STATUS.md`, `docs/TECH-CHECK.md` (the T item and the "Still to measure" row of your task), `tools/measure/README.md`.
- Machine: Windows 11, RTX 5070 Ti 16 GB. Engine packs: `spikes/rt195/{vulkan,cuda}` (whisper.cpp 1.9.5). Model: `D:\GIT\whisper.cpp\models\ggml-large-v3-turbo.bin`. `spikes/` is gitignored.
- Docs are English, short sentences, same style as the existing sections.

## Rules

- The user plays World of Warcraft during the session. Never touch `Wow`, `WowVoiceProxy`, `Battle.net` or any process you did not start. Stop your own servers at the end.
- Timings taken while a game runs are invalid. Text and memory results are fine. Say in the doc which condition applied.
- Windows while the user plays (the owner, 2026-11-21, corrected the same day): windows are allowed, but never on the monitor the game is on and never taking focus. Find the game's monitor first (read-only), place every window on another monitor by explicit position, create it unfocused, hide consoles. Prove with the foreground window before and after that the game kept focus. One monitor only, or focus moved: stop and report.
- Tool processes here have no interactive desktop: no simulated keys, clicks, paste or window focus. If a step needs that, prepare it for the user and say so.
- AppData and HKCU are virtualized for tool processes. Do not place scripts or results under AppData.
- Blockers that stop a run: old `trispr-flow`, a foreign `whisper-server`, `ollama`, `llama-server`. Report BLOCKED, kill nothing.
- No downloads unless the task message allows a named one. No installs.
- Only write the files your task owns. Other uncommitted changes in the tree belong to other agents: do not edit, do not commit. No commit, no push. Use git through the Bash tool.
- The task may be refuted. Source of truth is what you ran, not comments or docs. A named gap beats a smooth number.
- Compare raw values, not formatted output.

## Proof

"Done" needs the command and its raw result, the artifact path, and `git status -sb` at the end.

## Report format

    ## Task <ID> — DONE | BLOCKED
    Geänderte Dateien: <Pfad (+N/-M)> …
    Übernommen statt neu gebaut: <was konkret>
    Beweis: <Befehl> → <Ergebnis>; Artefakt: <Pfad>
    Beurteilung: <2-4 Sätze gegen die Referenz>
    Entscheidungen: <max 5, je 1 Satz mit Begründung>
    Offen/Risiko: <max 3 oder "keine">
    Nicht getan (bewusst): <Abgrenzungen>

## Findings so far (2026-11-21)

- M1: CUDA and Vulkan equally fast. M1Q: identical text on 4 clips.
- `bench/fixtures` of the old app holds only three short synthetic clips without reference text. `whisper.cpp/samples/jfk.wav` is the only real speech clip.
- German Windows: `Get-Counter '\Process(*)\...'` fails (localized counter names). Use `Win32_PerfFormattedData_PerfProc_Process` instead. Number output: force InvariantCulture, the locale writes decimal commas into CSV.
- Monitors (home PC): DISPLAY1 primary 3440x1440 at (0,0), the game runs there. DISPLAY2 2560x1440 at (3440,0): put windows there, e.g. x=3540 y=100. Check again before each run.
- Private working set: WMI `WorkingSetPrivate` returns 0 for WebView2 children. Working method: `QueryWorkingSet`, count pages without the shared bit (`spikes/m6/sample3.ps1`).
- M6: "Private Bytes" from .NET is commit, not private working set. The office figure of 90.9 MB used "private working set"; its script is not in the repo.
- Script default model path under `%LOCALAPPDATA%\Trispr Flow\models` is empty here; set `MODEL` explicitly.
