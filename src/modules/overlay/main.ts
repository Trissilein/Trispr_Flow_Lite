// Entry of the overlay window (label "overlay"). A dumb renderer: Rust decides
// what to show (`view.rs`) and pushes it as `overlay:view`; this file only
// draws it and feeds the level meter. No timers, no animation frames: the page
// does work only when an event arrives, so a hidden overlay is silent.
import "../../core/base.css";
import "./overlay.css";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getSettings, moduleCall, onAppEvent } from "../../core/ipc";
import { capFor, cardUnit, levelUnit, meterSize, smooth } from "./meter";

/** Mirror of `view::View` in Rust. */
interface View {
  kind: "hidden" | "idle" | "recording" | "transcribing" | "refining" | "dropped" | "error" | "move";
  style: "card" | "dot" | "bar";
  text: string;
  preview: string;
  lines: number;
  interactive: boolean;
  /** Dot and bar: size range in px. */
  min: number;
  max: number;
}

const byId = <T extends HTMLElement>(id: string): T => document.getElementById(id) as T;
const pill = byId("pill");
const label = byId("label");
const meter = byId("meter");
const preview = byId("preview");
const hal = byId("hal");
const core = byId("core");
const note = byId("note");

let view: View | null = null;
let level = 0;
/** Time of the last level event of this take; 0 = none yet. */
let lastLevelAt = 0;

/** The meter at the current level: the card's bar, or the size of the dot or bar. */
function draw(): void {
  if (!view) return;
  if (view.style === "card") meter.style.transform = `scaleX(${level.toFixed(3)})`;
  else {
    const cap = capFor(view.style, screen.width, screen.height); // the monitor the window is on now
    core.style.setProperty("--s", `${meterSize(view.kind, level, view.min, view.max, cap).toFixed(1)}px`);
  }
}

function onLevel(rms: number): void {
  if (view?.kind !== "recording") return;
  const now = performance.now();
  const target = view.style === "card" ? cardUnit(rms) : levelUnit(rms);
  level = lastLevelAt ? smooth(level, target, Math.min(250, now - lastLevelAt)) : target;
  lastLevelAt = now;
  draw();
}

function render(v: View): void {
  // The level survives a new view of the same take (text appeared), or the meter would twitch.
  if (v.kind !== "recording" || view?.kind !== "recording") level = lastLevelAt = 0;
  view = v;
  const card = v.style === "card";
  pill.hidden = !card || v.kind === "hidden";
  hal.hidden = card || v.kind === "hidden";
  if (card) {
    pill.dataset.kind = v.kind;
    pill.toggleAttribute("data-drag", v.interactive);
    label.textContent = v.text;
    preview.textContent = v.preview;
    pill.style.setProperty("--lines", String(v.lines));
    pill.toggleAttribute("data-lines", v.lines > 0);
    // Newest text last: keep the end in view. Only runs while a card is on screen.
    if (v.lines > 0) preview.scrollTop = preview.scrollHeight;
  } else {
    hal.dataset.kind = v.kind;
    hal.dataset.style = v.style;
    hal.toggleAttribute("data-drag", v.interactive);
    hal.toggleAttribute("data-note", v.lines > 0);
    hal.setAttribute("aria-label", v.text);
    note.textContent = v.preview;
  }
  draw();
}

function setAccent(color: string): void {
  if (/^#[0-9a-f]{6}$/i.test(color)) document.documentElement.style.setProperty("--accent", color);
}

const loadAccent = (): void => void getSettings().then((s) => setAccent(s.accent_color)).catch(() => {});

// Drag while the overlay is interactive (idle card dot, move mode). The buttons keep their clicks.
for (const el of [pill, hal]) {
  el.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || !el.hasAttribute("data-drag") || (e.target as HTMLElement).closest("button")) return;
    void getCurrentWindow().startDragging();
  });
}
for (const b of document.querySelectorAll(".done")) {
  b.addEventListener("click", () => void moduleCall("overlay", "move_mode", { on: false }).catch(() => {}));
}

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
