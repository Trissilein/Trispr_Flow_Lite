// Run: node --test src/core (Node 24 runs the .ts file as it is).
import test from "node:test";
import assert from "node:assert/strict";

const log = [];
const delay = { pause_hotkeys: 40, resume_hotkeys: 0 };
globalThis.window = {
  __TAURI_INTERNALS__: {
    invoke: async (cmd) => {
      log.push(`${cmd}:start`);
      await new Promise((r) => setTimeout(r, delay[cmd] ?? 0));
      log.push(`${cmd}:end`);
    },
  },
};
const { holdHotkeys } = await import("./ipc.ts");

test("resume never overtakes a pause that is still running", async () => {
  const a = holdHotkeys(true);
  const b = holdHotkeys(false);
  await Promise.all([a, b]);
  assert.deepEqual(log, ["pause_hotkeys:start", "pause_hotkeys:end", "resume_hotkeys:start", "resume_hotkeys:end"]);
});
