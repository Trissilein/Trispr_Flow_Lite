// Updates, a closed fold in the Engine section: ONE row. "Trispr Flow Lite <version>", one status chip (✓ Up to
// date, ↑ <v> available, – No release yet, ⚠ Check failed; the long text in the tooltip), "Install and restart" when
// a newer app is there and "Check now". Only the app is looked up online; the speech engine and the refinement
// runtime are the build that comes with the app. `componentBlock` is what the module adds to the Engine and
// Refinement sections: one line for the engine or runtime (what is installed, chip, Open folder) and the model
// list. `mountSetupCard` is the Setup page ("setup needed" -> Download -> progress), shown only while something is missing; `storageCard`
// is the models folder (In use table, probe table, Copy) and "Check and repair": the block `models` of the Storage section. No timer: the section listens to `tfl:updater`, which the module sends on every change and at
// most four times a second while downloading.
import { listen } from "@tauri-apps/api/event";
import { sourceText, shown, statusName } from "../../core/inuse";
import { engineInfo, getStatus, moduleCall, onAppEvent, openPath, pickFile, pickFolder } from "../../core/ipc";
import type { PathInUse } from "../../core/types";
import { row } from "../../settings/controls";
import { button, errText, fold, h } from "../../ui/dom";
import type { FrontendModule } from "../index";
import { modelTable, type Model } from "./models";
import { gb, place, status, summary, type ProbeRow } from "./probe";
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

/** One line per component of the last run. A failure is red only while dictation cannot work; else it is a note. */
function partText(s: UpdaterStatus): { red: string; note: string } {
  const rows = s.live.parts.map((p) => ({ f: p.state === "failed", t: p.state === "failed" ? (p.message ?? "") : `${p.title}: ${p.state}` }));
  const join = (red: boolean): string => rows.filter((r) => (r.f && s.setup_needed) === red).map((r) => r.t).join("\n");
  return { red: [s.live.error, join(true)].filter(Boolean).join("\n"), note: join(false) };
}

export interface UpdaterStatus {
  line: string;
  busy: boolean;
  live: { phase: "idle" | "checking" | "downloading" | "testing"; title: string; done: number; total: number; error: string | null; note: string | null; parts: { id: string; title: string; state: "ok" | "repaired" | "failed"; message: string | null }[] };
  setup_needed: boolean;
  /** The error names the Visual C++ runtime: "Get the runtime" opens Microsoft's page. */
  runtime_missing: boolean;
  setup_ready: boolean;
  setup_size: number;
  /** The folder the components live in, and the last look into a folder (null before one). */
  models_dir: string;
  log_dir: string;
  probe: { dir: string; apply: boolean; rows: ProbeRow[] } | null;
  /** What a setup download fetches, by title: only what is missing. */
  setup_names: string[];
  components: Item[];
  /** The model picker's entries (manifest components with `choice`). */
  models: Model[];
  /** The app's own update as the last "Check now" found it (memory only); null before the first. */
  app: AppVerdict | null;
  /** This app's version. */
  version: string;
  /** When the tray asked to see a check (ms), 0 never. */
  show: number;
}

interface AppVerdict {
  state: "ok" | "newer" | "unknown" | "error";
  text: string;
  /** The new version when `state` is "newer". */
  version: string | null;
  /** When the check ran (ms). */
  at: number;
}

/** What a chip says: text (glyph and a short word), tone ("", "ok" accent, "warn" amber) and the long text for the tooltip. Glyphs, never red. */
type Chip = [text: string, tone: "" | "ok" | "warn", tip: string];
const WARN = "⚠︎"; // text presentation, not the emoji
const chip = ([text, tone, tip]: Chip): HTMLElement => h("span", { class: "tag", "data-tone": tone, title: tip }, text);

const call = (method: string, args: unknown = null) => moduleCall<UpdaterStatus>("updater", method, args);

/** Status pushes from Rust; `fn` gets every new status. */
export const onStatus = (fn: (s: UpdaterStatus) => void): void => void listen<UpdaterStatus>("tfl:updater", (e) => fn(e.payload));

