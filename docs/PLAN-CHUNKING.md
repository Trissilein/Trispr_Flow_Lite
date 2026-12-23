# Plan: work on long dictations while the user is still speaking

2026-12-23. Plan only, no product code. Based on `main` (0.8.8) and PR #10 (0.8.9, refinement deadline grows with text length; still open, CI green). Merge PR #10 before stage 1: both touch `modules/refinement/mod.rs`.

Owner decision (2026-12-23): short dictations stay exactly as today; above a threshold the app works in chunks while the user speaks.

## Answer in short

- The idea holds for **latency**: with all three stages the computed wait after release stays at about 1 s for 30 s, 60 s and 140 s of speech (today 2.2, 3.4, 4.7 s). Measured on synthetic speech on the office laptop; see "Measurement".
- The gain comes from **refining during the recording** (stage 3). Background transcription alone (stage 2) saves 0.3 to 1.3 s, because one Whisper request costs about 0.3 s whatever its length up to 15 s and only 1.2 s at 90 s.
- Stage 1 saves no time. It stops one rejected word from throwing away the whole refinement, and it is what stage 3 is built on.
- **Quality on real speech is not proven.** Stages 2 and 3 should not be built before the measurement has been repeated on a few real recordings.

## Why it is worth it (the office laptop's own log)

254 push-to-talk takes in `app.log` (lengths and outcomes only, no text):

| Take length | Takes | Refinement missed its deadline | Refinement rejected by the guard |
|---|---|---|---|
| under 15 s | 193 | 1 | 7 |
| 15 to 30 s | 41 | 1 | 6 |
| 30 s and more | 20 | 10 | 4 |

