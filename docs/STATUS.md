# Status

This file is the handover between sessions and machines. Read it first. Update it and push before you stop.

Last update: 2026-12-23, office PC. Version 0.9.1 on `main`; last GitHub release 0.8.7.

## 0.9.1 (2026-12-23, on `main`)

- 0.8.9 to 0.8.10: the refinement deadline grows with the text; Whisper is asked for timestamps, so takes over 30 s keep their words.
- 0.9.0: module `chunking` (off by default, General, "Process long dictations while you speak"), refinement in blocks. How it works: `docs/ARCHITECTURE.md` "Chunking"; plan and measurements: `docs/PLAN-CHUNKING.md`.
- 0.9.1: refinement pauses two minutes after two missed deadlines; llama-server drafts from the input (2 to 3 times faster).

Proven with the real engines and synthetic speech (`--selftest <wav> --live`): a 68 s clip waits 2.8 s with chunking off, 0.4 s with it on. Not proven: real speech and microphone, a game running next to it.

Next: a settings file that cannot be read is overwritten with defaults (`core/settings.rs`); requests to the own servers follow `HTTP_PROXY`; about 500 lines of test and developer code in the shipped exe; hands-free lost the first words after digital silence in the self-test.

## 0.8.6 settings categories (2026-12-18, branch `feat/settings-categories`, PR to main, not merged)

Owner-approved restructure of the settings navigation (rows, labels and keys unchanged): headings Dictation / Text / System, Hands-free its own page, Vocabulary and Refinement under Text, model lists on Engine, About merged with Updates ("About and updates": check, packs, Last error, Memory fold from the old footer strip, Legal). Goto targets: tray "Check for updates" -> about (fold `module.updater`), overlay error -> about. TypeScript budget raised 14 lines to 4,254 (CLAUDE.md). Proof: see the PR. Not proven here unless the PR says so: a look at the real window.

## 0.8.3 (2026-12-08, on `build/mvp-1`, not released)

Refinement parts activate as soon as dictation is idle (no engine stop, no second click); pending-only setup card says "Finishing setup" with "Finish now"; `gb()` shows "<1 MB". Known flaky tests under load: `modules::tests::repeated_misses_skip_the_stage`, `core::guard::tests::only_the_last_five_stay...` (pass when rerun).

## 0.8.2 (2026-12-08, on `build/mvp-1`, not released)

Welcome steps numbered and checked off; Done with untouched steps asks once. Owner confirmed on 0.8.1: refinement is fast, whisper runs on the dedicated NVIDIA GPU (log `gpu: NVIDIA RTX PRO 2000 Blackwell`). Not proven: the 0.8.2 Welcome card in the real window.

## 0.8.1 (2026-12-08, on `build/mvp-1`, not released)

From the owner's 0.8.0 test: switching Refinement on now runs the whole setup (the switch names 2.7 GB); the window shows Setup when it becomes needed (not during Welcome); steady Setup card text while downloading; the In use table names engine, models and runtime, green when working; on dual-GPU PCs both engines get `GGML_VK_VISIBLE_DEVICES` set to the first dedicated device found in `whisper-server --help` (no setting yet; add one only if a PC with an AI accelerator needs it). Installer copies go to `TFL_DIST_DIR` (owner: OneDrive `00_Distribution\trispr-flow-lite`). Not proven: the app window and a real refinement run after these changes.

## Setup flow 0.8.0 (2026-12-08, on `build/mvp-1`, not released)

Install test on the office notebook (0.7.30): models from the old Trispr Flow were found, but the engine download returned 404 (private repository) and every take failed. Analysis and plan: `docs/PLAN-SETUP-FLOW.md`; brief: `.agents/SETUP-FLOW-BRIEF.md`. Built: the engine ships in the installer (`tools/fetch-engine.mjs`, `Source::Bundled`), readiness check at start and after settings change (`engine_status` event, `get_status.engine`), no recording without an engine (overlay message, tray "setup needed", header "Whisper missing"), installer models page with radio buttons and a searching message, the `--setup` exit code on the finish page, typed download errors with a manual-download sentence, one result per component in Setup and Repair, folder picker with start folder and a model-file picker. `release.yml` fetches the engine and fails while any manifest URL is not reachable without a token (a release gate: it fails until the repository or a public releases repository serves the engine).

Not proven: the installer and the app window were not run (no real dialog, tray or overlay seen); a clean-PC install. The owner decides whether the repository goes public or the engine moves to a public releases repository.

## Paste when no text field has focus (2026-11-28, on `build/mvp-1`, not released)

