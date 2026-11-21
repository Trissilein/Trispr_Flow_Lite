// Building blocks of the settings page: rows, switches, selects, sliders, text fields.
import type { Settings } from "../core/types";
import { h } from "./dom";
import { bind, errorSlot, save } from "./store";

let counter = 0;
export const uid = (prefix: string): string => `${prefix}-${++counter}`;

export interface Row {
  el: HTMLElement;
  error(msg: string | null): void;
}

/** A labelled row: name and one-line explanation on the left, control on the right, error below. */
export function row(label: string, hint: string, control: HTMLElement, errKey?: string): Row {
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
    h("div", { class: "row-text" }, lab, h("p", { class: "hint", id: hintId }, hint)),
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

export function group(title: string, lede: string | null, ...body: HTMLElement[]): HTMLElement {
  const id = `g-${title.toLowerCase().replace(/\W+/g, "-")}`;
  return h("section", { class: "group", id }, h("h2", {}, title), lede && h("p", { class: "lede" }, lede), ...body);
}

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

export function slider(key: "preroll_ms" | "grace_ms", max: number, step: number): HTMLElement {
  const input = h("input", { type: "range", class: "range", min: "0", max: String(max), step: String(step) });
  const out = h("output", { class: "val" });
  const show = (): void => {
    out.textContent = `${input.value} ms`;
  };
  input.addEventListener("input", show);
  input.addEventListener("change", () => void save({ [key]: Number(input.value) }, key));
  bind((s) => {
    input.value = String(s[key]);
    show();
  });
  input.id = uid("range");
  out.setAttribute("for", input.id);
  return h("div", { class: "slider" }, input, out);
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

/** Text field for an optional string setting: empty means "use the default" (null). */
export function textField(key: "engine_dir" | "model_path", placeholder: string): HTMLInputElement {
  const el = h("input", { type: "text", class: "text", placeholder, spellcheck: false, autocomplete: "off" });
  let typing = false;
  el.addEventListener("input", () => (typing = true));
  el.addEventListener("change", () => {
    typing = false;
    void save({ [key]: el.value.trim() || null }, key);
  });
  bind((s) => {
    if (!typing) el.value = s[key] ?? "";
  });
  return el;
}
