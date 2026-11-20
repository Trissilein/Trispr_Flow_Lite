# Status

This file is the handover between sessions and machines. Read it first. Update it and push before you stop.

Last update: 2026-11-20, office PC.

## Next step

Continue the technical check with the measurements M1 to M9 in [TECH-CHECK.md](TECH-CHECK.md). Start with M9 (overlay click without focus) and M4 (`llama-server`). The feature interview follows after the measurements.

## Done

- 2026-11-20: Inventory of Trispr Flow 0.10.0 and MVP definition written ([PLAN.md](PLAN.md)).
- 2026-11-20: Name decided: Trispr Flow Lite.
- 2026-11-20: Icon decided: TF monogram with a LITE line ([design/icons/final](../design/icons/final)).
- 2026-11-20: Repository created.
- 2026-11-20: Technical check, research part finished for T1 to T4 and T9 to T14. First measurement done ([TECH-CHECK.md](TECH-CHECK.md)).

## Technical check

Write the result in one line next to each item when it is answered.

- [x] T1 Whisper as child process or in-process: child process; Vulkan standard, CUDA optional
- [ ] T2 Live transcript: removable module, must handle mixed German and English; to be tried (M3)
- [x] T3 VAD: VAD built into whisper.cpp; no native OS VAD exists
- [x] T4 Ollama or llama.cpp server: llama-server; practical test open (M4)
- [ ] T5 Microphone open permanently or on key press
- [ ] T6 Overlay as webview or native window
- [ ] T7 Stay on Tauri 2
- [ ] T8 Hooks for vocabulary learning
- [x] T9 App update mechanism: Tauri updater, public releases-only repository
- [x] T10 Interface reference (Wispr Flow and others): done, input for the feature interview
- [x] T11 Component updates through the manifest: signed manifest, small own updater
- [x] T12 Outdated and vulnerable components: Dependabot plus one own weekly CI job
- [ ] T13 Model swap: built into llama-server; to be tried (M4)
- [x] T14 Installer on a bare system, CUDA reinstall: causes found, new layout proposed; VM tests open (M8)

## Feature interview

Not started. Open topics collected so far:

- Vocabulary learning: accept new terms silently or confirm them; how to remove a term.
- Overlay: live transcript layout and WYSIWYG configuration.
- Overlay: which of the further interactions in TECH-CHECK.md go into 1.0.
- Export: which single format.

## Rewrite steps

- [x] 0 Repository, name, icons (CI, dependency alerts and manifest still open)
- [ ] 1 Skeleton
- [ ] 2 Core loop
- [ ] 3 Engine and model download
- [ ] 4 Overlay
- [ ] 5 Refinement
- [ ] 6 VAD mode
- [ ] 7 History and export
- [ ] 8 Vocabulary
- [ ] 9 Settings window and first run
- [ ] 10 Installer, updaters, model swap
- [ ] 11 Polish and soak

## Decisions

- Vocabulary is personal and local. No sync.
- The app installs only component versions that were merged into the manifest, never upstream "latest" directly.
- The installer assumes a bare system.
- The old repository stays untouched as a reference.
- Vulkan is the standard engine, CUDA an optional pack. A GPU is required.
- Refinement runs on llama-server, not Ollama.
- Updates come from a public repository that holds only releases.
- Live transcript is a removable module and must handle mixed German and English.

## Where things are

- Office PC: `C:\GIT\Trispr_Flow_Lite`, old app in `C:\GIT\Trispr_Flow`.
- Home PC: clone to `D:\GIT\Trispr_Flow_Lite`, old app in `D:\GIT\Trispr_Flow`.
