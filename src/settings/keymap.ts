// Key capture without a DOM: turns one keydown into the key name that `global-hotkey` parses.
// Pure and import-free so `node --test src/settings` runs it (keymap.test.mjs).
//
// Why by layout: Windows registers a hotkey by virtual key, and the virtual key of a letter
// is the key that carries that letter on the active layout. `KeyboardEvent.code` is the
// US position instead (the key labelled Y on a German keyboard reports "KeyZ"), so the
// letter comes from the layout map (or from `key` when the map is missing).

export interface KeyInput {
  code: string;
  key: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
}

/** What `navigator.keyboard.getLayoutMap()` returns: the unshifted character of a physical key. */
export interface Layout {
  get(code: string): string | undefined;
}

export type Captured = { key: string } | { error: string };

/** Keys that carry a character; their name depends on the layout. */
const CHARACTER = /^(Key[A-Z]|Digit\d|Minus|Equal|Comma|Period|Slash|Backslash|Semicolon|Quote|Backquote|Bracket(Left|Right)|Intl(Backslash|Ro))$/;

/** Keys with a fixed virtual key, so their position name is right on every layout. */
const FIXED = new RegExp(
  "^(F([1-9]|1\\d|2[0-4])|Space|Enter|Tab|Backspace|Insert|Delete|Home|End|PageUp|PageDown|Arrow(Up|Down|Left|Right)" +
    "|Pause|PrintScreen|ScrollLock|Numpad(\\d|Add|Decimal|Divide|Multiply|Subtract|Enter))$",
);

/** The only symbol keys whose virtual key follows the character on every layout (the others, like Ö or #, do not). */
const SYMBOL: Record<string, string> = { "-": "Minus", ",": "Comma", ".": "Period", "+": "Equal", "=": "Equal" };

export const MODIFIER_KEYS = new Set(["Control", "Alt", "Shift", "Meta", "OS", "AltGraph"]);

/** AltGr arrives as Ctrl and Alt together, which is also what Windows registers for it. */
export function modifierNames(e: Pick<KeyInput, "ctrlKey" | "altKey" | "shiftKey" | "metaKey">): string[] {
  const m: string[] = [];
  if (e.ctrlKey) m.push("Ctrl");
  if (e.altKey) m.push("Alt");
  if (e.shiftKey) m.push("Shift");
  if (e.metaKey) m.push("Super");
  return m;
}

/** Name of the pressed key, or the reason it cannot be a hotkey. `layout` null: the browser has no layout map. */
export function captureKey(e: KeyInput, layout: Layout | null): Captured {
  const { code } = e;
  if (FIXED.test(code)) return { key: code };
  if (!CHARACTER.test(code)) return { error: `The key "${e.key}" cannot be used as a hotkey.` };

  const typed = layout?.get(code) ?? (e.key.length === 1 ? e.key : "");
  const ch = typed.toLowerCase();
  if (/^[a-z]$/.test(ch)) return { key: ch.toUpperCase() };
  // No Latin letter on this key: Cyrillic or Greek layouts keep the virtual key of the US position,
  // and with no layout map and AltGr held, `key` is a symbol, so the position is the best guess.
  if (/^Key[A-Z]$/.test(code) && (!layout || /\p{L}/u.test(ch))) return { key: code.slice(3) };
  if (/^Digit\d$/.test(code)) return { key: code.slice(5) };
  if (SYMBOL[ch]) return { key: SYMBOL[ch] };
  return { error: `"${(typed || e.key).toUpperCase()}" depends on the keyboard layout and cannot be used. Use a letter, digit or function key.` };
}

/** The hotkey settings; each needs its own combination. */
export const HOTKEYS = ["hotkey_ptt", "hotkey_toggle", "hotkey_paste_last"] as const;
export type HotkeyKey = (typeof HOTKEYS)[number];

/** The message when `combo` is already the combination of another hotkey, else null (Rust refuses it too). */
export function clash(combo: string, key: HotkeyKey, s: Record<HotkeyKey, string>): string | null {
  const same = HOTKEYS.some((k) => k !== key && s[k].toLowerCase() === combo.toLowerCase());
  return same ? "Every hotkey needs its own combination." : null;
}
