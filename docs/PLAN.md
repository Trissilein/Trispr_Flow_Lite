# Trispr Flow 1.0: MVP definition and rewrite plan

Date: 2026-11-20. Baseline: `main` at `ca0300a` (0.10.0). Status: proposal, not started.

## Context

Trispr Flow grew feature by feature and two lean-down rounds have not changed its shape. The dictation core (capture, transcription, paste, hotkeys) is a small part of the code. Most of the code, tests and settings serve Ollama management and tuning knobs.

Decisions taken on 2026-11-20 (the owner):

- Refinement stays, but slim: one pinned model, one switch.
- Vocabulary learning, history and export, VAD mode and overlay customisation all stay, each in a much leaner form.
- New: the overlay can show a live transcript, and the overlay is configured WYSIWYG instead of through sliders. Wispr Flow and similar tools are the reference for the interface.
- Target hardware: NVIDIA and AMD/Intel GPUs. One installer, no engine choice for the user.
- The app is rewritten from scratch. No old code is carried over by default.
- Installation is optimised for our own small group, not for the public.

Results of the technical check are in [TECH-CHECK.md](TECH-CHECK.md). Where they differ from the hypotheses in this plan, TECH-CHECK.md is right: refinement runs on `llama-server` instead of Ollama, Vulkan is the standard engine with CUDA as an optional pack, a GPU is required, and updates come from a public releases-only repository.

Additions on 2026-11-20 (the owner):

- The rewrite lives in a new repository with new icons. Its name is "Trispr Flow Lite".
- Models stay swappable, for transcription and for refinement.
- The app keeps itself and everything it depends on up to date, including Ollama and the speech engine.
- We must notice when a component is outdated or has a known security vulnerability. Maintainability is a requirement, not a nice-to-have.
- Remaining details are settled in the technical check and in later feature checks.

## Where we are today (measured)

| Area | Today |
|---|---|
| Rust | 44,889 lines in 40 files, 63 commands, 606 tests |
| TypeScript | 18,331 lines production, 15,305 lines tests (956 tests) |
| CSS / HTML | 6,811 lines CSS, `index.html` 1,611 lines |
| Settings | 96 top-level fields, about 123 persisted values |
| Controls | 131 static controls, about 70 of them expert-only, plus dynamic model lists |
| Ollama share | about 25,000 lines Rust and 7,000 lines TypeScript; about 75 % of Rust tests |
| Core test coverage | capture, transcription, paste and hotkeys together: about 25 Rust tests |
| Installer | two variants (mini 4.5 MB, full 477 MB), unsigned, no auto-update |
| First run | nine user decisions; overlay style, mode and refinement are asked twice (installer and wizard) |
| Docs | 62 files, most describe removed features |

Always-on cost today, even when idle:

- Microphone stream permanently open in push-to-talk mode (hot standby).
- `get_gpu_stats` every 2 s, forever.
- Frontend heartbeat every 2.5 s plus a watchdog that can recreate the webview.
- Tray pulse loop waking about every 266 ms.
- Global keyboard and mouse hooks for the whole session.
- Overlay webview pre-created and kept alive with a 1.5 s heartbeat.
- whisper-server started eagerly at launch.
- No `[profile.release]` section: no LTO, no strip.

## MVP definition (Trispr Flow 1.0)

One sentence: hold a key, speak, release, and clean text appears in the active window, fully local.

### In scope

