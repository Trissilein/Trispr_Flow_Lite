// Run: node --test src/ui   (Node 24 strips the types of diff.ts itself)
import { test } from "node:test";
import assert from "node:assert/strict";
import { DIFF_CHIPS, DIFF_WORDS, wordDiff } from "./diff.ts";

const chips = (a, b, cs = false) => wordDiff(a, b, cs).chips.map((c) => (c.kind === "added" ? "+" : "-") + c.word);

test("filler words that went are removed chips", () => {
  assert.deepEqual(chips("ähm ich wollte äh nur sagen", "Ich wollte nur sagen."), ["-ähm", "-äh"]);
});

test("added words are added chips, in text order", () => {
  assert.deepEqual(chips("das ist gut", "Das ist wirklich sehr gut."), ["+wirklich", "+sehr"]);
});

test("case and punctuation alone are no change", () => {
  assert.deepEqual(chips("hallo welt wie geht es dir", "Hallo Welt, wie geht es dir?"), []);
  assert.deepEqual(chips("so, dann", "so dann"), []);
});

test("umlauts and ß compare as letters, not as punctuation", () => {
  assert.deepEqual(chips("über die Straße", "Über die Straße"), []);
  assert.deepEqual(chips("über die Straße", "über die Strasse"), ["-Straße", "+Strasse"]);
  assert.deepEqual(chips("Größe", "Gröbe"), ["-Größe", "+Gröbe"]);
});

test("chips show the word without the punctuation around it, with its own case", () => {
  assert.deepEqual(chips("Nein, doch", "doch"), ["-Nein"]);
  assert.deepEqual(chips("«Hallo»", "«Hallo» wie"), ["+wie"]);
});

test("a token of only punctuation still counts as a word", () => {
  assert.deepEqual(chips("a - b", "a b"), ["--"]); // the chip kind and the word "-"
});

test("empty and equal texts", () => {
  assert.deepEqual(wordDiff("", "").chips, []);
  assert.deepEqual(chips("", "neu"), ["+neu"]);
  assert.deepEqual(chips("alt", "  "), ["-alt"]);
  assert.deepEqual(chips("gleich", "gleich"), []);
});

test("a moved word is removed and added", () => {
  assert.deepEqual(chips("a b c", "b c a"), ["-a", "+a"]);
});

test("a long text is cut: only its beginning is compared and the chips are capped", () => {
  const long = Array.from({ length: DIFF_WORDS + 50 }, (_, i) => `w${i}`).join(" ");
  const d = wordDiff(long, "");
  assert.equal(d.capped, true);
  assert.equal(d.chips.length, DIFF_CHIPS);
  assert.equal(d.more, DIFF_WORDS - DIFF_CHIPS);
  // beyond the limit nothing is looked at, so a change there is not reported
  assert.deepEqual(wordDiff(`${long} x`, `${long} y`).chips, []);
  assert.equal(wordDiff("kurz", "text").capped, false);
});

test("a long text compares in reasonable time", () => {
  const a = Array.from({ length: DIFF_WORDS }, (_, i) => `a${i % 7}`).join(" ");
  const b = Array.from({ length: DIFF_WORDS }, (_, i) => `a${i % 5}`).join(" ");
  const t = performance.now();
  wordDiff(a, b);
  assert.ok(performance.now() - t < 200);
});

test("a swapped verb shows as one removed and one added word", () => {
  assert.deepEqual(chips("Also ähm ich wollte kurz sagen", "Ich möchte kurz sagen"), ["-Also", "-ähm", "-wollte", "+möchte"]);
});

test("case-sensitive: a changed form of address shows (rejected suggestions)", () => {
  assert.deepEqual(chips("Können sie das schicken", "Können Sie das schicken", true), ["-sie", "+Sie"]);
  assert.deepEqual(chips("Können sie das schicken", "Können Sie das schicken"), [], "case-blind by default");
  assert.deepEqual(chips("Hallo, Welt.", "Hallo Welt", true), [], "punctuation still does not count");
});
