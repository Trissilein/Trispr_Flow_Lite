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
import { applyLook } from "../../ui/theme";
import { capFor, cardUnit, edgeWidth, frame, levelUnit, meterSize } from "./meter";

/** Mirror of `view::View` in Rust. */
interface View {
  kind: "hidden" | "idle" | "recording" | "transcribing" | "refining" | "dropped" | "error" | "held" | "pending" | "pasted" | "move";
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
  /** A sample of a setting being tuned: the meter stands still at a fixed level. */
  still: boolean;
  /** Something needs the user and the alert style is the bar flash. */
  alert: boolean;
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
const rings = [...document.querySelectorAll(".ring")];

/** Width of the edge grips of the card in move mode, px (overlay.css). */
const GRIP = 12;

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
  if (v.kind !== "recording" || view?.kind !== "recording" || v.style !== view.style || v.still !== view.still) stopMeter();
  const was = view?.kind;
  const wasAlert = view?.alert;
  view = v;
  if (v.still) level = 0.6; // drawn once below, no frame loop
  const card = v.style === "card";
  pill.hidden = !card || v.kind === "hidden";
  hal.hidden = card || v.kind === "hidden";
  const box = card ? pill : hal;
  box.dataset.kind = v.kind;
  box.toggleAttribute("data-drag", v.interactive && v.kind !== "error"); // an error takes a click, not a drag
  box.toggleAttribute("data-centred", v.centred);
  // Move mode is chrome, always opaque (the Done button, the frame, the hint); the meter inside shows the chosen opacity.
  // A variable, not `opacity` itself: overlay.css lifts a card under the pointer to full.
  box.style.setProperty("--o", v.kind === "move" ? "1" : String(v.opacity));
  box.style.setProperty("--mo", String(v.opacity));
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
    // Live text keeps its end in view: the line is laid out right to left (CSS) and the mark keeps the full stop on the right.
    note.textContent = v.kind === "recording" ? v.preview + String.fromCharCode(0x200e) : v.preview;
    const cap = capFor(v.style, screen.width, screen.height);
    hal.style.setProperty("--s", `${meterSize(v.kind, 0, v.min, v.max, cap).toFixed(1)}px`);
    hal.style.setProperty("--max", `${v.max}px`);
  }
  draw();
  pulse(v);
  // A call to action (the bar flash of the alert style, `cue.rs`): the card or meter flashes three times, once (also
  // under reduced motion: it is a short flash, not travel).
  if (v.alert && (!wasAlert || was !== v.kind)) {
    box.animate([{ filter: "brightness(1)" }, { filter: "brightness(2.4)", offset: 0.35 }, { filter: "brightness(1)" }], { duration: 420, iterations: 3 });
    (card ? pill.querySelector(".dot") : hal.querySelector(".core"))?.animate([{ transform: "scale(1)" }, { transform: "scale(2.2)", offset: 0.35 }, { transform: "scale(1)" }], { duration: 420, iterations: 3 });
  }
}

// Working states move with the Web Animations API, not CSS: it runs on the compositor (no frame loop in this
// page) and "reduce motion" does not switch it off, which base.css does to every CSS animation. Under that
// setting the pulse only fades (no travel). Only while transcribing or refining is on screen.
const calm = matchMedia("(prefers-reduced-motion: reduce)");
let pulses: Animation[] = [];
let pulseKey = "";

function pulse(v: View): void {
  const busy = v.kind === "transcribing" || v.kind === "refining";
  const key = busy ? `${v.kind}${v.style}${calm.matches}` : "";
  if (key === pulseKey) return;
  pulseKey = key;
  for (const a of pulses) a.cancel();
  pulses = [];
  if (!busy) return;
  const run = (el: Element, keyframes: Keyframe[], duration: number): void => {
    pulses.push(el.animate(keyframes, { duration, iterations: Infinity, easing: "ease-out" }));
  };
  if (v.kind === "transcribing" || v.style === "card") {
    const dot = v.style === "card" ? pill.querySelector(".dot") : hal.querySelector(".core");
    if (dot) run(dot, [{ opacity: 1 }, { opacity: 0.3 }, { opacity: 1 }], 1600);
    return;
  }
  rings.forEach((ring, i) => {
    const from = i ? 0.7 : 0.9;
    const grow = i ? [0.62, 1.02, 1.14] : [0.78, 1.12, 1.2];
    run(ring, calm.matches ? [{ opacity: from }, { opacity: 0 }] : [{ transform: `scale(${grow[0]})`, opacity: from }, { transform: `scale(${grow[1]})`, opacity: 0.14, offset: 0.65 }, { transform: `scale(${grow[2]})`, opacity: 0 }], 1150);
  });
}

