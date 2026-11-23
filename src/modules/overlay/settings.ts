// Settings section of the overlay module. The host (settings window) already draws the module's title and
// its on/off switch. Daily: style, opacity, show when idle, move. One closed fold for the rest: the pulse
// colour, and (only while the live transcript is on) width, size and colour of the live text.
import { getSettings, moduleCall, onAppEvent, updateSettings } from "../../core/ipc";
import type { Settings } from "../../core/types";
import { row } from "../../settings/controls";
import { button, fold, h } from "../../ui/dom";
import type { FrontendModule } from "../index";

const patch = (fields: Record<string, unknown>): Promise<unknown> => updateSettings({ modules: { overlay: fields } }).catch(() => undefined);
/** Show the overlay (move mode) so a change to the live text is seen where it lands. */
const preview = (): void => void moduleCall("overlay", "move_mode", { on: true }).catch(() => undefined);

function slider(min: number, max: number, step: number, value: number, unit: string, save: (v: number) => void, live?: (v: number) => void): HTMLElement {
  const input = h("input", { type: "range", class: "range", min: String(min), max: String(max), step: String(step), value: String(value) });
  const out = h("output", { class: "val" }, `${value} ${unit}`);
  input.addEventListener("input", () => {
    out.textContent = `${input.value} ${unit}`;
    live?.(Number(input.value));
  });
  input.addEventListener("change", () => save(Number(input.value)));
  return h("div", { class: "slider" }, input, out);
}

/** A colour with a way back to the default, which is not stored: an empty value. */
function colour(key: string, stored: unknown, fallback: () => string): HTMLElement {
  const input = h("input", { type: "color", class: "color", value: typeof stored === "string" && /^#[0-9a-f]{6}$/i.test(stored) ? stored : fallback() });
  input.addEventListener("change", () => void patch({ [key]: input.value }).then(preview));
  const reset = button(
    "Default",
    async () => {
      input.value = fallback();
      await patch({ [key]: "" });
    },
    "btn sub sm",
  );
  return h("div", { class: "slider" }, input, reset);
}

async function mountSettings(host: HTMLElement): Promise<void> {
  const settings = await getSettings();
  const cfg = settings.modules["overlay"] ?? { enabled: true };
  const num = (k: string, d: number): number => (Number(cfg[k]) > 0 ? Number(cfg[k]) : d);

  const style = h("select", { class: "select" }, h("option", { value: "card" }, "Card"), h("option", { value: "dot" }, "Dot"), h("option", { value: "bar" }, "Bar"));
  style.value = cfg["style"] === "dot" || cfg["style"] === "bar" ? cfg["style"] : "card";
  style.addEventListener("change", () => void patch({ style: style.value }));

  const showIdle = h("input", { type: "checkbox", class: "switch", role: "switch", checked: cfg["show_idle"] === true });
  showIdle.addEventListener("change", () => void patch({ show_idle: showIdle.checked }));

  // Opacity: shown live while the slider moves (move mode at that opacity), saved on release.
  const opacity = slider(20, 100, 5, num("opacity", 90), "%", (v) => void patch({ opacity: v }), (v) => void moduleCall("overlay", "preview_opacity", { opacity: v }).catch(() => undefined));
  const move = button("Move overlay", () => moduleCall("overlay", "move_mode", { on: true }));

  const accent = (): string => settings.accent_color;
  const muted = (): string => getComputedStyle(document.documentElement).getPropertyValue("--muted").trim();
  const liveRows = h(
    "div",
    {},
    row("Text width", "How much live text fits in one line.", slider(240, 800, 20, num("live_width", 360), "px", (v) => void patch({ live_width: v }).then(preview))).el,
    row("Text size", "Of the live text.", slider(11, 16, 1, num("live_size", 12), "px", (v) => void patch({ live_size: v }).then(preview))).el,
    row("Text colour", "Of the live text.", colour("live_color", cfg["live_color"], muted)).el,
  );
  const more = fold(
    { key: "overlay.more", title: "Colours and live text", note: "Pulse colour, live text width, size and colour" },
    row("Pulse colour", "Dot and bar while refining.", colour("pulse_color", cfg["pulse_color"], accent)).el,
    liveRows,
  );

  const liveOn = (s: Settings): boolean => s.modules["live_transcript"]?.enabled === true;
  liveRows.hidden = !liveOn(settings);
  host.replaceChildren(
    row("Style", "Card: a pill with a label. Dot and bar: only a meter.", style).el,
    row("Opacity", "Active state; a card stays at 60 % or more. Idle is faint.", opacity).el,
    row("Show when idle", "Keeps a small marker on screen between dictations.", showIdle).el,
    row("Move", "Drag it; it snaps to the middle. The same spot on every monitor.", move).el,
    more.el,
  );
  void onAppEvent((e) => {
    if (e.type === "settings_changed") void getSettings().then((s) => (liveRows.hidden = !liveOn(s)));
  });
}

export const overlay: FrontendModule = {
  name: "overlay",
  order: 100,
  title: "Overlay",
  description: "A small indicator that stays on top while you dictate. It never takes focus and lets clicks through.",
  mountSettings,
};
