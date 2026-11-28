// Run: node --test src/ui (Node 24 runs the .ts file as it is).
import test from "node:test";
import assert from "node:assert/strict";
import { idleFlow, onDone, onState, restore, resultText, retarget, stepText } from "./flow.ts";

const trace = (module, outcome, extra = {}) => ({ module, outcome, ms: 300, ...extra });
const done = (o = {}) => ({
  outcome: "pasted",
  reason: null,
  take_ms: 2100,
  raw: "hello world",
  cleaned: "Hello world.",
  stages: [],
  transcribe_ms: 410,
  engine_restarts: 0,
  ...o,
});
const states = (f) => Object.fromEntries(f.steps.map((s) => [s.id, s.state]));
const both = ["vocab", "refinement"];

test("the steps follow the enabled modules", () => {
  assert.deepEqual(idleFlow([]).steps.map((s) => s.id), ["record", "whisper", "rules", "output"]);
  assert.deepEqual(idleFlow(both).steps.map((s) => s.id), ["record", "whisper", "rules", "vocab", "refinement", "output"]);
  assert.deepEqual(idleFlow(["history", "refinement"]).steps.map((s) => s.id), ["record", "whisper", "rules", "refinement", "output"], "only text stages are steps");
  const f = onDone(idleFlow([]), done());
  assert.equal(retarget(f, ["refinement"]).steps.find((s) => s.id === "whisper").state, "ok", "known steps keep their state");
  assert.equal(retarget(f, ["refinement"]).steps.find((s) => s.id === "refinement").state, "idle");
});

test("live: the running step follows state_changed, earlier steps are done", () => {
  let f = idleFlow(both);
  f = onState(f, "recording");
  assert.deepEqual(states(f), { record: "active", whisper: "idle", rules: "idle", vocab: "idle", refinement: "idle", output: "idle" });
  f = onState(f, "transcribing");
  assert.deepEqual(states(f), { record: "ok", whisper: "active", rules: "idle", vocab: "idle", refinement: "idle", output: "idle" });
  f = onState(f, "refining");
  assert.deepEqual(states(f), { record: "ok", whisper: "ok", rules: "ok", vocab: "ok", refinement: "active", output: "idle" });
  f = onState(f, "pasting");
  assert.deepEqual(states(f), { record: "ok", whisper: "ok", rules: "ok", vocab: "ok", refinement: "ok", output: "active" });
});

test("live without refinement: no step runs between rules and output", () => {
  let f = onState(idleFlow([]), "recording");
  f = onState(f, "transcribing");
  assert.equal(onState(f, "refining"), f, "nothing to show");
  assert.equal(onState(f, "pasting").steps.find((s) => s.id === "rules").state, "ok");
});

test("the last result stays until the next recording starts, with no timer", () => {
  let f = onDone(idleFlow(both), done({ stages: [trace("refinement", "changed")] }));
  assert.equal(f.result.kind, "refined");
  f = onState(f, "idle");
  assert.equal(f.result.kind, "refined", "idle changes nothing");
  assert.equal(f.steps.find((s) => s.id === "output").state, "ok");
  f = onState(f, "recording");
  assert.equal(f.result, null);
  assert.ok(f.steps.slice(1).every((s) => s.state === "idle"));
});

test("refined: refinement changed the text", () => {
  const f = onDone(idleFlow(both), done({ stages: [trace("vocab", "changed", { ms: 2 }), trace("refinement", "changed", { ms: 900 })] }));
  assert.deepEqual(states(f), { record: "ok", whisper: "ok", rules: "ok", vocab: "ok", refinement: "ok", output: "ok" });
  assert.equal(f.steps.find((s) => s.id === "refinement").ms, 900);
  assert.equal(f.steps.find((s) => s.id === "whisper").ms, 410);
  assert.deepEqual(f.result, { kind: "refined", why: undefined, short: undefined });
  assert.equal(resultText(f.result), "Refined");
});

test("unchanged: the refinement ran and kept the text, the result is Unchanged, not Raw", () => {
  const f = onDone(idleFlow(both), done({ raw: "Same.", cleaned: "Same.", stages: [trace("vocab", "unchanged"), trace("refinement", "unchanged")] }));
  assert.equal(f.steps.find((s) => s.id === "refinement").state, "unchanged");
  assert.equal(f.steps.find((s) => s.id === "rules").state, "unchanged", "rules had nothing to do");
  assert.ok(f.steps.every((s) => s.note === undefined), "a step that went normally has no note");
  assert.equal(f.result.kind, "unchanged");
  assert.equal(resultText(f.result), "Unchanged");
  assert.match(f.result.why, /ran and kept/);
  const off = onDone(idleFlow(["vocab"]), done());
  assert.equal(resultText(off.result), "Raw", "without a refinement step the text is raw");
  const skipped = onDone(idleFlow(both), done({ stages: [trace("refinement", "skipped", { reason: "no model" })] }));
  assert.equal(resultText(skipped.result), "Raw", "a skipped refinement is raw");
});

