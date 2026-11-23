// Run: node --test src/modules/overlay/meter.test.mjs (Node 24 runs the .ts file as it is).
import test from "node:test";
import assert from "node:assert/strict";
import { levelUnit, meterSize, smooth } from "./meter.ts";

const db = (x) => 10 ** (x / 20);

test("level maps -54 dB to empty and -12 dB to full, in between rising", () => {
  assert.equal(levelUnit(0), 0, "silence");
  assert.equal(levelUnit(db(-60)), 0, "below the floor");
  assert.equal(levelUnit(db(-12)), 1);
  assert.equal(levelUnit(1), 1, "clipping stays full");
  assert.ok(Math.abs(levelUnit(db(-33)) - 0.5) < 1e-9);
  let last = -1;
  for (let d = -60; d <= 0; d += 3) {
    const u = levelUnit(db(d));
    assert.ok(u >= last, `monotonic at ${d} dB`);
    last = u;
  }
  assert.equal(levelUnit(Number.NaN), 0, "junk is silence");
});

test("speech at -25 dB lands in the upper half", () => {
  const u = levelUnit(db(-25));
  assert.ok(u > 0.6 && u < 0.8, String(u));
});

test("smoothing: attack at once, release by 0.7 per event, never below the input", () => {
  assert.equal(smooth(0.2, 0.9), 0.9);
  assert.ok(Math.abs(smooth(1, 0) - 0.7) < 1e-9);
  assert.ok(Math.abs(smooth(smooth(1, 0), 0) - 0.49) < 1e-9);
  assert.equal(smooth(0.5, 0.5), 0.5);
  let v = 1;
  for (let i = 0; i < 30; i++) v = smooth(v, 0);
  assert.ok(v < 0.001, "silence ends at the minimum");
});

test("size follows the level while recording, between minimum and maximum", () => {
  assert.equal(meterSize("recording", 0, 14, 40), 14);
  assert.equal(meterSize("recording", 1, 14, 40), 40);
  assert.equal(meterSize("recording", 0.5, 20, 160), 90);
  assert.equal(meterSize("recording", 7, 14, 40), 40, "never above the maximum");
  assert.equal(meterSize("recording", -1, 14, 40), 14, "never below the minimum");
});

test("every other state sits at the minimum, except the calm transcribing ring", () => {
  for (const kind of ["idle", "refining", "dropped", "error", "move", "hidden"]) {
    assert.equal(meterSize(kind, 1, 14, 40), 14, kind + " ignores the level");
  }
  const t = meterSize("transcribing", 1, 14, 40);
  assert.ok(t > 14 && t < 40, "between: " + t);
  assert.equal(meterSize("transcribing", 0, 14, 40), t, "and still");
});
