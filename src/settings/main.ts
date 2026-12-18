// Entry of the settings window (label "settings"): navigation on the left, one section at a time, every change
// saved at once. Each section shows what is needed day to day; everything else sits in closed folds.
import "../core/base.css";
import "./settings.css";
import { listen } from "@tauri-apps/api/event";
import { freeMemory, getStatus, moduleCall, onAppEvent, holdHotkeys, openModuleWindow, openPath } from "../core/ipc";
import type { AppEvent, MicMode, ModuleInfo, Status } from "../core/types";
import { frontendModules, type FrontendModule } from "../modules";
import { button, errText, fold, h, titleCase } from "../ui/dom";
import { mountFooter } from "../ui/footer";
import { mountHeader } from "../ui/header";
import { applyLook } from "../ui/theme";
import { card, group, row, select, slider, toggle, uid } from "./controls";
import { firstRunCard } from "./firstrun";
import { hotkeyRow } from "./hotkey";
import { engineGroup, type Engine } from "./engine";
import { deviceRow, feedLevel, levelMeter, refreshMic } from "./mic";
import { bodyState, pasteSummary } from "./rules";
import { storageGroup } from "./storage";
import { buildShell, type Link, type Section, type Shell } from "./shell";
import { bind, errorSlot, reload, save, setError, settings } from "./store";

/** Whisper language codes. Names come from the browser, so there is no list of names to keep. */
const LANGUAGES = "en de fr es it pt nl pl sv da no fi cs tr ru uk el hu ro ja ko zh ar hi he".split(" ");
const languageNames = new Intl.DisplayNames(["en"], { type: "language" });
const languageOptions: [string, string][] = [
  ["auto", "Detect automatically"],
  ...LANGUAGES.map((c): [string, string] => [c, languageNames.of(c) ?? c]),
];

/** Title, description (the pre-roll is the real setting) and the tooltip with the Windows side of the trade. */
const MODE_TEXT: Record<MicMode, [string, (preroll: number) => string, string]> = {
  always_open: [
    "Never miss a word",
    (ms) => (ms > 0 ? `Keeps a ${ms / 1000}-second pre-roll ring buffer, processed locally, so no first word is lost.` : "Pre-roll is 0, so the first word can be cut."),
    "Windows shows its microphone indicator all the time.",
  ],
  push_to_talk: [
    "Start on key press",
    () => "Opens the microphone on key press, free for other apps otherwise. The first syllable can be cut.",
    "Everything said before the key press and about 50 ms after it is lost.",
  ],
};

const WAITS: [string, string][] = [5, 10, 20, 30].map((n) => [String(n), `${n} seconds`]);

// ---------------------------------------------------------------- sections

function dictationGroup(): HTMLElement {
  const noField = fold(
    { key: "dictation.nofield", title: "When there is no text field" },
    row("Paste when a text field gets focus", "Holds the dictation and pastes it into the next text field. Esc cancels.", toggle((s) => s.paste_on_focus, (on) => ({ paste_on_focus: on }), "paste_on_focus"), "paste_on_focus").el,
    row("Wait up to", "How long a dictation waits for a text field.", select("paste_wait_s", WAITS, (v) => String(v), (v) => Number(v), (v) => `${v} s`), "paste_wait_s").el,
    hotkeyRow("hotkey_paste_last", "Paste last dictation", "Pastes your last dictation where the cursor is now.").el,
  );
  bind((s) => noField.setNote(pasteSummary(s.paste_on_focus, s.paste_wait_s, s.hotkey_paste_last)));
  return group(
    "Dictation",
    card(
      hotkeyRow("hotkey_ptt", "Push-to-talk", "Hold to record, release to paste. Esc cancels.").el,
      hotkeyRow("hotkey_toggle", "Toggle", "Press once to start, again to stop and paste.").el,
      row("Language", "Language you speak. Setting it improves short phrases.", select("language", languageOptions, (v) => v, (v) => v, (v) => v), "language").el,
    ),
    card(noField.el),
    card(row("Start with Windows", "Starts Trispr Flow Lite in the tray when you sign in.", toggle((s) => s.autostart, (on) => ({ autostart: on }), "autostart"), "autostart").el),
  );
}