test("unchanged only when no other stage changed the text or failed", () => {
  const tag = (stages) => resultText(onDone(idleFlow(both), done({ stages })).result);
  assert.equal(tag([trace("vocab", "changed"), trace("refinement", "unchanged")]), "Raw", "vocab changed the text");
  assert.equal(tag([trace("vocab", "failed"), trace("refinement", "unchanged")]), "Raw · failed", "vocab failed");
  assert.equal(tag([trace("vocab", "unchanged"), trace("refinement", "unchanged")]), "Unchanged");
});

test("rejected: the guard threw the answer away, raw was pasted", () => {
  const f = onDone(idleFlow(both), done({ stages: [trace("refinement", "rejected", { reason: "answer is shorter than 45 % of the words" })] }));
  const s = f.steps.find((x) => x.id === "refinement");
  assert.equal(s.state, "rejected");
  assert.match(stepText(s), /guard rejected.*shorter than 45 %.*raw text was pasted/i);
  assert.equal(f.steps.find((x) => x.id === "output").state, "ok");
  assert.equal(f.result.kind, "raw");
  assert.match(f.result.why, /Refinement was rejected/);
});

test("timeout and failed stages: raw is pasted, the reason is kept", () => {
  let f = onDone(idleFlow(both), done({ stages: [trace("refinement", "timeout", { ms: 8000 })] }));
  assert.equal(f.steps.find((s) => s.id === "refinement").state, "timeout");
  assert.equal(f.result.kind, "raw");
  assert.match(f.result.why, /took too long/);
  f = onDone(idleFlow(both), done({ stages: [trace("refinement", "failed", { reason: "server not reachable" })] }));
  assert.equal(f.steps.find((s) => s.id === "refinement").state, "failed");
  assert.match(stepText(f.steps.find((s) => s.id === "refinement")), /server not reachable/);
  assert.equal(f.result.kind, "raw");
});

test("skipped because the text was too short: bypassed, with the reason", () => {
  const f = onDone(idleFlow(both), done({ stages: [trace("refinement", "skipped", { reason: "text too short or too long", ms: 0 })] }));
  const s = f.steps.find((x) => x.id === "refinement");
  assert.equal(s.state, "bypassed");
  assert.equal(s.note, "skipped");
  assert.match(stepText(s), /Skipped: text too short or too long/);
  assert.equal(f.result.kind, "raw");
});

test("a module without a trace is bypassed, an unknown stage is appended", () => {
  let f = onDone(idleFlow(both), done());
  assert.equal(f.steps.find((s) => s.id === "refinement").state, "bypassed");
  f = onDone(idleFlow([]), done({ stages: [trace("translate_x", "changed")] }));
  assert.deepEqual(f.steps.map((s) => s.id), ["record", "whisper", "rules", "translate_x", "output"]);
  assert.equal(f.steps[3].label, "Translate x");
});

test("cancelled: stops at record, nothing after it ran", () => {
  const f = onDone(onState(idleFlow(both), "recording"), done({ outcome: "cancelled", reason: null, raw: null, cleaned: null, transcribe_ms: null }));
  assert.deepEqual(states(f), { record: "stopped", whisper: "idle", rules: "idle", vocab: "idle", refinement: "idle", output: "idle" });
  assert.equal(f.steps[0].note, "cancelled");
  assert.equal(f.result.kind, "cancelled");
});

test("dropped: too short stops at record, silence and hallucination at rules, empty at whisper", () => {
  const f1 = onDone(idleFlow(both), done({ outcome: "dropped", reason: "too_short", raw: null, cleaned: null, transcribe_ms: null }));
  assert.equal(f1.steps[0].state, "stopped");
  assert.equal(f1.steps[0].note, "too short");
  assert.equal(f1.steps[1].state, "idle");
  for (const reason of ["silence", "hallucination"]) {
    const f = onDone(idleFlow(both), done({ outcome: "dropped", reason, raw: "Thank you.", cleaned: "Thank you." }));
    assert.deepEqual([f.steps[0].state, f.steps[1].state, f.steps[2].state, f.steps[5].state], ["ok", "ok", "stopped", "idle"], reason);
    assert.equal(f.result.kind, "dropped");
    assert.ok(f.result.why);
  }
  const f3 = onDone(idleFlow(both), done({ outcome: "dropped", reason: "empty", raw: "", cleaned: "" }));
  assert.equal(f3.steps[1].state, "stopped");
  assert.equal(f3.steps[2].state, "idle");
});

