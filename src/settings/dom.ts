// Tiny DOM helpers for the settings window. No framework.
export { h } from "../ui/dom";

/** Text of whatever `invoke` rejected with: a string, an Error or `{ message }`. Never "[object Object]". */
export function errText(e: unknown): string {
  if (typeof e === "string") return e;
  const m = (e as { message?: unknown } | null)?.message;
  return typeof m === "string" ? m : "Unknown error";
}

/** "snake_name" -> "Snake name". */
export const titleCase = (s: string): string => {
  const t = s.replace(/[_-]+/g, " ");
  return t.charAt(0).toUpperCase() + t.slice(1);
};
