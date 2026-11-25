# Acceptance test 0.5.0

About 20 minutes: parts 1 to 6 repeat the 0.4.0 steps (skip what you already did), parts 7 to 9 are new in 0.5.0 (about 10 minutes). Use the real exe (`npm run app`, or the exe you normally run; on a PC without the engine and model files see "Office note" in `STATUS.md` first). One action per step. Note the step number of anything that differs from "Expect".

Marked **[manual only]**: no agent could test this step. Agents had no interactive desktop; the overlay, the model table, the quick menu, the Updates versions and the settings were checked only in a browser mock, with simulated input or in isolated instances. Dictation itself (engine, refinement, the guard on a real model) was proven headless with the self-test on 2026-11-24 (`docs/TECH-CHECK.md`, "0.4.0 close"). The 0.5.0 refinement runtime install was run headless with a real download and self-test (STATUS, 2026-11-24).

Needs: a microphone, Notepad, a second monitor for part 2 (skip steps 11 and 14 without one), internet for part 8, a refinement model installed. Refinement and Live transcript on for parts 2 and 5.

## 1. Dictation basics

1. Open Notepad and click into it. Hold `Ctrl+Alt+D`, say "This is a short test.", release. **[manual only]**
   Expect: the text appears in Notepad within a moment.
2. Copy some text (for example the word "keep") before the next step. Do step 1 again.
   Expect: after the paste, Ctrl+V in Notepad pastes "keep" again (clipboard restored). **[manual only]**
3. Press `Win+V` (Windows clipboard history).
   Expect: the history shows "keep" but none of your dictations. Close it with Esc. **[manual only]**
4. Press `Ctrl+Alt+Shift+D`, speak a sentence, press `Ctrl+Alt+Shift+D` again.
   Expect: the sentence is pasted after the second press. **[manual only]**
5. Hold `Ctrl+Alt+D`, speak, press Esc, release.
   Expect: overlay shows "Cancelled", nothing is pasted. Esc pressed in Notepad with no dictation running works as usual. **[manual only]**

## 2. Overlay

Settings, Overlay.

6. Set Style to Dot. Hold `Ctrl+Alt+D` and speak loudly.
   Expect: a meter dot that follows your voice and grows around its centre (it does not climb upwards from a fixed bottom edge). Then Bar: a bar meter. Then Card: a pill with a label. **[manual only]**
7. Move the Opacity slider.
   Expect: the overlay appears for about a second at that opacity, as it looks while recording, with no frame, no "Drag to move" and no Done; it does not open move mode. It hides about a second after you stop. **[manual only]**
8. Click "Move overlay".
   Expect: a thin frame with corner handles, one toolbar (grip, label "Drag to move", Done), and a fine grid (40 px) over the monitor with a pink centre line. Done is the accent button and fully opaque even at low opacity. **[manual only]**
9. Drag the overlay by its toolbar or body.
   Expect: it moves with its content visible (also if Windows "Show window contents while dragging" is off). **[manual only]**
10. Drag it near the horizontal middle of the monitor.
    Expect: it jumps onto the pink centre line and stays there until you pull away (about 2 % of the monitor width). **[manual only]**
11. Drag it to the other monitor.
    Expect: it lands there, and its spot is the same relative place. **[manual only]**
12. Click on the grid, away from the overlay.
    Expect: move mode ends like Done; the grid is gone. Click "Move overlay" and press Done once to check the button works the same. **[manual only]**
13. With Live transcript on and Style Card, open move mode.
    Expect: the card shows "Drag the right edge to change the width."; dragging the right edge changes the live text width (240 to 800 px). **[manual only]**
14. Settings, Show when idle on. Move the mouse to the other monitor and wait about a second.
    Expect: the idle marker follows the cursor to that monitor. **[manual only]**

## 3. Settings window

15. Hands-free (Microphone section): switch it off.
    Expect: the fold still shows its options (Sensitivity), greyed out and disabled. Switch on: they are active. Same for Live transcript (Overlay section: Text width, size, colour). **[manual only]**
16. Appearance, Theme: choose Light, Dark, then Same as Windows.
    Expect: the settings window and the overlay follow at once. **[manual only]**
17. Microphone, Boost: move the slider to +12 dB and speak.
    Expect: the level bar next to the slider rises with it. Set it back to 0. **[manual only]**
18. Drag the settings window edge smaller and larger.
    Expect: it stops at about 720 x 480 at the smallest and 1280 x 960 at the largest; the content fills the width with an even margin; no maximise button. **[manual only]**

## 4. Engine

19. Open Engine. Read the speech engine and the refinement runtime lines.
    Expect: both show a dot and a state (Running, Starting or Stopped); after a dictation with refinement on the refinement runtime reads Running. **[manual only]**
20. Click the speech model dropdown.
    Expect: the list sits right under the dropdown, right edges aligned, and does not jump when you scroll; Esc or a click outside closes it. A table with columns Model, Size, State and actions: "Not downloaded" with Download; "Installed" with Use and Delete; the one in use shows "In use" with no Use and no Delete. **[manual only]**
21. Click Delete on an installed model that is not in use (only one you can download again).
    Expect: the button turns to Confirm; the model is deleted only by a second click; closing the list cancels. **[manual only]**
