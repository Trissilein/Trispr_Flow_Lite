# Icon brief: Trispr Flow Lite

## Product

Trispr Flow Lite is a small Windows tray app for local dictation: hold a key, speak, release, and the text appears in the active window. It is the lean rewrite of Trispr Flow. The icon must say "voice to text, light and fast".

## Family

The predecessor icon is a dark rounded square (`#1A1D27`, corner radius about 19 % of the edge) with a block "TF" monogram, T in cyan `#17BEDB` and F in gold `#FFC107`. The new icon should read as the same family (dark chip, cyan and gold) but be clearly distinguishable from the old one at tray size.

## Deliverables

Produce three clearly different concepts, A, B and C:

- A: evolution of the TF monogram, lighter and simpler.
- B: a symbol without letters built from a voice or waveform idea that turns into a text line or cursor.
- C: free concept of your choice that fits the product.

For each concept, in `design/icons/<A|B|C>/`:

1. `icon-1024.png`: 1024 x 1024 master, transparent outside the rounded square.
2. `icon.svg`: clean vector version built from simple shapes, no embedded raster, no font dependency.
3. `tray-idle.png`, `tray-recording.png`, `tray-refining.png`: 64 x 64, transparent background, the same mark reduced to what stays legible at 16 x 16. Idle is neutral, recording uses a red accent `#FF3D2E`, refining uses light blue `#6EC8FF`.
4. `preview-16.png`, `preview-32.png`, `preview-48.png`: the app icon downscaled, to judge legibility.

Plus one `design/icons/contact-sheet.png` that shows all three concepts side by side at 256, 48, 32 and 16 pixels on a dark and on a light background, with the letters A, B, C as labels.

Plus `design/icons/NOTES.md`: three lines per concept (idea, strength, weakness) and how each file was produced.

## Constraints

- Flat shapes, at most three colours plus the dark chip. No gradients, no glow, no 3D, no text other than the optional monogram.
- Must stay recognisable at 16 x 16.
- Original work only. Do not imitate the icon of any existing product.
- Write only inside `design/icons/`. Do not commit.

## Done when

All files listed above exist, every PNG has the stated pixel size, and every SVG renders without errors.
