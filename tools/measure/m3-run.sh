#!/usr/bin/env bash
# M3: transcribe dictations with the main model and preview candidates, WER against ref/.
# usage: m3-run.sh [--dry] [--text-only]   --text-only skips the foreign-process blocker (noted in results.md)      --dry = jfk.wav only (proves the chain)
# env:   LANG_OPT  whisper language (default de; use auto to test auto-detect)
#        ENGINE    folder with whisper-cli.exe (default spikes/rt195/vulkan)
# Only local models are used. Missing ones are listed, never downloaded. No timings are taken (game may run).
set -u
HERE=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$HERE/../.." && pwd)
ENGINE=${ENGINE:-$ROOT/spikes/rt195/vulkan}; LANG_OPT=${LANG_OPT:-de}
OUT=$ROOT/spikes/m3; DICT=$ROOT/spikes/dictations; REFS=$HERE/dictations/ref
W=/d/GIT/whisper.cpp
# label=path ; preview candidates from TECH-CHECK T2 that run in whisper.cpp
MODELS=("main-turbo=$W/models/ggml-large-v3-turbo.bin" "preview-base=$W/ggml-base.bin"
        "preview-small=$W/models/ggml-small.bin" "preview-tiny=$W/models/ggml-tiny.bin")
export PATH="/c/Program Files/ffmpeg/bin:$PATH"
TEXTONLY=0; DRY=0
for a in "$@"; do case $a in --text-only) TEXTONLY=1;; --dry) DRY=1;; esac; done
if [ $TEXTONLY = 0 ] && pgrep -f -i 'whisper-server|trispr-flow|llama-server|ollama' >/dev/null 2>&1; then echo "BLOCKED: foreign speech/LLM server running (use --text-only for text results only)"; exit 2; fi
[ $TEXTONLY = 1 ] && echo "NOTE: --text-only, foreign processes may run; only text results are valid, no timings taken."
if [ $DRY = 1 ]; then
  OUT=$ROOT/spikes/m3/dry; DICT=$OUT/in; REFS=$OUT/ref; LANG_OPT=en; mkdir -p "$DICT" "$REFS"
  cp "$W/samples/jfk.wav" "$DICT/jfk.wav"
  echo "And so my fellow Americans, ask not what your country can do for you, ask what you can do for your country." > "$REFS/jfk.txt"
fi
mkdir -p "$OUT/wav16" "$OUT/txt"; WO=$(cygpath -m "$OUT")
JOBS="["; SEP=""; MISSING=""; USED=""
for M in "${MODELS[@]}"; do
  L=${M%%=*}; P=${M#*=}
  [ -f "$P" ] && USED="$USED $L" || MISSING="$MISSING\n  $L  $P"
done
for A in "$DICT"/*.wav "$DICT"/*.m4a; do
  [ -f "$A" ] || continue
  N=$(basename "${A%.*}"); [ -f "$REFS/$N.txt" ] || { echo "skip $N: no ref"; continue; }
  ffmpeg -y -loglevel error -i "$A" -ar 16000 -ac 1 -c:a pcm_s16le "$OUT/wav16/$N.wav" || continue
  for M in "${MODELS[@]}"; do
    L=${M%%=*}; P=${M#*=}; [ -f "$P" ] || continue
    "$ENGINE/whisper-cli.exe" -m "$P" -f "$OUT/wav16/$N.wav" -l "$LANG_OPT" -nt -otxt -of "$OUT/txt/$N.$L" >/dev/null 2>&1
    [ -f "$OUT/txt/$N.$L.txt" ] || { echo "FAIL $N $L"; continue; }
    JOBS="$JOBS$SEP{\"clip\":\"$N\",\"model\":\"$L\",\"hyp\":\"$WO/txt/$N.$L.txt\",\"ref\":\"$(cygpath -m "$REFS")/$N.txt\"}"; SEP=","
  done
done
echo "$JOBS]" > "$OUT/jobs.json"
[ "$SEP" = "" ] && { echo "no recordings found in $DICT"; exit 1; }
python -I "$HERE/dictations/wer.py" "$WO"
echo "models used:$USED"; [ -n "$MISSING" ] && printf "models missing (not downloaded):$MISSING\n"
[ $TEXTONLY = 1 ] && echo "
Condition: --text-only, foreign processes may have run. Text results only." >> "$OUT/results.md"
echo "language=$LANG_OPT engine=$ENGINE results=$OUT/results.md"
