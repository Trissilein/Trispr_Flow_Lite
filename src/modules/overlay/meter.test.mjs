// Run: node --test src/modules/overlay/meter.test.mjs (Node 24 runs the .ts file as it is).
import test from "node:test";
import assert from "node:assert/strict";
import { capFor, cardUnit, levelUnit, meterSize, smooth } from "./meter.ts";

const db = (x) => 10 ** (x / 20);

test("dot and bar: the old app's curve, 2.5 x rms to the power 0.62", () => {
  assert.equal(levelUnit(0), 0, "silence");
  assert.equal(levelUnit(-1), 0);
  assert.equal(levelUnit(Number.NaN), 0, "junk is silence");
  assert.equal(levelUnit(0.4), 1, "full at rms 0.4");
  assert.equal(levelUnit(1), 1, "clipping stays full");
  assert.ok(Math.abs(levelUnit(0.1) - 0.25 ** 0.62) < 1e-12);
  let last = -1;
  for (let r = 0; r <= 0.5; r += 0.01) {
    const u = levelUnit(r);
    assert.ok(u >= last, `monotonic at ${r}`);
    last = u;
  }
});

test("normal speech moves the meter without pinning it", () => {
  for (const rms of [0.03, 0.05, 0.1]) {
    const u = levelUnit(rms);
    assert.ok(u > 0.15 && u < 0.5, `rms ${rms} -> ${u}`);
  }
  // a bar of 20..700 px: speech gives 120 to 330 px, a loud word 450 px
  const px = (rms) => meterSize("recording", levelUnit(rms), 20, 700);
  assert.ok(px(0.05) > 100 && px(0.1) < 350);
  assert.ok(px(0.2) < 600 && px(0.4) === 700);
  assert.ok(levelUnit(0.002) < 0.1, "room noise stays small");
});

test("the card's bar keeps its dB scale", () => {
  assert.equal(cardUnit(0), 0);
  assert.equal(cardUnit(db(-60)), 0);
  assert.equal(cardUnit(1), 1);
  assert.ok(Math.abs(cardUnit(db(-27)) - 0.5) < 1e-9);
});

test("smoothing: rise 69 ms, fall 147 ms, one step over dt", () => {
  const rise = smooth(0, 1, 50);
  const fall = 1 - smooth(1, 0, 50);
  assert.ok(Math.abs(rise - (1 - Math.exp(-50 / 69))) < 1e-12);
  assert.ok(Math.abs(fall - (1 - Math.exp(-50 / 147))) < 1e-12);
  assert.ok(rise > fall, "up is faster than down");
  assert.equal(smooth(0.3, 0.3, 50), 0.3);
  assert.equal(smooth(0.2, 0.9, 0), 0.2, "no time, no change");
  // two steps of 25 ms equal one of 50 ms (a different event rate does not change the feel)
  assert.ok(Math.abs(smooth(smooth(0, 1, 25), 1, 25) - rise) < 1e-12);
  let v = 1;
  for (let i = 0; i < 40; i++) v = smooth(v, 0, 50);
  assert.ok(v < 0.001, "silence ends at the minimum");
});

test("size follows the level while recording, between minimum and maximum", () => {
  assert.equal(meterSize("recording", 0, 16, 128), 16);
  assert.equal(meterSize("recording", 1, 16, 128), 128);
  assert.equal(meterSize("recording", 0.5, 20, 700), 360);
  assert.equal(meterSize("recording", 7, 16, 128), 128, "never above the maximum");
  assert.equal(meterSize("recording", -1, 16, 128), 16, "never below the minimum");
});

test("every other state sits at the minimum, except the transcribing ring at twice that", () => {
  for (const kind of ["idle", "refining", "dropped", "error", "move", "hidden"]) {
    assert.equal(meterSize(kind, 1, 16, 128), 16, kind + " ignores the level");
  }
  assert.equal(meterSize("transcribing", 1, 16, 128), 32);
  assert.equal(meterSize("transcribing", 0, 20, 700), 40, "and still");
});

test("cap: a bar at most half the monitor's width, a dot half its smaller side", () => {
  assert.equal(capFor("bar", 1920, 1080), 960);
  assert.equal(capFor("dot", 1920, 1080), 540);
  // 700 px bar on a 1000 px wide monitor: the loudest word ends at 500, the quiet end is untouched
  assert.equal(meterSize("recording", 1, 20, 700, capFor("bar", 1000, 800)), 500);
  assert.equal(meterSize("recording", 0, 20, 700, capFor("bar", 1000, 800)), 20);
  assert.equal(meterSize("recording", 1, 20, 700, capFor("bar", 2560, 1440)), 700, "wide monitor: no effect");
  assert.equal(meterSize("recording", 0.5, 20, 700, 360), 190, "half of the capped range");
  // absurdly small monitor: never below the minimum, the minimum wins
  assert.equal(meterSize("recording", 1, 20, 700, capFor("bar", 20, 20)), 20);
  assert.equal(meterSize("transcribing", 1, 20, 700, 30), 30, "the ring respects the cap too");
});
