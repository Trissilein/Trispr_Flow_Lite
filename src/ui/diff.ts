// Word diff shared by the History window and the refinement test: which words were added and removed.
// Pure, no imports (Node runs diff.test.mjs on this file as it is).

export interface DiffChip {
  kind: "added" | "removed";
  word: string;
}

export interface WordDiff {
  /** Only the words that differ, in text order. */
  chips: DiffChip[];
  /** At most `DIFF_CHIPS` chips are kept; `more` counts the rest. */
  more: number;
  /** One of the texts was longer than the limit; only its beginning was compared. */
  capped: boolean;
}

/** Longest text compared, in words per side (a 300 x 300 table is 90,000 cells). */
export const DIFF_WORDS = 300;
export const DIFF_CHIPS = 40;

/** Punctuation around a word does not count ("Hallo," = "Hallo"). */
const edge = /^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu;
const strip = (w: string): string => w.replace(edge, "") || w;
const words = (t: string): string[] => t.split(/\s+/).filter(Boolean);

/**
 * Words added to and removed from `before` to get `after`: a longest common subsequence over the words, so a
 * moved word shows as removed and added. Case counts only with `caseSensitive` (a rejected suggestion that
 * turned "sie" into "Sie" must show it). Only the first `DIFF_WORDS` words of each text are compared.
 */
export function wordDiff(before: string, after: string, caseSensitive = false): WordDiff {
  const a = words(before);
  const b = words(after);
  const capped = a.length > DIFF_WORDS || b.length > DIFF_WORDS;
  a.length = Math.min(a.length, DIFF_WORDS);
  b.length = Math.min(b.length, DIFF_WORDS);
  const key = (w: string): string => (caseSensitive ? strip(w) : strip(w).toLowerCase());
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
    if (i > 0 && j > 0 && ka[i - 1] === kb[j - 1]) (i--, j--);
    else if (i > 0 && (j === 0 || len[(i - 1) * w + j] > len[i * w + j - 1])) out.push({ kind: "removed", word: strip(a[--i]) });
    else out.push({ kind: "added", word: strip(b[--j]) });
  }
  out.reverse();
  return { chips: out.slice(0, DIFF_CHIPS), more: Math.max(0, out.length - DIFF_CHIPS), capped };
}

/** The diff as tags: "+word" in the accent, "−word" struck through, a count of the rest. */
export function diffTags(d: WordDiff, h: (tag: "span", props: Record<string, unknown>, text: string) => HTMLElement): HTMLElement[] {
  const tags = d.chips.map((c) => h("span", { class: "tag", "data-tone": c.kind === "added" ? "ok" : "del" }, `${c.kind === "added" ? "+" : "−"}${c.word}`));
  return d.more ? [...tags, h("span", { class: "hint" }, `+${d.more} more`)] : tags;
}
