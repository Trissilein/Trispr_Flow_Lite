# Repetition guard and attention cues (owner request 2026-12-04)

## Incident
A 135.6 s take came back as 2,194 characters; from char 1,291 (59 %) the same sentence repeated 43 times, so the last 41 % of
the speech was lost. Whisper loops inside its 30 s windows and cannot leave: `core/engine.rs:774-782` sends
`temperature_inc = 0.0` ("no fallback loops"). Logs show no error, `engine_restarts=0`; refinement then timed out (2.5 s)
on the long text, raw text pasted. No audio is stored. The owner often does not look at the monitor while dictating.

## Part A: guard (core)
1. Turn the temperature fallback on (`temperature_inc` 0.2, whisper default entropy/compression thresholds). Check that the
   whisper.cpp server version in use accepts the fields you send (`whisper-server` 1.9.5 request fields).
2. Detect a loop in the transcript (pure function, unit tests: the same word n-gram repeating back to back many times, e.g. 5
   or more; normal speech with short repeats like "no no no" or "very very good" must not trigger). When found: transcribe the
   same samples once more with a higher fixed temperature and fallback on; if still looping, cut the repeated tail down to one
   occurrence, paste what is left and tell the user.
3. Tell the user through the pipeline events (a new notice event or the existing dropped/held mechanism, whichever is smaller;
   the text names what happened in plain words: "Repeated words cut. Part of the recording may be missing."). The overlay
   shows it with the existing flash (`Flash::message`, view.rs); History keeps the cleaned text and records the reason in
   the stage trace.
4. Never block or lose the take: any failure of the guard keeps today's behaviour.

## Part B: attention cue (overlay, after A)
A configurable cue in the Overlay section for "something needs you": a paste held or waiting, repetition cut, errors that are
not self-explanatory. Options: Off, Bar flash (today's), Sound (the system sound, short, like `limit_cue`), Screen flash (a
soft full-monitor tint, click-through, a single fade, no pure white: photosensitivity), and a combined choice. The screen
flash needs a transparent click-through window on the monitor with the cursor: smallest build, no new Tauri commands.

## Rules
CLAUDE.md. Budget raise only with a dated note. English UI strings. No visible console windows. Do not touch the owner's
`%LOCALAPPDATA%\TrisprFlowLite` data or running processes. Agents cannot judge a flash by eye: take a screenshot of the result
where possible and say what was not seen.
