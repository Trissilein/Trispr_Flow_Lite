// Entry of the settings window (label "settings"): navigation on the left, one section at a time, every change saved at once.
import "../core/base.css";
import "./settings.css";
import { getStatus, onAppEvent, resumeHotkeys } from "../core/ipc";
import type { AppEvent, MicMode, ModuleInfo, PipelineState, Status } from "../core/types";
import { frontendModules, type FrontendModule } from "../modules";
import { card, group, pathField, pickFile, pickFolder, row, select, slider, toggle, uid } from "./controls";
import { errText, h, titleCase } from "./dom";
import { firstRunCard } from "./firstrun";
import { hotkeyRow } from "./hotkey";
import { deviceRow, feedLevel, levelMeter, refreshMic } from "./mic";
import { buildShell, type Section, type Shell } from "./shell";
import { bind, errorSlot, reload, save, setError } from "./store";

const STATE_TEXT: Record<PipelineState, string> = {
  idle: "Ready",
  recording: "Listening",
  transcribing: "Transcribing",
  refining: "Refining",
  pasting: "Pasting",
};

/** Whisper language codes. Names come from the browser, so there is no list of names to keep. */
const LANGUAGES = "en de fr es it pt nl pl sv da no fi cs tr ru uk el hu ro ja ko zh ar hi he".split(" ");
const languageNames = new Intl.DisplayNames(["en"], { type: "language" });
const languageOptions: [string, string][] = [
  ["auto", "Detect automatically"],
  ...LANGUAGES.map((c): [string, string] => [c, languageNames.of(c) ?? c]),
];

const IDLE_OPTIONS: [string, string][] = [
  ["60", "1 minute"],
  ["300", "5 minutes"],
  ["900", "15 minutes"],
  ["1800", "30 minutes"],
  ["3600", "1 hour"],
  ["14400", "4 hours"],
];

const MODE_TEXT: Record<MicMode, [string, string]> = {
  always_open: [
    "Always open",
    "Keeps the microphone open, so speech just before the key press is kept. Windows shows its microphone indicator all the time.",
  ],
  push_to_talk: [
    "Only while talking",
    "Opens the microphone on key press and frees it for other apps. Everything said before the key press and about 50 ms after it is lost.",
  ],
};

const TAKE_OPTIONS: [string, string][] = [
  ["60", "1 minute"],
  ["120", "2 minutes"],
  ["300", "5 minutes"],
  ["600", "10 minutes"],
  ["1800", "30 minutes"],
  ["3600", "1 hour"],
];

// ---------------------------------------------------------------- header

function buildHeader(): { el: HTMLElement; setState(s: PipelineState): void } {
  const dot = h("span", { class: "dot", "data-state": "idle" });
  const text = h("span", {}, STATE_TEXT.idle);
  const el = h(
    "header",
    { class: "top" },
    h("h1", {}, "Trispr Flow Lite"),
    h("div", { class: "live" }, h("p", { class: "state", role: "status" }, dot, text), levelMeter()),
    // Room for the key figures (transcription and refinement time, memory); the header strip fills it.
    h("div", { id: "metrics", class: "metrics" }),
  );
  return {
    el,
    setState(s) {
      dot.dataset.state = s;
      text.textContent = STATE_TEXT[s];
      if (s !== "recording") feedLevel(null);
    },
  };
}

// ---------------------------------------------------------------- sections

function dictationGroup(): HTMLElement {
  return group(
    "Dictation",
    "To change a hotkey, click it, then press the new combination. Esc cancels.",
    card(
      hotkeyRow("hotkey_ptt", "Push-to-talk", "Hold to record, release to paste. Esc cancels a running recording.").el,
      hotkeyRow("hotkey_toggle", "Toggle", "Press once to start, again to stop and paste.").el,
      row(
        "Language",
        "Choose your language for more reliable results on short phrases.",
        select("language", languageOptions, (v) => v, (v) => v, (v) => v),
        "language",
      ).el,
    ),
  );
}

