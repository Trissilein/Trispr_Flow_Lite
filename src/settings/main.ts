// Entry of the settings window (label "settings"): one page, grouped, every change saved at once.
import "../core/base.css";
import "./settings.css";
import { getStatus, onAppEvent, resumeHotkeys } from "../core/ipc";
import type { AppEvent, MicMode, PipelineState, Status } from "../core/types";
import { frontendModules } from "../modules";
import { card, group, row, select, slider, textField, toggle, uid } from "./controls";
import { errText, h, titleCase } from "./dom";
import { firstRunCard } from "./firstrun";
import { hotkeyRow } from "./hotkey";
import { deviceRow, feedLevel, levelMeter, refreshMic } from "./mic";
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

/** Jump links to the groups; the one in view is marked. Links of hidden groups hide too. No timers: an IntersectionObserver reports. */
function buildNav(groups: HTMLElement[]): HTMLElement {
  const links = groups.map((g) => h("a", { href: `#${g.id}` }, g.querySelector("h2")?.textContent ?? ""));
  const seen = new Set<Element>();
  const mark = (): void => {
    const now = groups.map((g) => seen.has(g)).lastIndexOf(true);
    links.forEach((l, i) => (i === now ? l.setAttribute("aria-current", "true") : l.removeAttribute("aria-current")));
  };
  const io = new IntersectionObserver(
    (entries) => {
      entries.forEach((e) => (e.isIntersecting ? seen.add(e.target) : seen.delete(e.target)));
      mark();
    },
    { rootMargin: "-96px 0px -70% 0px" },
  );
  groups.forEach((g) => io.observe(g));
  bind(() => links.forEach((l, i) => (l.hidden = groups[i].hidden)));
  return h("nav", { class: "jump", "aria-label": "Sections" }, ...links);
}

// ---------------------------------------------------------------- groups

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

async function modulesGroup(status: Status): Promise<HTMLElement[]> {
  const body: HTMLElement[] = [];
  const own: HTMLElement[] = [];
  const known = new Map(frontendModules.map((m) => [m.name, m]));
  for (const info of status.modules) {
    const mod = known.get(info.name);
    const title = mod?.title ?? titleCase(info.name);
    const desc = mod?.description ?? "Optional module.";
    // Long content gets a group of its own; the switch stays in the Modules card.
    const standalone = mod?.placement === "group";
    const host = h("div", { class: standalone ? "module-body own" : "module-body" });
    const wrap = standalone ? group(title, null, card(host)) : null;
    let was: boolean | undefined;
    const sw = toggle(
      (s) => s.modules[info.name]?.enabled ?? info.enabled,
      (on) => ({ modules: { [info.name]: { enabled: on } } }),
      `module:${info.name}`,
      (on) => {
        host.hidden = !on || !host.childElementCount;
        if (wrap) wrap.hidden = !on;
        if (was !== undefined && was !== on) mod?.onEnabledChange?.(on);
        was = on;
      },
    );
    body.push(row(title, desc, sw, `module:${info.name}`).el);
    if (wrap) own.push(wrap);
    else body.push(host);
    if (mod?.mountSettings) {
      try {
        await mod.mountSettings(host);
      } catch (e) {
        host.replaceChildren(h("p", { class: "err" }, `Settings of this module did not load: ${errText(e)}`));
      }
      host.hidden = !sw.checked || !host.childElementCount;
    }
  }
  if (!body.length) body.push(h("p", { class: "empty" }, "This build has no optional modules."));
  return [group("Modules", "Optional features. Switch off what you do not use.", card(...body)), ...own];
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
      row(
        "Longest recording",
        "A recording ends by itself after this time, in case a toggle is left on.",
        select("max_take_s", TAKE_OPTIONS, String, Number, (v) => `${v} seconds`),
        "max_take_s",
      ).el,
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
  const content = h("div", { class: "content" });
  app.append(content);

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

  // Cards on top only when there is something to do; both are settled before anything is shown, so the page does not jump.
  const setup = h("div", { class: "setup" });
  const compiled = new Set(status.modules.map((m) => m.name));
  let setupNeeded = false;
  for (const m of frontendModules) {
    if (compiled.has(m.name) && m.mountSetup && (await m.mountSetup(setup).catch(() => false))) setupNeeded = true;
  }
  const welcome = firstRunCard(status.modules.some((m) => m.name === "refinement"));
  const [modules, ...own] = await modulesGroup(status);
  const groups = [dictationGroup(), micGroup(), modules, engine.el, appearanceGroup(), about.el, ...own];
  header.el.append(buildNav(groups));
  content.append(...(setupNeeded ? [setup] : []), ...(welcome ? [welcome] : []), ...groups);
}

main().catch((e) => {
  document.getElementById("app")?.append(h("p", { class: "err boot", role: "alert" }, `Could not load settings: ${errText(e)}`));
});
