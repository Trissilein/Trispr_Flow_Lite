# Third-party notices

State: 2026-11-25. Checked against `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock`, `package-lock.json` and `components/manifest.json` of this repository. Versions and licences come from `cargo metadata`, not from memory. This is not a legal review.

Trispr Flow Lite itself: MIT, see `LICENSE`.

What this lists: what ends up in the installer (the Rust crates linked into `trispr-flow-lite.exe` and the npm packages bundled into its frontend) and what the app downloads on the user's request (speech engine, models, refinement runtime). Downloaded components are not part of the installer and are not redistributed by this project's repository; they come from their own upstream sources, under their own licences, listed below.

## Rust crates in the Windows build

Full list with version and licence per crate: [docs/THIRD_PARTY_CRATES.md](docs/THIRD_PARTY_CRATES.md) (generated). Regenerate after any dependency change:

```
node tools/gen-third-party.mjs
```

The script uses `cargo metadata --locked --filter-platform x86_64-pc-windows-msvc` for versions and licences and `cargo tree -e normal --target x86_64-pc-windows-msvc` for the linked set (normal dependencies only: build scripts, dev dependencies and other platforms are not shipped and are left out). Two feature sets: default (all modules) and `--no-default-features`. The installer is built with all modules on.

Summary (default features, 277 crates; 235 with `--no-default-features`; counts as of the working tree on 2026-11-25, includes `tauri-plugin-updater` for the app self-update, regenerate before release):

| Licence family | Crates |
|---|---|
| MIT and/or Apache-2.0 (single, dual or `OR` with one of Unlicense, Zlib, 0BSD, CC0-1.0, MIT-0) | 246 |
| Unicode-3.0 (also `(MIT OR Apache-2.0) AND Unicode-3.0`) | 19 |
| MPL-2.0 | 5 |
| BSD-3-Clause (alone, `OR Apache-2.0`, or with MIT) | 6 |
| Zlib | 1 |

Every crate in the set reports a licence expression; none is GPL, LGPL or AGPL, and none is missing. The exact expressions, one count per distinct expression, are at the top of the generated file.

MPL-2.0 crates (file-level copyleft; used unmodified, as transitive dependencies): `cssparser`, `cssparser-macros`, `dtoa-short`, `option-ext`, `selectors`. Source: https://crates.io/crates/NAME (for example https://crates.io/crates/cssparser).

### Direct dependencies

From `[dependencies]`, `[target.'cfg(windows)'.dependencies]` and `[build-dependencies]` of `src-tauri/Cargo.toml`; versions from `Cargo.lock`.

| Crate | Version | Licence (Cargo metadata) | Feature | Source |
|---|---|---|---|---|
| tauri | 2.12.7 | Apache-2.0 OR MIT | always | https://github.com/tauri-apps/tauri |
| tauri-build (build script) | 2.7.6 | Apache-2.0 OR MIT | always | https://github.com/tauri-apps/tauri |
| tauri-plugin-global-shortcut | 2.4.1 | Apache-2.0 OR MIT | always | https://github.com/tauri-apps/plugins-workspace |
| tauri-plugin-single-instance | 2.5.5 | Apache-2.0 OR MIT | always | https://github.com/tauri-apps/plugins-workspace |
| tauri-plugin-dialog | 2.8.4 | Apache-2.0 OR MIT | always | https://github.com/tauri-apps/plugins-workspace |
| tauri-plugin-updater | 2.14.1 | Apache-2.0 OR MIT | `updater` | https://github.com/tauri-apps/plugins-workspace |
| serde | 1.0.229 | MIT OR Apache-2.0 | always | https://github.com/serde-rs/serde |
| serde_json | 1.0.154 | MIT OR Apache-2.0 | always | https://github.com/serde-rs/json |
| log | 0.4.35 | MIT OR Apache-2.0 | always | https://github.com/rust-lang/log |
| cpal | 0.15.3 | Apache-2.0 | always | https://github.com/rustaudio/cpal |
| hound | 3.5.1 | Apache-2.0 | always | https://github.com/ruuda/hound |
| ureq | 2.12.1 | MIT OR Apache-2.0 | always | https://github.com/algesten/ureq |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 | always (Windows) | https://github.com/microsoft/windows-rs |
| windows | 0.62.2 | MIT OR Apache-2.0 | `vocab` | https://github.com/microsoft/windows-rs |
| zip | 9.8.1 | MIT | `updater` | https://github.com/zip-rs/zip2 |
| sha2 | 0.10.9 | MIT OR Apache-2.0 | `updater` | https://github.com/RustCrypto/hashes |
| native-tls | 0.2.18 | MIT OR Apache-2.0 | `updater` | https://github.com/rust-native-tls/rust-native-tls |

Not shipped: `global-hotkey` 0.8.0 is listed in `[dev-dependencies]` for a test only; the same version is nevertheless linked, as a dependency of `tauri-plugin-global-shortcut` (Apache-2.0 OR MIT), and is in the generated list. `native-tls` uses Windows' own TLS (schannel, `schannel` 0.1.30, MIT), so no TLS library is bundled.

## npm packages

`package-lock.json`, entries without `"dev": true`: two packages, both bundled into the frontend.

| Package | Version | Licence | Source |
|---|---|---|---|
| @tauri-apps/api | 2.12.5 | Apache-2.0 OR MIT | https://github.com/tauri-apps/tauri |
| @tauri-apps/plugin-dialog | 2.8.4 | MIT OR Apache-2.0 | https://github.com/tauri-apps/plugins-workspace |

