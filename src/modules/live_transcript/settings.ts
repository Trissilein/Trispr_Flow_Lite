// Settings section of the live transcript module. The settings page draws the
// title and the on/off switch; this adds what the switch means (where the text
// shows, what it costs) and a notice when it switched itself off as too slow.
// The cost of the last dictation is no longer listed here (the header strip
// shows the transcription time). No timer: read when the section opens, after
// each dictation and after a settings change. Rows use the page's classes (`row`, `row-text`, `hint`,
// `row-control`, `val`).
import { getStatus, moduleCall, onAppEvent } from "../../core/ipc";
import type { FrontendModule } from "../index";

interface Status {
  too_slow: boolean;
}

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

function row(label: string, hint: string, control?: HTMLElement): HTMLElement {
  return el(
    "div",
    { class: "row" },
    el("div", { class: "row-text" }, el("label", {}, label), el("p", { class: "hint" }, hint)),
    el("div", { class: "row-control" }, ...(control ? [control] : [])),
  );
}

async function mountSettings(host: HTMLElement): Promise<void> {
  const notices = el("div", {});
  host.replaceChildren(
    notices,
    row(
      "Where you see it",
      "The overlay shows the text while you hold the key. The pasted text is made from the whole recording afterwards, so its wording can differ a little.",
    ),
    row(
      "What it costs",
      "While you speak, the speech engine reads your recording about once a second, with the same model as the final text. Nothing runs between dictations. If a request takes more than about a second, the preview switches itself off.",
    ),
  );

  async function refresh(): Promise<void> {
    try {
      const slow = (await moduleCall<Status>("live_transcript", "status")).too_slow;
      const on = (await getStatus()).modules.some((m) => m.name === "overlay" && m.enabled);
      notices.replaceChildren(
        ...(slow ? [row("Too slow on this PC", "The preview switched itself off. Switch the module off and on to try again.")] : []),
        ...(on ? [] : [row("Overlay is off", "Nothing shows the preview. Turn the overlay on in its section.")]),
      );
    } catch {
      // Switched off while the window is open: the page hides this section.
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
  title: "Live transcript",
  description: "Shows the recognized text in the overlay while you are still speaking.",
  mountSettings,
};