Built from `.agents/PASTE-FOCUS-BRIEF.md` (stage 1 and 2): the focus is asked through UI Automation before every paste (`core/focus.rs`); on a button, the desktop or a read-only page nothing is sent and the take ends `held`; hotkey "Paste last dictation" (Ctrl+Alt+V), tray item of the same name, setting "Paste when a text field gets focus" (`core/pending.rs`), overlay messages with a countdown. Details and test names: `docs/ARCHITECTURE.md`, "Paste when no text field has focus". Not proven: stage 2 against a text field of another program (the focus would have to move in the owner's session); the overlay messages were seen in an isolated instance with injected events. Budgets raised (Rust 18,368, TypeScript 4,111).

## Storage section, probe table, dev data folder (2026-11-27, branch `claude/reverent-goodall-504ec3`, not merged)

Built from `.agents/STORAGE-BRIEF.md`: settings section "Storage" gathers every folder (data, models with probe and Check and repair, export, backups, logs, settings export/import, own paths under Advanced; modules add blocks through `into.storage` with `dataset.slot`); the probe result is a table, one row per component; switching the models folder keeps installed components where they are ("Copy into this folder" optional); `npm run app` builds use `%LOCALAPPDATA%\TrisprFlowLite-dev` and identifier `com.trispr.flow.lite.dev`, first start copies settings, history and logs. Details: `docs/ARCHITECTURE.md`, `docs/DEVELOPMENT.md` "Development data". Rust budget raised to 17,442 for it.

## Data-loss guardrails (2026-11-27, on `build/mvp-1`, not released)

After an upgrade erased a user's data: the reinstall page always runs the old uninstaller with `/UPDATE /P`; "remove my data" moves the folders to the Recycle Bin; automatic backup in `%LOCALAPPDATA%\TrisprFlowLite.backup` (5 kept); `--setup` writes only the models folder and never under a running app; the history folder is made again when it vanishes; export and import for settings and history. Details and test names: `docs/ARCHITECTURE.md`, "Data-loss guardrails". Not proven: the installer and the uninstaller were never run (rule: not on a PC with a real install); the NSIS text is checked as text and the PowerShell command on a scratch profile. Owner's last step: install over an older version once, and uninstall once with the box ticked, then look in the Recycle Bin.

## Setup rework (2026-11-27, on `build/mvp-1`, not released)

Built from `.agents/SETUP-BRIEF.md`: installer page "Models folder" and `--setup` (the installer downloads engine and model with the app's own code), per-kind folders in a chosen models folder, probing a folder for what is already there (used in place), a Setup page that exists only while setup is incomplete, "Check and repair" (now in Storage), a log line with source and target for every component action. Details: `docs/ARCHITECTURE.md`, "Setup, models folder and repair". Proof and gaps are in the task report: the installer itself was never run (it installs per user into `%LOCALAPPDATA%\Programs` and shares the data folder with a running install); the hook was compiled inside the generated installer script and run in a harness, the real download from GitHub and Hugging Face was not run (the engine pack 404s while the repository is private).

## Handover (read this first)

State at HEAD of `build/mvp-1`: version 0.5.3 (never released; `CHANGELOG.md` has 0.5.1 to 0.5.3 on top of 0.5.0, "Unreleased" is empty). `npm run check` exit 0: 480 Rust tests with default features (14 ignored), 160 without modules (4 ignored), 65 frontend tests. `npm run budget`: Rust 16,163 of 16,600, TypeScript 3,675 of 4,000, CSS 714 of 800. `out\trispr-flow-lite-dev.exe` is 0.5.3 (e68f280); `out\trispr-flow-lite-dev-next.exe` is 0.5.2; `out\Trispr Flow Lite_0.2.0_x64-setup.exe` is a stale 0.2.0 installer.

Fixes after 0.5.0 (owner feedback of 2026-11-24, all checked in isolated instances only, no real mouse): 0.5.1 tray menu opens above the tray icon, never behind the taskbar; 0.5.2 tray "Check for updates" opens Engine, Updates and runs the check there, the result stays in the status line, one expander per component with its versions inside; 0.5.3 overlay card resizes from both edges around its centre with its own grips (the native sizing border is gone) and snaps by its centre, model tables inside the Speech model and Refinement model expanders, "?" help marks no longer toggle folds, the pre-roll text names the configured length.

Machine note: since 2026-11-24 the models on the home PC live in `D:\AIModels`; the old paths (`spikes\llama\models`, app data) are links into it. Lite has no code for this.

What was done on 2026-11-24 (R7, the owner tested 0.4.0 and asked for more):

- Overlay: right-click quick menu on the card (Hands-free, Live transcript, Refinement, Microphone boost, Move or resize, History, Settings), native, built in Rust, a whitelist in front of `update_settings`, hooks only while it is open; card width 160 to 480 px in move mode; the idle card follows the opacity slider (slider x 0.55, at least 20 %).
- Core: the time limit plays the system exclamation sound once and leaves a neutral note ("Time limit reached, take pasted"), the take is still pasted.
- Microphone modes renamed ("Never miss a word", "Start on key press").
- Updates reworked: four "what runs" rows, version lists for the refinement runtime and the speech engine with Use, go back, Delete; several runtime versions side by side. (The upstream release check and the Install of upstream builds from this day were removed again on 2026-11-25, see Decisions.)
- Fix: the updater starts before the modules that ask it for paths (`Module::init_order`), so an installed refinement runtime is found at the start in a build without `dev-paths` (the defect R7-VERSIONS found).

What is proven how:

- `npm run check` (build, lint for both feature sets, unit tests). New tests: the whitelist of `menu::pick` (other keys and values never pass), idle opacity and card width maths, the time-limit cue and note in the machine, the version lists, install, use and delete on fixtures, old `state.json` files, and the start order (`a_path_provider_starts_before_the_modules_that_ask`, red when the sort in `Registry::sync` is taken out).
- Self-test on a debug build without `dev-paths`, isolated data folder with an installed llama.cpp b12569, refinement on, `TFL_REFINE_WAIT=1`, default 2,500 ms deadline, RTX 5070 Ti with Vulkan: old order refinement stage `timeout` after 2,514 ms; new order `unchanged` after 200 ms (stages 201 ms, total 3,996 ms), reference sentence exact.
- R7-VERSIONS on the real servers and a real download: install of llama.cpp b12671 (39 MB) with self-test 4.4 s, use, self-test of the app with refinement on that build, back to b12569, delete b12671.
- The settings window's Updates fold and the overlay menu were seen only in a browser mock and in isolated instances with simulated input.

What is NOT proven:

- A real right-click menu with the real mouse: that Esc and a click elsewhere close it, that focus stays in the app you type in (static proof only: `WS_EX_NOACTIVATE` and the hooks' logic), that the hooks are gone afterwards, the items on a real desktop. Also a real mouse pull on the card's two edge grips (own resize: the centre must stay put; so far only driven with CDP pointer events), and the idle opacity on screen with the real slider (measured on screen once in an isolated instance, not by hand).
- The time-limit sound heard: the call (`MessageBeep`) is tested as a call, nobody listened; with Windows sounds muted it is silent.
- The real settings window for Updates (one row since UPD-ONE) with the real mouse (seen only in an isolated instance driven through the browser debug port).
- Everything by hand in the real window: every step of [TEST-0.5.0.md](TEST-0.5.0.md) is "manual only"; parts 7 to 9 are the new ones.
- Refinement paths that the updater answers in an installer build: the installed runtime is now found at the start (proof above); the installed model, the setup card and the manifest downloads are not. The engine pack is not published (`whisper-vulkan` in `components/manifest.json` is `available: false`).
- A real paste with the new clipboard formats (Win+V must show no dictation) and hotkeys, paste, microphone and hands-free in real applications; a real mouse drag of the overlay with "show window contents while dragging" off (move mode of 0.4.0).
- The installer: `npm run bundle` output was never run; install and uninstall in both modes, autostart removal.

Known weaknesses: see "Security notes for a release" (accepted risks and the open review items). In short: a program under your account is trusted (it can also read the encrypted history); the uninstaller asks whether to remove the data (default keep; built, not run); whisper-server still has `/load` and an open CORS header (closed to other programs by the request path); `app.log` is rotated at start when over 1 MiB (`app.old.log`); autostart has no switch in the UI; a refinement answer is judged by word heuristics (a change of address "sie" to "Sie" or of a number format is not caught everywhere).

### Office note: engine and models are not in git

`spikes/` is git-ignored, so engine binaries and models are not in the repository. On a PC without them the app shows "Setup needed" and cannot dictate until the engine pack is published or the files are copied. The `dev-paths` defaults (first match wins after the environment variables `TFL_ENGINE_DIR`, `TFL_MODEL`, `TFL_REFINE_DIR`, `TFL_REFINE_MODEL` and the settings fields) expect these folders; the repository part is fixed at build time to the folder the exe was built in (`CARGO_MANIFEST_DIR/..`), so an exe built on the office PC looks under `C:\GIT\Trispr_Flow_Lite\`:

| What | Default path | Size on the home PC |
|---|---|---|
| Speech engine (holds `whisper-server.exe`) | `<repo>\spikes\rt195\vulkan` | 48 MB |
| Speech model | `D:\GIT\whisper.cpp\models\ggml-large-v3-turbo.bin` (absolute, also on the office PC; set `TFL_MODEL` or `model_path` if it lives elsewhere) | 1.6 GB |
| Refinement runtime (`llama-server.exe`) | `<repo>\spikes\llama\server` | 106 MB |
| Refinement model | `<repo>\spikes\llama\models\Qwen3.5-4B-Q4_K_M.gguf` | 2.6 GB |

`tools/measure/README.md` says how to fetch the engine pack. The old note that the office PC holds `spikes/` with 11 GB (llama-server, two models, the overlay spike) was not rechecked; it may hold the refinement files but probably not `rt195`. Easiest path for the acceptance test: copy `out\trispr-flow-lite-dev.exe` and the four items above from the home PC, or set the four environment variables.

## Decisions for the owner

Release decisions (also decided 2026-11-25: "Start with Windows" is a visible switch, default off; Rust budget 16,600 for this release wave):

1. DECIDED 2026-11-25: the engine pack is hosted as a GitHub release asset of this repository, built by CI (`.github/workflows/engine-pack.yml`, written, not yet run on GitHub: needs the public repository, `docs/RELEASING.md` steps 5 to 7; the manifest entry is `available: false` until then); until then the installer build cannot dictate. The installer test is the very last step.
2. The public releases-only repository for components and app releases. Open (see 1).
3. DECIDED 2026-11-25: no code signing, ever (free software; SmartScreen will warn).
4. DECIDED 2026-11-25: `dev-paths` is out of the Cargo `default` features (`npm run app` and `npm run check` add it explicitly).
5. DECIDED 2026-11-25: app self-updater via GitHub releases: yes. BUILT 2026-11-25 (updater module, `release.yml`, `docs/RELEASING.md`); needs the owner's key pair, the public key in `tauri.conf.json` and a first real update test.
6. DECIDED 2026-11-25: licence MIT (`LICENSE`, `license` in package.json and Cargo.toml). `THIRD_PARTY_NOTICES.md` direct dependencies completed; the components table (engine, models) still has "from knowledge" entries to verify against the shipped packs.
7. DECIDED 2026-11-25: history encryption: yes (other agent). Default export folder (Documents may sync to OneDrive): still open.
8. DECIDED 2026-11-25: the uninstaller asks whether to remove the user's data, default keep (other agent).
9. Model URLs pinned to a commit instead of a branch (F10): DONE 2026-11-25 (sizes and sha256 compared with Hugging Face's LFS metadata at those commits, all equal).

Product decisions from the reduction plan (lines are saved if the item is cut; recount before acting, some were touched by the passes):

10. PD1 Autostart has no UI (setting only): remove it (105 Rust, 1 TS) or add a "Start with Windows" switch (+3 TS).
11. PD2 Vocabulary auto-learning (watch, learn and glue): remove (about 750 lines); terms and correction rules stay.
12. PD3 History export formats: keep Markdown, text and JSON with the "original" option, or one format (66 to 305 lines; the whole export is about 220 Rust and 85 TS).
13. PD4 History `max_entries` (default 2000, not in the UI; the earlier text "fixed at its default (15)" was wrong): REPLACED 2026-11-25 by a retention in months (3, 12 or forever, default 12; one select in the History window's Storage panel); `max_entries` is ignored. Nothing is dropped by entry count any more.
14. PD5 Refinement deadlines (`deadline_ms`, `rewrite_deadline_ms`, no UI) as constants (17).
15. PD6 Refinement "Runtime" info row (`llama-server --version`, 33), PD7 Updater `check_note` hint (18), PD8 Updater "your own path was kept" note (30), PD9 `whisper_version` fallback steps (12): cut or keep (93 together).
16. PD10 Refinement "Try with sample text" (27 TS plus the Rust command), PD11 hands-free "Listening" display and its 250 ms poll (25 TS), PD12 updater legend, read-only Accent row, footer "This app's video" (22 TS): any one closes a TS gap if you want TypeScript at 3,500.
17. PD13 (show the refinement state in the Engine section) was decided as a visible fix and is done; PD14 whole modules (live_transcript 595, vad 738 lines) only for completeness: keep.
18. Cut the QA tooling (the medium items, 417 Rust lines: the in-exe `--live`/`--free` self-tests moved to ignored tests, updater dev hooks, overlay test hooks) to reach 14,500, or keep it until the release. Today's Rust is 16,151 (R7 added about 900: quick menu, time-limit cue, version lists and runtime install; 49 left under the 16,200 limit); with the cut about 15,734, with PD1 about 15,629. The 14,500 target is out of reach with these items alone (the comment pass of about 160 and one of PD3 to PD9 leave about 15,400): it needs PD2 (about 750) or a cut in the new version lists; estimates, recount before acting.

Next steps, in order:

1. Owner acceptance test with [TEST-0.5.0.md](TEST-0.5.0.md), about 20 minutes (parts 7 to 9 are new in 0.5.0), on a PC that has the engine files (see the office note).
2. Decisions above (at least 1 to 4 and 8 before an installer is built for others).
3. Installer: `npm run bundle`, then M8 on clean virtual machines, then step 11 (one week of daily use by the group).

Local leftovers on the home PC, not in git: `spikes/` (engine packs, llama runtime, models, raw measurement results). Safe to delete only with the files in the office note in mind.

## Security notes for a release

Fixed on 2026-11-23 (SEC-FIX, each its own commit): whisper-server answers only below a random request path per start (it had no authentication, `/load` could swap its model); a server child is trusted only when it owns its port (a program that bound the port first got the first dictation); dictated text on the clipboard carries the "do not record" formats (Win+V history, Cloud Clipboard); network and device paths are refused; no relative `llama-server.exe` fallback; `TFL_OVERLAY_TEST` is a developer variable; `dxgi.dll` from System32 only; `cookie` 0.18.3 (RUSTSEC-2026-0594); every window may call only the commands it uses (capability per window, no `core:default`).

Accepted risks, to say in the release notes (wording as the review proposed it):

- A program that runs under your Windows account is trusted: it can read your dictations, change what is pasted and make the app start other programs. Run the app only on a PC you trust.
- History keeps your dictations in `%LOCALAPPDATA%\TrisprFlowLite\history\history-<year>-<month>-<Month name>.jsonl` (one file per month), encrypted with Windows DPAPI for your account (one line per dictation): another user, another PC and a copy of the file cannot read it, but any program running as you can ask Windows to decrypt it, and a lost Windows profile loses the history. The Markdown, text and JSON exports you save are plain text. Deleting an entry removes it from that file; earlier copies in backups, in the single `history.jsonl` of an older version (removed once split) or on the disk are not erased. Turning History off stops new entries but keeps the file (an old plain file is encrypted the next time History starts). Lines that cannot be decrypted are kept in `<file>.bad-<time>` next to the file.
- Hands-free types whatever it hears, including loudspeakers, videos and calls, into the window that has the focus.
- The text goes to the window that has the focus when it is ready, which can be a few seconds after the key release when refinement runs.
- Vocabulary learning, when switched on, reads the text field you pasted into for up to two minutes after each dictation to spot your corrections. Password fields are never read. Only accepted word pairs are written anywhere.
- The speech engine and the models are checked against checksums inside the app; newer ones need a newer app version (the app itself updates on a click from the signed GitHub release, `docs/RELEASING.md`).
- App updates (on your click only) trust the GitHub account that owns the repository and the update signing key: whoever holds the private key and can publish a release can ship code to every installed copy. The app checks the signature against the public key inside the exe and refuses a signature made for another version (no silent downgrade to an older signed build); the installer itself is not code signed, so Windows SmartScreen warns on a first manual install.
- If a window crashes, WebView2 may keep a crash report that contains the text the window showed.
- Install for all users only into Program Files; another folder may be writable by other users, who could replace the program.
- `npm run app` builds (`dev-paths`, developer variables) are for development and must never be given to others.

Delta audit of 0.7.0 (2026-11-25, [SECURITY-AUDIT-0.7.0.md](SECURITY-AUDIT-0.7.0.md)): SEC7-1 (uninstaller followed junctions: now `rd /s`), SEC7-2 (signing key readable by every build step: build without key, separate signing step) and SEC7-3 (engine pack: token only in the `gh` steps, whisper.cpp by commit) are fixed in the files; none of the three ran on GitHub or in a real uninstall. Use the signing key only with the fixed workflow: a key that leaked once cannot be withdrawn from installed copies. SEC7-4 (`.bad-*` copies, `.tmp` and first-name files survive Delete, Clear and the retention) is fixed in `store.rs` as well. Signing could move to its own job for full isolation (not done).

Still open, owner decisions or installer phase: the uninstaller test (F8 is built: the confirm box "Also remove my history, vocabulary, settings and models", default off, also removes `%LOCALAPPDATA%\TrisprFlowLite`; a silent uninstall keeps the data; the installer was not run); code signing; `dev-paths` out of `default`; rebuilding whisper-server without `/load` and the open CORS header (the request path already closes both for other programs); install mode and folder choice; the default export folder (Documents may sync to OneDrive); `THIRD_PARTY_NOTICES.md` not reviewed. Smaller leftovers of the review, not done: the multipart fields `language` and `prompt` are not stripped of CR/LF (I1, no real risk: `prompt` goes through `vocab::words::clean`, `language` comes from the user's own settings; fix: 2 lines in `settings.rs:99`), `module_call` is not narrowed to the caller's own window (defence in depth only, about 5 lines in `app.rs:561`). Closed by the audit: I2 (`app.log` rotates at start over 1 MiB, `logging.rs:61`; weeks without a restart grow it, dictated text never goes to the log), IPv6 in the port-owner check (the app connects to `127.0.0.1`; the check fails closed).

## Done

- 2026-11-25: UPD-ONE (owner): Settings, Engine, Updates is one row ("Trispr Flow Lite <version>", status chip, "Install and restart" when newer, "Check now"). Removed the component rows, the version lists, Use, Delete and Install of versions, the pick of a non-tested build and the Updates Download (`Job::Version`, `Job::Install`, `Take::Consent`, `install_version`, `use_version`, `versions`, `remove_version`, `consent_size`, `status.versions`); the engine and the runtime are always the build of the manifest. An old `state.json` with a picked version loads (fixture `state-picked.json`, test `a_version_picked_by_hand_falls_back_to_the_manifest_build`): the pick is ignored and the next run switches to the manifest build. Other version folders on disk are left untouched (nothing lists or deletes them any more; the owner can delete them in Explorer under `components\<id>\`). The model tables stay and moved to where one picks: the Engine section ("Engine pack" line with chip and Open folder, "Speech model" fold) and the Refinement section ("Runtime pack", "Refinement model"), added by the updater through `FrontendModule.into`. The refinement model (2.7 GB) now downloads only with Download in its list (the Updates Download is gone). Rust 16,009 to 15,813 (budget 15,960), TypeScript 3,811 to 3,748, CSS 719 to 706. Seen in an isolated instance (dark theme, DISPLAY2, driven through the browser debug port): the one-row Updates, Engine pack with Speech model, Runtime pack with Refinement model.
- 2026-11-25: UPD-PIN (owner): whisper.cpp and llama.cpp come only with app updates. Removed the upstream GitHub release checks, the llama.cpp install and the week filter (`upstream.rs`, `get_small`, the release fixtures, the version rows of builds not on this PC, the "upstream" status); kept the tested build, installed versions with Use and Delete, the self-test and the app self-update. One status chip per row (up to date, update available, pinned, check failed in amber, no release yet); the top line is "Checked HH:MM" plus "update available" for the app only. Old `state.json` files still load. Rust 16,398 to 16,009 (budget 16,430), TypeScript 3,785 to 3,811, CSS 718 to 719.
- 2026-11-25: SEC-FIX-0.7: SEC7-1, SEC7-2, SEC7-3 of the delta audit fixed (uninstaller `rd /s`, release signing in its own step without a persisted token, engine pack token per step and whisper.cpp by commit); proofs in the audit file; STATUS leftovers corrected.
- 2026-11-24: R7-CLOSE (0.5.0): fixed the start order (`Module::init_order`, updater first; red test `a_path_provider_starts_before_the_modules_that_ask`; self-test without `dev-paths`: refinement stage `timeout` 2,514 ms before, `unchanged` 200 ms after), architecture notes for the quick menu and the time limit, `TEST-0.4.0.md` became `TEST-0.5.0.md` with parts 7 to 9, version 0.4.0 to 0.5.0, changelog as "0.5.0 (2026-11-24)", handover recounted (Rust 16,151 of 16,200). `npm run check` exit 0 (479 + 160 Rust tests, 64 frontend).
- 2026-11-24: R7-VERSIONS (0.5.0 development, owner's decision of the day): version lists for the refinement runtime and the speech engine in Updates; "Install" of a llama.cpp release from "Check now" (HTTPS, GitHub's size and sha256, own folder, self-test, no switch), "Use" (picked versions are not replaced by automatic updates), "Delete" (never the one in use, rename first so nothing is half deleted); several runtime versions side by side; old `state.json` files load (fixtures). Real run: install of b12671 with self-test 4.4 s, use, self-test of the app with refinement on that runtime, back to b12569, delete. Rust +310 (15,829 to 16,139 of 16,200), TypeScript +37, CSS +3.
- 2026-11-24: Closed 0.4.0: final headless self-test of the shipped exe (reference sentence, refinement, `--free`, `--live`, `--kill-engine`, guard on the real model with clean and grammar presets), changelog merged into one 0.4.0 section, handover, acceptance checklist updated.
- 2026-11-23: Security review and fixes, review fixes, reduction pass (waves 1 and 2), removals (CUDA, remote manifest, imports): see `CHANGELOG.md` 0.4.0 (the handover of 2026-11-23 was replaced by the 0.5.0 one; `git show 95fde61:docs/STATUS.md` has it).
- 2026-11-23: Built version 0.4.0 (R5 and R6, feature freeze): fold rule, model picker table with Delete and "On this PC", footer strip and "Free memory", flow label "Unchanged", look-alike guard, overlay move mode (grid, frame, toolbar, snap, own drag with content, click on grid ends it), opacity preview, topmost and Alt+Tab fixes, 250 ms cursor look. `npm run check` passes; no real-window use by the agents.
- 2026-11-23: FIX-RESPELLED: `guard::respelled` compares word sets instead of walking the sequence, so a look-alike swap is caught when the model also moves, adds or drops words (real-model g2 sentence); 80 stored M10 answers: 68 accepted before and after, no verdict flipped.
- 2026-11-23: R5-CORE: why dictations ended "Raw" (the model ran and changed nothing: `unchanged`, shown as Raw by the flow line; "skipped" was a take under 6 words; see TECH-CHECK "R5"), guard rule against a spoken word swapped for a look-alike (English words in German sentences), command `free_memory` with the hook `Module::free_memory` and `--selftest <wav> --free`.
- 2026-11-23: Built version 0.3.0 (rework R4): reduction pass, design system, header strip, theme, microphone boost, overlay look (live text size, width and colour, pulse colour, centred card, idle marker), model picker, five fixes from the Codex review (pick during a dictation, one lock for the component state, no port 0, pre-roll clipping, active old preset with 40 own presets). `npm run check` passes; nothing was run on a real desktop by the agents.
- 2026-11-21: Built version 0.2.0: core loop, overlay, refinement, hands-free, history, vocabulary, live transcript, component updater, settings window with first run, NSIS installer (not run). Proof per wave in the commit messages and `.agents/BUILD-BRIEF.md` findings.

- 2026-11-21: Measured M5 on the home PC (cold open 46 to 48 ms on RODE NT-USB; always-open stream with ring buffer under 0.2 % of one core, no dropouts) and decided T5 with the owner: two microphone modes, proposed default A, to be confirmed.
- 2026-11-21: Decided with the owner: CUDA stays as an optional installer pack, off by default, delivered by us (pinned, CI-tested); the offer text promises neither speed nor quality. Reversed 2026-11-23 (owner): no CUDA pack, no opt-in, no GPU or driver checks; the code and the manifest entry are removed.
- 2026-11-21: Measured M1Q on the home PC: CUDA and Vulkan wrote identical text on 4 clips (one real speech clip; a sanity check, not an error rate).
- 2026-11-21: Measured M1 on the home PC (RTX 5070 Ti): CUDA and Vulkan equally fast, also with a synthetic shared-GPU load.
- 2026-11-20: Inventory of Trispr Flow 0.10.0 and MVP definition written ([PLAN.md](PLAN.md)).
- 2026-11-20: Name decided: Trispr Flow Lite.
- 2026-11-20: Icon decided: TF monogram with a LITE line ([design/icons/final](../design/icons/final)).
- 2026-11-20: Repository created.
- 2026-11-20: Measured: VRAM with capped context (M11). Corrected the CUDA against Vulkan result: equally fast on the office NVIDIA card.
- 2026-11-20: Measured: llama-server on Intel and NVIDIA (M4), overlay click without focus and overlay memory (M9, M6).
- 2026-11-20: Technical check, research part finished for T1 to T4 and T9 to T14. First measurement done ([TECH-CHECK.md](TECH-CHECK.md)).

## Technical check

Write the result in one line next to each item when it is answered.

- [x] T1 Whisper as child process or in-process: child process; Vulkan standard; M1 and M1Q show CUDA no faster and no different in text; decided: CUDA stays an optional installer pack, off by default
- [ ] T2 Live transcript: removable module, must handle mixed German and English; to be tried (M3)
- [x] T3 VAD: VAD built into whisper.cpp; no native OS VAD exists
- [x] T4 Ollama or llama.cpp server: llama-server; measured, 0.5 s per dictation on NVIDIA with Vulkan
- [x] T5 Microphone: two modes in the settings (A "Never miss a word": always open, ring-buffer pre-roll and grace time; B "Start on key press": push-to-talk only); proposed default A, to be confirmed; cost of A under 0.2 % of one core, about 1 MB (M5)
- [x] T6 Overlay as webview or native window: webview, kept alive, about 90 MB accepted
- [ ] T7 Stay on Tauri 2
- [ ] T8 Hooks for vocabulary learning
- [x] T9 App update mechanism: Tauri updater, public releases-only repository
- [x] T10 Interface reference (Wispr Flow and others): done, input for the feature interview
- [x] T11 Component updates through the manifest: manifest built into the exe (every file pinned by sha256), small own updater
- [x] T12 Outdated and vulnerable components: Dependabot plus one own weekly CI job
- [x] T13 Model swap: works in llama-server without own code; Whisper side not tried
- [x] T14 Installer on a bare system, CUDA reinstall: causes found, new layout proposed; VM tests open (M8)

## Feature interview

Not started. Open topics collected so far:

- Vocabulary learning: accept new terms silently or confirm them; how to remove a term.
- Overlay: live transcript layout and WYSIWYG configuration.
- Overlay: which of the further interactions in TECH-CHECK.md go into 1.0.
- Export: which single format.
- Mic mode switch: default and wording of the hint (A "Never miss a word", B "Start on key press"), and the Windows microphone indicator / first-run privacy note.

## Rewrite steps

"Built" means compiled, unit-tested and, where named, run headless; "manual check" means it needs a real desktop, keyboard or microphone, which the build agents do not have.

- [x] 0 Repository, name, icons, CI, dependency alerts, component manifest
- [x] 1 Skeleton: tray, single instance, settings file, logging, release profile; idle 0 CPU cycles over 15 s in mic mode B (measured)
- [ ] 2 Core loop: built; `--selftest` and `--selftest --live` (fed WAV through capture, hands-free, pipeline, engine) pass; real hotkey, paste and microphone need a manual check by the owner
- [ ] 3 Engine and model download: built (updater, GPU detection, checksum, self-test; tested against a local server); the engine pack is not published, so no real download was run
- [ ] 4 Overlay: built, needs a manual check by the owner (live transcript layout, drag)
- [ ] 5 Refinement: built; stage order and guard tested, self-test runs it in order; quality on real dictations open (M10)
- [ ] 6 VAD mode: built; `--selftest --live` gives exactly one take with the first words; real microphone needs a manual check
- [x] 7 History and export: entries survive restart, export writes one file (tests, self-test writes an entry)
- [ ] 8 Vocabulary: built; corrections and prompt tested; the learning window needs a manual check
- [ ] 9 Settings window and first run: built, needs a manual check by the owner
- [ ] 10 Installer, updaters, model swap: installer built (2.1 MB) but not installed; component updater built; app self-update (Tauri updater, T9) is built but never run against a real release; model swap is not built
- [ ] 11 Polish and soak

## Budget

`npm run budget`, Rust production code (blank lines and comments included; "dense" without them), tests excluded. Before R4a the script cut a file at its first top-level `#[cfg(test)]`, also a single test item or a `#[cfg(test)] mod x;` line above production code, and counted a `pub(crate) mod tests {` as production: it reported 14,866 where 16,001 were. Both counts below use the corrected script (2026-11-23).

| Area | Before R4a (1c95ea9) | After R4a | Dense after |
|---|---|---|---|
| core | 6559 | 6029 | 5025 |
| history | 890 | 840 | 688 |
| live_transcript | 641 | 625 | 466 |
| overlay | 1421 | 1531 (R4 overlay fix +110) | 1221 |
| refinement | 2031 | 2035 | 1660 |
| updater | 2370 | 2267 | 1917 |
| vad | 782 | 776 | 598 |
| vocab | 1307 | 1280 | 1039 |
| total | 16001 | 15383 | 12614 |

State at the end of R4 (0.3.0; at 0.4.0 after the reduction pass: Rust 15,252, TypeScript 3,605, CSS 684 of 800, limit Rust 16,200 after the R6 move grid; `npm run budget`, same counting, recounted 2026-11-24; before the pass 16,048, 3,717, 681): Rust **15,625** of 16,000 (dense 12,800; limit raised from 15,000 on 2026-11-23 for R4, optimisation passes follow once everything is implemented), TypeScript 3,552 of 4,000, CSS 608 of 800. Per area: core 6,036, history 840, live_transcript 625, overlay 1,558, refinement 2,042, updater 2,468, vad 776, vocab 1,280. Since R4a: +242, of which overlay +27 (live text options, idle look), updater +201 (model picker and the one-lock state writes), refinement +7, core +7. The limit is now 16,000 (the owner, 2026-11-23: raised for R4; optimisation passes follow once everything is implemented).

The PLAN budget of 8,000 Rust lines was exceeded with the full scope. Decided 2026-11-23 (the owner): raised to 15,000 for now; the R4a target of 13,500 is not reached (15,383, still over 15,000). The core lost 530 lines while it took in theme, microphone boost, a meter fix and five shared helpers for the modules (`core::child`, `spawn`, `Lock`, `unix_ms`, `gpu_adapters`, `edit_module`). TypeScript 3382 of 4000 (before 3957), CSS 609 of 800 (before 693).

R4b model picker (2026-11-23): Rust +185 (updater +166, core +19 for `open_url`), TypeScript +110, CSS +9. With the R4b overlay commit (356c402): Rust 15,595, TypeScript 3,552, CSS 608.

## Decisions

- Vocabulary is personal and local. No sync.
- Component versions (owner, 2026-11-25; replaces the decision of 2026-11-24 to install upstream releases directly): whisper.cpp and llama.cpp come only with app updates, the app installs only the versions of its own manifest. UPD-ONE (2026-11-25) then removed the version lists, Use and Delete: the app always runs the manifest build, versions installed earlier stay on disk untouched and unlisted. Only the app itself is looked up online, on a click. Models stay pinned.
- The installer assumes a bare system.
- The old repository stays untouched as a reference.
- Vulkan is the standard engine. A GPU is required. There is no CUDA pack (removed 2026-11-23).
- The overlay webview stays alive while the app runs.
- Refinement runs on llama-server, not Ollama.
- Updates come from a public repository that holds only releases.
- Live transcript is a removable module and must handle mixed German and English.
- Build 0.2.0 (orchestrator, the owner adjusts later): hotkeys `Ctrl+Alt+D` (hold) and `Ctrl+Alt+Shift+D` (toggle), because `Ctrl+Alt+Space` is taken on the home PC and the old app uses `Ctrl+Shift+Space`; Esc cancels only while recording.
- Module defaults: overlay, history and updater on; refinement, hands-free, vocabulary and live transcript off.
- Vocabulary learning suggests corrections for Accept or Reject; nothing is learned silently.
- Hands-free uses an energy detector in the app, not the VAD of whisper.cpp (which needs a Silero model and works only on finished takes).
- Microphone mode A ("Never miss a word", always open, 1.5 s pre-roll) is the default.
- No component over 200 MB is downloaded without a click.
- Installer (the owner, 2026-11-22): the setup offers "all users" (`C:\Program Files\Trispr Flow Lite`, one administrator prompt) or "only me" (no administrator rights, `%LOCALAPPDATA%\Programs`); the folder is changeable; the exe is always in the install root. Preselection: all users when the account is an administrator. This replaces the "unsigned per-user install" of T9 (TECH-CHECK is not rewritten). Consequence: app self-update under Program Files needs elevation; components (engine, model) update without, they live in the data folder.

## Where things are

- Office PC: `C:\GIT\Trispr_Flow_Lite`, old app in `C:\GIT\Trispr_Flow`.
- Home PC: clone to `D:\GIT\Trispr_Flow_Lite`, old app in `D:\GIT\Trispr_Flow`.
