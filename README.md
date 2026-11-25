# Trispr Flow Lite

Local dictation for Windows: hold a key, speak, release, and the text appears in the active window. Speech recognition runs on your PC; your voice and your text do not leave it.

<!-- TODO screenshot: settings window, first-run card -->
<!-- TODO screenshot: overlay while recording (card style) -->
<!-- TODO screenshot: history window with the word diff -->

## Requirements

- Windows 11, 64-bit. Windows 10 is not supported (Microsoft ended its support).
- A graphics card with a Vulkan driver (NVIDIA, AMD or Intel). The app checks for `vulkan-1.dll` before it offers the speech engine.
- No CPU-only mode and none planned: without Vulkan the app cannot dictate. A CUDA build of whisper-server can be set as the engine folder in Engine, Advanced; that is unsupported and at your own risk.
- Disk and graphics memory: the default speech model is 1.6 GB on disk and takes about 1.9 GB of graphics memory while it is loaded (measured with Vulkan, large-v3 turbo). Refinement (optional) adds a model of 2.7 or 3.3 GB on disk and, at the app's context size of 4096, about 3.5 GB of graphics memory (Qwen3.5 4B) or 1.6 GB (Gemma 4 E2B). So dictation plus refinement needs roughly 3.5 to 5.5 GB of free graphics memory; measured on an RTX 5070 Ti with 16 GB, see [docs/TECH-CHECK.md](docs/TECH-CHECK.md).
- A microphone.

## Install

1. Download the installer (`Trispr Flow Lite_<version>_x64-setup.exe`) from the [Releases page](https://github.com/Trissilein/Trispr_Flow_Lite/releases/latest).
2. Run it. Windows SmartScreen may warn, because the installer is not code-signed (this is free software and will stay unsigned). Choose "More info", then "Run anyway".
3. As an administrator you can install for all users (Program Files); otherwise it installs for your account only.

The installer is about 2 MB. The speech engine and the models are not inside it.

## First start

The settings window opens by itself and shows "Setup needed". One click on "Download" fetches:

| What | Size |
|---|---|
| Speech engine (whisper.cpp, Vulkan build) | 16 MB |
| Speech model, Whisper large-v3 turbo (default) | 1.6 GB |

Everything is checked against a checksum and kept under `%LOCALAPPDATA%\TrisprFlowLite`.

Other speech models (Engine section): large-v3 turbo q8 (874 MB), small (488 MB, for weak graphics cards), tiny (78 MB). Refinement models, only if you switch refinement on: Qwen3.5 4B (2.7 GB, default, the only one that resolves spoken corrections such as "next week, no wait, the week after") or Gemma 4 E2B (3.3 GB, about a third faster, half the graphics memory, but it does less with the "Copy words" preset), plus the llama.cpp runtime (39 MB). Nothing is downloaded until you click.

The first-run card also asks for your hotkey and whether to use refinement, and checks the microphone.

## Hotkeys

| Keys | What |
|---|---|
| Ctrl+Alt+D | Hold to talk. Release to paste. |
| Ctrl+Alt+Shift+D | Press once to start, again to stop. |
| Esc | Cancel the current take (only while recording). |

Both main hotkeys can be changed in the settings. The text is pasted into the window that has the focus, with Ctrl+V; your clipboard is restored afterwards.

## Features

- Dictation with a Whisper model, language detection or a fixed language.
- Refinement (optional): a local language model cleans up the text before it is pasted. Presets: Minimal and Copy words are built in, and you can write your own. A guard discards answers that translate, rewrite too much or chat back; then the plain text is pasted instead.
- Overlay (optional): a small always-on-top indicator (card, dot or bar) with a level meter and live text. It follows the mouse to the monitor you work on. Right-click it for a quick menu.
- Hands-free (optional): starts a take when you speak and ends it after a pause. Needs the microphone mode "Never miss a word". It types whatever it hears, including speakers and calls, into the focused window.
- Live transcript (optional): preview text while you speak.
- History (optional): every dictation with the raw and the refined text, a word diff and the steps with times. Stored in `%LOCALAPPDATA%\TrisprFlowLite\history.jsonl`, encrypted with Windows DPAPI for your account. Exports (Markdown, text, JSON) are plain text.
- Vocabulary (optional): terms for the speech model, correction pairs, and an opt-in learning window that reads the field you pasted into for two minutes to find your corrections. Password fields are never read.
- Microphone boost, themes, accent colour, "Start with Windows" (off by default).

Each optional feature is a module you can switch off in the settings.

## Privacy

- Speech recognition and refinement run on your PC. The engines listen only on `127.0.0.1`.
- The app contacts the network only in these cases, all started by you:
  - "Download" of the engine, a model or the refinement runtime (github.com and huggingface.co).
  - Updates is one row: this version, a status chip, "Install and restart" when a newer app is there, and "Check now" (also the tray entry), which asks GitHub for a newer app version. The speech engine and the refinement runtime come only with app updates; the Engine and Refinement sections show which build runs and list the models.
  - The update check sends one HTTPS GET to `https://github.com/Trissilein/Trispr_Flow_Lite/releases/latest/download/latest.json`, only when you click "Check now" or the tray entry "Check for updates"; never at the start and never on a timer. The request carries no user data, no identifier and no history; GitHub sees your IP address, like for any download. An update is installed only after you click "Install and restart", and only if its signature matches the key built into the app.
- No telemetry, no accounts.
- A program running under your Windows account is trusted: it can read your dictations and ask Windows to decrypt the history. Run the app only on a PC you trust. More: "Security notes for a release" in [docs/STATUS.md](docs/STATUS.md).

## Uninstall

Use "Apps" in Windows Settings or the uninstaller. It asks "Also remove my history, vocabulary, settings and models"; the box is off by default, so your data stays. Tick it to remove `%LOCALAPPDATA%\TrisprFlowLite` and the WebView profile `%LOCALAPPDATA%\com.trispr.flow.lite`. A silent uninstall never removes your data.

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
