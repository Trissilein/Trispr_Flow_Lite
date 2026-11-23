import test from "node:test";
import assert from "node:assert/strict";
import { CHIPS, createPoller, dropToFit, figure, fmtMb, fmtMs, parsePrefs, parseReading, shortPath, wantsMemory } from "./metrics.ts";

const stats = { dictations: 7, pasted: 5, dropped: 1, cancelled: 1, failed: 0, avg_transcribe_ms: 412.4, avg_refine_ms: 1840, window: 20 };
const sys = { gpu: "RTX 5070 Ti", vram_total_mb: 16303, vram_used_mb: 5222, vram_app_mb: 3100, ram_app_mb: 1290, processes: [], ms: 15 };

test("times read short", () => {
  assert.equal(fmtMs(null), "\u2013");
  assert.equal(fmtMs(undefined), "\u2013");
  assert.equal(fmtMs(412.4), "412 ms");
  assert.equal(fmtMs(1840), "1.8 s");
  assert.equal(fmtMs(12_400), "12 s");
  assert.equal(fmtMs(Number.NaN), "\u2013");
});

test("memory reads in MB below one GB, else GB", () => {
  assert.equal(fmtMb(640), "640 MB");
  assert.equal(fmtMb(1290), "1.3 GB");
  assert.equal(fmtMb(null), "\u2013");
});

test("figures: averages, count, memory, and placeholders before the first read", () => {
  assert.equal(figure("transcribe", stats, null).value, "412 ms");
  assert.equal(figure("refine", stats, null).value, "1.8 s");
  assert.equal(figure("transcribe", { ...stats, avg_transcribe_ms: null }, null).value, "\u2013");
  assert.equal(figure("refine", null, null).value, "\u2013");
  assert.equal(figure("vram", stats, null).value, "\u2013", "placeholder while the first read runs");
  assert.equal(figure("vram", stats, sys).value, "5.1/15.9 GB", "short enough to sit next to the others");
  assert.match(figure("vram", stats, sys).title, /3\.0 GB of it by this app/);
  assert.equal(figure("vram", stats, { ...sys, vram_total_mb: null }).value, "\u2013", "no GPU figures: dash, not NaN");
  assert.equal(figure("ram", stats, sys).value, "1.3 GB");
  assert.equal(figure("ram", stats, { ...sys, ram_app_mb: 127 }).value, "127 MB");
  assert.equal(figure("ram", stats, { ...sys, ram_app_mb: null }).value, "\u2013");
});

test("a memory figure that is not read now keeps its last value, dimmed", () => {
  assert.equal(figure("vram", stats, sys, true).dim, false);
  const old = figure("vram", stats, sys, false);
  assert.deepEqual([old.value, old.dim], ["5.1/15.9 GB", true]);
  assert.equal(figure("ram", stats, sys, false).dim, true);
  assert.equal(figure("ram", stats, null, false).dim, undefined, "nothing read yet: a dash, not dimmed");
  assert.equal(figure("ram", stats, null, false).value, "–");
  assert.match(figure("ram", stats, null, false).title, /while this window is in front/);
});

test("the last reading is taken back only while it is young and whole", () => {
  const raw = JSON.stringify({ sys, at: 1_000_000 });
  assert.deepEqual(parseReading(raw, 1_000_000 + 60_000)?.at, 1_000_000);
  assert.equal(parseReading(raw, 1_000_000 + 31 * 60_000), null, "too old");
  assert.equal(parseReading(raw, 999_000), null, "from the future");
  assert.equal(parseReading("{nope", 1), null);
  assert.equal(parseReading(null, 1), null);
  assert.equal(parseReading(JSON.stringify({ at: 5 }), 6), null, "no figures");
});

test("a row that is too narrow drops the figure with the lowest priority first", () => {
  const all = ["transcribe", "refine", "vram", "ram"];
  assert.deepEqual(dropToFit(all, () => true), all, "room: nothing leaves");
  assert.deepEqual(dropToFit(all, (on) => on.length <= 3), ["transcribe", "refine", "vram"]);
  assert.deepEqual(dropToFit(all, (on) => on.length <= 2), ["transcribe", "refine"]);
  assert.deepEqual(dropToFit(["ram", "transcribe"], (on) => !on.includes("ram")), ["transcribe"], "the order of the input does not matter");
  assert.deepEqual(dropToFit(all, (on) => on.length <= 1), ["transcribe"]);
  assert.deepEqual(dropToFit(all, () => false), [], "never an endless loop");
});