function micGroup(): HTMLElement {
  const modes = h("div", { class: "modes", role: "radiogroup", "aria-label": "Microphone mode" });
  for (const mode of Object.keys(MODE_TEXT) as MicMode[]) {
    const input = h("input", { type: "radio", name: "mic_mode", value: mode });
    input.addEventListener("change", () => void save({ mic_mode: mode }, "mic_mode"));
    bind((s) => (input.checked = s.mic_mode === mode));
    const [title, text, more] = MODE_TEXT[mode];
    const hint = h("span", { class: "hint" });
    bind((s) => (hint.textContent = text(s.preroll_ms)));
    modes.append(h("label", { class: "mode", title: more }, input, h("span", { class: "label" }, title), hint));
  }
  const modeErr = h("p", { class: "err", role: "alert", hidden: true });
  errorSlot("mic_mode", (m) => ((modeErr.textContent = m ?? ""), (modeErr.hidden = !m)));

  const gain = row("Boost", "Raises a quiet microphone; the bar shows the effect.", h("div", { class: "row-control" }, slider("mic_gain_db", -12, 24, 1, "dB"), levelMeter()), "mic_gain_db");

  const preroll = row("Pre-roll", "Audio kept from before the key press (only in the mode Never miss a word).", slider("preroll_ms", 0, 5000, 100), "preroll_ms");
  bind((s) => ((preroll.el.querySelector("input") as HTMLInputElement).disabled = s.mic_mode !== "always_open"));
  const advanced = fold(
    { key: "mic.advanced", title: "Advanced", note: "Pre-roll and grace time" },
    preroll.el,
    row("Grace time", "Keeps recording this long after release, so the last word stays.", slider("grace_ms", 0, 2000, 50), "grace_ms").el,
  );
  return group("Microphone", card(deviceRow().el, h("div", { class: "row stack" }, h("p", { class: "label" }, "Mode"), modes, modeErr), gain.el), card(advanced.el));
}

/** One module. Own section: its switch on top, its settings below (hidden while it is off). Inside another
 * section: a fold with the switch in its title line (its options stay visible, disabled while it is off: see
 * rules.ts), or one row when the module has nothing more to set. */
async function moduleBlock(info: ModuleInfo, mod: FrontendModule | undefined, nested: boolean): Promise<HTMLElement> {
  const title = mod?.title ?? titleCase(info.name);
  const host = h("fieldset", { class: "module-body" });
  let was: boolean | undefined;
  const place = (on: boolean): void => void Object.assign(host, bodyState(nested, on, host.childElementCount > 0));
  const sw = toggle(
    (s) => s.modules[info.name]?.enabled ?? info.enabled,
    (on) => ({ modules: { [info.name]: { enabled: on } } }),
    `module:${info.name}`,
    (on) => {
      place(on);
      if (was !== undefined && was !== on) mod?.onEnabledChange?.(on);
      was = on;
    },
  );
  sw.setAttribute("aria-label", title);
  const description = mod?.description ?? "Optional module.";
  if (mod?.mountSettings) {
    try {
      await mod.mountSettings(host);
    } catch (e) {
      host.replaceChildren(h("p", { class: "err pad" }, `Settings of this module did not load: ${errText(e)}`));
    }
    place(sw.checked);
  }
  const head = row(nested ? title : "Enabled", description, sw, `module:${info.name}`, mod?.help).el;
  if (!nested) return h("section", { class: "group" }, h("h2", {}, title), card(head, host));
  if (!mod?.mountSettings) return card(head);
  const err = h("p", { class: "err pad", role: "alert", hidden: true });
  errorSlot(`module:${info.name}`, (m) => ((err.textContent = m ?? ""), (err.hidden = !m)));
  return card(fold({ key: `module.${info.name}`, title, note: description, control: sw, help: mod.help }, err, host).el);
}

function appearanceGroup(): HTMLElement {
  const input = h("input", { type: "color", class: "color", id: uid("accent") });
  input.addEventListener("input", () => applyLook({ ...settings(), accent_color: input.value }));
  input.addEventListener("change", () => void save({ accent_color: input.value }, "accent_color"));
  bind((s) => (input.value = s.accent_color));
  const theme = select("theme", [["system", "Same as Windows"], ["light", "Light"], ["dark", "Dark"]], (v) => v, (v) => v as "system");
  return group(
    "Appearance",
    card(row("Theme", "Light, dark, or the same as Windows.", theme, "theme").el, row("Accent colour", "Used for switches, focus and highlights.", input, "accent_color").el),
  );
}

