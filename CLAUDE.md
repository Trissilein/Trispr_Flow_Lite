# CLAUDE.md

Trispr Flow Lite: local dictation for Windows (Tauri 2, Rust backend, plain TypeScript frontend). Read `docs/STATUS.md` first, then `.agents/BUILD-BRIEF.md` (working rules, decisions, findings). Same rules for every agent: see `AGENTS.md`.

## Architecture rules

- `src-tauri/src/core/` is what dictation cannot work without. `src-tauri/src/modules/<name>/` is optional: one Cargo feature plus an `enabled` setting each, one `Module` trait, registered in one place. Core never names a module. `--no-default-features` must still build a working app.
- Frontend mirrors this: `src/core/`, `src/modules/<name>/`. Module commands go through `module_call`; do not add Tauri commands.
- No periodic timers at idle. One exception, wanted by the owner: the overlay looks at the cursor every 250 ms, only while its idle marker is on screen or a take records (so it follows the cursor to another monitor); with the marker hidden nothing runs. Budgets: Rust 20,751 lines (2026-12-23 refinement deadline grows with the text; raised 2026-11-23 for R4, then for the R6 move grid, then 2026-11-25 for the release wave and history retention; cut by the 0.7 reduction pass and again 2026-11-25 when Updates became one row without version management; raised 2026-11-27 for the setup rework: models folder, probe, repair, `--setup`; 2026-11-27 find models: `--find-models` for the installer; 2026-11-27 data-loss guardrails; 2026-11-27 Storage section, probe table, dev data folder; 2026-11-27 In use table; 2026-11-28 paste focus: UI Automation in the core, the focus watcher, the pending paste and its overlay messages; 2026-11-29 game input: scan codes, own PTT release; 2026-12-03 fresh-PC fallbacks: exit-code messages, free-space check; 2026-12-04 repeated-words guard; 2026-12-04 attention cue: `overlay/cue.rs`, the screen flash in the grid window; 2026-12-04 flash colour and duration, grid reset; 2026-12-04 paste confirmation: delayed clipboard text, the owner window; 2026-12-04 silence ends a push-to-talk take, shorter when the release is known to be invisible; 2026-12-08 setup flow: bundled engine, readiness, refused take, typed download errors; 2026-12-08 module switch takes its download; 2026-12-08 dedicated GPU pin; 2026-12-08 module parts activate without the engine stop; 2026-12-10 recording tone; 2026-12-23 chunking module, refinement in blocks; 2026-12-23 refinement pause), TypeScript 4,286 (2026-11-28 paste focus; 2026-12-04 attention cue; 2026-12-04 flash options fold; 2026-12-08 setup flow; 2026-12-08 named In use status; 2026-12-08 welcome steps; 2026-12-10 recording tone; 2026-12-10 tone options; 2026-12-18 settings categories: navigation headings, Hands-free page, About and updates page, models on Engine; raised 14 lines to 4,254; 2026-12-23 chunking module), stylesheet 800 (`npm run budget`). Add a setting only when a real user needs it.
- UI strings are English only, sentence case, no emoji.

## Commands

```
npm run build    # frontend (always before cargo build: dist/ is embedded)
npm run check    # build + lint + tests; this is the proof
npm run app      # release exe
npm run budget   # line counts, report only
```

Build with `-j 4`. Never `cargo fmt` the whole crate while others work: `rustfmt <own files>`.

## Git

- Branch `build/mvp-1` until main exists. Imperative subject under 72 characters, body says why. Commit only your own paths (`git add <path>`, never `-A`). Pushing is the orchestrator's job.
- Every user-visible change: a line in `CHANGELOG.md` and a version bump. Keep `docs/ARCHITECTURE.md`, `docs/DEVELOPMENT.md`, `docs/STATUS.md` current.
- CI runs on pull requests into `main`, pushes to `main` and by hand (Windows minutes cost double in a private repo).
