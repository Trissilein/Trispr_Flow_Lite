// Live transcript in the settings window: a fold inside the Overlay section with the switch in its title.
// Inside: what it costs in one line, and a notice when it switched itself off as too slow or nothing shows it.
// No timer: read when mounted, after each dictation and after a settings change.
import { getStatus, moduleCall, onAppEvent } from "../../core/ipc";
import { h } from "../../ui/dom";
import type { FrontendModule } from "../index";

async function mountSettings(host: HTMLElement): Promise<void> {
  const notices = h("div", {});
  host.replaceChildren(h("p", { class: "pad hint" }, "Reads your recording about once a second while you speak."), notices);

  async function refresh(): Promise<void> {
    try {
      const slow = (await moduleCall<{ too_slow: boolean }>("live_transcript", "status")).too_slow;
      const shown = (await getStatus()).modules.some((m) => m.name === "overlay" && m.enabled);
      notices.replaceChildren(
        ...(slow ? [h("p", { class: "pad bad" }, "Too slow on this PC: it switched itself off. Switch it off and on to retry.")] : []),
        ...(shown ? [] : [h("p", { class: "pad bad" }, "The overlay is off, so nothing shows the text.")]),
      );
    } catch {
      // Switched off while the window is open: the page hides the body.
    }
  }

  void refresh();
  void onAppEvent((e) => {
    if (e.type === "settings_changed" || (e.type === "state_changed" && e.state === "idle")) void refresh();
  });
}

export const liveTranscript: FrontendModule = {
  name: "live_transcript",
  order: 140,
  section: "overlay",
  title: "Live transcript",
  description: "Shows the text in the overlay while you speak.",
  help: "The pasted text is made from the whole recording afterwards, so its wording can differ a little. Nothing runs between dictations. If a request takes more than about a second, the preview switches itself off.",
  mountSettings,
};
