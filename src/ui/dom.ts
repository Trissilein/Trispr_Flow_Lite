// Tiny DOM helpers shared by the windows and the module sections. No framework.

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
  return typeof m === "string" ? m : "Something went wrong.";
}

/** "snake_name" -> "Snake name". */
export const titleCase = (s: string): string => {
  const t = s.replace(/[_-]+/g, " ");
  return t.charAt(0).toUpperCase() + t.slice(1);
};

/** Button that stays disabled while its action runs. */
export function button(text: string, run: () => unknown, cls = "btn sub"): HTMLButtonElement {
  const b = h("button", { type: "button", class: cls }, text);
  b.addEventListener("click", () => {
    b.disabled = true;
    void Promise.resolve()
      .then(run)
      .catch(() => undefined)
      .finally(() => (b.disabled = false));
  });
  return b;
}

/** A "?" whose tooltip holds what does not fit in a one-line hint. */
export const helpMark = (text: string): HTMLElement =>
  // preventDefault: inside a fold's summary the click must not toggle the fold.
  h("span", { class: "help", title: text, tabindex: 0, role: "img", "aria-label": text, onclick: (e: Event) => e.preventDefault() }, "?");

/**
 * The one disclosure of the design system: title, a half sentence (or a count) of what is inside, the body.
 * Open or closed is remembered per `key` in this window's storage. `control` (a switch) sits in the title line.
 */
export function fold(o: { key: string; title: string; note?: string; open?: boolean; control?: HTMLElement; help?: string }, ...body: Kid[]) {
  const store = `tfl.fold.${o.key}`;
  const note = h("span", { class: "hint" }, o.note ?? "");
  const details = h("details", { class: "fold", "data-fold": o.key }, h("summary", {}, h("b", {}, o.title), note, o.help && helpMark(o.help)), h("div", { class: "fold-body" }, ...body));
  let saved: string | null = null;
  try {
    saved = localStorage.getItem(store);
  } catch {
    // storage blocked: the default
  }
  details.open = saved === null ? !!o.open : saved === "1";
  details.addEventListener("toggle", () => {
    try {
      localStorage.setItem(store, details.open ? "1" : "0");
    } catch {
      // not remembered
    }
  });
  return { el: o.control ? h("div", { class: "fold-box" }, details, o.control) : details, details, setNote: (t: string) => void (note.textContent = t) };
}

/** A link-like button that shows another place in the settings window: a section, and a fold in it. */
export const linkTo = (text: string, section: string, foldKey?: string): HTMLElement =>
  h("button", { type: "button", class: "link", onclick: () => document.dispatchEvent(new CustomEvent("tfl:goto", { detail: { section, foldKey } })) }, text);

/** Level bar for `level` events: rises at once, falls by 0.1 per event so peaks stay readable; null empties it. */
export function meter(cls = "meter"): { el: HTMLElement; feed(rms: number | null): void } {
  const bar = h("i");
  let shown = 0;
  return {
    el: h("div", { class: cls, "aria-hidden": "true" }, bar),
    feed(rms) {
      const raw = rms === null ? 0 : Math.min(1, Math.max(0, (20 * Math.log10(Math.max(rms, 1e-5)) + 60) / 60));
      shown = rms === null ? 0 : Math.max(raw, shown - 0.1);
      bar.style.transform = `scaleX(${shown})`;
    },
  };
}
