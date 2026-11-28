# Paste when no text field has focus (owner request 2026-11-28)

Problem: the owner often is no longer in a text field when a dictation is pasted, and the text goes
"into nowhere". Decided: build stage 1 and stage 2.

## Stage 1: detect and paste later (always on)

- Before pasting, check whether the focused element is an editable text field (Windows UI Automation:
  focused element, ControlType Edit/Document, ValuePattern not read-only or TextPattern, IsPassword).
  The caret alone is not enough (Chromium/Electron often report none).
- No text field: do not send Ctrl+V. The overlay says "No text field. Press <hotkey> to paste." The text
  is in History anyway.
- New hotkey "Paste last dictation" (default Ctrl+Alt+V, changeable like the other hotkeys) and a tray
  item: pastes the last dictation where the focus is now, through the same clipboard save, paste,
  restore routine (core/paste.rs).
- Unknown detection result (UIA error/timeout): paste as today (never lose the normal case).

## Stage 2: paste automatically when a text field gets focus (setting, default off)

- The dictation waits as "pending paste"; the overlay shows it with a countdown (default 20 s).
- A UIA focus-changed event (no idle timer; CLAUDE.md: no periodic timers at idle) that lands on an
  editable field pastes it once.
- Guardrails: never into password fields, never into the app's own windows, Esc cancels, timeout
  cancels, only once, a new dictation replaces the pending one.

## Feedback in the overlay (owner, 2026-11-28)

- The user must always see when something was pasted automatically (stage 2) or held back (stage 1).
- Bar and dot style: a short flash in a distinct colour.
- Card style: use the live-transcript text area for real text: while pending, "Waiting for a text field ·
  14 s · Esc cancels" plus the first words of the dictation; after an automatic paste, "Pasted into
  <app/window title>" plus the first words, shown for a few seconds. Stage 1: "No text field · <hotkey>
  pastes it" plus the first words.
- Reuse the existing overlay states/flash mechanism (e.g. `Flash::line`), no new window.

## Rules

CLAUDE.md, .agents/REWORK-BRIEF.md. No visible console windows; isolated instances on DISPLAY2, no
focus theft of the owner's windows; never write the owner's real clipboard or data
(`\\localhost\C$\...` read-only; MSIX virtualizes %LOCALAPPDATA%). Settings English, sentence case.
