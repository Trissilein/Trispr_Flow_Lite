// Writes latest.json, the file the app updater reads (tauri-plugin-updater, static JSON format).
// Usage: node tools/ci/latest-json.mjs <version> <installer-url> <installer.sig> <out.json>
// Notes are the CHANGELOG.md section of that version (no section: a one-line fallback).
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [version, url, sigFile, out] = process.argv.slice(2);
if (!version || !url || !sigFile || !out) {
  console.error("usage: latest-json.mjs <version> <installer-url> <installer.sig> <out.json>");
  process.exit(2);
}
const lines = readFileSync(join(import.meta.dirname, "..", "..", "CHANGELOG.md"), "utf8").split(/\r?\n/);
const from = lines.findIndex((l) => l === `## ${version}` || l.startsWith(`## ${version} `));
const body = from < 0 ? [] : lines.slice(from + 1);
const end = body.findIndex((l) => l.startsWith("## "));
const notes = (end < 0 ? body : body.slice(0, end)).join("\n").trim() || `Trispr Flow Lite ${version}`;
const json = {
  version,
  notes,
  pub_date: new Date().toISOString(),
  platforms: { "windows-x86_64": { signature: readFileSync(sigFile, "utf8").trim(), url } },
};
writeFileSync(out, JSON.stringify(json, null, 2) + "\n");
console.log(`latest.json for ${version}: ${notes.split("\n").length} note lines -> ${out}`);
