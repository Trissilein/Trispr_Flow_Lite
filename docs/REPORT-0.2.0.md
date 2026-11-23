# Build report: version 0.2.0

Date: 2026-11-21. Branch `build/mvp-1`, pushed, 92 commits ahead of `main`. Written by the orchestrator for the owner. `main` is untouched; nothing is merged.

## Try it (10 minutes)

Close the old Trispr Flow first if you want clean hotkeys and timings. Both apps can run side by side.

```
D:\GIT\Trispr_Flow_Lite\out\trispr-flow-lite-dev.exe
```

1. Start the exe. A tray icon appears and the settings window opens once (first run). Pick the microphone: your Windows default is the virtual "SteelSeries Sonar" device, which delivered silence in the measurements. The level bar moves while the window has focus.
2. Open Notepad. Hold `Ctrl+Alt+D`, say a sentence, release. The text must appear, and your previous clipboard must be back afterwards.
3. Press `Ctrl+Alt+Shift+D`, speak, press it again (toggle).
4. Hold `Ctrl+Alt+D`, speak, press Esc: nothing is pasted, the overlay says "Cancelled".
5. Dictate twice in quick succession, then paste with Ctrl+V: your own clipboard content must come back, not a dictation.
6. Tray: right click, check status, settings, quit.
7. Settings, Modules: switch on Vocabulary, add the correction `Kodex` to `Codex`, dictate "Der Kodex ist neu".
8. Switch on Hands-free, speak without a key, pause for a second.
9. Switch on Live transcript and set the overlay layout to "live". Use "Move overlay" to drag it to the second monitor. (Changed 2026-11-23, rework R1: the layout choice is gone; the card shows live text whenever Live transcript is on, and the overlay follows the mouse cursor to its monitor.)
10. Switch on Refinement. On this PC no download starts, the model is found locally.

If something fails: `%LOCALAPPDATA%\TrisprFlowLite\logs\app.log`. The log holds no dictated text.

## What was built

| Area | State | Proof |
|---|---|---|
| Core loop: hotkeys, capture with pre-roll and grace time, engine, cleanup, paste | built | self-test with a WAV file hits the reference sentence in 104 ms; 101 tests without any module |
| Two microphone modes (always open, push-to-talk only) | built | mode B idles at 0 CPU cycles over 15 s; mode A at about 0.09 % of one core |
| Overlay: compact and live transcript layout | built | screenshots of every state on the second monitor |
| Settings window, first run, microphone test | built | screenshots; driven through WebView2 remote debugging |
| Refinement (off by default) | built | 8 reference texts through the real model; guard rules tested against 80 stored model answers |
| Hands-free (off) | built | live self-test: fed audio gives exactly one take with the first words |
| History with search and export (on) | built | entries survive restart; export to md, txt, json |
| Vocabulary with suggested learning (off) | built | corrections tested; learning window not testable without a desktop |
| Live transcript (off) | built | real engine: preview from about 1 s, main transcription not slower |
| Component download and update (on) | built | empty data folder to first dictation from local sources; resume, wrong hash, rollback tested |
| Installer | built, never run | 2.1 MB, per user, no admin |
| CI, Dependabot, repository documents | written, never run on GitHub | steps run locally |

Final check by the orchestrator in a clean worktree: `npm run check` exit 0 (309 tests with all modules, 101 without, clippy with `-D warnings` for both feature sets), release build, self-test, live self-test, `npm run audit` with 0 known vulnerabilities. No process left behind, nothing downloaded.

## What only you can check

The agents have no interactive desktop. These were never exercised for real:

- A real key press, a real paste into a foreign window, the microphone behind a key.
- Whether the overlay really never takes focus, and dragging it with the mouse.
- Vocabulary learning from your corrections in Chrome, Slack and Notepad.
- Hands-free with your real room noise.
- The installer: install once, uninstall once. Autostart on and off (registry value `Trispr Flow Lite` under `HKCU\...\Run`).
- Whether the vocabulary term list changes what Whisper hears. On the test clip it changed nothing.

## What does not work outside this PC

The speech engine pack is not published anywhere. On another machine the first run ends with "Setup needed". To change that:

1. Create a public releases repository (decided in the technical check, T9).
2. Publish `spikes/rt195/whisper-runtime-vulkan-win64.zip` there as a release asset.
3. Put the real URL into `components/manifest.json`, set `available: true`, raise `sequence`.
4. Take the Cargo feature `dev-paths` out of the default features. Today it points the release exe at `D:\GIT\...` so that you can test.
5. Optional: a minisign key pair for the manifest. Without it, only sha256 and HTTPS protect a download; the status line says so.
6. App self-update (Tauri updater) is prepared in the documents only. It needs a signing key and the releases repository.

None of this was done by the agents: no key was generated, no release was created, no repository was made.

## Decisions taken without you

All are easy to change. They are listed in `docs/STATUS.md` under "Decisions".

