// Settings section of the overlay module. The host (settings window) already draws the module's title and
// its on/off switch. Daily: style, opacity, show when idle, move, alert style. A closed fold "Flash options" (colour, duration of the screen flash). One closed fold "Colours": the pulse colour
// and the accent (read-only here, set under Appearance). The live text options sit in the Live transcript fold.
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

  // The screen flash's own options, in a closed fold; they matter only while the alert style shows the screen flash.
  const lengths = [100, 150, 250, 400, 600];
  const length = h("select", { class: "select" }, ...lengths.map((ms) => h("option", { value: String(ms) }, `${ms} ms`)));
  length.value = lengths.includes(Number(cfg["flash_ms"])) ? String(cfg["flash_ms"]) : "150";
  length.addEventListener("change", () => void sample({ flash_ms: Number(length.value) }).then(sync));
  let tinted = typeof cfg["flash_color"] === "string" && /^#[0-9a-f]{6}$/i.test(cfg["flash_color"]);
  const colour = colourInput(cfg["flash_color"], () => "#ffb030", (v) => ((tinted = !!v), sample({ flash_color: v }).then(sync)));
  const flash = fold(
    { key: "overlay.flash", title: "Flash options", note: "" },
    row("Flash colour", "Colour of the screen flash.", colour).el,
    row("Flash duration", "How long the flash lasts.", length).el,
  );
  function sync(): void {
    const on = alert.value.startsWith("screen");
    for (const el of flash.el.querySelectorAll<HTMLInputElement>("input, select, button.btn")) el.disabled = !on;
    flash.setNote(on ? `Screen flash, ${length.value} ms${tinted ? ", own colour" : ""}` : "Only for the screen flash styles");
  }
  sync();

  const showIdle = h("input", { type: "checkbox", class: "switch", role: "switch", checked: cfg["show_idle"] === true });
  showIdle.addEventListener("change", () => void patch({ show_idle: showIdle.checked }));

  const tone = h("input", { type: "checkbox", class: "switch", role: "switch", checked: cfg["tone"] !== false });
  tone.addEventListener("change", () => void patch({ tone: tone.checked }).then(() => tone.checked && moduleCall("overlay", "preview", { what: "tone" })).catch(() => undefined));

  // Opacity: shown live while the slider moves (the overlay at that opacity), saved on release.
  const opacity = rangeInput(20, 100, 5, num("opacity", 90), "%", (v) => void patch({ opacity: v }), (v) => void moduleCall("overlay", "preview", { opacity: v }).catch(() => undefined));
  const move = button("Move overlay", () => moduleCall("overlay", "move_mode", { on: true }));

  // The accent is one setting for the whole app; here it is shown, not edited.
  const accent = h("input", { type: "color", class: "color", value: settings.accent_color, disabled: true, "aria-label": "Accent colour" });
  void onAppEvent((e) => e.type === "settings_changed" && void getSettings().then((s) => (accent.value = s.accent_color)));
  const colours = fold(
    { key: "overlay.colours", title: "Colours", note: "Pulse while refining; the accent" },
    row("Pulse colour", "Dot and bar while refining.", colourInput(cfg["pulse_color"], () => settings.accent_color, (v) => patch({ pulse_color: v }).then(() => v && preview()))).el,
    row("Accent", "Meter and marker colour, shared with the whole app.", h("div", { class: "slider" }, accent, linkTo("Change in Appearance", "appearance"))).el,
  );

  host.replaceChildren(
    row("Style", "Card: a pill with a label. Dot and bar: only a meter.", style).el,
    row("Opacity", "A card stays at 60 % or more while active; idle, about half.", opacity).el,
    row("Show when idle", "Keeps a small marker on screen between dictations.", showIdle).el,
    row("Move", "Drag it; a card's edges set its width. Snaps to the middle.", move).el,
    row("Alert style", "How you are alerted when something may need your action.", alert).el,
    row("Recording tone", "A short beep when a take starts and ends.", tone).el,
    flash.el,
    colours.el,
  );
}

export const overlay: FrontendModule = {
  name: "overlay",
  order: 100,
  title: "Overlay",
  description: "A small indicator that stays on top while you dictate. It never takes focus and lets clicks through.",
  mountSettings,
};
