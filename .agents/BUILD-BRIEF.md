# Build brief (Trispr Flow Lite, MVP build 1)

Shared rules for every build agent. The task message only adds goal, file ownership and proof. Read `.agents/MEASURE-BRIEF.md` too: its machine facts, window rule and pitfalls apply here.

## Goal of this build

The owner is away and wants a product he can test when he is back: hold a key, speak, release, text appears in the active window, fully local. Decisions are made by the orchestrator and recorded here; the owner adjusts later. Requirements he stated (2026-11-21):

- Modular: every feature can be switched off at run time, and removed completely from the build.
- Maintainable and extensible. Lean and fast. No timers at idle.
- Interface: modern, minimal, still comfortable.

Read first: `docs/PLAN.md` (MVP definition, budgets, rules for the rewrite, lessons list), `docs/TECH-CHECK.md` summary table and the sections your module touches, `docs/STATUS.md`.

## Decisions for this build

- Stack: Tauri 2.12.7 (same as `spikes/m6`), Rust backend, frontend plain TypeScript + Vite, no UI framework, one stylesheet. Identifier `com.trispr.flow.lite`, product name "Trispr Flow Lite". Icons from `design/icons/final`.
- Layout at repo root: `src-tauri/` (Rust), `src/` (frontend), `package.json`. Rust toolchain and Node version pinned in the repo.
- Old code in `D:\GIT\Trispr_Flow` is read for lessons (PLAN "Lessons to carry over"), never copied wholesale.
- Data folder: `%LOCALAPPDATA%\TrisprFlowLite` (settings.json, logs, later models). Tool processes see AppData virtualized: never judge the real folder from a tool process.
- Engine: `whisper-server` child process, started lazily on first dictation, own port (not 8178, the old app uses it), ended with the app through a Job Object, stopped after an idle timeout so VRAM returns to 0. Vulkan pack only.
- Engine and model location for this build: settings fields with dev defaults `spikes/rt195/vulkan` and `D:\GIT\whisper.cpp\models\ggml-large-v3-turbo.bin`, overridable by env `TFL_ENGINE_DIR` / `TFL_MODEL`. The downloader (PLAN step 3) is NOT part of this build; a missing engine or model must produce one clear message, not a crash.
- Microphone (T5, decided by the owner): two modes, switchable. Mode A "always open": ring buffer pre-roll (default 1.5 s) plus grace time after release (default 300 ms). Mode B "push-to-talk only": stream opens on key press, grace time only. Default A.
- Hotkeys: push-to-talk (hold) and toggle. Defaults must differ from the old app's defaults, both apps run side by side.
- Paste: clipboard snapshot, Ctrl+V via SendInput, restore. One code path.
- Rule-based cleanup always on (punctuation spacing, capitalisation, hallucination filter from the old thresholds).
- Refinement: optional module, default OFF. `llama-server` child (binary in `spikes/llama/server`, model `spikes/llama/models/Qwen3.5-4B-Q4_K_M.gguf`, own port), prompt preset default `tools/measure/dictations/prompts/b-minimal.txt` (the only one that never translated), second preset `e-copy-words.txt`. Deadline: if refinement is not back in time, raw text is pasted.
- Overlay: optional module, default ON. One webview kept alive (M12: 300 ms to create, 7 ms to show), compact indicator states idle/recording/transcribing/refining/error. Drag to move, position persisted. Never takes focus. Live transcript is not in this build.
- Settings window: created on demand, destroyed on close (M6: memory returns).
- Scope (the owner, 2026-11-21, later the same day): the complete tool, PLAN steps 1 to 10. Waves: W1 skeleton + core loop; W2 overlay, refinement, settings UI; W3 VAD mode, history + export, vocabulary, live transcript; W4 engine/model downloader with GPU detection, first run, component manifest + updater, installer, CI. Each wave ends in a build that runs. The module interface must make later waves additions, not rewrites.
- Git (the owner): commit often, well documented, and push. Agents commit their own paths; the orchestrator pushes `build/mvp-1` after it accepted a wave. Commit messages: imperative subject under 72 characters, body says why. `CHANGELOG.md` gets a line per user-visible change. Docs stay current: `docs/ARCHITECTURE.md`, `docs/DEVELOPMENT.md`, `docs/STATUS.md`.

## Architecture rules

- `src-tauri/src/core/` holds what dictation cannot work without: `settings`, `audio`, `hotkey`, `engine`, `cleanup`, `paste`, `pipeline` (state machine: Idle → Recording → Transcribing → [Refining] → Pasting → Idle), `events` (typed event bus), `platform/windows` (everything Win32).
- `src-tauri/src/modules/<name>/` holds optional features. Each is a Cargo feature (`overlay`, `refinement`, later `vad`, `history`, `vocab`, `live_transcript`) AND has an `enabled` setting. Each implements one small `Module` trait (name, init, on_event, shutdown) and registers in one place. Building with `--no-default-features` must still give a working dictation app. Core never names a module; modules talk to core through events and a narrow context.
- Frontend mirrors this: `src/core/`, `src/modules/<name>/`, one entry per window.
- No periodic timers at idle. Anything periodic is tied to an active state.
- Tests: every module with logic gets a small test set; the pipeline gets the most. All logic that can be tested without a desktop must be.
- A headless self-test is mandatory because agents cannot press keys: `trispr-flow-lite.exe --selftest <wav>` feeds a WAV through audio → engine → cleanup (and refinement when enabled) and prints the text and per-stage ms as JSON, no hotkey, no paste, no window.
- Budgets (PLAN): Rust under 8,000 lines, TypeScript under 4,000, one stylesheet under 800, about 15 commands, about 20 settings. Add a setting only when needed.
- Release profile: LTO, strip, `opt-level` chosen for size where it does not cost latency.

