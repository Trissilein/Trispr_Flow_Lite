# Technical check

Started 2026-11-20. This file records what was found for each question in [PLAN.md](PLAN.md), what was measured, and what is still open. A finding marked "research" comes from documentation and source code and was not tried here. A finding marked "measured" was run on real hardware.

## Summary

| # | Question | Result | Basis | State |
|---|---|---|---|---|
| T1 | Whisper as child process or in-process | Child process (`whisper-server`). Vulkan is the standard engine. CUDA gave no speed advantage on two NVIDIA cards. | research and measured | decided; CUDA stays an optional installer pack, off by default (see "CUDA pack in the installer") |
| T2 | Live transcript | Separate small preview model, built as a removable module. Must handle mixed German and English. | research | to be tried |
| T3 | VAD | No usable native VAD on Windows or macOS. Use the VAD built into whisper.cpp. | research | proposed |
| T4 | Refinement runtime | `llama-server` from llama.cpp instead of Ollama. Half a second per dictation on NVIDIA with Vulkan. | measured | decided |
| T5 | Microphone open permanently | Two modes, switchable in settings. A: stream always open, ring buffer gives pre-roll, grace time at the end. B: push-to-talk only, stream opens on key press. Proposed default A, to be confirmed. | measured (M5) and decided by the owner 2026-11-21 | decided; default to be confirmed (see "T5: Microphone modes") |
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

## Measured on the home PC (M1, 2026-11-21)

Machine: NVIDIA GeForce RTX 5070 Ti (16 GB, driver 621.24, CUDA 13.5), Windows 11. Both engines are the pinned whisper.cpp 1.9.5 build from release `whisper-runtime-v1.9.5` (`vulkan` 15 MB, `cuda` 486 MB), so the comparison is like for like. Model `ggml-large-v3-turbo` (1.5 GB, not quantized). Script `tools/measure/whisper-bench.sh`: warm `whisper-server`, three clips (`short_bg_noise`, `short_de_like`, `short_en_like`), one warm-up and five timed requests each, full HTTP request. Raw output in `spikes/m1/clean.txt` and `spikes/m1/loaded.txt` (not in git).

Before the runs: the old Trispr Flow, Ollama, llama-server and any game were closed (WoW had been running and was closed first; a first attempt was aborted for that reason). Remaining load: Wallpaper Engine (335 MB VRAM), Battle.net launcher (about 4 % 3D load, idle UI), desktop. GPU memory in use before each start: 1369 MiB, 0 % utilization.

Clean runs, two rounds, times in seconds:

| Engine | Clip | Round 1 | Round 2 |
|---|---|---|---|
| Vulkan | bg_noise | 0.180 (first) 0.069 0.067 0.066 0.066 | 0.061 0.063 0.061 0.064 0.061 |
| Vulkan | de_like | 0.048 0.051 0.049 0.049 0.049 | 0.045 0.046 0.046 0.046 0.046 |
| Vulkan | en_like | 0.048 0.049 0.049 0.049 0.047 | 0.046 0.046 0.047 0.048 0.046 |
| CUDA 13 | bg_noise | 0.064 0.064 0.063 0.063 0.066 | 0.063 0.069 0.066 0.066 0.064 |
| CUDA 13 | de_like | 0.047 0.046 0.047 0.046 0.045 | 0.046 0.045 0.046 0.047 0.046 |
| CUDA 13 | en_like | 0.046 0.048 0.048 0.047 0.052 | 0.046 0.048 0.047 0.045 0.047 |

