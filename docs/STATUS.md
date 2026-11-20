# Status

This file is the handover between sessions and machines. Read it first. Update it and push before you stop.

Last update: 2026-11-20, office PC.

## Next step

Start the technical check (T1 to T14 in [PLAN.md](PLAN.md)). The feature interview follows after it.

## Done

- 2026-11-20: Inventory of Trispr Flow 0.10.0 and MVP definition written ([PLAN.md](PLAN.md)).
- 2026-11-20: Name decided: Trispr Flow Lite.
- 2026-11-20: Icon decided: TF monogram with a LITE line ([design/icons/final](../design/icons/final)).
- 2026-11-20: Repository created.

## Technical check

Write the result in one line next to each item when it is answered.

- [ ] T1 Whisper as child process or in-process
- [ ] T2 Live transcript
- [ ] T3 VAD
- [ ] T4 Ollama or llama.cpp server
- [ ] T5 Microphone open permanently or on key press
- [ ] T6 Overlay as webview or native window
- [ ] T7 Stay on Tauri 2
- [ ] T8 Hooks for vocabulary learning
- [ ] T9 App update mechanism
- [ ] T10 Interface reference (Wispr Flow and others)
- [ ] T11 Component updates through the manifest
- [ ] T12 Outdated and vulnerable components
- [ ] T13 Model swap
- [ ] T14 Installer on a bare system, CUDA reinstall

## Feature interview

Not started. Open topics collected so far:

- Vocabulary learning: accept new terms silently or confirm them; how to remove a term.
- Overlay: live transcript layout and WYSIWYG configuration.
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

## Where things are

- Office PC: `C:\GIT\Trispr_Flow_Lite`, old app in `C:\GIT\Trispr_Flow`.
- Home PC: clone to `D:\GIT\Trispr_Flow_Lite`, old app in `D:\GIT\Trispr_Flow`.