export { gb };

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

/** The chip of the engine or runtime in use: what is installed, or what is not settled yet. */
function packChip(c: Item | undefined): Chip {
  if (!c || c.state === "off") return ["– Off", "", "Switched off."];
  const why = (text: string) => c.reason ?? text;
  const waiting: Partial<Record<ItemState, Chip>> = {
    update: ["– Update waiting", "", why("The build that comes with this app is waiting to be downloaded.")],
    unsafe: ["– Update required", "", why("The installed version is too old to keep; the build that comes with this app is installed next.")],
    missing: ["– Not installed", "", why("Not downloaded yet.")],
    pending: ["– Ready to switch", "", why("Ready; it is switched in when dictation is idle.")],
    unavailable: ["– No release yet", "", why("Not published for download yet.")],
    failed: [`${WARN} Check failed`, "warn", why("It failed its self-test; the previous version stays.")],
    blocked: [`${WARN} Not possible here`, "warn", why("This PC cannot run it.")],
  };
  const w = waiting[c.state];
  if (w) return w;
  if (c.state === "external") return ["– Pinned", "", "Your own folder; it is not managed or checked here."];
  return c.installed && c.installed !== c.version ? ["– Pinned", "", `You use ${c.installed}; this app comes with ${c.version}.`] : ["✓ Up to date", "", "Matches the build that comes with this app."];
}

const PACKS = {
  speech: { label: "Engine pack", item: "Speech engine", models: "Speech model", group: "model_path" },
  refinement: { label: "Runtime pack", item: "Refinement runtime", models: "Refinement model", group: "modules.refinement.model_path" },
};

/** What the updater adds to other sections: `packs` (About and updates: the engine and runtime line) and `models` (Engine: the model lists, a fold each; one for a module that is not there or off is left out). */
async function componentBlock(part: "packs" | "models"): Promise<HTMLElement> {
  const kinds = Object.keys(PACKS) as (keyof typeof PACKS)[];
  const parts = kinds.map((kind) => {
    const p = PACKS[kind];
    const [control, list] = [h("span", { class: "row-control" }), h("div", { class: "pad up" })];
    const line = row(p.label, "", control).el;
    const el = part === "packs" ? line : fold({ key: `models.${kind}`, title: p.models, note: "Pick, download or delete" }, list).el;
    return (s: UpdaterStatus): HTMLElement => {
      const c = s.components.find((x) => x.title === p.item);
      el.hidden = !c || (part === "models" && kind !== "speech" && c.state === "off");
      line.querySelector(".hint")!.textContent = c?.state === "external" ? "Your own folder" : c?.installed ? `Version ${c.installed}` : "Not installed";
      control.replaceChildren(...(c?.state === "external" && c.folder ? [button("Open folder", () => openPath(c.folder ?? ""), "link")] : []), chip(packChip(c)));
      list.replaceChildren(modelTable(p.group, s, paint));
      return el;
    };
  });
  const block = h("div", { class: "card", "data-slot": "models" });
  const paint = (s: UpdaterStatus): void => block.replaceChildren(...parts.map((f) => f(s)));
  await call("status").then(paint, () => undefined);
  onStatus(paint);
  return block;
}

/** The app's chip: the verdict of the last check, "Checking…" while one runs. */
function appChip(a: AppVerdict | null, checking: boolean, err: string): Chip {
  if (checking) return ["Checking…", "", "Looking for a new app version. Nothing is downloaded."];
  if (err) return [`${WARN} Check failed`, "warn", err];
  if (!a) return ["– Not checked", "", "Click Check now to look for a new app version."];
  if (a.state === "newer") return [`↑ ${a.version} available`, "ok", a.text];
  if (a.state === "ok") return ["✓ Up to date", "", a.text];
  return a.state === "unknown" ? ["– No release yet", "", a.text] : [`${WARN} Check failed`, "warn", a.text];
}

