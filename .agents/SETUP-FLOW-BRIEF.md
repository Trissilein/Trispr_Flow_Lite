# Setup flow brief (2026-12-08, target 0.8.0)

Plan and findings: `docs/PLAN-SETUP-FLOW.md` (read it first). Working rules: `CLAUDE.md`, `AGENTS.md`, `.agents/BUILD-BRIEF.md`. Earlier setup work: `.agents/SETUP-BRIEF.md`, `.agents/STORAGE-BRIEF.md`, `.agents/FRESH-PC-BRIEF.md`.

Goal: a fresh install ends in a working first take with no settings page, folder choice or download error. If something fails, one sentence says what to do and one button fixes it.

## Decisions (taken by the orchestrator while the owner is away)

1. The engine ships inside the installer (Tauri bundle resource). The download stays as the update path. The repo stays private for now; making it public is the owner's call.
2. A take while the engine is missing does not record. The hotkey shows an overlay message ("Speech engine missing. Click to set up.") that opens Setup. No audio is lost because none is captured.
3. The Setup card pulses once on first show (off under `prefers-reduced-motion`). No permanent blinking, no idle timer.
4. Version 0.8.0. The orchestrator alone edits `CHANGELOG.md`, versions (`package.json`, `Cargo.toml`, `tauri.conf.json` version field), `docs/STATUS.md`, `docs/ARCHITECTURE.md`, `docs/DEVELOPMENT.md`, `CLAUDE.md` budgets. Agents report what those files need.

## File ownership

| Work package | Owns | Must not touch |
|---|---|---|
| P1 backend: bundled engine, readiness, tray, refuse take | `src-tauri/src/core/*`, `src-tauri/src/app.rs`, `src-tauri/src/modules/updater/{mod,install,probe,manifest}.rs`, `src-tauri/src/modules/overlay/*`, `src-tauri/tauri.conf.json` (bundle section), `.github/workflows/*`, `tools/` (new fetch script), `.gitignore`, `src-tauri/icons` | frontend, NSIS |
| P2 installer | `src-tauri/installer/*`, `src-tauri/installer-hooks.nsh`, `src-tauri/installer-english.nsh`, installer tests | Rust, frontend |
| P3 frontend | `src/**` except files P4 owns later | Rust, NSIS |
| P4 typed errors (after P1 and P3) | `src-tauri/src/modules/updater/fetch.rs`, error parts of `updater/mod.rs`, `src/modules/updater/settings.ts` error rendering | everything else |

Shared tree: three agents work in one checkout. Commit only your own paths (`git add <path>`, never `-A`). If `git` reports `index.lock`, wait a few seconds and retry. Do not push. Do not run `cargo fmt` on the whole crate: `rustfmt <own files>`. Cargo builds share `target/`; a lock wait is normal.

## Rules recap

- `core/` never names a module. `--no-default-features` must build a working app. Bundled-engine discovery belongs in `core/engine.rs` (a resource folder next to the exe), not in the updater module.
- UI strings English, sentence case, no emoji. No new Tauri commands for modules (`module_call`).
- Budgets: Rust 19,420, TypeScript 4,145, CSS 800 (`npm run budget`). Report the new counts; the orchestrator raises the budget line.
- Proof is `npm run check` passing (or the narrowest part of it that covers your files, named exactly). Report: what changed (files), command + result, what is untested.
