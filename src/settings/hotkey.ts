// Hotkey field: a keycap button that records a key combination when clicked.
// Strings follow the Rust side (`global-hotkey` names): "Ctrl+Alt+Shift+Super+<Key>".
import { pauseHotkeys, probeHotkey, resumeHotkeys } from "../core/ipc";
import { row, type Row, uid } from "./controls";
import { h } from "./dom";
import { bind, save, setError, settings } from "./store";

const MODIFIER_KEYS = new Set(["Control", "Alt", "Shift", "Meta", "AltGraph"]);

/** `KeyboardEvent.code` -> key name that `global-hotkey` parses. */
function keyName(code: string): string | null {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit\d$/.test(code)) return code.slice(5);
  if (/^F([1-9]|1\d|2[0-4])$/.test(code)) return code;
  if (/^(Numpad|Arrow|Page)\w+$/.test(code)) return code;
  const named = [
    "Space", "Enter", "Backspace", "Insert", "Delete", "Home", "End", "Minus", "Equal", "Comma",
    "Period", "Slash", "Backslash", "Semicolon", "Quote", "Backquote", "BracketLeft", "BracketRight",
  ];
  return named.includes(code) ? code : null;
}

function modifiers(e: KeyboardEvent): string[] {
  const m: string[] = [];
  if (e.ctrlKey) m.push("Ctrl");
  if (e.altKey) m.push("Alt");
  if (e.shiftKey) m.push("Shift");
  if (e.metaKey) m.push("Super");
  return m;
}

/** Client-side check; the server validates again and its error wins. */
export function checkHotkey(combo: string): string | null {
  const parts = combo.split("+");
  const key = parts[parts.length - 1];
  const isFKey = /^F\d+$/.test(key);
  if (!isFKey && !parts.some((p) => p === "Ctrl" || p === "Alt" || p === "Super")) {
    return "Add Ctrl, Alt or Win, otherwise the key would stop working for typing.";
  }
  return null;
}

export interface HotkeyField {
  button: HTMLButtonElement;
  show(value: string): void;
}

/** `onPick` gets a combination that passed the client check (the caller probes and saves it, the field then shows the stored value via `show`).
 * `onCapture(true)` fires when recording starts, `onCapture(false)` however it ends (key, Esc, blur). */
export function hotkeyField(
  id: string,
  onPick: (combo: string) => void,
  onReject: (msg: string) => void,
  onCapture: (on: boolean) => void,
): HotkeyField {
  let value = "";
  let capturing = false;
  const button = h("button", { type: "button", id, class: "keys" });

  const render = (parts: string[], hint?: string): void => {
    button.replaceChildren();
    if (hint) button.append(h("span", { class: "keys-hint" }, hint));
    parts.forEach((p) => button.append(h("kbd", {}, p)));
  };
  const show = (v: string): void => {
    value = v;
    if (!capturing) render(v ? v.split("+") : [], v ? undefined : "Not set");
  };
  const stop = (): void => {
    capturing = false;
    onCapture(false);
    button.classList.remove("recording");
    render(value.split("+"));
  };

  button.addEventListener("click", () => {
    if (capturing) return;
    capturing = true;
    onCapture(true);
    onReject("");
    button.classList.add("recording");
    render([], "Press keys");
  });
  button.addEventListener("blur", () => capturing && stop());
  button.addEventListener("keydown", (e) => {
    if (!capturing) return;
    if (e.key === "Tab" && !e.ctrlKey && !e.altKey && !e.metaKey) return; // let focus move away, blur cancels
    e.preventDefault();
    if (e.key === "Escape") return stop();
    const mods = modifiers(e);
    if (MODIFIER_KEYS.has(e.key)) return render(mods, mods.length ? undefined : "Press keys");
    const key = keyName(e.code);
    if (!key) return onReject(`The key "${e.key}" cannot be used as a hotkey.`);
    const combo = [...mods, key].join("+");
    stop();
    const problem = checkHotkey(combo);
    if (problem) return onReject(problem);
    if (combo !== value) onPick(combo);
  });
  button.addEventListener("keyup", (e) => {
    if (capturing && MODIFIER_KEYS.has(e.key)) {
      const mods = modifiers(e);
      render(mods, mods.length ? undefined : "Press keys");
    }
  });

  return { button, show };
}

/** A settings row for one hotkey: records, probes, saves. Pass the same key twice and both rows follow the setting. */
export function hotkeyRow(key: "hotkey_ptt" | "hotkey_toggle", label: string, hint: string): Row {
  const other = key === "hotkey_ptt" ? "hotkey_toggle" : "hotkey_ptt";
  const f = hotkeyField(
    uid("hotkey"),
    async (combo) => {
      setError(key, null);
      setError(other, null);
      if (combo === settings()[other]) return setError(key, "Push-to-talk and toggle need different hotkeys.");
      if (!(await probeHotkey(combo).catch(() => true))) return setError(key, `${combo} is in use by another app.`);
      await save({ [key]: combo }, key);
    },
    (msg) => setError(key, msg),
    // Hotkeys are off while a combination is recorded, so pressing a current one is recorded, not run.
    (on) => void (on ? pauseHotkeys() : resumeHotkeys()).catch(() => undefined),
  );
  bind((s) => f.show(s[key]));
  return row(label, hint, f.button, key);
}