async function mountSettings(host: HTMLElement): Promise<void> {
  const control = h("span", { class: "row-control" });
  const r = row("Check for updates", "", control);
  const text = r.el.querySelector(".hint")!;
  let last: UpdaterStatus | undefined;
  // A check in progress: since = when it began (0 none). "Checking…" shows for at least 400 ms and until the result is in.
  let since = 0;
  let from = 0;
  let seenBusy = false;
  let err = "";
  let ready = false;
  let wanted = false;
  let shown = 0;
  let done: (() => void) | undefined;
  const begin = (at: number): void => void ((since = at), (from = Date.now()), (seenBusy = false), (err = ""));
  const go = (): void => void document.dispatchEvent(new CustomEvent("tfl:goto", { detail: { section: "about", foldKey: "module.updater" } }));
  const fail = (e: unknown): void => void ((err = errText(e)), last && render(last));
  // The promise ends with the check, so the button stays disabled meanwhile.
  const check = button("Check now", () => new Promise<void>((end) => (begin(Date.now()), last && render(last), (done = end), call("check").then(render, (e) => ((since = 0), end(), fail(e))))), "btn sub sm");

  /** Switched off: the row stays, disabled (fold rule). */
  const off = (): void => {
    control.replaceChildren(chip(["– Off", "", "Switched off."]), check);
    check.disabled = true;
  };
  function render(s: UpdaterStatus): void {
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
    const install = !checking && s.app?.state === "newer" ? button("Install and restart", () => call("app_install").then(render, fail), "btn sm") : null;
    if (install) install.disabled = s.busy;
    // A failed download or a note of the last run is the only other thing this row ever says.
    text.textContent = s.live.error ?? s.live.note ?? "";
    check.disabled = s.busy;
    control.replaceChildren(chip(appChip(s.app, checking, err)), ...(install ? [install] : []), check);
  }

  host.append(r.el);
  const load = (): Promise<void> => call("status").then(render, off);
  await load();
  onStatus(render);
  document.addEventListener("tfl:ready", () => ((ready = true), wanted && go()));
  reload = load;
}

let reload: (() => Promise<void>) | undefined;

/**
 * Where the components live and the repair line: the models folder (Choose folder looks in it first: what it finds is
 * used where it is, what is missing is downloaded), "Check and repair", and the outcome of the last of them.
 * A look shows one row per component (found, installed, kept where it is, download); the result of an earlier repair
 * goes while it shows.
 */
