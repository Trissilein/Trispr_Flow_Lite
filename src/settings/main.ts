// Entry of the settings window (label "settings"): one page, grouped, every change saved at once.
import "../core/base.css";
import "./settings.css";
import { getStatus, listInputDevices, onAppEvent } from "../core/ipc";
import type { AppEvent, MicMode, PipelineState, Status } from "../core/types";
import { frontendModules, type FrontendModule } from "../modules";
import { card, fillSelect, group, row, select, slider, textField, toggle, uid } from "./controls";
import { errText, h, titleCase } from "./dom";
import { hotkeyField } from "./hotkey";
import { bind, errorSlot, reload, save, setError, settings } from "./store";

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

/** Shown when a module does not provide its own title and line. */
const MODULE_FALLBACK: Record<string, [string, string]> = {
  overlay: ["Overlay", "Small floating indicator that shows what the app is doing."],
  refinement: ["Refinement", "Tidy the text with a local language model before it is pasted."],
};

type ModuleMeta = FrontendModule & { title?: string; description?: string };

// ---------------------------------------------------------------- header

function buildHeader(): { el: HTMLElement; setState(s: PipelineState): void; setLevel(rms: number): void } {
  const dot = h("span", { class: "dot", "data-state": "idle" });
  const text = h("span", {}, STATE_TEXT.idle);
  const bar = h("i");
  let shown = 0;
  const el = h(
    "header",
    { class: "top" },
    h("h1", {}, "Trispr Flow Lite"),
    h(
      "div",
      { class: "live" },
      h("p", { class: "state", role: "status" }, dot, text),
      h("div", { class: "meter", "aria-hidden": "true" }, bar),
    ),
  );
  const setLevel = (rms: number): void => {
    const raw = Math.min(1, Math.max(0, (20 * Math.log10(Math.max(rms, 1e-5)) + 60) / 60));
    shown = Math.max(raw, shown - 0.1);
    bar.style.transform = `scaleX(${shown})`;
  };
  return {
    el,
    setState(s) {
      dot.dataset.state = s;
      text.textContent = STATE_TEXT[s];
      if (s !== "recording") {
        shown = 0;
        bar.style.transform = "scaleX(0)";
      }
    },
    setLevel,
  };
}

// ---------------------------------------------------------------- groups

function hotkeyRow(key: "hotkey_ptt" | "hotkey_toggle", label: string, hint: string): HTMLElement {
  const other = key === "hotkey_ptt" ? "hotkey_toggle" : "hotkey_ptt";
  const id = uid("hotkey");
  const f = hotkeyField(
    id,
    (combo) => {
      setError(key, null);
      setError(other, null);
      if (combo === settings()[other]) return setError(key, "Push-to-talk and toggle need different hotkeys.");
      void save({ [key]: combo }, key);
    },
    (msg) => setError(key, msg),
  );
  bind((s) => f.show(s[key]));
  return row(label, hint, f.button, key).el;
}

function dictationGroup(): HTMLElement {
  return group(
    "Dictation",
    null,
    card(
      hotkeyRow("hotkey_ptt", "Push-to-talk", "Hold to record, release to paste. Click, then press the new combination. Esc cancels."),
      hotkeyRow("hotkey_toggle", "Toggle", "Press once to start, again to stop and paste."),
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
  const device = h("select", { class: "select", id: uid("device") });
  let names: string[] = [];
  const fill = (): void => {
    const saved = settings().input_device ?? "";
    const match = names.find((n) => n.toLowerCase().includes(saved.toLowerCase())) ?? saved;
    fillSelect(device, [["", "Windows default"], ...names.map((n): [string, string] => [n, n])], saved ? match : "", (v) => `${v} (not connected)`);
  };
  // Devices come and go: read the list again when the window gets focus (no timer).
  const refreshDevices = async (): Promise<void> => {
    names = await listInputDevices().catch(() => names);
    fill();
  };
  device.addEventListener("change", () => void save({ input_device: device.value || null }, "input_device"));
  bind(fill);
  window.addEventListener("focus", () => void refreshDevices());
  void refreshDevices();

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
      row("Input device", "The microphone to record from.", device, "input_device").el,
      h("div", { class: "row stack" }, h("p", { class: "label" }, "Mode"), modes, modeErr),
      preroll.el,
      row("Grace time", "Recording continues this long after you release the key, so the last word is not cut.", slider("grace_ms", 2000, 50), "grace_ms").el,
    ),
  );
}

