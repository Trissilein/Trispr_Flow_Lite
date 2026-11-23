// Entry of the overlay window (label "overlay"). A dumb renderer: Rust decides
// what to show (`view.rs`) and pushes it as `overlay:view`; this file only
// draws it and feeds the level meter. No timers. Animation frames only while a
// take records and the meter is still moving towards its last level: a hidden
// overlay, an idle one and a silent take cost nothing.
//
// The meter moves by `transform` on every frame (rAF), smoothed between the level
// events. It ignores "reduce motion" on purpose: it shows data (your voice), and
// with CSS transitions switched off by that setting it jumped once per event (R4).
import "../../core/base.css";
import "./overlay.css";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getSettings, moduleCall, onAppEvent } from "../../core/ipc";
import { capFor, cardUnit, frame, levelUnit, meterSize } from "./meter";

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
  opacity: number;
  centred: boolean;
}

const byId = <T extends HTMLElement>(id: string): T => document.getElementById(id) as T;
const pill = byId("pill");
const label = byId("label");
const meter = byId("meter");
const preview = byId("preview");
const hal = byId("hal");
const note = byId("note");
const live = byId("live");
const capl = byId("capl");
const capr = byId("capr");

let view: View | null = null;
/** Shown level and the one the last event asked for, 0..1. */
let level = 0;
let target = 0;
let lastFrame = 0;
let raf = 0;

/** The recording meter at `level`: the card's bar, or the dot or bar scaled from its largest size. */
function draw(): void {
  if (view?.kind !== "recording") return;
  if (view.style === "card") {
    meter.style.transform = `scaleX(${level.toFixed(4)})`;
    return;
  }
  const cap = capFor(view.style, screen.width, screen.height); // the monitor the window is on now
  const s = meterSize("recording", level, view.min, view.max, cap);
  if (view.style === "dot") {
    live.style.transform = `scale(${(s / view.max).toFixed(4)})`;
  } else {
    const end = s / 2 - 4; // centre of each 8 px end cap
    live.style.transform = `scaleX(${((s - 8) / view.max).toFixed(4)})`;
    capl.style.transform = `translateX(${(-end).toFixed(1)}px)`;
    capr.style.transform = `translateX(${end.toFixed(1)}px)`;
  }
}

function tick(now: number): void {
  raf = 0;
  if (view?.kind !== "recording") return;
  const [next, more] = frame(level, target, now - lastFrame);
  level = next;
  lastFrame = now;
  draw();
  if (more) raf = requestAnimationFrame(tick);
}

function onLevel(rms: number): void {
  if (view?.kind !== "recording") return;
  target = view.style === "card" ? cardUnit(rms) : levelUnit(rms);
  if (!raf && target !== level) {
    lastFrame = performance.now();
    raf = requestAnimationFrame(tick);
  }
}

function stopMeter(): void {
  if (raf) cancelAnimationFrame(raf);
  raf = 0;
  level = target = 0;
}

function render(v: View): void {
  // The level survives a new view of the same take (text appeared), or the meter would twitch.
  if (v.kind !== "recording" || view?.kind !== "recording" || v.style !== view.style) stopMeter();
  view = v;
  const card = v.style === "card";
  pill.hidden = !card || v.kind === "hidden";
  hal.hidden = card || v.kind === "hidden";
  const box = card ? pill : hal;
  box.dataset.kind = v.kind;
  box.toggleAttribute("data-drag", v.interactive);
  box.toggleAttribute("data-centred", v.centred);
  box.style.opacity = String(v.opacity);
  if (card) {
    label.textContent = v.text;
    preview.textContent = v.preview;
    pill.style.setProperty("--lines", String(v.lines));
    pill.toggleAttribute("data-lines", v.lines > 0);
    // Newest text last: keep the end in view. Only runs while a card is on screen.
    if (v.lines > 0) preview.scrollTop = preview.scrollHeight;
  } else {
    hal.dataset.style = v.style;
    hal.toggleAttribute("data-note", v.lines > 0);
    hal.setAttribute("aria-label", v.text);
    note.textContent = v.preview;
    const cap = capFor(v.style, screen.width, screen.height);
    hal.style.setProperty("--s", `${meterSize(v.kind, 0, v.min, v.max, cap).toFixed(1)}px`);
    hal.style.setProperty("--max", `${v.max}px`);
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
