# Architecture

Trispr Flow Lite is a Tauri 2 tray app. Rust does all the work; the frontend is plain TypeScript for two windows (settings, overlay). State of this file: wave 1b (core hardening after the Codex review, docking points for waves 3 and 4), 2026-11-21.

## Folders

| Path | Holds | Owner |
|---|---|---|
| `src-tauri/src/main.rs` | Entry: `--selftest <wav>` or the app | core |
| `src-tauri/src/app.rs` | Tauri wiring: tray, single instance, settings window, commands | core |
| `src-tauri/src/selftest.rs` | Headless chain WAV -> engine -> cleanup -> text stages, prints JSON | core |
| `src-tauri/src/core/` | What dictation cannot work without (table below) | core |
| `src-tauri/src/modules/mod.rs` | `Module` trait, `Registry`, the list of compiled modules | core |
| `src-tauri/src/modules/<name>/` | One optional feature | that module |
| `src-tauri/capabilities/` | Tauri permissions; `default.json` is core, a module adds `<name>.json` | core / module |
| `src/core/` | `ipc.ts` (all commands and the event channel), `types.ts` (mirrors of Rust types), `base.css` (tokens) | core |
| `src/settings/` | Settings window | settings UI |
| `src/modules/<name>/` | Frontend part of a module; `settings.ts` exports its settings section | that module |
| `src/modules/index.ts` | Frontend module list, one line per module | core |

`src-tauri/src/core/`:

| File | Job |
|---|---|
| `settings.rs` | `settings.json`, defaults only here, tolerant load, strict merge-patch update, per-module settings |
| `events.rs` | `Event` enum and `EventBus` (synchronous listeners; carries the `CoreHandles` that modules reach through `ModuleContext`) |
| `audio.rs` | cpal capture thread, ring-buffer pre-roll, grace time, resampling to 16 kHz mono, live tap, microphone info |
| `hotkey.rs` | Push-to-talk (press and release), toggle, Esc while recording, probe; all-or-nothing re-registration |
| `engine.rs` | `whisper-server` child: lazy start without holding the lock, port, health check, warm-up, idle stop, `/inference` request with prompt, background requests for modules |
| `cleanup.rs` | Tag removal, spacing, capitalisation, hallucination and silence filter |
| `paste.rs` | Clipboard snapshot, text, Ctrl+V, restore after 350 ms; keeps the user's original across quick dictations; never restores an incomplete snapshot |
| `pipeline.rs` | The state machine (pure `Machine`) and its runner (`Pipeline`) |
| `logging.rs` | File logger `<data>\logs\app.log` |
| `platform/windows.rs` | All Win32: Job Object, hidden console, clipboard, SendInput, console for the self-test |

## The dictation loop

```
Idle --PttDown/Toggle/ExternalStart--> Recording --PttUp/Toggle/ExternalStop/TimeLimit--> Transcribing --text--> [Refining] --> Pasting --> Idle
                                       Recording --Cancel (Esc)--> Idle
```

- `pipeline::Machine` is pure: `on(input, with_stage) -> Vec<Action>`. All transitions are tested in `pipeline.rs`. Presses while busy are ignored. Presses shorter than 250 ms are dropped as accidents.
- `pipeline::Pipeline` runs the machine on one thread that blocks on a channel. Slow actions (finish capture, transcribe, text stages, paste) run on short-lived threads that send their result back as an input. If the OS refuses a thread, the failure is sent as that input (an error, or the unrefined text), so the machine never waits forever.
- Esc cancels a take. It is a global hotkey only while the state is Recording, so Esc works normally everywhere else.
- A take ends by itself after `max_take_s` (default 300 s): a forgotten toggle must not record for hours.
- The key press also warms the engine (`Engine::warm_async`), so the model load overlaps with speaking.
- `Refining` is entered only when an enabled module offers a text stage (`TextStages::has_stage`). The decision is fixed when the take starts.

## No timers at idle

Measured 2026-11-21: 0 CPU cycles over 15 s in mode B. Threads that exist at idle all block:

