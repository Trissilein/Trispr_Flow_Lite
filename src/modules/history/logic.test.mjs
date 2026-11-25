// Run: node --test src/modules/history   (Node 24 strips the types of logic.ts itself)
import { test } from "node:test";
import assert from "node:assert/strict";
import { dayLabel, differs, monthLabel, seconds, sizeLabel, splitMatches, stageLine, statusFull, whisperLine } from "./logic.ts";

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
  assert.equal(seconds(3250), "3.3 s");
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

test("day groups: today, yesterday, then the date (with the year only when it differs)", () => {
  const now = new Date(2026, 10, 23, 9, 30).getTime();
  assert.equal(dayLabel(new Date(2026, 10, 23, 0, 5).getTime(), now), "Today");
  assert.equal(dayLabel(new Date(2026, 10, 22, 23, 59).getTime(), now), "Yesterday");
  assert.equal(dayLabel(new Date(2026, 10, 20, 12).getTime(), now), "Fri 20 Nov");
  assert.equal(dayLabel(new Date(2025, 11, 31, 12).getTime(), now), "Wed 31 Dec 2025");
});

test("month labels and sizes", () => {
  assert.equal(monthLabel("2026-11"), "Nov 2026");
  assert.equal(monthLabel("2026-01"), "Jan 2026");
  assert.equal(monthLabel("2026-09"), "Sep 2026");
  assert.equal(sizeLabel(0), "1 KB");
  assert.equal(sizeLabel(41 * 1024 + 100), "41 KB");
  assert.equal(sizeLabel(1.3 * 1048576), "1.3 MB");
});
