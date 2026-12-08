// Run: node --test src/settings   (Node 24 strips the types of keymap.ts itself)
import { test } from "node:test";
import assert from "node:assert/strict";
import { captureKey, clash, modifierNames } from "./keymap.ts";

// Unshifted characters per physical key (US position names), as getLayoutMap() reports them.
const US = { KeyY: "y", KeyZ: "z", KeyQ: "q", Digit1: "1", Minus: "-", Equal: "=", Comma: ",", Period: ".", Semicolon: ";", BracketLeft: "[", Slash: "/" };
const DE = { KeyY: "z", KeyZ: "y", KeyQ: "q", Digit1: "1", Minus: "ß", Equal: "´", Comma: ",", Period: ".", Semicolon: "ö", BracketLeft: "ü", Slash: "-", BracketRight: "+", Quote: "ä", IntlBackslash: "<" };
const FR = { KeyQ: "a", KeyA: "q", Semicolon: "m", KeyM: ",", Digit1: "&" };
const RU = { KeyY: "н", KeyZ: "я" };
const map = (o) => ({ get: (c) => o[c] });
const ev = (code, key, mods = {}) => ({ code, key, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...mods });

test("QWERTY: the letter on the key", () => {
  assert.deepEqual(captureKey(ev("KeyY", "y"), map(US)), { key: "Y" });
  assert.deepEqual(captureKey(ev("KeyZ", "z"), map(US)), { key: "Z" });
});

test("QWERTZ: the key labelled Y is Y (it reports code KeyZ)", () => {
  assert.deepEqual(captureKey(ev("KeyZ", "y"), map(DE)), { key: "Y" });
  assert.deepEqual(captureKey(ev("KeyY", "z"), map(DE)), { key: "Z" });
});

test("QWERTZ: layout map wins over a key changed by AltGr or Shift", () => {
  // AltGr+Q types "@" on a German keyboard, Ctrl+Alt arrives as both flags.
  assert.deepEqual(captureKey(ev("KeyQ", "@", { ctrlKey: true, altKey: true }), map(DE)), { key: "Q" });
  assert.deepEqual(captureKey(ev("KeyZ", "Y", { shiftKey: true }), map(DE)), { key: "Y" });
});

test("no layout map: falls back to the typed letter, then to the position", () => {
  assert.deepEqual(captureKey(ev("KeyZ", "y"), null), { key: "Y" });
  assert.deepEqual(captureKey(ev("KeyZ", "Y", { shiftKey: true }), null), { key: "Y" });
  assert.deepEqual(captureKey(ev("KeyQ", "@", { ctrlKey: true, altKey: true }), null), { key: "Q" });
});

test("AZERTY and Cyrillic layouts", () => {
  assert.deepEqual(captureKey(ev("KeyQ", "a"), map(FR)), { key: "A" });
  assert.deepEqual(captureKey(ev("Semicolon", "m"), map(FR)), { key: "M" }); // letter on a non-letter position
  assert.deepEqual(captureKey(ev("KeyY", "н"), map(RU)), { key: "Y" }); // no Latin letter: the position stands
});

test("digits follow the position, also where the layout types a symbol", () => {
  assert.deepEqual(captureKey(ev("Digit1", "1"), map(DE)), { key: "1" });
  assert.deepEqual(captureKey(ev("Digit1", "&"), map(FR)), { key: "1" });
});

test("symbol keys: only those with a fixed virtual key; umlauts are refused", () => {
  assert.deepEqual(captureKey(ev("Slash", "-"), map(DE)), { key: "Minus" }); // the German minus sits at the US slash
  assert.deepEqual(captureKey(ev("BracketRight", "+"), map(DE)), { key: "Equal" });
  assert.deepEqual(captureKey(ev("Minus", "-"), map(US)), { key: "Minus" });
  assert.deepEqual(captureKey(ev("Comma", ","), map(DE)), { key: "Comma" });
  assert.deepEqual(captureKey(ev("Period", "."), map(DE)), { key: "Period" });
  assert.ok("error" in captureKey(ev("Minus", "ß"), map(DE))); // the German ß key is not the minus key
  assert.ok("error" in captureKey(ev("IntlBackslash", "<"), map(DE)));
  assert.ok("error" in captureKey(ev("Semicolon", "ö"), map(DE)));
  assert.ok("error" in captureKey(ev("BracketLeft", "ü"), map(DE)));
  assert.ok("error" in captureKey(ev("Quote", "ä"), map(DE)));
  assert.ok("error" in captureKey(ev("Semicolon", ";"), map(US)));
});