async function modulesGroup(status: Status): Promise<HTMLElement> {
  const body: HTMLElement[] = [];
  const known = new Map<string, ModuleMeta>(frontendModules.map((m) => [m.name, m]));
  for (const info of status.modules) {
    const mod = known.get(info.name);
    const fallback = MODULE_FALLBACK[info.name];
    const title = mod?.title ?? fallback?.[0] ?? titleCase(info.name);
    const desc = mod?.description ?? fallback?.[1] ?? "Optional module.";
    const host = h("div", { class: "module-body" });
    const sw = toggle(
      (s) => s.modules[info.name]?.enabled ?? info.enabled,
      (on) => ({ modules: { [info.name]: { enabled: on } } }),
      `module:${info.name}`,
      (on) => (host.hidden = !on || !host.childElementCount),
    );
    const head = row(title, desc, sw, `module:${info.name}`);
    head.el.classList.add("module-head");
    body.push(h("div", { class: "card module" }, head.el, host));
    if (mod?.mountSettings) {
      try {
        await mod.mountSettings(host);
      } catch (e) {
        host.replaceChildren(h("p", { class: "err" }, `Settings of this module did not load: ${errText(e)}`));
      }
      host.hidden = !sw.checked || !host.childElementCount;
    }
  }
  if (!body.length) body.push(card(h("p", { class: "empty" }, "This build has no optional modules.")));
  return group("Modules", "Optional features. Switch off what you do not use.", ...body);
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
  const advanced = h(
    "details",
    { class: "advanced" },
    h("summary", {}, "Advanced"),
    card(
      row("Engine folder", "Folder with whisper-server. Empty uses the built-in location.", textField("engine_dir", "Default"), "engine_dir").el,
      row("Model file", "Whisper model (.bin). Empty uses the default model.", textField("model_path", "Default"), "model_path").el,
    ),
  );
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
    ),
    advanced,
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
  const main = h("div", { class: "content" });
  app.append(main);

  let engine: ReturnType<typeof engineGroup> | undefined;
  let about: ReturnType<typeof aboutGroup> | undefined;
  const hotkeyErrors = (message: string): void => {
    // "<hotkey> is in use by another app (...)", several joined by "; ".
    const s = settings();
    for (const part of message.split("; ")) {
      // The part in brackets is a debug dump of the shortcut library; About keeps the full text.
      setError(part.startsWith(s.hotkey_toggle) ? "hotkey_toggle" : "hotkey_ptt", part.replace(/ \(.*\)$/, ""));
    }
  };
  const onEvent = (e: AppEvent): void => {
    switch (e.type) {
      case "state_changed":
        return header.setState(e.state);
      case "level":
        return header.setLevel(e.rms);
      case "pasted":
        return about?.setError(null);
      case "engine":
        return engine?.setRunning(e.running);
      case "settings_changed":
        return void reload();
      case "error":
        about?.setError(`${e.stage}: ${e.message}`);
        if (e.stage === "hotkey") hotkeyErrors(e.message);
        else if (e.stage === "microphone") setError("input_device", e.message);
        return;
    }
  };
  // Listen first so no event between the first read and the listener is lost.
  await onAppEvent(onEvent);

  const [status] = await Promise.all([getStatus(), reload()]);
  header.setState(status.state);
  engine = engineGroup(status);
  about = aboutGroup(status);
  main.append(dictationGroup(), micGroup(), await modulesGroup(status), engine.el, appearanceGroup(), about.el);
}

main().catch((e) => {
  document.getElementById("app")?.append(h("p", { class: "err boot", role: "alert" }, `Could not load settings: ${errText(e)}`));
});
