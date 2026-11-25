// Live transcript in the settings window: a fold inside the Overlay section with the switch in its title.
// Inside, always (disabled while it is off): what it costs in one line, and how the live text looks in the
// overlay (width, size, colour; these are keys of the overlay module). A notice says when it switched itself
// off as too slow or nothing shows it. No timer: read when mounted, after each dictation and after a settings change.
import { getSettings, getStatus, moduleCall, onAppEvent, updateSettings } from "../../core/ipc";
import { colourInput, rangeInput, row } from "../../settings/controls";
import { h } from "../../ui/dom";
import type { FrontendModule } from "../index";

const patch = (fields: Record<string, unknown>): Promise<unknown> => updateSettings({ modules: { overlay: fields } }).catch(() => undefined);
/** Show the overlay for a moment so a change to the live text is seen where it lands (not the move mode). */
const preview = (): void => void moduleCall("overlay", "preview", {}).catch(() => undefined);

async function mountSettings(host: HTMLElement): Promise<void> {
  const cfg = (await getSettings()).modules["overlay"] ?? {};
  const num = (k: string, d: number): number => (Number(cfg[k]) > 0 ? Number(cfg[k]) : d);
  const muted = (): string => getComputedStyle(document.documentElement).getPropertyValue("--muted").trim();
  const notices = h("div", {});
  host.replaceChildren(
    h("p", { class: "pad hint" }, "Reads your recording about once a second while you speak."),
    notices,
    row("Text width", "How much live text fits in one line.", rangeInput(240, 800, 20, num("live_width", 360), "px", (v) => void patch({ live_width: v }).then(preview))).el,
    row("Text size", "Of the live text.", rangeInput(11, 16, 1, num("live_size", 12), "px", (v) => void patch({ live_size: v }).then(preview))).el,
    row("Text colour", "Of the live text.", colourInput(cfg["live_color"], muted, (v) => patch({ live_color: v }).then(() => v && preview()))).el,
  );

  async function refresh(): Promise<void> {
    try {
      const slow = (await moduleCall<{ too_slow: boolean }>("live_transcript", "status")).too_slow;
      const shown = (await getStatus()).modules.some((m) => m.name === "overlay" && m.enabled);
      notices.replaceChildren(
        ...(slow ? [h("p", { class: "pad bad" }, "Too slow on this PC: it switched itself off. Switch it off and on to retry.")] : []),
        ...(shown ? [] : [h("p", { class: "pad bad" }, "The overlay is off, so nothing shows the text.")]),
      );
    } catch {
      // Switched off while the window is open: the options stay, disabled.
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
