// Updates section: one status line, the components with version and state,
// "Check now", progress, and the CUDA option when card, driver and a
// published pack allow it. `mountSetupCard` is the first-run card ("setup
// needed" -> Download -> progress -> ready) for the top of the settings
// window. No timer: the section listens to `tfl:updater`, which the module
// sends on every change and at most four times a second while downloading.
import { listen } from "@tauri-apps/api/event";
import { moduleCall, openPath } from "../../core/ipc";
import { shortPath } from "../../ui/metrics";
import type { FrontendModule } from "../index";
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
  /** Only for "external": what serves the component, the folder to open, and the setting that holds it (null: env or default). */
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
function onStatus(fn: (s: UpdaterStatus) => void): void {
  void listen<UpdaterStatus>("tfl:updater", (e) => fn(e.payload));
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

function button(text: string, onClick: () => Promise<unknown>): HTMLButtonElement {
  const b = el("button", { type: "button", class: "up-btn" }, text);
  b.addEventListener("click", () => {
    b.disabled = true;
    void onClick().catch(() => undefined).finally(() => (b.disabled = false));
  });
  return b;
}

const gb = (bytes: number) => (bytes >= 1e9 ? `${(bytes / 1e9).toFixed(1)} GB` : `${Math.max(1, Math.round(bytes / 1e6))} MB`);

/** The path of a component that lives outside our folder: shortened, in full as tooltip, with Open folder and, where a setting holds it, Change. */
function pathRow(c: Item): HTMLElement {
  const err = el("span", { class: "err" });
  const open = button("Open folder", () => openPath(c.folder ?? c.path ?? "").then(() => (err.textContent = ""), (e) => void (err.textContent = String(e))));
  const row = el("div", { class: "up-path" }, el("span", { class: "mono", title: c.path ?? "" }, shortPath(c.path ?? "")), open);
  if (c.set_by) {
    // Where the setting lives: the Engine section for the core paths, else the section of that module.
    const core = c.set_by === "engine_dir" || c.set_by === "model_path";
    const section = core ? "engine" : (c.set_by.split(".")[1] ?? "engine");
    const change = el("button", { type: "button", class: "up-btn" }, "Change…");
    change.addEventListener("click", () => window.dispatchEvent(new CustomEvent("tfl:goto", { detail: { section, field: core ? c.set_by : undefined } })));
    row.append(change);
  }
  row.append(err);
  return row;
}

/** Progress bar plus text; hidden unless a download or test runs. */
function progress(): { node: HTMLElement; show(s: UpdaterStatus): void } {
  const bar = el("progress", { class: "up-progress", max: 1, value: 0 });
  const text = el("span", { class: "hint" });
  const cancel = button("Cancel", () => call("cancel"));
  const node = el("div", { class: "up-live", hidden: true }, bar, text, cancel);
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

async function mountSettings(host: HTMLElement): Promise<void> {
  const line = el("p", { class: "up-line", role: "status" });
  const trust = el("p", { class: "hint" });
  const note = el("p", { class: "hint" });
  const bar = progress();
  const list = el("ul", { class: "up-list" });
  const check = button("Check now", () => call("check").then(render));
  const fetchBig = button("Download", () => call("install").then(render));
  const cuda = el("div", { class: "up-cuda", hidden: true });

  function render(s: UpdaterStatus): void {
    line.textContent = s.line;
    line.dataset.kind = s.live.error ? "error" : s.setup_needed ? "setup" : "";
    trust.textContent = [s.live.note, s.trust].filter(Boolean).join(" ");
    note.textContent = s.check_note ?? "";
    note.hidden = !s.check_note;
    bar.show(s);
    check.disabled = s.busy;
    fetchBig.hidden = !(s.consent_size > 0) || s.busy;
    fetchBig.textContent = `Download (${gb(s.consent_size)})`;
    list.replaceChildren(
      ...s.components
        .filter((c) => c.state !== "off" || c.installed)
        .map((c) =>
          el(
            "li",
            { class: "up-item" },
            el("span", {}, c.title),
            el("span", { class: "val mono" }, c.state === "external" ? "" : (c.installed ?? c.version)),
            el("span", { class: "hint", title: c.reason ?? "" }, c.reason ?? STATE_TEXT[c.state]),
            ...(c.state === "external" && c.path ? [pathRow(c)] : []),
          ),
        ),
    );
    // CUDA: shown only when the module offers it (card, driver and pack fit).
    const offer = s.cuda_offer;
    cuda.hidden = !offer;
    if (offer) {
      const box = el("input", { type: "checkbox", class: "switch", checked: offer.selected, id: "up-cuda" });
      box.addEventListener("change", () => void call("opt_in", { id: offer.id, on: box.checked }).then(render));
      cuda.replaceChildren(
        el(
          "div",
          { class: "row" },
          el("div", { class: "row-text" }, el("label", { htmlFor: "up-cuda" }, offer.title), el("p", { class: "hint" }, offer.text)),
          el("div", { class: "row-control" }, box),
        ),
      );
    }
  }

  host.append(
    el("div", { class: "up" }, line, trust, bar.node, list, el("div", { class: "up-actions" }, check, fetchBig), note),
    cuda,
  );
  render(await call("status"));
  onStatus(render);
}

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
  const title = el("h2", {}, "Setup needed");
  const text = el("p", { class: "hint" });
  const bar = progress();
  const go = button("Download", () => call("install").then(render));
  const card = el("section", { class: "card up-setup" }, title, text, bar.node, el("div", { class: "up-actions" }, go));

  function render(n: UpdaterStatus): void {
    s = n;
    if (!n.setup_needed) {
      title.textContent = "Ready";
      text.textContent = "Speech engine and model are installed. Hold the dictation key and speak.";
      go.hidden = true;
      bar.node.hidden = true;
      return;
    }
    text.textContent = n.setup_ready
      ? `The speech engine and model are not installed yet. One download of ${gb(n.setup_size)}; everything stays on this computer.`
      : n.line;
    go.hidden = !n.setup_ready || n.busy;
    bar.show(n);
  }

  host.append(card);
  render(s);
  onStatus(render);
  return true;
}

export const updater: FrontendModule = {
  name: "updater",
  order: 900, section: "engine",
  title: "Updates",
  description: "Installs the speech engine and models and keeps them at the tested versions.",
  mountSettings,
  mountSetup: mountSetupCard,
};