| Feature | 1.0 shape |
|---|---|
| Dictation | Push-to-talk and toggle hotkey. One default model (`large-v3-turbo`), chosen automatically. |
| Model swap | Transcription: pick from a short tested list. Refinement: pick from a short tested list or enter a model tag. No browser, no backup, no rollback. |
| VAD mode | Hands-free mode with one sensitivity setting. No continuous-dump profile, no activation words, no thresholds in the UI. |
| Paste | Clipboard snapshot, paste, restore. One code path with a deadline for refinement. |
| Refinement | One switch. One default model and one tested runtime version. Three prompt presets plus one custom prompt. |
| Rule-based cleanup | Punctuation, capitalisation and numbers always on. No toggles. |
| Vocabulary | Custom terms list and learning from corrections. Hooks are active only for a short window after a paste. Vocabulary is personal and stays on the machine: no sync, no shared list, not part of the update mechanism. |
| History | One list with search and delete. Export uses one format chosen once in settings. |
| Overlay | One window with two presets (compact indicator, live transcript). Position by dragging, size by resizing, one accent colour. |
| Live transcript | Text appears in the overlay while speaking. Can be switched off. |
| Setup | One installer. First run detects the GPU, downloads engine and model, and asks only for the hotkey and whether refinement is wanted. |
| Installer for a bare system | The installer assumes nothing is present. It brings or installs every prerequisite itself and ends with a working app. Installing over an existing or broken install, including the CUDA engine, always produces a clean state. What the installer cannot fix (for example an outdated GPU driver) it names in one sentence. |
| Updates | The app updates itself, the speech engine, the refinement runtime and the default models. See "Updates and maintainability". |

### Out of scope (removed, not ported)

- Ollama management: model browser, backup, rollback, replace, version catalogue, import from file, registry and web page scraping, update checks.
- Whisper model management beyond the short list: quantize, custom download URL, custom storage directory, hidden external models.
- Expert mode. With about 20 settings it is no longer needed.
- Refinement inspector and animated pipeline graph. (Changed 2026-11-23, rework decision: brought back in a slim form, the inspector as the history word diff, the graph as the flow line from record over Whisper, rules and refinement to output.)
- Topic detection and topic keywords.
- Activation words.
- GPU statistics in the header and the purge button. (Changed 2026-11-23, rework decision: GPU statistics come back as an on-demand header strip in the windows, read only while a window is open; the purge button stays out.)
- Frontend watchdog with self-restart, crash dump registry setup, legacy data migration.
- whisper-cli fallback path.
- Installer variants, custom NSIS pages, the hard-coded `settings.json` in `hooks.nsh`.

### Settings target: about 20 values (from 123)

