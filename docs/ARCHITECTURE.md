# Architecture

Trispr Flow Lite is a Tauri 2 tray app. Rust does all the work; the frontend is plain TypeScript for the settings window, the overlay and module windows. State of this file: rework waves R4 to R6 (reduction pass, `core::child`, theme and microphone boost, overlay options and move mode, model picker, memory footer, review fixes), version 0.5.0 (R7: overlay quick menu, time-limit cue, Updates with version lists, one row and no version choice since 2026-11-25, init order), 2026-11-24.

## Folders

| Path | Holds | Owner |
|---|---|---|
| `src-tauri/src/main.rs` | Entry: `--selftest <wav>` or the app | core |
| `src-tauri/src/app.rs` | Tauri wiring: tray, single instance, plugins, commands | core |
| `src-tauri/src/selftest.rs` | Headless chain WAV -> engine -> cleanup -> text stages, prints JSON | core |
| `src-tauri/src/core/` | What dictation cannot work without (table below) | core |
| `src-tauri/src/modules/mod.rs` | `Module` trait, `Registry`, the list of compiled modules | core |
| `src-tauri/src/modules/<name>/` | One optional feature | that module |
| `src-tauri/capabilities/` | Tauri permissions, one file per window: `settings.json`, `history.json`, `overlay.json`, `overlay-grid.json` (only the app commands and event calls that window uses, see "Window permissions"), `dialog.json` (settings and History, `dialog:allow-open`); a module with a window adds `<name>.json` | core / module |
| `src/core/` | `ipc.ts` (all commands, the event channel, `pickFolder`/`pickFile`), `types.ts` (mirrors of Rust types), `base.css` (tokens) | core |
| `src/settings/` | Settings window; `rules.ts` holds the fold rule (a module in a fold with its switch in the title always shows its options, disabled and greyed while off; a module with its own section hides its body while off), pure and Node-tested | settings UI |
| `src/modules/<name>/` | Frontend part of a module; `settings.ts` exports its settings section | that module |
| `src/modules/index.ts` | Frontend module list, one line per module | core |
| `src/ui/` | Shared window parts: `mountHeader(host, {title?})` (header A: one row of 40 px with state dot, the level only while listening, the flow of the last dictation with a result tag and short reason, "Avg … · …" on the right; polls nothing), the flow line (`flow.ts`), `theme.ts` (applies `theme` and `accent_color` in every window, derives `--accent-ink` and `--on-accent`), `diff.ts` (the one word diff of history and refinement), `dom.ts` (`h`, `button`, `fold()` disclosure with remembered state, `meter`, `helpMark`), number formats (`metrics.ts`), `footer.ts` (`mountFooter(host)`: three readings (video memory, this app's video memory, app memory; muted label, monospace value) and "Free memory" through `free_memory`; read on window focus, after `dictation_done` and after the button, no timer). `FrontendModule.external` (navigation entry that opens a window, History: amber outline, `--ext`) and `.help` ("?" tooltip) | frontend |

`src-tauri/src/core/`:

| File | Job |
|---|---|
| `mod.rs` | `data_dir()`, `CoreHandles`, and three helpers for core and modules: `Lock::locked()` (a lock that survives a poisoned mutex), `spawn(name, f)` (named thread, `Err` when the OS refuses), `unix_ms()` |
| `child.rs` | What the server children share (whisper-server here, llama-server in refinement, the updater's self-test): `free_port(preferred)` (0: any), `spawn_logged(cmd, log, name)` (hidden, stdin closed, output into the log file, in the Job Object; English error "`<name>` could not start: …"), `log_tail(path)` |
| `settings.rs` | `settings.json`, defaults only here, tolerant load, strict merge-patch update, per-module settings, `edit_module(name, f)` (read, change, save a module's settings under the write lock) |
| `events.rs` | `Event` enum and `EventBus` (synchronous listeners; carries the `CoreHandles` that modules reach through `ModuleContext`) |
| `audio.rs` | cpal capture thread, ring-buffer pre-roll, grace time, resampling to 16 kHz mono, live tap, microphone info |
| `hotkey.rs` | Push-to-talk (press and release), toggle, Esc while recording, probe; all-or-nothing re-registration |
| `engine.rs` | `whisper-server` child: lazy start without holding the lock, port and random request path, health check, warm-up, idle stop, exit watcher, `/inference` request with prompt and a time limit from the audio length, one restart and retry when a dictation request fails, background requests for modules |
| `cleanup.rs` | Tag removal, spacing, capitalisation, hallucination and silence filter |
| `paste.rs` | Clipboard snapshot, text, Ctrl+V, restore after 350 ms; keeps the user's original across quick dictations; restores what was copied even when a format was not |
| `pipeline.rs` | The state machine (pure `Machine`) and its runner (`Pipeline`) |
| `dictation.rs` | The protocol of one take (`Dictation`, `StageTrace`) and the running figures (`Stats`, last 20 dictations) |
| `window.rs` | App windows on demand (settings, module windows): centred on the monitor under the pointer, `TFL_WINDOW_POS` |
| `logging.rs` | File logger `<data>\logs\app.log` |
| `errors.rs` | `io_reason`, `io_message`, `http_reason`: short English causes by error kind for what the user reads |
| `paths.rs` | `normalize` (lexical, no `..`), `check_folder`, `check_file`, `check_settings` (changed engine paths) |
| `platform/windows.rs` | All Win32 of the core: Job Object, hidden console, clipboard, SendInput, foreground window, cursor position (`GetCursorPos`), Documents folder, folder in Explorer, console for the self-test. Exception: the vocabulary learning window keeps its own hook and UI Automation code (see Modules) |
| `platform/stats.rs` | `system_stats` on request: DXGI through its vtable (no `windows` crate in core), GPU memory counters by English name (PDH), process tree (Toolhelp) and private working set (`QueryWorkingSet`). `gpu_adapters()`: hardware adapters with vendor id, LUID, VRAM and driver version |

## The dictation loop

```
Idle --PttDown/Toggle/ExternalStart--> Recording --PttUp/Toggle/ExternalStop/TimeLimit--> Transcribing --text--> [stages] --> Pasting --> Idle
                                       Recording --Cancel (Esc)--> Idle
```

- `pipeline::Machine` is pure: `on(input, with_stage) -> Vec<Action>`. All transitions are tested in `pipeline.rs`. Presses while busy are ignored. Presses shorter than 250 ms are dropped as accidents.
- `pipeline::Pipeline` runs the machine on one thread that blocks on a channel. Slow actions (finish capture, transcribe, text stages, paste) run on short-lived threads that send their result back as an input. If the OS refuses a thread, the failure is sent as that input (an error, or the unrefined text), so the machine never waits forever.
- Esc cancels a take. It is a global hotkey only while the state is Recording, so Esc works normally everywhere else.
- A take ends by itself after `max_take_s` (default 300 s): a forgotten toggle must not record for hours. The limit is audible and visible (0.5.0): the take is marked `limited`, `platform::limit_cue()` plays the system exclamation sound once (`MessageBeep(0x30)`, returns at once, declared by hand in `windows.rs`), and after `pasted` an `Event::Error { stage: "recording", message: LIMIT_NOTE }` carries the note (after `pasted`, which clears the header's last error, so the header and the tray keep it). The take itself is transcribed and pasted like any other; the overlay shows `LIMIT_NOTE` as a neutral "Time limit reached, take pasted", not as "Recording error".
- The key press also warms the engine (`Engine::warm_async`), so the model load overlaps with speaking.
- Text stages run in `stage_order` (lower first; equal keeps the `all()` order): vocabulary (-10) before refinement (0), so the refiner sees corrected words. `Refining` is entered only when at least one enabled stage is not a `silent_stage`; silent stages alone (a word replacement) run while the state stays `Transcribing`. The decision is fixed when the take starts.
- The toggle key ends a take that a module started (hands-free), not only its own. The hands-free controller sees the state change and lets go of the take.
- Short-take rules for module takes: a take started by a module has no key hold, and its length is the detector's (3 s of rustling made a 3.4 s take that Whisper turned into "You"). For these takes the hallucination rule uses the voiced time instead of the hold time: 30 ms windows louder than -40 dBFS that cross zero in under 20 % of samples (voiced speech) count, broadband noise does not. Push-to-talk and toggle keep the key-hold rule unchanged.

## Error texts and paths (R3, 2026-11-23)

- What the user reads (`error` events, `dictation_done.reason`, stage reasons, command errors) is our own English sentence chosen by the kind of error (`io::ErrorKind`, ureq error kind, own error types; `core::errors`). The text of Windows or a library goes only into the log: on this PC it is German ("Das System kann den angegebenen Pfad nicht finden", "os error 10054"). Dictated text still never goes into the log.
- Reviewed in the core (2026-11-23): engine start and its log file (`io_message`), engine requests (`http_reason`; HTTP body, unreadable answer and the server's `error` field only to the log), settings file writes (`io_reason`), microphone open, build and play (cpal text only to the log; "not available" or "could not be opened"), unsupported sample format, `pause_hotkeys`. Already English before: paste and clipboard (own platform sentences), engine path checks, hotkey messages, pipeline thread failures, registry stage reasons. Module texts are the module's job (refinement maps its errors in `failure_reason`, history its file errors).
- `update_settings` refuses a changed `engine_dir` that does not exist or has no `whisper-server.exe`, and a changed `model_path` that does not exist or is not a `.bin` file (`{field, message}`). Null or empty stays allowed (the default); an unchanged value is not checked, so a folder that went away does not block saving something else. Modules check their own fields through `Module::check_settings` (the field comes back as `modules.<name>.<field>`) with `core::paths::check_folder` / `check_file`.
- Paths the core shows (`engine_info`, `get_status().data_dir`, `resolve_path` answers, the engine's chosen paths) are normalised lexically (`paths::normalize`): `…\src-tauri\..\spikes` becomes `…\spikes`. Not `canonicalize`: it needs the path to exist, resolves junctions (the AIHub folders are junctions) and returns the `\\?\` form.
- `engine_info.modules[].state` (`running`, `starting`, `stopped`) comes from the reserved `info()` label `modules::INFO_STATE` ("state"); refinement reports its server.
- Overlay, taskbar and Alt+Tab (checked in code, not on screen): the overlay is built with `skip_taskbar(true)` and `focusable(false)`. In tao 0.37.3 `skip_taskbar` only calls `ITaskbarList::DeleteTab` (no `WS_EX_TOOLWINDOW`); `focusable(false)` sets `WS_EX_NOACTIVATE`, which also keeps a window off the taskbar by default. So the overlay module sets `WS_EX_TOOLWINDOW` (and clears `WS_EX_APPWINDOW`) on its window itself (commit 26cd9ab, `modules/overlay/mod.rs`), which keeps it out of the taskbar and Alt+Tab for good, also after an Explorer restart (a `DeleteTab` is lost then). Not checked on screen. The style call lives in the module, not in `core::platform`; move it there in the reduction pass if a second window needs it. Module windows (settings, history) are normal windows on purpose: taskbar and Alt+Tab.

## Engine failures and self-healing

A graphics driver update resets the GPU under a running `whisper-server` (Vulkan device lost): before R2 the process stayed, every request failed or hung for 120 s, and dictation stayed broken until the app was restarted or the engine sat idle for `engine_idle_timeout_s` (which never happened while the user kept trying). Cases, as tested in `engine.rs` (fake child and fake server):

| Case | Before R2 | Now |
|---|---|---|
| (a) child ends by itself | status kept "running" until the idle stop (up to 300 s); the next dictation found it dead and started a new one, a dictation in flight was lost | the exit watcher (a thread blocked on the process handle, no polling) marks it stopped at once and publishes `engine { running: false }`; the next dictation starts it and counts one restart |
| (b) child alive, port silent or request hangs | each dictation waited 120 s, then failed; the server was reused: broken until restart | the request gives up after 15 s plus the audio length (at most 120 s), the engine restarts once and the same audio is sent again |
| (c) child alive, HTTP error or broken answer | each dictation failed at once, the server was reused: broken until restart | restart once, same audio again |
| (d) child alive, suddenly very slow | up to 120 s per dictation | as (b): given up after the time limit, restart, retry |

Rules: at most one restart per dictation after a failed request (`on_restart` of `Engine::transcribe_with`, the pipeline turns it into `Input::EngineRestarted`). A failed second attempt stops the engine and fails the take with "The speech engine stopped working and could not be restarted. Try again; if it keeps failing, quit and restart Trispr Flow Lite." plus the cause; the state goes back to idle and the next key press starts fresh. A start that fails (setup missing, engine refuses to start) is not retried. `dictation_done.engine_restarts` (restarts this take needed) and `stats.engine_restarts` (since app start) record it. Background requests (live transcript) use the same time limit, never restart and return their error quietly. An empty text is not treated as a failure (silence looks the same). The warm-up request uses the time limit for 1 s of audio (16 s). `--selftest <wav> --kill-engine` ends the engine process hard after its warm-up; the text must still come with one restart.

## No timers at idle

Measured 2026-11-21: 0 CPU cycles over 15 s in mode B. Threads that exist at idle all block:

| Thread | Wakes when |
|---|---|
| audio | a command arrives (mode A: cpal's own callback thread runs every 10 ms) |
| pipeline | an input arrives |
| engine exit watcher (while the engine runs) | the `whisper-server` process ends |
| tray, hotkeys | Windows messages |

Each enabled module has its own event thread; it blocks on its queue.

The one exception, wanted by the owner (2026-11-23): while the overlay's idle marker is on screen the overlay worker looks at the cursor every 250 ms (`LOOK_EVERY`, `next_look` in `modules/overlay/mod.rs`; every look also re-asserts topmost with `pin`) so the marker follows it to another monitor; with the marker hidden there is no timer. Everything else periodic exists only in an active state: the level meter and time limit (50 ms, while Recording), the hotkey release poll of `global-hotkey` (50 ms, while the key is held), the engine health poll (100 ms, while it starts) and the engine idle watcher (sleeps until the idle deadline, exists only while the engine runs).

## Settings

One JSON file `%LOCALAPPDATA%\TrisprFlowLite\settings.json` (`TFL_DATA_DIR` overrides the folder). Defaults live only in `Settings::default()`. Load is tolerant (wrong type: field default; unknown field: dropped; broken file: renamed to `settings.json.bad`). `update_settings` takes a JSON merge patch (RFC 7396) and is strict: a wrong type or a failed validation changes nothing. Order: preview the new values, register changed hotkeys (on failure the old pair comes back), write the file, then take the values into memory. A failed write leaves memory, file and hotkeys at the old values. The write lock is released before the modules are switched (`Registry::sync`, serialised by its own lock): a module may write its own settings in `init` with `SettingsStore::update` (fixed 2026-11-23; before, that deadlocked and the refinement module had to move it to a thread).

| Field | Default | Note |
|---|---|---|
| `hotkey_ptt` | `Ctrl+Alt+D` | hold to talk |
| `hotkey_toggle` | `Ctrl+Alt+Shift+D` | press to start and stop |
| `mic_mode` | `always_open` | `always_open` (A) or `push_to_talk` (B) |
| `preroll_ms` | 1500 | mode A only |
| `grace_ms` | 300 | recording continues after release |
| `input_device` | null | part of the device name; null = Windows default |
| `mic_gain_db` | 0 | microphone boost, whole dB from -12 to +24 (clamped). `audio::apply_gain` on every buffer before ring, take, level and tap, so the meter, the microphone test and Whisper all get it; 0 dB leaves the samples bit for bit. Hard clipping at full scale, counted per take and logged as a warning (linear below full scale, and Whisper gets 16-bit PCM anyway). Changes apply from the next buffer, without reopening the stream |
| `language` | `auto` | Whisper language code |
| `engine_dir`, `model_path` | null | the user's own paths. Resolution (`engine::resolve_paths_with`): env `TFL_ENGINE_DIR`/`TFL_MODEL` (debug and `dev-paths` builds only, `core::dev_env`), this setting, what an enabled module answers through `Module::resolve_path` (the updater's installed components), then the development default (only with the `dev-paths` feature). The first that exists wins; none at all gives "Setup needed" |
| `engine_idle_timeout_s` | 300 | engine stops after this, VRAM returns |
| `autostart` | false | per-user Run entry in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `Trispr Flow Lite` (the name the generated uninstaller removes); follows a moved exe |
| `first_run_done` | false | until true the settings window opens by itself at start (first-run card); |
| `max_take_s` | 300 | longest take, 10 to 3600; 5 minutes is far above a dictation and holds about 58 MB of 48 kHz audio |
| `accent_color` | `#17bedb` | UI accent |
| `theme` | `system` | `system` (follow Windows), `light`, `dark`; any other value is refused. Only the frontend reads it |
| `modules.<name>` | `{ "enabled": … }` | owned by the module; read with `Settings::module_config::<T>(name)` |

The old app uses `Ctrl+Shift+Space` and `Ctrl+Shift+M`. `Ctrl+Alt+Space` was the first choice but is held by another program on the home PC.

## Events

Rust `core::events::Event`, sent to every enabled module (on its own thread, queue of 256, dropped when full) and to the frontend on the channel `tfl:event` (`onAppEvent` in `src/core/ipc.ts`). Serialized with a `type` tag in snake case.

| Event | When |
|---|---|
| `state_changed { state }` | every pipeline transition. `recording` is published before the capture starts (the level meter needs the state), so a subscriber that opens a tap on it cannot miss the start; `tap_take` then delivers the ring that the take begins with |
| `level { rms }` | 40 per second while recording (20 for the microphone test): the loudest 10 ms RMS since the previous event, after the microphone boost |
| `text_ready { text, duration_ms }` | final text of a dictation, before the paste. `duration_ms` is the key-hold time; the rest of the take (raw text, language, id, start time) is in `dictation_done` |
| `dictation_done { … }` | the whole protocol of every take, at its end (pasted, cancelled, dropped, failed), after `pasted`/`dropped`/`error` and before `state_changed(idle)`. Fields (flat): `id` (counts from 1 per run, null without text), `at_ms`, `take_ms`, `language`, `raw` (Whisper), `cleaned` (after the rules), `text` (final), `stages: [{module, outcome, reason?, ms, model?}]` with `outcome` `changed`, `unchanged`, `rejected`, `failed`, `timeout`, `skipped`, `transcribe_ms` (the request alone), `refine_ms` (stages that ran and are not silent), `whisper_model`, `engine_restarts` (engine restarts this take needed, 0 normally), stage `output` (only for `rejected`: the text the stage proposed and discarded; protocol only, never logged), `outcome` `pasted`/`cancelled`/`dropped`/`failed`, `reason` (dropped: `too_short`, `silence`, `hallucination`, `empty`; failed: `<stage>: <message>`), `stats` (as in `get_status`). Texts never go into the log |
| `partial { text }` | preview text while recording (published by the live transcript module) |
| `pasted { target }` | paste done; `target` the window the text went to (HWND as a number, read just before Ctrl+V) |
| `dropped { reason }` | `too_short`, `cancelled`, `empty`, `hallucination`, `silence` |
| `error { stage, message }` | `microphone`, `transcription`, `paste`, `hotkey`, or a module name |
| `settings_changed` | after `update_settings` |
| `engine { running }` | engine started or stopped |
| `tray_changed` | a module's tray entries changed; the tray menu is rebuilt |

## Commands

| Command | Args | Returns |
|---|---|---|
| `get_settings` | | `Settings` |
| `update_settings` | `patch` (merge patch) | saved `Settings`; re-registers hotkeys, reconfigures audio, restarts the engine on path change, switches modules. Error: `{ field, message }` (`field` null when no single field is to blame). Every `modules.<name>` must be an object and its `enabled` a boolean (`field` names the path) |
| `get_status` | | `{ version, state, engine_running, last_error, data_dir, modules: [{name, enabled}], microphone: { silent }, hotkeys_paused, stats: { dictations, avg_transcribe_ms, avg_refine_ms, window }, last }`; `last` is the last `dictation_done` without texts (`raw`/`cleaned` only "same or not", no stage `output`), null before the first take: a window opened later draws the same header; averages over the last `window` (20) dictations, null before the first |
| `list_input_devices_detailed` | | `[{ name, is_default }]` |
| `open_module_window` | `module` | opens or focuses the window of an enabled module (`Module::window`) |
| `system_stats` | | `{ gpu, vram_total_mb, vram_used_mb, vram_app_mb, ram_app_mb, processes: [{pid, name, ram_mb, vram_mb}], ms }`, read once per call. GPU = the hardware adapter with the most dedicated memory; `vram_used_mb` all programs on it; `vram_app_mb` and `ram_app_mb` this app and every process it started (WebView2, engine, refinement). RAM is the private working set. First call in a run about 0.5 s (counter library loads), later about 15 ms. Nothing polls: call it only while a window shows the figures |
| `free_memory` | | the old app's purge: stops the speech engine and, through `Module::free_memory`, the module runtimes (refinement), so their graphics memory is free; the next dictation starts them again (refinement warms up at `Recording`, the engine on the request). Returns the same shape as `system_stats`, read after the stop. While a dictation runs: error "Memory can be freed only while no dictation runs." |
| `engine_info` | | `{ whisper: { version, backend, engine_dir, model, running, port }, modules: [{module, items: [{label, value}]}] }`. `version` comes from the `Module::info` item with the reserved label `whisper.cpp` (`modules::WHISPER_VERSION`; the updater answers it from its components), which is then taken out of `modules`; "unknown" when no module answers (packs carry no version resource, whisper-server has no `--version`); `backend` from the ggml libraries next to the exe (`vulkan`, `cuda`, `cpu`) |
| `export_settings` | `dir` | writes `trispr-flow-lite-settings-<stamp>.json` (the whole settings, vocabulary included) into the folder; returns its path. Network paths refused. Settings window only |
| `import_settings` | `path`, `commit` | reads an export strictly (`settings::read_export`: a JSON object with `hotkey_ptt` and `modules`, every field of the right type, at most 2 MB) and returns `{ summary, skipped, committed }`; `commit` false changes nothing; true applies it through `update_settings` (hotkeys, folders, modules checked as there, one error and nothing changes). `*_dir` / `*_path` values that name nothing on this PC are left out (`skipped`). Settings window only |
| `open_path` | `path` | shows an existing absolute folder in Explorer (`ShellExecuteW` "open" on the folder); anything else is refused, files are never opened |
| `module_call` | `module`, `method`, `args` | whatever `Module::command` returns |
| `probe_hotkey` | `combo` | `true` when free or already ours; registers for a moment and releases, takes nothing over |
| `pause_hotkeys`, `resume_hotkeys` | | while the settings window records a new combination; closing the window resumes |
| `mic_test_start`, `mic_test_stop` | | `level` events without a take (20 per second) while the settings window has the focus; stops when the window closes. In mic mode B the stream opens only for the test |

Folder and file pickers: `tauri-plugin-dialog` 2.8.4, only `open`, only in the settings window and `module-history` (export target); `pickFolder(title?)` and `pickFile(filters?, title?)` in `ipc.ts` return the path or null.

On the first start (`first_run_done` false) the settings window opens by itself. A second start of the exe opens settings. `trispr-flow-lite.exe --quit` ends the running app cleanly. `TFL_WINDOW_POS=x,y` opens the settings window at that position without focus (agent tests).

## Windows

| Label | URL | Created by |
|---|---|---|
| `settings` | `settings/index.html` | `app::open_settings_window` (also at the start while the first run or setup is incomplete), `app::open_settings_at(section)` (`#section` in a new window, event `tfl:goto` to an open one; the page shows Setup instead while setup is incomplete), on demand, destroyed on close |
| `overlay` | `modules/overlay/index.html` | the overlay module |
| `module-<name>` | `modules/<name>/window.html` | `Module::window()`: core adds a tray entry and opens it on demand (`open_module_window`), destroyed on close, centred on the monitor under the pointer, `TFL_WINDOW_POS` as for settings. Each module window has its own capability file (see "Window permissions"; there is no `default.json`) |

Vite builds one HTML entry per window (`vite.config.ts`, root `src/`, output `dist/`); every `src/modules/<name>/window.html` becomes an entry by itself. The app embeds `dist/` at compile time (`custom-protocol`), so run `npm run build` before `cargo build`.

Tray menu: status line, Settings, module windows (title of `Module::window`), the entries of `tray_items`, Quit.

### Window permissions

`build.rs` lists the 15 app commands (`AppManifest::commands`), which makes Tauri check every call of an app command against the window's capability (before, any window could call any command). One capability file per window in `src-tauri/capabilities/` names the `allow-<command>` permissions and `core:event:allow-listen` / `allow-unlisten` (events from Rust); `core:default` is gone, so no window can use the tray, menu, path, app, image or window commands or `emit`.

| Window | Commands |
|---|---|
| `settings` | all 15, plus `dialog:allow-open` |
| `module-history` | `get_settings`, `update_settings`, `get_status`, `system_stats`, `free_memory`, `module_call`, `open_path`, plus `dialog:allow-open` (export folder, import file) |
| `overlay` | `get_settings`, `module_call` |
| `module-overlay-grid` | `module_call` only (and no events) |

`module_call` still reaches every module from every window that has it; narrowing it to the caller's own module is not done. A new command must be added to `COMMANDS` in `build.rs` and to the capabilities of the windows that use it, or every window is refused (`Command <name> not allowed by ACL`). `src-tauri/permissions/autogenerated/` is written by the build from that list; commit it with the list. Proof (isolated instance, 109 checks): every settings section loads and a setting saves, History lists, searches, opens the export folder dialog and writes the file, the overlay previews, enters move mode, drags and a click on the grid ends it, and each window is refused the commands outside its set.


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
    fn free_memory(&self, ctx: &ModuleContext);                  // "Free memory" between dictations: stop what holds graphics memory
    fn engine_prompt(&self, ctx: &ModuleContext) -> Option<String>; // words for Whisper's prompt
    fn stage_order(&self) -> i32;                                   // lower runs first, default 0
    fn init_order(&self) -> i32;                                    // start order in `sync`, default 0; the updater is -10
    fn silent_stage(&self) -> bool;                                 // no Refining state, default false
    fn tray_items(&self, ctx: &ModuleContext) -> Vec<TrayItem>;     // entries for the tray menu
    fn resolve_path(&self, ctx: &ModuleContext, key: &str) -> Option<PathBuf>; // a path this module provides
    fn info(&self, ctx: &ModuleContext) -> Vec<(String, String)>;  // technical facts for engine_info, on demand
    fn model(&self, ctx: &ModuleContext) -> Option<String>;          // a text stage's model file, asked after each run: cheap
    fn stage_detail(&self, ctx: &ModuleContext) -> Option<String>;   // what the stage ran with (preset), after each run: cheap
    fn window(&self) -> Option<WindowSpec>;                          // own window { title, width, height }
    fn check_settings(&self, before: &Value, after: &Value) -> Result<(), (String, String)>; // refuse bad module settings before saving
}
```

A text stage reports more than changed or unchanged through its error text: `Err(modules::rejected_with(reason, output))` (it discarded its own result, e.g. the refinement guard; `output` becomes `StageTrace.output`) and `Err(modules::skipped(reason))` (nothing to do for this text) keep the input like any error and appear as `rejected`/`skipped` with the reason in the protocol; any other error is `failed`, a missed deadline `timeout`.

All methods except `name` and `default_enabled` have defaults. `ModuleContext` holds `app: Option<AppHandle>` (None in the self-test), `settings`, `bus` and `data_dir`, the methods `ctx.resolve_path(key)` (first existing path an enabled module answers), `ctx.engine_prompt()` (the joined prompt every dictation gets, for preview requests) and `ctx.documents_dir()` (Windows Known Folder Documents, follows OneDrive redirection; `<data>\exports` when there is none), and three handles (all `None` in unit tests; the plain self-test has none, `--selftest --live` has all three):

| Handle | Gives |
|---|---|
| `ctx.pipeline()` | `start_take()`, `stop_take()`, `cancel_take()`, `state()`. `start_take` works only when idle; `stop_take` ends a take started by a module or the toggle key, never a push-to-talk take |
| `ctx.engine()` | `transcribe_background(settings, samples_16k, prompt)`: never starts the engine and never queues; `Err("busy")` while a dictation request waits or runs or another background request is in flight, `Err("engine not running")` when stopped. A dictation that arrives during a background request waits for at most that one request. Also `stop()`, `is_running()`, `is_idle()` |
| `ctx.capture()` | `meter(on)`: level without a take (microphone test). `tap_take(capacity)`: like `tap`, but the first frame is what the take already holds, in mode A with the pre-roll (or the ring, when called before the take starts), then the live frames with no gap or overlap (a sequence number under the recorder lock). For the live transcript. `tap(capacity) -> Receiver<Arc<[f32]>>`: 16 kHz mono frames of about 10 ms, bounded, new frames dropped while full, ends when the receiver is dropped. Frames flow while the stream is open: always in mode A, only during a take in mode B. Without a subscriber the audio callback does no extra work. Also `mic_info()` |

The `Registry` keeps modules in line with their `enabled` setting (`sync` after every settings change) and routes `module_call`. Isolation:

- Start order: `sync` starts modules by `init_order`, then `all()` order. A module that asks `ctx.resolve_path` in its `init` (refinement looks for its runtime) only sees a provider that is already on, so the updater, which answers for installed components, has `init_order` -10. Before 0.5.0 it started last: in a build without `dev-paths` an installed runtime was not seen at start (`TFL_REFINE_WAIT` did not preload, "Refinement runtime not found" until the first take). The list order still decides tray entries, windows and equal `stage_order`; `shutdown_all` stops in list order.
- Events: each enabled module gets its own thread and a queue of 256 events; `publish` never waits for a module. A module's `on_event` may still be running when its `shutdown` is called.
- Text stages: run with their deadline (a miss, an error or an empty result keeps the input text). At most one run per module at a time: while the previous run still works, the stage is skipped. Three missed deadlines in a row skip the stage for the next three dictations.
- Prompt: `engine_prompt` of all enabled modules, joined with a space, goes into the `prompt` field of every dictation request.
- Exit: `shutdown_all` first waits up to 1.5 s until every module handled its queued events (History writes the last entry), then calls `shutdown`. `Registry::flush(limit)` does the waiting; the self-test uses it too.
- Tray: `tray_items` of enabled modules appear after Settings and the module windows, before Quit. A click calls the module's `command(method, args)` on a worker thread, then the menu is rebuilt. The menu is also rebuilt on `settings_changed` and `tray_changed` (a module publishes it when its entries change, e.g. hands-free paused elsewhere).

### Modules in this build

Read from the module folders (2026-11-21). Settings keys live under `modules.<name>`; every module also has `enabled`.

| Module | Purpose | Default | Settings keys | Env variables | Test hooks |
|---|---|---|---|---|---|
| `overlay` | Small always-on-top indicator in three styles: `card` (pill and live card), `dot` and `bar` (half-transparent meter without capsule, shrinks while idle). Follows the mouse cursor to its monitor, also during a dictation: one anchor in percent of the work area, the same spot on every monitor; placed on the monitor under the cursor whenever it appears (at the latest at the key press) and checked every 250 ms while a dictation runs and while the idle marker is on screen, otherwise no timer (`core::platform::cursor_position`); `pin` puts it back on top of other topmost windows after every show, placement and look; dot and bar at most half the monitor width. Live text shows whenever Live transcript is on. One webview kept alive, never takes focus | on | `style` (`card`, `dot`, `bar`), `show_idle`, `live_width`, `live_size` (11 to 16 px), `live_color`, `pulse_color` (`#rrggbb`; unset: muted text, accent), `opacity`, `anchor` ({x, y} percent of the work area; the card's anchor is its middle, dot and bar's too) | `TFL_OVERLAY_TEST` enables the test hooks | `get_view`, `settings` (a click on an error: the settings at About, where the last error has its fix; errors take clicks, no drag), `move_mode`, `preview {opacity?, what?}` (settings samples: shows the overlay as it looks while recording, `what: "pulse"` as while refining, until about 1 s after the last call, only between takes; `opacity` 20 to 100 is tried for that sample only and ends with it, saved or not), `inject` (publishes any event as if from the core), `cursor {x, y}` (pretend pointer; only with `TFL_OVERLAY_TEST`) |
| `refinement` | Text stage through a `llama-server` child. Presets of three kinds (`presets.rs`): clean (guard rules of `guard::check`: no translation, rewrite or length outlier, no respelled word: a copy edit), grammar (the same without the spelling rule, so das may become dass) and rewrite (only `guard::sane`: not empty, no thinking, no chat reply, no runaway text); two built-in (Minimal, Copy words); every other preset is the user's own (editable, deletable). Presets an older version imported from the old app stay in the settings as they are (`origin: imported`, the `legacy_seeded` flag is ignored); there is no import and no seeding any more. Protocol: `rejected` with the discarded proposal (`rejected_with`), too short: `skipped`, `detail` = active preset and kind ("Summary (rewrite)"). A broken answer (refused connection, HTTP 5xx, unreadable) restarts the server at its next use; three time-outs in a row too. A failure of an older start cannot stop a newer server. The start is accepted only when our child still lives after the health answer; a changed `engine_idle_timeout_s` reaches the running server. The runtime and model are found through the module's own settings first, then the updater's answer (`resolve_path`). `info` names the llama.cpp build (`llama-server --version`, about 70 ms, cached per exe) and the model | off | `server_dir`, `model_path`, `preset` (id of the active preset), `presets` (own and imported presets), `deadline_ms` (2500, clean and grammar), `rewrite_deadline_ms` (6000) | `TFL_REFINE_DIR`, `TFL_REFINE_PRESET`, `TFL_REFINE_WAIT` (load the model at start) | `module_call refinement` `status`, `state`, `select`, `create {name, prompt, kind}`, `duplicate`, `update`, `delete`, `test` (runs the real chain with 120 s) |
| `vad` | Hands-free: starts a take on speech, ends it after a pause; needs mic mode "Never miss a word" (`always_open`) | off | `sensitivity` (1 to 5) | `TFL_JFK` (scenario tests) | `module_call vad status`, `pause {on}`; detector scenarios in `vad/scenarios.rs`; `--selftest <wav> --live` |
| `history` | Every take from `dictation_done` (also cancelled, dropped, failed, marked) in one file per month (`history\history-2026-11-November.jsonl` under the data folder; the entry's month in UTC; an append goes to its month, a delete or cleanup rewrites or removes only that file), each line DPAPI-encrypted for the Windows account (`dp1:` + base64 of `platform::protect`; a plain line of an older version is rewritten encrypted at the first start, a line that does not decrypt is kept in `<file>.bad-<ms>`; the single `history.jsonl` of older versions is split once at the first start and removed only after all month files are written, on a failure it stays and the next start merges by id; files named `2026-11.jsonl` (first month-file version) are renamed at the start; the newest month is read at the start (about 130 ms for 3,300 lines), the older months one by one in the background, newest first (a year of 40,000 lines: about 1.6 s in a release build on 16 cores, DPAPI costs about 0.2 ms a line, decrypted on up to 8 threads; the window says "reading older months" meanwhile); month files older than the retention are removed at the start and when it changes, nothing is dropped by entry count; the export is plain); own window `module-history` (tray: History, or "Open history" in Settings): list with status (a rejected, failed or late refinement that still pasted the raw text reads "Raw pasted" with the reason; red only when nothing was pasted), refined text against Whisper's original, word diff, steps with times and models; search, copy, delete, clear all, export, "Storage…" (months on disk with size and Delete, Open folder, "Keep dictations for") | on | `export_format` (`md`, `txt`, `json`), `retention_months` (12; 3, 12 or 0 = forever; the select in the Storage panel; an old `max_entries` is ignored) | none | `module_call history list`/`search`, `delete`, `delete_month` (`month`: `YYYY-MM`), `months` (folder, per-month count and bytes), `retention` (`months`, `confirm`: without it a change that would remove months only lists them), `clear`, `export` with `range`, `format`, `with_original`, `tz_offset_min` (`copy` is gone) |
| `vocab` | Terms in Whisper's prompt, correction pairs as a silent stage before refinement, opt-in learning window after a paste | off | `learning`, `terms`, `rules`, `suggestions`, `rejected` | none | `module_call vocab state`, `add_term`, `add_rule`, `accept`, `reject` |
| `live_transcript` | Preview text while recording (`partial` events) through `transcribe_background`, fed by `tap_take` (pre-roll included) with the dictation's prompt; switches itself off on a too slow PC | off | none besides `enabled` | `TFL_JFK`, `TFL_START_DELAY_MS`, `TFL_MIC_MODE`, `TFL_RUNS` (harness) | `pipeline_end_to_end`, `long_take_slides` (ignored, need engine and jfk.wav); `module_call live_transcript status` |
| `updater` | Speech engine, models and refinement runtime from `components/manifest.json` (the engine and the runtime come only with app updates, never from upstream releases): resumable download, sha256, self-test, switch while idle (a failed self-test keeps the active version). Models keep only the active version; the engine and the runtime always follow the build of the manifest (`<models>\<kind>\<id>\<version>\` with `.tfl-tested`, see "Setup, models folder and repair"): there is no version list, no Use, no Delete of versions and no pick of another build. Other tested version folders of an earlier app (0.5 to 0.7.3) stay on disk untouched; nothing lists, uses or deletes them. There is no CUDA pack and no GPU check beyond `requires.vulkan` (the loader file `vulkan-1.dll` must exist). The embedded manifest is the only source (a developer manifest only with `dev-paths`); there is no remote manifest, signature or replay check. Answers `engine_dir`, `model_path` and the refinement keys (`modules.refinement.server_dir`, `.model_path`) through `resolve_path` from `<data>\components\state.json`; nothing a component provides is written into settings (an old value inside `components\` is removed). A runtime whose self-test needs a model and finds none stays pending, not failed, and is tested when a model is there. Never downloads over 200 MB without a click (the setup card, or Download in a model list); a component a module already has (its `resolve_path` answer) counts as external. Tray entries "Check for updates" and, while setup is incomplete, "Download <what is missing> (<size>)" (`setup {open: true}`: opens the settings and starts the setup download). Download errors are plain words (HTTP 404: "not available", other status, no connection, checksum); the full error goes to the log. Frontend channel `tfl:updater`. `status` carries per item `path` and `folder` (where "Open folder" goes) (nothing upstream is looked up: owner 2026-11-25, whisper.cpp and llama.cpp come only with app updates; the GitHub releases check, the llama.cpp install and the week filter are gone). Models are pinned by checksum and not checked online (their URLs name a Hugging Face commit, not a branch). The app's own update (`selfupdate.rs`, `tauri-plugin-updater` 2.14.1 with native TLS, registered in `app.rs` under the `updater` feature; endpoint `https://github.com/Trissilein/Trispr_Flow_Lite/releases/latest/download/latest.json`, public key and `requireSignedVersion` in `tauri.conf.json`): "Check now" (the click and the tray entry) does one request to that endpoint, its only online lookup (`status.app` = `{state: ok|newer|unknown|error, text, version, at}`, `unknown` = no release published yet, `at` = when it ran in ms, `status.version` = this app; the UI shows one row with a chip), nothing at the start or on a timer (test `the_app_update_waits_for_the_click`); `app_install` downloads the signed installer (the plugin verifies the signature against the public key, a signature for another version is refused), checks the cancel flag and then the installer ends this process and restarts the app; refused in a `dev-paths` build and during a dictation; the update to install is the one the last click found (memory only, the UI sends no URL). The plugin's own four commands are granted to no window (no `updater:` permission in `capabilities/`), so only this module can use them. `TFL_UPDATER_ENDPOINT` (a `dev-paths` build, http only in a debug build) replaces the endpoint. Release process: `docs/RELEASING.md`. There is no version management: `status` has no version lists, and `download`, `use` and `delete` take only a model `id`. An old `state.json` (0.4.0 shape, 0.2.0 with `previous`, `opt_in`, `last_sequence`, or 0.5 to 0.7.3 with `chosen[<engine or runtime id>]` = a version picked by hand) loads as it is; the `chosen` entry of an engine or runtime is ignored, so a picked build other than the manifest's is `update` (or `unsafe` below `min_safe_version`) and the next run downloads or switches to the manifest's build (test `a_version_picked_by_hand_falls_back_to_the_manifest_build`); the folder of the other build stays. Frontend: the Updates fold is one row (this app's version, chip, Install and restart, Check now); the module adds, through `FrontendModule.into`, an engine pack line (what is installed, chip `✓ Up to date`, `– Pinned`, `⚠`, Open folder for a folder of the user's) and the Speech model fold to the Engine section, and a runtime pack line and the Refinement model fold to the Refinement section. `info()` answers `whisper.cpp` with the version | on | none besides `enabled` (state in `components\state.json`) | `TFL_MANIFEST` (dev manifest, may use `file://`), `TFL_UPDATER_AUTO=1` (install setup components at start) | `module_call updater status` (with `models`, the picker entries, `app`, `version`), `check`, `app_install`, `setup {open?}` (the setup card: only the missing setup components; it names them, `setup_names`, and the sum it takes; a failed download stays on the card with "Try again"), `cancel`, `download {id}`, `use {id}`, `delete {id}` (an installed model that is not in use, neither picked nor named by a setting or the module's answer: its folder and its download part go first, then the state forgets it, all under the state lock), `source {id}` |

### Overlay: quick menu, card width, idle opacity (0.5.0)

- Quick menu: a right-click on the card (the page asks `module_call overlay menu`) opens a native menu (`tauri::menu`, `overlay/menu.rs`) at the pointer. It is built in Rust from the current settings: Hands-free, Live transcript and Refinement as check items (only for modules in this build), Microphone boost (Off, +6, +12, +18 dB), Move or resize, and Settings and History with the tray's ids (the tray handler opens them; History only while it is on). A native menu is always opaque.
- Whitelist: the overlay webview has only `get_settings` and `module_call` (no `update_settings`). A picked id `overlay:set:<key>=<value>` goes through `menu::pick` before anything is applied: key one of `vad`, `live_transcript`, `refinement` with a boolean, or `mic_gain_db` with one of the four steps; anything else is refused (a test checks that other keys and values never pass). Only then does the patch reach `update_settings` (`app.rs`, `pub(crate)`, no logic change), the same path as the settings window, so modules start and stop and the boost applies.
- Focus and closing: the right-click lands in the WebView2 process, so Windows may refuse the overlay the foreground, and a popup menu then ignores clicks elsewhere and Esc. Two low-level hooks (`WH_MOUSE_LL`, `WH_KEYBOARD_LL`) are set only while the menu is open, on the main thread (its menu loop pumps messages), and removed when it closes: a click outside and Esc close it, and a foreground taken by the menu is given back. No hook runs at any other time. The window keeps `WS_EX_NOACTIVATE`; that focus stays in the app you type in is a static proof, not measured on a desktop.
- Card width: `card_width` (160 to 480 px, clamped on read; unset: fits its text) is set in move mode by dragging either side edge of the plain card, like the live card's width (240 to 800 px). The page tracks the pointer (grip zones of 12 px, `edgeWidth` in `meter.ts`) and sends `module_call overlay width`; `Worker::set_width` clamps, updates the options and places the window again with its centre (`origin`) on the anchor, so a width change never moves the centre and `snap_x` always compares the centre of the width on screen. The width is stored when the pointer is released. There is no native sizing border: with "show window contents while dragging" off it showed only an outline.
- Idle opacity: the whole card fades evenly. The idle card is the `opacity` slider times 0.55 (`CARD_IDLE_SHARE`), never below 20 % (`IDLE_OPACITY`); before 0.5.0 it stayed at 50 % whatever the slider said. An active card stays at 60 % or more. The card is at full opacity while the menu is open or the pointer is on it.
- Time limit note: see "The dictation loop".

Deliberate exception: `modules/vocab/watch.rs` keeps its Win32 code (low-level keyboard hook, UI Automation reads of the focused field). It serves only the learning window, needs the `windows` crate (COM interfaces are not in `windows-sys`), which `--no-default-features` must not pull in, and works on the module's own types. Only the generic part, "which window has the focus", moved to `core::platform::foreground_window`, and the `pasted` event now carries that window. A macOS version of learning would be a second file in the module, next to `watch.rs`.

Add a module:

1. `src-tauri/src/modules/<name>/mod.rs` with a struct that implements `Module`.
2. `Cargo.toml`: `<name> = []` under `[features]`, add it to `default` if it ships on. A crate the module needs goes in as `optional = true` and into the feature list.
3. `modules/mod.rs`: `#[cfg(feature = "<name>")] pub mod <name>;` and one `v.push(...)` line in `all()`.
4. Frontend: `src/modules/<name>/settings.ts` exporting a `FrontendModule`, one line in `src/modules/index.ts`. A window adds an entry in `vite.config.ts`.
5. Extra Tauri permissions: `src-tauri/capabilities/<name>.json`. A window without a capability can call nothing (see "Window permissions").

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
| `vad` (3, built) | `ctx.capture().tap(n)`, `ctx.pipeline().start_take()` / `stop_take()` | Hands-free needs mode A ("Never miss a word", stream always open); in mode B the tap flows only during a take. Tray entry for "Pause hands-free" through `tray_items` (method `pause`, args `{on}`). |
| `live_transcript` (3) | `tap`, `ctx.engine().transcribe_background(..)`, publish `Event::Partial { text }` | Background requests yield to dictation; expect `Err("busy")` and skip that window. |
| `history` (3, built; R2 window) | `on_event(DictationDone(..))` (was `TextReady` plus `Pasted`), `Module::window()`, `data_dir`, `documents_dir()`, `module_call` | Disk work runs on the module's own event thread; the exit flush keeps the last entry. |
| `vocab` (3, built) | `Module::engine_prompt`, `stage_order` -10, `silent_stage`, `on_event(Pasted { target })` to arm the post-paste window | The prompt is asked before every transcription. |
| `updater` (4) | `ctx.engine().is_idle()` / `stop()`, `ctx.pipeline().state()`, `module_call` | Swap components only while the pipeline is idle and the engine has no request. |

New trait methods always get a default implementation, so existing modules do not change. `ModuleContext` keeps its four public fields; the handles hang off the bus, so module tests that build a context by hand keep compiling.

## New in core for wave R2 (2026-11-23)

| Name | Type | Use |
|---|---|---|
| event `dictation_done` | `Dictation` (flat), see Events | History entries and the flow line; one per take, whatever its end |
| `get_status().stats`, `dictation_done.stats` | `Stats { dictations, avg_transcribe_ms, avg_refine_ms, window }` | header strip averages without polling |
| `system_stats` / `systemStats()` | `SystemStats` | VRAM and RAM in the header strip, only while a window shows them |
| `engine_info` / `engineInfo()` | `EngineReport` | "Engine" section |
| `Module::info(ctx) -> Vec<(String, String)>` | trait default empty | technical facts of a module (refinement: Runtime, Model) |
| `Module::model(ctx) -> Option<String>` | trait default None | model name in the stage trace |
| `Module::window() -> Option<WindowSpec { title, width, height }>` | trait default None | own window `module-<name>` from `src/modules/<name>/window.html`, tray entry by core |
| `open_module_window` / `openModuleWindow(name)` | command | open a module window from another window |
| `modules::rejected_with(reason, output)`, `modules::skipped(reason)` | `String` for `Err` of `transform_text` | stage outcome `rejected` / `skipped` |
| `pickFolder(title?)`, `pickFile(filters?, title?)`, `openPath(path)` | `ipc.ts` | folder and file dialog (settings window), folder in Explorer |
| `core::platform::cursor_position()` | `Option<(i32, i32)>` physical px | cheap pointer position for modules (overlay) |
| `FrontendModule.order`, `.section` | `number`, settings section id | place in the settings navigation; `placement` is gone |

## New in core for wave R2, part 2 (2026-11-23)

| Name | Type | Use |
|---|---|---|
| `dictation_done.engine_restarts` | `u32` | engine restarts this take needed (failed request or engine had ended); 0 normally. Flow line: mark the Whisper step |
| `StageTrace.output` | `Option<String>` | for `rejected` only: the discarded proposal |
| `StageTrace.detail`, `Module::stage_detail(ctx) -> Option<String>` | trait default None | what a stage ran with; refinement: "Summary (rewrite)" |
| `update_settings` releases the settings write lock before `Registry::sync` | behaviour | `init` may call `ctx.settings.update` |
| `modules::rejected_with(reason, output)` | `String` for `Err` | rejected with the discarded text |
| `modules::WHISPER_VERSION` (`"whisper.cpp"`) | reserved `info()` label | fills `engine_info.whisper.version` |
| `Engine::transcribe_with(settings, samples, prompt, on_restart)` | self-healing request | the pipeline uses it; `transcribe` = without callback |
| `engine::request_timeout(samples)` | `Duration` | 15 s plus audio, at most 120 s |
| `platform::process_exit(&Child)` | `Option<ProcessExit>`, `wait()` blocks | wait for a child's end on another thread |

## Changed in core for wave R4a (reduction, 2026-11-23)

New, for core and modules: `core::Lock` (`.locked()`), `core::spawn`, `core::unix_ms`, `core::child` (`free_port`, `owns_port`, `health_ok`, `spawn_logged`, `log_tail`), `SettingsStore::edit_module`, `engine::post_inference` (one `/inference` request; the updater's self-test uses it), `platform::gpu_adapters` (for `system_stats`; the `windows` crate lost `Win32_Graphics_Dxgi`). Settings `theme` and `mic_gain_db` (`Capture::set_gain_db`, `audio::apply_gain`).

Gone (no caller; the full build reported them as dead once the per-item `allow(dead_code)` lines were replaced by one crate-level allow for builds without all modules): `Capture::tap_closable` and `TapCloser`, `modules::rejected` (use `rejected_with`), `HotkeyEvent` (hotkeys send pipeline inputs), `logging::init`'s echo flag. Test-only now: `TextStages::run`, `Recorder::new`/`ring_len`. Pipeline inputs with a time are tuple variants (`Input::PttDown(at_ms)`). `get_status`, `engine_info` and `list_input_devices_detailed` answer the same JSON built with `json!`.

## Model picker (R4b, 2026-11-23)

The Engine section starts with one dropdown per kind of model: speech (`model_path`) and refinement (`modules.refinement.model_path`). The catalog is `components/manifest.json`: a component with `choice: {name, note}` is one model of the group named by the one setting it provides; the first in the manifest is the default (large-v3 turbo, Qwen3.5 4B). Every entry is pinned by size and sha256 like any component (`manifest::validate`); a new model is a new entry, nothing else.

- `state.json` `chosen` (setting -> id) holds the pick. `needed()` is true only for the picked model of a group (none picked: the default), so check, setup download and module downloads never fetch the others.
- `download {id}`: only on the click, only that model (`Job::Fetch`, the same `prepare`: resume, sha256, redirect rules). A downloaded model that is not picked is activated without touching settings (`install::activate(.., write = false)`) and without waiting for idle.
- `use {id}`: an installed model, or the default from anywhere. Speech: the updater's `resolve_path` answers the picked model, `Engine::ensure_running` sees new paths and restarts at the next dictation; an idle engine is stopped at once. Refinement: the updater's `resolve_path` answers the picked model for `modules.refinement.model_path` too, nothing is written (an own existing file wins); a refinement pick needs only an idle pipeline, it does not stop the speech engine. llama-server restarts at its next use (paths changed). `settings_changed` follows, so windows read the engine facts again.
- The user's own path (Advanced, or `modules.refinement.model_path` outside the components folder) wins over the pick; the picker says so (`own`).
- `source {id}` opens the model's page in the browser (`core::platform::open_url`, https only; a Hugging Face `resolve` link becomes its `blob` page, which shows size and checksum instead of starting a download).
- Frontend: `src/modules/updater/models.ts`, placed by `FrontendModule.mountTop` (a card at the top of the section the module docks into).
- Known gap: with refinement switched off, the dev default Qwen3.5 4B is shown as "Not downloaded" (only an enabled module answers `resolve_path`).

## Data-loss guardrails (2026-11-27)

An upgrade through the installer's reinstall page ran the OLD uninstaller with its window; the box "Also remove my history, settings and downloaded models" was ticked and the data was deleted for good (`rd /s` in `NSIS_HOOK_POSTUNINSTALL`, `RmDir /r` in Tauri's template). Six measures; the proofs are the tests named here.

1. **Reinstall page** (`installer/installer.nsi`, template change 3): the old uninstaller always gets ` /UPDATE /P`, so it shows no page and keeps data, shortcuts and the Run entry. `tools/check-installer.mjs` (npm `test:installer`, part of `npm test`) reads the template as text.
2. **Uninstall "remove my data"** (template change 4 and `NSIS_HOOK_POSTUNINSTALL`): the folders go to the Recycle Bin, not away. One hidden PowerShell call (`nsExec`, no window) uses VisualBasic's `FileSystem.DeleteDirectory(..., 'OnlyErrorDialogs', 'SendToRecycleBin')`, which is `SHFileOperation` with `FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT`. `SHFileOperationW` through `System::Call` was not used: its structure (packed in a 32-bit NSIS process) cannot be tested without running an installer, while the PowerShell text was run against a scratch profile (and `check-installer.mjs` runs the same text against an empty one on every `npm test`). Order: `settings.json`, `history\`, the data folder, `<data>.backup`, the two WebView folders; `settings.json` and `history\` are their own items so they reach the Bin even when the rest is bigger than the Bin allows. **Junctions:** a folder moves to the Recycle Bin as one item, so a junction inside it moves as a link and its target is untouched (tested 2026-11-27: a model store behind a junction survived, and the link sits in the Bin). When Windows deletes for good instead (Bin off for the drive, item bigger than the Bin) the shell removes a junction as a link, not its target; that case was not tested. The `$UpdateMode` gate and the box stay.
3. **Backup** (`core/guard.rs`): `<data>.backup\<UTC stamp>\settings.json` and `history\*`, a `sig.txt` (names, sizes, times) to skip a run without a change, newest 5 kept plus the fullest (so five starts after a wipe cannot push out the last good copy). Called by `app::setup` first (before `SettingsStore::load` rewrites anything), at the start of `setup_in` (`--setup`) and of `Job::Repair`. A failure is only logged. Tests: `guard::tests::*` (copy is byte-identical and outside the data folder, the 6th run drops the oldest, the fullest stays).
4. **`--setup` and settings.json** (`updater::setup_in`): the app holds `<data>\app.lock` open without sharing (`guard::hold`, taken in `app::setup`); `--setup` sees it (`guard::app_running`), prints "Close Trispr Flow Lite or choose the folder in Setup." and does nothing (exit 1). Otherwise its settings are read-only (`SettingsStore::read_only`, no tidy-up write) and the one changed setting, `modules.updater.models_dir`, is merged into the file (`settings::patch_file`: unknown keys stay, a file that is not a JSON object is never overwritten, a missing file is created holding only that key, not the defaults). Test: `updater::tests::setup_writes_only_the_models_folder_and_never_under_a_running_app`. The lock belongs to the data folder, not to the single-instance mutex (which needs the app identifier and ignores `TFL_DATA_DIR`).
5. **History self-heal** (`history/store.rs`, `Store::heal`): a write that finds the folder missing creates it and rewrites every month that is in memory; the log says "history folder vanished, rewritten". Older months still in the background backlog are not in memory and come back only from the backup. Test: `a_vanished_history_folder_is_rewritten_with_every_month`.
6. **Export and import**: settings (commands above; `settings.rs`: `export_to`, `read_export`, `drop_missing_paths`; frontend `src/settings/transfer.ts`, in About) and history (`module_call history import {path, commit}`, `export::parse`, `Store::import`: merge by (`at_ms`, `text`), new ids, month files written before memory changes, entries older than the retention left out because the next start would delete them). The History window may use the open dialog (it already did for the export folder). Tests: `settings::tests::an_export_reads_back_the_same_and_a_broken_file_is_refused`, `history::tests::an_export_comes_back_by_import_and_a_broken_file_changes_nothing`, `store::tests::import_*`.

## Setup, models folder and repair (2026-11-27)

Owner decisions: `.agents/SETUP-BRIEF.md`. The tool is never broken beyond rescue: whatever the user clicks away, setup can be finished later.

- **Folders.** `<models>` is `modules.updater.models_dir` (a module setting; none = `<data>\components`). Inside it one subfolder per kind, then `<id>\<version>\`: `speech-engine\whisper-vulkan\1.9.5\`, `speech-models\whisper-model-large-v3-turbo\1\`, `refinement-runtime\llama-server-vulkan\b12569\`, `refinement-models\refine-model-qwen3.5-4b\1\`, and `downloads\` (resumable `.part` files, same drive as the target so the move is a rename). The kind comes from the id prefix (`install::kind`; a new kind of component needs its prefix there). `state.json` always stays in `<data>\components\`. A folder the app did not make is never written into, only read.
- **Older installs keep working.** Versions an older app put at `<data>\components\<id>\<version>\` stay where they are and stay valid while the default folder is in use (`Layout::version_dir` prefers an existing old folder when `root` is the default; test `components_of_older_apps_stay_in_use`, and `--setup` against such a layout downloads nothing). `state.json` gained `found` (an old file loads as it is). No migration, no move.
- **Probe** (`probe.rs`). A chosen folder is searched at most 4 levels deep and 100,000 files, on a local drive only (`paths::is_network`, `platform::remote_drive` = `GetDriveTypeW` for mapped drives; no link is followed into a folder). A model matches by size first, then sha256, whatever its name; a pack (engine, runtime) matches when one folder holds every file of `contents` (size and sha256, under the manifest's names). A match is used in place: `state.found[id]` = the file or folder, plus an `active` entry; `install::provided` and `active_dir` answer the found path. Delete of a found model only takes it off the list; `install::discard` and "Check and repair" never delete outside our own folders.
- **Changing the folder** (`Job::Folder(dir, apply)`, `module_call updater look {dir}` = look only, `folder {dir}` = use it, empty = the default folder): `look` stores the answer in `status.probe` (found, missing, size to download) and changes nothing. `folder` creates the folder, saves `models_dir` (the default folder = no setting), forgets components that live elsewhere (their files stay; log line "left in place"), takes the probe matches in place, and the next Setup run downloads only what is missing there. The old folder is never touched. A folder inside the app's data folder is refused (uninstall "remove my data" deletes that folder; a chosen folder outside it is never deleted).
- **Setup page.** Shown in the navigation only while `status.setup_needed`: the core check (engine exe and speech model exist) fails, or a component the plan needs is `missing`, `pending`, `failed`, `unavailable` or `blocked` (refinement runtime and model count only while refinement is on). `Take::Setup` (the Download click, `--setup`, the repair run) takes every missing needed component, any size; the card names them and their sum. The window listens to `tfl:updater`: the page goes when setup is complete and is back when something goes missing. The settings open on Setup at the start while the core check fails (`app.rs`; with refinement incomplete only the tab and the tray entry show it).
- **Check and repair** (`Job::Repair`, `module_call updater repair`; About and Setup page, also while Setup is hidden). For every installed component: size and sha256 of every file against the manifest (`install::verify`), then its self-test (`install::run_test`, with a model when one exists). What fails is forgotten (`install::discard`: our folder is deleted, a file of the user's stays) and the run downloads and self-tests it again; the cause stays on screen with "Open log folder". It never touches settings, history or vocabulary; refused while a dictation runs.
- **`--setup [--dir <folder>]`** (`updater::setup_cli`, called from `main.rs` before any Tauri code, so no window and no single-instance hand-over): loads the settings, runs `Job::Folder(dir, true)` when a folder is given, then `Job::Setup`; prints one line per step on stdout (`Speech model 35 %` in steps of 5 %, `Testing …`, `Found … existing file(s)`, `Error: <cause in plain words>`, `Setup complete.`); exit code 0 when complete, 1 otherwise. A windows-subsystem exe can print when the parent gives it a pipe (NSIS `nsExec` does). The same `run`, `prepare`, `activate_pending` as the app uses; the self-tests run too.
- **Log.** Every component action is one line in `logs\app.log` with source and target: `downloaded <url> -> <part> (<n> bytes, sha256 ok)`, `unpacked into <folder>`, `found existing <path> (size and sha256 match)`, `<path> is not used any more (left in place)`, `removed <folder>`, `checked (<folder>), files and self-test ok`, `failed the check (<cause>); fetching it again`, `self-test ok/failed`, `active`. A failed checksum logs expected and got.
- **Installer** (`src-tauri/installer-hooks.nsh`). The hooks file is included above Tauri's pages, so the page "Models folder" (text field with `%LOCALAPPDATA%\TrisprFlowLite\components` filled in, Browse button) is the first page; a passive (self-update) install skips it. `NSIS_HOOK_POSTINSTALL` runs `"$INSTDIR\trispr-flow-lite.exe" --setup [--dir "<folder>"]` through `nsExec::ExecToLog` (no window, the lines land in the details view); the default folder is passed as no `--dir`, so a folder chosen in the app earlier is not undone. A non-zero exit only prints "The app finishes it from its Setup page"; the installation never fails on it. A silent install takes `/MODELSDIR=<folder>`. Uninstall "remove my data" moves `%LOCALAPPDATA%\TrisprFlowLite`, its `.backup` and the WebView folders to the Recycle Bin (see "Data-loss guardrails"); a models folder the user chose lies outside it.
- Frontend: `storageCard` (models folder row with the folder dialog, the probe result with "Use this folder", "Check and repair", last outcome, "Open log folder") in `src/modules/updater/settings.ts`, on the Setup page and in About (`FrontendModule.into.about`); `FrontendModule.mountSetup(host, onNeeded)`; `Shell.show(id, on)` hides a tab.
- Tests: `probe::tests`, `components_of_older_apps_stay_in_use`, `a_folder_of_the_user_is_probed_and_used_in_place`, `repair_forgets_what_fails_and_keeps_the_users_files`, `progress_lines_for_the_installer`. Not covered by a test: the NSIS page and the live details view (proved by compiling the generated installer script and a harness, see CHANGELOG).

## Overlay look (R4, 2026-11-23)

- Anchor: the stored position is one spot in percent of a monitor's work area, and the point that sits there is the **middle** of the overlay. The card grows to both sides around it, so near the centre line it snaps to the centre. The page drags the window itself (pointer capture, `module_call overlay drag` at most once a frame; the worker sets the position from the cursor), not Windows' move loop, which showed only an outline with "Show window contents while dragging" off. Each step is held on the centre line while the cursor is within `SNAP_PCT` of it (`snap_x`), and the drop is stored at once. It is the only place the anchor is written: a window move by the system (monitor asleep or unplugged, resolution or DPI change, RDP) is not the user and changes nothing, and `drag` does nothing unless the overlay is interactive (a take that starts mid-drag ends the drag). The live card's width is stored when move mode ends. The monitor list is read again when a drag starts. Move mode shows a grid window (`module-overlay-grid`: the same page, CSS only; the `module-` label gives it the default capability) over the work area of the overlay's monitor: no focus, topmost under the overlay, moved with it to another monitor, destroyed with the mode. Its pink line sits at 50 % of the work area, the column `snap_x` uses; a click on the grid ends move mode. Move mode stays open after a drop until Done or that click.
- Opacity: one `opacity` for all styles (20 to 100 %). The idle marker is fixed at 20 % whatever it says; the card is never below 60 % active and 50 % idle (`view.rs`).
- Look keys under `modules.overlay`: `live_size`, `live_color` (live text under dot and bar, shown in the settings only while Live transcript is on), `pulse_color` (dot and bar while refining). They are read by the overlay page itself, not by Rust: `loadLook()` in `src/modules/overlay/main.ts` sets the CSS variables `--live-size`, `--live-color`, `--live-w`, `--pulse` from `getSettings()` on `settings_changed`.
- `applyLook(settings)` (`src/ui/theme.ts`) is also called in the overlay window: theme (`data-theme`) and accent colour are the same as in the settings window. `overlay.css` uses the shared tokens (`--line`, `--s*`).
- Pulse and working dot run on the Web Animations API: they move when Windows has "Animation effects" off (Chromium then reports reduced motion and `base.css` kills CSS animations); under reduced motion the pulse fades only. No `requestAnimationFrame` loop for them; the level meter keeps its frame loop only while it moves.
- Idle marker follows the cursor: see "No timers at idle" (one look per second, only while the marker is shown).

## Refinement guard

`modules/refinement/guard.rs` decides whether the model's answer may replace the raw text. Two kinds of preset: a clean preset goes through `guard::check` (below); a rewrite preset (summary, task list, prompt) only through `guard::sane` (not empty, no thinking, no chat reply to the speaker, no runaway text), because a summary breaks every clean rule by design, and it waits up to `rewrite_deadline_ms` (6 s) instead of 2.5 s. Clean counts: the answer must keep 45 to 130 % of the words, bring in at most 20 % new words, and not shift the share of English function words by more than 15 % (catches a translated sentence). `guard::meaning()` checks word for word what carries the sense: negations, numbers, names, nouns and identifiers, and the form of address ("sie" must not become "Sie"); words inside a spoken self-correction ("nein warte", "ich meine") may go. `guard::respelled` (R5): a spoken word swapped for a look-alike (edit distance at most half the length: "refinen" to "refinieren", "bittere" to "bittre", "forwarde" to "fordere") is discarded as "result changes the spelling of a spoken word", also when the model moved, added or dropped words around it (it compares the words, not their places: an input word missing from the answer against an answer word missing from the input); a clean preset removes words, it does not correct them, and such corrections hit English words in German sentences. An unlike word ("wollte" to "möchte"), numbers and take-backs stay allowed. Measured on the 80 stored M10 answers: accepted 68 before and after. Known limits: the counts ignore word order; a respell of a hyphenated word is not seen by `respelled` (its parts are checked by `meaning`), and a dropped word that happens to look like an unrelated added word is rejected as a swap too (the raw text wins); a digit that becomes a number word is rejected; a noun at the start of a sentence is not protected (German capitalises every first word).

## Notes from the module agents

- Hands-free (`vad`) runs its worker only while the module is on and the mic mode is "Never miss a word" (`always_open`); in mode B ("Start on key press", `push_to_talk`) no frames flow between takes.
- History keeps a dictation whose line could not be written in memory and in a `pending` queue; the next dictation writes the waiting lines first, a delete or clear rewrites the file. The History section shows a notice while lines wait.

## Hands-free notes (wave 3, from the VAD agent, not built)

- `whisper-server --vad` needs a Silero model file (`--vad-model`) and works only on finished takes; it cannot start or end a take.
- The energy detector splits sentences at their pauses once the background noise is above about -40 dBFS.

## Build features and installer

| Feature | In `default` | What it does |
|---|---|---|
| `overlay`, `refinement`, `vad`, `history`, `vocab`, `live_transcript`, `updater` | yes | one module each |
| `dev-paths` | no (since 2026-11-25; `npm run app` and the `npm run check` clippy and test runs add it) | the build PC's paths (`spikes/rt195/vulkan`, `D:\GIT\whisper.cpp\models\...`, `spikes/llama/...`) as the last fallback |

`npm run bundle` builds the NSIS installer without `dev-paths` (all modules on) and copies it to `out\` (build intermediate: `src-tauri/target/installer/release/bundle/nsis/`), English, WebView2 through the download bootstrapper (Windows 11 has the runtime; the embedded bootstrapper of T14 needs a download at bundle time and is left for CI). No engine or model is inside; the updater fetches them.

Install mode is `both` (`tauri.conf.json`, NSIS `installMode`; Tauri uses NSIS MultiUser with `RequestExecutionLevel highest`):

| | Administrator account | Standard account |
|---|---|---|
| Start | one UAC prompt at the start of setup | no prompt |
| Mode page | shown; "all users" preselected | skipped, current user |
| All users | `C:\Program Files\Trispr Flow Lite`, registry in `HKLM`, shortcuts for all users | not possible |
| Current user | `%LOCALAPPDATA%\Programs\Trispr Flow Lite`, registry in `HKCU` | same |

- A previous install decides the preselection on the next run (value `CurrentUser` under the uninstall key). The folder page always follows; the user may pick any folder.
- The exe is always `$INSTDIR\trispr-flow-lite.exe` (the root, no sub-folder); next to it only `uninstall.exe`. Settings, logs, history, components and models live in `%LOCALAPPDATA%\TrisprFlowLite` per user, the WebView2 profile in `%LOCALAPPDATA%\com.trispr.flow.lite` (Tauri default). The app never writes next to the exe, which Program Files forbids.
- Autostart (a setting with no switch in the UI) is a per-user `HKCU\...\Run` entry that holds the quoted path of the running exe, so it stays correct per user in both modes. The uninstaller deletes that value for the user who runs it; other users keep a dangling entry that does nothing.
- The uninstaller finds its mode in the registry (`HKLM` or `HKCU`) and removes the exe, `uninstall.exe`, shortcuts and its own key. The confirm page has a box "Also remove my history, settings and downloaded models (not a folder you chose)", off by default; a silent (`/S`), passive or update run never sets it, so data is kept (a reinstall keeps the learned vocabulary). Ticked, `src-tauri/installer-hooks.nsh` (`NSIS_HOOK_POSTUNINSTALL`) moves `%LOCALAPPDATA%\TrisprFlowLite`, `TrisprFlowLite.backup` and the WebView profile `%LOCALAPPDATA%\com.trispr.flow.lite` to the Recycle Bin (Tauri's own `RmDir /r` lines are gone from the template); never other users' data. The reinstall page of the template always runs the old uninstaller with `/UPDATE /P`. The box text lives in `src-tauri/installer-english.nsh`, a full copy of Tauri's English strings (a custom language file replaces the built-in one) with one changed line. Built, not run: the installer test is the owner's last step.
- Single instance is per Windows session; `--quit` ends only the instance of the calling session. Two users logged in at once each run their own copy.
- Consequence: an app self-update (updater module, `selfupdate.rs`; the passive NSIS installer, the same mode as the install) under Program Files needs elevation each time; component updates (engine, model) go to the data folder and need none.

## Decisions taken in wave 1

- Hotkey text (checked 2026-11-23, test `letters_register_the_virtual_key_of_their_character`): `global-hotkey` 0.8.0 parses a letter "Y" to `Code::KeyY` and registers `VK_Y`. Windows gives virtual keys by the active layout, so `VK_Y` is the key that types "y" (German QWERTZ: bottom left, where QWERTY has Z); the test proves it end to end (after registering "Ctrl+Alt+Y", Windows refuses `VK_Y` with these modifiers and still grants `VK_Z`). So the frontend must store the character of the layout (`event.key`, upper case), never the physical position (`event.code`). Letters and digits follow the layout; `Equal`, `Comma`, `Minus`, `Period` map to `VK_OEM_PLUS`/`_COMMA`/`_MINUS`/`_PERIOD`, which Windows defines as those characters on every layout; `Semicolon`, `Slash`, `Backquote`, `BracketLeft`, `Backslash`, `BracketRight`, `Quote` map to `VK_OEM_1` to `_7`, which are different keys per layout (German: Ü, #, Ö, ß, ^, ´, Ä), so the frontend refuses them; `IntlBackslash` (`<`) is not in the library's table; `NumpadEqual` is mapped to `VK_E` by mistake (library bug) and is refused.
- Hotkeys: `tauri-plugin-global-shortcut` 2.4.1 (`global-hotkey` 0.8.0) reports key release. After `WM_HOTKEY` it polls the main key with `GetAsyncKeyState` every 50 ms on a thread that ends with the release. The old app vendored a patch of 0.7.0 (busy loop without sleep, check of the low bit). 0.8.0 sleeps 50 ms per poll upstream (global-hotkey issue 176), so the patch is not needed. Its remaining weakness, `state == 0` instead of testing the high bit, can delay the release by one poll (50 ms), which the grace time covers. No keyboard hook.
- Resampling: own windowed-sinc FIR (Blackman, 8 zero crossings per side, cutoff 0.45 of the lower rate) with one filter per phase of the rational ratio. 48 kHz to 16 kHz is 3:1 decimation, 44.1 kHz uses 160 phases. About 60 lines and no dependency. The old app used linear interpolation without low-pass, which lets content above 8 kHz fold into the speech band. Tests check pass band (1 kHz kept within 1 %) and stop band (12 kHz below 1 % after resampling) for 48 and 44.1 kHz. Effect on recognition is not measured.
- Pre-roll: `Mutex<Recorder>` with a `VecDeque` ring at device rate (M5: a lock and copy per callback is cheap enough). Mode A opens the stream at start and never closes it on its own.
- Audio callback: still one `Mutex` lock per buffer (M5: 2 us median, 0 dropouts); the mono buffer and the take (30 s) are reserved up front, so allocation in the callback is rare. A lock-free ring was not built: the measured cost does not justify the risk. A stream error during a take fails the take ("microphone stopped") instead of transcribing a truncated one. In mode B the take starts before the stream plays, and rate and ring are set before the first callback.
- Engine: port 8231 if free, else any free port. `--request-path /<128 random bits>` (new per start, `platform::random_token`) moves the page, `/inference`, `/load` and `/health` below a path only we know (checked with the real binary: the old URLs answer 404); `Engine::ensure_running` returns the base URL `http://127.0.0.1:<port>/<path>`, which the probe, `post_inference` and the updater's self-test use. The server binds its port only after the model is loaded; the health check requires a live child that is the only listener on the port (`child::owns_port`, `platform::tcp_listeners` = `GetExtendedTcpTable` listener table: a program that bound the port first gets not even the probe request) and whisper-server's own page ("Whisper.cpp Server"). Refinement (`wait_started`) and the updater self-tests use the same check; IPv6 listeners are not looked at (a connection to 127.0.0.1 never reaches them unless dual-stack, which Windows resolves to the more specific IPv4 listener). Start, health poll and warm-up run without the lock; a generation counter cancels a start that `stop` overtook. Response format stays `json`: `verbose_json` would name the detected language but costs 35 to 45 ms per request (measured with jfk.wav). One request with 1 s of silence follows before the engine counts as ready, to compile GPU kernels while the user is still speaking. First self-test run on this PC (cold driver shader cache): first request 2.8 s; later runs 0.10 s with the warm-up in place.
- Paste: before Ctrl+V the app waits up to 1 s for Shift, Ctrl, Alt and Win to be released, so a held hotkey modifier does not turn Ctrl+V into Ctrl+Alt+V. Clipboard snapshot keeps every HGLOBAL format (text, HTML, DIB, DIBV5, PNG, files), skips GDI handle formats (bitmap and palette are not missing when a DIB was copied), caps at 64 MB, and never copies OLE's `DataObject` and `Ole Private Data`. Every format it could not copy is recorded in `missing` with a reason (`handle`, `null`, `size`, `lock`): Explorer's delay-rendered formats typically return NULL. The restore puts back what was copied even when `missing` is not empty (a copied file or path keeps its `CF_HDROP` and text); only a snapshot that errored or copied nothing leaves the dictated text on the clipboard. The restore retries up to 3 s while another app holds the clipboard, a newer paste cancels an older restore. The log (DEBUG) has `snapshot: N listed, M copied, missing [id "Name": reason]` and the outcome (`restored N formats`, `restore skipped: newer paste`, `restore failed`), a partial restore is INFO; ids and names, never content. All memory for a restore is prepared before the clipboard is emptied. The dictated text carries the formats `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory` (DWORD 0) and `CanUploadToCloudClipboard` (DWORD 0), so Win+V history, Cloud Clipboard and clipboard managers skip it (read back by the ignored test `clipboard_text_carries_the_do_not_record_formats`); a restored original keeps exactly its own formats. A paste within 350 ms of the last one reuses the pending original instead of snapshotting our own text. If Windows accepts only part of the Ctrl+V input, the held keys are released.
- Cleanup: the old app's working rule (known phrase and take of at most 1200 ms) plus its unused thresholds as one rule: a text of at most 2 words and 12 characters on audio whose loudest 30 ms window is below RMS 0.012 is dropped as silence. The duration is the key-hold time, not the audio length, because the pre-roll would make every take longer than 1200 ms.
