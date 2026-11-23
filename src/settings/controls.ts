// Building blocks of the settings page: rows, switches, selects, sliders, text fields.
import * as ipc from "../core/ipc";
import type { Settings } from "../core/types";
import { errText, h } from "./dom";
import { bind, errorSlot, save, setError, settings } from "./store";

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
  return h("section", { class: "group" }, h("h2", {}, title), lede && h("p", { class: "lede" }, lede), ...body);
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

// TRANSITION: the core agent adds pickFolder()/pickFile() to ipc.ts (tauri-plugin-dialog). Until they exist the
// Browse button says so; then import them directly and delete this cast.
const dialogs = ipc as unknown as { pickFolder?: () => Promise<string | null>; pickFile?: (filters?: { name: string; extensions: string[] }[]) => Promise<string | null> };
export const pickFolder = dialogs.pickFolder;
export const pickFile = dialogs.pickFile;

/**
 * Path field for an optional string setting (empty = use the default). Saves only on the Save button or Enter,
 * never while typing; Browse opens the Windows dialog and saves what was chosen. `row()` needs the id of the wrapper for its label.
 */
export function pathField(key: "engine_dir" | "model_path", label: string, placeholder: string, pick: (() => Promise<string | null>) | undefined): HTMLElement {
  const id = uid("path");
  const input = h("input", { type: "text", class: "text", placeholder, spellcheck: false, autocomplete: "off", "aria-labelledby": `${id}-label`, "aria-describedby": `${id}-hint` });
  const ok = h("button", { type: "button", class: "path-ok", "aria-label": `Save ${label}` }, "Save");
  const browse = h("button", { type: "button", class: "btn sub" }, "Browse…");
  let edited = false;
  let flash: ReturnType<typeof setTimeout> | undefined;
  const stored = (): string => settings()[key] ?? "";
  const paint = (): void => {
    const dirty = input.value.trim() !== stored();
    ok.dataset.state = flash ? "saved" : dirty ? "dirty" : "idle";
    ok.textContent = flash ? "Saved" : "Save";
    ok.disabled = !dirty && !flash;
  };
  const commit = async (value: string): Promise<void> => {
    if (value.trim() === stored()) return;
    await save({ [key]: value.trim() || null }, key);
    if (stored() !== value.trim()) return paint(); // refused: the row shows why, the text stays for correction
    edited = false;
    input.value = stored();
    clearTimeout(flash);
    flash = setTimeout(() => ((flash = undefined), paint()), 1500);
    paint();
  };
  input.addEventListener("input", () => ((edited = true), paint()));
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
  return h("div", { class: "pathfield", id, role: "group" }, h("div", { class: "path-in" }, input, ok), browse);
}
