# Storage brief (owner decisions 2026-11-27)

Read with CLAUDE.md, `.agents/REWORK-BRIEF.md` (working rules), `.agents/SETUP-BRIEF.md`, `docs/ARCHITECTURE.md`
("Setup, models folder and repair", "Data-loss guardrails"). Three tasks, one agent each, each in its own git
worktree and branch. The orchestrator merges, writes CHANGELOG, version bump and budget numbers.

## Why

The owner lost his data today: dev build and installed app shared `%LOCALAPPDATA%\TrisprFlowLite` and the identifier
`com.trispr.flow.lite`; an uninstall with "remove my data" wiped it. Guardrails (backup, lock) are on `build/mvp-1`.

## Tasks

- C (Rust core + build script): `dev-paths` builds use `%LOCALAPPDATA%\TrisprFlowLite-dev` and identifier
  `com.trispr.flow.lite.dev`. One-time COPY (never move) of settings.json, history\, logs\ from the release folder on
  first dev start, logged. Test with temp dirs. docs/DEVELOPMENT.md.
- B (updater module, Rust + TS): probe result as a table, one row per component; components in the previous models
  folder are kept there (not re-downloaded), optional "Copy into this folder"; the stale repair line goes when a new
  probe result shows.
- A (settings UI): new section "Storage" gathering every path and folder control; Engine, Refinement, About, Setup and
  History lose theirs.

## Contract between A and B (do not deviate; tell the orchestrator if it does not work)

- Section id `storage`, title "Storage", built by `src/settings/storage.ts` (A), placed after Engine/Appearance, before About.
- Modules put blocks into it with the existing hook `FrontendModule.into = { storage: () => Promise<HTMLElement> }`.
  A block may set `el.dataset.slot = "<name>"`; `main.ts` (A) then appends it into the element
  `[data-slot="<name>"]` of the target section, otherwise at the end of the section. Core names no module.
- Slots in Storage, top to bottom: data folder (core) · `models` (B: models folder, choose, probe table, Check and
  repair, progress) · `export` (A, in history's `into`: export folder) · backups, logs, settings export/import (core) ·
  fold "Advanced" containing core rows engine folder and speech model file, then slot `advanced` (A, in refinement's
  `into`: runtime folder and refinement model file).
- B removes `about: storageCard` from the updater's `into` and uses `storage` with slot `models`. The Setup card no
  longer embeds the storage card: it shows a button "Open storage" that dispatches
  `tfl:goto` with `{ section: "storage" }`.

## Rules

- No new Tauri commands for modules; module methods go through `module_call`. A new core command only if unavoidable
  (then `src-tauri/build.rs` COMMANDS + every window capability that calls it). Prefer adding fields to `get_status`.
- UI English, sentence case, no emoji. Glyphs ✓ ↓ are text, not emoji. Use `src/ui/dom.ts` (`h`, `button`, `fold`),
  `src/settings/controls.ts` (`card`, `row`, `group`, `pathField`), tokens from `src/core/base.css`.
- Budgets (`npm run budget`): TypeScript 3,949 of 4,000, Rust 17,212 of 17,292. Delete what moves. Report net growth;
  do not edit `tools/check-budgets.mjs` (orchestrator raises with a reason).
- Do not edit CHANGELOG.md, package.json version, docs/STATUS.md (orchestrator). Your own docs section: yes.
- Commit only your paths (`git add <path>`), imperative subject < 72 chars, body says why, identity is set repo-local.
  End messages with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Never push.
- Proof: `npm run check` exit code 0 in YOUR worktree (`echo $?` / `$LASTEXITCODE`). Never commit on red.
  Build with `-j 4`, your own `CARGO_TARGET_DIR` (given in your task). `rustfmt <own files>` only.
- Never write or delete in the owner's real `%LOCALAPPDATA%\TrisprFlowLite` (read-only via
  `\\localhost\C$\Users\trist\AppData\Local\...`; plain `%LOCALAPPDATA%` is virtualized in this MSIX sandbox) or in
  `D:\AIModels`. Tests use temp dirs. No app instances (orchestrator takes screenshots). No visible console windows.
- `python3` hangs in the Bash tool; use Node. Write scripts and JSON with the Write tool.

## Report (last two lines matter most)

    ## Task <ID> — DONE | BLOCKED
    Geänderte Dateien: <path (+N/-M)> …
    Beweis: <command> → <result, exit code>
    Budget: TS <n> (Δ), Rust <n> (Δ)
    Entscheidungen: <max 5, one sentence each>
    Offen/Risiko: <max 3 or "keine">
    Nicht getan (bewusst): <...>

## Findings (2026-11-27, after the wave)

- A session hook blocks Edit/Write outside the session's start worktree: a subagent working in another worktree
  switches with `EnterWorktree(path)` first.
- `` `${dir}\logs` `` in a template literal drops the backslash (`\l` is not an escape): write `\logs`. Happened in Storage.
- Screenshot recipe that worked: dev-paths build with `TAURI_CONFIG={"identifier":"com.trispr.flow.lite.<tag>"}` and
  own `CARGO_TARGET_DIR`; launch it with `LOCALAPPDATA`, `TFL_DATA_DIR`, `WEBVIEW2_USER_DATA_FOLDER` in the scratchpad,
  CDP via `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`, `TFL_WINDOW_POS` on DISPLAY2, hidden; a second start of the same exe
  with the same env opens the settings window. `module_call updater look {dir}` only reads, so probing `D:\AIModels` is safe.
- Probe in a folder while settings carry own `engine_dir`/`model_path`: the table still lists those components as
  downloads into the new folder (own paths are not counted as present). Open question for the owner.
