import test from "node:test";
import assert from "node:assert/strict";
import { bodyState, pasteSummary, untouchedAsk } from "./rules.ts";

test("fold rule: switched off, a nested module's options stay visible and are disabled", () => {
  assert.deepEqual(bodyState(true, false, true), { hidden: false, disabled: true });
  assert.deepEqual(bodyState(true, true, true), { hidden: false, disabled: false });
});

test("a module with a section of its own hides its body while off", () => {
  assert.deepEqual(bodyState(false, false, true), { hidden: true, disabled: false });
  assert.deepEqual(bodyState(false, true, true), { hidden: false, disabled: false });
});

test("a module without options has no body in either case", () => {
  assert.equal(bodyState(true, true, false).hidden, true);
  assert.equal(bodyState(false, true, false).hidden, true);
});

test("the no-text-field fold says its state while closed", () => {
  assert.equal(pasteSummary(true, 10, "Ctrl+Alt+V"), "On · 10 s · Ctrl+Alt+V");
  assert.equal(pasteSummary(false, 10, "Ctrl+Alt+V"), "Off · Ctrl+Alt+V");
});

test("welcome card asks about untouched steps", () => {
  assert.equal(untouchedAsk([{ n: 2, name: "Refinement" }]), "Step 2 (Refinement) is untouched. Keep it as it is?");
  assert.equal(
    untouchedAsk([{ n: 2, name: "Refinement" }, { n: 3, name: "Microphone check" }]),
    "Step 2 (Refinement) and step 3 (Microphone check) are untouched. Keep them as they are?",
  );
  assert.equal(untouchedAsk([{ n: 1, name: "A" }, { n: 2, name: "B" }, { n: 4, name: "D" }]), "Step 1 (A), step 2 (B) and step 4 (D) are untouched. Keep them as they are?");
});