function storageCard(): HTMLElement {
  const bar = progress();
  const found = h("div", { class: "pad up", hidden: true });
  const note = h("p", { class: "hint", style: "white-space: pre-line" });
  const fail = h("p", { class: "err", role: "alert", style: "white-space: pre-line" });
  const logs = button("Open log folder", () => openPath(last?.log_dir ?? ""), "btn sub sm");
  const runtime = button("Get the runtime", () => call("runtime"), "btn sub sm");
  const tail = h("div", { class: "pad up", hidden: true }, bar.node, note, fail, h("div", { class: "up-actions" }, runtime, logs));
  let last: UpdaterStatus | undefined;
  let err = "";
  const done = (s: UpdaterStatus): void => void ((err = ""), paint(s));
  const bad = (e: unknown): void => void ((err = errText(e)), last && paint(last));
  const look = (d: string | null) => (d ? call("look", { dir: d }).then((s) => (s.probe?.rows.some((r) => r.state !== "download") ? call("folder", { dir: d }) : s)).then(done, bad) : undefined);
  const pick = button("Choose folder", () => pickFolder("Folder for the speech engine and models", last?.models_dir).then(look), "btn sub sm");
  const pickModel = button("Pick a model file", () => pickFile([{ name: "Whisper model", extensions: ["bin"] }], "Speech model file", last?.models_dir).then((f) => look(f && f.replace(/[\\/][^\\/]*$/, ""))), "btn sub sm");
  const repair = button("Check and repair", () => call("repair").then(done, bad), "btn sub sm");
  /** A table in the style of the probe: a header, then one row per entry (its class, then its cells; the last one is a path). */
  const table = (head: string[], rows: [string, ...string[]][], cls = ""): HTMLElement =>
    h("table", { class: `pr-table ${cls}` }, h("thead", {}, h("tr", {}, ...head.map((c) => h("th", {}, c)))), h("tbody", {}, ...rows.map(([c, ...cells]) => h("tr", { class: c }, ...cells.map((t, i) => h("td", i === cells.length - 1 ? { class: "mono" } : {}, t))))));
  /** One row per component that runs now: the path as used (a junction with its real target), where it comes from, whether it is there. */
  const inUse = h("div", { class: "pad up" });
  let reading = false;
  function readUse(): void {
    if (reading) return;
    reading = true;
    void Promise.all([engineInfo(), getStatus()]).then(([info, st]) => {
      const refinement = st.modules.find((m) => m.name === "refinement");
      const dir = last?.models_dir ?? "";
      const off = (t: string): [string, ...string[]] => ["pr-ok", t, "– Off", "", "Switched off"];
      const line = (engine: boolean) => (p: PathInUse): [string, ...string[]] => {
        const name = statusName(p, engine ? info.whisper.version : undefined, engine);
        const good = p.present && (!engine || st.engine?.status === "ready");
        return [good ? "pr-use-ok" : p.present ? "pr-ok" : "pr-get", p.label, !p.present ? `– ${name}` : good ? `✓ ${name}` : `${name} (not working)`, sourceText(p, dir), shown(p)];
      };
      const rows = [...info.whisper.in_use.map((p, i) => line(i === 0)(p)), ...(refinement && !refinement.enabled ? [off(PACKS.refinement.item), off(PACKS.refinement.models)] : info.modules.flatMap((m) => (m.paths ?? []).map(line(false))))];
      inUse.replaceChildren(h("p", { class: "hint" }, "In use"), table(["Component", "Status", "Source", "Where"], rows, "pr-use"));
    }).catch(() => undefined).finally(() => (reading = false));
  }

  function paint(s: UpdaterStatus): void {
    last = s;
    where.textContent = s.models_dir;
    if (!s.busy) readUse(); // not on every progress push of a download
    pick.disabled = pickModel.disabled = repair.disabled = s.busy;
    const p = s.probe;
    found.hidden = !p || s.busy;
    if (p) {
      const here = p.apply ? "Using" : "Looked in";
      const use = button("Use this folder", () => call("folder", { dir: p.dir }).then(done, bad), "btn sm");
      const close = button(p.apply ? "Close" : "Cancel", () => call("look", { dir: "" }).then(done, bad), "btn sub sm");
      const copy = button("Copy into this folder", () => call("copy").then(done, bad), "btn sub sm");
      copy.title = "Copies what is kept elsewhere into this folder, checks it and uses the copy. The old files stay.";
      found.replaceChildren(
        h("p", { class: "hint" }, `${here} ${p.dir}`),
        table(["Component", "Status", "Where"], p.rows.map((r) => [r.state === "download" ? "pr-get" : "pr-ok", r.name, status(r), place(r)])),
        h("p", { class: "hint" }, summary(p.rows)),
        h("div", { class: "up-actions" }, close, ...(p.apply ? (p.rows.some((r) => r.state === "kept") ? [copy] : []) : [use])),
      );
    }
    bar.show(s);
    const lines = partText(s);
    const e = s.busy ? "" : (err || (p ? "" : lines.red));
    fail.textContent = e;
    fail.hidden = logs.hidden = !e;
    runtime.hidden = !e || !s.runtime_missing;
    note.textContent = s.busy || p ? "" : [lines.note, s.live.note].filter(Boolean).join("\n");
    tail.hidden = bar.node.hidden && !note.textContent && !e; // no empty row
  }
  const folder = row("Models folder", "", h("span", { class: "row-control" }, pickModel, pick), undefined, "Where the engine and models live, one subfolder each. A folder that already holds models is used as it is.");
  const where = h("span", { class: "mono" });
  folder.el.querySelector(".hint")!.prepend(where);
  const card = h(
    "section",
    { class: "card", "data-slot": "models" },
    folder.el,
    inUse,
    found,
    row("Check and repair", "Every file against its checksum, then the engine test.", repair, undefined, "Downloads again what fails. Your settings, history and vocabulary are never touched.").el,
    tail,
  );
  void call("status").then(paint, () => undefined);
  onStatus(paint);
  // Own paths and the module switches change what runs; the window coming to the front catches a finished download.
  window.addEventListener("focus", readUse);
  void onAppEvent((e) => e.type === "settings_changed" && readUse());
  return card;
}