function aboutGroup(status: Status): { el: HTMLElement; tail: HTMLElement[]; setError(msg: string | null): void } {
  const last = h("span", { class: "val mono" });
  const lastRow = h("div", { class: "row-control" });
  const goto = (section: string) => (): void => void document.dispatchEvent(new CustomEvent("tfl:goto", { detail: { section } }));
  const sm = (text: string, run: () => unknown): HTMLElement => button(text, run, "btn sub sm");
  const logs = sm("Open log folder", () => openPath(`${status.data_dir}\\logs`));
  const SECTION: Record<string, string> = { refinement: "refinement", microphone: "microphone", recording: "microphone", hotkey: "dictation" };
  /** One concrete action per kind of error: the section that fixes it; for the speech engine a restart and its log. */
  const fixes = (msg: string): HTMLElement[] => {
    const stage = msg.split(":")[0];
    if (stage === "transcription" && msg.includes("not installed")) return [sm("Open setup", goto("welcome"))];
    if (stage === "transcription") return [sm("Restart engine", () => freeMemory().then(() => setLast(null))), logs];
    const to = SECTION[stage];
    return [to ? sm(`Open ${to} settings`, goto(to)) : logs];
  };
  const setLast = (msg: string | null): void => {
    last.textContent = msg ?? "None";
    last.classList.toggle("bad", !!msg);
    lastRow.replaceChildren(last, ...(msg ? fixes(msg) : []));
  };
  setLast(status.last_error);
  const info = (label: string, value: HTMLElement): HTMLElement => h("div", { class: "row" }, h("p", { class: "label" }, label), h("div", { class: "row-control" }, value));
  // The webview cannot open a link itself; the updater module opens the two files of the repository on GitHub (the files next to the exe would need a command that opens files).
  const docErr = h("span", { class: "err" });
  const link = (text: string, file: string): HTMLElement =>
    h("button", { type: "button", class: "link", onclick: () => void moduleCall("updater", "doc", { file }).then(() => (docErr.textContent = ""), (e) => (docErr.textContent = errText(e))) }, text);
  const legal = fold(
    { key: "about.legal", title: "Legal", note: "Privacy, your responsibility, licence" },
    h("div", { class: "row stack legal" },
      h("p", {}, h("b", {}, "Privacy. "), "Dictation, history, vocabulary and settings stay on this PC; the history is encrypted with Windows for your account. The app connects to the internet only when you click: Check now (GitHub, latest.json) and downloads of the engine pack, models or an app update (GitHub, Hugging Face). Those services see your IP address. No telemetry, no account."),
      h("p", {}, h("b", {}, "Your responsibility. "), "Hands-free types what it hears, including other people in calls or videos. Get their consent where the law requires it, for example when recording or transcribing a conversation."),
      h("p", {}, h("b", {}, "No warranty. "), "Free software under the MIT licence, provided \"as is\"."),
      h("p", {}, link("Licence", "LICENSE"), " · ", link("Third-party notices", "THIRD_PARTY_NOTICES.md"), " ", docErr),
    ),
  );
  const memory = fold({ key: "about.memory", title: "Memory", note: "Video and app memory" });
  mountFooter(memory.details.querySelector<HTMLElement>(".fold-body")!);
  return {
    el: group("About and updates", card(info("Version", h("span", { class: "val" }, status.version)))),
    tail: [card(h("div", { class: "row" }, h("p", { class: "label" }, "Last error"), lastRow)), card(memory.el), card(legal.el)],
    setError: setLast,
  };
}

// ---------------------------------------------------------------- page

