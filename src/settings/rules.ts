// The fold rule (REWORK-BRIEF, R5): a module that sits in a fold with its switch in the title always shows its
// options. Switched off they are disabled and greyed, never hidden, and the fold is never empty. A module
// with a section of its own hides its body while it is off. Pure; Node tests run on this file.
export function bodyState(nested: boolean, on: boolean, hasOptions: boolean): { hidden: boolean; disabled: boolean } {
  return nested ? { hidden: !hasOptions, disabled: !on } : { hidden: !on || !hasOptions, disabled: false };
}