- Hotkeys `Ctrl+Alt+D` and `Ctrl+Alt+Shift+D`. `Ctrl+Alt+Space` is taken by another program on this PC.
- Modules on by default: overlay, history, updater. Off: refinement, hands-free, vocabulary, live transcript.
- Microphone mode A with 1.5 s pre-roll and 300 ms grace time is the default.
- Vocabulary learning only suggests. You accept or reject.
- Hands-free uses an energy detector in the app. The detector in whisper.cpp needs an extra model and cannot start a take.
- Refinement uses Qwen 3.5 4B with the "minimal" prompt, the only one that never translated in the dry run.
- No download over 200 MB without a click.
- Version 0.2.0.

## Things that went wrong

- A test overwrote your clipboard once with "before äöü". The test restores it now.
- During a keyboard test of the refinement switch the updater started the 2.7 GB model download without asking. 962 MB were loaded, then it was cancelled and deleted. The rule "no download over 200 MB without a click" came out of this, with a test that is red without it.
- The first M6 measurement opened windows on the monitor you were playing on.
- A debug log line in the core wrote dictated text into `app.log`. Found in the privacy pass, fixed.
- Two refinement error paths could write the model's reply into the log. Fixed.

## Known weaknesses

- Refinement guard rules count words, they do not align them. A "nicht" that moves into another sentence is not noticed. "3" turned into "drei" is rejected and the raw text is pasted. Measured on read-out reference texts only, not on real dictations.
- Hands-free splits a long sentence at pauses when background noise is above about -40 dBFS. A short real "Okay." is dropped like an accidental key press.
- The first dictation after five idle minutes can paste the raw text even with refinement on, because the model is still loading.
- Refinement on a text with fillers leaves "also, genau" in place with the default prompt.
- The WebView2 runtime of the overlay costs about 66 MB while the app runs.
- A corporate proxy is not supported beyond the `HTTPS_PROXY` variable.
- The technical check proposed the Vulkan engine inside the installer. The build downloads it on first run instead.

## Second opinion

Three read-only reviews by Codex were run. The first two led to fixes, each with a test that is red against the old code:

- Core (16 findings, 15 fixed, 1 softened): clipboard loss with two quick dictations, a module able to block a dictation, engine start holding a lock, hotkey change without rollback.
- Modules (5 findings, all fixed): refinement could drop a negation, a keyboard hook could stay installed, hands-free leaked threads, history could lose an entry silently, live preview stayed visible.
- Updater, paths, autostart: see the section "Third review" below.

### Third review

Five findings in the updater, all confirmed and fixed, each with a test that is red against the old code:

- Critical: developer overrides (`TFL_MANIFEST`, `TFL_UPDATER_AUTO`, `file://`, local HTTP) also worked in a release build, so a planted manifest could install and run a foreign program without a click. They now exist only in builds with the `dev-paths` feature.
- A damaged `state.json` was read as empty, and the cleanup then deleted every installed component.
- A switch that failed half way left a half-activated version.
- A tampered `state.json` could point the engine at a folder outside the components folder.
- A download could follow a redirect from HTTPS to HTTP.

The fixing agent found a sixth bug in its end-to-end run: a dead `model_path` in the settings failed the engine's self-test.

Not fixed, for you to decide: `TFL_ENGINE_DIR`, `TFL_MODEL`, `TFL_REFINE_DIR`, `TFL_REFINE_MODEL` and `TFL_DATA_DIR` still work in every build. The core starts `whisper-server.exe` from that folder without a checksum. Whoever can set your environment variables can usually run code anyway, but these should move behind `dev-paths` before the first external release.

The last fixes were accepted with build, lint and unit tests only. GPU runs were skipped because a game held the video memory.

## Budget

`npm run budget`, Rust production code without tests:

| Area | Lines | Without blank lines and comments |
|---|---|---|
| core | 5007 | 4186 |
| updater | 1955 | 1665 |
| vocab | 1307 | 1063 |
| refinement | 1042 | 849 |
| overlay | 1015 | 845 |
| history | 666 | 552 |
| vad | 411 | 289 |
| live_transcript | 387 | 266 |
| total | 11790 | 9715 |

The plan allowed 8,000. It was written before the full scope was fixed. TypeScript 2,294 of 4,000, CSS 635 of 800. Your call: raise the number or cut.

## Still open from the technical check

- M2: Vulkan on an AMD GPU (needs a second machine).
- M3 and M10: need your recordings. The reading script is `tools/measure/dictations/SCRIPT.md`, eight texts, about ten minutes.
- M7: hook timing after a paste. `pwsh tools/measure/m7-run.ps1`, five minutes, needs you at the keyboard.
- M8: installer on clean virtual machines.
- The feature interview has not happened. This build answered its open questions with defaults.

## Where to read more

- `docs/STATUS.md`: handover, what is checked off and what is not.
- `docs/ARCHITECTURE.md`: folders, the module interface, events, commands, how to add or remove a module.
- `docs/DEVELOPMENT.md`: build, test, lint, self-tests, bundle.
- `CHANGELOG.md`: version 0.2.0.
- `.agents/BUILD-BRIEF.md`: the rules and findings the build agents worked from.
