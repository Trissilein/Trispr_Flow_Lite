// Settings section of the hands-free module. The settings page already draws
// the title and the on/off switch; this adds the sensitivity, a live "hearing
// speech / silence" display, a pause button and the notes that say why
// hands-free does not work right now. Rows use the page's classes
// (`row`, `row-text`, `hint`, `row-control`, `slider`, `range`, `val`, `dot`).
import { getSettings, moduleCall, onAppEvent, updateSettings } from "../../core/ipc";
import type { FrontendModule } from "../index";
import "./vad.css";

interface Status {
  paused: boolean;
  problem: "mic_mode" | "no_audio" | null;
  hearing: boolean;
  sensitivity: number;
  preroll_ms: number;
  preroll_needed_ms: number;
  preroll_short: boolean;
}

const LEVELS = ["Lowest", "Low", "Medium", "High", "Highest"];
/// How often the live display asks, only while the section is on screen.
const POLL_MS = 250;
/// Same as the core default; used by the "fix pre-roll" button.
const DEFAULT_PREROLL_MS = 1500;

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
  const id = `vad-${++ids}`;
  control.id = id;
  control.setAttribute("aria-describedby", `${id}-hint`);
  const labelable = ["INPUT", "BUTTON", "OUTPUT"].includes(control.tagName);
  const lab = el("label", labelable ? { htmlFor: id } : {}, label);
  return el(
    "div",
    { class: "row" },
    el("div", { class: "row-text" }, lab, el("p", { class: "hint", id: `${id}-hint` }, hint)),
    el("div", { class: "row-control" }, control),
  );
}

function button(text: string, onClick: () => Promise<unknown>): HTMLButtonElement {
  const b = el("button", { type: "button", class: "vad-btn" }, text);
  b.addEventListener("click", () => {
    b.disabled = true;
    void onClick().finally(() => (b.disabled = false));
  });
  return b;
}

async function mountSettings(host: HTMLElement): Promise<void> {
  const settings = await getSettings();
  const stored = Number(settings.modules["vad"]?.["sensitivity"]);
  const sensitivity = Number.isFinite(stored) ? Math.min(5, Math.max(1, Math.round(stored))) : 3;

  // Sensitivity: the one setting.
  const range = el("input", { type: "range", class: "range", min: "1", max: "5", step: "1", value: String(sensitivity) });
  const level = el("output", { class: "val" }, LEVELS[sensitivity - 1]);
  range.addEventListener("input", () => (level.textContent = LEVELS[Number(range.value) - 1]));
  range.addEventListener("change", () =>
    void updateSettings({ modules: { vad: { sensitivity: Number(range.value) } } }).catch(() => undefined),
  );

  // Live display and pause.
  const dot = el("span", { class: "dot" });
  const heard = el("span", {}, "");
  const live = el("output", { class: "val vad-live" }, dot, heard);
  const pause = button("Pause", async () => {
    const st = await moduleCall<Status>("vad", "status");
    await moduleCall("vad", "pause", { on: !st.paused });
    await refresh();
  });

  // Notes (mic mode, no audio, short pre-roll), each with its fix when there is one.
  const notes = el("div", { class: "vad-notes" });
  let shown = "";
  const note = (title: string, text: string, fix?: HTMLButtonElement): HTMLElement =>
    el(
      "div",
      { class: "row" },
      el("div", { class: "row-text" }, el("label", {}, title), el("p", { class: "hint" }, text)),
      el("div", { class: "row-control" }, ...(fix ? [fix] : [])),
    );

  async function refresh(): Promise<void> {
    let st: Status;
    try {
      st = await moduleCall<Status>("vad", "status");
    } catch {
      return; // switched off while the window is open: the page hides this section
    }
    pause.textContent = st.paused ? "Resume" : "Pause";
    const state = st.paused ? "Paused" : st.problem === "mic_mode" ? "Not listening" : st.problem === "no_audio" ? "No audio" : st.hearing ? "Hearing speech" : "Silence";
    heard.textContent = state;
    dot.dataset.state = st.hearing && !st.paused && !st.problem ? "on" : "idle";
    const list: HTMLElement[] = [];
    if (st.problem === "mic_mode") {
      list.push(
        note(
          "Microphone mode",
          'Hands-free needs the microphone mode "Always open". It is set to push-to-talk, so nothing is heard between dictations.',
          button("Switch to always open", () => updateSettings({ mic_mode: "always_open" }).then(refresh)),
        ),
      );
    } else if (st.problem === "no_audio") {
      list.push(note("No audio", "The microphone is not delivering sound. Check the input device under Microphone."));
    } else if (st.preroll_short) {
      list.push(
        note(
          "Pre-roll too short",
          `Pre-roll is ${st.preroll_ms} ms. Hands-free needs at least ${st.preroll_needed_ms} ms, or the first word can be cut off.`,
          button(`Set to ${DEFAULT_PREROLL_MS} ms`, () => updateSettings({ preroll_ms: DEFAULT_PREROLL_MS }).then(refresh)),
        ),
      );
    }
    // Only rebuild when the notes change, so a focused button survives the polling.
    const key = `${st.problem}|${st.preroll_short}|${st.preroll_ms}`;
    if (key !== shown) {
      shown = key;
      notes.replaceChildren(...list);
    }
  }

  host.replaceChildren(
    notes,
    row(
      "Sensitivity",
      "How easily speech starts a dictation. Higher picks up soft speech but also more noise. Lower needs clear, louder speech.",
      el("div", { class: "slider" }, range, level),
    ),
    row("Listening", "What the microphone hears right now. Updates while this window is open.", live),
    row("Pause", "Stops listening, for a call for example. It starts again when you resume or restart the app.", pause),
  );

  // Poll only while this section is on screen: no timer when the module is off,
  // the window is hidden or closed.
  let timer: number | undefined;
  const stop = (): void => {
    if (timer !== undefined) window.clearInterval(timer);
    timer = undefined;
  };
  const sync = (): void => {
    if (host.hidden || document.hidden) {
      stop();
    } else if (timer === undefined) {
      void refresh();
      timer = window.setInterval(() => void refresh(), POLL_MS);
    }
  };
  new MutationObserver(sync).observe(host, { attributes: true, attributeFilter: ["hidden"] });
  document.addEventListener("visibilitychange", sync);
  window.addEventListener("pagehide", stop);
  // Settings changes (mic mode switched elsewhere) show at once, not at the next tick.
  void onAppEvent((e) => {
    if (e.type === "settings_changed" || (e.type === "error" && e.stage === "vad")) void refresh();
  });
  sync();
}

export const vad: FrontendModule = {
  name: "vad",
  order: 130,
  title: "Hands-free mode",
  description: "Starts a dictation when you speak and ends it after a pause, without holding a key. Needs the microphone mode Always open.",
  mountSettings,
};
