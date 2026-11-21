// Entry of the overlay window (label "overlay"). A dumb renderer: Rust decides
// what to show (`view.rs`) and pushes it as `overlay:view`; this file only
// draws it and feeds the level meter. No timers, no animation frames: the page
// does work only when an event arrives, so a hidden overlay is silent.
import "../../core/base.css";
import "./overlay.css";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getSettings, moduleCall, onAppEvent } from "../../core/ipc";

/** Mirror of `view::View` in Rust. */
interface View {
  kind: "hidden" | "idle" | "recording" | "transcribing" | "refining" | "dropped" | "error" | "move";
  text: string;
  preview: string;
  lines: number;
  interactive: boolean;
}

const byId = <T extends HTMLElement>(id: string): T => document.getElementById(id) as T;
const pill = byId("pill");
const label = byId("label");
const meter = byId("meter");
const preview = byId("preview");

let kind: View["kind"] = "hidden";
let level = 0;

function setMeter(v: number): void {
  level = v;
  meter.style.transform = `scaleX(${v.toFixed(3)})`;
}

/** rms 0..1 to a bar: -54 dB is empty, 0 dB is full. The release is slower than the attack. */
function onLevel(rms: number): void {
  if (kind !== "recording") return;
  const db = rms > 0 ? 20 * Math.log10(rms) : -90;
  const v = Math.min(1, Math.max(0, (db + 54) / 54));
  setMeter(Math.max(v, level * 0.75));
}

function render(v: View): void {
  kind = v.kind;
  pill.hidden = v.kind === "hidden";
  pill.dataset.kind = v.kind;
  pill.toggleAttribute("data-drag", v.interactive);
  label.textContent = v.text;
  preview.textContent = v.preview;
  pill.style.setProperty("--lines", String(v.lines));
  pill.toggleAttribute("data-lines", v.lines > 0);
  // Newest text last: keep the end in view. Only runs while a card is on screen.
  if (v.lines > 0) preview.scrollTop = preview.scrollHeight;
  if (v.kind !== "recording") setMeter(0);
}

function setAccent(color: string): void {
  if (/^#[0-9a-f]{6}$/i.test(color)) document.documentElement.style.setProperty("--accent", color);
}

const loadAccent = (): void => void getSettings().then((s) => setAccent(s.accent_color)).catch(() => {});

// Drag by the pill while it is interactive (idle dot, move mode). The buttons keep their clicks.
pill.addEventListener("pointerdown", (e) => {
  if (e.button !== 0 || !pill.hasAttribute("data-drag") || (e.target as HTMLElement).closest("button")) return;
  void getCurrentWindow().startDragging();
});
byId("done").addEventListener("click", () => void moduleCall("overlay", "move_mode", { on: false }).catch(() => {}));

async function main(): Promise<void> {
  let pushed = false;
  await listen<View>("overlay:view", (e) => {
    pushed = true;
    render(e.payload);
  });
  await onAppEvent((e) => {
    if (e.type === "level") onLevel(e.rms);
    else if (e.type === "settings_changed") loadAccent();
  });
  loadAccent();
  // The window may have been told something before this page loaded.
  const v = await moduleCall<View>("overlay", "get_view").catch(() => null);
  if (v && !pushed) render(v);
}

void main();