22. If a model is served by your own file: look at its row.
    Expect: State reads "On this PC" and the action is "Open folder", which opens Explorer on its folder. No Delete button; the app never deletes your own file. **[manual only]**

## 5. Refinement

23. Settings, Refinement on. Open the preset list, click "New preset", and open its kind.
    Expect: Minimal and Copy words built in; the new preset offers the kinds Clean, Grammar and Rewrite. **[manual only]**
24. Make the new preset kind Grammar with the prompt "Fix grammar mistakes in the German text. Output only the corrected text.", make it active, and dictate "Ich denke, das wir den Build morgen starten sollten, weil dass Wetter sonst schlechter wird."
    Expect: the text is corrected ("dass", "das"); the flow line reads Refined. With Minimal active the same sentence keeps its words and the flow line reads Raw or Unchanged, never a changed word. **[manual only]**
25. Dictate a sentence with a preset active, then look at the flow line in the header.
    Expect: a refinement that ran and changed nothing reads "Unchanged"; "Raw" appears only when refinement did not run, was rejected, failed or timed out, with the reason in the tooltip. **[manual only]**
26. With Minimal active, say a German sentence with an English word: "Ich muss das noch refinen und dann forwarden."
    Expect: the English words stay as spoken (not "refinieren", not "fordere"). **[manual only]**

## 6. Footer and History

27. Look at the footer of the settings window. Dictate once.
    Expect: three readings, Video memory, This app's video, App memory, with numbers that update after the dictation, and a "Free memory" button. **[manual only]**
28. Click "Free memory" (no dictation running).
    Expect: the button reads "Freed" for 2 seconds; video memory drops; the next dictation works and starts the engine again. **[manual only]**
29. Dictate once more, then click "History" in the navigation (amber outlined button with an arrow).
    Expect: the History window opens with your last dictation, grouped by day, and its header at once shows the flow and result of that dictation (not "No dictation yet"). **[manual only]**
30. Drag the History window smaller.
    Expect: it stops at about 480 x 400. **[manual only]**

## 7. Overlay quick menu and look (new in 0.5.0)

Settings, Overlay: Style Card, Show when idle on. Open Notepad and click into it.

31. Right-click the idle card.
    Expect: a menu opens at the pointer with Hands-free, Live transcript and Refinement (check marks show what is on), Microphone boost (Off, +6, +12, +18 dB), Move or resize, History, Settings. The menu is opaque even at low opacity. **[manual only]**
32. With the menu open, press Esc. Type a letter.
    Expect: the menu closes and the letter lands in Notepad: the focus never left the app you type in. **[manual only]**
33. Open the menu again and click somewhere else (Notepad text, the desktop).
    Expect: the menu closes at once; nothing stays hooked: mouse and keyboard work normally afterwards. **[manual only]**
34. Pick Hands-free, then right-click again and look. Do the same for Live transcript and Refinement. Pick +6 dB under Microphone boost.
    Expect: each check mark flips and the Settings window (if open) shows the same switch; the boost reads +6 dB. Move or resize opens move mode; History and Settings open their windows. **[manual only]**
35. In move mode (Live transcript off, Style Card) drag the right edge of the card, then click Done.
    Expect: the card width changes between about 160 and 480 px and keeps it after Done. **[manual only]**
36. Move the Opacity slider from 100 % down to 20 %. Look at the idle card, then hold `Ctrl+Alt+D`.
    Expect: the idle card is about half as strong as the slider (100 % shows about 55 %) and never fainter than 20 %; while recording it stays at 60 % or more; with the pointer on the card or the menu open it is at full opacity. **[manual only]**
37. Settings, Microphone: read the two mode names.
    Expect: "Never miss a word" (says how many seconds are kept in memory and that nothing is saved or sent before the key press) and "Start on key press"; Hands-free texts use the new names. **[manual only]**

## 8. Updates and runtime versions (new in 0.5.0)

Settings, Engine, Updates fold.

38. Read the four rows, then click "Check now".
    Expect: speech model, speech engine (with whisper.cpp version), refinement model, refinement runtime (with llama.cpp build); "Checking..." first, then per component "Up to date" or "Newer version available: <tag> (<date>)" or why it could not check, with the time of the check. Nothing is downloaded. **[manual only]**
39. In the refinement runtime version list click Install on a newer llama.cpp release (about 40 MB).
    Expect: it downloads, the self-test runs, the row reads Installed; the version in use does not change. If no newer release is listed, skip steps 39 to 42. **[manual only]**
40. Click Use on the new version, then dictate with Refinement on.
    Expect: the row reads In use; the dictation is refined or "Unchanged" and the refinement runtime line shows the new build. **[manual only]**
41. Click Use on the previous version (go back) and dictate once.
    Expect: it works with the old build. **[manual only]**
42. Click Delete on the version you do not need, then Delete again to confirm.
    Expect: the first click turns to Confirm; the second removes it; the version in use has no Delete. **[manual only]**

## 9. Time limit (new in 0.5.0)

43. Settings, Engine, Advanced: set Longest recording to 10 s. In Notepad press `Ctrl+Alt+Shift+D`, speak for about 15 s without pressing again.
    Expect: at 10 s you hear the system exclamation sound once; the overlay, header and tray show "Time limit reached, take pasted" (neutral, not a red error) and the text is pasted. Set the limit back to 300 s. **[manual only]**

When done, tell the orchestrator which numbers failed and what you saw.
