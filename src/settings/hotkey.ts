// Hotkey field: a keycap button that records a key combination when clicked.
// Strings follow the Rust side (`global-hotkey` names): "Ctrl+Alt+Shift+Super+<Key>". The key is read by keyboard layout (keymap.ts).
import { pauseHotkeys, probeHotkey, resumeHotkeys } from "../core/ipc";
import { row, type Row, uid } from "./controls";
import { h } from "../ui/dom";
import { captureKey, type Layout, MODIFIER_KEYS, modifierNames } from "./keymap";
import { bind, save, setError, settings } from "./store";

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

/** The browser's layout map (Chromium; WebView2 has it). Read again at each recording, the layout may have changed. */
async function readLayout(): Promise<Layout | null> {
  try {
    const kb = (navigator as unknown as { keyboard?: { getLayoutMap?: () => Promise<Layout> } }).keyboard;
    return (await kb?.getLayoutMap?.()) ?? null;
  } catch {
    return null;
  }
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
  let layout: Layout | null = null;
  void readLayout().then((l) => (layout ??= l)); // ready before the first click when the window has focus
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
    void readLayout().then((l) => (layout = l));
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
    const mods = modifierNames(e);
    if (MODIFIER_KEYS.has(e.key)) return render(mods, mods.length ? undefined : "Press keys");
    const got = captureKey(e, layout);
    if ("error" in got) return onReject(got.error);
    const combo = [...mods, got.key].join("+");
    stop();
    const problem = checkHotkey(combo);
    if (problem) return onReject(problem);
    if (combo !== value) onPick(combo);
  });
  button.addEventListener("keyup", (e) => {
    if (capturing && MODIFIER_KEYS.has(e.key)) {
      const mods = modifierNames(e);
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
