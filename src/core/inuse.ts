// Words for the paths the app runs from (pure: tested in inuse.test.mjs). `engine_info` sends them; the table in
// the models folder block and the "In use" line of every path row in Storage, Advanced draw them.
import type { PathInUse } from "./types";

const same = (p: string): string => p.replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();

/** Where it comes from. A module's answer is "models folder" when it lies in `modelsDir`, else "found". */
export function sourceText(p: PathInUse, modelsDir: string): string {
  if (p.source === "bundled") return "included";
  if (p.source !== "provided") return p.source === "own" ? "own path" : p.present ? "development path" : "-"; // a dev path that is not there is no source
  return p.path && modelsDir && same(p.path).startsWith(`${same(modelsDir)}\\`) ? "models folder" : "found";
}

/** The path, then an arrow and the real target when a junction or symlink leads elsewhere. */
export const shown = (p: PathInUse): string => (p.path ? (p.real ? `${p.path} → ${p.real}` : p.path) : "none");

/** The line under a path row; no entry means the module is switched off. */
export const useLine = (p?: PathInUse): string => (!p ? "Off" : p.path ? `In use: ${shown(p)}${p.present ? "" : " (missing)"}` : "Nothing found or installed");

/** What the Status column names: model file, engine with version, runtime folder; "Not installed" when missing. */
export function statusName(p: PathInUse, engineVersion?: string, engine = false): string {
  const last = p.path?.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? "";
  if (!p.present || !last) return "Not installed";
  if (/\.\w+$/.test(last)) return last.replace(/\.\w+$/, "").replace(/^ggml-/, "");
  return engine ? (engineVersion && engineVersion !== "unknown" ? `whisper.cpp ${engineVersion.replace(" (tested build)", "")}` : last) : /llama/i.test(p.path!) ? `llama.cpp ${last}` : last;
}
