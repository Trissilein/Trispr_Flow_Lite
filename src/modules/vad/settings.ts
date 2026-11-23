// Hands-free in the settings window: a fold inside the Microphone section, the switch in its title. Inside (always, disabled while off):
// the sensitivity, a live "hearing speech / silence" display, pause, and the notes that say why hands-free does
// not work right now, each with its fix. The display asks four times a second, only while it is on screen.
import { getSettings, moduleCall, onAppEvent, updateSettings } from "../../core/ipc";
import { row } from "../../settings/controls";
import { button, h } from "../../ui/dom";
import type { FrontendModule } from "../index";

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
/** How often the live display asks, only while the section is on screen. */
const POLL_MS = 250;
/** Same as the core default; used by the "fix pre-roll" button. */
const DEFAULT_PREROLL_MS = 1500;

async function mountSettings(host: HTMLElement): Promise<void> {
  const settings = await getSettings();
  const stored = Number(settings.modules["vad"]?.["sensitivity"]);
  const sensitivity = Number.isFinite(stored) ? Math.min(5, Math.max(1, Math.round(stored))) : 3;

  const range = h("input", { type: "range", class: "range", min: "1", max: "5", step: "1", value: String(sensitivity) });
  const level = h("output", { class: "val" }, LEVELS[sensitivity - 1]);
  range.addEventListener("input", () => (level.textContent = LEVELS[Number(range.value) - 1]));
  range.addEventListener("change", () => void updateSettings({ modules: { vad: { sensitivity: Number(range.value) } } }).catch(() => undefined));

  const dot = h("span", { class: "dot" });
  const heard = h("span", {}, "Off");
  const pause = button("Pause", async () => {
    const st = await moduleCall<Status>("vad", "status");
    await moduleCall("vad", "pause", { on: !st.paused });
    await refresh();
  });

  // Notes (mic mode, no audio, short pre-roll) sit on top, each with its fix when there is one.
  const notes = h("div", { class: "module-body" });
  let shown = "";
  const note = (title: string, text: string, fix?: HTMLButtonElement): HTMLElement => row(title, text, fix ?? h("span", {})).el;

  async function refresh(): Promise<void> {
    let st: Status;
    try {
      st = await moduleCall<Status>("vad", "status");
    } catch {
      // Switched off: the options stay, disabled (fold rule), and show "Off".
      return void ((heard.textContent = "Off"), (dot.dataset.state = "idle"));
    }
    pause.textContent = st.paused ? "Resume" : "Pause";
    heard.textContent = st.paused ? "Paused" : st.problem === "mic_mode" ? "Not listening" : st.problem === "no_audio" ? "No audio" : st.hearing ? "Hearing speech" : "Silence";
    dot.dataset.state = st.hearing && !st.paused && !st.problem ? "on" : "idle";
    // Only rebuild when the notes change, so a focused button survives the polling.
    const key = `${st.problem}|${st.preroll_short}|${st.preroll_ms}`;
    if (key === shown) return;
    shown = key;
    notes.replaceChildren(
      ...(st.problem === "mic_mode"
        ? [note("Microphone mode", 'Hands-free needs the mode "Always open".', button("Switch to always open", () => updateSettings({ mic_mode: "always_open" }).then(refresh)))]
        : st.problem === "no_audio"
          ? [note("No audio", "The microphone delivers no sound. Check the input device.")]
          : st.preroll_short
            ? [note("Pre-roll too short", `${st.preroll_ms} ms; at least ${st.preroll_needed_ms} ms, or first words get cut.`, button(`Set to ${DEFAULT_PREROLL_MS} ms`, () => updateSettings({ preroll_ms: DEFAULT_PREROLL_MS }).then(refresh)))]
            : []),
    );
  }

  host.replaceChildren(
    notes,
    row("Sensitivity", "Higher picks up soft speech, and more noise.", h("div", { class: "slider" }, range, level)).el,
    row("Listening", "What the microphone hears right now.", h("output", { class: "row-control" }, dot, heard)).el,
    row("Pause", "Stops listening, for a call. Resume or restart to go on.", pause).el,
  );

  // Poll only while this part is on screen and on: no timer when the module is off, the fold is closed or the window hidden.
  let timer: number | undefined;
  const stop = (): void => {
    window.clearInterval(timer);
    timer = undefined;
  };
  const live = (): boolean => host.checkVisibility() && !host.matches(":disabled") && !document.hidden;
  const sync = (): void => {
    if (!live()) stop();
    else if (timer === undefined) {
      void refresh();
      timer = window.setInterval(() => (live() ? void refresh() : stop()), POLL_MS);
    }
  };
  new MutationObserver(sync).observe(document.body, { attributes: true, subtree: true, attributeFilter: ["hidden", "open", "disabled"] });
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
  section: "microphone",
  title: "Hands-free",
  description: "Starts when you speak, stops after a pause. No key needed.",
  help: "Needs the microphone mode Always open.",
  mountSettings,
};
