# Changelog

All user-visible changes. Newest first.

## Unreleased

### Added

- Tray app that starts without a window and uses no CPU while idle. Tray menu: status, settings, quit.
- Push-to-talk (`Ctrl+Alt+D`, hold) and hands-free toggle (`Ctrl+Alt+Shift+D`). Presses under 250 ms are ignored.
- Two microphone modes: always open with 1.5 s pre-roll (default), or open on key press. Both keep recording 300 ms after release.
- Local transcription through `whisper-server`, started on the first key press and stopped after 5 minutes without use.
- Cleanup of every transcript: spacing, capitalisation, removal of Whisper's noise tags and invented filler on silence.
- Paste into the active window; the previous clipboard content comes back afterwards.
- Settings file with defaults, tolerant of old or broken files.
- `--selftest <wav>` prints the transcript and timings as JSON; `--quit` ends a running instance.
- Esc while recording discards the take; Esc works normally the rest of the time.
- A take ends by itself after 5 minutes (`max_take_s`), so a forgotten hands-free take does not record for hours.
- The settings window opens centred on the monitor under the mouse pointer.
- A hotkey that another program holds is refused with a message naming it; the previous hotkeys stay active.

- Hands-free mode (off by default): starts a dictation when you speak and ends it after a pause. One setting: sensitivity. Needs the microphone mode Always open. The toggle key also ends a hands-free take.
- Refinement module (off by default): cleans dictated text with a local llama-server model; results that translate or rewrite are discarded.
- Overlay: a small indicator that never takes focus shows recording with the microphone level, transcribing, refining and short messages; drag it where you want it, the position is kept.
- Settings window: all settings on one page, grouped into dictation, microphone and modules, with hotkey recording that checks whether a combination is free.
- History: every dictation is kept on this PC (up to 2000), searchable in settings, with copy, delete, clear all and export to Markdown, text or JSON.
- Vocabulary module (off by default): your terms bias the recognizer, correction pairs fix words after each dictation, opt-in learning suggests corrections for you to accept or reject, one-click import of the old app's terms. Corrections run before refinement and do not show "refining".
- Live transcript (optional, off by default): the overlay shows the recognized text while you speak. The speech engine is asked about once a second with the same model, only during a recording; the pasted text is not delayed, and the preview switches itself off on a PC that is too slow. The preview includes the words spoken just before the key press and uses your vocabulary terms.
- Overlay: live transcript layout, Cancelled message, two-line errors.
- Modules can add entries to the tray menu; the tray tooltip shows the current state or the last error.

### Fixed

- A hands-free take of rustling or breathing is no longer pasted as "You" or similar filler.
- The last dictation is no longer missing from the history when the app is closed right after it.
- A module switch in settings.json that is not on or off is refused with a message instead of being stored.

- Two dictations within a third of a second no longer leave the first dictated text on the clipboard instead of your own content.
- A clipboard that could not be read completely is no longer emptied after the paste; the dictated text stays instead.
- A microphone that fails during a recording now reports an error instead of transcribing a cut-off take.
- Settings that could not be saved no longer appear saved until the next restart.
