// Updates, a closed fold in the Engine section: one status line with "Check now" (Checking..., then "Checked
// HH:MM", plus "update available" when the app has one), then one row each for the app, the speech model, the speech
// engine, the refinement model and the refinement runtime: muted label, monospace value and one status chip in a
// column of its own (glyph and short text, the long text in the tooltip). Only the app is looked up online; the engine
// and the runtime come with app updates. Inside the engine and runtime rows: the versions on this PC and the build that
// comes with the app (Install, Use, Delete with a second click; the UI sends id and version only). `mountSetupCard` is
// the first-run card ("setup needed" -> Download -> progress -> ready) for the top of the settings window. No timer: the
// section listens to `tfl:updater`, which the module sends on every change and at most four times a second while
// downloading.
import { listen } from "@tauri-apps/api/event";
import { engineInfo, moduleCall, openPath } from "../../core/ipc";
import type { EngineReport } from "../../core/types";
import { button, errText, fold, h } from "../../ui/dom";
import type { FrontendModule } from "../index";
import { modelTable, type Model } from "./models";
import "./updater.css";

type ItemState =
  | "current" | "update" | "unsafe" | "missing" | "pending" | "failed"
  | "external" | "unavailable" | "blocked" | "off";

interface Item {
  title: string;
  version: string;
  installed: string | null;
  state: ItemState;
  reason: string | null;
  /** Only for "external": what serves the component and the folder to open. */
  path: string | null;
  folder: string | null;
}

export interface UpdaterStatus {
  line: string;
  busy: boolean;
  live: { phase: "idle" | "checking" | "downloading" | "testing"; title: string; done: number; total: number; error: string | null; note: string | null };
  setup_needed: boolean;
  setup_ready: boolean;
  setup_size: number;
  /** Bytes the "Download" of the Updates section takes: everything over 200 MB that is not setup. */
  consent_size: number;
  components: Item[];
  /** The model picker's entries (manifest components with `choice`). */
  models: Model[];
  /** The app's own update as the last "Check now" found it (memory only); null before the first. */
  app: AppVerdict | null;
  /** This app's version. */
  version: string;
  /** When the tray asked to see a check (ms), 0 never. */
  show: number;
  /** Speech engine and refinement runtime: the versions on this PC and the app's own build, newest first. */
  versions: { id: string; title: string; rows: Version[] }[];
}

interface Version {
  version: string;
  size: number;
  state: "used" | "installed" | "available" | "listed";
  /** The build of the built-in manifest. */
  tested: boolean;
}

const VERSION_TEXT: Record<Version["state"], [string, string?]> = { used: ["In use", "ok"], installed: ["Installed"], available: ["Available"], listed: ["No Windows build"] };

interface AppVerdict {
  state: "ok" | "newer" | "unknown" | "error";
  text: string;
  /** The new version when `state` is "newer". */
  version: string | null;
  /** When the check ran (ms). */
  at: number;
}

/** What a row says: text (glyph and a short word), tone ("", "ok" accent, "warn" amber) and the long text for the tooltip. Glyphs, never red. */
type Chip = [text: string, tone: "" | "ok" | "warn", tip: string];
const WARN = "⚠\uFE0E"; // text presentation, not the emoji
const UP: Chip = ["✓ Up to date", "", "Matches the build that comes with this app."];
const pinned = (tip: string): Chip => ["– Pinned", "", tip];
/** A component that is not settled yet: short text and a default tooltip (the module's reason wins). */
const WAITING: Record<string, [string, string]> = {
  update: ["– Update waiting", "A newer build that comes with this app is waiting to be downloaded."],
  unsafe: ["– Update required", "The installed version is too old to keep; the build that comes with this app is installed next."],
  missing: ["– Not installed", "Not downloaded yet."],
  pending: ["– Ready to switch", "Ready; it is switched in when dictation is idle."],
  unavailable: ["– No release yet", "Not published for download yet."],
  failed: [`${WARN} Check failed`, "It failed its self-test; the previous version stays."],
  blocked: [`${WARN} Not possible here`, "This PC cannot run it."],
};

const call = (method: string, args: unknown = null) => moduleCall<UpdaterStatus>("updater", method, args);

