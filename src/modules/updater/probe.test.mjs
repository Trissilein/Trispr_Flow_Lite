// Run: node --test src/modules/updater   (Node 24 strips the types of probe.ts itself)
import { test } from "node:test";
import assert from "node:assert/strict";
import { place, status, summary } from "./probe.ts";

const row = (state, size = 1e6, extra = {}) => ({ name: "n", state, path: "D:/M/x", size, new: false, ...extra });

test("status: a tick for what is there, the size for a download", () => {
  assert.deepEqual(["found", "installed", "kept"].map((s) => status(row(s))), ["✓ found", "✓ installed", "✓ kept where it is"]);
  assert.equal(status(row("download", 1.62e9)), "↓ download 1.6 GB");
  assert.equal(status(row("download", 34e6)), "↓ download 34 MB");
  assert.equal(status(row("download", 0)), "↓ download <1 MB", "never rounded up to 1 MB");
});

test("summary counts only downloads", () => {
  assert.equal(summary([]), "Nothing to download");
  assert.equal(summary([row("found"), row("kept"), row("installed")]), "Nothing to download");
  assert.equal(summary([row("download", 15e6), row("found"), row("download", 54e6)]), "2 downloads, 69 MB");
  assert.equal(summary([row("download", 2e9)]), "1 download, 2.0 GB");
  assert.equal(summary([row("download", 0), row("found")]), "Nothing to download", "a zero-size download is not listed");
});

test("place names a new subfolder", () => {
  assert.equal(place(row("download")), "D:/M/x");
  assert.equal(place(row("download", 1, { new: true })), "D:/M/x (new subfolder)");
});
