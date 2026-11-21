// Tiny DOM helpers for the settings window. No framework.

type Kid = Node | string | null | false | undefined;

/** Create an element. `on*` props are listeners, `class` sets className, the rest are properties or attributes. */
export function h<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Record<string, unknown> = {},
  ...kids: Kid[]
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value === undefined || value === null || value === false) continue;
    if (key.startsWith("on") && typeof value === "function") {
      el.addEventListener(key.slice(2), value as EventListener);
    } else if (key === "class") {
      el.className = String(value);
    } else if (key in el && !key.includes("-")) {
      (el as unknown as Record<string, unknown>)[key] = value;
    } else {
      el.setAttribute(key, value === true ? "" : String(value));
    }
  }
  for (const kid of kids) {
    if (kid) el.append(kid);
  }
  return el;
}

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