`hotkey_ptt`, `hotkey_toggle`, `mode`, `vad_sensitivity`, `input_device`, `language`, `whisper_model`, `refinement_enabled`, `refinement_model`, `refinement_preset`, `refinement_custom_prompt`, `overlay_preset`, `overlay_rect` (changed 2026-11-23: now `overlay.style` and one `overlay.anchor` in percent of the monitor's work area), `accent_color`, `live_transcript`, `audio_cues`, `vocab_learning`, `custom_vocab`, `learned_terms`, `export_format`, `autostart`, `window_state`.

Rule for new settings after 1.0: a setting is added only when a real user needs a different value than the default.

### Size and resource budgets

These are targets. The technical check sets the final numbers.

| Budget | Target |
|---|---|
| Rust | under 8,000 lines; raised to 15,000 on 2026-11-23 (the owner), to 16,000 the same day for R4; optimisation passes follow once everything is implemented |
| TypeScript | under 4,000 lines, one stylesheet under 800 lines |
| Commands | about 15 |
| Idle CPU | 0 % with no timers running |
| Idle RAM | measured in the technical check; settings window is destroyed when closed |
| Idle VRAM | 0 after the idle timeout |
| First run | at most two decisions (hotkey, refinement) |

## Phase 1: technical check

Each question is answered by a small throwaway spike with a measured result. Nothing from the spikes is merged. Estimated total: 4 to 5 working days.

| # | Question | Working hypothesis | How to decide |
|---|---|---|---|
| T1 | Run whisper as a child process (`whisper-server`) or link it in-process? | Keep `whisper-server` as the only path. It isolates GPU driver crashes and frees VRAM by ending the process. | Measure latency and memory of both. Check whether one in-process build can load CUDA and Vulkan backends at runtime. |
| T2 | How is the live transcript produced? | Re-transcribe a sliding window about once per second while the key is held. | Measure GPU load and delay on one NVIDIA and one AMD machine. If AMD/Vulkan is too slow, live transcript defaults to off there. |
| T3 | Which VAD? | Use what the platform or the engine already ships before adding a library. | Verify what Windows and macOS really offer to desktop apps, and what the pinned whisper.cpp version includes. Pick the option with no extra dependency. |
| T4 | Ollama or a llama.cpp server for refinement? | Unknown. A llama.cpp server could share the GPU libraries with whisper and shrink the download. | Compare download size, VRAM, cold start and output quality with the pinned model. |
| T5 | Keep the microphone open permanently? | Open the stream on key press if the start delay is small enough. | Measure stream start latency and lost audio on three machines. |
| T6 | Overlay as webview or native window? | Webview, because live text and WYSIWYG editing need text layout. | Measure idle RAM of a hidden overlay webview. |
| T7 | Stay on Tauri 2? | Yes. It keeps a path to macOS open. | Measure idle RAM with the settings window destroyed. Only reconsider if the number is unacceptable. |
| T8 | Hooks for vocabulary learning | Install hooks on paste, remove them after a short window. | Check that edits are still captured reliably. |
| T9 | App update mechanism | Tauri updater plugin against GitHub Releases. | Confirm it works with an unsigned per-user NSIS install. |
| T10 | Interface reference | Review Wispr Flow and two other tools. | One page of findings: what to copy, what to skip. |
| T11 | Component updates | One manifest in the repository lists the tested version and checksum of every component. The app follows the manifest, not upstream "latest". | Build the smallest version: app reads the manifest, replaces one component, rolls back if the self-test fails. |
| T12 | Outdated and vulnerable components | A scheduled CI job compares the manifest and the lockfiles against upstream releases and advisory databases and opens a pull request or an issue. | Check which sources cover Rust crates, npm packages, whisper.cpp, the refinement runtime and WebView2. List what no source covers. |
| T14 | Installer on a bare system | The installer owns all prerequisites and a clean reinstall. Open: what the installer does itself and what the first run does, since large downloads (CUDA engine, models) do not belong inside the installer. | List every prerequisite (WebView2, Visual C++ runtime, GPU driver minimum version, CUDA runtime libraries, Vulkan loader). Test on a clean Windows install with NVIDIA, with AMD and without a GPU. Reproduce today's CUDA reinstall failure and name its cause. |
| T13 | Model swap | A short tested list in the manifest, plus free entry of a model tag for refinement. | Confirm that swapping a model needs no restart and frees the old model's VRAM. |

Output of phase 1: a short decision record (one line per question) and the final budgets. This replaces `docs/DECISIONS.md`.

## Phase 2: rewrite

The rewrite happens in a new repository under a new name with new icons. The old repository is tagged `legacy-0.10.0` and then left untouched as a reference. The new app uses its own data folder and its own app identifier, so both can be installed side by side during the transition. The pinned speech-engine archives are re-published as release assets of the new repository.

The name is "Trispr Flow Lite" (decided 2026-11-20). Icon generation is delegated to Codex.

Each step ends in a build that runs. Estimates assume phase 1 confirmed the hypotheses.

| Step | Content | Done when | Estimate |
|---|---|---|---|
| 0 | New repository, name, icon set (app, tray states, installer) | Repository exists with CI, dependency alerts and the component manifest | 1 day |
| 1 | Skeleton: tray, single instance, settings file, logging, release profile, CI | App starts to tray and idles at 0 % CPU | 1 day |
| 2 | Core loop: hotkey, capture, transcription, paste | Dictation works end to end on NVIDIA and AMD | 3 days |
| 3 | Engine and model download with checksum, GPU detection | Fresh machine reaches first dictation without a manual choice | 2 days |
| 4 | Overlay: indicator, live transcript, drag and resize | Overlay position and size are set by hand and persist | 3 days |
| 5 | Refinement, slim | One switch installs runtime and model; raw text is pasted if refinement misses the deadline | 3 days |
| 6 | VAD mode | Hands-free dictation with one sensitivity setting | 1 to 2 days |
| 7 | History, search, export in the chosen format | Entries survive restart; export writes one file | 1 day |
| 8 | Vocabulary: custom terms, learning, one-time import of old terms | A corrected word is recognised on the next dictation | 2 days |
| 9 | Settings window and first-run flow | All 20 settings reachable on one page | 2 days |
| 10 | Installer, app updater, component updater, model swap | One exe; app and components update from inside the app; a failed component update rolls back | 3 days |
| 11 | Polish and soak | One week of daily use by the group with no blocker | 1 week elapsed |

Total: about 23 working days plus the soak week.

Rules for the rewrite:

- Old code is read for its lessons, not copied. The hard-won cases are listed below so they are not rediscovered.
- Platform-specific code (paste, hooks, GPU detection) sits behind one small module so macOS can follow later. macOS itself is not part of 1.0.
- Each module with real logic gets a small test set. The core loop gets the most tests, the opposite of today.
- No timers at idle. Anything periodic must be tied to an active state.

Lessons to carry over as knowledge (source files in `legacy-0.10.0`):

- Paste arbitration between raw and refined text: `src-tauri/src/paste_arbiter.rs`.
- Refinement self-heal when the model was evicted: `src-tauri/src/refinement_health.rs`.
- Hallucination filter thresholds: `src-tauri/src/transcription.rs`, `constants.rs`.
- Ending child processes with the app through a Job Object: `src-tauri/src/lib.rs`.
- Checksum-verified runtime download and the pinned manifest: `src-tauri/src/whisper_runtime.rs`, `runtime-manifests/`.
- Similarity-gated vocabulary learning: `src/vocab-auto-learn.ts`.
- Patched `global-hotkey` crate: `vendor/global-hotkey-0.7.0`. Check in phase 1 whether the patch is still needed.

## Installation for our group

| Today | 1.0 |
|---|---|
| Choose mini or full | One small installer |
| Four custom installer pages | None |
| Engine choice in the wizard | Automatic from the detected GPU, with automatic fallback |
| Model choice | Fixed default |
| Mode, overlay style asked twice | Defaults; changeable in settings |
| Reinstall for every update | In-app update |
| Settings seeded by the installer | Defaults live only in the Rust code |

The installers stay unsigned, so the SmartScreen prompt remains on first install. This is acceptable for an internal group. Code signing is a separate decision with a yearly cost.

## Updates and maintainability

Working design, to be confirmed in T9, T11 and T12.

One file in the repository, the component manifest, is the single source of truth. It lists every external component with version, download URL and checksum: speech engine, refinement runtime, default and optional models.

| Who | Does what |
|---|---|
| Scheduled CI job | Checks upstream releases and advisory databases. Opens a pull request that raises a version in the manifest or a lockfile, or an issue when a vulnerability has no fix yet. |
| We | Review and merge. Merging is the statement "this version is tested". |
| Release | A merge to the manifest publishes it. A change to the app code publishes a new app version. |
| App | Checks the manifest and the app version at start and once a day. Downloads, verifies the checksum, swaps the component while idle, runs a self-test and rolls back on failure. |

Consequences:

- Nobody in the group updates anything by hand. Ollama or its replacement is updated by the app, not by its own updater.
- The app never installs an upstream version we have not merged. An upstream release that breaks us reaches nobody.
- A security fix reaches every machine within a day of the merge.
- The settings window shows one line of status: everything current, or which component is waiting.

Maintainability rules for the new repository:

- Dependency alerts and automated update pull requests are switched on from the first commit, for Rust crates, npm packages and GitHub Actions.
- `cargo audit` and `npm audit` run in CI and fail the build on a known vulnerability.
- The Rust toolchain and the Node version are pinned in the repository.
- Line, settings and command budgets are checked in CI.
- No vendored patches without a written reason and an upstream issue link.

## Documentation

The new repository starts with `README.md`, `CHANGELOG.md`, `CLAUDE.md`, `AGENTS.md`, `THIRD_PARTY_NOTICES.md` and three files in `docs/`: architecture, development, decisions. Everything else stays in the old repository.

## Verification

- Core loop: dictate into Notepad, a browser field and a terminal on one NVIDIA and one AMD machine.
- Fresh install: clean Windows user profile, from download to first dictation, counting decisions (target: two).
- Idle: 10 minutes in the tray, CPU at 0 %, VRAM released after the timeout.
- Refinement miss: stop the runtime during a dictation; raw text must still be pasted.
- Update: install version n, publish n+1, update from inside the app.
- Budgets: line counts and settings count checked in CI.

## Open points

- T1 to T14 above.
- Icon style: Codex delivers variants, we pick one.
- Whether the Mempalace wing `trispr_flow` is re-mined after the rewrite. Its content is from June and July and describes removed features.
