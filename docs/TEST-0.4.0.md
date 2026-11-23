# Acceptance test 0.4.0

About 15 minutes, on the home PC, with the real exe (`npm run app`, or the exe you normally run). One action per step. Note the step number of anything that differs from "Expect".

Marked **[manual only]**: no agent could test this step. Agents had no interactive desktop; R5 and R6 were checked only in a browser mock or with simulated input.

Needs: a microphone, Notepad, a second monitor for part 2. Refinement and Live transcript on for parts 2 and 5.

## 1. Dictation basics

1. Open Notepad and click into it. Hold `Ctrl+Alt+D`, say "This is a short test.", release. **[manual only]**
   Expect: the text appears in Notepad within a moment.
2. Copy some text (for example the word "keep") before the next step. Do step 1 again.
   Expect: after the paste, Ctrl+V in Notepad pastes "keep" again (clipboard restored). **[manual only]**
3. Press `Ctrl+Alt+Shift+D`, speak a sentence, press `Ctrl+Alt+Shift+D` again.
   Expect: the sentence is pasted after the second press. **[manual only]**
4. Hold `Ctrl+Alt+D`, speak, press Esc, release.
   Expect: overlay shows "Cancelled", nothing is pasted. **[manual only]**
5. Press Esc in Notepad with no dictation running.
   Expect: Esc works as usual (nothing special happens). **[manual only]**

## 2. Overlay

Settings, Overlay.

6. Set Style to Dot. Hold `Ctrl+Alt+D`.
   Expect: a meter dot that follows your voice. Then Bar: a bar meter. Then Card: a pill with a label. **[manual only]**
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

## 3. Settings

15. Settings, Hands-free (Microphone section): switch it off.
    Expect: the fold still shows its options (Sensitivity), greyed out and disabled. Switch on: they are active. **[manual only]**
16. Same for Live transcript (Overlay section): off shows Text width, Text size and Text colour greyed; on makes them active. **[manual only]**
17. Appearance, Theme: choose Light, Dark, then Same as Windows.
    Expect: the settings window and the overlay follow at once. **[manual only]**
18. Microphone, Boost: move the slider to +12 dB and speak.
    Expect: the level bar next to the slider rises with it. Set it back to 0. **[manual only]**

## 4. Engine

19. Open Engine and click the speech model dropdown.
    Expect: the list sits right under the dropdown, right edges aligned, and does not jump when you scroll; Esc or a click outside closes it. Resize the window: the list follows. **[manual only]**
20. Read the rows.
    Expect: a table with columns Model, Size, State and actions. A model not on the PC shows "Not downloaded" with Download; an installed one shows "Installed" with Use and Delete; the one in use shows "In use" with no Use and no Delete. **[manual only]**
21. Click Delete on an installed model that is not in use.
    Expect: the button turns to Confirm; Confirm deletes it only after a second click; closing the list cancels. Only do the second click on a model you can download again. **[manual only]**
22. If a model is served by your own file: look at its row.
    Expect: State reads "On this PC" and the action is "Open folder", which opens Explorer on its folder. No Delete button; the app never deletes your own file. **[manual only]**

## 5. Refinement

23. Settings, Refinement on. Open the preset list.
    Expect: Minimal and Copy words built in; "New preset" makes an own one. **[manual only]**
24. Dictate a sentence with a preset active, then look at the flow line in the header.
    Expect: a refinement that ran and changed nothing reads "Unchanged"; "Raw" appears only when refinement did not run, was rejected, failed or timed out, with the reason in the tooltip. **[manual only]**
25. With Minimal active, say a German sentence with an English word, for example "Ich muss das noch refinen und dann forwarden."
    Expect: the English words stay as spoken (not "refinieren", not "fordere"). **[manual only]**

## 6. Footer and History

26. Look at the footer of the settings window.
    Expect: three readings, Video memory, This app's video, App memory, with numbers, and a "Free memory" button. **[manual only]**
27. Dictate once, then look at the footer.
    Expect: the numbers update after the dictation. **[manual only]**
28. Click "Free memory" (no dictation running).
    Expect: the button reads "Freed" for 2 seconds; video memory drops; the next dictation works and starts the engine again. **[manual only]**
29. Click "History" in the navigation (amber outlined button with an arrow).
    Expect: the History window opens with your last dictation, grouped by day. **[manual only]**

When done, tell the orchestrator which numbers failed and what you saw.