Median take 8 s, 90th percentile 28 s, longest 75 s. Takes over 15 s are 24 % of all takes and 58 % of all recorded audio. The deadline misses date from the fixed 2.5 s (PR #10 addresses them); the rejections stay.

## Rule for chunking

1. Under the threshold nothing changes: one Whisper request, one refinement request.
2. The pauses are watched from the start of the take, but nothing is sent before the recording reaches the threshold.
3. At the threshold, cut at the latest pause already passed that keeps the first chunk under 28 s.
4. After that, cut at the next pause once the chunk holds at least the minimum length.
5. **No pause, no cut.** A chunk may then grow past 30 s; Whisper handles it as it does today.
6. A pause is at least 500 ms of silence; the cut is in its middle.
7. The whole take stays in memory as today. Any failed chunk request, a cancel or any doubt ends in the current single pass over the full audio (or in nothing, for a cancel).

**The 30 s window.** Whisper's encoder always works on a 30 s frame. A chunk of 2 s costs almost as much as one of 20 s (0.31 and 0.44 s), so very short chunks only multiply work. A minimum of **10 s** is the better trade: with 20 s (and blocks of 300 characters) the 35 s clip lost the whole gain (2.03 instead of 1.04 s) and the longer clips about 0.3 to 0.5 s, for 16 to 22 % less GPU time. Above 30 s whisper-server slides the window itself, and with `no_timestamps` (what we send) words can get lost there: in the measurement a 36 s clip without a usable pause lost seven words in the single pass, and a 140 s clip lost a whole sentence. Chunks under 30 s lost neither. This concerns today's app too, but it is shown on synthetic speech only.

**Threshold.** 15 s was the starting guess. Measured: at 16 s the wait goes from 1.21 to 1.09 s (no real gain), at 35 s from 2.24 to 1.04 s. A second run with a 20 s threshold left the 16 s clip on today's path and gave the same waits for the longer clips (1.02, 1.34, 0.82 s). Recommendation: **20 s**, a constant in the code. That touches about 15 % of takes and 46 % of the audio. Nothing between 16 and 35 s was measured.

## Stages

### Stage 1: refine and guard in sentence blocks, after release

All inside `modules/refinement`; no core change.

- Split the finished text into sentences and group them greedily from the start into blocks of about 200 characters (what was measured). A text that makes one block behaves exactly as today.
- Never end a block right before a sentence that opens with a take-back marker ("Nein warte", "no wait", `guard::marker_at`).
- One request and one `check_for` per block. A rejected or failed block keeps its spoken text; the others stay refined. The stage trace says how many blocks were kept as spoken.
- Only for Clean and Grammar presets. A Rewrite preset (summary, prompt) needs the whole text and stays as today.
- Keep line breaks the model adds (preset "Copy words").

Gain: none in time (block sum within 0.15 s of the single request up to 60 s of speech). A rejection like "Parallel zu" to "Parallel dazu" costs one block instead of the whole dictation. In the measurement the 140 s clip was rejected as a whole ("result drops a negation"); in blocks, 0 of 7 were rejected. Also the first step towards `MAX_INPUT_CHARS` no longer meaning "not refined" (the limit can then apply per block).

About 70 Rust lines. Tests: block borders (marker, one block, no punctuation), a rejected middle block keeps the others, rewrite presets unsplit.

Known limit: a correction that reaches back more than one sentence ("streich den ersten Satz") is no longer seen if that sentence sits in an earlier block.

### Stage 2: transcribe finished chunks in the background

- New `core/chunks.rs`: a pure chunker (frames in, cut positions out) plus a thread that lives only while recording. It reads `Capture::tap_take` (`core/audio.rs`), so it blocks on frames: **no timer**, nothing at idle. The tap drops frames only when its queue is full, and this consumer only appends, so give it a generous capacity.
- Pause detection: move `modules/vad/detect.rs` (pure, tested, adaptive noise floor) to `core/` and use it from both. A fixed level would call a quiet microphone silent.
- Each chunk goes through `Engine::transcribe_with` (dictation priority), not `transcribe_background`: the live preview then gets "busy", not the chunk. `guard_loops` applies per chunk.
- Prompt: the last 200 characters of the text so far, then the vocabulary terms (Whisper cuts an over-long prompt at the front, so the terms survive). Measured on the 140 s clip: 33 word errors with the previous text, 70 without.
- At release: wait for the running request, transcribe the rest (`samples[last_cut..]` of the finished take), join. Skip a rest with no voiced audio; Whisper invents text for silence.
- The state machine does not change: `Action::Transcribe` still ends in `Input::Transcribed`.

Gain: 0.1 s (16 s), 0.3 s (30 s), 0.6 s (60 s), 1.3 s (140 s). Also the quality point under "The 30 s window".

About 180 Rust lines plus the switch (below). Tests: the chunker on synthetic signals (no pause, pause before the threshold, minimum length), join and fallback with a fake engine, cancel.

### Stage 3: refine finished chunks during the recording

- One new hook, `TextStages::prepare(text_so_far)`, called after each chunk transcript. The registry runs the quick stages (vocabulary) on it and hands it to refinement.
- Refinement splits it with the same function as stage 1 and refines every block that already has a further sentence after it. So **the last sentence is always held back** and "nein warte" at the start of the next chunk can still change it. In the measurement "auf Dienstag. Nein warte, auf Donnerstag" fell across a cut and came out right.
- Results go into a per-take cache (block input to accepted output). At release, `transform_text` runs as today, finds the finished blocks and asks only for the rest. A block whose input differs (cleanup, vocabulary) misses the cache and is simply refined again: correct, only slower.

Gain: the wait becomes about 1 s at any length (table below).

About 90 Rust lines. Tests: cache hit and miss, held-back sentence, take-back across a chunk border, cancel clears the cache, a block still running at release is awaited within the stage deadline.

Ship stages 2 and 3 together: stage 2 alone is not worth a release.

## Compared with Whisper-Streaming (LocalAgreement-2)

[Macháček, Dabre, Bojar, arXiv 2307.14743](https://arxiv.org/abs/2307.14743) re-run Whisper on a growing buffer (about 30 s, trimmed at sentence ends using word timestamps) and commit the words two consecutive outputs agree on; the init prompt is the last 200 confirmed words; they report 3.3 s average latency with large-v2 on an NVIDIA A40. That solves showing text live. We need the text only at release, so agreement between repeated runs buys nothing and costs many times the GPU work (each run is at least 0.3 s here), plus timestamps we do not request. Cutting at pauses asks Whisper once per chunk. Taken over from there: the previous text as prompt.

## GPU, battery, idle

- **Memory:** nothing extra. Same two servers, same context; blocks are smaller than today's request.
- **Contention:** during a long take, chunk transcription and block refinement run on the same GPU, possibly at once. A release while a block is running waits for it. The measurement ran the jobs one after the other; real overlap is **not measured**.
- **Battery:** more GPU work for long takes: 2.2 to 2.7 s (35 s clip), 3.4 to 4.7 s (60 s), 4.7 to 10.5 s (140 s, 12 chunks; part of it is text the single pass lost). A higher minimum chunk length lowers this and costs speed (see above). Watts were not measured. The switch is the way out; no own battery mode.
- **Idle:** no new timer, thread or process.

## Settings

One switch, nothing else:

| | |
|---|---|
| Where | General page, first card, below "Language" (it affects transcription and refinement, so not on the Refinement page) |
| Label | Process long dictations while you speak |
| Hint | Long dictations are prepared at your pauses, so the text appears sooner. Uses a bit more GPU. |
| Key | `chunk_long` (core setting) |
| Threshold | no field, no `settings.json` key: a constant until a real user needs another value |

Stage 1 gets no switch: it only changes what happens to a long text when a part of it goes wrong.

## Line budgets

`npm run budget` on `main`: Rust 19,898 of 19,900, TypeScript 4,273 of 4,276. **Nothing fits without raising them.** Estimate: Rust +360 (stage 1: 70, stage 2: 190, stage 3: 100), TypeScript +3 to 5, CSS 0. Moving the detector is line-neutral.

## Risks

| Risk | Answer |
|---|---|
| Words lost or a wrong period and capital at a cut | cut only in the middle of real pauses, previous text as prompt; judge on real recordings before building |
| The prompt makes Whisper repeat or invent | `guard_loops` per chunk; fall back to the single pass |
| Text invented for a silent rest | skip a rest without voiced audio |
| Noisy room or no pauses: no cut | harmless, today's behaviour |
| Language "auto" per chunk translates a short foreign part | test with mixed German and English; if bad, pin the language of the first chunk |
| GPU busy at release, slower than computed | measure with real overlap in stage 2; the deadline of PR #10 still bounds refinement |
| Live preview gets fewer turns | accepted |

## Measurement

`tools/measure/chunking.py <out-dir> [my.wav ...]`: own whisper-server and llama-server (engine, models and runtime of the installed app, preset Minimal, requests as the app sends them), pauses and cuts as above, then a computed timeline with one job on the GPU at a time. The guard verdicts come from the real `guard.rs`. Set `GGML_VK_VISIBLE_DEVICES` to the dedicated GPU (1 on the office laptop).

Run of 2026-12-23: RTX PRO 2000 laptop on mains, `large-v3-turbo-q8`, Qwen3.5-4B; TTS voices Hedda (German) and Zira (English sentences); threshold 15 s, pause 500 ms, minimum chunk 10 s, block 200 characters; median of three refinement runs. The installed app stayed loaded. Variants: `CHUNK_MIN_S=20 BLOCK_MIN_CHARS=300` and `CHUNK_THRESHOLD_S=20` (results in the text above).

Wait after release in seconds:

| Clip | Length | Pauses / chunks | Today | Stage 1 | Stage 2 | Stage 3 | Word errors single / chunked |
|---|---|---|---|---|---|---|---|
| short | 16 s | 3 / 2 | 1.21 | 1.26 | 1.09 | 1.09 | 0 / 0 of 38 |
| 30 s | 35 s | 7 / 3 | 2.24 | 2.32 | 1.92 | 1.04 | 1 / 1 of 79 |
| 60 s | 63 s | 13 / 6 | 3.40 | 3.53 | 2.81 | 1.33 | 24 / 24 of 147 |
| 120 s | 138 s | 33 / 12 | 4.73 | 7.41 * | 3.39 | 0.82 | 68 / 33 of 322 |
| no pauses | 36 s | 1 / 2 | 2.47 | 2.47 | 2.10 | 2.17 | 7 / 0 of 102 |

\* Not a fair pair: here the single refinement request returned 972 of 1,660 characters (the clip repeats sentences) and was rejected, so it was cheap and useless.

Whisper seconds by audio length: 2 s 0.31, 10 s 0.34, 20 s 0.44, 28 s 0.50, 35 s 0.69, 55 s 0.80, 90 s 1.17.

Most of the word errors at 60 and 140 s are the English sentences, which are missing from the transcript **with and without chunking**. Unrelated to this plan and possibly an effect of the voice change in synthetic speech; worth one look with a real mixed dictation.

What this does not show: quality at cuts in real speech (TTS pauses are clean and mostly at sentence ends), real GPU overlap, battery drain, the paste itself.

**Confirm or kill, before stage 2:** record three or four real dictations of 30 to 90 s as 16-bit WAV (Windows Sound Recorder, format WAV), with natural hesitations, a "nein warte" and some English, and run the script.

- Go: for takes of 30 s and more the computed wait is at most half of today's, and reading both texts side by side shows no word lost, doubled or broken at a cut.
- Stop: cuts damage words or sentences, or real speech has so few 500 ms pauses that long takes are not cut. Stage 1 is worth building either way.

## Open decisions

| # | Question | Recommendation |
|---|---|---|
| 1 | Raise the budgets (Rust about +360, TypeScript +5)? | Yes; stage 1 alone needs +70 Rust |
| 2 | Threshold 15 s or 20 s? | 20 s, constant in code |
| 3 | Switch default in the first release with stages 2 and 3 | Off; on after a week of the owner's own use |
| 4 | Build stage 1 now, stages 2 and 3 only after the real-speech run? | Yes |
| 5 | Stage 1 without a switch? | Yes |