/** Status pushes from Rust; `fn` gets every new status. */
export const onStatus = (fn: (s: UpdaterStatus) => void): void => void listen<UpdaterStatus>("tfl:updater", (e) => fn(e.payload));

export const gb =(bytes: number) => (bytes >= 1e9 ? `${(bytes / 1e9).toFixed(1)} GB` : `${Math.max(1, Math.round(bytes / 1e6))} MB`);

/** Progress bar plus text; hidden unless a download or test runs. */
function progress(): { node: HTMLElement; show(s: UpdaterStatus): void } {
  const bar = h("progress", { class: "up-progress", max: 1, value: 0 });
  const text = h("span", { class: "hint" });
  const cancel = button("Cancel", () => call("cancel"), "btn sub sm");
  const node = h("div", { class: "up-live", hidden: true }, bar, text, cancel);
  return {
    node,
    show(s) {
      const { phase, done, total, title } = s.live;
      node.hidden = !s.busy || phase === "idle";
      cancel.hidden = phase !== "downloading";
      if (phase === "downloading" && total > 0) {
        bar.max = total;
        bar.value = done;
        text.textContent = `${title}: ${gb(done)} of ${gb(total)}`;
      } else {
        bar.removeAttribute("value"); // indeterminate while checking or testing
        text.textContent = phase === "testing" ? `Testing ${title}` : "Checking";
      }
    },
  };
}

/** The chip of one component row. `online`: engine and runtime, whose build comes with the app; models are never checked. */
function rowChip(parts: Item[], value: string, online: boolean): Chip {
  if (value === "Off") return ["– Off", "", "Switched off."];
  const todo = parts.find((c) => WAITING[c.state]);
  if (todo) {
    const [text, tip] = WAITING[todo.state];
    return [text, text.startsWith(WARN) ? "warn" : "", todo.reason ?? tip];
  }
  if (parts.some((c) => c.state === "external")) return pinned("Your own folder or file; it is not managed or checked here.");
  if (!online) return pinned("Models are not checked online; they change when you pick another.");
  const old = parts.find((c) => c.installed && c.installed !== c.version);
  return old ? pinned(`You use ${old.installed}; this app comes with ${old.version}.`) : UP;
}

const chip = ([text, tone, tip]: Chip): HTMLElement => h("span", { class: "tag", "data-tone": tone, title: tip }, text);

/** The four component rows, each an expander: what runs (from `engine_info`), the chip, and inside `body` (the versions, or the model's details). */
function rows(s: UpdaterStatus, info: EngineReport | null, body: (label: string) => HTMLElement): HTMLElement[] {
  const w = info?.whisper;
  const r = info?.modules.find((m) => m.module === "refinement");
  const get = (label: string) => r?.items.find((i) => i.label === label)?.value ?? "none";
  const defs: [string, string, boolean][] = [
    ["Speech model", w?.model ?? "none found", false],
    ["Speech engine", w ? `whisper.cpp ${w.version}` : "", true],
    ["Refinement model", r ? get("Model") : "Off", false],
    ["Refinement runtime", r ? get("Runtime") : "Off", true],
  ];
  return defs.map(([label, value, online]) => {
    const parts = s.components.filter((c) => c.title.startsWith(label));
    const own = parts.find((c) => c.state === "external" && c.folder);
    const f = fold({ key: `updates.${label}`, title: label, note: value }, body(label));
    const v = f.details.querySelector(".hint");
    v?.classList.add("up-v");
    v?.setAttribute("title", value);
    f.details.querySelector("summary")?.append(...(own ? [button("Open folder", () => openPath(own.folder ?? ""), "link")] : []), chip(rowChip(parts, value, online)));
    return f.el;
  });
}

/** The app's own row: this version, the chip, "Install and restart" when a newer one is there. */
function appRow(s: UpdaterStatus, install: () => void): HTMLElement {
  const a = s.app;
  const go = a?.state === "newer" ? button("Install and restart", install, "btn sm") : null;
  if (go) go.disabled = s.busy;
  const c: Chip = !a
    ? ["– Not checked", "", "Click Check now to look for a new app version."]
    : a.state === "newer"
      ? [`↑ ${a.version} available`, "ok", a.text]
      : a.state === "ok"
        ? ["✓ Up to date", "", a.text]
        : a.state === "unknown"
          ? ["– No release yet", "", a.text]
          : [`${WARN} Check failed`, "warn", a.text];
  return h("div", { class: "up-app" }, h("span", { class: "label" }, "App"), h("span", { class: "hint up-v" }, `Trispr Flow Lite ${s.version}`), go, chip(c));
}

