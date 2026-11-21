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

### Fixed

- Two dictations within a third of a second no longer leave the first dictated text on the clipboard instead of your own content.
- A clipboard that could not be read completely is no longer emptied after the paste; the dictated text stays instead.
- A microphone that fails during a recording now reports an error instead of transcribing a cut-off take.
- Settings that could not be saved no longer appear saved until the next restart.
