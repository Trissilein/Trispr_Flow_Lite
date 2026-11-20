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