test("paths keep the drive and the last folders", () => {
  assert.equal(shortPath("D:\\a\\b"), "D:\\a\\b");
  const long = "D:\\GIT\\Trispr_Flow_Lite\\spikes\\rt195\\vulkan\\something\\deeper\\whisper-server";
  const s = shortPath(long, 40);
  assert.ok(s.startsWith("D:\\\u2026\\") && s.endsWith("whisper-server"), s);
  assert.ok(s.length <= 40, s);
});

test("choices: sparse defaults, junk falls back, memory off", () => {
  const d = parsePrefs(null);
  assert.deepEqual(Object.keys(d), CHIPS.map((c) => c.id));
  assert.equal(d.state && d.level && d.transcribe && d.refine && d.flow, true);
  assert.equal(CHIPS.length, 7, "seven choices");
  assert.equal(d.vram || d.ram, false);
  assert.deepEqual(parsePrefs("{nope"), d);
  assert.deepEqual(parsePrefs("[1]"), d);
  assert.equal(parsePrefs(JSON.stringify({ ram: true })).ram, true);
  assert.equal(parsePrefs(JSON.stringify({ level: false })).level, false);
  assert.equal(parsePrefs(JSON.stringify({ flow: "yes" })).flow, true, "a value of the wrong type is ignored");
});

test("memory is wanted only when visible, in front and a memory figure is on", () => {
  const off = parsePrefs(null);
  const on = { ...off, vram: true };
  assert.equal(wantsMemory(off, true, true), false, "nothing to show");
  assert.equal(wantsMemory(on, true, true), true);
  assert.equal(wantsMemory(on, false, true), false, "hidden");
  assert.equal(wantsMemory(on, true, false), false, "behind another window");
  assert.equal(wantsMemory({ ...off, ram: true }, true, true), true);
});

function rig(initial) {
  const t = { active: initial, reads: 0, timers: new Set(), release: [] };
  const p = createPoller({
    every: 5000,
    active: () => t.active,
    read: () =>
      new Promise((res) => {
        t.reads++;
        t.release.push(res);
      }),
    setTimer: (fn) => {
      const id = { fn };
      t.timers.add(id);
      return id;
    },
    clearTimer: (id) => t.timers.delete(id),
  });
  const tick = () => [...t.timers].forEach((x) => x.fn());
  const settle = async () => {
    t.release.splice(0).forEach((r) => r());
    await Promise.resolve();
    await Promise.resolve();
  };
  return { t, p, tick, settle };
}

test("reading: a hidden or unfocused window has no timer and makes no call", () => {
  const { t, p, tick } = rig(false);
  p.sync();
  p.kick();
  tick();
  assert.equal(t.reads, 0);
  assert.equal(t.timers.size, 0);
  assert.equal(p.running(), false);
});

test("reading: one read at once, repeats on the timer, stops when the window leaves the front", async () => {
  const { t, p, tick, settle } = rig(true);
  p.sync();
  assert.equal(t.reads, 1, "one read at once");
  assert.equal(t.timers.size, 1);
  await settle();
  tick();
  assert.equal(t.reads, 2);
  await settle();
  p.sync();
  assert.equal(t.timers.size, 1, "sync again does not add a second timer");
  t.active = false;
  p.sync();
  assert.equal(t.timers.size, 0, "timer gone");
  tick();
  p.kick();
  assert.equal(t.reads, 2, "no call after the window left the front");
  t.active = true;
  p.sync();
  assert.equal(t.reads, 3, "back in front: one read at once");
});

test("reading: a read in flight is not doubled, kick after a dictation reads once", async () => {
  const { t, p, tick, settle } = rig(true);
  p.sync();
  p.kick();
  tick();
  assert.equal(t.reads, 1, "the first read (about half a second) is still running");
  await settle();
  p.kick();
  assert.equal(t.reads, 2);
});

test("reading: a failed read does not block the next one", async () => {
  const t = { reads: 0 };
  const p = createPoller({
    every: 1,
    active: () => true,
    read: () => {
      t.reads++;
      return Promise.reject(new Error("x"));
    },
    setTimer: () => 1,
    clearTimer: () => {},
  });
  p.kick();
  await new Promise((r) => setTimeout(r, 0));
  p.kick();
  assert.equal(t.reads, 2);
});