Not shipped, build tools only (`devDependencies`: `@tauri-apps/cli` 2.12.4, `typescript` 7.0.2, `vite` 8.3.8, and their dependencies). Vite's bundled output is the frontend; the plain TypeScript source of this project is MIT. They are not listed individually because none of their code ends up in the installer. If a build step ever copies a runtime helper from them into `dist/`, add it here. Checked 2026-11-25: the built `dist/assets/*.js` hold no block comments, licence banners or SPDX lines, so no library name hides in them.

No web fonts, icon fonts or image libraries are used: the UI uses the system font stack; the icons in `design/icons/final` are the project's own.

## Components the app downloads at runtime (not bundled)

The installer contains none of these. The app downloads them from the user's click on "Download" (first-run card or Engine, Updates), verifies size and sha256 against `components/manifest.json` and keeps them under `%LOCALAPPDATA%\TrisprFlowLite\components`. Sizes are from the manifest.

| Component | Version | Size | Licence | Where the licence was read |
|---|---|---|---|---|
| whisper.cpp, `whisper-server` (Vulkan build) | 1.9.5 | 16 MB (zip) | MIT, copyright 2023-2026 The ggml authors | https://github.com/ggml-org/whisper.cpp/blob/master/LICENSE |
| llama.cpp, `llama-server` (Vulkan build) | b12569 | 39 MB (zip) | MIT, copyright 2023-2026 The ggml authors | https://github.com/ggml-org/llama.cpp/blob/master/LICENSE |
| Whisper large-v3 turbo (`ggml-large-v3-turbo.bin`), default | 1 | 1,625 MB | MIT (OpenAI Whisper, copyright 2022 OpenAI) | https://github.com/openai/whisper/blob/main/LICENSE; model card https://huggingface.co/ggerganov/whisper.cpp states `license: mit` |
| Whisper large-v3 turbo q8 (`ggml-large-v3-turbo-q8_0.bin`) | 1 | 874 MB | same | same |
| Whisper small (`ggml-small.bin`) | 1 | 488 MB | same | same |
| Whisper tiny (`ggml-tiny.bin`) | 1 | 78 MB | same | same |
| Qwen3.5 4B, Q4_K_M GGUF (unsloth), default refinement model | 1 | 2,741 MB | Apache-2.0 | https://huggingface.co/unsloth/Qwen3.5-4B-GGUF (`license: apache-2.0`); upstream https://huggingface.co/Qwen/Qwen3.5-4B (`license: apache-2.0`) |
| Gemma 4 E2B, QAT Q4_0 GGUF (Google) | 1 | 3,350 MB | Apache-2.0 | https://huggingface.co/google/gemma-4-E2B-it-qat-q4_0-gguf (`license: apache-2.0`) |

The catalogue is exactly this list: four speech models and two refinement models (`components/manifest.json`, checked 2026-11-25). Other models from earlier measurements are not offered by the app and are not listed.

"Check now" asks only GitHub for a newer version of the app itself (the signed installer, `releases/latest/download/latest.json`). whisper.cpp and llama.cpp reach the app only inside our own releases and pinned manifest.

Users may also point the app at their own engine folder or model file; those are theirs and are not covered here.

### Open items

- The engine pack `whisper-vulkan` (`whisper-vulkan-win64.zip`) is built by `.github/workflows/engine-pack.yml` from the whisper.cpp tag v1.9.5 (pinned by commit), without OpenMP, and carries `LICENSE-whisper.cpp` (MIT, the ggml authors) next to its six files (`whisper-server.exe`, `whisper.dll`, `ggml.dll`, `ggml-base.dll`, `ggml-cpu.dll`, `ggml-vulkan.dll`). Until the owner has run the workflow and published the pack, `components/manifest.json` still marks it `available: false` with the checksum of the earlier pack; when it is published, re-read the licence file inside the zip against this list.
- The llama.cpp zip `llama-b12569-bin-win-vulkan-x64.zip` (53 files, read 2026-11-25 from the copy in `spikes/llama`) holds one licence file: `LICENSE-LLVM-OpenMP` for `libomp.dll` (LLVM OpenMP runtime, Apache-2.0 with LLVM Exceptions). It holds no licence file for llama.cpp itself. llama.cpp is MIT, copyright 2023-2026 The ggml authors (GitHub licence API of `ggml-org/llama.cpp`, 2026-11-25); that text is given below, because the zip does not carry it. The same MIT text is whisper.cpp's.
- Model licences, read from the Hugging Face API on 2026-11-25 (all models public, not gated): `Qwen/Qwen3.5-4B` has a `LICENSE` file (Apache-2.0). `unsloth/Qwen3.5-4B-GGUF`, `google/gemma-4-E2B-it-qat-q4_0-gguf` and `ggerganov/whisper.cpp` have no licence file, only the licence in the model card metadata (`apache-2.0`, `apache-2.0`, `mit`). The licence texts are therefore not shipped by the model repositories; the terms are those named in the table. The models are downloaded from there by the user and are not part of the installer.
- The Whisper weights are published by OpenAI under MIT; the ggml conversions are by ggerganov. Model URLs point to the `main` branch, not a commit (see `docs/STATUS.md`, F10); the sha256 in the manifest pins the content.
- Microsoft Edge WebView2 and the Windows system libraries are not distributed by this project (the installer's bootstrapper downloads WebView2 if it is missing; Windows 11 has it).

## Licence text of whisper.cpp and llama.cpp (MIT)

Both projects carry the same text, copyright 2023-2026 The ggml authors (copied from their repositories on 2026-11-25). The app downloads their binaries; it does not link or bundle them.

```
MIT License

Copyright (c) 2023-2026 The ggml authors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
