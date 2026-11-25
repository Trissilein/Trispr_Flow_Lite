# AGENTS.md

Instructions for any coding agent (Codex, Cursor, Claude, others) working in this repository. Full shared rules: `.agents/BUILD-BRIEF.md`. State and next step: `docs/STATUS.md`.

## Rules

- Architecture: `src-tauri/src/core/` (needed for dictation) versus `src-tauri/src/modules/<name>/` (optional; Cargo feature + `enabled` setting + `Module` trait). Core never names a module. `--no-default-features` must still build and work.
- Frontend: `src/core/`, `src/modules/<name>/`; module calls through `module_call`, no new Tauri commands.
- No timers at idle. Stay inside the line budgets (`npm run budget`). Few settings.
- UI text: English, sentence case, no emoji.
- Tests for logic that works without a desktop. Tests that need a microphone, desktop, GPU or the engine are `#[ignore]`. `spikes/` is not in git: nothing in CI or default tests may need it.

## Commands

```
npm ci
npm run check    # build, tsc, fmt, clippy (both feature sets), tests
npm run app      # release exe
```

Use `-j 4` for cargo. Several agents at once: own `CARGO_TARGET_DIR` each.

## Git

- Branch `build/mvp-1`. Imperative subject under 72 characters, body says why. Stage own paths only, never `git add -A`, never push (the orchestrator pushes after review).
- Each user-visible change: `CHANGELOG.md` line and version bump.