/** The outcome of the last check, stated plainly; it stays until the next one. A failure is the App row's chip. */
function outcome(s: UpdaterStatus): string {
  if (!s.app) return "Not checked yet";
  return `Checked ${new Date(s.app.at).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" })}${s.app.state === "newer" ? " · update available" : ""}`;
}

async function mountSettings(host: HTMLElement): Promise<void> {
  const line = h("p", { class: "label", role: "status" }, "Updates are off.");
  const note = h("p", { class: "hint" });
  const bar = progress();
  const list = h("div", { class: "up-list" });
  // The promise ends with the check, so the button stays disabled meanwhile.
  const check = button("Check now", () => new Promise<void>((end) => (begin(Date.now()), (done = end), call("check").then(render, (e) => ((since = 0), (err = errText(e)), end(), last && render(last))))), "btn sub sm");
  const fetchBig = button("Download", () => call("install").then(render));
  fetchBig.hidden = true;
  let info: EngineReport | null = null;
  let last: UpdaterStatus | undefined;
  // A check in progress: since = when it began (0 none). "Checking…" shows for at least 400 ms and until the result is in.
  let since = 0;
  let from = 0;
  let seenBusy = false;
  let err = "";
  let ready = false;
  let wanted = false;
  let shown = 0;
  const begin = (at: number): void => ((since = at), (from = Date.now()), (seenBusy = false), (err = ""), line.replaceChildren("Checking…"));
  const go = (): void => void document.dispatchEvent(new CustomEvent("tfl:goto", { detail: { section: "engine", foldKey: "module.updater" } }));
  let done: (() => void) | undefined;
  let wasBusy = false;
  const readInfo = (): void => void engineInfo().then((i) => ((info = i), last && render(last)), () => undefined);
  // The version whose Delete waits for a second click.
  let ask = "";
  const fail = (e: unknown): void => (last && render(last), line.classList.add("warn"), void (line.textContent = errText(e)));
  const act = (method: string, id: string, version: string): Promise<void> =>
    call(method, { id, version }).then((s) => ((ask = ""), render(s)), (e) => ((ask = ""), fail(e)));
  const head = (): HTMLElement => h("li", { class: "md-item md-head", "aria-hidden": "true" }, ...["Version", "Size", "State", "", ""].map((t) => h("span", {}, t)));
  function versionRow(id: string, v: Version, busy: boolean): HTMLElement {
    const key = `${id} ${v.version}`;
    const [text, tone] = v.state === "listed" && v.tested ? ["Not published"] : VERSION_TEXT[v.state];
    const main = v.state === "installed" ? button("Use", () => act("use", id, v.version), "btn sm") : v.state === "available" ? button("Install", () => act("download", id, v.version), "btn sub sm") : null;
    if (main?.textContent === "Install") main.title = `Downloads ${gb(v.size)}, checks it and runs its self-test. Use switches to it.`;
    const del = v.state !== "installed" ? null : ask === key ? button("Confirm", () => act("delete", id, v.version), "btn danger sm") : button("Delete", () => ((ask = key), last && render(last)), "link md-del");
    for (const b of [main, del]) if (b) b.disabled = busy;
    return h("li", { class: "md-item" }, h("div", {}, h("span", { class: "label" }, v.version), h("p", { class: "hint" }, v.tested ? "comes with this app" : "")), h("span", { class: "md-size" }, v.size ? gb(v.size) : ""), h("span", { class: "tag", "data-tone": tone }, text), h("span", { class: "md-act" }, main), h("span", { class: "md-more" }, del));
  }

  /** Inside a row: the version table of an engine or runtime, or the table of the models. */
  const body = (label: string): HTMLElement => {
    const c = last?.versions.find((v) => v.title.startsWith(label));
    if (c) return h("div", { class: "pad up" }, h("ul", { class: "up-vl" }, head(), ...c.rows.map((v) => versionRow(c.id, v, !!last?.busy))));
    const group = label.startsWith("Speech") ? "model_path" : "modules.refinement.model_path";
    return h("div", { class: "pad up" }, last ? modelTable(group, last, render) : "");
  };

  /** Switched off: the options stay, disabled (fold rule); nothing to list. */
  const off = (): void => {
    line.textContent = "Updates are off.";
    list.replaceChildren();
  };
  function render(s: UpdaterStatus): void {
    if (wasBusy && !s.busy) readInfo(); // a download or switch-in may have changed what runs
    wasBusy = s.busy;
    last = s;
    // The tray asked: show the fold and treat the check it started as ours.
    if (s.show && s.show !== shown && Date.now() - s.show < 5000) ((shown = s.show), begin(s.show), (wanted = true), ready && go());
    seenBusy ||= s.busy;
    if (since && ((s.app && s.app.at >= since) || (seenBusy && !s.busy) || err)) {
      const wait = from + 400 - Date.now();
      if (wait > 0) setTimeout(() => last && render(last), wait);
      else ((since = 0), done?.(), (done = undefined));
    }
    const checking = !!since || s.live.phase === "checking";
    line.textContent = err ? `Check failed: ${err}` : checking ? "Checking…" : s.busy || s.live.error || !s.app ? s.line || "Not checked yet" : outcome(s);
    line.classList.toggle("warn", !!err || !!s.live.error);
    note.textContent = [s.live.note, "Check now looks for a new app version and downloads nothing. The speech engine and the refinement runtime come with app updates."].filter(Boolean).join(" ");
    bar.show(s);
    bar.node.hidden ||= checking; // the line says it
    check.disabled = s.busy;
    fetchBig.hidden = !(s.consent_size > 0) || s.busy;
    fetchBig.textContent = `Download (${gb(s.consent_size)})`;
    list.replaceChildren(appRow(s, () => void call("app_install").then(render, fail)), ...rows(s, info, body));
  }

  host.append(h("div", { class: "pad up" }, h("div", { class: "up-head" }, line, check, fetchBig), note, bar.node, list));
  const load = (): Promise<void> => (readInfo(), call("status").then(render, off));
  await load();
  onStatus(render);
  window.addEventListener("focus", readInfo);
  document.addEventListener("tfl:ready", () => ((ready = true), wanted && go()));
  reload = load;
}

