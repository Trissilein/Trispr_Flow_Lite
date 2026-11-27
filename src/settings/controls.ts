// Building blocks of the settings page: rows, switches, selects, sliders, text fields.
import type { Settings } from "../core/types";
import { button, errText, h, helpMark } from "../ui/dom";
import { bind, errorSlot, save, setError, settings } from "./store";

let counter = 0;
export const uid = (prefix: string): string => `${prefix}-${++counter}`;

export interface Row {
  el: HTMLElement;
  error(msg: string | null): void;
}

/** A labelled row: name and one-line explanation (more in a "?" tooltip) on the left, control on the right, error below. */
export function row(label: string, hint: string, control: HTMLElement, errKey?: string, help?: string): Row {
  if (!control.id) control.id = uid("c");
  const hintId = `${control.id}-hint`;
  control.setAttribute("aria-describedby", hintId);
  const labelable = ["INPUT", "SELECT", "BUTTON", "OUTPUT"].includes(control.tagName);
  const lab = h("label", labelable ? { for: control.id } : { id: `${control.id}-label` }, label);
  if (!labelable) control.setAttribute("aria-labelledby", `${control.id}-label`);
  const err = h("p", { class: "err", role: "alert", hidden: true });
  const el = h(
    "div",
    { class: "row" },
    h("div", { class: "row-text" }, lab, h("p", { class: "hint", id: hintId }, hint, help && helpMark(help))),
    h("div", { class: "row-control" }, control),
    err,
  );
  const error = (msg: string | null): void => {
    err.textContent = msg ?? "";
    err.hidden = !msg;
    control.toggleAttribute("aria-invalid", !!msg);
  };
  if (errKey) errorSlot(errKey, error);
  return { el, error };
}

export const card = (...rows: HTMLElement[]): HTMLElement => h("div", { class: "card" }, ...rows);

export const group = (title: string, ...body: HTMLElement[]): HTMLElement => h("section", { class: "group" }, h("h2", {}, title), ...body);

/** Replace the options of a select, keeping an unknown stored value visible instead of dropping it. */
export function fillSelect(sel: HTMLSelectElement, options: [string, string][], value: string, unknown: (v: string) => string): void {
  const all = options.some(([v]) => v === value) ? options : [...options, [value, unknown(value)] as [string, string]];
  sel.replaceChildren(...all.map(([v, l]) => h("option", { value: v }, l)));
  sel.value = value;
}

/** Select bound to one setting. `toValue` maps the stored value to an option value, `fromValue` back. */
export function select<K extends keyof Settings>(
  key: K,
  options: [string, string][],
  toValue: (v: Settings[K]) => string,
  fromValue: (v: string) => Settings[K] | null,
  unknown: (v: string) => string = (v) => `${v} (custom)`,
): HTMLSelectElement {
  const el = h("select", { class: "select" });
  el.addEventListener("change", () => void save({ [key]: fromValue(el.value) }, key));
  bind((s) => fillSelect(el, options, toValue(s[key]), unknown));
  return el;
}

/** Slider bound to a number setting; the value shows with its unit, joined by a no-break space. */
export function slider(key: "preroll_ms" | "grace_ms" | "mic_gain_db", min: number, max: number, step: number, unit = "ms"): HTMLElement {
  const el = rangeInput(min, max, step, 0, unit, (v) => void save({ [key]: v }, key));
  const input = el.querySelector("input")!;
  const out = el.querySelector("output")!;
  const show = (): void => {
    out.textContent = `${Number(input.value) > 0 && unit === "dB" ? "+" : ""}${input.value} ${unit}`;
  };
  input.addEventListener("input", show);
  bind((s) => {
    input.value = String(s[key] ?? 0);
    show();
  });
  input.id = uid("range");
  out.setAttribute("for", input.id);
  return el;
}

/** On/off switch. `read` gets the state from the settings, `patch` builds the merge patch. */
export function toggle(read: (s: Settings) => boolean, patch: (on: boolean) => Record<string, unknown>, key: string, onSync?: (on: boolean) => void): HTMLInputElement {
  const el = h("input", { type: "checkbox", role: "switch", class: "switch" });
  el.addEventListener("change", () => void save(patch(el.checked), key));
  // A checkbox answers Space only; a switch also answers Enter.
  el.addEventListener("keydown", (e) => e.key === "Enter" && (e.preventDefault(), el.click()));
  bind((s) => {
    el.checked = read(s);
    onSync?.(el.checked);
  });
  return el;
}