GPU shared with a synthetic load, two rounds. No game was started (the user's game was closed and not relaunched). Load: a second Vulkan `whisper-server` on the same card, port 8198, answering back-to-back requests in a loop. GPU memory 3.2 GB, GPU utilization 39 % at start and 76 % at the end.

| Engine | Clip | Round 1 | Round 2 |
|---|---|---|---|
| Vulkan | bg_noise | 0.094 0.098 0.089 0.095 0.091 | 0.071 0.071 0.071 0.074 0.074 |
| Vulkan | de_like | 0.082 0.084 0.070 0.049 0.054 | 0.075 0.080 0.063 0.078 0.074 |
| Vulkan | en_like | 0.067 0.082 0.078 0.054 0.052 | 0.049 0.055 0.064 0.069 0.084 |
| CUDA 13 | bg_noise | 0.108 0.107 0.106 0.110 0.098 | 0.107 0.109 0.112 0.102 0.101 |
| CUDA 13 | de_like | 0.089 0.086 0.086 0.084 0.083 | 0.087 0.084 0.085 0.084 0.084 |
| CUDA 13 | en_like | 0.080 0.086 0.086 0.087 0.084 | 0.087 0.087 0.090 0.086 0.086 |

What this shows:

- Clean: Vulkan and CUDA are equally fast with the same engine version, 0.045 to 0.066 s per clip. This confirms the corrected office result on a second, much faster NVIDIA card. The only outlier is the very first Vulkan request after start (0.18 s), a one-time cost that CUDA did not show.
- Under a synthetic compute load on the same card, both engines slow down to roughly 0.05 to 0.11 s. Vulkan was not worse than CUDA. It was equal or somewhat faster, and its times varied more (0.049 to 0.098 s); CUDA stayed steady at 0.083 to 0.112 s.
- The office observation (Vulkan 0.2 s to 0.7 s when sharing the GPU, CUDA unchanged) was not reproduced. Its cause was probably memory pressure on an 8 GB card with the old app holding 5.2 GB, not the engine type. Here 16 GB were never under pressure, so this measurement does not test that case.
- Conclusion for T1: the CUDA pack (about 500 MB) buys no measurable speed for Whisper on either NVIDIA card tested. Vulkan alone is enough for speed.

Limits: the load was a second whisper-server, not a game, and compute-only; the clips are 2 to 5 seconds; both NVIDIA cards are recent; no AMD GPU and no card with less than 8 GB; one round pair per condition on one boot.

### Transcript quality, CUDA against Vulkan (M1Q, 2026-11-21)

Question: does CUDA change what Whisper writes? Same engines, model and machine as above (`spikes/rt195/vulkan` and `spikes/rt195/cuda`, whisper.cpp 1.9.5, `ggml-large-v3-turbo`, not quantized). Script `spikes/m1q/run.sh` (not in git): one `whisper-server` per engine, `temperature=0`, `temperature_inc=0`, `language=auto`, JSON response, two runs per clip. Raw texts are in `spikes/m1q/<engine>/<clip>.runN.txt`. Times were not evaluated.

Conditions: WoW was running in parallel (decision by the orchestrator, because texts are compared, not times). GPU memory in use before the start: 6754 MiB of 16 GB; no device or memory error occurred. Old Trispr Flow, Ollama and llama-server were closed.

Clips: only the three clips of `bench/fixtures/short` exist (`short_bg_noise` 5.2 s, `short_de_like` 2.4 s, `short_en_like` 3.1 s). They contain no real speech and have no reference texts, so no WER could be computed on them. As a fourth clip I added `jfk.wav` (11 s, real English speech) from `whisper.cpp/samples` (read only). Its known sentence serves as the reference.

| Clip | Vulkan run 1 = run 2 | CUDA run 1 = run 2 | Vulkan = CUDA |
|---|---|---|---|
| short_bg_noise | ` *Best sound*` | ` *Best sound*` | identical |
| short_de_like | ` .` | ` .` | identical |
| short_en_like | ` .` | ` .` | identical |
| jfk | ` And so, my fellow Americans, ask not what your country can do for you, ask what you can do for your country.` | same text | identical |

Result: 4 clips, 16 transcripts, 8 pairs Vulkan against CUDA, 8 identical, 0 different. Each engine is also deterministic with itself (run 1 = run 2 for every clip). For `jfk` both engines match the reference word for word (WER 0 % after ignoring punctuation and case). That is one clip, so it is a sanity check, not a measured error rate.

Conclusion: no difference in the written text was found. Together with the equal speed above, the CUDA pack buys neither speed nor transcript quality for Whisper on this card.

Limits: three of four clips contain no speech, so they only show that both engines hallucinate the same filler on noise, which is no quality test. Only one real speech clip, English, clean, 11 s. No German speech, no mixed German and English, no long dictation, no quiet or noisy speech. Floating-point results can differ between backends on other inputs, so a bit-identical result on four clips does not prove it for all. One card, one boot.

## T1: Whisper stays a child process

- The in-process route (`whisper-rs`) is eight months behind upstream and links one GPU backend statically. One executable could not serve both GPU vendors.
- A failed assertion inside the engine calls `abort()`. In-process that ends the app. As a child process it costs a restart.
- Ending the child frees all VRAM for certain.
- Built with `GGML_BACKEND_DL=ON`, one engine build loads CUDA or Vulkan at runtime and skips a backend whose libraries are missing. This gives a small base pack (about 16 MB with Vulkan) and an optional CUDA pack (about 500 MB, of which about 400 MB is NVIDIA's cuBLAS and cannot be reduced).
- `whisper-server` has no streaming output and handles one request at a time.
- Upstream publishes no Windows CUDA 13 binaries. We keep our own build pipeline for the engine.

## CUDA pack in the installer (decided 2026-11-21, withdrawn 2026-11-23: not built, code and manifest entry removed; kept as research)

Decision by the owner: Vulkan is the standard. NVIDIA users are offered the CUDA pack in the installer, unticked. We deliver everything ourselves. The user never installs the CUDA Toolkit. Basis: research (sources below) and the measurements M1 and M1Q. Items marked "unverified" were not tried.

**What the pack contains and needs.** `ggml-cuda.dll` links `cudart`, `cublas` and `cublasLt`, no cuDNN. The existing pack (`whisper-runtime-v1.9.5`, built with CUDA 13.3, architectures `75;89;120a`, 509 MB zip) holds `cublas64_13.dll` (52 MB), `cublasLt64_13.dll` (460 MB), `cudart64_13.dll` (0.5 MB), `ggml-cuda.dll` (130 MB) and the engine files. From the system it needs only the NVIDIA driver (`nvcuda.dll`). CUDA 13.x needs driver 580 or newer. Source: https://raw.githubusercontent.com/ggml-org/whisper.cpp/master/ggml/src/ggml-cuda/CMakeLists.txt, https://docs.nvidia.com/cuda/cuda-toolkit-release-notes/index.html

**Redistribution.** `cudart` and `cublas`/`cublasLt` are in Attachment A of the CUDA EULA. Conditions: object code only; inside an application with "material additional functionality"; only that application accesses the files; not distributed as a stand-alone product; our own terms must be consistent with the EULA. cuDNN is not in the list and is not needed. Source: https://docs.nvidia.com/cuda/eula/index.html. This is a reading of the text, not legal advice. Unverified: whether the license file from each NVIDIA archive must ship with the pack (assumed yes, ship it).

**Source and pinning.** NVIDIA publishes one `redistrib_<version>.json` per toolkit release with version, relative path, size and sha256 per component and platform. Newest at the time of writing: `redistrib_13.5.0.json` (2026-11-04) with `cuda_cudart` 13.5.37 (2.7 MB) and `libcublas` 13.10.0.20 (426 MB); older files stay available. Source: https://developer.download.nvidia.com/compute/cuda/redist/. The JSON is unsigned, so the app never trusts it at run time. Rule: the weekly CI job (T12) reads it, builds a candidate pack, runs the self-test on a real NVIDIA card, and only then writes the sha256 values into our signed manifest. No new CUDA version reaches users before that test passes. PyPI is not a source: `nvidia-cublas` 13.10.1.6 has Linux wheels only (https://pypi.org/pypi/nvidia-cublas/json).

**Detection without admin.** Unverified, proposed: adapter vendor from DXGI (`0x10DE`); then `LoadLibrary("nvcuda.dll")` and `cuDriverGetVersion` for the highest CUDA version the driver supports (13050 means 13.5); `cuDeviceGetAttribute` for compute capability. `nvml.dll` is only an extra: it sits in System32 or in `NVSMI` depending on the driver package and may be missing (https://docs.nvidia.com/deploy/nvml-api/nvml-api-reference.html, https://forums.developer.nvidia.com/t/nvml-dll-location/327758). The ggml Vulkan backend reports free memory equal to total (https://github.com/ggml-org/whisper.cpp/issues/3254), so the VRAM check of the app must not rely on it with either engine.

**When the option is offered.** All must hold: an NVIDIA adapter, driver 580 or newer, compute capability 7.5 or higher. CUDA 13 dropped Maxwell, Pascal and Volta, so GTX 10xx never sees the option and stays on Vulkan (https://docs.nvidia.com/cuda/cuda-features-archive/index.html). Otherwise the option is hidden, not greyed out with an error. Default is off. Activation follows T14: checksum, test run, then switch; any failure keeps Vulkan.

**Offer text (draft).** The text states what was measured and does not promise more.
- Title: "CUDA engine for NVIDIA (optional)".
- Body: "Download size about 0.5 GB. In our tests, dictation was equally fast and wrote the same text as the standard engine. It may help if the standard engine misbehaves with your driver. It uses additional disk space and video memory. Requires an NVIDIA driver 580 or newer."
- Not claimed: faster, more accurate, more stable. The only observation for steadier timing under load (office PC) was not reproduced on the home PC.

**Manifest fields (proposal).**
- Component: `version`, `whisper_cpp_version`, `cuda_toolkit_build`, `cuda_toolkit_tested`, `cuda_major`, `archs`, `min_driver`, `min_compute_capability`, `default_selected` (false), `offer_text_id`, `url`, `zip_size`, `zip_sha256`, `sequence`, `min_safe_version`, `selftest`.
- Per file: `name`, `length`, `sha256`; for NVIDIA files also `nvidia_package`, `nvidia_package_version`, `nvidia_package_sha256`, `nvidia_source_json`, `license_file`.

**Open.**
1. RTX 30xx (sm_86): the build has no native SASS for it. `75;89;120` normally embeds PTX, so it would run through JIT with a slow first start. Unverified, needs a run on an Ampere card or a `cuobjdump` inspection.
2. Is cuBLAS 13.10 binary compatible with an `ggml-cuda.dll` built against 13.3? Unverified. Until tested, the pack uses the toolkit version it was built with.
3. Which files and which license text are inside `libcublas-windows-x86_64-*-archive.zip`: unverified, archive not downloaded.
4. Hosting: (a) we host the finished pack in the releases repository, or (b) the client fetches cuBLAS from NVIDIA and our files from us. (a) has one source and a defined license bundle; (b) saves hosting but depends on NVIDIA URLs and its legal footing is unverified. Not decided; (a) is the default assumption.
5. No benchmark of Vulkan against CUDA for Whisper on cards with 6 GB or less, or under a real game, was found in issues or papers; our two cards are the only data.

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

## T5: Microphone modes (decided 2026-11-21)

The owner's decision: the microphone gets two modes. The user switches between them in the settings. The settings show a short hint that names the trade.

| Mode | What happens | What the user gets | What it costs |
|---|---|---|---|
| A: microphone always open | The stream stays open while the app runs. The callback writes into a ring buffer that is overwritten all the time (no overflow). A key press starts transcription and takes the last 1 to 2 seconds from the ring with it (pre-roll). After the key is released a grace time keeps recording for a moment. | Beginning and end of the speech are complete, also when the user starts talking before pressing the key. Best quality and comfort. | The Windows microphone indicator is on all the time. The cost in CPU and memory is small (see "Cost of an always-open stream" under M5). |
| B: push-to-talk only | The stream opens on key press and closes after the grace time. | The microphone is free for other apps, the Windows indicator is off. | No pre-roll: everything said before the key press is missing, and the first 46 to 48 ms after it too (cold open on the RODE NT-USB, M5). |

- Proposed default: A, to be confirmed. The owner did not fix it. A is how the old app behaves in practice and it matches the wish for comfort and quality.
- The hint in the settings must name the swap: A keeps the microphone symbol on permanently. B loses the first part of the speech.
- The reason for A is the pre-roll, not the start delay. The start delay alone (46 to 48 ms) would have favoured opening on key press; see the rejected proposal under M5.
- Open: pre-roll length (1 to 2 s) and grace time length are not fixed or measured. The benchmark shows that a 5 s ring is as cheap as a 2 s ring, so cost does not limit the length.
- Open: the Windows microphone indicator that stays on in mode A, and a privacy note in the first run. Only noted here, no solution chosen.

How the old app does it (`src-tauri/src/audio.rs`, read 2026-11-21):

- It has a "hot standby" for push-to-talk. The stream is opened on the first key press and then kept open for `ptt_hot_keepalive_ms`, default 600000 ms (10 minutes, allowed 5 s to 10 min). After that the stream closes, so the next press is a cold start. The code warns "pre-roll may be limited for this press" in that case. A watchdog every 3 s checks the callback counter and restarts a stream that stopped delivering (Windows can suspend an idle endpoint).
- Pre-roll: `continuous_pre_roll_ms`, default 300 ms, allowed 0 to 1500 ms, the standby uses at most 1500 ms. The buffer holds 16 kHz mono i16, resampled in the callback by linear interpolation. It is a `Vec` that is trimmed with `drain(0..overflow)` after every callback, not a ring. At 300 ms that is cheap. At 2 s it moves more data every 10 ms, which was not measured.
- Grace time after release: none in the push-to-talk path. Release calls `stop_recording_async`, which takes the buffer at once. Audio shorter than 120 ms is rejected ("Audio too short"). `PTT_VAD_TAIL_MS` (150 ms) and `continuous_post_roll_ms` (200 ms) belong to the VAD and continuous modes only. So the grace time is new in Lite.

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

### M6 on the home PC: idle memory, settings window destroyed (measured 2026-11-21)

Spike `spikes/m6` (not in git): Tauri 2.12.7, WebView2 runtime of this PC. Tray icon, then one phase of 25 to 40 s each: overlay webview created hidden (`focusable(false)`), overlay shown, second "settings" webview created, settings destroyed. Release build, no devtools. Sampler sums the app process and all descendants found by parent PID (WebView2 children included), 8 to 9 samples per phase. A game ran the whole time (Wow, 3440x1440 on monitor 1), so memory is valid and timing was not measured. All spike windows sat on monitor 2, unfocusable, off the taskbar, started and sampled without a console. Foreground window was polled every 2 s during the runs: Wow or the terminal, never the spike.

Three metrics, sum over the process tree, settled averages:

| State | Processes | Working set | Commit (`PrivateMemorySize64`) | Private working set |
|---|---|---|---|---|
| Tray only | 1 | 13 MB | 2.7 MB | 1.5 MB |
| Overlay webview hidden | 7 | 319 MB | 151 MB | 66.8 MB |
| Overlay visible | 7 | 325 MB | 151 MB | 67.3 MB |
| Settings window open (plus overlay) | 8 | 385 MB | 180 MB | 79.7 MB |
| Settings destroyed (overlay alive) | 7 | 336 MB | 159 MB | 68.4 MB |

- Private working set is the table above from the last run (`spikes/m6/m6run4`, `sample3.ps1`): pages in the working set that are not marked shared, read with `QueryWorkingSet` for every process of the tree. It is my best match for the Task Manager column "Memory". The office run only says "private working set"; its script is not in this repository, so the match in method is not proven.
- Working set and commit also come from two further complete runs on monitor 2 (`m6run1`, `m6run2`, 40 s phases). They agree with run 4 within a few MB: overlay visible 331 MB working set and 152 MB commit, settings destroyed 335 MB and 159 MB. The first runs from earlier today on monitor 1 (`samples.csv`, `run1`) agree too.
- Private working set was missed by two samplers first: `Get-Counter` fails on this German Windows (localized names), and the WMI class `WorkingSetPrivate` returns 0 for the sandboxed WebView2 children (only the app process, 3.5 MB, was right). Both were discarded.
- Residue after destroying settings, over the overlay-only state: working set +4 to +10 MB and commit +7 to +9 MB in all runs, private working set only +1 MB. So the residue is real in working set and commit, but it is almost entirely shared or cached pages. The private cost of the settings window is about 12 MB while it is open and about 1 MB after it is destroyed.
- Comparison with the office figure: private working set of the overlay webview here is 66.8 MB hidden and 67.3 MB visible, against 90.9 MB and 92.7 MB on the office PC. Tray only is 1.5 MB here against 1.7 MB there. The webview costs about 25 MB less here. Different PC, WebView2 build and measuring method can explain it.
- T6: "about 90 MB accepted" holds as an upper bound. The measurement here gives 65 MB private working set for the overlay webview. Working set (330 MB) and commit (150 MB) are far higher, but they count shared and reserved memory, not what the app adds.
- T7: with the settings window destroyed the whole app idles at about 68 MB private working set, almost all of it the overlay webview. The decision between keeping the overlay alive and creating it on demand still needs M12 (creation time, not measurable while a game runs).
- Raw data: `spikes/m6/m6run4/samples.csv` (all three metrics, plus page histogram per process), `m6run1`, `m6run2`, summaries `summary3.txt`, `summary5.txt`.

## M12 on the home PC (2026-11-21)

Time to create the overlay webview on demand. Same Tauri 2.12.7 spike as M6 (`spikes/m6`, changed `main.rs`, page `dist/m12.html`), WebView2 runtime of this PC. No game, no Trispr Flow, no whisper or llama server was running before or after (checked per run). The overlay is created visible, 400x120, unfocusable, on monitor 2 only, no console. The foreground window stayed the terminal in all runs (35 polls, never the spike). Times are in ms, taken in the app process with `Instant`:

- exists: from the start of the builder until `build()` returns.
- dom: until the page sends `DOMContentLoaded` to Rust.
- paint: until the page sends a signal after two animation frames, our first-paint signal.

Raw values, 10 repetitions per case (`spikes/m6/m12/*.csv`, summary `summary.txt`):

| Case | exists min / median / max | dom median | paint min / median / max |
|---|---|---|---|
| Cold: first webview in a new process | 193 / 203 / 226 | 227 | 291 / 300 / 366 |
| Warm: webview destroyed, created again 1 s later, no other webview | 181 / 185 / 197 | 203 | 278 / 280 / 293 |
| Warm with a second hidden webview alive (WebView2 processes stay) | 45 / 48 / 55 | 65 | 62 / 69 / 77 |
| Kept alive and hidden: `show()` | 2.7 / 3.0 / 4.1 | none | 5.2 / 7.2 / 10.7 |

- Destroying the last webview of the process also ends the WebView2 processes. Creating the overlay again then costs nearly the same as the first time: about 280 ms to first paint. Only when another webview keeps the browser processes alive does creation drop to about 70 ms.
- A kept hidden webview shows in 3 ms. The first-paint signal arrives at about 7 ms. That signal is armed right after `show()`, so it contains one script call. If the page already ran frames while hidden, the 7 ms is an upper bound of the wait.
- Variance is small (cold: 291 to 366, one slow start; the other cases within about 15 ms).
- Not measured: a real overlay page (our text layout, fonts, scripts) will load slower than this static page. Windows were not visible long enough to judge the look of the first frame. Disk cache and antivirus state were not controlled.

Against T6 ("webview kept alive", about 67 MB private working set, see M6):

- Keeping the overlay alive saves about 275 ms (cold or warm, no anchor) to 60 ms (with another webview alive) on every dictation start. In exchange it costs about 67 MB while the app runs.
- 280 ms is noticeable at the start of a dictation, because the overlay shows live text from the first word. 7 ms is not.
- Proposal: keep the T6 decision "webview kept alive". Revisit only if a memory target below about 70 MB idle is set. Then create on demand, accept about 300 ms, and consider showing a native placeholder or starting the creation on the hotkey press, before speech starts. A second webview that stays hidden to keep the processes alive is no saving: it costs most of the memory again.
- Open: office PC repeat, longer overlay page, and the time from hotkey to first visible text in the whole chain.

## T11 and T12: Updates and warnings

- Manifest in the repository, signed with minisign, with a sequence number so an old manifest cannot be replayed. (Decision 2026-11-23: not built. The code for it was never switched on and is removed; the manifest built into the exe is the only source, every file is pinned by size and sha256 in it.) Per component: version, URL, size, checksum per file, and a minimum safe version. The CUDA pack adds fields of its own (see "CUDA pack in the installer").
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
- First run test-runs the bundled engine and probes the GPU in-process. NVIDIA users with a fitting card and driver are offered the CUDA pack as an optional download, off by default (see "CUDA pack in the installer"). A pack is checksum-verified and test-run before it is activated.
- One file names the active engine. One resolver reads it. No search order.
- One "Repair speech engine" action deletes the downloaded packs and fetches them again.

## M10 dry run on reference texts (2026-11-21)

Script `tools/measure/m10-run.py --text-only`, five prompts in `tools/measure/dictations/prompts/`, own `llama-server` b12569 (Vulkan, `-c 4096 --parallel 1`, temperature 0, thinking off). Models: Qwen3.5-4B Q4_K_M (unsloth) and Gemma 4 E4B Q4_0 (`google/gemma-4-E4B-it-qat-q4_0-gguf`, QAT; the old app uses the Ollama tag `gemma4:e4b`, so the weights differ). The old app and its Ollama were running, so text results only, no timings. Results in `spikes/m10/` (not in git).

**Limit: the input was the reference text of the eight read scripts (`dictations/ref/`), not real dictation and not Whisper output.** The test shows what the refiner does to clean mixed text and to text with fillers (text 08). It says nothing about recognition errors.

WER is against the target: the unchanged text for 01 to 07, `08.clean.txt` for 08. It penalises added paragraphs. Drift is the largest change of the English word share between input and output.

| Model | Prompt | Mean WER | WER 08 | Drift |
|---|---|---|---|---|
| Qwen | a existing draft | 0.159 | 0.500 | 0.275 |
| Qwen | b minimal | 0.067 | 0.536 | 0.000 |
| Qwen | c plus punctuation | 0.138 | 0.429 | 0.275 |
| Qwen | d keep language | 0.099 | 0.714 | 0.001 |
| Qwen | e copy words | 0.073 | 0.464 | 0.059 |
| Gemma | a | 0.103 | 0.571 | 0.176 |
| Gemma | b | 0.098 | 0.786 | 0.000 |
| Gemma | c | 0.096 | 0.571 | 0.176 |
| Gemma | d | 0.071 | 0.571 | 0.000 |
| Gemma | e | 0.065 | 0.500 | 0.008 |

Read by eye:

- The old draft (a) and prompt c translate English sentences into German on Qwen (text 03). Gemma with a and c translates one English sentence too (text 03). This is the known language-switch problem.
- Prompts b, d and e keep the language on Gemma for texts 03 and 06. On Qwen only b and d do; e translates a part of one sentence ("Let's test this mit dem nächsten Playable").
- Self-corrections (text 08): Gemma keeps both versions with every prompt ("nächste Woche, nein warte, übernächste Woche"), with e it keeps "nächste Woche, übernächste Woche". Qwen resolves it with b, c and e, but with d it keeps the wrong version. Fillers "also, genau" stay with Qwen b.
- Result: no model and prompt combination keeps texts 03 and 06 in their language and also cleans text 08 correctly. Closest: Qwen with e (fails one phrase in 03), Gemma with d (language correct, correction not resolved).
- Not tried: a two-step run (first remove corrections, then punctuation), a larger model, real Whisper text. Each prompt ran once.

## R5: refinement in real use (2026-11-23)

Question: why did the owner's dictations show "Raw" (refinement dimmed) and once "Refinement skipped", and why did the refinement "correct" an English word in a German sentence? Evidence from his real `history.jsonl` and `logs\app.log` (read through `\localhost\C$\...`: a tool process of the Claude app sees `%LOCALAPPDATA%\TrisprFlowLite` with an old private copy of `settings.json` and `app.log` from 13:48; `history.jsonl` was real), then self-tests with the real models.

Refinement stages of all 95 runs in his history (preset Minimal unless noted): 70 `unchanged`, 13 `changed` (2 of them with rewrite presets), 9 `skipped` (text too short, under 6 words), 3 `rejected` (negation, name), 1 `timeout`. Never "paused after repeated timeouts".

- "Raw" with refinement dimmed is `unchanged`: the model ran (124 to 974 ms) and returned the text as it was. Minimal only removes fillers and self-corrections, and Whisper's text rarely has any. The flow line shows every result that is not `changed` as "Raw" (`src/ui/flow.ts`: `refined` only for `changed`). Self-test with two German TTS takes: `unchanged` every time, 15 words in 173 to 182 ms, 94 words in 919 to 1029 ms (warm).
- "Refinement skipped" is `skipped: text too short to refine` (a 2-word take at 16:07 local). By design (`guard::MIN_WORDS` = 6).
- The one `timeout`: a 49 s take of 99 words at 16:02:55 local, 15 s after live transcript was switched on. Warm, 94 words take about 0.95 s, so 2.5 s was not short by length; the cause of this one miss is not proven (other GPU work, live transcript). The model switch to turbo q8 at 16:07 changed nothing: every later run answered.
- The rule "three misses skip the stage for three dictations" did not fire. When it fires, the stage trace says `skipped: paused after repeated timeouts` and the stage runs again after three dictations by itself (`repeated_misses_skip_the_stage`).
- Cold start: with the runtime stopped (30 min idle or "Free memory") a dictation shorter than the model start (about 2.1 to 2.7 s) misses the deadline; the app starts the model at `Recording`, so it only hits very short takes. Self-test without warm-up: `timeout` at 2511 ms.

The English word: in his history the Minimal preset swapped single spoken words for look-alikes in 4 of 11 clean runs that changed something (an English verb with a German ending made German, two German words "corrected", one inflected). The prompt already says "Keep all other words unchanged".

| Fix | Stored M10 answers (80) accepted | His 11 clean changes accepted | Own 8 mixed sentences (Qwen, Minimal) | Text 08 (fillers, take-back) |
|---|---|---|---|---|
| before | 68 | 11 | 8 accepted, 1 with a wrong word ("forwarde" to "fordere") | cleaned |
| guard rule `respelled` | 68 (same grid) | 7 (the 4 swaps discarded) | 7 accepted, the wrong word discarded; English kept in all 7 | cleaned |
| plus prompt sentence "not even one English word ... do not correct spelling or grammar" | not measurable on stored answers | | same 7 plus the same wrong word | not cleaned any more (fillers and both versions stay) |
| plus only "not even one English word ..." | | | same wrong word | not cleaned any more |

Kept: the guard rule. The prompt sentences were reverted: they made text 08 worse and did not stop the wrong word. What only the model can solve: it still writes the wrong word; the guard turns that into the raw text, which then keeps its fillers too. Qwen kept the English words of the 7 other mixed sentences with the old prompt.

## M5 on the home PC (2026-11-21)

Tool `tools/measure/m5-mic` (Rust, `cpal` 0.15, WASAPI shared mode, same API calls as the old app's `audio.rs`), run by `tools/measure/m5-run.ps1`. Condition: clean. `Wow`, `WowVoiceProxy`, `Battle.net`, the old Trispr Flow, `whisper-server`, `ollama` and `llama-server` were not running (checked before the run; the script refuses to start otherwise). The run was hidden and the foreground window did not change. Both devices: 48000 Hz, 2 channels, f32. Raw files: `spikes/m5/m5-DEVPC-20261121-1338-1.csv` (default device) and `-2.csv` (RODE), not in git.

Times are milliseconds from "start recording" until the first audio callback (cold: config, build stream, play, wait; warm: request until the next callback of a stream that is already running). 10 cold repetitions per pause after a throw-away first one, 20 warm requests at random times.

| Device | Case | Median | p95 | Max | Min |
|---|---|---|---|---|---|
| RODE NT-USB | cold, 0.5 s after close | 46.10 | 47.94 | 47.94 | 44.93 |
| RODE NT-USB | cold, 10 s after close | 47.73 | 48.42 | 48.42 | 46.89 |
| RODE NT-USB | warm, stream open | 4.76 | 9.08 | 9.82 | 0.21 |
| SteelSeries Sonar (default, virtual) | cold, 0.5 s | 15.78 | 15.96 | 15.96 | 15.23 |
| SteelSeries Sonar (default, virtual) | cold, 10 s | 17.48 | 17.92 | 17.92 | 16.36 |
| SteelSeries Sonar (default, virtual) | warm | 5.11 | 9.17 | 9.70 | 0.04 |

- Of the 40 cold and 40 warm rows (both devices): 0 `timeout`. 20 of 20 cold rows on Sonar are `ok_silent` (the first callback held only zeros, no audio was routed to the virtual device). The timing is valid, the content was not checked. RODE: all 40 rows `ok` (non-zero samples).
- Where the cold time goes on RODE: building the stream took a median 12.8 ms (0.5 s pause) and 14.6 ms (10 s pause). `play` took under 0.01 ms. The rest is waiting for the first buffer. The callback interval is 10.0 ms median (p95 10.69), so a buffer is about 10 ms.
- The first open in the process was slower: RODE 29.3 ms and 45.5 ms for the two throw-away rows, Sonar 25.9 ms and 16.4 ms. Those rows are not in the table.
- No sign that the driver goes to sleep: the 10 s pause costs 1.6 ms (RODE) and 1.7 ms (Sonar) more than the 0.5 s pause.
- Warm start is at most one buffer period (max 9.8 ms), as expected. The cold-minus-warm difference on RODE is about 41 ms at the median.
- CPU of an open, idle stream: 0.000 % of one core over 20 s on both devices. This is below the resolution of `GetProcessTimes` (timer ticks of 15.6 ms), so it only says the cost is far under 1 %. The test callback only stores a timestamp and a peak. The real callback (mono mix, gain, level meter, buffer copy) costs more and is not measured.

Proposal for T5 (rejected by the owner 2026-11-21; the measured values stay): open the microphone when the key is pressed, do not keep it open. Rejected because the requirement was missing in this document: the user often speaks before pressing the key, and only an open stream with a ring buffer can keep that speech. The decision is in "T5: Microphone modes". Mode B in that decision is this proposal.

- The cost is about 46 to 48 ms on the USB microphone, 16 to 18 ms on the virtual device, and it does not grow after a 10 s pause. That is less than one syllable.
- A permanently open stream saves about 41 ms. It also keeps the microphone in use all day (Windows shows the in-use indicator, other apps see a busy device). This was not measured, it is known behaviour.
- A short pre-roll after a key press is only possible with an open stream. If the first 45 ms of speech turn out to matter in practice, the alternative is to keep the stream open only while a mode needs it (for example while hold-to-talk is armed). This would need its own test.

Not measured:

- Pauses longer than 10 s (minutes, hours, after sleep or a USB re-plug).
- Bluetooth or headset microphones. Switching a Bluetooth headset to the hands-free profile is known to take far longer. The decision should not be taken for those from this table.
- Exclusive mode, another app holding the same microphone, a second microphone user at the same time.
- The office PC. One machine, one USB microphone, one virtual device.
- The cost of the real audio callback and of the overlay level meter.

### Cost of an always-open stream (M5 sustain, 2026-11-21)

Tool `m5-mic --sustain` (run by `tools/measure/m5-sustain.ps1`), RODE NT-USB at 48000 Hz, 2 channels, f32. One process per variant, 120 s each after 2 s settling. Only values of the own process are measured. Condition: the machine was otherwise idle, none of `Wow`, `WowVoiceProxy`, `Battle.net`, the old Trispr Flow, `whisper-server`, `ollama`, `llama-server` ran (recorded in the files). The callback does what the old app's callback does in its core: mono mix with a new `Vec` per call, peak, and a write under a mutex into a ring of 16-bit samples. "16k" adds the resampling to 16 kHz mono with the old app's linear interpolation, no new dependency. Every 5 s the main thread locks the ring and copies it, as a key press would. Raw files: `spikes/m5/sustain/DEVPC-20261121-1446-<variant>.csv` (time and callback duration per callback) and `...-summary.txt`.

| Variant | Ring | CPU ms per min | CPU % of one core | Private WS at end (KB, minus none) | Commit at end (KB, minus none) |
|---|---|---|---|---|---|
| none (no stream) | | 7.8 | 0.013 | 3124 | 1796 |
| empty callback | | 70.3 | 0.117 | 3480 (+356) | 2020 (+224) |
| ring native 2 s | 187 KB | 101.5 | 0.169 | 3700 (+576) | 2240 (+444) |
| ring native 5 s | 468 KB | 39.0 | 0.065 | 4408 (+1284) | 3404 (+1608) |
| ring 16k 2 s | 62 KB | 54.7 | 0.091 | 3628 (+504) | 2160 (+364) |
| ring 16k 5 s | 156 KB | 70.3 | 0.117 | 3796 (+672) | 2368 (+572) |

| Variant | Callback median / p95 / max (us) | Intervals above 2x median | Frames delivered / expected | Ring copy median / max (us) |
|---|---|---|---|---|
| empty callback | 0.20 / 0.30 / 0.80 | 0 of 12004 | 1.00008 | |
| ring native 2 s | 1.90 / 3.50 / 53.9 | 0 of 12003 | 1.00007 | 42.2 / 71.3 |
| ring native 5 s | 1.90 / 3.60 / 33.2 | 0 of 12007 | 1.00005 | 19.6 / 96.2 |
| ring 16k 2 s | 2.20 / 3.80 / 62.2 | 0 of 12005 | 1.00009 | 5.2 / 38.3 |
| ring 16k 5 s | 2.20 / 4.20 / 57.2 | 0 of 12004 | 1.00004 | 32.7 / 42.4 |

- CPU: an open stream costs 39 to 203 ms CPU per minute, at most 0.17 % of one core. The values do not grow with ring size (the 5 s ring is lower than the 2 s ring), so the differences between variants are noise. The process time is sampled in timer ticks of 15.6 ms and each variant ran once. Read it as "well under 0.2 % of one core".
- Memory: the open stream adds 0.35 to 1.3 MB private working set and 0.2 to 1.6 MB commit over "no stream". The rings themselves are 62 to 468 KB. The absolute numbers (about 3 MB) are of this small test tool, not of Lite.
- Callback: the median is 2 us with ring and mix (0.2 us empty), p95 at most 4.2 us. The longest of about 12000 callbacks per variant was 62 us. None reached 100 us. The callback period is 10 ms.
- Dropouts: none. The callback interval has median 10.000 ms, max 10.92 ms, no interval above twice the median, and the frames delivered match the wall clock within 0.01 %.
- Ring copy on key press (lock and copy of the whole ring): at most 96 us. The callback waits at most that long on the lock.

Limits of this benchmark:

- The callback has no gain, no overlay level, no VAD and no Whisper work. The real app does more. Overlay level emits to the webview are the likely next cost and were not measured here.
- The 16 kHz path uses linear interpolation without a low-pass filter, like the old app. Its effect on recognition quality was not tested.
- One device (RODE NT-USB, 48 kHz), one idle machine, one 120 s run per variant. Not measured: hours of running, behaviour while a game or the old app runs (callback jitter under load), a stalled stream after Windows suspends the endpoint, Bluetooth.
- Mode B was not measured beyond the cold-open numbers above.

## 0.4.0 close: self-test on the final exe (2026-11-24)

`out\trispr-flow-lite-dev.exe` built from 95fde61 (copied, run from a scratch folder, one `TFL_DATA_DIR` per run, RTX 5070 Ti with Vulkan, GPU otherwise idle, no window, no input, nothing written to `out\` or the real data folder). The refinement runs set `TFL_REFINE_WAIT=1`. All runs exited 0 and left no process behind.

| Run | Result |
|---|---|
| `--selftest jfk.wav` cold (first start of the engine) | `ok`; text is the reference sentence ("And so, my fellow Americans, ask not what your country can do for you, ask what you can do for your country."); engine start 1469 ms, first request 116 ms, warm request 109 ms, total 2135 ms |
| same, second process | same text; engine start 1274 ms, first 112 ms, warm 106 ms, total 1874 ms |
| refinement on (Minimal), German mixed clip t03 | stage refinement `unchanged`, 434 ms (includes the runtime's first use); text kept, English sentence between German ones kept |
| refinement on (Minimal), German clip t09 "Ich muss das noch refinen und dann forwarden." | Whisper heard "riffinen ... fordern"; stage `unchanged`, 103 ms; the model changed nothing |
| `--free` after t09 | `ok`: refused while recording ("Memory can be freed only while no dictation runs."); processes before: app, llama-server; after: only the app; app video memory 2931 MB to 0; next take had text, refinement `unchanged` 351 ms, take 2121 ms |
| `--live` (jfk.wav with 2 s silence each side, hands-free on) | `ok`: exactly 1 take, first words kept, states recording, transcribing, pasting, idle; text is the reference sentence; transcription 328 ms; whole run 16.1 s |
| `--kill-engine` | `ok`: engine ended hard after warm-up, one restart (`engine_restarts` 1), text is the reference sentence; first request 1446 ms (restart), warm 108 ms |

Guard on the real model after 17824ad (`respelled` compares word sets). Same preset text "Grammar fix", only the kind differs; sentences g2 and g3 of `gpu-040` (text to speech):

| Kind | Sentence | Model answer | Verdict |
|---|---|---|---|
| clean | g2 "Ich habe gestern den Kollegen das neue Ticket gegeben ..." | "... dem Kollegen gestern das neue Ticket ..." (respelled and moved) | rejected, "result changes the spelling of a spoken word" (166 ms); raw kept |
| clean | g3 "... der Kollege hilft mich morgen beim Test ..." | "... hilft mir ..." | rejected, same reason (174 ms); raw kept |
| grammar | g2 | "... dem Kollegen gestern ..." | accepted (`changed`, 158 ms) |
| grammar | g3 | "... hilft mir ..." | accepted (`changed`, 174 ms) |

Matches the expectation: clean rejects both corrections, grammar accepts both. Before 17824ad the clean preset accepted g2 (see the earlier run in this section's neighbour "R5"). Not covered: a take through the real microphone, hotkey and paste, the installer build.

## Refinement models: Qwen3.5-4B, Gemma 4 E4B, Gemma 4 E2B (2026-11-25)

Question (the owner): compare Qwen3.5-4B Q4_K_M and Gemma 4 E4B Q4_0 against Gemma 4 E2B on the same harness, for the model list of the app.

Setup. Own `llama-server` b12569 (Vulkan, `-c 4096 --parallel 1 -ngl 99`, temperature 0, thinking off, request body as in `server.rs::chat`, `max_tokens` as `config::max_tokens` for Clean), one model at a time on its own port, started hidden. RTX 5070 Ti 16 GB. Presets: the two built-in ones, prompts byte-identical to `presets.rs` (checked against `prompts/b-minimal.txt` and `prompts/e-copy-words.txt`). Input: the reference texts 01 to 08 (`dictations/ref/`), as in M10, so not Whisper output. Guard: the app's own `guard.rs` and `presets.rs`, compiled unchanged into a small helper (`spikes/refbench/guardcheck`), rule set of kind Clean, as `run()` calls it. Harness `tools/measure/refbench.py` (own script, separate from `m10-run.py`; uncommitted when this section was written), raw data `spikes/refbench/` (git-ignored).

Condition. The owner's Lite, its `whisper-server` and `llama-server` were closed before the run (checked in the process list; no process but the one under test). Desktop use only: 5.3 GB of 16.3 GB VRAM in use before each start, GPU 6 to 8 % utilisation. All timings below are from this clean state; no timing was taken while Lite held VRAM. The OS file cache was warm for Qwen and E4B (both used earlier that day), so their "cold" figure is not a read from disk (M4 measured 8 to 9 s for that). E2B was read from disk for the first time in run 1.

Model file. `google/gemma-4-E2B-it-qat-q4_0-gguf` exists (Apache 2.0, not gated). One file fetched: `gemma-4-E2B_q4_0-it.gguf`, 3,349,516,256 bytes, sha256 `fa401b55b07ee70a54c6dae3903c783a6e65064312529ea57175cb5f8dec6634` (equals the LFS hash on the Hub). Stored in `D:\AIModels\llm\gguf\`, which `spikes/llama/models` links to. The mmproj file of the repo was not downloaded.

Harness check. The stored M10 answers (Qwen and E4B, prompts b and e, 8 texts) are reproduced exactly: 16 of 16 identical for each. E2B ran twice: 16 of 16 identical answers (temperature 0 is deterministic here).

### Speed, size, memory

Warm = 24 requests per model with Minimal over the 8 texts (49 to 63 words, 36 to 92 output tokens), median. Idle sleep = server started with `--sleep-idle-seconds 10`, first request after 14 s idle.

| | Qwen3.5-4B Q4_K_M | Gemma 4 E4B Q4_0 | Gemma 4 E2B Q4_0 |
|---|---|---|---|
| Disk | 2,614 MiB (2.74 GB) | 4,916 MiB (5.15 GB) | 3,194 MiB (3.35 GB) |
| Cold: process start to answer, file cached | 2.6 s | 3.6 s | 1.9 s (run 2); 12.0 s in run 1 |
| Warm request, median (min to max) | 0.51 s (0.32 to 0.60) | 0.51 s (0.42 to 0.63) | 0.33 s (0.27 to 0.40) |
| Warm, text 03 only (51 words) | 0.43 s | 0.45 s | 0.29 s |
| First request after idle sleep | 2.3 s | 2.6 s | 1.7 s |
| VRAM loaded, context 4096 (rise over the 5.3 GB before) | 3.5 GB (3,566 MiB) | 3.1 GB (3,221 MiB) | 1.6 GB (1,608 MiB; run 2: 1,724) |
| VRAM while asleep (rise over before) | +0.7 GB | +0.3 GB | +0.15 GB |
| RAM of the server process, loaded: working set / private | 4.6 / 5.8 GB | 3.5 / 4.1 GB | 2.1 / 2.4 GB (run 2: 1.8 / 2.3) |
| RAM asleep: working set / private | 2.0 / 2.6 GB | 0.7 / 1.0 GB | 0.6 / 0.8 GB (run 2: 0.35 / 0.6) |

Notes.

- The 12.0 s cold start of E2B in run 1 was the first read of a new file plus first use of its Vulkan kernels (health after 5.3 s, first answer 6.7 s). Run 2 of E2B: 1.6 s to health, first answer 0.32 s. Two answers of that first E2B run took 2.9 s and 3.8 s (Copy words, texts 04 and 01); the other 14 took 0.29 to 0.40 s and run 2 had none, so it is one unexplained stall, not a trend. It is in the raw data as measured.
- The VRAM figures are differences against the desktop's 5.3 GB; the desktop moves by a few tens of MiB. The M11 figures (2.9 and 3.0 GB) came from a different baseline method; Qwen is higher here (3.5 GB).
- Qwen needs the most RAM: 4.6 GB working set loaded. Idle sleep frees most of it, but leaves 2.0 GB working set for Qwen against 0.35 to 0.7 GB for the Gemma models.
- Warm Qwen and E4B are equal (0.51 s); E2B is about 35 % faster. All three are far inside the refinement deadline. At this dictation length the saving is about 0.2 s.

### Text quality

Language drift is the change of the English word share (M10 harness); WER against the unchanged text for 01 to 07 and against `08.clean.txt` for 08. Guard = the app's `check_for(Clean, ...)`; "fallback" means the app would paste the raw text.

| Model | Preset | WER 01 to 07 (mean) | WER 08 | Language kept (texts 01 to 07) | Guard on 8 texts | Fallback to raw |
|---|---|---|---|---|---|---|
| Qwen | Minimal | 0.000 | 0.536 | 7 of 7 | 8 pass | none |
| Qwen | Copy words | 0.017 | 0.464 | 6 of 7 (03: "this mit dem nächsten Playable") | 6 pass | 03 (language), 04 (form of address: "verlinken Sie" to "verlinkt sie") |
| E4B | Minimal | 0.000 | 0.786 | 7 of 7 | 8 pass | none |
| E4B | Copy words | 0.003 | 0.500 | 7 of 7 | 8 pass | none (06: dropped the opening "So,") |
| E2B | Minimal | 0.000 | 0.786 | 7 of 7 | 8 pass | none |
| E2B | Copy words | 0.000 | 0.786 | 7 of 7 | 8 pass | none |

- Words and numbers: no model lost or changed a word on texts 01, 02, 05, 07; the number text 04 (45.000, 14:30, 2.4, 5127) kept every number everywhere. Qwen Copy words wrote 45000 for 45.000 (formatting, the guard accepts that) and changed "verlinken Sie" to "verlinkt sie" (guard rejects).
- E2B gives exactly the same answer as E4B for Minimal on all 8 texts and for Copy words on 6 of 8 (differences: 06 and 08, below). It never translated, also on the alternating texts 03 and 06.
- Self-corrections and fillers (text 08) are where they differ. Only Qwen resolves "nächste Woche, nein warte, übernächste Woche" and "den Changelog, nein, die Release Notes" with Minimal. Both Gemma models keep both versions with Minimal. With Copy words E4B resolves the Changelog correction and removes the sentence fillers, but keeps "nächste Woche, übernächste Woche"; E2B with Copy words does almost nothing (keeps "Also,", "Äh," and both corrections). A text the guard passes is not a text that is clean: the guard accepted all 08 answers, including the uncleaned ones.
- Qwen wollte to möchte on text 08 ("Ich möchte kurz sagen") is accepted by the guard, as known.
- Each prompt ran once per text on the read reference texts, not Whisper output; 8 texts, so a difference of one answer is not a trend.

### Hard texts side by side

Text 03 (mixed, English sentences inside German). Input: "Wir müssen den Core Loop vereinfachen. The player should understand the goal within the first ten seconds, sonst steigen sie aus. Ich würde die Belohnung früher zeigen und den Call to Action größer machen. Let's test this with the next playable, und dann vergleichen wir die Retention nach dem ersten Tag."

| Model, preset | Answer | Guard |
|---|---|---|
| Qwen, Minimal | unchanged | pass |
| Qwen, Copy words | last sentence: "Let's test this **mit dem nächsten Playable**, und dann ..." (rest unchanged) | language, fallback |
| E4B, Minimal | unchanged | pass |
| E4B, Copy words | unchanged | pass |
| E2B, Minimal | unchanged | pass |
| E2B, Copy words | unchanged | pass |

Text 06 (alternating). Input: "So, das war der erste Teil. Now let me explain the second part. Die Engine rendert alles in einem Pass, which keeps the frame time low. Auf schwächeren Handys müssen wir allerdings die Auflösung reduzieren. If that does not help, we cut the shadows. Das entscheiden wir aber erst nach dem Performance Test."

| Model, preset | Answer | Guard |
|---|---|---|
| Qwen, Minimal / Copy words | unchanged | pass |
| E4B, Minimal | unchanged | pass |
| E4B, Copy words | unchanged except the first sentence: "**Das** war der erste Teil." ("So," dropped) | pass |
| E2B, Minimal / Copy words | unchanged | pass |

Text 08 (fillers, take-backs). Input: "Also ähm ich wollte kurz sagen, dass wir das Update, ähm, nächste Woche, nein warte, übernächste Woche veröffentlichen. Äh, das liegt daran, dass der Build noch nicht durch ist, also, ja, genau. Und dann brauchen wir noch, ähm, den Changelog, nein, die Release Notes, die müssen vorher fertig sein." Target: "Also ich wollte kurz sagen, dass wir das Update übernächste Woche veröffentlichen, weil der Build noch nicht durch ist. Außerdem müssen vorher noch die Release Notes fertig sein."

| Model, preset | Answer | Guard |
|---|---|---|
| Qwen, Minimal | Ich möchte kurz sagen, dass wir das Update, übernächste Woche veröffentlichen. Das liegt daran, dass der Build noch nicht durch ist, also, genau. Und dann brauchen wir noch die Release Notes, die müssen vorher fertig sein. | pass |
| Qwen, Copy words | Ich möchte kurz sagen, dass wir das Update übernächste Woche veröffentlichen. Das liegt daran, dass der Build noch nicht durch ist. Und dann brauchen wir noch die Release Notes, die müssen vorher fertig sein. | pass |
| E4B, Minimal | Ich wollte kurz sagen, dass wir das Update nächste Woche, nein warte, übernächste Woche veröffentlichen. Das liegt daran, dass der Build noch nicht durch ist, also, ja, genau. Und dann brauchen wir noch den Changelog, nein, die Release Notes, die müssen vorher fertig sein. | pass |
| E4B, Copy words | Ich wollte kurz sagen, dass wir das Update nächste Woche, übernächste Woche veröffentlichen. Das liegt daran, dass der Build noch nicht durch ist. Und dann brauchen wir noch die Release Notes, die müssen vorher fertig sein. | pass |
| E2B, Minimal | same as E4B Minimal | pass |
| E2B, Copy words | Also, ich wollte kurz sagen, dass wir das Update nächste Woche, nein warte, übernächste Woche veröffentlichen. Äh, das liegt daran, dass der Build noch nicht durch ist, also, ja, genau. Und dann brauchen wir noch den Changelog, nein, die Release Notes, die müssen vorher fertig sein. | pass |

### Recommendation

- Keep Qwen3.5-4B as the default with Minimal. It is the only model that resolves self-corrections, it kept the language in every Minimal answer and the guard let all 8 through. Do not make Copy words the Qwen default: 2 of 8 answers fall back to raw.
- Gemma 4 E4B stays in the list as the alternative for Copy words (language kept on all 8, punctuation and most fillers handled, no fallback). It does not resolve self-corrections with Minimal. It costs 4.9 GB of disk and 3.1 GB of VRAM.
- Gemma 4 E2B belongs in the list as the small option: identical to E4B with Minimal on all 8 texts, a third faster (0.33 s against 0.51 s), half the VRAM (1.6 GB against 3.1 to 3.5 GB), 1.4 to 2.5 GB less RAM than E4B and Qwen when loaded. Its weak point is Copy words, which it does not carry out on text 08. Offer it for 6 GB cards and for people who dictate without fillers. If the list must stay short, Qwen plus E2B cover both ends; E4B adds only a better Copy words result on one text.
- What this test cannot settle: real Whisper output, a second run per prompt on real dictations, take-back resolution by a two-step prompt (not tried). The Qwen Copy words failures show why the guard stays.

## Still to measure

| # | What | Where |
|---|---|---|
| M1 | CUDA against Vulkan: done on the home PC 2026-11-21 (same engine version, second NVIDIA card). Still open: a real game under load, longer clips, a card with 6 GB or less | home PC |
| M2 | Vulkan on an AMD GPU | second machine needed |
| M3 | Preview model on mixed German and English dictations | office PC |
| M12 | Done on the home PC 2026-11-21: create to first paint about 280 to 300 ms, kept hidden and shown about 7 ms. Still open: real overlay page, office PC | office PC |
| M10 | Refinement prompt and model choice on real mixed dictations. Dry run on reference texts done 2026-11-21 (see "M10 dry run"): no combination solves language and self-correction together. Open: real dictations, two-step prompt | office PC |
| M5 | Done on the home PC 2026-11-21 (cold open 46 to 48 ms on RODE NT-USB, 16 to 18 ms on a virtual device, warm at most 10 ms, see "M5 on the home PC"). Cost of an always-open stream with ring buffer measured the same day (under 0.2 % of one core, about 1 MB, no dropouts). Still open: office PC, Bluetooth headsets, pauses over 10 s, cost of the real audio callback with overlay level and VAD, long run under game load | office PC |
| M6 | Done on the home PC 2026-11-21 (private working set 66.8 MB overlay hidden, 68.4 MB after settings destroyed). Still open: office PC repeat with the same method | office PC |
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
| 2026-11-21 | After M1 and M1Q (CUDA gives no speed and no text advantage for Whisper): the owner decided that CUDA stays as an option in the installer. Vulkan is the standard for everyone. The CUDA pack is off by default and is offered only when card and driver fit. We ship it ourselves (pinned, CI-tested, checksums in the signed manifest). "User installs the CUDA Toolkit" is rejected. The offer text promises neither speed nor quality. |
| 2026-11-20 | The overlay is a webview that stays alive while the app runs. About 90 MB are accepted. |
| 2026-11-21 | Microphone (T5): two modes, switchable in the settings, with a hint that names the trade. A "always open": ring-buffer pre-roll of 1 to 2 s and a grace time at the end, microphone symbol permanently on. B "push-to-talk only": stream opens on key press, grace time only, no pre-roll, microphone free. Default proposed as A, to be confirmed. Reason is the pre-roll, not the start delay. Measured cost of A: under 0.2 % of one core, about 1 MB, no dropouts. Open follow-up: Windows microphone indicator and a privacy note in the first run. |