function micGroup(): HTMLElement {
  const modes = h("div", { class: "modes", role: "radiogroup", "aria-label": "Microphone mode" });
  for (const mode of Object.keys(MODE_TEXT) as MicMode[]) {
    const input = h("input", { type: "radio", name: "mic_mode", value: mode });
    input.addEventListener("change", () => void save({ mic_mode: mode }, "mic_mode"));
    bind((s) => (input.checked = s.mic_mode === mode));
    const [title, text] = MODE_TEXT[mode];
    modes.append(h("label", { class: "mode" }, input, h("span", { class: "mode-title" }, title), h("span", { class: "hint" }, text)));
  }
  const modeErr = h("p", { class: "err", role: "alert", hidden: true });
  errorSlot("mic_mode", (m) => ((modeErr.textContent = m ?? ""), (modeErr.hidden = !m)));

  const preroll = row("Pre-roll", "Audio kept from before the key press. Used in always-open mode only.", slider("preroll_ms", 5000, 100), "preroll_ms");
  bind((s) => preroll.el.classList.toggle("off", s.mic_mode !== "always_open"));
  bind((s) => ((preroll.el.querySelector("input") as HTMLInputElement).disabled = s.mic_mode !== "always_open"));

  return group(
    "Microphone",
    "Hold your push-to-talk key and speak. The bar at the top moves with your voice.",
    card(
      deviceRow().el,
      h("div", { class: "row stack" }, h("p", { class: "label" }, "Mode"), modes, modeErr),
      preroll.el,
      row("Grace time", "Recording continues this long after you release the key, so the last word is not cut.", slider("grace_ms", 2000, 50), "grace_ms").el,
    ),
  );
}

/**
 * TRANSITION: where a module sits comes from `order` and `section` on its FrontendModule (wish to the core agent).
 * Until they exist the values come from here, the only place in the settings window that names modules.
 * `section` puts the module inside that section instead of giving it one of its own.
 */
const PLACED: Record<string, { order: number; section?: string }> = {
  overlay: { order: 100 },
  refinement: { order: 110 },
  vocab: { order: 120 },
  vad: { order: 130 },
  live_transcript: { order: 140 },
  history: { order: 150 },
  updater: { order: 900, section: "engine" },
};
type Placed = FrontendModule & { order?: number; section?: string };

/** One module: its switch on top, its own settings below (hidden while it is off). `tag` is h2 for a section, h3 inside another. */
async function moduleBlock(info: ModuleInfo, mod: Placed | undefined, tag: "h2" | "h3"): Promise<HTMLElement> {
  const title = mod?.title ?? titleCase(info.name);
  const host = h("div", { class: "module-body" });
  let was: boolean | undefined;
  const sw = toggle(
    (s) => s.modules[info.name]?.enabled ?? info.enabled,
    (on) => ({ modules: { [info.name]: { enabled: on } } }),
    `module:${info.name}`,
    (on) => {
      host.hidden = !on || !host.childElementCount;
      if (was !== undefined && was !== on) mod?.onEnabledChange?.(on);
      was = on;
    },
  );
  const el = h("section", { class: "group" }, h(tag, {}, title), card(row("Enabled", mod?.description ?? "Optional module.", sw, `module:${info.name}`).el, host));
  if (mod?.mountSettings) {
    try {
      await mod.mountSettings(host);
    } catch (e) {
      host.replaceChildren(h("p", { class: "err" }, `Settings of this module did not load: ${errText(e)}`));
    }
    host.hidden = !sw.checked || !host.childElementCount;
  }
  return el;
}

/** A row whose field gets a line of its own under the text. */
function pathRow(label: string, hint: string, field: HTMLElement, key: string): HTMLElement {
  const r = row(label, hint, field, key).el;
  r.classList.add("wide");
  return r;
}

function engineGroup(initial: Status): { el: HTMLElement; setRunning(on: boolean): void } {
  const dot = h("span", { class: "dot", "data-state": "idle" });
  const text = h("span", {});
  const stateEl = h("output", { class: "val engine-state", id: uid("engine") }, dot, text);
  const setRunning = (on: boolean): void => {
    dot.dataset.state = on ? "on" : "idle";
    text.textContent = on ? "Running" : "Stopped";
  };
  setRunning(initial.engine_running);
  const modelFilters = [{ name: "Whisper model", extensions: ["bin"] }];
  const el = group(
    "Engine",
    null,
    card(
      row("Speech engine", "Starts with your first dictation and loads the model.", stateEl).el,
      row(
        "Stop after idle",
        "The engine stops after this time without dictation and gives back graphics memory.",
        select("engine_idle_timeout_s", IDLE_OPTIONS, String, Number, (v) => `${Math.round(Number(v) / 60)} minutes`),
        "engine_idle_timeout_s",
      ).el,
      row(
        "Longest recording",
        "A recording ends by itself after this time, in case a toggle is left on.",
        select("max_take_s", TAKE_OPTIONS, String, Number, (v) => `${v} seconds`),
        "max_take_s",
      ).el,
      pathRow("Engine folder", "Folder with whisper-server. Empty uses the built-in location.", pathField("engine_dir", "engine folder", "Default", pickFolder), "engine_dir"),
      pathRow(
        "Model file",
        "Whisper model (.bin). Empty uses the default model.",
        pathField("model_path", "model file", "Default", pickFile && ((f) => () => f(modelFilters))(pickFile)),
        "model_path",
      ),
    ),
  );
  return { el, setRunning };
}

