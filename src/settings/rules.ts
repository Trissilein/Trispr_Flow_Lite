// The fold rule (REWORK-BRIEF, R5): a module that sits in a fold with its switch in the title always shows its
// options. Switched off they are disabled and greyed, never hidden, and the fold is never empty. A module
// with a section of its own hides its body while it is off. Pure; Node tests run on this file.
export function bodyState(nested: boolean, on: boolean, hasOptions: boolean): { hidden: boolean; disabled: boolean } {
  return nested ? { hidden: !hasOptions, disabled: !on } : { hidden: !on || !hasOptions, disabled: false };
}

/** Summary line of the fold "When there is no text field": the state while it is closed. */
export const pasteSummary = (on: boolean, waitS: number, key: string): string => `${on ? `On · ${waitS} s` : "Off"} · ${key}`;

/** Footer question of the welcome card for steps nobody touched: "Step 2 (A) and step 3 (B) are untouched. Keep them as they are?" */
export function untouchedAsk(steps: { n: number; name: string }[]): string {
  const parts = steps.map((s, i) => `${i ? "step" : "Step"} ${s.n} (${s.name})`);
  const list = parts.length > 1 ? `${parts.slice(0, -1).join(", ")} and ${parts[parts.length - 1]}` : parts[0];
  return `${list} ${steps.length > 1 ? "are untouched. Keep them as they are?" : "is untouched. Keep it as it is?"}`;
}
