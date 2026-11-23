// The footer strip of the settings and history windows: video memory, app memory and "Free memory" (stops the
// speech engine and the refinement runtime; they start again with the next dictation). Three readings, label and value
// each, read like an instrument strip. Read when the window
// gets focus, after each dictation and after the button. No timer.
import "./header.css";
import { freeMemory, onAppEvent, systemStats } from "../core/ipc";
import type { SystemStats } from "../core/types";
import { button, errText, h } from "./dom";
import { memoryText } from "./metrics";

export function mountFooter(host: HTMLElement): void {
  const reading = (label: string): [HTMLElement, HTMLElement] => {
    const v = h("b", {}, "–");
    return [h("span", { class: "ftr-i" }, h("small", {}, label), v), v];
  };
  const [videoBox, video] = reading("Video memory");
  const [shareBox, share] = reading("This app's video");
  const [appBox, app] = reading("App memory");
  const err = h("span", { class: "bad", role: "alert", hidden: true });
  const free = button(
    "Free memory",
    async () => {
      err.hidden = true;
      try {
        paint(await freeMemory());
        free.textContent = "Freed";
        setTimeout(() => (free.textContent = "Free memory"), 2000);
      } catch (e) {
        ((err.textContent = errText(e)), (err.hidden = false));
      }
    },
    "btn sub sm",
  );
  free.title = "Stops the speech engine and the refinement runtime so their video memory is free. They start again with the next dictation.";
  const strip = h("footer", { class: "ftr" }, h("p", {}, videoBox, shareBox, appBox, err), free);

  const paint = (s: SystemStats): void => {
    const m = memoryText(s);
    video.textContent = m.video;
    share.textContent = m.share;
    app.textContent = m.app;
    strip.title = m.title;
    err.hidden = true; // a refusal shows until the next reading
  };
  const read = (): void => void systemStats().then(paint, () => undefined);
  void onAppEvent((e) => e.type === "dictation_done" && read());
  window.addEventListener("focus", read);
  host.append(strip);
  read();
}
