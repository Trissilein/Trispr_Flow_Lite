# Measurement scripts

Small scripts used for the technical check. Results go into [docs/TECH-CHECK.md](../../docs/TECH-CHECK.md).

Before any run: close every other app that uses the GPU (the old Trispr Flow, Ollama, games). The first run on the office PC was wrong because the old app held most of the GPU memory.

Everything downloaded for a measurement goes into `spikes/`, which git ignores.

## M1: CUDA against Vulkan on the home PC

Run from Git Bash in the repository root. Both engines are the pinned whisper.cpp 1.9.5 build, so the comparison is like for like. The CUDA archive is 509 MB.

```bash
mkdir -p spikes/rt195 && cd spikes/rt195
gh release download whisper-runtime-v1.9.5 -R Trissilein/Trispr_Flow -p "whisper-runtime-*-win64.zip"
unzip -oq whisper-runtime-vulkan-win64.zip -d vulkan
unzip -oq whisper-runtime-cuda-win64.zip -d cuda
cd ../..
bash tools/measure/whisper-bench.sh spikes/rt195/vulkan vulkan
bash tools/measure/whisper-bench.sh spikes/rt195/cuda cuda
```

Then the same two runs once more while another GPU-heavy app is open (a game in a menu is enough). On the office PC Vulkan slowed down from 0.2 s to 0.7 s when the GPU was shared and CUDA did not. This needs a second observation.

Write down per run: GPU model, the five times per clip, and the GPU memory line the script prints first.

The script expects the old repository next to this one (for the test clips) and the old app's `large-v3-turbo` model. Set `CLIPS` and `MODEL` to override.

## M4 and M11: llama-server

```bash
mkdir -p spikes/m4-llama && cd spikes/m4-llama
T=b12569
gh release download $T -R ggml-org/llama.cpp -p "llama-$T-bin-win-cpu-x64.zip" -p "llama-$T-bin-win-vulkan-x64.zip"
mkdir -p server models
unzip -oq "llama-$T-bin-win-cpu-x64.zip" -d server && unzip -oq "llama-$T-bin-win-vulkan-x64.zip" -d server
curl -L -o models/Qwen3.5-4B-Q4_K_M.gguf https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/main/Qwen3.5-4B-Q4_K_M.gguf
cd ../..
LLAMA_DIR=spikes/m4-llama python tools/measure/llama-measure.py --device Vulkan0 -c 4096 --parallel 1
```

Expected checksum of the model file: `00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4`.

## M5: microphone start delay (T5)

Prepared, not yet measured. Run it with the game closed. About 5 minutes. No downloads: the build uses the local cargo cache.

What it measures: the same API level as the old app (`cpal` 0.15, WASAPI shared mode, `default_input_config`, `build_input_stream`, `play`).

- **Cold:** the full start of a recording: build the stream, play, wait for the first audio callback. Ten repetitions after a throw-away first one, once with a 0.5 s pause after closing and once with a 10 s pause (the second case shows whether the driver goes to sleep).
- **Warm:** the stream is already open. The "start" is the next callback after a random request time. Also logs the callback interval and the CPU cost of an open, idle stream.

Close first: `Wow`, `WowVoiceProxy` (it may hold the microphone and make cold starts look faster), `Battle.net`, the old Trispr Flow. The script stops with a message if one of them runs. Do not use `-Force` for a real run.

```powershell
pwsh tools/measure/m5-run.ps1                 # default input device, then the one containing "RODE"
pwsh tools/measure/m5-run.ps1 -Device 'RODE'  # only one device
```

You do nothing during the run. Do not speak into the microphone. The default input device on the home PC is the SteelSeries Sonar virtual device. The USB microphone is the realistic case, so keep the second run.

Result: `spikes/m5/m5-<PC>-<date>-<n>.csv`, one file per device. Raw values in ms, one row per repetition, `#` lines for device, config and summary. Pandas: `read_csv(f, comment='#')`.

Reading it:

