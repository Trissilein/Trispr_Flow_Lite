// Run: node --test src/modules/refinement   (Node 24 strips the types itself)
import { test } from "node:test";
import assert from "node:assert/strict";
import { changedWords } from "./diff.ts";

const show = (a, b) => changedWords(a, b).chips.map((c) => (c.kind === "added" ? "+" : "-") + c.word);

test("a swapped verb shows as one removed and one added word", () => {
  assert.deepEqual(show("Also ähm ich wollte kurz sagen", "Ich möchte kurz sagen"), ["-Also", "-ähm", "-wollte", "+möchte"]);
});

test("case and punctuation alone are no change", () => {
  assert.deepEqual(show("hallo welt wie geht es", "Hallo, Welt. Wie geht es?"), []);
});

test("fillers that went are removed chips, in text order", () => {
  assert.deepEqual(show("ähm ich bin äh da", "Ich bin da."), ["-ähm", "-äh"]);
});

test("empty sides do not break it", () => {
  assert.deepEqual(show("", ""), []);
  assert.deepEqual(show("", "neu hier"), ["+neu", "+hier"]);
  assert.deepEqual(show("weg da", ""), ["-weg", "-da"]);
});

test("a long change is cut and counted", () => {
  const r = changedWords(Array.from({ length: 100 }, (_, n) => `a${n}`).join(" "), "");
  assert.equal(r.chips.length, 30);
  assert.equal(r.more, 70);
});

test("only the first words of a very long text are compared", () => {
  const long = Array.from({ length: 1000 }, (_, n) => `w${n}`).join(" ");
  assert.deepEqual(changedWords(long, long), { chips: [], more: 0 });
});
