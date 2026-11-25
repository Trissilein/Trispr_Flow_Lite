# Third-party notices

State: 2026-11-25 (direct dependency rows completed). Built from `cargo metadata` (Cargo.lock) and the installed `node_modules`. This list is not a legal review. Where a line says "not verified", the license text was not read from the shipped artifact.

Trispr Flow Lite itself: MIT, see `LICENSE` (owner decision 2026-11-25).

## Rust crates (direct dependencies, `src-tauri/Cargo.toml`)

| Crate | Version | License (Cargo metadata) | Source |
|---|---|---|---|
| tauri | 2.12.7 | Apache-2.0 OR MIT | https://github.com/tauri-apps/tauri |
| tauri-build | 2.7.6 | Apache-2.0 OR MIT | https://github.com/tauri-apps/tauri |
| tauri-plugin-global-shortcut | 2.4.1 | Apache-2.0 OR MIT | https://github.com/tauri-apps/plugins-workspace |
| tauri-plugin-single-instance | 2.5.5 | Apache-2.0 OR MIT | https://github.com/tauri-apps/plugins-workspace |
| serde | 1.0.229 | MIT OR Apache-2.0 | https://github.com/serde-rs/serde |
| serde_json | 1.0.154 | MIT OR Apache-2.0 | https://github.com/serde-rs/json |
| log | 0.4.35 | MIT OR Apache-2.0 | https://github.com/rust-lang/log |
| cpal | 0.15.3 | Apache-2.0 | https://github.com/rustaudio/cpal |
| hound | 3.5.1 | Apache-2.0 | https://github.com/ruuda/hound |
| tauri-plugin-dialog | 2.8.4 | Apache-2.0 OR MIT | https://github.com/tauri-apps/plugins-workspace |
| zip (feature `updater`) | 9.8.1 | MIT | https://github.com/zip-rs/zip2 |
| sha2 (feature `updater`) | 0.10.9 | MIT OR Apache-2.0 | https://github.com/RustCrypto/hashes |
| native-tls (feature `updater`) | 0.2.18 | MIT OR Apache-2.0 | https://github.com/rust-native-tls/rust-native-tls |
| global-hotkey (dev dependency, tests only) | 0.8.0 | Apache-2.0 OR MIT | https://github.com/tauri-apps/global-hotkey |
| ureq | 2.12.1 | MIT OR Apache-2.0 | https://github.com/algesten/ureq |
| windows-sys | 0.61 | MIT OR Apache-2.0 (from memory, not verified here) | https://github.com/microsoft/windows-rs |
| windows (optional, feature `vocab`) | 0.62 | MIT OR Apache-2.0 (from memory, not verified here) | https://github.com/microsoft/windows-rs |

Transitive crates: 542 packages in the dependency graph (Cargo.lock, 2026-11-25) of `cargo metadata`, all platforms. License expressions seen: MIT, Apache-2.0 and their combinations (most), Unicode-3.0, BSD-3-Clause, ISC, Zlib, Unlicense, CC0-1.0, 0BSD, and MPL-2.0 (7 packages: cssparser x2, cssparser-macros, dtoa-short, option-ext, selectors x2). Every package reports a license. Two (`r-efi` 5.3.0 and 6.0.0) offer `LGPL-2.1-or-later` as an alternative to MIT OR Apache-2.0. Not reduced to the Windows build and not reviewed per package. Regenerate: `cargo metadata --manifest-path src-tauri/Cargo.toml --format-version 1`.

## npm packages (direct, `package.json`)

| Package | Version | License | Note |
|---|---|---|---|
| @tauri-apps/api | 2.12.5 | Apache-2.0 OR MIT | bundled into the frontend |
| @tauri-apps/plugin-dialog | 2.8.4 | MIT OR Apache-2.0 | bundled into the frontend |
| typescript | 7.0.2 | Apache-2.0 | dev only, not shipped |
| vite | 8.3.8 | MIT | dev only; its bundled output ships, its dependencies are not reviewed |

## Components outside this repository

Engine and models are taken from `spikes/` and a local path today. Downloader and installer come later; versions here are the ones used in development and measurement.

| Component | Used version | License | Source | Checked |
|---|---|---|---|---|
| whisper.cpp (`whisper-server`, Vulkan pack) | 1.9.5 build (pack from the old Trispr Flow release `whisper-runtime-v1.9.5`) | MIT | https://github.com/ggml-org/whisper.cpp | Upstream license from knowledge, not read from the pack; the pack contains `LICENSE-LLVM-OpenMP` for its OpenMP runtime |
| llama.cpp (`llama-server`) | b12569 | MIT | https://github.com/ggml-org/llama.cpp | From knowledge, pack contents not inspected |
| Whisper large-v3-turbo (ggml) | `ggml-large-v3-turbo.bin` | MIT (OpenAI Whisper) | https://huggingface.co/ggerganov/whisper.cpp | Not verified |
| Qwen3.5-4B Q4_K_M (GGUF, unsloth) | `Qwen3.5-4B-Q4_K_M.gguf` | Apache-2.0 expected | https://huggingface.co/unsloth/Qwen3.5-4B-GGUF | Not verified; read the model card before shipping |
| Gemma 4 E4B (measurement only, not default) | QAT Q4_0 GGUF | Gemma terms of use (not an OSI license) | https://huggingface.co/google/gemma-4-E4B-it-qat-q4_0-gguf | Not verified; relevant only if it becomes a shipped model |

Open before any public release: read the license files inside each shipped archive and each model card, ship them with the installer, and replace the "from knowledge" entries.