function appearanceGroup(): HTMLElement {
  const input = h("input", { type: "color", class: "color", id: uid("accent") });
  input.addEventListener("input", () => {
    document.documentElement.style.setProperty("--accent", input.value);
  });
  input.addEventListener("change", () => void save({ accent_color: input.value }, "accent_color"));
  bind((s) => (input.value = s.accent_color));
  return group("Appearance", null, card(row("Accent colour", "Used for switches, focus and highlights.", input, "accent_color").el));
}

function aboutGroup(status: Status): { el: HTMLElement; setError(msg: string | null): void } {
  const last = h("span", { class: "val mono" });
  const setLast = (msg: string | null): void => {
    last.textContent = msg ?? "None";
    last.classList.toggle("bad", !!msg);
  };
  setLast(status.last_error);
  const info = (label: string, value: HTMLElement | string): HTMLElement =>
    h("div", { class: "row info" }, h("p", { class: "label" }, label), typeof value === "string" ? h("span", { class: "val mono" }, value) : value);
  return {
    el: group("About", null, card(info("Version", status.version), info("Data folder", status.data_dir), info("Last error", last))),
    setError: setLast,
  };
}

// ---------------------------------------------------------------- page

async function main(): Promise<void> {
  const app = document.getElementById("app");
  if (!app) return;
  const header = buildHeader();
  app.append(header.el);

  let engine: ReturnType<typeof engineGroup> | undefined;
  let about: ReturnType<typeof aboutGroup> | undefined;
  const onEvent = (e: AppEvent): void => {
    switch (e.type) {
      case "state_changed":
        header.setState(e.state);
        return void refreshMic();
      case "level":
        return feedLevel(e.rms);
      case "pasted":
        return about?.setError(null);
      case "engine":
        return engine?.setRunning(e.running);
      case "settings_changed":
        void reload();
        return void refreshMic();
      case "error":
        about?.setError(`${e.stage}: ${e.message}`);
        if (e.stage === "microphone") setError("input_device", e.message);
        return;
    }
  };
  // Listen first so no event between the first read and the listener is lost.
  await onAppEvent(onEvent);

  const [status] = await Promise.all([getStatus(), reload()]);
  header.setState(status.state);
  if (status.hotkeys_paused) void resumeHotkeys(); // left over from a window that died while recording a combination
  engine = engineGroup(status);
  about = aboutGroup(status);

  // Everything is built before anything is shown, so the page does not jump.
  const placed: (Section & { order: number })[] = [
    { id: "dictation", title: "Dictation", el: dictationGroup(), order: 10 },
    { id: "microphone", title: "Microphone", el: micGroup(), order: 20 },
    { id: "engine", title: "Engine", el: engine.el, order: 900 },
    { id: "appearance", title: "Appearance", el: appearanceGroup(), order: 910 },
    { id: "about", title: "About", el: about.el, order: 920 },
  ];
  const known = new Map(frontendModules.map((m) => [m.name, m as Placed]));
  for (const info of status.modules) {
    const mod = known.get(info.name);
    const at = { ...PLACED[info.name], ...(mod?.order !== undefined && { order: mod.order }), ...(mod?.section && { section: mod.section }) };
    const target = at.section ? placed.find((p) => p.id === at.section) : undefined;
    const block = await moduleBlock(info, mod, target ? "h3" : "h2");
    if (target) target.el.append(block);
    else placed.push({ id: info.name, title: mod?.title ?? titleCase(info.name), el: block, order: at.order ?? 500 });
  }

  // Welcome and setup come first, for as long as they are needed.
  const setup = h("div", { class: "setup" });
  let setupNeeded = false;
  for (const info of status.modules) {
    const mount = known.get(info.name)?.mountSetup;
    if (mount && (await mount(setup).catch(() => false))) setupNeeded = true;
  }
  let shell: Shell | undefined;
  const welcome = firstRunCard(status.modules.some((m) => m.name === "refinement"), () => {
    if (setupNeeded) shell?.rename("welcome", "Setup");
    else shell?.remove("welcome");
    shell?.select("dictation");
  });
  if (setupNeeded || welcome) {
    // The welcome card carries its own heading.
    const first = h("section", { class: "group" }, ...(welcome ? [] : [h("h2", {}, "Setup")]), ...(setupNeeded ? [setup] : []), ...(welcome ? [welcome] : []));
    placed.push({ id: "welcome", title: welcome ? "Welcome" : "Setup", el: first, order: 0 });
  }
  placed.sort((a, b) => a.order - b.order);
  shell = buildShell(placed, placed[0].id);
  app.append(shell.el);
}

main().catch((e) => {
  document.getElementById("app")?.append(h("p", { class: "err boot", role: "alert" }, `Could not load settings: ${errText(e)}`));
});
