// Weekly upstream check (docs/TECH-CHECK.md T12). Compares versions in the
// component manifest with upstream and prints a Markdown report. With
// --issue-file <path> the report is written there when something differs.
//
// Manifest format: see components/manifest.json and
// src-tauri/src/modules/updater/manifest.rs. Each component may carry
//   "upstream": { "kind": "github", "repo": "ggml-org/llama.cpp", "version": "b12569" }
//   "upstream": { "kind": "hf", "repo": "unsloth/Qwen3.5-4B-GGUF", "version": "<commit sha>" }
// `github` compares `upstream.version` with the latest release tag. `hf` compares
// it with the repository's current head sha (a changed head is a hint, not a
// verdict). Components without `upstream` (models pinned by file hash) are
// skipped; entries marked `"available": false` are checked and labelled.
// Exit 0 always except on hard errors.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dirname, "..", "..");
const candidates = ["components/manifest.json", "manifest.json"].map((p) => join(root, p));
const manifestPath = candidates.find(existsSync);
const issueIdx = process.argv.indexOf("--issue-file");
const issueFile = issueIdx > 0 ? process.argv[issueIdx + 1] : null;

if (!manifestPath) {
  console.log("Component manifest not found (looked for components/manifest.json). Nothing to compare yet.");
  process.exit(0);
}

const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
const list = Array.isArray(manifest) ? manifest : manifest.components;
if (!Array.isArray(list)) {
  console.error("Manifest has no `components` array; see the format comment in tools/ci/components-check.mjs.");
  process.exit(1);
}

const headers = { "User-Agent": "tfl-components-check", Accept: "application/json" };
if (process.env.GITHUB_TOKEN) headers.Authorization = `Bearer ${process.env.GITHUB_TOKEN}`;

async function latest({ kind, repo }) {
  if (kind === "github") {
    const r = await fetch(`https://api.github.com/repos/${repo}/releases/latest`, { headers });
    if (!r.ok) throw new Error(`GitHub ${r.status}`);
    return (await r.json()).tag_name;
  }
  if (kind === "hf") {
    const r = await fetch(`https://huggingface.co/api/models/${repo}`, { headers: { "User-Agent": headers["User-Agent"] } });
    if (!r.ok) throw new Error(`Hugging Face ${r.status}`);
    return (await r.json()).sha;
  }
  throw new Error(`unknown upstream kind "${kind}"`);
}

const rows = [];
let drift = 0;
for (const c of list) {
  if (!c.upstream) continue;
  const pinned = c.upstream.version;
  const note = c.available === false ? " (not published yet)" : "";
  try {
    const up = await latest(c.upstream);
    const same = up === pinned;
    if (!same) drift++;
    rows.push(`| ${c.id}${note} | ${pinned} | ${up} | ${same ? "current" : "differs"} |`);
  } catch (e) {
    rows.push(`| ${c.id}${note} | ${pinned} | - | check failed: ${e.message} |`);
  }
}

const report = [
  "| Component | Manifest | Upstream | Status |",
  "|---|---|---|---|",
  ...rows,
  "",
  "A difference is a prompt to test the new version (self-test, then update the manifest), not an instruction to take it. Advisory lists are not checked by this job yet.",
].join("\n");
console.log(report);

if (drift > 0 && issueFile) writeFileSync(issueFile, report);
