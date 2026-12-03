# Fresh PC fallbacks (owner request 2026-12-03)

Thought experiment: what a clean Windows 11 PC lacks that this dev PC has. Owner: catch these cases, offer a fix.

## Gaps found

1. VC++ runtime (`MSVCP140.dll`, `VCRUNTIME140.dll`, `VCRUNTIME140_1.dll`): the engine pack (whisper-server, built MSVC, shared libs)
   needs it; neither installer nor pack ships it (docs/RELEASING.md:73, `.github/workflows/engine-pack.yml` lines 6-9, 112-115).
   The app exe itself imports only UCRT (api-ms-win-crt-*), checked. The llama.cpp runtime pack (`llama-server-vulkan`,
   upstream binaries) was NOT checked: find out whether it needs them too.
2. No GPU driver, so no `vulkan-1.dll` (no CPU variant, decided; `requires.vulkan`, `modules/updater/mod.rs:253`).
3. Not enough free disk for the ~1.6 GB model (and refinement ~3 GB): nothing checks it.
4. A virus scanner may remove the downloaded exe/dlls: "Check and repair" (Storage) exists, the message must point to it.
5. Offline during setup: already falls back to the Setup page (keep).

## Decisions

- Primary fix for 1: ship the three DLLs inside the engine pack (app-local deployment, no admin, no download). Pack and
  manifest change only when the workflow runs (owner step, needs the public repo); do not touch the sha in
  `components/manifest.json`.
- Fallback for 1 in the app (works with today's packs): a runtime that exits at once with `0xC0000135`
  (STATUS_DLL_NOT_FOUND) or fails its self-test that way is named in plain words: "The speech engine cannot start: the
  Microsoft Visual C++ runtime is missing", with one action "Get the runtime" that opens
  `https://aka.ms/vs/17/release/vc_redist.x64.exe` in the browser (never downloads or runs it itself). Same for the
  refinement runtime.
- 2: when `vulkan-1.dll` is missing, say "No graphics driver with Vulkan found. Install the driver of your graphics card
  (NVIDIA, AMD, Intel), then restart the app." One line, no link list.
- 3: before a download over 200 MB, compare the free space of the target drive; if short: "Needs about X GB, Y GB free on
  <drive>. Choose another folder under Storage." Never block when the check itself fails.
- 4: engine file missing after a successful install/start: the existing repair path is named in the message.
- Plain words, English, sentence case, no emoji; full error goes to the log.

## Rules

CLAUDE.md (budgets: raise with a dated note only if needed, keep the code small), module boundaries (`module_call`, no new
Tauri commands), no visible console windows, never touch the owner's `%LOCALAPPDATA%\TrisprFlowLite` data or running
processes. Agents cannot test on a clean PC: say what is proven by unit tests and what is not.
