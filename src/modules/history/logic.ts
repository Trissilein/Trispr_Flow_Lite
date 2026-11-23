// Pure parts of the history window (no DOM): search highlighting, day groups and the small text lines
// of an entry. The word diff lives in src/ui/diff.ts. Tested in logic.test.mjs (Node 24 strips the types itself).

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

export const seconds = (ms: number): string => `${(ms / 1000).toFixed(1)} s`;

/** Heading of the day group an entry falls in: "Today", "Yesterday", else "Mon 21 Nov" ("Mon 21 Nov 2025" in another year). */
export function dayLabel(ms: number, now: number): string {
  const d = new Date(ms);
  const start = (t: number): number => new Date(t).setHours(0, 0, 0, 0);
  const days = Math.round((start(now) - start(ms)) / 86_400_000);
  if (days === 0) return "Today";
  if (days === 1) return "Yesterday";
  const year = d.getFullYear() === new Date(now).getFullYear() ? undefined : "numeric";
  return d.toLocaleDateString("en-GB", { weekday: "short", day: "numeric", month: "short", year }).replace(",", "");
}
