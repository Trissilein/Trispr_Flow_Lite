# Game input and hands-free robustness (owner report 2026-11-29)

Plan: `C:\Users\trist\.claude\plans\serene-splashing-wigderson.md` (owner approved).

## Findings (read from executed code)

1. Hotkey release in games: `global-hotkey` 0.8.0 (`platform_impl/windows/mod.rs:152-175`) sends Pressed on
   `WM_HOTKEY`, then a new thread polls `GetAsyncKeyState(main key only)` every 50 ms, first poll without sleep, and
   sends Released on 0. No pairing with Pressed; one poller per `WM_HOTKEY`. With WoW in front, holding the PTT key
   gives many "Too short" takes (`MIN_HOLD_MS` 250, `core/pipeline.rs:21`). Cause in WoW: unproven.
2. Paste into WoW chat fails: `core/platform/windows.rs` `key()` sends VK only (`wScan: 0`). Games often ignore
   VK-only input. Second hypothesis: WoW reads the clipboard after the restore (`RESTORE_DELAY` 350 ms, `paste.rs:18`).
   The focus check is not the cause (WoW gives `Unknown`, which pastes).
3. Hands-free: `HANGOVER_MS` 900 (`modules/vad/detect.rs:47`), minus `grace_ms` 300 for the detector, plus 300 ms
   capture tail: a thinking pause of ~0.9 s ends the take.
4. Hands-free: each take pastes on its own, `cleanup::clean` trims, no separator: words stick together.

## Decisions

- 3: `HANGOVER_MS` 1500. No new setting.
- 4: separator in `Paster::paste_now`: same target window, under 30 s since the last paste, last text did not end in
  whitespace → prepend one space. History and `last_text` keep the text without it.
- Diagnosis before fixing 1 and 2: log lines only (step 2), the owner tests in WoW, then step 3.

## Owner test in WoW with 0.7.16 (2026-11-29, dev log `TrisprFlowLite-dev\logs\app.log` from 14:41:55)

- Holding Ctrl+Y: `Ptt Pressed` and `Ptt Released` in the SAME millisecond, again every ~30 ms (keyboard auto-repeat
  rate) for as long as the key is held. So `GetAsyncKeyState(VK_Y)` reads 0 while WoW is in front, and
  `MOD_NOREPEAT` does not hold back the repeats. Likely cause: WoW reads raw input (`RIDEV_NOLEGACY`-style), which
  leaves the async key state unset. Hypothesis 1 confirmed in mechanism.
- Paste: `paste: window class waApplication Window, SendInput 4/4`, nothing arrives in the chat box, also not the
  previous clipboard content ("MARKER"). The keystroke is accepted by Windows but ignored by WoW: hypothesis 2a (no
  scan code). 2b (restore too early) ruled out.
- Outside WoW (Chrome_WidgetWin_1) everything works.

## Step 3 decisions

- Paste (revised 2026-11-29, owner-proven recipe of the old app, enigo 0.1.3 `win_impl.rs:225-270`): Ctrl as plain VK (wScan 0), V as `KEYEVENTF_SCANCODE` with wVk 0 and wScan from `MapVirtualKeyW`, 20 ms between V down and V up. Replaces "VK plus wScan".
- PTT release: a `WH_KEYBOARD_LL` hook installed only while a PTT take records (from `Pressed` to the end of the
  take; pattern `menu_hooks` in `core/platform/windows.rs`); the key-up of the PTT main key (or of all its modifiers)
  ends the take. The library's `Released` is ignored for PTT. Repeated `Pressed` while recording stay ignored
  (pipeline already does). Safety net: the existing take time limit. Nothing runs at idle.

## Result 2026-11-29 (0.7.17 field test)

- WoW is not elevated. A standalone script with the scan-code recipe and no clipboard access pasted nothing; the
  owner's real Ctrl+V works. The old Trispr Flow fails the same way in the current WoW (it worked in an older WoW
  version). So current WoW ignores injected keystrokes: no SendInput variant can fix it. Owner decision: build nothing
  further; he pastes himself. Scan-code recipe stays (harmless, matches the old app).
- PTT release hook (0.7.17): unproven in WoW, the test ran with hands-free on, so the PTT presses landed in a
  hands-free take and were ignored.

## Rules

CLAUDE.md. No visible windows, no focus theft, never write the owner's clipboard or data, never kill his processes
(a running `trispr-flow-lite*.exe` is his). Agents cannot test in WoW: say so, never claim it works there.
