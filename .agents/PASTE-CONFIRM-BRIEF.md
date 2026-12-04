# Paste confirmation (owner request 2026-12-04)

## Problem
The app cannot tell whether a paste landed. Current WoW ignores injected Ctrl+V; `SendInput 4/4` only says the
events were queued. Result: text lost silently, no cue, owner thinks the take is gone (it is in History and
`Pipeline::last_text`, Ctrl+Alt+V pastes it again).

## Build (Version 0.7.24)
1. **Confirm via delayed rendering** (`core/paste.rs` `paste_now`, `core/platform/windows.rs` clipboard code).
   Put the text on the clipboard as CF_UNICODETEXT *delayed* (`SetClipboardData(fmt, NULL)`), own a hidden
   message-only window that answers `WM_RENDERFORMAT` (provide the text, mark "requested" with a timestamp). Send
   Ctrl+V. Wait up to ~600 ms (poll the flag every 20 ms, on the paste thread, not a timer at idle) for a request.
   - Requested: `Confirmed`. Not requested: `Unconfirmed`.
   - Keep the existing snapshot/restore of the user's clipboard (350 ms restore, JOIN separator, Fake `Clip` tests).
     Restore must not run before the confirm wait ends; restore must also handle `WM_DESTROYCLIPBOARD`/ownership
     loss without panics. If delayed rendering fails to set up, fall back to today's immediate set (result
     `Unknown`, treated as confirmed: never worse than today).
   - Known weakness, state it in the changelog: clipboard managers read at once, so they can fake a confirm.
2. **Tell the user on `Unconfirmed`.** New pipeline outcome (smallest: reuse `Event::Error{stage:"paste"}` or the
   held mechanism, whichever is less code) with the plain text "Paste not confirmed. The text is in History;
   Ctrl+Alt+V pastes it again." Cue: the existing attention cue (`overlay/cue.rs`) with a **sound always** for this
   case, because the overlay is not visible over fullscreen games. History entry records `pasted: false` and the
   reason in the stage trace; the text stays in `last_text`.
3. Never block or lose a take: any failure keeps today's behaviour.

## Rules
CLAUDE.md. Dated budget note if you raise a budget. English UI strings. Tests with the fake `Clip` for:
confirmed, unconfirmed, setup-failure fallback, restore ordering. No real clipboard test touching the owner's
clipboard outside a unit test with the fake. Do not touch `%LOCALAPPDATA%\TrisprFlowLite*` or running processes.
Own files only; commit nothing, orchestrator reviews and commits. Version bump 0.7.24 + CHANGELOG + ARCHITECTURE.

## Report
Report format of the user's SUBAGENTS rule 8 (DONE/BLOCKED, files, proof command + result, assessment, open risks).
Honest about what was not tested in a real app (no WoW test possible).