test("failed: the step named in the reason failed, earlier steps are done", () => {
  const w = onDone(idleFlow(both), done({ outcome: "failed", reason: "transcription: engine did not answer", raw: null, cleaned: null, transcribe_ms: null }));
  assert.deepEqual(states(w), { record: "ok", whisper: "failed", rules: "idle", vocab: "idle", refinement: "idle", output: "idle" });
  assert.match(stepText(w.steps[1]), /engine did not answer/);
  assert.equal(w.result.kind, "failed");
  const m = onDone(idleFlow(both), done({ outcome: "failed", reason: "microphone: stream stopped", raw: null, cleaned: null }));
  assert.equal(m.steps[0].state, "failed");
  const p = onDone(idleFlow(both), done({ outcome: "failed", reason: "paste: clipboard busy", stages: [trace("refinement", "changed")] }));
  assert.deepEqual([p.steps[4].state, p.steps[5].state], ["ok", "failed"]);
});

test("an engine restart during the take is marked at the Whisper step", () => {
  const f = onDone(idleFlow(both), done({ engine_restarts: 1 }));
  const w = f.steps.find((s) => s.id === "whisper");
  assert.equal(w.state, "ok");
  assert.equal(w.flag, true);
  assert.match(stepText(w), /Speech engine restarted once./);
  assert.equal(f.steps.find((s) => s.id === "rules").flag, undefined, "only that step");
  assert.match(stepText(onDone(idleFlow(both), done({ engine_restarts: 2 })).steps[1]), /restarted 2 times/);
  assert.equal(onDone(idleFlow(both), done()).steps[1].flag, undefined, "no restart: no mark");
  const gone = onDone(idleFlow(both), done({ engine_restarts: 1, outcome: "failed", reason: "transcription: still broken", raw: null, cleaned: null, transcribe_ms: null }));
  assert.equal(gone.steps[1].state, "failed");
  assert.match(stepText(gone.steps[1]), /restarted once. still broken|restarted once..*still broken/, "restart and cause both stay");
});

test("the result tag names a short reason where the take went differently", () => {
  const tag = (o) => resultText(onDone(idleFlow(both), done(o)).result);
  assert.equal(tag({ stages: [trace("refinement", "rejected")] }), "Raw · guard");
  assert.equal(tag({ stages: [trace("refinement", "timeout")] }), "Raw · timeout");
  assert.equal(tag({ stages: [trace("refinement", "failed")] }), "Raw · failed");
  assert.equal(tag({ stages: [trace("refinement", "unchanged")] }), "Unchanged");
  assert.equal(tag({ outcome: "dropped", reason: "too_short", raw: null, cleaned: null }), "Dropped · too short");
  assert.equal(tag({ outcome: "dropped", reason: "hallucination" }), "Dropped · filtered");
  assert.equal(tag({ outcome: "failed", reason: "paste: clipboard busy" }), "Failed · paste");
  assert.equal(tag({ outcome: "cancelled", raw: null, cleaned: null }), "Cancelled");
});

test("a window opened after a take shows that take, not an empty flow", () => {
  const fresh = idleFlow(both);
  assert.equal(restore(fresh, "idle", null).result, null, "before the first take: empty");
  // what get_status().last holds: texts reduced to "same or not"
  const last = done({ raw: "", cleaned: "*", stages: [{ module: "refinement", outcome: "unchanged", ms: 300 }] });
  const f = restore(fresh, "idle", last);
  assert.equal(f.result?.kind, "unchanged");
  assert.equal(states(f).rules, "ok");
  assert.deepEqual(f, onDone(fresh, last), "the same flow as a window that saw the event");
  assert.equal(restore(fresh, "recording", last).result, null, "a running take wins");
});

test("held: no text field had the focus, the output step stopped, the result says Held", () => {
  const f = onDone(idleFlow([]), done({ outcome: "held" }));
  assert.deepEqual(states(f), { record: "ok", whisper: "ok", rules: "ok", output: "stopped" });
  assert.equal(f.steps.find((s) => s.id === "output").note, "held");
  assert.equal(resultText(f.result), "Held");
  assert.match(f.result.why, /no text field/i);
});
