# Development

Windows only for now. All commands run from the repository root unless noted.

## Toolchain

- Rust 1.100.0, pinned in `rust-toolchain.toml` (rustup installs it on first use, with `rustfmt` and `clippy`).
- Node 24.11.1, pinned in `.nvmrc`; npm packages pinned exactly in `package.json`, lockfile committed.
- WebView2 runtime (part of Windows 11).

```
npm install
```

## Build

The app embeds the built frontend (`dist/`) at compile time, so the frontend is built first.

| What | Command |
|---|---|
| Frontend | `npm run build` |
| App, release | `npm run app` (same as `npm run build` then `cargo build --manifest-path src-tauri/Cargo.toml --release -j 4`), then `out\trispr-flow-lite-dev.exe` |
| Installer (NSIS, all users or current user, without `dev-paths`) | `npm run bundle` → `out\Trispr Flow Lite_<version>_x64-setup.exe` (about 8 MB with the engine); with `TFL_DIST_DIR` set, also `<TFL_DIST_DIR>\<version>\` with `SHA256.txt`, older version folders there are removed |
| Speech engine for the installer | `node tools/fetch-engine.mjs` (runs by itself before `npm run bundle`) |

The installer ships the speech engine (since 0.8.0). `tools/fetch-engine.mjs` downloads the engine zip of the release named in `components/manifest.json`, checks size and sha256 against the manifest and unpacks it to `src-tauri/resources/engine/` (gitignored; a second run does nothing). It needs `gh auth login` while the repository is private; CI uses `GH_TOKEN`. The folder is shipped as `engine\` next to the exe, and `cargo build` copies it to `target/<profile>/engine`, so dev builds and `--setup` find it too.
| App without optional modules | `cargo build --manifest-path src-tauri/Cargo.toml --release -j 4 --no-default-features --target-dir src-tauri/target/nodef` |
| Frontend while editing | `npm run dev` (rebuilds `dist/` on change), then rebuild or rerun the app |

Output: everything lands in one flat folder `out\` in the repository root. `npm run app` copies the exe to `out\trispr-flow-lite-dev.exe` (about 7 MB, with `dev-paths`: the test exe for the build PC); `npm run bundle` copies the installer to `out\Trispr Flow Lite_<version>_x64-setup.exe` and removes installers of other versions from `out\`. The copy is made by `tools/collect-out.mjs` (`node tools/collect-out.mjs app|bundle`), which prints the full target path and exits non-zero when the build output is missing. `out\` is in `.gitignore`.

The deep paths are build intermediates only: `src-tauri/target/release/trispr-flow-lite.exe` (the `app` source) and `src-tauri/target/installer/release/bundle/nsis/` (the `bundle` source; `--target-dir` is relative to `src-tauri`, so it never overwrites the app exe). Do not run the installer for a test on a PC you care about without reading "Installer" in `docs/ARCHITECTURE.md`; it asks for administrator rights and writes into Program Files.

Release builds have no console. Logs go to `<data folder>\logs\app.log` (installed app `%LOCALAPPDATA%\TrisprFlowLite`, dev exe `%LOCALAPPDATA%\TrisprFlowLite-dev`, see "Development data"); the engine writes `whisper-server.log` next to it.

## Check

| What | Command |
|---|---|
| Everything (build, lint, tests) | `npm run check` |
| Lint only | `npm run lint`: `tsc --noEmit`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` with default features and with `--no-default-features` |
| Rust tests | `npm run test` (both feature sets) |
| Line budgets (report only, never fails) | `npm run budget`: Rust code and test lines per area (core, each module), TypeScript per folder, every stylesheet, against the PLAN budgets |
| Clipboard test (needs a desktop session, restores your clipboard, runs the tests one at a time) | `cargo test --manifest-path src-tauri/Cargo.toml -- --ignored clipboard` |
| Focus tests (need a desktop session; real Win32 EDIT, password and button controls through UI Automation, the answer time, the watcher timer; no window is shown or activated, nothing is typed) | `cargo test --manifest-path src-tauri/Cargo.toml -- --ignored focus` |

## CI

