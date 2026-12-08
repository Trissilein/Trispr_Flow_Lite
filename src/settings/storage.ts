// Storage section: every path and folder control in one place. Core rows here; the modules put theirs in through
// `into.storage`: a block with `dataset.slot` lands in the matching `[data-slot]` below (`models`, `export`, `advanced`).
import { engineInfo, onAppEvent, openPath, pickFile, pickFolder } from "../core/ipc";
import { useLine } from "../core/inuse";
import type { Status } from "../core/types";
import { button, fold, h } from "../ui/dom";
import { card, group, pathRow, row } from "./controls";
import { transferRows } from "./transfer";

const slot = (name: string): HTMLElement => h("div", { "data-slot": name });

/** A folder: its path under the name, and a button that shows it in Explorer (off while there is nothing to show). */
function folderRow(label: string, path: string, help: string, open = "Open folder", more = "", disabled = false): HTMLElement {
  const btn = button(open, () => openPath(path), "btn sub sm");
  btn.disabled = disabled;
  const r = row(label, more, btn, undefined, help);
  r.el.querySelector(".hint")!.prepend(h("span", { class: "mono" }, path));
  return r.el;
}

export function storageGroup(status: Status): HTMLElement {
  const { dir, count } = status.backups;
  const engine = pathRow("engine_dir", "Engine folder", "The speech engine (whisper-server). Empty uses the default.", pickFolder);
  const model = pathRow("model_path", "Speech model file", "The Whisper model (.bin). Empty uses the picked one.", () => pickFile([{ name: "Whisper model", extensions: ["bin"] }]));
  const advanced = fold({ key: "storage.advanced", title: "Advanced", note: "Your own engine, model and runtime paths" }, engine.el, model.el, slot("advanced"));
  // What runs right now, read again when the settings change or the window comes to the front.
  const refresh = (): void => void engineInfo().then(({ whisper }) => (engine.use(useLine(whisper.in_use[0])), model.use(useLine(whisper.in_use[1]))), () => undefined);
  refresh();
  window.addEventListener("focus", refresh);
  void onAppEvent((e) => e.type === "settings_changed" && refresh());
  return group(
    "Storage",
    card(folderRow("Data folder", status.data_dir, "Settings, history, vocabulary and logs.")),
    slot("models"),
    slot("export"),
    card(
      folderRow("Backups", dir, "A copy of settings and history is made when the app starts. The newest five and the fullest one stay.", "Open folder", ` · ${count ? `${count} kept` : "none yet"}`, !count),
      folderRow("Logs", `${status.data_dir}\\logs`, "What the app and the engines wrote; useful when something fails.", "Open log folder"),
      ...transferRows(),
    ),
    card(advanced.el),
  );
}
