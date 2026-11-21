// Settings section of the overlay module. The host (settings window) already
// draws the module's title and its on/off switch; this adds what is specific:
// show when idle, move, reset position. Markup uses the settings page's row
// classes (`row`, `row-text`, `hint`, `row-control`, `switch`).
import { getSettings, getStatus, moduleCall, updateSettings } from "../../core/ipc";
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
  title: "Overlay",
  description: "A small indicator that stays on top while you dictate. It never takes focus and lets clicks through.",

  async mountSettings(host) {
    const settings = await getSettings();
    const showIdle = el("input", { type: "checkbox", class: "switch" });
    showIdle.setAttribute("role", "switch");
    showIdle.checked = settings.modules["overlay"]?.["show_idle"] === true;
    showIdle.addEventListener("change", () =>
      void updateSettings({ modules: { overlay: { show_idle: showIdle.checked } } }),
    );
    // The live preset shows the running text, which comes from the live transcript module.
    const rows: HTMLElement[] = [];
    if ((await getStatus()).modules.some((m) => m.name === "live_transcript")) {
      const preset = el("select", { class: "select" });
      preset.append(el("option", { value: "compact" }, "Compact indicator"), el("option", { value: "live" }, "Live transcript"));
      preset.value = settings.modules["overlay"]?.["preset"] === "live" ? "live" : "compact";
      preset.addEventListener("change", () => void updateSettings({ modules: { overlay: { preset: preset.value } } }));
      rows.push(
        row(
          "Layout",
          "Live transcript shows the running text while you speak, as long as the Live transcript module is on. Without text it looks like the compact indicator.",
          preset,
        ),
      );
    }
    host.replaceChildren(
      ...rows,
      row(
        "Show when idle",
        "Keeps a small dot on screen between dictations. You can drag the dot. Off: the overlay appears only while you dictate.",
        showIdle,
      ),
      row(
        "Move",
        "Shows the overlay so you can drag it. It stays where you drop it, on that monitor. With the live layout, drag the right edge to change the width, then press Done.",
        button("Move overlay", () => moduleCall("overlay", "move_mode", { on: true })),
      ),
      row(
        "Position",
        "Back to the bottom centre of the main monitor. This also happens by itself when the monitor is gone.",
        button("Reset position", () => moduleCall("overlay", "reset_position")),
      ),
    );
  },
};
