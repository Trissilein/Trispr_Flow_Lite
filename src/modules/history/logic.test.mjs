// Run: node --test src/modules/history   (Node 24 strips the types of logic.ts itself)
import { test } from "node:test";
import assert from "node:assert/strict";
import { DIFF_CHIPS, DIFF_WORDS, differs, seconds, splitMatches, stageLine, statusFull, whisperLine, wordDiff } from "./logic.ts";

const chips = (a, b) => wordDiff(a, b).chips.map((c) => (c.kind === "added" ? "+" : "-") + c.word);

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

test("differs ignores spacing only", () => {
  assert.equal(differs("a  b\n", "a b"), false);
  assert.equal(differs("a b", "a c"), true);
});

test("search matches in any case, with regex characters and umlauts as plain text", () => {
  assert.deepEqual(splitMatches("Hallo Welt, hallo", "HALLO"), [
    { text: "Hallo", hit: true },
    { text: " Welt, ", hit: false },
    { text: "hallo", hit: true },
  ]);
  assert.deepEqual(splitMatches("ein (Test) a.b", "(test)"), [
    { text: "ein ", hit: false },
    { text: "(Test)", hit: true },
    { text: " a.b", hit: false },
  ]);
  assert.deepEqual(splitMatches("a.b axb", "a.b").filter((p) => p.hit).length, 1);
  assert.deepEqual(splitMatches("Über Äpfel", "äpfel")[1], { text: "Äpfel", hit: true });
  assert.deepEqual(splitMatches("nichts", "x"), [{ text: "nichts", hit: false }]);
  assert.deepEqual(splitMatches("alles", "  "), [{ text: "alles", hit: false }]);
  assert.deepEqual(splitMatches("<b>x</b>", "<b>"), [{ text: "<b>", hit: true }, { text: "x</b>", hit: false }]);
});

test("stage and whisper lines", () => {
  assert.equal(stageLine({ module: "refinement", outcome: "changed", ms: 412.4, model: "q.gguf" }), "Refinement · changed · 412 ms · q.gguf");
  assert.equal(stageLine({ module: "refinement", outcome: "rejected", reason: "too_long", ms: 90 }), "Refinement · rejected: too long · 90 ms");
  assert.equal(stageLine({ module: "vocab", outcome: "unchanged", ms: 0 }), "Vocabulary · no change · 0 ms");
  assert.equal(stageLine({ module: "x", outcome: "timeout", ms: 2500 }), "X · timed out · 2500 ms");
  assert.equal(whisperLine({ transcribe_ms: 310, whisper_model: "m.bin", language: "de" }), "Whisper · 310 ms · m.bin · de");
  assert.equal(whisperLine({ transcribe_ms: null, whisper_model: null, language: "de" }), null);
  assert.equal(seconds(3250), "3.3 s");
  // preset next to the model, an engine restart in the Whisper line, the chip's long form
  assert.equal(
    stageLine({ module: "refinement", outcome: "rejected", reason: "translation", ms: 5, detail: "Summary (rewrite)", model: "q.gguf" }),
    "Refinement · rejected: translation · 5 ms · Summary (rewrite) · q.gguf",
  );
  assert.equal(whisperLine({ transcribe_ms: 310, whisper_model: "m.bin", language: "de", engine_restarts: 1 }), "Whisper · 310 ms · m.bin · de · engine restarted once");
  assert.equal(whisperLine({ transcribe_ms: 310, whisper_model: null, language: null, engine_restarts: 3 }), "Whisper · 310 ms · engine restarted 3 times");
  assert.equal(whisperLine({ transcribe_ms: null, whisper_model: null, language: null, engine_restarts: 1 }), "Whisper · engine restarted once");
  assert.equal(statusFull({ label: "Refine rejected", why: "translation suspected" }), "Refine rejected: translation suspected");
  assert.equal(statusFull({ label: "Raw only", why: null }), "Raw only");
});
