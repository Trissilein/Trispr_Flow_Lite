# Setup, repair and installer download (owner decisions 2026-11-27)

Read with CLAUDE.md and .agents/REWORK-BRIEF.md. This brief collects the owner's decisions for the
setup rework; a task prompt names which part to build.

## Goal

The tool is never broken beyond rescue. Whatever the user clicks away, setup can be finished later.

## Installer

- The installer stays small (no engine, no model inside). At the end it runs the installed app hidden
  with `--setup` (and the chosen folder), which downloads and verifies (sha256 from the manifest) the
  speech engine and the default speech model with the app's own code. Progress lines go to the NSIS
  details view ("Speech engine 15 MB ... done", "Speech model 34 %").
- No network or a failed download never fails the installation; the app finishes it later (Setup page).
- Installer page "Models folder": a folder picker with the DEFAULT already filled in
  (`%LOCALAPPDATA%\TrisprFlowLite\components`), so a normal user just clicks Next. Only people who care
  change it.

## Folder layout and probing

- Inside the chosen folder, one subfolder per kind so it is clear what belongs to what, e.g.
  `speech-engine\whisper-vulkan-<version>\`, `speech-models\`, `refinement-runtime\llama-<build>\`,
  `refinement-models\` (exact names: your call, stable, documented in docs/ARCHITECTURE.md).
- Probing: when a folder is chosen (installer, Setup page), search it (recursive, depth-limited, local
  drives only, never network paths) for files that match a manifest component by size first, then sha256.
  A match is used in place: nothing is downloaded or copied. Example: the owner keeps models in
  `D:\AIModels\...`; choosing that folder must find `ggml-large-v3-turbo-q8_0.bin` etc.
- Changing the folder later: check there, download only what is missing; never touch the old folder.
- Uninstall "remove my data" deletes only the app's own data folder, never a user-chosen models folder.

## Logging

- Log every component action with source and target: downloaded URL -> path (size, sha256 ok/failed),
  found existing file at path (probe match), copied/moved from -> to, removed path. Plain lines in the
  app log, no personal text.

## Setup page = rescue line

- Shown in the navigation only while setup is incomplete (engine or speech model missing/broken;
  refinement runtime and model only when refinement is on); hidden when complete; back when something
  goes missing. Start with incomplete setup opens settings on Setup; clicking the red overlay opens it.
- "Check and repair" (always reachable, e.g. under About, also when Setup is hidden): for each known
  component check presence, sha256 of every file against the manifest, and the self-test (server starts
  and answers). Missing or mismatching -> download again and verify. Still failing -> show the cause,
  "Open log folder". It never touches settings, history or vocabulary. No AI diagnosis: only what we know
  and can reinstall (engine, speech models, refinement runtime, refinement models).
- Every failure shows the cause in plain words and one action ("Try again", "Open log folder", "Choose
  folder").

## Reading user data

Agents run inside an MSIX app (Claude Desktop): `%LOCALAPPDATA%` is virtualized. Read the owner's real files only via `\\localhost\C$\Users\<user>\AppData\Local\TrisprFlowLite\...` (read-only).
