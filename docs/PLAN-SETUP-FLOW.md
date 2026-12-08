# Setup flow: analysis and plan

Date: 2026-12-08. Baseline: `build/mvp-1` at `600612d` (0.7.30). Status: proposal, not started.

Source: an install test on the office notebook (Windows 11, existing models from the old Trispr Flow in `%LOCALAPPDATA%\Trispr Flow\models`). The app was installed, found the models, and still could not transcribe a single take.

## Root cause

The speech engine download fails for everyone except the repo owner.

- `components/manifest.json:95` points at `github.com/Trissilein/Trispr_Flow_Lite/releases/download/engine-whisper-vulkan-v1.9.5/whisper-vulkan-win64.zip`.
- The release and the asset exist, but the repository is private. GitHub answers anonymous requests with 404 (checked 2026-12-08).
- The manifest has one URL per file and no fallback. Nothing checks that the URL resolves for an anonymous client. `docs/RELEASING.md` lists "repo public" as step 1, but nothing enforces it.
- TECH-CHECK.md planned updates from a public releases-only repository. The manifest points at the private source repository instead.

Everything else in the test follows from this: the models were found and verified (size and sha256), but without `whisper-server.exe` every take ends in "Speech engine not installed".

## Findings by test point

| # | Observation | Cause | Where |
|---|---|---|---|
| 1 | Installer finds models but only says "Choose Browse to use it" | Found folder goes into a note label only; the field keeps the default | `installer-hooks.nsh:65-99, 75, 80-81` |
| 2 | "Setup needed" card is easy to overlook | Plain card, small text, generic button; no tray or overlay signal | `src/modules/updater/settings.ts:307-350`, `app.rs:392-407` |
| 3 | 404, "Try again later", no fallback, no hint | Private repo; 401/403/404 all mapped to "Try again later"; single URL | `fetch.rs:214-229`, `manifest.json:95` |
| 4 | Check and repair goes red although models are fine | One global `live.error`; repair also downloads every missing item | `updater/mod.rs:444-550, 531-538` |
| 5 | Choose folder opens Documents | `pickFolder` passes no `defaultPath` | `src/core/ipc.ts:67-68`, `updater/settings.ts:233` |
| 6 | Folder dialog shows no files | A Windows folder dialog never shows files | `src/core/ipc.ts:68` |
| 7 | Picking the folder changes nothing | Choose folder only probes (`look`, `apply=false`); "Use this folder" must be pressed; the engine stays missing anyway | `updater/settings.ts:233, 263`, `mod.rs:1375-1385` |
| 8 | Engine not ready after "everything installed" | Warm-up runs only on the first hotkey press and only logs on failure; no readiness event; the take is dropped | `pipeline.rs:632`, `engine.rs:416-423`, `events.rs:60`, `pipeline.rs:658` |

Further findings:

- The installer ignores the `--setup` exit code (`installer-hooks.nsh:155`). A failed setup ends on a normal finish page.
- `--find-models` blocks the installer page for up to 4 s with no "Searching" hint.
- The "In use" table says "development path" and "none" for a missing engine (`src/core/inuse.ts:9-14`, `Source::Dev` is the default in `paths.rs:71-77`).
- The probe finds the engine only as an exact manifest pack (6 files, sha256). It never looks for an existing `whisper-server.exe` elsewhere.

## Target

A user runs the installer, clicks Next a few times, and the first take works. No settings page, no folder choice, no download error, unless the PC is offline. If something does fail, the app says what to do in one sentence and offers the one button that fixes it.

## Plan

### Phase A: the engine is always available (blocker)

1. Ship the engine inside the installer. Add the verified zip contents as a bundle resource (`tauri.conf.json` `bundle.resources`). In `Layout` / `plan`, treat the resource folder as an installed source and verify it by the manifest sha256 before any network use. The download stays as the update path. About 15 MB more installer; whisper.cpp is MIT and the notices already cover it.
2. Make the download reachable anyway: publish engine assets in a public releases-only repository (as TECH-CHECK.md planned) or make this repo public. Update `manifest.json`.
3. Add a CI step to `release.yml` and `components.yml`: anonymous HEAD request on every manifest URL, fail on anything but 200.

Estimate: 1 day including a clean-VM test.

### Phase B: setup runs itself to a working state

1. `--setup` ends only when the engine is present, a model is selected and the engine warmed once. If a model was found, select it (`model_path`) without asking.
2. Installer: pass the found folder by default (see C1) and read the `--setup` exit code. On failure, show one line on the finish page ("Setup will finish when the app starts") instead of hiding it in the details list.
3. App start: run `check_paths` and `warm_async` once at start and after settings changes; publish an engine state event (`ready`, `missing`, `failed`) instead of the boolean `running`.
4. A take while the engine is missing: keep the audio as a pending take and transcribe it once the engine is ready, instead of dropping it.

Estimate: 1 to 1.5 days.

### Phase C: installer and settings communicate clearly

1. Installer models page: two radio buttons, "Use the models found in <folder>" (default when found) and "Download a fresh copy". Browse stays for a custom folder. Show "Searching for existing models..." while `--find-models` runs. Pattern exists on the reinstall page (`installer.nsi:313-335`).
2. Setup card: accent callout, large primary button ("Download speech engine, 15 MB"), a badge on the Setup tab, one short pulse on first show (off under `prefers-reduced-motion`; no permanent blinking, no timer at idle). Tray: a "setup needed" icon and tooltip. Hotkey press while the engine is missing: overlay message "Speech engine missing. Click to set up."
3. Errors per component, typed. Permanent (401, 403, 404): "Download not available. Get it here: <URL>, unzip into <folder>, then press Find existing files." Transient (5xx, 429, network): keep "Try again later". Repair shows a per-component list and stays green for components that are fine.
4. Folder choice: pass `defaultPath` (current `models_dir`). Add "Pick a model file" (file picker for `*.bin`, folder derived in TS; no backend change). Apply a probed folder at once when it holds valid files, without a second "Use this folder" click.
5. Wording: "development path" becomes "not installed", "none" becomes "-" in release builds.

Estimate: 1.5 days.

### Order and budget

A first, because without it nothing else can be tested on a clean PC. B and C can then run in parallel (B is Rust core and updater, C is NSIS and frontend; overlap only in `updater/mod.rs` error types, which B should define first).

Rust budget (19,420 lines) needs a raise for A1, B3, B4 and C3. Each change needs a CHANGELOG line and a version bump (0.8.0 fits the scope).

## Decisions needed (the owner)

1. Engine source: bundle in the installer (recommended), public releases repo, or both.
2. Pending take on missing engine (B4): keep and transcribe later, or drop with a clear message.
3. Pulse on the Setup card: one-time pulse (recommended) or permanent blinking until clicked.
