import test from "node:test";
import assert from "node:assert/strict";
import { averages, fmtMb, fmtMs, memoryText } from "./metrics.ts";

const stats = { dictations: 7, pasted: 5, dropped: 1, cancelled: 1, failed: 0, avg_transcribe_ms: 412.4, avg_refine_ms: 1840, window: 20 };
const sys = { gpu: "RTX 5070 Ti", vram_total_mb: 16303, vram_used_mb: 5222, vram_app_mb: 3100, ram_app_mb: 1290, processes: [], ms: 15 };
const nb = (s) => s.replace(/ /g, " ");

test("times read short, the unit joined by a no-break space", () => {
  assert.equal(fmtMs(null), "–");
  assert.equal(fmtMs(undefined), "–");
  assert.equal(fmtMs(412.4), nb("412 ms"));
  assert.equal(fmtMs(1840), nb("1.8 s"));
  assert.equal(fmtMs(12_400), nb("12 s"));
  assert.equal(fmtMs(Number.NaN), "–");
});

test("memory reads in MB below one GB, else GB", () => {
  assert.equal(fmtMb(640), nb("640 MB"));
  assert.equal(fmtMb(1290), nb("1.3 GB"));
  assert.equal(fmtMb(null), "–");
});

test("averages: both figures, refinement only when it ran, nothing before the first dictation", () => {
  assert.deepEqual(averages(stats), { text: `Avg ${nb("412 ms")} · ${nb("1.8 s")}`, title: `Average of the last 7 dictations: transcription ${nb("412 ms")}, refinement ${nb("1.8 s")}` });
  assert.equal(averages({ ...stats, avg_refine_ms: null }).text, `Avg ${nb("412 ms")}`);
  assert.match(averages({ ...stats, dictations: 50 }).title, /last 20 dictations/, "the window caps the count");
  assert.match(averages({ ...stats, dictations: 1 }).title, /last 1 dictation:/);
  assert.equal(averages({ ...stats, avg_transcribe_ms: null }), null);
  assert.equal(averages(null), null);
});

test("memory: video memory used of total and this app's share, app memory; dashes where Windows said nothing", () => {
  const m = memoryText(sys);
  assert.equal(m.video, `Video memory 5.1 / ${nb("15.9 GB")} (this app ${nb("3.0 GB")})`);
  assert.equal(m.app, `App memory ${nb("1.3 GB")}`);
  assert.match(m.title, /^RTX 5070 Ti:/);
  const none = memoryText({ ...sys, vram_total_mb: null, ram_app_mb: null, gpu: null });
  assert.deepEqual([none.video, none.app], ["Video memory –", "App memory –"]);
});