/** Theme and accent of the settings, and the overlay's own look: pulse colour, live text size and colour. */
function loadLook(): void {
  void getSettings()
    .then((s) => {
      applyLook(s);
      const o = s.modules["overlay"] ?? {};
      const css = document.documentElement.style;
      const set = (name: string, value: string | null): void => (value ? css.setProperty(name, value) : void css.removeProperty(name));
      const hex = (k: string): string | null => (typeof o[k] === "string" && /^#[0-9a-f]{6}$/i.test(o[k]) ? o[k] : null);
      set("--pulse", hex("pulse_color"));
      set("--live-color", hex("live_color"));
      const size = Number(o["live_size"]);
      const width = Number(o["live_width"]);
      set("--live-w", width >= 240 && width <= 800 ? `${width}px` : null);
      set("--live-size", size >= 11 && size <= 16 ? `${size}px` : null);
    })
    .catch(() => {});
}

// Drag while the overlay is interactive (idle card dot, move mode). The buttons keep their clicks. The page holds
// the pointer and Rust moves the window to the cursor, at most once a frame (`drag` in mod.rs): Windows' own move
// and sizing loops showed only an outline when "show window contents while dragging" is off.
// The card in move mode has an edge grip on each side (CSS): pulling one sets the width, the same on both sides of
// the centre (`set_width` in mod.rs places the window around the anchor).
// One call after the other: calls fired together can arrive swapped (a short click: released before pressed).
let sent: Promise<unknown> = Promise.resolve();
const call = (method: string, args: object): void => void (sent = sent.then(() => moduleCall("overlay", method, args)).catch(() => {}));
const drag = (phase: boolean | null): void => call("drag", { phase });
let step = 0;
let edge = { side: 0, x: 0, width: 0 }; // the edge held (-1, 1; 0 = none), the pointer's screen x and the width at the start
let travel = 0;
const resize = (done: boolean): void => call("width", { width: edgeWidth(edge.width, edge.side, travel), done });
for (const el of [pill, hal]) {
  el.addEventListener("pointerdown", (e) => {
    if (e.button === 0 && view?.kind === "error") return void moduleCall("overlay", "settings").catch(() => {}); // the settings that fix it
    if (e.button !== 0 || !el.hasAttribute("data-drag") || (e.target as HTMLElement).closest("button")) return;
    const grip = view?.kind === "move" && el === pill && (e.clientX < GRIP || e.clientX >= innerWidth - GRIP);
    el.setPointerCapture(e.pointerId);
    if (grip) (edge = { side: e.clientX < GRIP ? -1 : 1, x: e.screenX, width: innerWidth }), (travel = 0);
    else drag(true);
  });
  el.addEventListener("pointermove", (e) => {
    if (!el.hasPointerCapture(e.pointerId)) return;
    travel = e.screenX - edge.x;
    if (!step) step = requestAnimationFrame(() => ((step = 0), edge.side ? resize(false) : drag(null)));
  });
  el.addEventListener("lostpointercapture", () => {
    if (edge.side) resize(true);
    else drag(false);
    edge.side = 0;
  });
}
// Right-click where the overlay takes clicks: the quick menu, native and drawn by Rust (`menu` in mod.rs).
addEventListener("contextmenu", (e) => {
  e.preventDefault();
  if (view?.interactive) void moduleCall("overlay", "menu", { x: e.clientX, y: e.clientY }).catch(() => {});
});
const endMove = (): void => void moduleCall("overlay", "move_mode", { on: false }).catch(() => {});
for (const b of document.querySelectorAll(".done")) b.addEventListener("click", endMove);

async function main(): Promise<void> {
  let pushed = false;
  await listen<View>("overlay:view", (e) => {
    pushed = true;
    render(e.payload);
  });
  await onAppEvent((e) => {
    if (e.type === "level") onLevel(e.rms);
    else if (e.type === "settings_changed") loadLook();
  });
  loadLook();
  // The window may have been told something before this page loaded.
  const v = await moduleCall<View>("overlay", "get_view").catch(() => null);
  if (v && !pushed) render(v);
}

// The same page is the move grid (window `module-overlay-grid`, mod.rs): CSS only; a click on it ends move mode.
// The window is also the screen flash of the alert style: Rust shows it over the monitor, calls `flash` (one decay
// of a tint, `cue.rs` holds the curve) and hides it. The grid lines exist only while Rust says so (`GRID_ON` in
// move mode, `GRID_OFF` when it ends); the page starts without them and a flash always clears them.
if (getCurrentWindow().label === "module-overlay-grid") {
  addEventListener("pointerdown", endMove);
  const tint = document.body.appendChild(document.createElement("div"));
  tint.id = "tint";
  const flash = (f: { ms: number; rgb: string; frames: [number, number][] }): void => {
    document.documentElement.toggleAttribute("data-grid", false);
    tint.style.background = f.rgb;
    tint.animate(f.frames.map(([offset, opacity]) => ({ offset, opacity })), { duration: f.ms });
  };
  Object.assign(window, { flash });
} else void main();
