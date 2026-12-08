// Microphone pieces that appear twice (microphone section and first-run card):
// level bars and the device select with its "silence" warning. One shared state.
import { getStatus, listInputDevicesDetailed, micTestStart, micTestStop } from "../core/ipc";
import type { InputDevice } from "../core/types";
import { h, meter } from "../ui/dom";
import { fillSelect, row, type Row, uid } from "./controls";
import { bind, save, setError, settings } from "./store";

const SILENT = "This device delivers silence. Pick another one.";

// ---- level bars: every bar made here follows the `level` events
const bars: ((rms: number | null) => void)[] = [];

export function levelMeter(cls = "meter", onPeak?: () => void): HTMLElement {
  const m = meter(cls);
  // 0.01 rms (-40 dB) is a third of the bar: speech, not room noise.
  bars.push((rms) => (m.feed(rms), rms !== null && rms > 0.01 && onPeak?.()));
  return m.el;
}

/** `rms` of a `level` event, or null to reset every bar. */
export const feedLevel = (rms: number | null): void => bars.forEach((feed) => feed(rms));

// ---- devices
let devices: InputDevice[] = [];
let silent = false;
const selects: HTMLSelectElement[] = [];

function fill(sel: HTMLSelectElement): void {
  const saved = settings().input_device ?? "";
  const names = devices.map((d) => d.name);
  const match = names.find((n) => n.toLowerCase().includes(saved.toLowerCase())) ?? saved;
  const std = devices.find((d) => d.is_default)?.name;
  const options: [string, string][] = [["", std ? `Windows default (${std})` : "Windows default"], ...names.map((n): [string, string] => [n, n])];
  fillSelect(sel, options, saved ? match : "", (v) => `${v} (not connected)`);
  sel.title = sel.selectedOptions[0]?.textContent ?? "";
}

/** Read devices and the silence flag again. Called on window focus and state changes, never on a timer. */
export async function refreshMic(): Promise<void> {
  devices = await listInputDevicesDetailed().catch(() => devices);
  selects.forEach(fill);
  const quiet = await getStatus().then((s) => s.microphone.silent, () => silent);
  if (quiet !== silent) setError("input_device", (silent = quiet) ? SILENT : null);
}

window.addEventListener("focus", () => void refreshMic());

// Microphone test: the bars move without a held key while this window has
// the focus. Rust stops it when the window closes.
window.addEventListener("focus", () => void micTestStart().catch(() => undefined));
window.addEventListener("blur", () => void micTestStop().catch(() => undefined));
if (document.hasFocus()) void micTestStart().catch(() => undefined);

export function deviceRow(): Row {
  const sel = h("select", { class: "select", id: uid("device") });
  selects.push(sel);
  sel.addEventListener("change", () => void save({ input_device: sel.value || null }, "input_device"));
  bind(() => fill(sel));
  // A row built later starts with the silence state the others already show.
  const r = row("Input device", "The microphone to record from.", sel, "input_device");
  if (silent) r.error(SILENT);
  void refreshMic();
  return r;
}
