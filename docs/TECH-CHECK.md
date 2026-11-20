# Technical check

Started 2026-11-20. This file records what was found for each question in [PLAN.md](PLAN.md), what was measured, and what is still open. A finding marked "research" comes from documentation and source code and was not tried here. A finding marked "measured" was run on real hardware.

## Summary

| # | Question | Result | Basis | State |
|---|---|---|---|---|
| T1 | Whisper as child process or in-process | Child process (`whisper-server`). Vulkan is the standard engine. CUDA stays available as an on-demand pack. | research and measured | decided; second measurement on the home PC open |
| T2 | Live transcript | Separate small preview model, built as a removable module. Must handle mixed German and English. | research | to be tried |
| T3 | VAD | No usable native VAD on Windows or macOS. Use the VAD built into whisper.cpp. | research | proposed |
| T4 | Refinement runtime | `llama-server` from llama.cpp instead of Ollama. Half a second per dictation on NVIDIA with Vulkan. | measured | decided |
| T5 | Microphone open permanently | Not started. | | open |
| T6 | Overlay as webview or native | Webview, kept alive while the app runs. Costs about 90 MB. | measured | decided |
| T7 | Stay on Tauri 2 | Yes. Tauri 3 is still alpha. Idle memory not measured yet. | research | proposed |
| T8 | Hooks for vocabulary learning | Not started. | | open |
| T9 | App update | Tauri updater with an unsigned per-user install. Downloads come from a public repository that holds only releases. | research | decided |
| T10 | Interface reference | Ten tools reviewed. Findings below. | research | input for the feature interview |
| T11 | Component updates | Signed manifest and a small own updater. No existing library fits. | research | proposed |
| T12 | Outdated and vulnerable components | Dependabot for packages, one own weekly CI job for engines and models. | research | proposed |
| T13 | Model swap | Works in `llama-server` without own code, 7 s on NVIDIA. Whisper side not tried. | measured | proposed |
| T14 | Installer on a bare system | Ten causes found in the old code. New layout proposed. | research | proposed |

## Measured on the office PC

Machine: Intel Core Ultra 7 265H, NVIDIA RTX PRO 2000 (8 GB, driver 621.24), Intel Arc Pro 140T, 32 GB RAM. Model `ggml-large-v3-turbo` (1.5 GB, not quantized). Warm `whisper-server`, three clips of 2 to 5 seconds, five requests each after one warm-up. Times are the full HTTP request.

| Engine | Device | Clean run | First run, GPU shared with the old app |
|---|---|---|---|
| CUDA 13 (engine from the old dev folder) | NVIDIA | 0.18 to 0.25 s | 0.18 to 0.27 s |
| Vulkan (pinned 1.9.5) | NVIDIA | 0.17 to 0.24 s | 0.66 to 0.72 s |
| Vulkan (pinned 1.9.5) | Intel Arc | 0.76 to 0.89 s | 0.77 to 0.92 s |
| CPU only (pinned 1.9.5, `-ng`) | CPU | not repeated | 13.4 to 14.2 s |

Correction, same day: the first run was taken while the old Trispr Flow app was open and held 5.2 GB of the NVIDIA card's 8 GB. It showed CUDA about 3.5 times faster than Vulkan. That was wrong. With the old app closed, Vulkan and CUDA are equally fast on this card.

What this shows:

- On this NVIDIA card CUDA has no speed advantage over Vulkan for Whisper. The 500 MB CUDA pack buys nothing here.
- One observation speaks for CUDA: when the GPU was shared with another heavy app, Vulkan slowed down to about 0.7 s and CUDA did not. This was seen once and not investigated.
- Vulkan on an integrated Intel GPU takes about 0.8 s. Vulkan alone is a usable path for every GPU vendor.
- The full turbo model on CPU is not usable.
- On a laptop with two GPUs, Vulkan lists the NVIDIA card first and uses it.

Limits of this measurement: the CUDA engine and the Vulkan engine are different builds (the CUDA one is older than 1.9.5), the clips are short, there is one NVIDIA card and no AMD GPU here.

Found by accident: the Vulkan engine in the old dev folder (`src-tauri/bin/vulkan`, built 2026-02-07) crashes on this PC with "Illegal instruction", in both `whisper-cli` and `whisper-server`. The pinned 1.9.5 build runs. The likely cause is that the old build was compiled for the CPU of the machine it was built on. This is the kind of failure a bare-system installer must rule out: engines must be built for a baseline CPU or with CPU dispatch.

## T1: Whisper stays a child process

