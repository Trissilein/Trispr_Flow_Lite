// Settings section of the live transcript module. The settings page draws the
// title and the on/off switch; this adds what the switch means (where the text
// shows, what it costs) and what the last dictation cost on this PC. No timer:
// the numbers are read when the section opens, after each dictation and after a
// settings change. Rows use the page's classes (`row`, `row-text`, `hint`,
// `row-control`, `val`).
import { getStatus, moduleCall, onAppEvent } from "../../core/ipc";
import type { FrontendModule } from "../index";

interface Status {
  too_slow: boolean;
  last_take: { requests: number; answers: number; skipped: number; mean_ms: number; interval_ms: number } | null;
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

/** One line for the last dictation, e.g. "6 updates, 90 ms each, one every 0.7 s". */
function describe(st: Status): string {
  if (st.too_slow) return "Too slow on this PC. Switch the module off and on to try again.";
  const t = st.last_take;
  if (!t || t.requests === 0) return "Nothing yet. Dictate once with the overlay on.";
  const every = (t.interval_ms / 1000).toFixed(1);
  return `${t.answers} updates, ${t.mean_ms} ms each, one every ${every} s`;
}

async function mountSettings(host: HTMLElement): Promise<void> {
  const last = el("output", { class: "val" }, "");
  const overlay = el("div", {});
  host.replaceChildren(
    overlay,
    row(
      "Where you see it",
      "The overlay shows the text while you hold the key. The pasted text is made from the whole recording afterwards, so its wording can differ a little.",
    ),
    row(
      "What it costs",
      "While you speak, the speech engine reads your recording about once a second, with the same model as the final text. Nothing runs between dictations. If a request takes more than about a second, the preview switches itself off.",
    ),
    row("Last dictation", "Measured on this PC.", last),
  );

  async function refresh(): Promise<void> {
    try {
      last.textContent = describe(await moduleCall<Status>("live_transcript", "status"));
      const on = (await getStatus()).modules.some((m) => m.name === "overlay" && m.enabled);
      overlay.replaceChildren(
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
