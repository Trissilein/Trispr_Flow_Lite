# Rework brief (Trispr Flow Lite 0.3)

Read `.agents/BUILD-BRIEF.md` first: its working rules, proof rules, report format and every finding still apply. This file adds what the owner decided after his first real test of 0.2.0 (2026-11-23). Where the two differ, this file wins.

## What the owner said

He uses the tool and likes it: dictation works, Vulkan feels as fast as CUDA. His criticism is the interface:

- No endless scroll. The settings window is too long.
- Settings are settings. Anything you work with gets its own window, reached from the tray icon. History is the first one.
- He misses three things from the old app (`D:\GIT\Trispr_Flow`, read-only reference): the history panel with refined text against original and a word diff, the flow line from transcript over refinement to output with bypass states, and seeing which technology runs.
- As few options as possible. The tool must be usable without configuring it. Offer a choice only where people really differ.
- Finished programs lie in `out\` at the repo root, never deep in build folders.

## Decisions

- Settings window: navigation on the left, one section visible at a time, no page-long scroll. No auto-expanding sections.
- History: own window. Per entry: refined text, original, word diff with added and removed chips, status (raw only, refined, no change, failed, bypassed with reason), time, duration. Search, copy, delete, clear all, export with a range. Old app as model: `src/history.ts`, `src/refinement-inspector.ts` (`buildRefinementWordDiff`).
- Tray menu: Settings, History, module items, Quit.
- Overlay follows the mouse cursor to the monitor it is on, live, also during a dictation. One anchor stored relative to the monitor (percent of its work area), so the overlay sits at the same spot on every monitor. No option for this.
- Overlay styles: `card` (today's pill and live card), `dot` and `bar`. `dot` and `bar` are the old app's HAL and KITT: no capsule, no background, only the meter in a transparent window, 50 % opaque, and shrunk to a minimum of 10 to 20 px while inactive. They follow the level while recording. Refinement shows as a pulse without text. Optional grey line of live transcript under the meter. Options: style and accent colour only. No sliders for smoothing, speed or opacity.
- "Live transcript" is one switch. The overlay picks its layout from it.
- Folders are chosen with the Windows folder dialog. A path typed by hand is confirmed with a button inside the field or with Enter, and the button shows that it was saved.
- Header strip in the windows: state, level, average transcription time, average refinement time, VRAM, RAM, each with a tick box. Nothing is polled while no window is open; per-dictation numbers come from events.
- Flow line: record, Whisper, rules, refinement, output, with bypass and raw or refined. The slim form, not the old 455-line graph.
- Technology is visible in an "Engine" section: whisper.cpp version, backend, model, llama.cpp build, refinement model, running or not.
- Refinement presets: more than two, plus an import of presets from the old app. A preset is either "clean" (guard rules on) or "rewrite" (guard rules off, labelled as such), because a summary preset would fail every guard.
- Hotkey capture reads the key by keyboard layout, not by physical position (German keyboard: Y was shown and registered as Z).
- Line budget: raised to 15,000 Rust lines for now. A review and reduction pass follows the rework.
- The microphone "SteelSeries Sonar" is fine. It has a noise gate and delivers silence until someone speaks. Silence from it in an agent run is not an error.

## Waves

- R1 (parallel): core additions; overlay styles and cursor following; settings window restructure with the small fixes.
- R2 (parallel): history window; header strip, flow line and engine section; refinement presets and import.
- R3: integration, review, reduction.

## Rules for this rework

- One agent owns `src-tauri/src/core/**`, `app.rs`, `modules/mod.rs`, `Cargo.toml`, `tauri.conf.json`, capabilities, `package.json`, `src/core/**`, `src/modules/index.ts` and the docs. Everyone else stays in their own folders and reports wishes.
- The owner may run the app from `out\trispr-flow-lite-dev.exe` while you work. The app is single instance: your test start would land in his instance. Check for a running `trispr-flow-lite` first; if one runs that you did not start, do not start another, do not end it, prove with tests and say so.
- Never overwrite `out\trispr-flow-lite-dev.exe` or `src-tauri/target/release/`. Build with your own `CARGO_TARGET_DIR` and delete it when you are done (each costs about 4 GB).
- No visible console windows (owner, 2026-11-25: they pop up and steal focus). Every process you start runs hidden: PowerShell `Start-Process -WindowStyle Hidden` or `-NoNewWindow`, Node `spawn(..., { windowsHide: true })`, never `start` or `cmd /c start`. App instances stay on DISPLAY2 and never take focus.
- Windows only on DISPLAY2, unfocused. He may be playing or working on DISPLAY1.
- A change the user can see gets a line in `CHANGELOG.md` under "Unreleased" (report the line; the core agent writes it).

## Next iteration (R4): the owner's feedback after using the R1 + R2 build, 2026-11-23

Not started. This is the plan; nothing below is built. Where it adds options, the owner asked for them himself after use, so they override "no sliders" from the decisions above.

Refinement
- Qwen stays the default: he finds it very good in daily use. Add a model picker. Check whether a newer Qwen variant fits better (research, no download without his click).
- The presets taken from the old app (Wording, Summary, Action items, Technical specs, LLM prompt) become custom presets: editable and deletable. Built in are only Minimal and Copy words.
- Bug: the kind selector (Clean / Rewrite) of a built-in preset looks like a dropdown but never changes. Either make it work (on custom presets) or show plain text for built-ins.

Navigation
- History gets its own entry at the bottom of the left navigation, visibly different from the sections: it opens an external window, it does not swap the content on the right.
- Hands-free mode moves under Microphone. It is not a section of its own.
- Live transcript: the two info rows ("Where you see it", "What it costs") are text without interaction. Turn them into a help tooltip or a question-mark hint.

Overlay
- Dot and bar feel laggy while animating. Rise and fall must be more aggressive (faster expansion, faster fall-off).
- A transparency setting is missing. He wants it back.
- Moving: the old app showed a grid and snapped to the centre. Bring that back.
- Live text under the bar: the space is too small (four or five German words). The width of the text area must be adjustable; also colour and font size of the live text. These options appear only when live transcript is on.
- The colour of the refinement pulse cannot be set. He looked for it.

Added by the owner the same evening:
- Overlay dot and bar run at one or two frames per second in real use ("fürchterlich"). The card runs fine. Top priority; hardware acceleration if needed.
- One opacity slider for all three overlay styles (card, dot, bar).
- Microphone boost (input gain) under Microphone, as the old app had it.
- With the dot style the live text line jumps up and down because it hangs on the dot's lower edge. The text must not move with the level.
- Refinement: a way to add a new preset is missing. Presets stay a list; hovering a row shows its actions, delete included.
- Expanders everywhere, not only in Refinement. Vocabulary is cluttered: only the daily things visible, the rest in closed sections.

Engine
- More choice here: dropdowns for speech model and refinement model, each entry with the download link behind it. A minimal model manager in the spirit of the old app's, not its 25,000 lines.
- This needs a higher line budget. Plan: raise it for the feature, then win it back in the reduction pass.

Appearance
- Theme: dark, light, follow Windows.

UI review (2026-11-23, real app, three design skills): `.agents/UI-REVIEW.md` holds the 30 findings with measurements and the design system that is now binding (spacing 4/8/12/16/24/32, type 12/14/16/20, colour tokens in `base.css`, one `.btn`, one `.tag`, one card, hints one line). Decided by the owner: header variant A, one line of 40 px (state, level only while recording, flow of the last dictation, "Avg … · …" on the right), no Customize menu; VRAM and RAM move into the Engine section with a refresh.

R4 waves and file ownership:
- R4a (parallel): frontend agent owns all of `src/**` (design system, header A, navigation, hints, theme, preset list); core agent owns the core and shrinks it; modules agent owns `src-tauri/src/modules/{refinement,history,vocab,updater,vad,live_transcript}/**` and shrinks them. Nobody touches the overlay in R4a.
- R4b (parallel): overlay (feel, opacity, snap grid, live text options, pulse colour); model picker and minimal model manager.
- Reduction target for R4a: Rust at most 13,500 lines and TypeScript at most 3,600 before any R4b feature lands. Behaviour and tests stay; a deleted test needs a reason in the report.

Order proposed by the orchestrator: (1) reduction pass first, because Rust is at 14,866 of 15,000 and TypeScript at 3,957 of 4,000; (2) the small ones: navigation changes, preset handling, kind selector, live transcript hints; (3) overlay feel and its options; (4) theme; (5) model picker and minimal model manager, with the Qwen research before it.

## Findings (append after each wave)

Wave R1 (2026-11-23):

- Read "New in core" in `docs/ARCHITECTURE.md`. For history and the flow line, the one event that matters is `dictation_done` (raw, cleaned, text, `stages[{module, outcome, reason, ms, model}]`, `transcribe_ms`, `refine_ms`, `outcome` pasted | cancelled | dropped | failed, `stats`). It arrives before `state_changed(idle)`. `id` is null for cancelled and too-short takes.
- Stage outcomes are `changed`, `unchanged`, `rejected`, `failed`, `timeout`, `skipped`. A module returns `Err(modules::rejected(reason))` or `Err(modules::skipped(reason))` from `transform_text`.
- A module gets its own window with `Module::window()`; the page is `src/modules/<name>/window.html`, Vite picks it up, the tray gets the entry. Module windows may not use the folder dialog (capability `dialog.json` is for `settings` only); the core agent adds a window there on request.
- `systemStats()` only on demand and only while a window is visible. The first call of a process run takes about 0.5 s; never block the header on it.
- `engineInfo()` reports whisper.cpp version "unknown": the packs carry no version. The updater should supply it through `Module::info()` from its state.
- `FrontendModule` has `order` and `section`; `placement` is gone.
- Hotkeys: the frontend stores the character of the key by layout. Allowed symbol keys are - , . =. The OEM keys (umlauts, #, <, ^) differ per layout and are refused. `NumpadEqual` is blocked (library bug).
- `navigator.keyboard.getLayoutMap()` is not yet verified inside the real WebView2 window. Whoever first runs the real app checks it.
- Overlay: `style` card | dot | bar, `anchor` in percent of the work area, follow check every 250 ms only while visible, cursor through `core::platform::cursor_position()` (13 times cheaper than Tauri's call). Dot and bar use the old app's sizes, level curve and smoothing; flat, no gradient, no glow.
- UI tests are Node tests named `*.test.mjs` next to the code; `npm run check` runs them through `test:ui`.
- The shared tree did not compile for a while because one agent's work in progress was uncommitted. Prove in a `git worktree` on HEAD when that happens, and keep your own work in progress short.
- `python3` in the Bash tool hangs (Store stub). Use Node for scripts.
- No agent could open a real window in R1: the owner's instance was running. Everything visual was checked in a browser against a mocked Tauri. The first real-window run is still owed.

Wave R4a and overlay fix (2026-11-23):

- Windows "Animation effects" is off on the owner's PC. Chromium then reports `prefers-reduced-motion` and `base.css` switches off every CSS transition and animation. Anything that shows data and must move (meter, pulse) is driven by `requestAnimationFrame`, only while it moves. Check your work with reduced motion on.
- Isolated test instance (really separate, `--quit` included): build with `TAURI_CONFIG={"identifier":"com.trispr.flow.lite.<yourtag>"}` and your own `CARGO_TARGET_DIR`; run with `TFL_DATA_DIR`, `WEBVIEW2_USER_DATA_FOLDER`, a CDP port of your own, other hotkeys in its settings.json, window on DISPLAY2. End it by PID after checking the process name. Scripts to copy: scratchpad `r4-overlay\` (`start.ps1`, `drive.mjs`, `cap.ps1`).
- Never `inject state_changed recording` in a test: the app then registers a global Esc hotkey and steals Esc from the owner's game. Emit `overlay:view` from the page instead.
- Level events come 40 times a second while recording; the level is the loudest buffer since the last read.
- Core helpers to use instead of own copies: `Lock::locked()`, `core::spawn`, `core::unix_ms`, `core::child::{free_port, spawn_logged, log_tail}`, `SettingsStore::edit_module`, `paths::old_app_settings`, `engine::post_inference`, `platform::gpu_adapters`.
- Frontend: one `.btn`, `.tag`, card and `fold()` from `src/ui/dom.ts`; theme through `data-theme` (`src/ui/theme.ts`, `applyLook`); hints at most 70 characters, longer text behind `helpMark`. Refinement presets: only Minimal and Copy words are built in, `module_call refinement create`.
- Budget after R4a (script corrected, it undercounted before): Rust 15,383 (limit 15,000), TypeScript 3,382, CSS 609. A worktree has no `spikes/`: self-tests need `TFL_ENGINE_DIR=D:\GIT\Trispr_Flow_Lite\spikes\rt195\vulkan`.
- Write scripts and JSON with the Write tool: the Bash tool halves backslashes in heredocs and `node -e`.

## Iteration R5: the owner's feedback on the 0.3.0 build, 2026-11-23

Confirmed by him: the overlay now stays above every window; the meter is smooth.

Rule for every fold with a switch in its title (Hands-free, Live transcript, Updates): the fold always shows its options. Switch off: the options are visible but disabled and greyed. Switch on: active. Never an empty fold.

R5-UI (owner: all of `src/**` except `src/modules/overlay/{main.ts,overlay.css,index.html,meter.*}`):
1. Hands-free: apply the fold rule (today the fold is empty while off).
2. Overlay section: the live text options (width, size, colour) move into the Live transcript fold, under the fold rule. Pulse colour stays with the colours ("Colours": accent and pulse). No fold named "Colours and live text".
3. Refinement, "Runtime and model files": show what is in use right now (runtime build, model file name, where it comes from: default, picked in Engine, own path). One sentence each on what the runtime and the model are.
4. Engine: no fact twice. The picker rows carry the file name of the model in use; the separate "Speech model" and "Refinement model" fact rows go. Paths live in one place each: speech engine folder and model under Engine, Advanced; refinement runtime and model under Refinement. The other place shows the value read-only with a link to where it is changed. Each path field gets one sentence on what it is for.
5. Updates: explain it. What a component is, what "Your own folder" and "Not needed" mean, what "Check now" does. One row per component in one layout (name, state, action); the stray "1" and the stacked buttons in his screenshot are bugs.
6. Footer strip in the settings and history windows: video memory, app memory, and "Free memory" (the old app's purge: stops the speech engine and the refinement runtime so the graphics memory is free; they start again with the next dictation). Read on window focus, after each dictation and after the button; no timer. The Memory row in Engine goes. Contract with the core agent: Tauri command `free_memory()` returning the same shape as `system_stats`.
7. Flow line: a refinement that ran and changed nothing is not "Raw". Show "Unchanged". "Raw" only when refinement did not run or was rejected, with the reason as today.

R5-OVERLAY (owner: `src-tauri/src/modules/overlay/**`, `src/modules/overlay/{main.ts,overlay.css,index.html,meter.*}`):
8. Moving the opacity slider must not open move mode. Show the overlay at that opacity as it looks while recording (no dashed frame, no "Drag to move", no Done), and hide the preview about a second after the last change.
9. Move mode: Done is the call to action. Accent button, always fully opaque whatever the opacity setting, same for the frame text.

R5-CORE (owner: `src-tauri/src/core/**`, `app.rs`, `modules/mod.rs`, `modules/refinement/**`, docs, CHANGELOG):
10. Find out why his dictations end "Raw" and "Refinement skipped" (screenshots: flow shows Refinement dimmed and Raw; later "Refinement skipped"). Cause unknown. Candidates: cold model, deadline, guard, the "repeated misses skip the stage" rule, the model switch to turbo q8. Evidence first.
11. He saw the refinement "correct" an English word inside a German sentence. Check prompt and guard for mixed-language text; propose the smallest fix and measure it on the stored model answers.
12. `free_memory()` as in item 6.

## Iteration R6 (2026-11-23, the owner after using the R5 exe)

Budgets: Rust 15,897 of 16,000 (net growth per agent at most +50; delete to make room), TypeScript 3,679 of 4,000, CSS 628 of 800. The owner's own instance may run from `out\`: never kill it, test only in an isolated instance (recipe above), windows on DISPLAY2 only, no model or GPU runs.

R6-OVERLAY (owns `src-tauri/src/modules/overlay/**`, `src/modules/overlay/**`):
1. The owner reports that snapping while dragging does not happen, at least for the card. The +-2 % snap from R4 exists in code; find out by running it why he does not see it (never reached during a real mouse drag? only applied on Done? threshold too small to feel?). The orchestrator's guess is a hypothesis; disproving it at the object fulfils the task. Wanted: while dragging, dot, bar and card visibly snap to the horizontal centre of the monitor (and whatever other snap lines exist), and it is felt.
2. While moving, nobody can see where the centre of the overlay is (dot, bar and card alike). Show it in move mode: a centre mark on the overlay itself, and a visible cue when it sits on a snap line. Keep it small; no new setting.

R6-UI (owns `src/modules/updater/**`, `src/settings/**`, `src/ui/**`, `src/core/base.css`):
3. Model picker (speech and refinement): the dropdown rows cram name, note, size, state, Use, Download, Source into one text line, and delete is still missing or hidden. Rebuild it as a tidy table or list: fixed columns (name + note, size, state, one primary action, secondary actions), aligned across rows. Actions per state: not downloaded -> Download; installed -> Use, Delete; in use -> no Use, no Delete. If the backend has no delete command, say so in the report instead of adding one silently (Rust for it belongs to the updater module, at most +50 lines, confirm before deleting, never delete the model in use or a file outside the components folder).
4. Footer looks like body text; numbers are hard to read. Make it read as an instrument strip: small muted labels, values in tabular monospace with stronger contrast, clear separation between Video memory, this app's share and App memory. No timer, same refresh rules as now.
5. "History" in the navigation gets lost. Make it stand out as the one entry that opens a window; try an accent (the owner suggested yellow). Deliver two or three variants as screenshots so he can choose; build the one you recommend.

## Close of 0.4.0 (2026-11-23)

Durable lessons for future agents:

- The owner's Windows has "show window contents while dragging" off. Never rely on the native move loop for visible feedback: the overlay runs its own drag.
- CSS transitions are off on his machine (reduced motion / animation effects off). Anything that must visibly move uses `requestAnimationFrame` or the Web Animations API, never a CSS transition.
- Each window has its own capability. A new app command goes into `COMMANDS` in `src-tauri/build.rs` and into the capability file of every window that calls it (`src-tauri/capabilities/<window>.json`), otherwise every window is refused ("not allowed by ACL"). `src-tauri/permissions/autogenerated/` is written by the build; commit it.
- whisper-server runs under a random request path (`--request-path`, new per start). Old fixed URLs answer 404; use `Engine::ensure_running`'s base URL, never build the URL by hand.
- Clipboard tests must not run in parallel (one clipboard per desktop): run them with `-- --ignored clipboard` and one thread, and restore the user's clipboard.
- When the shared tree is red because of someone else's half-finished work, prove your change in a `git worktree` on HEAD, then remove it. Agent worktrees can sit on a stale base: cherry-pick and retest, never merge.
- Several agents on shared files: stage hunk by hunk (`git add -p`), never a whole shared file, never `-A`.
- The Codex workspace was out of credits on 2026-11-23, so the reviews of that day (security, core, overlay, updater) ran on Opus agents. Code review stays a second pair of eyes, whichever model it is.
- A guard or UI claim counts only after it ran on the real model or in the real window; a browser mock and stored answers are evidence, not proof. `TECH-CHECK.md`, "0.4.0 close" is the template for the headless part.

## Finding FIRSTRUN (2026-11-27)

- Claude Desktop is an MSIX app: every process an agent starts runs in its package context, and `%LOCALAPPDATA%` is virtualized. Reads of `%LOCALAPPDATA%\TrisprFlowLite` show `%LOCALAPPDATA%\Packages\Claude_pzs8sxrjxfjjc\LocalCache\Local\TrisprFlowLite` wherever a file exists there (copies written by earlier agent runs: `settings.json` of 2026-11-23, an `app.log` ending 2026-11-25), and writes land there, never in the owner's folder. "No log line today" was this, not a bug. Read the owner's real files through `\localhost\C$\Users\trist\AppData\Local\TrisprFlowLite\...`. An isolated instance with `LOCALAPPDATA` (or `TFL_DATA_DIR`) pointed into the scratchpad is not affected.
- A release-like isolated build: `CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true` plus the installer's feature list keeps the release code paths (no `dev-paths`) but lets `TFL_WINDOW_POS` and `TFL_OVERLAY_TEST` work; give it `LOCALAPPDATA=<scratch>` so `data_dir()` takes the release path. Never click Download on an empty data dir: the speech model (1.6 GB) is public and downloads.
- Closing the isolated settings window without taking focus: post `WM_CLOSE` to it (scratchpad `firstrun\closewin.ps1`). `open_settings_at` on an open window calls `set_focus` (wanted for a real click), so close it before testing an overlay click.