/**
 * Path field for an optional string setting (empty = use the default); `key` is its dotted path in the settings. Saves only on the Save button or Enter,
 * never while typing; Browse opens the Windows dialog and saves what was chosen. `row()` needs the id of the wrapper for its label.
 */
export function pathField(key: string, label: string, placeholder: string, pick: (() => Promise<string | null>) | undefined): HTMLElement {
  const id = uid("path");
  const input = h("input", { type: "text", class: "text", placeholder, spellcheck: false, autocomplete: "off", "aria-labelledby": `${id}-label`, "aria-describedby": `${id}-hint` });
  const ok = h("button", { type: "button", class: "btn sub sm", "aria-label": `Save ${label}` }, "Save");
  const browse = h("button", { type: "button", class: "btn sub" }, "Browse…");
  let edited = false;
  let flash: ReturnType<typeof setTimeout> | undefined;
  const stored = (): string => (key.split(".").reduce<any>((o, k) => o?.[k], settings()) as string | null | undefined) ?? "";
  const paint = (): void => {
    const dirty = input.value.trim() !== stored();
    ok.dataset.state = flash ? "saved" : dirty ? "dirty" : "idle";
    ok.textContent = flash ? "Saved" : "Save";
    ok.disabled = !dirty && !flash;
  };
  const commit = async (value: string): Promise<void> => {
    if (value.trim() === stored()) return;
    await save(key.split(".").reduceRight<unknown>((v, k) => ({ [k]: v }), value.trim() || null) as Record<string, unknown>, key);
    if (stored() !== value.trim()) return paint(); // refused: the row shows why, the text stays for correction
    edited = false;
    input.value = stored();
    clearTimeout(flash);
    flash = setTimeout(() => ((flash = undefined), paint()), 1500);
    paint();
  };
  input.addEventListener("input", () => ((edited = true), setError(key, null), paint())); // a new try: the old refusal no longer applies
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") void commit(input.value);
    else if (e.key === "Escape" && edited) ((edited = false), (input.value = stored()), paint());
  });
  ok.addEventListener("click", () => void commit(input.value));
  browse.addEventListener("click", async () => {
    if (!pick) return setError(key, "The folder dialog is not available in this build. Type the path instead.");
    const chosen = await pick().catch((e) => (setError(key, errText(e)), null));
    if (chosen) ((input.value = chosen), void commit(chosen));
  });
  bind(() => {
    if (!edited) input.value = stored();
    paint();
  });
  return h("div", { class: "pathfield", id, role: "group", "data-key": key }, h("div", { class: "path-in" }, input, ok), browse);
}

/** A slider whose value the caller saves (`save` on release, `live` while it moves). Shown with its unit. */
export function rangeInput(min: number, max: number, step: number, value: number, unit: string, save: (v: number) => void, live?: (v: number) => void): HTMLElement {
  const input = h("input", { type: "range", class: "range", min: String(min), max: String(max), step: String(step), value: String(value) });
  const out = h("output", { class: "val" }, `${value} ${unit}`);
  input.addEventListener("input", () => {
    out.textContent = `${input.value} ${unit}`;
    live?.(Number(input.value));
  });
  input.addEventListener("change", () => save(Number(input.value)));
  return h("div", { class: "slider" }, input, out);
}

/** A colour with a way back to the default, which is not stored: `save("")`. */
export function colourInput(stored: unknown, fallback: () => string, save: (v: string) => unknown): HTMLElement {
  const input = h("input", { type: "color", class: "color", value: typeof stored === "string" && /^#[0-9a-f]{6}$/i.test(stored) ? stored : fallback() });
  input.addEventListener("change", () => void save(input.value));
  const reset = button("Default", async () => ((input.value = fallback()), await save("")), "btn sub sm");
  return h("div", { class: "slider" }, input, reset);
}

/** A row with a path field below its text (engine folder, model file, runtime folder) and a line for what is in use: `use(text)`. */
export function pathRow(key: string, label: string, hint: string, pick: () => Promise<string | null>): Row & { use(text: string): void } {
  const r = row(label, hint, pathField(key, label.toLowerCase(), "Default", pick), key);
  const inUse = h("p", { class: "hint" });
  r.el.classList.add("stack");
  r.el.querySelector(".row-text")!.append(inUse);
  return { ...r, use: (text) => void (inUse.textContent = text) };
}
