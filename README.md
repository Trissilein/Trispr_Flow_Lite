# Trispr Flow Lite

Local dictation for Windows: hold a key, speak, release, and the text appears in the active window. Speech recognition runs on your PC (whisper.cpp, Vulkan); nothing leaves the machine.

This is the lean rewrite of [Trispr Flow](https://github.com/Trissilein/Trispr_Flow). Optional features (overlay, refinement, hands-free, history, vocabulary, live transcript, updater) are Cargo features and can be switched off at run time or left out of the build.

## Status

Pre-release, branch `build/mvp-1`. The dictation loop and the modules run. There is no installer and no downloader yet: the speech engine and the model are still taken from the local, untracked `spikes/` folder and a model path on the developer machine (see [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md), "Development paths"). Current state: [docs/STATUS.md](docs/STATUS.md).

## Quick start (developers)

Windows 11, Rust and Node as pinned in `rust-toolchain.toml` and `.nvmrc`, WebView2.

```
npm install
npm run app     # frontend, then release build of the exe
npm run check   # build, typecheck, fmt, clippy, tests (both feature sets)
```

Everything else (self-test, data folder, hotkeys, several agents building at once): [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

## Documents

- [docs/PLAN.md](docs/PLAN.md): MVP definition, budgets and rewrite steps.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): core, modules, dictation loop.
- [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md): build, check, self-test.
- [docs/TECH-CHECK.md](docs/TECH-CHECK.md): measurements and research behind the decisions.
- [CHANGELOG.md](CHANGELOG.md), [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
- [design/icons/final](design/icons/final): icon set and the script that builds it.
