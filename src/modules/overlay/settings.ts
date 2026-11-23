// Settings section of the overlay module. The host (settings window) already
// draws the module's title and its on/off switch; this adds what is specific:
// style, opacity, show when idle, move. Markup uses the settings page's row
// classes (`row`, `row-text`, `hint`, `row-control`, `switch`).
import { getSettings, moduleCall, updateSettings } from "../../core/ipc";
import type { FrontendModule } from "../index";

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Partial<HTMLElementTagNameMap[K]> & { class?: string } = {},
  ...kids: (Node | string)[]
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  const { class: cls, ...rest } = props;
  if (cls) node.className = cls;
  Object.assign(node, rest);
  node.append(...kids);
  return node;
}

let ids = 0;

function row(label: string, hint: string, control: HTMLElement): HTMLElement {
  const id = `ovl-${++ids}`;
  const target = control.querySelector("input") ?? control; // a slider row: the range itself
  target.id = id;
  const lab = el("label", { htmlFor: id }, label);
  target.setAttribute("aria-describedby", `${id}-hint`);
  return el(
    "div",
    { class: "row" },
    el("div", { class: "row-text" }, lab, el("p", { class: "hint", id: `${id}-hint` }, hint)),
    el("div", { class: "row-control" }, control),
  );
}

export const overlay: FrontendModule = {
  name: "overlay",
  order: 100,
  title: "Overlay",
  description: "A small indicator that stays on top while you dictate. It never takes focus and lets clicks through.",

  async mountSettings(host) {
    const settings = await getSettings();
    const style = el("select", { class: "select" });
    style.append(
      el("option", { value: "card" }, "Card"),
      el("option", { value: "dot" }, "Dot"),
      el("option", { value: "bar" }, "Bar"),
    );
    const current = settings.modules["overlay"]?.["style"];
    style.value = current === "dot" || current === "bar" ? current : "card";
    style.addEventListener("change", () => void updateSettings({ modules: { overlay: { style: style.value } } }));
    const showIdle = el("input", { type: "checkbox", class: "switch" });
    showIdle.setAttribute("role", "switch");
    showIdle.checked = settings.modules["overlay"]?.["show_idle"] === true;
    showIdle.addEventListener("change", () => void updateSettings({ modules: { overlay: { show_idle: showIdle.checked } } }));
    // Opacity: shown live while the slider moves (move mode at that opacity), saved on release.
    const stored = Number(settings.modules["overlay"]?.["opacity"]);
    const opacity = el("input", { type: "range", class: "range", min: "20", max: "100", step: "5" });
    opacity.value = String(Number.isFinite(stored) && stored > 0 ? stored : 90);
    const shown = el("output", { class: "val" }, `${opacity.value} %`);
    opacity.addEventListener("input", () => {
      shown.textContent = `${opacity.value} %`;
      void moduleCall("overlay", "preview_opacity", { opacity: Number(opacity.value) }).catch(() => {});
    });
    opacity.addEventListener("change", () => void updateSettings({ modules: { overlay: { opacity: Number(opacity.value) } } }));
    const slider = el("div", { class: "slider" }, opacity, shown);
    const move = el("button", { type: "button", class: "btn sub" }, "Move overlay");
    move.addEventListener("click", () => void moduleCall("overlay", "move_mode", { on: true }).catch(() => {}));
    host.replaceChildren(
      row("Style", "Card: a pill with a label. Dot and bar: only a meter.", style),
      row("Opacity", "For every style. The idle marker shows at 40 % of it.", slider),
      row("Show when idle", "Keeps a small marker on screen between dictations.", showIdle),
      row("Move", "Drag it; it snaps to the middle. The same spot on every monitor.", move),
    );
  },
};