| Thread | Wakes when |
|---|---|
| audio | a command arrives (mode A: cpal's own callback thread runs every 10 ms) |
| pipeline | an input arrives |
| tray, hotkeys | Windows messages |

Each enabled module has its own event thread; it blocks on its queue.

Periodic work exists only in an active state: the level meter and time limit (50 ms, while Recording), the hotkey release poll of `global-hotkey` (50 ms, while the key is held), the engine health poll (100 ms, while it starts) and the engine idle watcher (sleeps until the idle deadline, exists only while the engine runs).

## Settings

One JSON file `%LOCALAPPDATA%\TrisprFlowLite\settings.json` (`TFL_DATA_DIR` overrides the folder). Defaults live only in `Settings::default()`. Load is tolerant (wrong type: field default; unknown field: dropped; broken file: renamed to `settings.json.bad`). `update_settings` takes a JSON merge patch (RFC 7396) and is strict: a wrong type or a failed validation changes nothing. Order: preview the new values, register changed hotkeys (on failure the old pair comes back), write the file, then take the values into memory. A failed write leaves memory, file and hotkeys at the old values.

| Field | Default | Note |
|---|---|---|
| `hotkey_ptt` | `Ctrl+Alt+D` | hold to talk |
| `hotkey_toggle` | `Ctrl+Alt+Shift+D` | press to start and stop |
| `mic_mode` | `always_open` | `always_open` (A) or `push_to_talk` (B) |
| `preroll_ms` | 1500 | mode A only |
| `grace_ms` | 300 | recording continues after release |
| `input_device` | null | part of the device name; null = Windows default |
| `language` | `auto` | Whisper language code |
| `engine_dir`, `model_path` | null | null = development default; env `TFL_ENGINE_DIR`, `TFL_MODEL` win |
| `engine_idle_timeout_s` | 300 | engine stops after this, VRAM returns |
| `max_take_s` | 300 | longest take, 10 to 3600; 5 minutes is far above a dictation and holds about 58 MB of 48 kHz audio |
| `accent_color` | `#17bedb` | UI accent |
| `modules.<name>` | `{ "enabled": … }` | owned by the module; read with `Settings::module_config::<T>(name)` |

The old app uses `Ctrl+Shift+Space` and `Ctrl+Shift+M`. `Ctrl+Alt+Space` was the first choice but is held by another program on the home PC.

## Events

Rust `core::events::Event`, sent to every enabled module (on its own thread, queue of 256, dropped when full) and to the frontend on the channel `tfl:event` (`onAppEvent` in `src/core/ipc.ts`). Serialized with a `type` tag in snake case.

| Event | When |
|---|---|
| `state_changed { state }` | every pipeline transition |
| `level { rms }` | about 20 per second while recording |
| `text_ready { raw, text, id, duration_ms, language, at_ms }` | final text of a dictation, before the paste. `id` counts from 1 per run, `duration_ms` is the key-hold time, `language` the settings code (null for auto), `at_ms` the Unix time of the take start |
| `partial { text }` | preview text while recording (published by the live transcript module) |
| `pasted { chars }` | paste done |
| `dropped { reason }` | `too_short`, `cancelled`, `empty`, `hallucination`, `silence` |
| `error { stage, message }` | `microphone`, `transcription`, `paste`, `hotkey`, or a module name |
| `settings_changed` | after `update_settings` |
| `engine { running }` | engine started or stopped |

## Commands

| Command | Args | Returns |
|---|---|---|
| `get_settings` | | `Settings` |
| `update_settings` | `patch` (merge patch) | saved `Settings`; re-registers hotkeys, reconfigures audio, restarts the engine on path change, switches modules. Error: `{ field, message }` (`field` null when no single field is to blame) |
| `get_status` | | `{ version, state, engine_running, last_error, data_dir, modules: [{name, enabled}], microphone: { device, rate, open, silent }, hotkeys_paused }` |
| `list_input_devices` | | device names |
| `list_input_devices_detailed` | | `[{ name, is_default }]` |
| `open_settings` | | opens or focuses the settings window, centred on the monitor under the mouse pointer |
| `module_call` | `module`, `method`, `args` | whatever `Module::command` returns |
| `probe_hotkey` | `combo` | `true` when free or already ours; registers for a moment and releases, takes nothing over |
| `pause_hotkeys`, `resume_hotkeys` | | while the settings window records a new combination; closing the window resumes |

A second start of the exe opens settings. `trispr-flow-lite.exe --quit` ends the running app cleanly. `TFL_WINDOW_POS=x,y` opens the settings window at that position without focus (agent tests).

## Windows

| Label | URL | Created by |
|---|---|---|
| `settings` | `settings/index.html` | `app::open_settings_window`, on demand, destroyed on close |
| `overlay` | `modules/overlay/index.html` | the overlay module |

Vite builds one HTML entry per window (`vite.config.ts`, root `src/`, output `dist/`). The app embeds `dist/` at compile time (`custom-protocol`), so run `npm run build` before `cargo build`.

## Modules

A module is a Cargo feature, a folder, and a run-time switch `modules.<name>.enabled`.

```rust
pub trait Module: Send + Sync {
    fn name(&self) -> &'static str;              // feature, settings key, frontend folder
    fn default_enabled(&self) -> bool;
    fn init(&self, ctx: &ModuleContext) -> Result<(), String>;   // switched on
    fn on_event(&self, ctx: &ModuleContext, event: &Event);      // quick; spawn for slow work
    fn text_stage(&self) -> Option<Duration>;                    // Some(deadline) = text stage
    fn transform_text(&self, ctx: &ModuleContext, text: &str) -> Result<String, String>;
    fn command(&self, ctx: &ModuleContext, method: &str, args: Value) -> Result<Value, String>;
    fn shutdown(&self, ctx: &ModuleContext);                     // switched off or app exit
    fn engine_prompt(&self, ctx: &ModuleContext) -> Option<String>; // words for Whisper's prompt
}
```

All methods except `name` and `default_enabled` have defaults. `ModuleContext` holds `app: Option<AppHandle>` (None in the self-test), `settings`, `bus` and `data_dir`, and three handles (all `None` in unit tests and the self-test):

| Handle | Gives |
|---|---|
| `ctx.pipeline()` | `start_take()`, `stop_take()`, `cancel_take()`, `state()`. `start_take` works only when idle; `stop_take` ends a take started by a module or the toggle key, never a push-to-talk take |
| `ctx.engine()` | `transcribe_background(settings, samples_16k, prompt)`: never starts the engine and never queues; `Err("busy")` while a dictation request waits or runs or another background request is in flight, `Err("engine not running")` when stopped. A dictation that arrives during a background request waits for at most that one request. Also `stop()`, `is_running()`, `is_idle()` |
| `ctx.capture()` | `tap(capacity) -> Receiver<Arc<[f32]>>`: 16 kHz mono frames of about 10 ms, bounded, new frames dropped while full, ends when the receiver is dropped. Frames flow while the stream is open: always in mode A, only during a take in mode B. Without a subscriber the audio callback does no extra work. Also `mic_info()` |

The `Registry` keeps modules in line with their `enabled` setting (`sync` after every settings change) and routes `module_call`. Isolation:

- Events: each enabled module gets its own thread and a queue of 256 events; `publish` never waits for a module. A module's `on_event` may still be running when its `shutdown` is called.
- Text stages: run with their deadline (a miss, an error or an empty result keeps the input text). At most one run per module at a time: while the previous run still works, the stage is skipped. Three missed deadlines in a row skip the stage for the next three dictations.
- Prompt: `engine_prompt` of all enabled modules, joined with a space, goes into the `prompt` field of every dictation request.

Add a module:

1. `src-tauri/src/modules/<name>/mod.rs` with a struct that implements `Module`.
2. `Cargo.toml`: `<name> = []` under `[features]`, add it to `default` if it ships on. A crate the module needs goes in as `optional = true` and into the feature list.
3. `modules/mod.rs`: `#[cfg(feature = "<name>")] pub mod <name>;` and one `v.push(...)` line in `all()`.
4. Frontend: `src/modules/<name>/settings.ts` exporting a `FrontendModule`, one line in `src/modules/index.ts`. A window adds an entry in `vite.config.ts`.
5. Extra Tauri permissions: `src-tauri/capabilities/<name>.json`.

Remove a module: the same steps backwards. `cargo build --no-default-features` must stay green; it is part of the proof of every wave. The settings window mounts only modules that `get_status().modules` reports, so a module removed from the Rust build disappears from the UI even when its frontend folder is still there.

### Wave 2 file ownership

| Agent | Owns | Must not change |
|---|---|---|
| Overlay | `src-tauri/src/modules/overlay/**`, `src/modules/overlay/**` (incl. its CSS), optional `src-tauri/capabilities/overlay.json` | everything else |
| Refinement | `src-tauri/src/modules/refinement/**`, `src/modules/refinement/**`, optional `capabilities/refinement.json`; Cargo.toml only for `optional` crates in its feature | everything else |
| Settings UI | `src/settings/**` (page, `settings.css`) | `src/core/**` (ask the orchestrator for a missing command or type), module folders |

Shared core files (`src-tauri/src/core/**`, `app.rs`, `modules/mod.rs`, `Cargo.toml` structure, `vite.config.ts`, `src/core/**`) change only through the orchestrator.

### Where later modules dock (built in wave 1b)

| Module (wave) | Uses | Notes |
|---|---|---|
| `vad` (3) | `ctx.capture().tap(n)`, `ctx.pipeline().start_take()` / `stop_take()` | Hands-free needs mode A (stream always open); in mode B the tap flows only during a take. |
| `live_transcript` (3) | `tap`, `ctx.engine().transcribe_background(..)`, publish `Event::Partial { text }` | Background requests yield to dictation; expect `Err("busy")` and skip that window. |
| `history` (3) | `on_event(TextReady { id, duration_ms, language, at_ms, .. })`, `pasted`, `data_dir`, `module_call` | Disk work runs on the module's own event thread, never on the pipeline. |
| `vocab` (3) | `Module::engine_prompt`, `on_event(Pasted)` to arm the post-paste window | The prompt is asked before every transcription. |
| `updater` (4) | `ctx.engine().is_idle()` / `stop()`, `ctx.pipeline().state()`, `module_call` | Swap components only while the pipeline is idle and the engine has no request. |

New trait methods always get a default implementation, so existing modules do not change. `ModuleContext` keeps its four public fields; the handles hang off the bus, so module tests that build a context by hand keep compiling.

## Decisions taken in wave 1

- Hotkeys: `tauri-plugin-global-shortcut` 2.4.1 (`global-hotkey` 0.8.0) reports key release. After `WM_HOTKEY` it polls the main key with `GetAsyncKeyState` every 50 ms on a thread that ends with the release. The old app vendored a patch of 0.7.0 (busy loop without sleep, check of the low bit). 0.8.0 sleeps 50 ms per poll upstream (global-hotkey issue 176), so the patch is not needed. Its remaining weakness, `state == 0` instead of testing the high bit, can delay the release by one poll (50 ms), which the grace time covers. No keyboard hook.
- Resampling: own windowed-sinc FIR (Blackman, 8 zero crossings per side, cutoff 0.45 of the lower rate) with one filter per phase of the rational ratio. 48 kHz to 16 kHz is 3:1 decimation, 44.1 kHz uses 160 phases. About 60 lines and no dependency. The old app used linear interpolation without low-pass, which lets content above 8 kHz fold into the speech band. Tests check pass band (1 kHz kept within 1 %) and stop band (12 kHz below 1 % after resampling) for 48 and 44.1 kHz. Effect on recognition is not measured.
- Pre-roll: `Mutex<Recorder>` with a `VecDeque` ring at device rate (M5: a lock and copy per callback is cheap enough). Mode A opens the stream at start and never closes it on its own.
- Audio callback: still one `Mutex` lock per buffer (M5: 2 us median, 0 dropouts); the mono buffer and the take (30 s) are reserved up front, so allocation in the callback is rare. A lock-free ring was not built: the measured cost does not justify the risk. A stream error during a take fails the take ("microphone stopped") instead of transcribing a truncated one. In mode B the take starts before the stream plays, and rate and ring are set before the first callback.
- Engine: port 8231 if free, else any free port. The server binds its port only after the model is loaded; the health check requires whisper-server's own page ("Whisper.cpp Server") and a live child, so another program on the port does not pass. Start, health poll and warm-up run without the lock; a generation counter cancels a start that `stop` overtook. Response format stays `json`: `verbose_json` would name the detected language but costs 35 to 45 ms per request (measured with jfk.wav). One request with 1 s of silence follows before the engine counts as ready, to compile GPU kernels while the user is still speaking. First self-test run on this PC (cold driver shader cache): first request 2.8 s; later runs 0.10 s with the warm-up in place.
- Paste: before Ctrl+V the app waits up to 1 s for Shift, Ctrl, Alt and Win to be released, so a held hotkey modifier does not turn Ctrl+V into Ctrl+Alt+V. Clipboard snapshot keeps every HGLOBAL format (text, HTML, DIB, files), skips GDI handle formats, caps at 64 MB. A snapshot that missed a format (over the cap, a handle format without DIB, a failed read) is marked incomplete and never restored, because restoring empties the clipboard first; the dictated text then stays. All memory for a restore is prepared before the clipboard is emptied. A paste within 350 ms of the last one reuses the pending original instead of snapshotting our own text. If Windows accepts only part of the Ctrl+V input, the held keys are released.
- Cleanup: the old app's working rule (known phrase and take of at most 1200 ms) plus its unused thresholds as one rule: a text of at most 2 words and 12 characters on audio whose loudest 30 ms window is below RMS 0.012 is dropped as silence. The duration is the key-hold time, not the audio length, because the pre-roll would make every take longer than 1200 ms.
