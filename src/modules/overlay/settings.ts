// Settings section of the overlay module. The host (settings window) already
// draws the module's title and its on/off switch; this adds what is specific:
// style, show when idle, move. Markup uses the settings page's row
// classes (`row`, `row-text`, `hint`, `row-control`, `switch`).
import { getSettings, moduleCall, updateSettings } from "../../core/ipc";
import type { FrontendModule } from "../index";
import "./settings.css";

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
  control.id = id;
  const lab = el("label", { htmlFor: id }, label);
  control.setAttribute("aria-describedby", `${id}-hint`);
  return el(
    "div",
    { class: "row" },
    el("div", { class: "row-text" }, lab, el("p", { class: "hint", id: `${id}-hint` }, hint)),
    el("div", { class: "row-control" }, control),
  );
}

function button(text: string, onClick: () => Promise<unknown>): HTMLButtonElement {
  const b = el("button", { type: "button", class: "ovl-btn" }, text);
  b.addEventListener("click", () => {
    b.disabled = true;
    void onClick().finally(() => (b.disabled = false));
  });
  return b;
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
    showIdle.addEventListener("change", () =>
      void updateSettings({ modules: { overlay: { show_idle: showIdle.checked } } }),
    );
    host.replaceChildren(
      row(
        "Style",
        "Card: a small pill with a label, and the running text when the Live transcript module is on. Dot and bar: only a meter that follows your voice, half transparent, with a grey line of text under it.",
        style,
      ),
      row(
        "Show when idle",
        "Keeps a small marker on screen between dictations (the card dot, or the dot or bar at its smallest). Off: the overlay appears only while you dictate.",
        showIdle,
      ),
      row(
        "Move",
        "Shows the overlay so you can drag it. It stays at the same relative spot on every monitor and follows your mouse to the monitor you are on. With the card and live text, drag the right edge to change the width, then press Done.",
        button("Move overlay", () => moduleCall("overlay", "move_mode", { on: true })),
      ),
    );
  },
};
