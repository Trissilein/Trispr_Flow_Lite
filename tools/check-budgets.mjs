// Line budgets (docs/PLAN.md): Rust under 20,751 (raised 2026-11-23 for R4, then for the R6 move grid, then 2026-11-25 for the release wave and history retention; cut by the 0.7 reduction pass and again 2026-11-25 when Updates became one row without version management; raised 2026-11-27 for the setup rework, then 2026-11-27 find models, then 2026-11-27 data-loss guardrails, then 2026-11-27 Storage section, probe table and dev data folder, then 2026-11-27 the In use table with resolved paths, then 2026-11-28 paste focus, then 2026-11-29 game input, then 2026-12-03 fresh-PC fallbacks, then 2026-12-04 repeated-words guard, then 2026-12-04 the attention cue, then 2026-12-04 flash colour and duration, then 2026-12-04 paste confirmation: delayed clipboard rendering, then 2026-12-08 setup flow: bundled engine, readiness, refused take, typed download errors, then 2026-12-10 recording tone, then 2026-12-23 chunking: the module, its audio check and refinement in blocks), TypeScript under 4,286 (raised 2026-12-23 chunking: one switch, then 2026-12-18 settings categories, then 2026-12-18 collapsible categories +22, 2026-11-27 for the In use table, 2026-11-28 paste focus, 2026-12-04 the attention cue, 2026-12-04 the flash options fold, 2026-12-08 setup flow, 2026-12-10 tone options), one
// stylesheet under 800. Reports, never fails. Run: npm run budget
//
// How Rust is counted (two numbers per area):
// - "code": every line of production code, blank lines and comments
//   included. This is the number compared with the budget.
// - "dense": the same lines without blank lines and without lines that are
//   only a comment (`//`, `///`, `//!`). A lower number quoted elsewhere is
//   usually this one.
// Both exclude tests: everything from a top-level `#[cfg(test)]` to the end
// of a file, and whole files that their parent declares as
// `#[cfg(test)] mod name;`. "tests" is what was excluded.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, sep, dirname, basename } from "node:path";

const root = join(import.meta.dirname, "..");
const BUDGET = { rust: 20751, ts: 4286, css: 800 };

function walk(dir, ext) {
  const out = [];
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) out.push(...walk(p, ext));
    else if (name.endsWith(ext)) out.push(p);
  }
  return out;
}

const lines = (p) => readFileSync(p, "utf8").split(/\r?\n/);

// Files that exist only for tests: `#[cfg(test)]` directly above `mod x;`.
const rustFiles = walk(join(root, "src-tauri", "src"), ".rs");
const testOnly = new Set();
for (const f of rustFiles) {
  const l = lines(f);
  l.forEach((line, i) => {
    const m = /^\s*(pub\s+)?mod\s+(\w+)\s*;/.exec(line);
    if (m && /^\s*#\[cfg\(test\)\]\s*$/.test(l[i - 1] ?? "")) {
      const base = basename(f) === "mod.rs" || basename(f) === "main.rs" ? dirname(f) : join(dirname(f), basename(f, ".rs"));
      testOnly.add(join(base, `${m[2]}.rs`));
      testOnly.add(join(base, m[2], "mod.rs"));
    }
  });
}

function rustCount(f) {
  if (testOnly.has(f)) return { code: 0, dense: 0, test: lines(f).length };
  const l = lines(f);
  // Only an inline test module (`#[cfg(test)]` + `mod x {`) starts the test
  // part; a single `#[cfg(test)]` item above production code used to cut the
  // rest of the file off the count (platform/windows.rs, updater/fetch.rs).
  const cut = l.findIndex((x, i) => /^#\[cfg\(test\)\]/.test(x) && /^(pub(\(crate\))?\s+)?mod\s+\w+\s*\{/.test(l[i + 1] ?? ""));
  const code = cut < 0 ? l.length : cut;
  const dense = l.slice(0, code).filter((x) => x.trim() && !x.trim().startsWith("//")).length;
  return { code, dense, test: l.length - code };
}

function area(rel) {
  const parts = rel.split(sep);
  if (parts[0] === "modules" && parts.length > 2) return `module ${parts[1]}`;
  return "core";
}

const rust = new Map();
for (const f of rustFiles) {
  const a = area(relative(join(root, "src-tauri", "src"), f));
  const c = rustCount(f);
  // `npm run budget -- --files`: production lines per Rust file.
  if (process.argv.includes("--files")) console.log(`${String(c.code).padStart(6)}  ${relative(root, f)}`);
  const cur = rust.get(a) ?? { code: 0, dense: 0, test: 0 };
  rust.set(a, { code: cur.code + c.code, dense: cur.dense + c.dense, test: cur.test + c.test });
}

const front = new Map();
const css = [];
for (const f of walk(join(root, "src"), ".ts")) {
  const parts = relative(join(root, "src"), f).split(sep);
  const a = parts[0] === "modules" && parts.length > 2 ? `module ${parts[1]}` : parts[0];
  front.set(a, (front.get(a) ?? 0) + lines(f).length);
}
for (const f of walk(join(root, "src"), ".css")) css.push([relative(root, f), lines(f).length]);

const pad = (s, n) => String(s).padEnd(n);
const num = (n) => String(n).padStart(6);
let rustCode = 0;
let rustDense = 0;
let rustTest = 0;
console.log("Rust (src-tauri/src)        code   dense   tests");
for (const [a, c] of [...rust].sort((x, y) => (x[0] === "core" ? -1 : y[0] === "core" ? 1 : x[0].localeCompare(y[0])))) {
  console.log(`  ${pad(a, 24)}${num(c.code)}  ${num(c.dense)}  ${num(c.test)}`);
  rustCode += c.code;
  rustDense += c.dense;
  rustTest += c.test;
}
console.log(`  ${pad("total", 24)}${num(rustCode)}  ${num(rustDense)}  ${num(rustTest)}   budget ${BUDGET.rust} (code)`);

let tsTotal = 0;
console.log("\nTypeScript (src)");
for (const [a, n] of [...front].sort()) {
  console.log(`  ${pad(a, 24)}${num(n)}`);
  tsTotal += n;
}
console.log(`  ${pad("total", 24)}${num(tsTotal)}   budget ${BUDGET.ts}`);

let cssTotal = 0;
console.log("\nCSS");
for (const [f, n] of css) {
  console.log(`  ${pad(f, 40)}${num(n)}`);
  cssTotal += n;
}
console.log(`  ${pad("total", 40)}${num(cssTotal)}   budget ${BUDGET.css}`);

const over = [
  rustCode > BUDGET.rust && `Rust ${rustCode} > ${BUDGET.rust}`,
  tsTotal > BUDGET.ts && `TypeScript ${tsTotal} > ${BUDGET.ts}`,
  cssTotal > BUDGET.css && `CSS ${cssTotal} > ${BUDGET.css}`,
].filter(Boolean);
console.log(over.length ? `\nOver budget: ${over.join("; ")}` : "\nAll within budget.");
