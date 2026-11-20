#!/usr/bin/env bash
# Warm-server Whisper benchmark for the technical check (M1).
# Starts one whisper-server, sends one warm-up and five timed requests per clip, stops only its own server.
#
# usage:  whisper-bench.sh <engine-dir> <label> [extra whisper-server args...]
# env:    MODEL  path to a ggml model   (default: the old app's large-v3-turbo)
#         CLIPS  folder with .wav clips  (default: bench/fixtures/short of the old repo next to this one)
#         GGML_VK_VISIBLE_DEVICES=<n>    pick a Vulkan device by index
#
# Close every other GPU app first (old Trispr Flow, Ollama, games). A shared GPU falsified the first run.
set -u
ENGINE=$1; LABEL=$2; shift 2
HERE=$(cd "$(dirname "$0")" && pwd)
MODEL=${MODEL:-$(ls "$LOCALAPPDATA/Trispr Flow/models/"*turbo.bin | head -1)}
CLIPS=${CLIPS:-$HERE/../../../Trispr_Flow/bench/fixtures/short}
PORT=8199
LOG="$TEMP/whisper-bench-$LABEL.log"

echo "GPU memory in use before start: $(nvidia-smi --query-gpu=memory.used --format=csv,noheader 2>/dev/null || echo 'n/a (no NVIDIA tool)')"
"$ENGINE/whisper-server.exe" -m "$MODEL" --host 127.0.0.1 --port $PORT "$@" > "$LOG" 2>&1 &
PID=$!
for i in $(seq 1 60); do curl -s -o /dev/null "http://127.0.0.1:$PORT/" && break; sleep 0.5; done
echo "== $LABEL: $(grep -E 'using .* backend' "$LOG" | head -1 | sed 's/.*: //')"
grep -E "^ggml_vulkan: [0-9]|Device [0-9]:" "$LOG" | cut -c1-110
for F in "$CLIPS"/*.wav; do
  curl -s -o /dev/null -F file=@"$F" -F response_format=json "http://127.0.0.1:$PORT/inference"
  T=""
  for i in 1 2 3 4 5; do
    T="$T $(curl -s -o /dev/null -w '%{time_total}' -F file=@"$F" -F response_format=json "http://127.0.0.1:$PORT/inference")"
  done
  echo "$(basename "$F"):$T"
done
kill $PID 2>/dev/null
wait $PID 2>/dev/null
