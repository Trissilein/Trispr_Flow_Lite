# Status

This file is the handover between sessions and machines. Read it first. Update it and push before you stop.

Last update: 2026-11-23, home PC (build 0.3.0, rework R4 finished: R4a, overlay, model picker, review fixes).

## Next step

Version 0.3.0 is built on branch `build/mvp-1` (PLAN steps 1 to 10 in a first form; R4 done: reduction pass, design system and header, theme, microphone boost, overlay look and live text options, model picker, five review fixes). What the agents could not prove, because they have no interactive desktop and the installer never ran: a real monitor change of the overlay, dragging the card with the mouse in move mode, live text options on the real overlay, the installer (install and uninstall in both modes), hotkeys and paste in real apps. Next, in this order:

1. Manual checks by the owner on the home PC (the agents have no interactive desktop): hold `Ctrl+Alt+D`, speak, release into Notepad, a browser field and a terminal; toggle `Ctrl+Alt+Shift+D`; Esc during a take; overlay position and drag; settings window, first-run card, microphone bars without a key; refinement and hands-free on; tray menu; autostart on and off (check `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `Trispr Flow Lite`; the uninstaller must remove it); install the 0.3.0 setup (`npm run bundle`, `out\Trispr Flow Lite_0.3.0_x64-setup.exe`; the file in `out\` is still 0.2.0 until it is rebuilt) once and uninstall it, in both modes (all users, only me; check the install folder, `uninstall.exe`, the start menu entry, autostart and that the uninstall removes them again).
2. Publish the engine pack (`whisper-vulkan` in `components/manifest.json` is `available: false`) in the public releases repository, then take `dev-paths` out of the Cargo `default` features. Until then only `npm run app` (with `dev-paths`) reaches a dictation on this PC; the installer build reports "Setup needed".
3. Line budget: Rust limit 16,000 lines (raised 2026-11-23 for R4; optimisation passes follow once everything is implemented). Real count at 0.3.0: 15,625.
4. Open measurements: M2 (Vulkan on an AMD GPU), M3 (preview model on mixed German and English), M7 (hooks only after a paste), M8 (installer on clean virtual machines), M10 (refinement prompt and model on real dictations).
5. Then step 11: one week of daily use by the group.

Local leftovers on the home PC, not in git: `spikes/` (about 1.1 GB: `rt195` engine packs and `m1` raw results).

Local leftovers on the office PC, not in git: `spikes/` (11 GB: llama-server, two models, the overlay spike with its build folder). Safe to delete; the README in `tools/measure` rebuilds what is needed.

## Done

- 2026-11-23: R5-CORE: why dictations ended "Raw" (the model ran and changed nothing: `unchanged`, shown as Raw by the flow line; "skipped" was a take under 6 words; see TECH-CHECK "R5"), guard rule against a spoken word swapped for a look-alike (English words in German sentences), command `free_memory` with the hook `Module::free_memory` and `--selftest <wav> --free`.
- 2026-11-23: Built version 0.3.0 (rework R4): reduction pass, design system, header strip, theme, microphone boost, overlay look (live text size, width and colour, pulse colour, centred card, idle marker), model picker, five fixes from the Codex review (pick during a dictation, one lock for the component state, no port 0, pre-roll clipping, active old preset with 40 own presets). `npm run check` passes; nothing was run on a real desktop by the agents.
- 2026-11-21: Built version 0.2.0: core loop, overlay, refinement, hands-free, history, vocabulary, live transcript, component updater, settings window with first run, NSIS installer (not run). Proof per wave in the commit messages and `.agents/BUILD-BRIEF.md` findings.

- 2026-11-21: Measured M5 on the home PC (cold open 46 to 48 ms on RODE NT-USB; always-open stream with ring buffer under 0.2 % of one core, no dropouts) and decided T5 with the owner: two microphone modes, proposed default A, to be confirmed.
- 2026-11-21: Decided with the owner: CUDA stays as an optional installer pack, off by default, delivered by us (pinned, CI-tested); the offer text promises neither speed nor quality.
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
- [x] T5 Microphone: two modes in the settings (A always open with ring-buffer pre-roll and grace time, B push-to-talk only); proposed default A, to be confirmed; cost of A under 0.2 % of one core, about 1 MB (M5)
- [x] T6 Overlay as webview or native window: webview, kept alive, about 90 MB accepted
- [ ] T7 Stay on Tauri 2
- [ ] T8 Hooks for vocabulary learning
- [x] T9 App update mechanism: Tauri updater, public releases-only repository
- [x] T10 Interface reference (Wispr Flow and others): done, input for the feature interview
- [x] T11 Component updates through the manifest: signed manifest, small own updater
- [x] T12 Outdated and vulnerable components: Dependabot plus one own weekly CI job
- [x] T13 Model swap: works in llama-server without own code; Whisper side not tried
- [x] T14 Installer on a bare system, CUDA reinstall: causes found, new layout proposed; VM tests open (M8)

## Feature interview

Not started. Open topics collected so far:

- Vocabulary learning: accept new terms silently or confirm them; how to remove a term.
- Overlay: live transcript layout and WYSIWYG configuration.
- Overlay: which of the further interactions in TECH-CHECK.md go into 1.0.
- Export: which single format.
- Mic mode switch: default and wording of the hint (A always open, B push-to-talk only), and the Windows microphone indicator / first-run privacy note.

## Rewrite steps

"Built" means compiled, unit-tested and, where named, run headless; "manual check" means it needs a real desktop, keyboard or microphone, which the build agents do not have.

- [x] 0 Repository, name, icons, CI, dependency alerts, component manifest
- [x] 1 Skeleton: tray, single instance, settings file, logging, release profile; idle 0 CPU cycles over 15 s in mic mode B (measured)
- [ ] 2 Core loop: built; `--selftest` and `--selftest --live` (fed WAV through capture, hands-free, pipeline, engine) pass; real hotkey, paste and microphone need a manual check by the owner
- [ ] 3 Engine and model download: built (updater, GPU detection, checksum, self-test, rollback; tested against a local server); the engine pack is not published, so no real download was run
- [ ] 4 Overlay: built, needs a manual check by the owner (live transcript layout, drag)
- [ ] 5 Refinement: built; stage order and guard tested, self-test runs it in order; quality on real dictations open (M10)
- [ ] 6 VAD mode: built; `--selftest --live` gives exactly one take with the first words; real microphone needs a manual check
- [x] 7 History and export: entries survive restart, export writes one file (tests, self-test writes an entry)
- [ ] 8 Vocabulary: built; corrections and prompt tested; the learning window needs a manual check
- [ ] 9 Settings window and first run: built, needs a manual check by the owner
- [ ] 10 Installer, updaters, model swap: installer built (2.1 MB) but not installed; component updater built; app self-update (Tauri updater, T9) and model swap are not built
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

State at the end of R4 (0.3.0, `npm run budget`, same counting): Rust **15,625** of 16,000 (dense 12,800; limit raised from 15,000 on 2026-11-23 for R4, optimisation passes follow once everything is implemented), TypeScript 3,552 of 4,000, CSS 608 of 800. Per area: core 6,036, history 840, live_transcript 625, overlay 1,558, refinement 2,042, updater 2,468, vad 776, vocab 1,280. Since R4a: +242, of which overlay +27 (live text options, idle look), updater +201 (model picker and the one-lock state writes), refinement +7, core +7. The limit is now 16,000 (the owner, 2026-11-23: raised for R4; optimisation passes follow once everything is implemented).

The PLAN budget of 8,000 Rust lines was exceeded with the full scope. Decided 2026-11-23 (the owner): raised to 15,000 for now; the R4a target of 13,500 is not reached (15,383, still over 15,000). The core lost 530 lines while it took in theme, microphone boost, a meter fix and five shared helpers for the modules (`core::child`, `spawn`, `Lock`, `unix_ms`, `gpu_adapters`, `edit_module`). TypeScript 3382 of 4000 (before 3957), CSS 609 of 800 (before 693).

R4b model picker (2026-11-23): Rust +185 (updater +166, core +19 for `open_url`), TypeScript +110, CSS +9. With the R4b overlay commit (356c402): Rust 15,595, TypeScript 3,552, CSS 608.

## Decisions

- Vocabulary is personal and local. No sync.
- The app installs only component versions that were merged into the manifest, never upstream "latest" directly.
- The installer assumes a bare system.
- The old repository stays untouched as a reference.
- Vulkan is the standard engine. A GPU is required. CUDA is an optional installer pack for fitting NVIDIA cards and drivers, off by default, delivered by us; the offer text promises neither speed nor quality.
- The overlay webview stays alive while the app runs.
- Refinement runs on llama-server, not Ollama.
- Updates come from a public repository that holds only releases.
- Live transcript is a removable module and must handle mixed German and English.
- Build 0.2.0 (orchestrator, the owner adjusts later): hotkeys `Ctrl+Alt+D` (hold) and `Ctrl+Alt+Shift+D` (toggle), because `Ctrl+Alt+Space` is taken on the home PC and the old app uses `Ctrl+Shift+Space`; Esc cancels only while recording.
- Module defaults: overlay, history and updater on; refinement, hands-free, vocabulary and live transcript off.
- Vocabulary learning suggests corrections for Accept or Reject; nothing is learned silently.
- Hands-free uses an energy detector in the app, not the VAD of whisper.cpp (which needs a Silero model and works only on finished takes).
- Microphone mode A (always open, 1.5 s pre-roll) is the default.
- No component over 200 MB is downloaded without a click.
- Installer (the owner, 2026-11-22): the setup offers "all users" (`C:\Program Files\Trispr Flow Lite`, one administrator prompt) or "only me" (no administrator rights, `%LOCALAPPDATA%\Programs`); the folder is changeable; the exe is always in the install root. Preselection: all users when the account is an administrator. This replaces the "unsigned per-user install" of T9 (TECH-CHECK is not rewritten). Consequence: app self-update under Program Files needs elevation; components (engine, model) update without, they live in the data folder.

## Where things are

- Office PC: `C:\GIT\Trispr_Flow_Lite`, old app in `C:\GIT\Trispr_Flow`.
- Home PC: clone to `D:\GIT\Trispr_Flow_Lite`, old app in `D:\GIT\Trispr_Flow`.
