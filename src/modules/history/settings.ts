// History in the settings window: its switch sits under Dictation; the history itself has its own window,
// reached from the last navigation entry "History ↗". The oldest dictations fall out after 2,000.
// The export folder is set in Storage (`into.storage`, slot "export"); the History window only shows it.
import type { FrontendModule } from "../index";
import { pickFolder } from "../../core/ipc";
import { card, row } from "../../settings/controls";
import { bind, save } from "../../settings/store";
import { button, h } from "../../ui/dom";

const KEY = "modules.history.export_dir";
const to = (dir: string | null): Promise<void> => save({ modules: { history: { export_dir: dir } } }, KEY);

async function exportFolder(): Promise<HTMLElement> {
  const where = h("span", { class: "mono" });
  const reset = button("Use Documents", () => to(null), "btn sub sm");
  const pick = button("Choose folder", () => pickFolder("Folder for the export").then((d) => (d ? to(d) : undefined)), "btn sub sm");
  const r = row("Export folder", "", h("span", { class: "row-control" }, pick, reset), KEY, "Where History saves exports. Empty uses your Documents folder.");
  r.el.querySelector(".hint")!.prepend(where);
  bind((s) => {
    const dir = s.modules["history"]?.["export_dir"];
    where.textContent = typeof dir === "string" && dir ? dir : "Your Documents folder";
    reset.hidden = !dir;
  });
  const el = card(r.el);
  el.dataset.slot = "export";
  return el;
}

export const history: FrontendModule = {
  name: "history",
  title: "History",
  description: "Keeps your dictations on this PC. Nothing is sent anywhere.",
  order: 150,
  section: "dictation",
  external: true,
  into: { storage: exportFolder },
};