`.github/workflows/ci.yml` runs on pull requests into `main`, pushes to `main` and by hand (Windows minutes count double in a private repo). Steps: `npm ci`, `npm run check`, `cargo audit`, `npm audit --audit-level=high`, then the budget report (`tools/ci/budget-summary.mjs`, which calls `npm run budget`) in the job summary. Tests that need a microphone, a desktop, a GPU or the engine are `#[ignore]`; `spikes/` is not in the repository. `.github/workflows/components.yml` compares the component manifest with upstream every Monday and opens or updates one issue.

Locally the same audits: `npm run audit` (needs `cargo install cargo-audit --locked` once).

## Self-test

Runs the dictation chain without hotkey, paste or window and prints JSON (text, ms per stage, engine paths):

```
out\trispr-flow-lite-dev.exe --selftest D:\GIT\whisper.cpp\samples\jfk.wav
```

Exit code 0 when text came out and was not dropped. Text stages run in their real order and are listed under `stages` with ms and outcome; then `text_ready` goes over the bus and the module queues are drained, so History writes an entry. Modules are on or off as in `settings.json` of the data folder (`TFL_DATA_DIR`).

`--free` adds what the "Free memory" button does after the take (`app::free_memory_now`: refused while recording, then engine and refinement runtime stopped) and one more take as the app runs it. `free` in the JSON lists the app's processes and its video memory before and after, and the stages of the next take; `ok` needs the refusal, only the app's own process left, and text from the next take. Use `TFL_REFINE_WAIT=1` so the refinement runtime runs before the stop (the self-test then waits for the runtime instead of skipping the stage; it is read in every build, not only dev ones).

`--kill-engine` ends the engine process hard after its warm-up; the take must still give its text with one restart (`engine_restarts` 1 in the JSON).

The whole running chain without a microphone:

```
out\trispr-flow-lite-dev.exe --selftest D:\GIT\whisper.cpp\samples\jfk.wav --live
```

The WAV with 2 s of silence before and after is fed in real time into the capture (`Capture::spawn_fed`), mic mode "always open" and hands-free on (in memory only, settings.json is not changed). Capture tap, hands-free detector, pipeline, engine, cleanup and stages run as in the app; the paste only records the text. Exit code 0 for exactly one take whose text starts with the first words. Takes about the length of the WAV plus 5 s. Timings are only valid when no game, no old Trispr Flow and no other GPU-heavy program runs.

## Features

All modules are in `default`; `dev-paths` is not (owner, 2026-11-25). `dev-paths` adds the build PC's engine, model and refinement paths as the last fallback; without it a fresh machine reports "Setup needed" until the updater has installed the engine. `npm run app` adds it (`--features dev-paths`); `npm run check` runs clippy and tests for default features, for `--no-default-features` and for `--features dev-paths`. A build as for others:

```
cargo build --manifest-path src-tauri/Cargo.toml --release -j 4 --no-default-features --features overlay,refinement,vad,history,vocab,live_transcript,updater
```

`npm run bundle` uses exactly these features.

## Development paths

Until the downloader exists (wave 4) the engine and the model are found like this, first match wins:

| | Engine folder (holds `whisper-server.exe`) | Model file |
|---|---|---|
| Environment | `TFL_ENGINE_DIR` | `TFL_MODEL` |
| Settings | `engine_dir` | `model_path` |
| Installed by the updater | `<data>\components\whisper-vulkan\<version>` | `<data>\components\whisper-model-large-v3-turbo\<version>\...` |
| Default (only with `dev-paths`) | `spikes/rt195/vulkan` in this repository | `D:\GIT\whisper.cpp\models\ggml-large-v3-turbo.bin` |

`spikes/` is not in git; `tools/measure/README.md` says how to fetch the engine pack. A missing engine or model gives one message (self-test JSON, tray status, `get_status().last_error`), not a crash.

`TFL_DATA_DIR` moves the data folder (settings, logs), useful for tests that must not touch the real settings.