- The in-process route (`whisper-rs`) is eight months behind upstream and links one GPU backend statically. One executable could not serve both GPU vendors.
- A failed assertion inside the engine calls `abort()`. In-process that ends the app. As a child process it costs a restart.
- Ending the child frees all VRAM for certain.
- Built with `GGML_BACKEND_DL=ON`, one engine build loads CUDA or Vulkan at runtime and skips a backend whose libraries are missing. This gives a small base pack (about 16 MB with Vulkan) and an optional CUDA pack (about 500 MB, of which about 400 MB is NVIDIA's cuBLAS and cannot be reduced).
- `whisper-server` has no streaming output and handles one request at a time.
- Upstream publishes no Windows CUDA 13 binaries. We keep our own build pipeline for the engine.

## T2: Live transcript

- Recommended shape: a small streaming model produces grey preview text while speaking; `large-v3-turbo` produces the final text on release.
- Candidate from research: Moonshine streaming (MIT, runs on CPU, about 122 MB for the German model). Its models are per language.
- Requirement added by the owner on 2026-11-20: the preview must cope with mixed German and English. A German-only model is probably not enough. It may be tried anyway.
- Requirement added by the owner on 2026-11-20: the live transcript is built as a module that can be removed without touching the rest.
- Alternatives to try if a per-language model fails on mixed speech: a small multilingual Whisper model re-transcribing a sliding window, or a multilingual streaming model through sherpa-onnx (about 1.4 GB, heavier).
- To measure: preview quality on our own mixed German and English dictations, CPU load, delay.

## T3: VAD

- Windows: the only OS-level VAD is a Vista-era audio effect that also alters the audio. Not suitable.
- macOS: speech detection exists only inside Apple's own transcriber. Not usable on its own.
- whisper.cpp has Silero VAD built in since 1.7.6 (model file 885 KB). It needs no extra dependency and works on both platforms.
- Push-to-talk needs no VAD. Releasing the key ends the recording.
- Hands-free mode needs a live signal. Start with a plain energy threshold and add a small pure-Rust VAD only if that proves too crude.

## T4: Refinement runtime

| | `llama-server` with Vulkan | Ollama |
|---|---|---|
| Download | about 61 MB | 1,543 MB |
| Model source | GGUF files from Hugging Face | own registry |
| Unload when idle | built in | built in |
| Security advisories published by the project | yes | none; information only through third parties |
| Release rhythm | many builds per day, so always pin one | about one every three days |

- Recommendation: `llama-server`, Vulkan build for everyone, started as a child process on a random local port with a per-start key.
- Model candidates for 4 to 8 GB VRAM: Gemma 4 E4B (4.8 GB, same family as today), Gemma 4 E2B (3.1 GB), Qwen3.5-4B (2.6 GB). German quality is not verified for any of them and must be tested with our own dictations.
- Model files are pinned by checksum, because the model file parser is where llama.cpp has had most of its security bugs.
- To measure: cold start, VRAM with Whisper loaded at the same time, Vulkan speed for short outputs.

## T9: App update

- The Tauri updater checks its own signature only. Windows code signing is not required.
- Decided: a second, public repository holds only installers, engine packs and the manifest. The source repository stays private. No token is needed in the app.

| Option | Cost |
|---|---|
| Public repository that holds only releases | No token. Installers are publicly downloadable. |
| Private releases repository and a read token inside the app | Token can be extracted from the app and expires. |
| Own web space | Needs hosting. |

## T10: Interface reference

Baseline that nearly every dictation tool shares: one key held to talk, text lands at the cursor, Esc cancels, a small floating bar with a waveform, a start sound, and very short presses are ignored as accidents.

Worth adopting:

- Move the overlay by dragging, with snap zones at the screen edges.
- Double-tap on the push-to-talk key switches to hands-free.
- Live text as one line in the same bar, can be switched off.
- Vocabulary learning as a suggestion with Add or Dismiss that lapses after ten seconds.
- Errors shown in the bar itself.
- A short Undo after a cancel.

Left out: accounts, per-app modes, voice commands, snippets, debug controls.

### Further overlay interactions

Collected on 2026-11-20 as input for the feature interview. All of them depend on one unproven point: the overlay must accept a click without taking keyboard focus from the target app. That is the first thing to test (M9).

Best value for 1.0:

- Copy or paste the last dictation again. Recovers from every failed paste.
- Target chip: icon and name of the app the text will go to, shown while recording.
- Retry and Copy on an error, working on the audio kept in memory.
- Language chip: force German or English for one take. Adds no setting.
- Visible stop and cancel buttons in hands-free mode.

Tempting, but later:

- Removing a word from the live text by clicking it. Preview and final text can disagree.
- Swapping raw and cleaned text inside the target app after the paste. Undoing a paste differs per app.
- Overlay that follows the text caret. The caret position is unreliable in browsers and Electron apps.

## M4: `llama-server` in practice (measured 2026-11-20)

Build b12569, Vulkan, router mode with `--models-max 1 --sleep-idle-seconds 20`. Download is 61 MB (CPU and Vulkan archives, checksums match the GitHub release), 106 MB unpacked. Five dictation-like sentences, German, English and mixed, 22 to 30 output tokens each.

Run on the Intel Arc GPU (integrated, shared memory):

| | Qwen3.5-4B Q4_K_M (2.6 GB) | Gemma 4 E4B Q4_0 (4.8 GB) |
|---|---|---|
| First request, model read from disk | 36.9 s | 27.7 s |
| Warm request | 1.5 to 2.3 s | 1.6 to 1.9 s |
| First request after idle sleep | not measured | 9.6 s |
| Swap to the other model | 14.0 s | not measured |

What works:

- Router mode finds the model files in a folder, loads on first use, swaps when another model is named in the request and unloads after the idle time. No code of our own was needed for any of it.
- The router process itself starts in about one second.
- Thinking output is switched off per request with `chat_template_kwargs: {"enable_thinking": false}`. The start option `--reasoning-budget 0` alone did not stop Gemma from writing its reasoning into the answer.

What does not work yet:

- Text quality with the first prompt draft. Both models translated the German half of a mixed sentence into English, and both kept spoken self-corrections ("next week, no wait, the week after"). Prompt and model choice need their own test with real dictations.
- A cold load of 10 to 37 seconds is too long to wait for at paste time. The existing rule stays: paste the raw text when refinement misses its deadline, and warm the model when the app starts or refinement is switched on.

Run on the NVIDIA card (8 GB, old app closed, 0.5 GB in use before the start):

| | Qwen3.5-4B Q4_K_M | Gemma 4 E4B Q4_0 |
|---|---|---|
| First request, model read from disk | 8.8 s | 8.0 s |
| Warm request | 0.50 to 0.61 s | 0.47 to 0.57 s |
| First request after idle sleep | not measured | 5.3 s |
| Swap to the other model | 7.2 s | not measured |
| VRAM while loaded | 6.1 GB | 5.1 GB |
| VRAM after idle sleep | 0.1 GB | 0.1 GB |

- Vulkan is fast enough for refinement on NVIDIA: about half a second per dictation. CUDA is not needed for this step.
- Idle sleep and server exit give the VRAM back completely.
- VRAM use depends almost entirely on the context size. The server default gave each model a context of 100,000 tokens or more in four parallel slots. With `-c 4096 --parallel 1` (measured as M11, Whisper loaded on the same card):

| | VRAM |
|---|---|
| Whisper `large-v3-turbo` over Vulkan | 1.9 GB |
| Qwen3.5-4B, context 4096 | 2.9 GB |
| Gemma 4 E4B, context 4096 | 3.0 GB |
| Both engines loaded | about 4.8 GB plus what the desktop uses |

  Speed is unchanged (0.45 to 0.62 s warm). This fits an 8 GB card with room to spare and a 6 GB card narrowly.
- An earlier run with the old Trispr Flow app still open (5.2 GB occupied) took 44 seconds per answer. Two GPU apps on one 8 GB card do not fit. The new app must check free VRAM before it loads a model.

## M9 and M6: overlay click without focus, overlay memory (measured 2026-11-20)

Spike with Tauri 2.12.7, tao 0.37.3, wry 0.57.3, WebView2 157. Real mouse and keyboard input against Notepad, five runs per case.

| Window setup | Click reaches the page | Notepad keeps focus | Typed character lands in Notepad |
|---|---|---|---|
| Normal window | 5/5 | 0/5 | 0/5 |
| `focusable(false)` | 5/5 | 5/5 | 5/5 |
| `focusable(false)` plus extra window styles set by hand | 5/5 | 5/5 | 5/5 |
| Extra window styles only | 5/5 | 0/5 | 0/5 |

- One builder call is enough: `.focusable(false)`. No Win32 code of our own is needed. Styles set by hand are overwritten by the window library anyway.
- Showing, hiding, resizing and moving the overlay never took focus.
- Dragging the overlay with the mouse works and does not take focus.
- All click-based overlay ideas are therefore possible.
- Tested only against Notepad, on one monitor at 100 % scaling. Browsers, Electron apps, elevated windows, several monitors and other scaling factors are open.

Memory of the whole process tree (private working set):

| State | Memory |
|---|---|
| Tray only, no window | 1.7 MB |
| Overlay webview created, hidden | 90.9 MB |
| Overlay visible | 92.7 MB |

- The webview costs about 90 MB from the moment it is created. Hiding it frees nothing.
- This is the cost of answering T6 with "webview". Options: accept 90 MB while the app runs, create the overlay at the first dictation and destroy it after an idle period, or draw the overlay natively. The creation time of the webview was not measured, and it decides whether the second option is usable (M12).

## T11 and T12: Updates and warnings

- Manifest in the repository, signed with minisign, with a sequence number so an old manifest cannot be replayed. Per component: version, URL, size, checksum per file, and a minimum safe version.
- The app verifies the manifest, downloads to a staging folder, swaps only while idle, runs a self-test and restores the previous folder on failure.
- Dependabot covers Rust crates, npm packages and GitHub Actions.
- No tool covers llama.cpp, whisper.cpp, CUDA libraries or models as shipped binaries. One own scheduled CI job checks upstream releases and advisory lists and opens a pull request or an issue.

## T14: Installer on a bare system

Why reinstalling does not repair the old app (evidence in the old repository):

1. Install folder and data folder are the same directory. The uninstaller removes only the files it installed, so a downloaded engine and the saved backend choice survive every reinstall.
2. Two engine copies can exist (bundled and downloaded). The bundled one always wins, even when it is stale or broken, and the status display checks a different copy than dictation uses.
3. The engine needs the Visual C++ runtime. Nothing installs it. When it is missing, the app reports a CUDA failure, switches to Vulkan permanently and fails again.
4. A bundled CUDA engine is never test-run before the first dictation.
5. A failed CUDA attempt is remembered until the app restarts, and a fallback to Vulkan is saved permanently.
6. Downloads have no proxy support, no resume and no retry on the final rename.
7. The engine cannot start at all on a machine without a Vulkan loader, even for CPU use.
8. The installer test covers only a fresh silent install on a developer machine.

Proposed layout for Trispr Flow Lite:

- Install folder holds only our files, including the Vulkan engine (about 16 MB), built for a baseline CPU and without a dependency on an installed Visual C++ runtime. It is rewritten on every install. No engine download is needed before the first dictation.
- A GPU is required. A machine without a usable Vulkan device gets one clear message instead of a slow app.
- Data folder is separate: settings, models, downloaded engine packs, logs, history.
- WebView2 bootstrapper is embedded in the installer (about 2 MB).
- First run test-runs the bundled engine and probes the GPU in-process. NVIDIA users are offered the CUDA pack as an optional download. A pack is checksum-verified and test-run before it is activated.
- One file names the active engine. One resolver reads it. No search order.
- One "Repair speech engine" action deletes the downloaded packs and fetches them again.

## Still to measure

| # | What | Where |
|---|---|---|
| M1 | CUDA against Vulkan with the same engine version, longer clips, a second NVIDIA card, and with the GPU under load from another app | office PC and home PC |
| M2 | Vulkan on an AMD GPU | second machine needed |
| M3 | Preview model on mixed German and English dictations | office PC |
| M12 | Time to create the overlay webview on demand | office PC |
| M10 | Refinement prompt and model choice on real mixed dictations | office PC |
| M5 | Microphone start delay (T5) | office PC and home PC |
| M6 | Idle memory of the app with and without the overlay webview (T6, T7) | office PC |
| M7 | Hooks active only after a paste (T8) | office PC |
| M8 | Installer test matrix on clean virtual machines | to be set up |
| M13 | Overlay click without focus in browsers, Electron apps, on several monitors and at other scaling | office PC and home PC |

## Decisions

| Date | Decision |
|---|---|
| 2026-11-20 | Live transcript must handle mixed German and English and is built as a removable module. |
| 2026-11-20 | Vulkan is the standard engine for every GPU. CUDA is an optional pack that NVIDIA users can add. |
| 2026-11-20 | Refinement runs on `llama-server`. Ollama is dropped. |
| 2026-11-20 | Updates come from a public repository that holds only releases. |
| 2026-11-20 | A GPU is required. There is no CPU fallback. |
| 2026-11-20 | After the corrected measurement: CUDA stays as an on-demand pack. It is measured again on the home PC before more work goes into it. |
| 2026-11-20 | The overlay is a webview that stays alive while the app runs. About 90 MB are accepted. |
