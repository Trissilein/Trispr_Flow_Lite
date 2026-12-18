// Settings section of the overlay module, shown as "Feedback" (eye and ear). The host (settings window) already draws the
// module's title and its on/off switch. Three folds: Look (style, opacity, show when idle, move, colours), Alerts (alert
// style, the screen flash's colour and duration) and Tone (the recording beep: switch, volume, pitch, length).
// The live text options sit in the Live transcript fold.
import { getSettings, moduleCall, onAppEvent, updateSettings } from "../../core/ipc";
import { colourInput, rangeInput, row } from "../../settings/controls";
import { button, fold, h, linkTo } from "../../ui/dom";
import type { FrontendModule } from "../index";

const patch = (fields: Record<string, unknown>): Promise<unknown> => updateSettings({ modules: { overlay: fields } }).catch(() => undefined);
/** Show the pulse for a moment, so the new colour is seen where it lands (not the move mode). */
const preview = (): void => void moduleCall("overlay", "preview", { what: "pulse" }).catch(() => undefined);

async function mountSettings(host: HTMLElement): Promise<void> {
  const settings = await getSettings();
  const cfg = settings.modules["overlay"] ?? { enabled: true };
  const num = (k: string, d: number): number => (Number(cfg[k]) > 0 ? Number(cfg[k]) : d);

  const style = h("select", { class: "select" }, h("option", { value: "card" }, "Card"), h("option", { value: "dot" }, "Dot"), h("option", { value: "bar" }, "Bar"));
  style.value = cfg["style"] === "dot" || cfg["style"] === "bar" ? cfg["style"] : "card";
  style.addEventListener("change", () => void patch({ style: style.value }));

  const alertStyles: [string, string][] = [["off", "Off"], ["bar", "Bar flash"], ["sound", "Sound"], ["screen", "Screen flash"], ["screen_sound", "Screen flash and sound"]];
  const alert = h("select", { class: "select" }, ...alertStyles.map(([value, text]) => h("option", { value }, text)));
  alert.value = alertStyles.some(([value]) => value === cfg["alert"]) ? String(cfg["alert"]) : "bar";
  // Chosen: give it once, so the sound is heard and the flash seen.
  const sample = (fields: Record<string, unknown>): Promise<unknown> => patch(fields).then(() => moduleCall("overlay", "preview", { what: "alert" })).catch(() => undefined);
  alert.addEventListener("change", () => void sample({ alert: alert.value }).then(sync));

  // The screen flash's own options; they matter only while the alert style shows the screen flash.
  const lengths = [100, 150, 250, 400, 600];
  const length = h("select", { class: "select" }, ...lengths.map((ms) => h("option", { value: String(ms) }, `${ms} ms`)));
  length.value = lengths.includes(Number(cfg["flash_ms"])) ? String(cfg["flash_ms"]) : "150";
  length.addEventListener("change", () => void sample({ flash_ms: Number(length.value) }).then(sync));
  let tinted = typeof cfg["flash_color"] === "string" && /^#[0-9a-f]{6}$/i.test(cfg["flash_color"]);
  const colour = colourInput(cfg["flash_color"], () => "#ffb030", (v) => ((tinted = !!v), sample({ flash_color: v }).then(sync)));
  const flashRows = [row("Flash colour", "Colour of the screen flash.", colour).el, row("Flash duration", "How long the flash lasts.", length).el];
  const alerts = fold({ key: "overlay.alerts", title: "Alerts", note: "" });
  function sync(): void {
    const on = alert.value.startsWith("screen");
    for (const el of flashRows) for (const c of el.querySelectorAll<HTMLInputElement>("input, select, button.btn")) c.disabled = !on;
    alerts.setNote(on ? `Screen flash, ${length.value} ms${tinted ? ", own colour" : ""}` : alertStyles.find(([v]) => v === alert.value)?.[1] ?? "");
  }

  const showIdle = h("input", { type: "checkbox", class: "switch", role: "switch", checked: cfg["show_idle"] === true });
  showIdle.addEventListener("change", () => void patch({ show_idle: showIdle.checked }));

  // Tone: each change plays the sample with the saved values.
  const beep = (fields: Record<string, unknown>): Promise<unknown> => patch(fields).then(() => moduleCall("overlay", "preview", { what: "tone" })).catch(() => undefined);
  const tone = h("input", { type: "checkbox", class: "switch", role: "switch", checked: cfg["tone"] !== false });
  const pitch = h("select", { class: "select" }, h("option", { value: "low" }, "Low"), h("option", { value: "mid" }, "Mid"), h("option", { value: "high" }, "High"));
  pitch.value = cfg["tone_pitch"] === "low" || cfg["tone_pitch"] === "high" ? cfg["tone_pitch"] : "mid";
  pitch.addEventListener("change", () => void beep({ tone_pitch: pitch.value }));
  const toneRows = [
    row("Volume", "How loud the beep is.", rangeInput(10, 100, 5, num("tone_volume", 30), "%", (v) => void beep({ tone_volume: v }))).el,
    row("Pitch", "How high the beep sounds.", pitch).el,
    row("Length", "How long the beep lasts.", rangeInput(60, 250, 10, num("tone_ms", 100), "ms", (v) => void beep({ tone_ms: v }))).el,
  ];
  const toneFold = fold({ key: "overlay.tone", title: "Tone", note: "" }, row("Recording tone", "A short beep when a take starts and ends.", tone).el, ...toneRows);
  const toneSync = (): void => {
    for (const el of toneRows) for (const c of el.querySelectorAll<HTMLInputElement>("input, select")) c.disabled = !tone.checked;
    toneFold.setNote(tone.checked ? "On" : "Off");
  };
  tone.addEventListener("change", () => {
    toneSync();
    void patch({ tone: tone.checked }).then(() => tone.checked && moduleCall("overlay", "preview", { what: "tone" })).catch(() => undefined);
  });
  toneSync();

  // Opacity: shown live while the slider moves (the overlay at that opacity), saved on release.
  const opacity = rangeInput(20, 100, 5, num("opacity", 90), "%", (v) => void patch({ opacity: v }), (v) => void moduleCall("overlay", "preview", { opacity: v }).catch(() => undefined));
  const move = button("Move overlay", () => moduleCall("overlay", "move_mode", { on: true }));

  // The accent is one setting for the whole app; here it is shown, not edited.
  const accent = h("input", { type: "color", class: "color", value: settings.accent_color, disabled: true, "aria-label": "Accent colour" });
  void onAppEvent((e) => e.type === "settings_changed" && void getSettings().then((s) => (accent.value = s.accent_color)));
  const pulse = row("Pulse colour", "Dot and bar while refining.", colourInput(cfg["pulse_color"], () => settings.accent_color, (v) => patch({ pulse_color: v }).then(() => v && preview()))).el;
  const accentRow = row("Accent", "Meter and marker colour, shared with the whole app.", h("div", { class: "slider" }, accent, linkTo("Change in Appearance", "appearance"))).el;

  const look = fold(
    { key: "overlay.look", title: "Look", note: "Style, opacity, position, colours", open: true },
    row("Style", "Card: a pill with a label. Dot and bar: only a meter.", style).el,
    row("Opacity", "A card stays at 60 % or more while active; idle, about half.", opacity).el,
    row("Show when idle", "Keeps a small marker on screen between dictations.", showIdle).el,
    row("Move", "Drag it; a card's edges set its width. Snaps to the middle.", move).el,
    pulse,
    accentRow,
  );
  alerts.details.querySelector(".fold-body")?.append(row("Alert style", "How you are alerted when something may need your action.", alert).el, ...flashRows);
  sync();

  host.replaceChildren(look.el, alerts.el, toneFold.el);
}

export const overlay: FrontendModule = {
  name: "overlay",
  order: 40,
  category: "Dictation",
  title: "Feedback",
  description: "A small indicator that stays on top while you dictate. It never takes focus and lets clicks through.",
  mountSettings,
};