test("named keys, function keys and the number pad", () => {
  for (const code of ["F1", "F12", "F13", "F24", "Space", "Enter", "Backspace", "Insert", "Delete", "Home", "End", "PageUp", "PageDown", "ArrowUp", "Numpad0", "Numpad9", "NumpadAdd", "NumpadEnter", "Pause", "PrintScreen"]) {
    assert.deepEqual(captureKey(ev(code, "x"), map(DE)), { key: code }, code);
  }
});

test("keys global-hotkey cannot register are refused", () => {
  for (const code of ["F25", "NumpadEqual", "NumpadComma", "CapsLock", "NumLock", "ContextMenu", "MediaPlayPause", "Escape", "ShiftLeft"]) {
    assert.ok("error" in captureKey(ev(code, "x"), map(DE)), code);
  }
});

test("every key name the capture can return is one global-hotkey knows", () => {
  // Names from global-hotkey 0.8.0 `parse_key`, upper-cased; the Rust side parses them case-insensitively.
  const known = new Set("A B C D E F G H I J K L M N O P Q R S T U V W X Y Z 0 1 2 3 4 5 6 7 8 9 MINUS EQUAL COMMA PERIOD SPACE ENTER TAB BACKSPACE INSERT DELETE HOME END PAGEUP PAGEDOWN ARROWUP ARROWDOWN ARROWLEFT ARROWRIGHT PAUSE PRINTSCREEN SCROLLLOCK NUMPAD0 NUMPAD1 NUMPAD2 NUMPAD3 NUMPAD4 NUMPAD5 NUMPAD6 NUMPAD7 NUMPAD8 NUMPAD9 NUMPADADD NUMPADDECIMAL NUMPADDIVIDE NUMPADMULTIPLY NUMPADSUBTRACT NUMPADENTER".split(" "));
  for (let i = 1; i <= 24; i++) known.add(`F${i}`);
  const codes = [...Object.keys(DE), ...Object.keys(FR), "KeyA", "Digit0", "Slash", "Backslash", "Backquote", "BracketRight", "Numpad5", "NumpadAdd", "F24", "ArrowLeft", "Pause", "ScrollLock"];
  for (const layout of [US, DE, FR, RU]) {
    for (const code of codes) {
      const r = captureKey(ev(code, layout[code] ?? "x"), map(layout));
      if ("key" in r) assert.ok(known.has(r.key.toUpperCase()), `${code} -> ${r.key}`);
    }
  }
});

test("modifier names", () => {
  assert.deepEqual(modifierNames(ev("KeyY", "y", { ctrlKey: true, altKey: true, shiftKey: true, metaKey: true })), ["Ctrl", "Alt", "Shift", "Super"]);
  assert.deepEqual(modifierNames(ev("KeyY", "y")), []);
});

test("the paste hotkey must differ from the other two, in any letter case", () => {
  const s = { hotkey_ptt: "Ctrl+Alt+D", hotkey_toggle: "Ctrl+Alt+Shift+D", hotkey_paste_last: "Ctrl+Alt+V" };
  assert.equal(clash("ctrl+alt+d", "hotkey_paste_last", s), "Every hotkey needs its own combination.");
  assert.equal(clash("Ctrl+Alt+Shift+D", "hotkey_paste_last", s), "Every hotkey needs its own combination.");
  assert.equal(clash("Ctrl+Alt+V", "hotkey_paste_last", s), null, "its own current value is no clash");
  assert.equal(clash("F9", "hotkey_ptt", s), null);
});