- `cold` rows, `first_cb_ms`: time from "start" to the first audio. This is the delay a user would notice if Lite opened the microphone on key press. `build_ms` is the part spent in the driver.
- `warm` rows, `first_cb_ms`: delay when the stream is always open. About one buffer period.
- Compare medians and the p95 line in the summary. The difference cold minus warm is what an always-open stream buys. The CPU line is what it costs.
- `status`: `ok_silent` means the first callback delivered only zeros (Windows microphone privacy, muted device). `timeout` means no audio in 5 s. Both make the row useless.
- The first cold row of every gap (`cold_warmup`, rep 0) is not in the summary.

Dry run (checks only that it starts, not a measurement): `spikes/m5/target/release/m5-mic.exe --dry-run`. List devices: `... --list`.

Sustain run (cost of an always-open stream with a ring buffer, T5 mode A): `pwsh tools/measure/m5-sustain.ps1` (default `-Device RODE -Secs 120`). Six variants, one process each: no stream, empty callback, ring 2 s and 5 s at the device rate, ring 2 s and 5 s resampled to 16 kHz mono. About 13 minutes, no window, no input. It measures only its own process, so other apps may run; the note in each summary lists which did. Results: `spikes/m5/sustain/<PC>-<date>-<variant>-summary.txt` (CPU ms per minute, private working set, commit, callback time, interval outliers, ring copy time) and `.csv` (time and callback duration per callback).

## M7: hooks only after a paste (T8)

Prepared, not yet measured. Needs you at the keyboard, in a normal desktop terminal. About 5 minutes. A tool process cannot do this: it cannot type or focus a window.

Question: can Lite install the global keyboard and mouse hooks only for the time after a paste, instead of keeping them on forever like the old app? The program uses the same Win32 calls as the old `uiautomation_capture.rs` (`SetWindowsHookExW` with `WH_KEYBOARD_LL` and `WH_MOUSE_LL`, one thread with a message loop, Enter sent over a channel). It has no dependencies. The paste is the real one: clipboard text plus `SendInput` Ctrl+V.

Close first: `Wow`, `Battle.net`, the old Trispr Flow (it runs the same hooks). The script stops if one runs.

```powershell
pwsh tools/measure/m7-run.ps1                # paste first, then install hooks (worst case)
pwsh tools/measure/m7-run.ps1 -HookFirst     # optional second run: hooks first, then paste
```

Phases and what you do:

1. **A, cycles:** 30 install and remove cycles. Nothing to do.
2. **B, always on:** hooks stay on for 15 s. After the 5 s countdown click into any text field and type normally, click a few times, move the mouse. This is the old app's permanent cost.
3. **C, after a paste, 3 rounds:** open Notepad and click into it. After 8 s the program pastes `m7 test paste` with Ctrl+V. Then type a few letters and press Enter (hooks are removed after Enter, or after 30 s). Repeat for each round. The clipboard now holds `m7 test paste`.

Result: `spikes/m7/m7-<PC>-<date>-summary.txt` (read this first), `-cycles.csv` (per cycle install and remove in ms), `-events.csv` (per key down and click: phase, ms since paste, class, injected flag, callback time in us, event lag in ms). Key codes are not stored, only the class (`key`, `enter`, `mouse_up`).

Reading it:

- Phase A: install total and remove in ms. Under a few ms means a hook window after each paste costs nothing next to a dictation.
- Phase C, "paste-to-hooks-active": time between the paste and the hooks being live. A key typed earlier than this is missed. With `-HookFirst` the gap is 0, but the paste's own Ctrl+V shows up as `injected` events. Lite must ignore those.
- Phase C, "first non-injected event ... after hooks active" and "enter seen": the first real keystroke after the paste and the Enter must both land inside the window. `enter seen: false` means the hook missed it or you did not press Enter.
- Callbacks (`callback_us`): time spent in our own hook logic. The system drops a hook that takes about 300 ms. Mouse moves are the hot path; they are counted but only summarized in phase B.
- Whether the hooks are really gone after removal is not tested. Windows gives no API to list them. The program only shows that the remove call returns and the thread ends.

Dry run (cycles only, no typing, no paste, no clipboard): `spikes/m7/target/release/m7-hooks.exe --dry-run`.