let reload: (() => Promise<void>) | undefined;

/**
 * First-run card: renders into `host` only while the speech engine or model
 * is missing. One "Download" button, progress, then "Ready". Returns false
 * when nothing is needed (the caller may then remove `host`).
 */
export async function mountSetupCard(host: HTMLElement): Promise<boolean> {
  let s: UpdaterStatus;
  try {
    s = await call("status");
  } catch {
    return false; // module switched off or not in this build: manual paths apply
  }
  if (!s.setup_needed) return false;
  const title = h("h3", {}, "Setup needed");
  const text = h("p", { class: "hint" });
  const bar = progress();
  const go = button("Download", () => call("setup").then(render), "btn");

  function render(n: UpdaterStatus): void {
    s = n;
    if (!n.setup_needed) {
      title.textContent = "Ready";
      text.textContent = "Speech engine and model are installed. Hold the dictation key and speak.";
      go.hidden = true;
      bar.node.hidden = true;
      return;
    }
    text.textContent = n.setup_ready ? `Speech engine and model are missing. One download of ${gb(n.setup_size)}, all kept on this PC.` : n.line;
    go.hidden = !n.setup_ready || n.busy;
    bar.show(n);
  }

  host.append(h("section", { class: "card pad up" }, title, text, bar.node, h("div", { class: "up-actions" }, go)));
  render(s);
  onStatus(render);
  return true;
}

export const updater: FrontendModule = {
  name: "updater",
  order: 900,
  section: "engine",
  title: "Updates",
  description: "Engine, models and runtime; checks for a new app version.",
  mountSettings,
  onEnabledChange: (on) => on && void reload?.(),
  mountSetup: mountSetupCard,
};