## UI rules

- Dark, calm, one accent colour (setting), system font stack, generous spacing, no gradients, no glow, no emoji, sentence case, English strings only.
- Every control has a visible label and a one-line explanation. Keyboard reachable. Respects reduced motion.
- Settings: one page, grouped (Dictation, Microphone, Overlay, Refinement, About). The mic mode switch states the trade: A keeps the Windows microphone indicator on; B loses everything spoken before the key press and about 50 ms after it (M5).

## Working rules

- Branch `build/mvp-1`. Commit your own paths only (`git add <path>`), never `-A`, never push. Other uncommitted changes belong to other agents.
- Windows: allowed only on DISPLAY2 (x ≥ 3440), unfocused, consoles hidden. Check monitors first. Never leave a process running at the end.
- Do not kill foreign processes (old Trispr Flow, games). If one blocks you (port, mic, VRAM), work around it or report.
- Downloads: crates.io and npm registry for the build are allowed. Nothing else.
- Build with `-j 4`.
- The task may be refuted. Source of truth is what you ran.

## Proof

Lint is part of proof: `cargo clippy --all-targets -- -D warnings` (default features and `--no-default-features`), `cargo fmt --check`, `npx tsc --noEmit`. The orchestrator is QA: it reruns build, tests and lint itself and reads the diff; complex parts get a second review through Codex.

"Done" needs: build command and result, test command and result (counts), self-test output where it applies, line counts against the budget, `git log --oneline -5` and `git status -sb`.

## Report format

    ## Task <ID> — DONE | BLOCKED
    Geänderte Dateien: <Pfad (+N/-M)> …
    Übernommen statt neu gebaut: <was konkret>
    Beweis: <Befehl> → <Ergebnis>; Artefakt: <Pfad>
    Beurteilung: <2-4 Sätze gegen die Referenz>
    Entscheidungen: <max 5, je 1 Satz mit Begründung>
    Offen/Risiko: <max 3 oder "keine">
    Nicht getan (bewusst): <Abgrenzungen>

If the hand-back is refused, send the report with SendMessage to "main".

## Findings (append after each wave)

Wave 1 (accepted by the orchestrator 2026-11-21: `npm run check` exit 0, 53 tests per feature set, self-test hits the JFK sentence):

- One command for everything: `npm run check` (build, typecheck, fmt, clippy for both feature sets, tests). Use it as proof.
- The frontend is embedded at compile time. Always `npm run build` before `cargo build`, or the exe carries an old `dist/`.
- Never create a window from a sync Tauri command (deadlock on Windows). Use `async` commands.
- Module commands go through the generic `module_call`; do not add Tauri commands, do not touch `generate_handler!`, `build.rs` or the core capability file.
- `Ctrl+Alt+Space` is taken on the home PC. Probe hotkey candidates with `RegisterHotKey` before choosing a default.
- A Tauri app owns two 16x16 `WS_VISIBLE` message windows (`Tao Thread Event Target`, `<identifier>-siw`). A "no visible window" check must exclude them by class.
- With `windows_subsystem = "windows"` console output needs `AttachConsole(ATTACH_PARENT_PROCESS)`; the self-test does that.
- First Vulkan request after a cold driver shader cache took 2.8 s instead of 0.1 s. The engine sends a warm-up request at start. Compare first-request times only after one warmed run.
- Run the app for tests with `TFL_DATA_DIR` pointing into the scratchpad, never the real data folder. End it with `trispr-flow-lite.exe --quit`.
Wave 2 and core fixes (accepted 2026-11-21: `npm run check` exit 0, 134 tests with default features, 80 without, self-test ok; pushed):

- Read "New in core" in `docs/ARCHITECTURE.md` before building a module: `ctx.pipeline()`, `ctx.engine()` (`transcribe_background`, returns `Err("busy")` while a dictation runs), `ctx.capture()` (`tap`, 16 kHz frames), `Module::engine_prompt`, events `partial` and `text_ready { id, duration_ms, language, at_ms }`.
- `on_event` runs on the module's own thread. A text stage runs once at a time per module; two deadline misses without a success between them pause it for two minutes.
- `ModuleContext` is built by literal in module tests. Never add a field to it; hang new handles on the bus like the existing ones.
- Pipeline publishes `dropped`/`error` before `state_changed(idle)`. Display logic must wait for idle.
- All window calls of a module belong on its own worker thread; `on_event` only sends a message. Never hold a lock across a window call.
- A new webview window sits at the OS default position on DISPLAY1. In tests set a position on DISPLAY2 before showing anything. `TFL_WINDOW_POS=x,y` opens the settings window there, unfocused.
- WebView2 can be driven for tests with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=<own port>` (screenshots, key events, emitting `tfl:event`). Tool processes cannot read the foreground window: focus proof is static only (`WS_EX_NOACTIVATE`), say so.
- `module_call` needs the key `args`, even `null`. Use `moduleCall()` from `ipc.ts`.
- `cargo fmt` formats the whole crate, foreign folders included. With parallel agents run `rustfmt <own files>`. If the shared tree does not compile because of someone's work in progress, prove your work in a `git worktree` on HEAD and remove it afterwards.
- The scratchpad is shared. Use a sub-folder with your task name.
- `verbose_json` costs 35 to 45 ms per whisper request. Plugin calls of global-shortcut block until the main thread; call them from a short worker thread, not from the pipeline thread.
- Refinement guard rules are word heuristics: they catch translation, answers and length outliers, not a change of address ("sie" to "Sie") or number format.
- CSS is at 788 of 800 lines. New module CSS must be small; reuse the classes listed at the top of `src/settings/settings.css`.
- A test once overwrote the user's clipboard. Any test or run that touches the clipboard must snapshot and restore it.
