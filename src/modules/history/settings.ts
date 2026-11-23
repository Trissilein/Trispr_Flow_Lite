// Settings part of the history module: the switch comes from the host, the history itself has its own
// window. Nothing else to set: the oldest dictations fall out after 2,000 (`max_entries`, not offered).
import { openModuleWindow } from "../../core/ipc";
import { errText, h } from "../../settings/dom";
import type { FrontendModule } from "../index";

function mountSettings(host: HTMLElement): void {
  const err = h("p", { class: "err", role: "alert", hidden: true });
  const open = h("button", { type: "button", class: "btn sub", id: "history-open" }, "Open history");
  open.addEventListener("click", () => {
    openModuleWindow("history").then(
      () => (err.hidden = true),
      (e) => ((err.textContent = errText(e)), (err.hidden = false)),
    );
  });
  host.replaceChildren(
    h(
      "div",
      { class: "row" },
      h("div", { class: "row-text" }, h("label", { htmlFor: "history-open" }, "History window"), h("p", { class: "hint" }, "Search, compare with the original, copy and export your dictations.")),
      h("div", { class: "row-control" }, open),
      err,
    ),
  );
}

export const history: FrontendModule & { title: string; description: string } = {
  name: "history",
  title: "History",
  description: "Keeps your dictations on this PC so you can look at them again. Nothing is sent anywhere.",
  mountSettings,
  order: 150,
  section: "dictation",
};
