// Updates, a closed fold in the Engine section: what a component is, one status line with "Check now", one
// row per component (name, state, action; an own folder: its path as tooltip and "Open folder"), what the
// states mean, progress, and the CUDA option when
// card, driver and a published pack allow it. `mountSetupCard` is the first-run card ("setup needed" ->
// Download -> progress -> ready) for the top of the settings window. No timer: the section listens to
// `tfl:updater`, which the module sends on every change and at most four times a second while downloading.
import { listen } from "@tauri-apps/api/event";
import { moduleCall, openPath } from "../../core/ipc";
import { button, h } from "../../ui/dom";
import type { FrontendModule } from "../index";
import { mountModels, type Model } from "./models";
import "./updater.css";

type ItemState =
  | "current" | "update" | "unsafe" | "missing" | "pending" | "failed"
  | "external" | "unavailable" | "blocked" | "off";

interface Item {
  id: string;
  title: string;
  version: string;
  installed: string | null;
  state: ItemState;
  reason: string | null;
  size: number;
  when: string;
  /** Only for "external": what serves the component and the folder to open. */
  path: string | null;
  folder: string | null;
  set_by: string | null;
}

export interface UpdaterStatus {
  line: string;
  busy: boolean;
  live: { phase: "idle" | "checking" | "downloading" | "testing"; title: string; done: number; total: number; error: string | null; note: string | null };
  setup_needed: boolean;
  setup_ready: boolean;
  setup_size: number;
  /** Bytes of module components that wait for a Download click (over 200 MB each). */
  consent_size: number;
  components: Item[];
  /** The model picker's entries (manifest components with `choice`). */
  models: Model[];
  cuda_offer: { id: string; title: string; text: string; size: number; selected: boolean } | null;
  trust: string;
  last_check_ms: number;
  /** Why "Check now" cannot find anything new yet; null when it can. */
  check_note: string | null;
}

const STATE_TEXT: Record<ItemState, string> = {
  current: "Current",
  update: "Update waiting",
  unsafe: "Update required",
  missing: "Not installed",
  pending: "Ready, switched in when idle",
  failed: "Self-test failed, previous kept",
  external: "Your own folder",
  unavailable: "Not published yet",
  blocked: "Not possible here",
  off: "Not needed",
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

/** Name, state, action: always three cells. A version shows only where it means something (not the model "1"). */
function item(c: Item): HTMLElement {
  const own = c.state === "external" && c.path;
  const v = c.state === "external" || c.state === "off" ? "" : (c.installed ?? c.version);
  const text = c.reason ?? STATE_TEXT[c.state];
  const state = h("span", { class: "hint", title: own ? c.path : (c.reason ?? "") }, /\d\.\d|^b\d/.test(v) ? `${text} (${v})` : text);
  const open = own ? button("Open folder", () => openPath(c.folder ?? c.path ?? ""), "btn sub sm") : h("span", {});
  return h("li", { class: "up-item" }, h("span", {}, c.title), state, open);
}

async function mountSettings(host: HTMLElement): Promise<void> {
  const line = h("p", { class: "label", role: "status" }, "Updates are off.");
  const trust = h("p", { class: "hint" });
  const note = h("p", { class: "hint" });
  const bar = progress();
  const list = h("ul", { class: "up-list" });
  const check = button("Check now", () => call("check").then(render), "btn sub sm");
  const fetchBig = button("Download", () => call("install").then(render));
  fetchBig.hidden = true;
  const cuda = h("div", { hidden: true });

  /** Switched off: the options stay, disabled (fold rule); nothing to list. */
  const off = (): void => {
    line.textContent = "Updates are off.";
    list.replaceChildren();
  };
  function render(s: UpdaterStatus): void {
    line.textContent = s.line;
    line.classList.toggle("bad", !!s.live.error);
    trust.textContent = [s.live.note, s.trust].filter(Boolean).join(" ");
    note.textContent = s.check_note ?? "";
    note.hidden = !s.check_note;
    bar.show(s);
    check.disabled = s.busy;
    fetchBig.hidden = !(s.consent_size > 0) || s.busy;
    fetchBig.textContent = `Download (${gb(s.consent_size)})`;
    list.replaceChildren(...s.components.filter((c) => c.state !== "off" || c.installed).map(item));
    // CUDA: shown only when the module offers it (card, driver and pack fit).
    const offer = s.cuda_offer;
    cuda.hidden = !offer;
    if (offer) {
      const box = h("input", { type: "checkbox", class: "switch", checked: offer.selected, id: "up-cuda" });
      box.addEventListener("change", () => void call("opt_in", { id: offer.id, on: box.checked }).then(render));
      cuda.replaceChildren(h("div", { class: "row" }, h("div", { class: "row-text" }, h("label", { htmlFor: "up-cuda" }, offer.title), h("p", { class: "hint" }, offer.text)), h("div", { class: "row-control" }, box)));
    }
  }

  const legend = h(
    "div",
    { class: "up-legend" },
    ...[
      "Your own folder: you set the path yourself, so the app leaves it alone.",
      "Not needed: not in use now, because another model is picked.",
      "Check now: looks for newer versions in the list built into this app.",
    ].map((t) => h("p", { class: "hint" }, t)),
  );
  host.append(
    h("div", { class: "pad up" }, h("p", { class: "hint" }, "A component is a file the app needs: the speech engine, the refinement runtime or a model."), h("div", { class: "up-head" }, line, check, fetchBig), trust, bar.node, list, legend, note),
    cuda,
  );
  const load = (): Promise<void> => call("status").then(render, off);
  await load();
  onStatus(render);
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
  const go = button("Download", () => call("install").then(render), "btn");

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
  description: "Installs the speech engine and models at tested versions.",
  mountSettings,
  onEnabledChange: (on) => on && void reload?.(),
  mountSetup: mountSetupCard,
  mountTop: mountModels,
};