/**
 * The Setup page: while something is missing (the speech engine or model, with refinement on its runtime and model)
 * it says what, with one Download and its failures; `onNeeded` hears every change, so the window shows the page only
 * while it is needed. Returns false when the module is not there.
 */
export async function mountSetupCard(host: HTMLElement, onNeeded: (needed: boolean, busy: boolean) => void): Promise<boolean> {
  let s: UpdaterStatus;
  try {
    s = await call("status");
  } catch {
    return false; // module switched off or not in this build: manual paths apply
  }
  const title = h("h3", {}, "Setup needed");
  const text = h("p", { class: "hint" });
  const bar = progress();
  const go = button("Download", () => call("setup").then(render), "btn");
  // A failed download stays on the card with its cause, "Try again" and the way to Storage.
  const fail = h("p", { class: "err", role: "alert", style: "white-space: pre-line" });
  const storage = button("Open storage", () => document.dispatchEvent(new CustomEvent("tfl:goto", { detail: { section: "storage" } })), "btn sub sm");
  const runtime = button("Get the runtime", () => call("runtime"), "btn sub sm");
  const card = h("section", { class: "card pad up up-call" }, title, text, fail, bar.node, h("div", { class: "up-actions" }, runtime, storage, go));

  function render(n: UpdaterStatus): void {
    s = n;
    onNeeded(n.setup_needed, n.busy);
    card.classList.toggle("up-call", n.setup_needed);
    if (!n.setup_needed) {
      title.textContent = "Ready";
      text.textContent = "Everything is installed. Hold the dictation key and speak.";
      go.hidden = fail.hidden = storage.hidden = runtime.hidden = true;
      bar.node.hidden = true;
      return;
    }
    title.textContent = "Setup needed";
    const names = n.setup_names.map((t, i) => (i ? t.toLowerCase() : t)).join(" and ");
    // Nothing left to fetch, only switching in (a take was running): it finishes by itself when dictation is idle.
    const waiting = n.setup_ready && !names;
    text.textContent = n.busy ? "Downloading and testing. This continues in the background; you can close the window." : waiting ? "Downloaded. Finishing setup when dictation is idle." : n.setup_ready && names ? `${names} ${n.setup_names.length > 1 ? "are" : "is"} missing. One download of ${gb(n.setup_size)}, kept in ${n.models_dir}.` : n.line;
    const err = n.busy ? "" : partText(n).red;
    fail.textContent = err;
    fail.hidden = !err;
    storage.hidden = false;
    runtime.hidden = !err || !n.runtime_missing;
    go.textContent = err ? "Try again" : waiting ? "Finish now" : `Download ${names.toLowerCase()} (${gb(n.setup_size)})`;
    go.hidden = !n.setup_ready || n.busy;
    bar.show(n);
  }

  host.append(card);
  render(s);
  onStatus(render);
  return s.setup_needed;
}

export const updater: FrontendModule = {
  name: "updater",
  order: 900,
  section: "about",
  title: "Updates",
  description: "Checks for a new app version; the engine and runtime come with it.",
  mountSettings,
  onEnabledChange: (on) => on && void reload?.(),
  mountSetup: mountSetupCard,
  into: { engine: () => componentBlock("models"), about: () => componentBlock("packs"), storage: async () => storageCard() },
};