async function main(): Promise<void> {
  const app = document.getElementById("app");
  if (!app) return;
  const header = h("header", {});
  app.append(header);
  mountHeader(header);

  let engine: Engine | undefined;
  let shell: Shell | undefined;
  let about: ReturnType<typeof aboutGroup> | undefined;
  const onEvent = (e: AppEvent): void => {
    switch (e.type) {
      case "state_changed":
        if (e.state !== "recording") feedLevel(null);
        return void refreshMic();
      case "level":
        return feedLevel(e.rms);
      case "pasted":
        return about?.setError(null);
      case "engine":
        return engine?.refresh();
      case "settings_changed":
        void reload().then(() => shell?.sync());
        engine?.refresh();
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
  if (status.hotkeys_paused) void holdHotkeys(false); // left over from a window that died while recording a combination
  engine = engineGroup();
  about = aboutGroup(status);

  // Everything is built before anything is shown, so the page does not jump.
  const placed: (Section & { order: number })[] = [
    { id: "dictation", title: "Dictation", el: dictationGroup(), order: 10, category: "Dictation" },
    { id: "microphone", title: "Microphone", el: micGroup(), order: 20, category: "Dictation" },
    { id: "engine", title: "Engine", el: engine.el, order: 900, category: "System" },
    { id: "storage", title: "Storage", el: storageGroup(status), order: 910, category: "System" },
    { id: "appearance", title: "Appearance", el: appearanceGroup(), order: 915, category: "System" },
    { id: "about", title: "About and updates", el: about.el, order: 920, category: "System" },
  ];
  const known = new Map(frontendModules.map((m) => [m.name, m]));
  const links: Link[] = [];
  // Own sections first, then the modules inside another section (a fold), then the blocks that modules put into sections.
  const mods = status.modules.map((info) => ({ info, mod: known.get(info.name) }));
  const own = async (info: ModuleInfo, mod: FrontendModule | undefined, nested: boolean): Promise<void> => {
    placed.push({ id: info.name, title: mod?.title ?? titleCase(info.name), el: await moduleBlock(info, mod, nested), order: mod?.order ?? 500, category: mod?.category ?? "More" });
  };
  for (const { info, mod } of mods.filter((m) => !m.mod?.section)) await own(info, mod, false);
  for (const { info, mod } of mods.filter((m) => m.mod?.section)) {
    const target = placed.find((p) => p.id === mod!.section);
    if (target) target.el.append(await moduleBlock(info, mod, true));
    else await own(info, mod, false);
  }
  for (const { mod } of mods) {
    for (const [id, build] of Object.entries(mod?.into ?? {})) {
      const into = placed.find((p) => p.id === id)?.el;
      const block = await build().catch(() => h("span"));
      // A block with `dataset.slot` goes into that slot of the section; the core never names a module.
      (into?.querySelector(`[data-slot="${block.dataset.slot}"]`) ?? into)?.append(block);
    }
  }
  about.el.append(...about.tail); // after what the modules put into this page
  for (const { info, mod } of mods.filter((m) => m.mod?.external)) {
    links.push({ title: mod!.title ?? titleCase(info.name), open: () => void openModuleWindow(info.name).catch(() => undefined), shown: () => settings().modules[info.name]?.enabled ?? info.enabled });
  }

  // Setup comes first, only while something is missing (it is back when something goes missing); Welcome until Done.
  const setup = h("section", { class: "group" }, h("h2", {}, "Setup"));
  let [setupNeeded, setupBusy] = [false, false];
  const needed = (on: boolean, busy: boolean): void => {
    shell?.show("setup", on);
    if (on && (!setupNeeded || (busy && !setupBusy)) && !document.getElementById("tab-welcome")) shell?.select("setup"); // not out of the first-run form
    [setupNeeded, setupBusy] = [on, busy];
  };
  for (const info of status.modules) {
    const mount = known.get(info.name)?.mountSetup;
    if (mount) await mount(setup, needed).catch(() => false);
  }
  placed.push({ id: "setup", title: "Setup", el: setup, order: 0 });
  const welcome = firstRunCard(status.modules.some((m) => m.name === "refinement"), () => {
    shell?.remove("welcome");
    shell?.select(setupNeeded ? "setup" : "dictation");
  });
  // The welcome card carries its own heading.
  if (welcome) placed.push({ id: "welcome", title: "Welcome", el: h("section", { class: "group" }, welcome), order: 1 });
  placed.sort((a, b) => a.order - b.order);
  shell = buildShell(placed, placed[0].id, links);
  shell.show("setup", setupNeeded);
  app.append(shell.el);
  // "Change under Engine": a link elsewhere asks for a section and, in it, a fold to open.
  document.addEventListener("tfl:goto", (e) => {
    const { section, foldKey } = (e as CustomEvent<{ section: string; foldKey?: string }>).detail;
    shell?.select(section);
    const fold = foldKey ? document.querySelector<HTMLDetailsElement>(`[data-fold="${foldKey}"]`) : null;
    if (fold) ((fold.open = true), fold.scrollIntoView({ block: "nearest" }));
  });
  // Asked from outside (a click on the overlay's error): `#section` of a new window, `tfl:goto` to an open one.
  // While setup is incomplete nothing else helps: Setup wins.
  const ask = (section: string): void => {
    const to = setupNeeded ? "setup" : section;
    if (document.getElementById(`tab-${to}`)) document.dispatchEvent(new CustomEvent("tfl:goto", { detail: { section: to } }));
  };
  ask(location.hash.slice(1));
  void listen<string>("tfl:goto", (e) => ask(e.payload));
  document.dispatchEvent(new Event("tfl:ready")); // a module that wanted to jump somewhere while loading may now
}

main().catch((e) => {
  document.getElementById("app")?.append(h("p", { class: "err boot", role: "alert" }, `Could not load settings: ${errText(e)}`));
});