Developer overrides: `TFL_ENGINE_DIR`, `TFL_MODEL`, `TFL_REFINE_DIR`, `TFL_REFINE_MODEL`, `TFL_WINDOW_POS`, `TFL_OVERLAY_TEST` and `TFL_DATA_DIR` are read only in debug builds and in builds with the `dev-paths` feature (`core::dev_env`). `npm run app` and `cargo test` have it; `npm run bundle` (no `dev-paths`, release) ignores all of them. `TFL_UPDATER_ENDPOINT` (`dev-paths` builds; http only in a debug build) replaces the app-update endpoint, for a local mock of `latest.json`. `npm run bundle:release` is `bundle` plus the signed update package (needs `TAURI_SIGNING_PRIVATE_KEY` (the key's content) and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, and a real public key in `tauri.conf.json`; CI does it, `docs/RELEASING.md`).

`TFL_WINDOW_POS=x,y` opens the settings window at that screen position without taking focus (agent tests: put it on the monitor without the game, e.g. `3540,100`). Without it the window opens centred on the monitor under the mouse pointer.

Several agents building at once: give each its own `CARGO_TARGET_DIR` (for example `src-tauri/target/<agent>`); `npm run check` passes it on to cargo. The app is single-instance, so app starts of different agents must not overlap.

## Development data

The dev exe (`npm run app`, `dev-paths`) and every debug build (`cargo test`, `cargo run`) never share data or identity with the installed app (2026-11-27: an uninstall with "remove my data" wiped data the dev exe had shared).

- **Folder:** `%LOCALAPPDATA%\TrisprFlowLite-dev` (`core::data_dir`; `TFL_DATA_DIR` still wins). Its backups go to `TrisprFlowLite-dev.backup` next to it. The installer's uninstaller only knows `TrisprFlowLite`, its `.backup` and the WebView folder of `com.trispr.flow.lite`.
- **Identifier:** `npm run app` runs `tools/build-dev.mjs`, which sets `TAURI_CONFIG={"identifier":"com.trispr.flow.lite.dev"}` for cargo (tauri-build and `generate_context!` merge it into `tauri.conf.json`; the build script reruns when it changes). The single-instance lock and the WebView2 folder (`%LOCALAPPDATA%\com.trispr.flow.lite.dev`) key on it, so the dev exe and the installed app run side by side. `npm run bundle` does not set it and keeps `com.trispr.flow.lite`. A plain `cargo build --features dev-paths` or a debug build has the installed identifier (own data folder, but one running instance at a time with the installed app).
- **First start:** when `TrisprFlowLite-dev` does not exist and `TrisprFlowLite` does, the app COPIES `settings.json`, `history\`, `logs\` and `components\state.json` into it (`guard::seed_dev`, before the log opens; the log gets one line per item and a summary). It never moves, deletes or overwrites, and a failure only adds a line. Settings come along as they are, including `modules.updater.models_dir`. The state file carries the model choice (`chosen`) and the models found in the shared models folder (`found`); without it the dev app has no model and shows the welcome (the folder is only scanned when a folder is picked in Setup or Storage). Not copied: models and engines (the rest of `components\`), `app.lock`, backups. If `--selftest` or `--setup` of the dev exe made the folder first, nothing is copied.
- **Reset:** close the dev exe, delete `%LOCALAPPDATA%\TrisprFlowLite-dev` (and `.backup` if wanted); the next start copies from the installed app again.

## Running the app

- Start the exe. It goes to the tray without a window. Left click on the tray icon or "Settings" opens the settings window.
- Hold `Ctrl+Alt+D`, speak, release: the text is pasted into the active window. `Ctrl+Alt+Shift+D` starts and stops hands-free. Esc while recording discards the take. A take ends by itself after `max_take_s` (default 5 minutes).
- Quit from the tray menu, or `trispr-flow-lite.exe --quit` from a shell.
- Starting the exe again while it runs opens settings in the running app.

## Icons

`src-tauri/icons/icon.ico` is packed from `design/icons/final/icon-{16,32,48,64,128,256}.png` (PNG-compressed ICO entries). Tray icons are embedded straight from `design/icons/final/tray-*.png`. Do not regenerate with `tauri icon`.
