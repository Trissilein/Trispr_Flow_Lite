// Generates docs/THIRD_PARTY_CRATES.md: every Rust crate linked into the
// Windows build (normal dependencies only) with version and licence taken
// from `cargo metadata`, for the default feature set and for
// `--no-default-features`, plus the shipped npm packages from package-lock.
// Run: node tools/gen-third-party.mjs
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dirname, "..");
const manifest = join(root, "src-tauri", "Cargo.toml");
const target = "x86_64-pc-windows-msvc";
const run = (cmd, args) =>
  execFileSync(cmd, args, { cwd: root, encoding: "utf8", maxBuffer: 1 << 28 });

const meta = JSON.parse(
  run("cargo", ["metadata", "--manifest-path", manifest, "--format-version", "1", "--locked", "--filter-platform", target]),
);
const info = new Map(meta.packages.map((p) => [`${p.name} ${p.version}`, p]));

function crates(extra) {
  const out = run("cargo", ["tree", "--manifest-path", manifest, "-e", "normal", "--target", target, "--prefix", "none", "--locked", ...extra]);
  const set = new Set();
  for (const line of out.split("\n")) {
    const m = line.match(/^(\S+) v(\S+)/);
    if (m && m[1] !== "trispr-flow-lite") set.add(`${m[1]} ${m[2]}`);
  }
  return [...set].sort();
}

const full = crates([]);
const lean = new Set(crates(["--no-default-features"]));
const lic = (k) => info.get(k)?.license ?? "UNKNOWN";
const counts = new Map();
for (const k of full) counts.set(lic(k), (counts.get(lic(k)) ?? 0) + 1);

const lock = JSON.parse(readFileSync(join(root, "package-lock.json"), "utf8"));
const npm = Object.entries(lock.packages).filter(([k, v]) => k && !v.dev);

let md = `# Third-party packages (generated)

Do not edit. Regenerate with \`node tools/gen-third-party.mjs\` (needs cargo and the lock files).
Source: \`cargo metadata --locked --filter-platform ${target}\` and \`cargo tree -e normal --target ${target}\` for the Rust set (normal dependencies, so build scripts, dev dependencies and other platforms are left out), \`package-lock.json\` entries without \`dev\` for npm. Summary and context: [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md).

## Rust crates

${full.length} crates with the default features, ${lean.size} with \`--no-default-features\`. Crates marked "default only" are linked only by the default feature set.

### Licence expressions (default features)

| Licence expression | Crates |
|---|---|
${[...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([l, n]) => `| ${l} | ${n} |`).join("\n")}

### All crates

| Crate | Version | Licence | Note |
|---|---|---|---|
${full.map((k) => { const [n, v] = k.split(" "); return `| ${n} | ${v} | ${lic(k)} | ${lean.has(k) ? "" : "default only"} |`; }).join("\n")}

## npm packages shipped in the frontend bundle

| Package | Version | Licence |
|---|---|---|
${npm.map(([k, v]) => `| ${k.replace("node_modules/", "")} | ${v.version} | ${v.license ?? "UNKNOWN"} |`).join("\n")}
`;
writeFileSync(join(root, "docs", "THIRD_PARTY_CRATES.md"), md);
console.log(`crates default ${full.length}, lean ${lean.size}, npm ${npm.length}`);
