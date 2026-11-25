# UI review (Trispr Flow Lite 0.3, 2026-11-23)

Working basis for the agents who implement the UI changes. Read `.agents/REWORK-BRIEF.md` and `.agents/BUILD-BRIEF.md` first; their rules still apply. Where this file sets a design rule, it wins over the "UI rules" of the build brief.

How it was checked: the real app (release build of `build/mvp-1`, 2026-11-23) on DISPLAY2, driven over CDP. Test data: 12 history entries of every status, 12 presets (7 built-in, 5 imported), all modules on except hands-free. Hotkeys were set to `Ctrl+Alt+Shift+F9/F10`, so screenshots show those keys. Measurements are DOM values (computed styles, bounding boxes, WCAG ratios), not estimates.

Screenshots and measuring scripts: `D:\tmp\temp\claude\bd5d528bb0a312af\a55cfd46-764d-49de-bdf9-f24bc6c5346c\scratchpad\ui-review\shots\` (scripts one folder up: `audit.js`, `anim.js`, `s880-audit.json`, `h-audit.json`). The scratchpad is temporary: it may be gone after a reboot or cleanup. Take a new screenshot before you rely on one.

## Verdict

- What carries: the base is calm and clean. One accent, no gradients, no glow, no emoji. Body text contrast is good (muted 5.75 to 6.98:1). Focus rings are visible everywhere (2 px accent). The navigation is proper ARIA tabs.
- What looks machine-built: the amounts, not the look. 11 navigation entries, three of them hold one control. 77 hints (median 74 characters, 24 over 90, longest 283) instead of one line. A header with a 7-box customize menu. Info cards without a control.
- What is inconsistent: equal parts are not equal. 5 button heights (26, 28, 30, 34, 36) from 8 button classes, 7 chip variants, 2 disclosure styles, 6 font sizes. The CSS is bigger than it needs to be.
- Overlay: the owner's criticism of dot and bar is right and measurable. Levels arrive at 20 Hz (the old app sent 30 Hz). The fall to 90 % takes about 320 ms. Opacity is fixed at 0.5 (the old app used 0.97 while active). On a light background the meter almost disappears (1.41:1).
- Two controls mislead: the preset list hides the active preset in an inner scroll area, and a disabled select looks exactly like an active one. This confirms the owner's "looks like a dropdown, does not react".

## Findings

Severity: blocker, clear, minor. Each finding: where, what, evidence, change, file. Screenshot names refer to the folder above.

### Blocker

1. **Refinement, preset list: the active preset is not visible.** The inner list is 210 px tall with 362 px of content; it shows 7 of 12 presets. The active imported preset "Wording (edited…)" sat below the fold, no visible radio was checked, and the list scrolls inside a scrolling page. Evidence: `s880-04-refinement.png`, `s880-04b-refinement-imported.png`. Change: show the active preset as one line with a `select` (groups Clean, Rewrite, Imported) and drop the inner scroll list. File: `src/modules/refinement/settings.ts`, `refinement.css` (`.rf-list`).
2. **Refinement, built-in preset edit: a disabled select looks active.** The "Kind of preset" select is `disabled`, but it has full colour and the chevron. The read-only name field looks editable. Evidence: `s880-04c-refinement-builtin-edit.png`, DOM `disabled=""`. Change: for built-in presets show name and kind as text or a tag and the prompt as read-only text; show fields only for own copies. File: `src/modules/refinement/settings.ts`.
3. **Overlay dot and bar: opacity fixed at 0.5** (`.stage { opacity: 0.5 }`). The accent dot measures 1.41:1 on a light background, 1.53:1 on white, 2.81:1 on dark. The old app used 0.97 active and 0.1 inactive (`D:\GIT\Trispr_Flow\src-tauri\src\state.rs:402`). Evidence: `sheet-ov-dot.png`, `sheet-ov-bar.png`. Change: about 0.9 while active, fixed; the owner's transparency setting becomes one slider for the idle state only (0.1 to 0.6). File: `src/modules/overlay/overlay.css`, overlay config.
4. **Overlay dot and bar: move mode unreadable on light backgrounds.** The "Done" text (#e8ebf1 on a transparent window) measures 1.01:1. The grey note ("Drag to move", "Too short") measures 2.19:1. Evidence: `sheet-ov-dot.png` (right column), `sheet-ov-bar.png`. Change: `.hal .done` and `.note` get `background: var(--surface)` and a radius, a small capsule for text only. File: `overlay.css`.
5. **Overlay animation feels slow (the owner confirmed).** Measured with injected levels, two runs per style: rise to 90 % in 105 to 109 ms, fall to 90 % in 315 to 325 ms. Only 9 to 11 visible size changes per second, because level events come at 20 Hz (old app: every 33 ms). A 40 ms `linear` transition animates `width` and `height`, which are layout properties. Evidence: `anim.js`. Change: level rate 30 to 50 Hz while recording; `RISE_MS` 69 to about 30, `FALL_MS` 147 to about 60; `transform: scale()` instead of `width`/`height`; transition 33 ms ease-out. File: `src/modules/overlay/meter.ts`, `overlay.css` (`.core`), level rate in core.

### Clear

6. **Header, row one.** The level track shows while idle (80 x 8 px, track 1.21:1 to the background) and says nothing then. "Customize" opens 7 checkboxes; the owner wants as few options as possible. Labels do not match: chip "Transcription", menu "Transcription time"; chip "VRAM", menu "Video memory". The figures are averages; the label does not say so. Evidence: `hdr-customize.png`, `sheet-header.png`. Change: see "Header decision". File: `src/ui/header.ts`, `metrics.ts`, `header.css`.
7. **Header height and memory figures.** The strip is 89 px tall: 14 % of 640, 18.5 % of 480. At 720 px the title goes first, then RAM, without notice (tooltip only). VRAM and RAM stay "–" in a window that is not in front. Evidence: `hdr-720-mem.png`, `h-1060-first.png`. Change: one row, 40 px (see "Header decision"). File: `header.ts`.
8. **Flow line.** Before the first dictation it shows 6 grey steps at 2.98:1 and arrows at 1.65:1: pure noise. "not run" is italic. "Rules edited" and "Vocabulary unchanged" are jargon. The reason for "Raw" (rejected, failed) is in the tooltip only. Evidence: `sheet-header.png`. Change: hide it before the first dictation; no italic; a short reason next to "Raw" ("Raw · guard"); notes only where a step differs. File: `src/ui/flow.ts`, `header.css`.
9. **Settings navigation.** 11 entries. Hands-free, Live transcript and Appearance hold one control each. History is not in the navigation; it is a group under "Dictation". At 720 x 480 the navigation needs its own scroll bar (11 x 38 px = 418 px against 391 px). Evidence: `s880-06-vad.png`, `s880-09-appearance.png`, `s720-02-microphone.png`. Change: hands-free under Microphone; the live transcript switch under Overlay; Appearance becomes theme and accent; History as the last entry "History ↗", which calls `openModuleWindow('history')`. That gives 8 entries. File: `src/modules/*/settings.ts` (`section`, `order`), `src/settings/shell.ts`.
10. **Live transcript.** "Where you see it" and "What it costs" are 2 cards with 82 words and no control. The owner's judgement holds. Evidence: `s880-07-live_transcript.png`. Change: one line in the switch hint, the rest as a `title` tooltip on a "?". File: `src/modules/live_transcript/settings.ts`.
11. **Hints everywhere.** The rule "one-line explanation" is broken: median 74 characters, 24 hints over 90, Overlay "Move" takes 4 lines, "Learn from my corrections" 5 or more. Evidence: DOM measurement, `s880-03-overlay.png`, `s880-05-vocab.png`. Change: hints of 70 characters at most; mechanism explanations go or move into tooltips. File: every `settings.ts`.
12. **Section length.** "No endless scroll" is broken: Engine has 1287 px of content in a 551 px view (2.3 screens), Refinement 701 to 1002 px, Vocabulary 780 px. Evidence: `s880-08-engine*.png`. Change: Updates as its own section or collapsed; paths only under one "Advanced"; the fact table stays. File: `src/settings/engine.ts`, `src/modules/updater/settings.ts`.
13. **Buttons.** 5 heights (26, 28, 30, 34, 36). Four classes copy the secondary button: `.ovl-btn`, `.up-btn`, `.vad-btn`, `.vc-btn`; also `.hdr-menu`, `.path-ok`, `.done`. Evidence: audit `HEIGHTS`. Change: only `.btn`, `.btn.sub` (36) and `.btn.sm` (28). File: `overlay/settings.css`, `updater.css`, `vad.css`, `vocab.css`, `header.css` (about 40 CSS lines less).
14. **Chips and tags.** 7 variants: `.chip` (no border), `.res` (r10, 13 px), `.h-chip` (r10, 12 px), `.rf-tag` (r4, 12 px), `.rf-chip` (r10, 13 px, filled), `.h-diff span` (r4, mono), vocabulary `li` (r16). Change: one `.tag` (12 px, r4, padding 0 6px, line 20 px, `data-tone` ok or alert) for status, kind and diff; the vocabulary pills may stay. File: `history.css`, `refinement.css`, `header.css`.
15. **Colour meaning.** The "Rewrite" tag is in the accent colour, so it draws the eye to the riskier kind. In History, 4 of 10 visible rows are red ("Refine rejected", "Timeout", "Refine failed", "Not pasted"); in 3 of them the raw text was pasted correctly. Evidence: `h-1060-first.png`, `s880-04b-refinement-imported.png`. Change: red only when nothing was pasted; rejected, timeout and refine failed are neutral and read "Raw pasted"; the rewrite tag is neutral, clean has no tag. File: `src-tauri/src/modules/history/store.rs` (`Status` tone), `refinement.css`.
16. **Control contrast.** Field and select borders (#2a2e3a) measure 1.33:1 on bg and 1.23:1 on surface; WCAG 1.4.11 asks 3:1. The track of a switched-off switch measures 1.12:1. Change: a token `--line-strong` (about #5a6175, about 3:1) for control borders only. File: `base.css`, `settings.css` (`.select`, `.text`, `.switch`).
17. **History list.** Row heights of 59 and 38 px are mixed (cancelled and too short have no text). No day groups, only times. The detail date shows seconds ("11:12:00"). A long status chip pushes the actions into a second line. Evidence: `h-1060-rejected.png`. Change: one row height with "(no text)"; headings "Today" and "Yesterday"; time without seconds; actions in their own line on the right. File: `src/modules/history/window.ts`, `history.css`.
18. **History, rejected entry.** The diff says "No words added or removed; only punctuation and capitals differ", yet the rejection is exactly a capital (sie to Sie). "Suggestion against the original" and "Changed words" repeat the same sentence. Evidence: `h-1060-rejected.png`. Change: a case-sensitive diff for the suggestion, and one diff block only. File: `src/modules/history/logic.ts`, `refinement/diff.ts`.
19. **History, destructive actions.** "Clear all" sits next to Export at the top with the same weight. "Delete" looks like "Copy". Whether a confirmation follows was not checked (not clicked). Change: "Clear all" at the end of the list or inside the export panel, as text in the danger colour; Delete as a text button, set apart. File: `window.ts`, `history.css`.
20. **History export.** Two "Export" buttons show at once (the toggle at the top, the primary button in the panel). Evidence: `h-1060-export.png`. Change: toggle "Export…", primary "Save file". File: `window.ts`.
21. **History, narrow window (720 x 600).** The detail renders below the whole list (`.h-body` block, order list then detail). A click on a row shows nothing visible. Evidence: `h-720-list.png`. Change: below 760 px swap list and detail, with "Back". File: `history.css`, `window.ts`.
22. **Overlay, moving it.** No grid and no snapping (the owner's wish). Change: in move mode snap the anchor x to 50 % within ±2 % and show a centre line; no new option. File: `src-tauri/src/modules/overlay/mod.rs` (anchor on save).

### Minor

23. **Overlay card.** "Recording" repeats what the dot and the meter say. The meter is only 48 x 4 px. The move-mode card is 72 px tall with an empty third line. Dot and text grow to the right from a fixed left edge; the centre shifts by up to 130 px between states (maybe deliberate). Evidence: `sheet-ov-card.png`. File: `overlay.css`, `view.rs`.
24. **First-run card.** At 880 x 640 it already scrolls (603 against 551 px); at 720 x 480 "Done" is below the fold. The device name in the select is cut ("SteelSeries Sonar - M…"). The microphone check bar stays empty while the window is not in front. Evidence: `01-firstrun-880.png`, `02-firstrun-720.png`. Change: refinement hint on one line, footer with "Done" sticky. File: `src/settings/firstrun.ts`.
25. **Microphone.** Pre-roll and grace time sliders are expert options. "50 / ms" breaks across lines. In the disabled row the hint measures 2.63:1. Evidence: `s880-02-microphone.png`. Change: both sliders under "Advanced"; a non-breaking space between number and unit. File: `src/settings/mic.ts`.
26. **Disclosures.** Two styles: "›" in Refinement, the native "▶" for Engine "Advanced"; `summary` is 28 or 32 px tall. Change: one style. File: `refinement.css`, `settings.css`.
27. **Card width.** Cards jump by 15 px when switching sections (624 against 639 px, with or without a scroll bar). Change: `scrollbar-gutter: stable` on `.pane`. File: `settings.css`.
28. **Type.** 6 sizes (12, 13, 14, 15, 16, 18), plus 11 in the overlay. `h3` at 15 px is used twice. About values are bold mono ("None"). Change: scale 12, 14, 16, 20; drop 13 and 15. File: `settings.css`, `header.css`.
29. **Spacing.** Most values sit on the 4 px grid. Off-grid: 3 px (90 uses, `.step` padding, `.rf-list .mode`), 6 px (194), 10 px (32), 2 px (81). Change: 3 to 4, 6 to 4 or 8, 10 to 8 or 12. File: `header.css`, `refinement.css`, `history.css`.
30. **Theme (the owner wants light, dark, system).** Dark only. Tokens are scattered: `--raised`, `--hover`, `--on-accent` in `settings.css`; a hard #6b7285 in `.mode:has(:checked)`; a fallback `var(--raised, #232734)` in `header.css`. The on-accent calculation exists twice (`settings/store.ts:41`, `history/window.ts:70`). Accent as text on white measures 2.23:1. Change: see "Design system". File: `src/core/base.css`.

## Design system (binding)

These rules make the CSS smaller. A change that adds a new value outside them needs a reason in the report.

- Spacing: 4, 8, 12, 16, 24, 32 (tokens `--s1` to `--s6`). No other values; 2 px only inside controls.
- Type: 12 (meta, tags), 14 (text; labels at 500), 16 (card titles, app name), 20 (section titles). Weights 400 and 500 only. Numbers use `tabular-nums`. No italic.
- Colour tokens, all in `src/core/base.css`, nowhere else: `--bg`, `--surface`, `--raised`, `--line` (dividers), `--line-strong` (control borders, at least 3:1), `--text`, `--muted`, `--accent`, `--accent-ink` (accent as text, at least 4.5:1 in each theme), `--on-accent`, `--danger`. No hex values outside `base.css`.
- Themes: `:root[data-theme=light]` plus `@media (prefers-color-scheme: light) { :root:not([data-theme=dark]) }`, about 10 lines each. One setting `theme`: `system`, `light`, `dark`. One shared helper computes `--on-accent`.
- Buttons: `.btn` (primary, once per view), `.btn.sub` (secondary), `.btn.sm` (28 px), `.btn.danger` (danger text colour). Modules get no button classes of their own. This removes `.ovl-btn`, `.up-btn`, `.vad-btn`, `.vc-btn`, the `.path-ok` base and `.hdr-menu` (about 40 lines).
- Tags: one `.tag` (12 px, radius 4, height 20) with `data-tone="ok|alert"`. It replaces `.h-chip`, `.rf-tag`, `.rf-chip`, `.res`, `.h-diff span` (about 12 lines).
- Cards: `.card`, radius 12, row padding 12/16. No second card pattern: `.h-list`, `.h-detail`, `.h-export` use `.card`.
- Radii: controls 8, cards 12, tags 4; switch and vocabulary pills fully round.
- Colour use: red only when nothing was pasted. The accent only marks the selection, the primary action and "refined".
- Text: a hint is one line at most; anything longer goes into a tooltip. One disclosure style.
- Budget: the header customize popover, its prefs and `dropToFit` go (about 60 to 90 lines in `header.ts`/`metrics.ts`); the live transcript info cards go; the double on-accent function becomes one. Prove line counts with `npm run budget`, do not estimate.

## Header decision (the owner, 2026-11-23): variant A

One row, 40 px, the same in every window.

- Left: dot and state word. The level meter appears next to the word only while listening; there is no empty track at idle.
- Middle: the flow line of the last dictation, compact. Step names; a note only where a step differs; a result tag with a short reason. Before the first dictation: "No dictation yet" in muted text.
- Right: one muted text "Avg 342 ms · 904 ms" with a tooltip that names both figures.
- Removed: "Customize" and its 7 checkboxes, the app name (the window title has it), VRAM and RAM in the header. Memory figures move to the Engine section with a "Refresh" button.
- Gains: 49 px of height, no polling in the strip, less TypeScript.

Considered and not chosen: B (keep two rows, only drop Customize) keeps 89 px and repeats the history; C (strip only in History, the flow line per selected entry) is the cleanest idea but goes against the owner's decision to show the strip in every window.

## Not checked

- No real dictation. Levels, states and `dictation_done` were injected or emitted on `tfl:event`. Real microphone levels, the real latency chain and the live transcript rhythm were not seen.
- The overlay was shot as its own page (transparent) and laid on synthetic dark and light backgrounds, not on the real desktop. The "Too short" flash (1.5 s) was caught for bar only, because of the measuring delay.
- Not triggered: "Clear all" confirmation, export, copy, "Try with sample text" (would start llama-server), updater "Check now", the learning window, hands-free switched on, the tray menu, a screen reader, DPI other than 100 %.
- There is no light theme yet; only the tokens were analysed.
- The settings window moved by itself from 3540,40 to 3482,96 during the run, probably on `update_settings` or when History opened. It stayed on DISPLAY2. Cause not found.
- Contrast and target-size audits ran at 880 x 640 (the CDP emulation ends with each session). Findings at 720 px come from screenshots.
