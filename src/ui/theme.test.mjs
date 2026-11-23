// Run: node --test src/ui   (Node 24 strips the types of theme.ts itself)
import test from "node:test";
import assert from "node:assert/strict";
import { accentInk, contrast, onAccent } from "./theme.ts";

// Backgrounds of the two themes (src/core/base.css: --bg, --surface).
const DARK = ["#14161d", "#1b1e27"];
const LIGHT = ["#f4f5f7", "#ffffff"];

test("contrast follows WCAG", () => {
  assert.equal(contrast("#000000", "#ffffff").toFixed(1), "21.0");
  assert.equal(contrast("#17bedb", "#ffffff").toFixed(2), "2.23", "the review measured the default accent on white at 2.23:1");
});

test("the accent as text reaches 4.5:1 on both backgrounds of each theme", () => {
  for (const accent of ["#17bedb", "#ffcc00", "#3355ff", "#ff5a4e", "#7a7a7a", "#ffffff", "#000000"]) {
    for (const bgs of [DARK, LIGHT]) {
      const ink = accentInk(accent, bgs);
      for (const bg of bgs) assert.ok(contrast(ink, bg) >= 4.5, `${accent} -> ${ink} on ${bg}: ${contrast(ink, bg).toFixed(2)}`);
    }
  }
  assert.equal(accentInk("#17bedb", DARK), "#17bedb", "already readable: unchanged");
});

test("text on the accent: dark on light accents, white on dark ones", () => {
  assert.equal(onAccent("#17bedb"), "#0b0d12");
  assert.equal(onAccent("#1a3a8a"), "#ffffff");
});
