# Acceptance test 0.4.0

About 15 minutes, with the real exe (`npm run app`, or the exe you normally run; on a PC without the engine and model files see "Office note" in `STATUS.md` first). One action per step. Note the step number of anything that differs from "Expect".

Marked **[manual only]**: no agent could test this step. Agents had no interactive desktop; the overlay, the model table and the settings were checked only in a browser mock, with simulated input or in isolated instances. Dictation itself (engine, refinement, the guard on a real model) was proven headless with the self-test on 2026-11-24 (`docs/TECH-CHECK.md`, "0.4.0 close").

Needs: a microphone, Notepad, a second monitor for part 2 (skip steps 11 and 14 without one). Refinement and Live transcript on for parts 2 and 5.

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

When done, tell the orchestrator which numbers failed and what you saw.
