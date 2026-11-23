// Pure parts of the history window (no DOM): the word diff between what Whisper said and
// what was pasted, search highlighting, and the small text lines of an entry.
// Tested in logic.test.mjs (Node 24 strips the types itself).

export interface DiffChip {
  kind: "added" | "removed";
  word: string;
}

export interface WordDiff {
  /** Only the words that differ, in text order. */
  chips: DiffChip[];
  /** At most this many chips are shown; `more` counts the rest. */
  more: number;
  /** One of the texts was longer than the limit; only its beginning was compared. */
  capped: boolean;
}

/** Longest text compared, in words per side (a 300 x 300 table is 90,000 cells). */
export const DIFF_WORDS = 300;
export const DIFF_CHIPS = 40;

/** Words match when they only differ in case or in the punctuation around them ("Hallo," = "hallo"). */
const edge = /^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu;
const strip = (w: string): string => w.replace(edge, "") || w;
const key = (w: string): string => strip(w).toLowerCase();
const words = (t: string): string[] => t.split(/\s+/).filter(Boolean);

/**
 * Words added to and removed from `before` to get `after`: a longest common subsequence over
 * the words, so a moved word shows as removed and added. Case and surrounding punctuation do
 * not count as a change. Only the first `DIFF_WORDS` words of each text are compared.
 */
export function wordDiff(before: string, after: string): WordDiff {
  const a = words(before);
  const b = words(after);
  const capped = a.length > DIFF_WORDS || b.length > DIFF_WORDS;
  a.length = Math.min(a.length, DIFF_WORDS);
  b.length = Math.min(b.length, DIFF_WORDS);
  const ka = a.map(key);
  const kb = b.map(key);
  const w = b.length + 1;
  const len = new Uint16Array((a.length + 1) * w);
  for (let i = 1; i <= a.length; i++) {
    for (let j = 1; j <= b.length; j++) {
      len[i * w + j] = ka[i - 1] === kb[j - 1] ? len[(i - 1) * w + j - 1] + 1 : Math.max(len[(i - 1) * w + j], len[i * w + j - 1]);
    }
  }
  const out: DiffChip[] = [];
  let i = a.length;
  let j = b.length;
  while (i > 0 || j > 0) {
    if (i > 0 && j > 0 && ka[i - 1] === kb[j - 1]) {
      i--;
      j--;
    } else if (i > 0 && (j === 0 || len[(i - 1) * w + j] > len[i * w + j - 1])) {
      out.push({ kind: "removed", word: strip(a[--i]) });
    } else {
      out.push({ kind: "added", word: strip(b[--j]) });
    }
  }
  out.reverse();
  return { chips: out.slice(0, DIFF_CHIPS), more: Math.max(0, out.length - DIFF_CHIPS), capped };
}

/** Do the two texts differ in more than spacing? */
export const differs = (a: string, b: string): boolean => a.replace(/\s+/g, " ").trim() !== b.replace(/\s+/g, " ").trim();

export interface Part {
  text: string;
  hit: boolean;
}

/** `text` cut at the places where it contains `query` (any case); the pieces are shown, never parsed. */
export function splitMatches(text: string, query: string): Part[] {
  const q = query.trim();
  if (!q) return [{ text, hit: false }];
  const parts: Part[] = [];
  let last = 0;
  for (const m of text.matchAll(new RegExp(q.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "giu"))) {
    if (m.index > last) parts.push({ text: text.slice(last, m.index), hit: false });
    parts.push({ text: m[0], hit: true });
    last = m.index + m[0].length;
  }
  if (last < text.length) parts.push({ text: text.slice(last), hit: false });
  return parts.length ? parts : [{ text, hit: false }];
}

export interface StageTrace {
  module: string;
  outcome: string;
  reason?: string | null;
  ms: number;
  model?: string | null;
  /** What the stage ran with, e.g. the refinement preset. */
  detail?: string | null;
  /** For a rejected stage: the proposal that was discarded. */
  output?: string | null;
}

const MODULE_NAMES: Record<string, string> = { refinement: "Refinement", vocab: "Vocabulary" };
const OUTCOMES: Record<string, string> = { changed: "changed", unchanged: "no change", rejected: "rejected", failed: "failed", timeout: "timed out", skipped: "skipped" };

const plain = (s: string): string => s.replace(/_/g, " ");

/** "Refinement · rejected: translation · 412 ms · Summary (rewrite) · model.gguf" */
export function stageLine(s: StageTrace): string {
  const name = MODULE_NAMES[s.module] ?? s.module.charAt(0).toUpperCase() + s.module.slice(1);
  const outcome = (OUTCOMES[s.outcome] ?? s.outcome) + (s.reason ? `: ${plain(s.reason)}` : "");
  return [name, outcome, `${Math.round(s.ms)} ms`, s.detail, s.model].filter(Boolean).join(" · ");
}

/** "Whisper · 310 ms · ggml-large-v3-turbo.bin · de · engine restarted once", or null when the entry has no such figures (first format). */
export function whisperLine(e: { transcribe_ms: number | null; whisper_model: string | null; language: string | null; engine_restarts?: number }): string | null {
  const restarts = e.engine_restarts ?? 0;
  if (e.transcribe_ms == null && !e.whisper_model && !restarts) return null;
  const again = restarts === 1 ? "engine restarted once" : restarts > 1 ? `engine restarted ${restarts} times` : null;
  return ["Whisper", e.transcribe_ms == null ? null : `${e.transcribe_ms} ms`, e.whisper_model, e.language, again].filter(Boolean).join(" · ");
}

/** The chip's long form: label and reason ("Refine rejected: translation suspected"). */
export const statusFull = (s: { label: string; why?: string | null }): string => (s.why ? `${s.label}: ${s.why}` : s.label);

export const seconds = (ms: number): string => `${(ms / 1000).toFixed(1)} s`;
