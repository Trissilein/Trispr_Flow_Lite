# Trispr Flow Lite

Local dictation for Windows: hold a key, speak, release, and the text appears in the active window. Speech recognition runs on your PC; your voice and your text do not leave it.

**[Download the latest installer](https://github.com/Trissilein/Trispr_Flow_Lite/releases/latest)** (Windows 11, 64-bit, a graphics card with Vulkan). Free and open source under the MIT licence.

![History window: a dictation as spoken (original) next to the refined text, with the removed words marked](docs/images/history.png)

## Screenshots

All pictures show the real app (dark theme, sample dictations). Settings are one section at a time, no long scroll.

**Dictation.** Three hotkeys, paste when a text field gets focus, language, start with Windows.

![Settings, Dictation section](docs/images/settings-dictation.png)

**Overlay.** Card, dot or bar, opacity, a marker while idle, optional live text.

![Settings, Overlay section](docs/images/settings-overlay.png)

The overlay while you work: the card with live text and level meter while recording, the small idle marker (left), and the refining state (right). The window never takes focus and lets clicks through.

![Overlay states: recording card with live text, idle marker, refining](docs/images/overlay-states.png)

**Refinement.** Presets are a list: two built in (Minimal, Copy words), your own below. "Short email" and "Action items" are rewrite presets; they skip the guard that protects clean-up presets.

![Settings, Refinement section: preset list](docs/images/settings-presets.png)

Switching refinement on downloads its model and runtime (the switch names the size); other models are downloaded only when you click, with size and source shown.

![Settings, Refinement section: model list](docs/images/settings-refinement-models.png)

**Engine.** Which speech engine, backend, model and refinement runtime run now, and the speech model list.

![Settings, Engine section: speech models](docs/images/settings-engine.png)

**History.** Every dictation with the original, the refined text, the changed words and the steps with times. A refinement the guard discarded is listed as such, with the rejected suggestion, and the plain text was pasted.

![History window: a refinement that the guard rejected](docs/images/history-guard.png)

**Light theme.** Dark, light or follow Windows.

![Settings in the light theme](docs/images/settings-light.png)

## Requirements

- Windows 11, 64-bit. Windows 10 is not supported (Microsoft ended its support).
- A graphics card with a Vulkan driver (NVIDIA, AMD or Intel). The app checks for `vulkan-1.dll` before it offers the speech engine. On a PC with two graphics cards (a notebook with integrated and dedicated graphics) both engines run on the dedicated one.
- No CPU-only mode and none planned: without Vulkan the app cannot dictate. A CUDA build of whisper-server can be set as the engine folder in Storage, Advanced; that is unsupported and at your own risk.
- Disk and graphics memory: the default speech model is 1.6 GB on disk and takes about 1.9 GB of graphics memory while it is loaded (measured with Vulkan, large-v3 turbo). Refinement (optional) adds a model of 2.7 or 3.3 GB on disk and, at the app's context size of 4096, about 3.5 GB of graphics memory (Qwen3.5 4B) or 1.6 GB (Gemma 4 E2B). So dictation plus refinement needs roughly 3.5 to 5.5 GB of free graphics memory; measured on an RTX 5070 Ti with 16 GB, see [docs/TECH-CHECK.md](docs/TECH-CHECK.md).
- A microphone.

## Install

1. Download the installer (`Trispr Flow Lite_<version>_x64-setup.exe`) from the [Releases page](https://github.com/Trissilein/Trispr_Flow_Lite/releases/latest).
2. Run it. Windows SmartScreen may warn, because the installer is not code-signed (this is free software and will stay unsigned). Choose "More info", then "Run anyway".
3. As an administrator you can install for all users (Program Files); otherwise it installs for your account only.

The installer is about 8 MB and contains the speech engine (whisper.cpp, Vulkan build). The models are not inside it. If the installer finds Whisper models on your PC, it offers to use them (chosen by default) or to download a fresh copy; otherwise it downloads the default speech model at the end of the installation (1.6 GB, checksums verified, progress in the installer window). Without a network the installation still succeeds: the app opens on its Setup page and finishes there.

**Models folder.** The first installer page asks where the engine and the models are kept; the default (`%LOCALAPPDATA%\TrisprFlowLite\components`) is filled in, so most people click Next. Inside it each kind has its own subfolder (`speech-engine`, `speech-models`, `refinement-runtime`, `refinement-models`). Choose the folder that already holds your models, for example `D:\AIModels`: the app searches it (a few levels deep, local drives only, never a network path), recognises models and the engine pack by size and checksum whatever they are called, and uses them where they are; only what is missing is downloaded. Later: Settings, Storage, "Choose folder" (or "Pick a model file"). The old folder is never touched. The Storage section's "In use" table names the engine, the models and the runtime that run now, in green when they are there and working. **Check and repair** (Storage) checks every file against its checksum and runs the engine test, and downloads again what fails; it never touches your settings, history or vocabulary.

## First start

The settings window opens with a short welcome card: four numbered steps (hotkey, refinement, microphone check, input device), each checked off once you used it. Done with steps left asks once whether to keep them as they are.

If something is still missing (for example the speech model, when the installer had no network), the window shows the Setup page with one "Download" button that names what is missing and its size. Everything is checked against a checksum and kept in the models folder (default `%LOCALAPPDATA%\TrisprFlowLite\components`). Without a speech engine the hotkey does not record; the overlay says "Speech engine missing. Click to set up.".

Other speech models (Engine section): large-v3 turbo q8 (874 MB), small (488 MB, for weak graphics cards), tiny (78 MB). Refinement models, only if you switch refinement on: Qwen3.5 4B (2.7 GB, default, the only one that resolves spoken corrections such as "next week, no wait, the week after") or Gemma 4 E2B (3.3 GB, about a third faster, half the graphics memory, but it does less with the "Copy words" preset), plus the llama.cpp runtime (39 MB). Switching refinement on downloads the default model and the runtime in one go and switches them in as soon as no dictation runs; other models are downloaded only when you click.

## Hotkeys

| Keys | What |
|---|---|
| Ctrl+Alt+D | Hold to talk. Release to paste. |
| Ctrl+Alt+Shift+D | Press once to start, again to stop. |
| Ctrl+Alt+V | Paste your last dictation where the cursor is now. |
| Esc | Cancel the current take (only while recording), or a text that waits for a text field. |

All three hotkeys can be changed in the settings. The text is pasted into the window that has the focus, with Ctrl+V; your clipboard is restored afterwards. If the focus is on something that takes no text (a button, the desktop), nothing is pasted and the overlay says so; the text stays in History and Ctrl+Alt+V pastes it. With "Paste when a text field gets focus" on, it waits up to 20 seconds for the next text field and pastes there (Esc cancels).

## Features

- Paste only where text can go: no Ctrl+V into a button or the desktop; "Paste last dictation" (hotkey or tray) and an optional wait for the next text field.
- Dictation with a Whisper model, language detection or a fixed language.
- Refinement (optional): a local language model cleans up the text before it is pasted. Presets: Minimal and Copy words are built in, and you can write your own. A guard discards answers that translate, rewrite too much or chat back; then the plain text is pasted instead.
- Overlay (optional): a small always-on-top indicator (card, dot or bar) with a level meter and live text. It follows the mouse to the monitor you work on. Right-click it for a quick menu.
- Hands-free (optional): starts a take when you speak and ends it after a pause. Needs the microphone mode "Never miss a word". It types whatever it hears, including speakers and calls, into the focused window.
- Live transcript (optional): preview text while you speak.
- History (optional): every dictation with the raw and the refined text, a word diff and the steps with times. Stored in `%LOCALAPPDATA%\TrisprFlowLite\history.jsonl`, encrypted with Windows DPAPI for your account. Exports (Markdown, text, JSON) are plain text.
- Vocabulary (optional): terms for the speech model, correction pairs, and an opt-in learning window that reads the field you pasted into for two minutes to find your corrections. Password fields are never read.
- Microphone boost, themes, accent colour, "Start with Windows" (off by default).

Each optional feature is a module you can switch off in the settings.

## Compared with Trispr Flow

Trispr Flow Lite is a rebuild of the author's earlier, larger app Trispr Flow, with the same goal: local dictation on Windows. Lite keeps the core (hold a key, speak, release, text appears) and rebuilds the rest as small optional modules. It has fewer options by design: a setting is added only when a real user needs it.

Measured on 2026-11-25 on both repositories (non-test source code only):

| | Trispr Flow | Trispr Flow Lite |
|---|---|---|
| Source code | about 57,800 lines | about 20,900 lines (2.8 times smaller) |
| Rust | 29,105 lines | about 15,800 lines |
| TypeScript | 20,032 lines | about 3,750 lines |
| CSS and HTML | 8,669 lines | about 710 lines |
| Tauri commands (the app's front-end to back-end interface) | 63 | 15 |
| Installer | full about 477 MB, mini about 4.5 MB | about 8 MB with the speech engine (since 0.8.0; 2.6 MB at the time of measuring); the models are downloaded and checked against a checksum |
| Modular | | 7 optional modules, each one Cargo feature (8 features with one development switch); the app dictates with all modules off |
| Crates in the dependency tree | 561 | 552 |

- The saving is in the code the author maintains, not in the dependencies: both apps are built on Tauri 2 and link about the same number of crates.
- Speed: there is no comparable measurement of the two apps, so this README makes no speed claim. The timings of Lite on its own (engine start, a dictation, refinement) are in [docs/TECH-CHECK.md](docs/TECH-CHECK.md).

### Refinement models

The app offers two refinement models. Measured on 2026-11-25 with the app's own llama.cpp runtime (Vulkan, context 4096) on an RTX 5070 Ti with 16 GB, on eight read-aloud reference texts of 49 to 63 words (so not live Whisper output; one text per case, a difference of one answer is not a trend). Details: "Refinement models" in [docs/TECH-CHECK.md](docs/TECH-CHECK.md).

| | Qwen3.5 4B (default) | Gemma 4 E2B |
|---|---|---|
| Disk | 2.7 GB | 3.3 GB |
| Graphics memory while loaded | about 3.5 GB | about 1.6 GB |
| Warm request, median | 0.51 s | 0.33 s |
| Spoken corrections ("next week, no wait, the week after") with Minimal | resolved | both versions stay in the text |
| Fillers and punctuation with Copy words | handled, but in 2 of 8 texts the guard discarded the answer (language or form of address changed) and the plain text was pasted | language kept in all 8, but it does almost nothing on the text with many fillers |
| Minimal: guard result | all 8 pass, language kept | all 8 pass, language kept |

Qwen3.5 4B is the default with Minimal. Gemma 4 E2B suits graphics cards with 6 GB and people who dictate without fillers or take-backs.

## Privacy

- Speech recognition and refinement run on your PC. The engines listen only on `127.0.0.1`.
- Hands-free types what it hears, including other people in calls or videos. Get their consent where the law requires it, for example when recording or transcribing a conversation.
- The app contacts the network only in these cases, all started by you:
  - "Download" of a model or the refinement runtime, or switching refinement on, which downloads its model and runtime (github.com and huggingface.co).
  - Updates is one row: this version, a status chip, "Install and restart" when a newer app is there, and "Check now" (also the tray entry), which asks GitHub for a newer app version. The speech engine and the refinement runtime come only with app updates; the Engine and Refinement sections show which build runs and list the models.
  - The update check sends one HTTPS GET to `https://github.com/Trissilein/Trispr_Flow_Lite/releases/latest/download/latest.json`, only when you click "Check now" or the tray entry "Check for updates"; never at the start and never on a timer. The request carries no user data, no identifier and no history; GitHub sees your IP address, like for any download. An update is installed only after you click "Install and restart", and only if its signature matches the key built into the app.
- No telemetry, no accounts.
- A program running under your Windows account is trusted: it can read your dictations and ask Windows to decrypt the history. Run the app only on a PC you trust. More: "Security notes for a release" in [docs/STATUS.md](docs/STATUS.md).

## Uninstall

Use "Apps" in Windows Settings or the uninstaller. It asks "Also remove my history, settings and downloaded models (not a folder you chose)"; the box is off by default, so your data stays. Tick it and the data goes to the **Recycle Bin**, not into nothing: `%LOCALAPPDATA%\TrisprFlowLite` (with the default models folder; `settings.json` and `history\` as their own items), its backup folder `%LOCALAPPDATA%\TrisprFlowLite.backup` and the WebView profile `%LOCALAPPDATA%\com.trispr.flow.lite`. Restore them from the Recycle Bin. (Windows deletes for good only when the Bin is switched off for that drive or an item is bigger than the Bin.) A models folder you chose yourself is never deleted. A silent uninstall never removes your data. Installing a new version over an old one (the installer's "upgrade" page) never asks and never removes your data.

## Backup, export and import

- **Automatic backup.** When the app starts, and before "Check and repair" and the installer's setup step write anything, a copy of `settings.json` and `history\` is made in `%LOCALAPPDATA%\TrisprFlowLite.backup\<date-time>\`, next to the data folder and not inside it. The newest 5 are kept (plus the fullest one, so a wiped state cannot push out the last good copy); nothing is copied when nothing changed. To restore, close the app and copy the files of a backup folder back into `%LOCALAPPDATA%\TrisprFlowLite`.
- **Export and import settings.** Settings, Storage: "Export settings" saves everything (vocabulary included) as one JSON file in a folder you choose; "Import settings" reads such a file, shows what it holds and applies it only after you click Apply. A broken file is refused and changes nothing; folders and files that do not exist on this PC are left out.
- **History import.** History window, "Import…": merges an export of this app (format JSON) into your history; dictations already there (same time and text) are skipped.
- If the history folder disappears while the app runs, it is made again from memory with the next dictation (the log says "history folder vanished, rewritten"); months that were not read yet come back only from the backup.

## Build from source

Needs Rust and Node as pinned in `rust-toolchain.toml` (1.100.0) and `.nvmrc` (24.11.1), and WebView2.

```
npm install
npm run build    # frontend; always before cargo build, dist/ is embedded
npm run check    # build, lint, tests (both feature sets)
npm run app      # release exe: out\trispr-flow-lite-dev.exe
npm run bundle   # NSIS installer without dev paths, into out\
```

`npm run app` builds with the `dev-paths` feature: it looks for the speech engine and models in folders of the developer's PC (`spikes/`, `D:\GIT\whisper.cpp\models`, set `TFL_ENGINE_DIR`, `TFL_MODEL`, `TFL_REFINE_DIR`, `TFL_REFINE_MODEL` to change them). Do not give that exe to others. Details, self-test and data folder: [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md). Design: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Current state: [docs/STATUS.md](docs/STATUS.md).

## Licence

MIT, see [LICENSE](LICENSE). Third-party packages and the components the app downloads: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Changes: [CHANGELOG.md](CHANGELOG.md).
