// About, "Your settings": export all settings (vocabulary included) as one file, import such a file. Import first
// shows what the file holds and changes nothing until "Apply"; a file that is not an export is refused with the reason.
import { exportSettings, importSettings, openPath, pickFile, pickFolder } from "../core/ipc";
import { button, errText } from "../ui/dom";
import { card, row } from "./controls";

export function transferCard(): HTMLElement {
  const idle = "Reads a file made by Export. Nothing changes until you apply it.";
  const outBtn = button("Export…", async () => {
    out.error(null);
    try {
      const dir = await pickFolder("Folder for the settings file");
      if (!dir) return;
      const file = await exportSettings(dir);
      void openPath(dir).catch(() => undefined);
      outHint.textContent = `Saved ${file}`;
    } catch (e) {
      out.error(errText(e));
    }
  });
  const inBtn = button("Import…", async () => {
    into.error(null);
    try {
      const path = await pickFile([{ name: "Settings", extensions: ["json"] }], "Settings file to import");
      if (!path) return;
      const look = await importSettings(path, false);
      inHint.textContent = `This file holds ${look.summary}.${look.skipped ? ` ${look.skipped} folder or file path(s) of another PC are left out.` : ""}`;
      inCell.replaceChildren(
        button("Apply", async () => {
          try {
            await importSettings(path, true);
            reset("Imported. Your settings are updated.");
          } catch (e) {
            reset();
            into.error(errText(e));
          }
        }, "btn"),
        button("Cancel", () => reset()),
      );
    } catch (e) {
      into.error(errText(e));
    }
  });
  const out = row("Export settings", "Saves all settings and your vocabulary as one file.", outBtn);
  const into = row("Import settings", idle, inBtn);
  const outHint = out.el.querySelector(".hint")!;
  const inHint = into.el.querySelector(".hint")!;
  const inCell = into.el.querySelector(".row-control")!;
  const reset = (text = idle): void => {
    inHint.textContent = text;
    inCell.replaceChildren(inBtn);
  };
  return card(out.el, into.el);
}
