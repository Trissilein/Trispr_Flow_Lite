// Prints the line-budget report as Markdown for the job summary. Never fails.
// Uses `npm run budget` (tools/check-budgets.mjs) when present, else counts lines.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dirname, "..", "..");
console.log("## Budget report\n");

if (existsSync(join(root, "tools", "check-budgets.mjs"))) {
  try {
    const out = execFileSync(process.execPath, [join(root, "tools", "check-budgets.mjs")], {
      cwd: root,
      encoding: "utf8",
    });
    console.log("```\n" + out.trimEnd() + "\n```");
  } catch (e) {
    console.log("`npm run budget` failed (not fatal):\n\n```\n" + String(e.stdout || e.message) + "\n```");
  }
} else {
  const count = (dir, ext) => {
    let n = 0;
    if (!existsSync(dir)) return n;
    for (const name of readdirSync(dir)) {
      const p = join(dir, name);
      if (statSync(p).isDirectory()) n += count(p, ext);
      else if (name.endsWith(ext)) n += readFileSync(p, "utf8").split(/\r?\n/).length;
    }
    return n;
  };
  console.log("| Area | Lines | Budget |\n|---|---|---|");
  console.log(`| Rust (incl. tests) | ${count(join(root, "src-tauri", "src"), ".rs")} | 8000 |`);
  console.log(`| TypeScript | ${count(join(root, "src"), ".ts")} | 4000 |`);
  console.log(`| CSS | ${count(join(root, "src"), ".css")} | 800 per file |`);
}
