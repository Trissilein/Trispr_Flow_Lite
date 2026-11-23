// Word diff for the sample test: which words the model added and removed.
// A copy of the idea in history/logic.ts on purpose (modules do not import each other);
// it belongs in src/ui/ once a third place needs it. Pure, tested in diff.test.mjs.

export interface Chip {
  kind: "added" | "removed";
  word: string;
}

const MAX_WORDS = 250;
const MAX_CHIPS = 30;
const edge = /^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu;
const strip = (w: string): string => w.replace(edge, "") || w;
const words = (t: string): string[] => t.split(/\s+/).filter(Boolean).slice(0, MAX_WORDS);

/** Added and removed words in text order; case and punctuation around a word do not count. `more` counts chips left out. */
export function changedWords(before: string, after: string): { chips: Chip[]; more: number } {
  const a = words(before);
  const b = words(after);
  const [ka, kb] = [a, b].map((w) => w.map((x) => strip(x).toLowerCase()));
  const w = b.length + 1;
  const len = new Uint16Array((a.length + 1) * w);
  for (let i = 1; i <= a.length; i++) {
    for (let j = 1; j <= b.length; j++) {
      len[i * w + j] = ka[i - 1] === kb[j - 1] ? len[(i - 1) * w + j - 1] + 1 : Math.max(len[(i - 1) * w + j], len[i * w + j - 1]);
    }
  }
  const out: Chip[] = [];
  let i = a.length;
  let j = b.length;
  while (i > 0 || j > 0) {
    if (i > 0 && j > 0 && ka[i - 1] === kb[j - 1]) (i--, j--);
    else if (i > 0 && (j === 0 || len[(i - 1) * w + j] > len[i * w + j - 1])) out.push({ kind: "removed", word: strip(a[--i]) });
    else out.push({ kind: "added", word: strip(b[--j]) });
  }
  out.reverse();
  return { chips: out.slice(0, MAX_CHIPS), more: Math.max(0, out.length - MAX_CHIPS) };
}
