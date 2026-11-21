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
