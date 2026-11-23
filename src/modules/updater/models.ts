// Model picker at the top of the Engine section: one dropdown per kind of model (speech, refinement). The row
// carries the file name of the model in use (for an own file: where to change it). The list is a table, columns
// name and note, size, state, one action (Download, or Use) and Source / Delete (a file of the user's own: Open folder). The model in use has no Use and
// no Delete; Delete asks a second click and only removes what the app downloaded. Opening the list
// or moving through it does nothing; only the buttons act, and a pick takes effect with the next
// dictation. The list is `components/manifest.json` (entries with `choice`). Repaints on `tfl:updater`.
import { engineInfo, getStatus, moduleCall } from "../../core/ipc";
import { row } from "../../settings/controls";
import { button, errText, h, linkTo } from "../../ui/dom";
import { gb, onStatus, type UpdaterStatus } from "./settings";

export interface Model {
  id: string;
  /** The setting the model fills: `model_path`, `modules.refinement.model_path`. */
  group: string;
  name: string;
  note: string | null;
  title: string;
  size: number;
  page: string;
  when: string;
  available: boolean;
  default: boolean;
  installed: boolean;
  /** Installed by the app, or (the default only) a file on this PC serves it. */
  here: boolean;
  used: boolean;
  /** The user's own file (Advanced), which wins over the pick. */
  own: string | null;
}

const call = (method: string, id: string) => moduleCall<UpdaterStatus>("updater", method, { id });

function state(m: Model, s: UpdaterStatus): [string, string?] {
  const { phase, title, done, total } = s.live;
  if (s.busy && phase === "downloading" && title === m.title && total > 0) return [`Downloading ${Math.floor((done * 100) / total)} %`];
  if (!m.here) return [m.available ? "Not downloaded" : "Not published"];
  return m.used ? ["In use", "ok"] : [m.installed ? "Installed" : "On this PC"];
}

function picker(key: string, first: UpdaterStatus, paintAll: (s: UpdaterStatus) => void): { el: HTMLElement; paint(s: UpdaterStatus): void } {
  // The list is a popover: top layer (not clipped by the scrolling page), light dismiss gives outside click and
  // Esc, and CSS anchor positioning (updater.css) keeps it under the button through scroll and resize.
  const list = h("ul", { class: "md-list pop", popover: "auto" });
  const toggle = h("button", { type: "button", class: "select md-btn", "aria-expanded": "false" });
  const name = `--md-${key.replace(/\W/g, "")}`;
  toggle.style.setProperty("anchor-name", name);
  list.style.setProperty("position-anchor", name);
  toggle.popoverTargetElement = list;
  list.addEventListener("toggle", (e) => {
    const on = (e as ToggleEvent).newState === "open";
    toggle.setAttribute("aria-expanded", String(on));
    if (!on && ask) ((ask = ""), paintAll(cur));
  });
  const box = h("div", { class: "md" }, toggle, list);
  let cur = first;
  const r = row(first.models.find((m) => m.group === key)!.title, "", box);
  const hint = r.el.querySelector(".hint")!;
  // The file the engine loads, from engine_info; read again when the pick changes.
  let file: string | undefined;
  let read = "";
  let last: (() => void) | undefined;
  const readFile = (): void =>
    void engineInfo().then(
      (r) => {
        file = key === "model_path" ? (r.whisper.model ?? undefined) : r.modules.find((m) => m.module === key.split(".")[1])?.items.find((i) => i.label === "Model")?.value;
        last?.();
      },
      () => undefined,
    );
  // One click at a time: a second one (double click, a repaint that offers the button again) waits for the reply.
  let busy = false;
  const act = (method: string, id: string) => {
    if (busy) return Promise.resolve();
    busy = true;
    paintAll(cur);
    const done = (): void => ((busy = false), paintAll(cur));
    return call(method, id).then((s) => (r.error(null), (busy = false), paintAll(s)), (e) => (r.error(errText(e)), done()));
  };

  // The model whose Delete waits for a second click; cleared when the list closes.
  let ask = "";
  function entry(m: Model, s: UpdaterStatus): HTMLElement {
    const [text, tone] = state(m, s);
    const use = !m.used && (m.here || m.default) && button("Use", () => act("use", m.id), "btn sm");
    const get = !m.here && m.available && button("Download", () => act("download", m.id), "btn sub sm");
    const sure = ask === m.id;
    // A file of the user's own: the app never deletes it; Explorer opens its folder and he does.
    const mine = m.here && !m.installed && button("Open folder", () => void act("reveal", m.id), "link");
    if (mine) mine.title = "Your own file. Delete it in Explorer if you no longer need it.";
    const del = mine || m.installed && !m.used && (sure ? button("Confirm", () => ((ask = ""), act("delete", m.id)), "btn danger sm") : button("Delete", () => ((ask = m.id), paintAll(cur)), "link md-del"));
    for (const b of [use, get, del]) if (b && b !== mine) b.disabled = s.busy || busy;
    if (del && !mine) del.title = sure ? `Deletes ${m.name} from this PC. Download it again to get it back.` : `Delete ${m.name} from this PC`;
    const source = h("a", { class: "link", href: m.page, title: m.page }, "Source");
    // Click and middle click both open the page in the browser, never inside the window.
    for (const ev of ["click", "auxclick"])
      source.addEventListener(ev, (e) => {
        if ((e as MouseEvent).button === 2) return; // the context menu is the browser's
        e.preventDefault();
        void call("source", m.id).catch((x) => r.error(errText(x)));
      });
    return h(
      "li",
      { class: "md-item" },
      h("div", {}, h("span", { class: "label" }, m.name), h("p", { class: "hint" }, m.note ?? "")),
      h("span", { class: "md-size" }, gb(m.size)),
      h("span", { class: "tag", "data-tone": tone }, text),
      h("span", { class: "md-act" }, use, get),
      h("span", { class: "md-more" }, source, del),
    );
  }
  const head = h("li", { class: "md-item md-head", "aria-hidden": "true" }, ...["Model", "Size", "State", "", ""].map((t) => h("span", {}, t)));

  return {
    el: r.el,
    paint(s) {
      cur = s;
      const all = s.models.filter((m) => m.group === key);
      const used = all.find((m) => m.used) ?? all[0];
      const own = all.find((m) => m.own)?.own;
      const name = own ? own.split(/[\\/]/).pop() : (file ?? used.name);
      const change = key === "model_path" ? linkTo("Change in Advanced", "engine", "engine.advanced") : linkTo("Change under Refinement", key.split(".")[1], "refinement.files");
      last = () => hint.replaceChildren(own ? `Your own file: ${name}. ` : `${name}${used.default ? " (default)" : ""}`, ...(own ? [change] : []));
      last();
      if (read !== used.id + own) ((read = used.id + own), readFile());
      toggle.textContent = `${used.name} · ${gb(used.size)}`;
      list.replaceChildren(head, ...all.map((m) => entry(m, s)));
    },
  };
}

/** The picker card; false when the module is off or lists no models (the paths in Advanced still work). */
export async function mountModels(host: HTMLElement): Promise<boolean> {
  let s: UpdaterStatus;
  try {
    s = await moduleCall<UpdaterStatus>("updater", "status");
  } catch {
    return false;
  }
  const built = new Set((await getStatus()).modules.map((m) => m.name));
  const keys = [...new Set(s.models.filter((m) => !m.when.startsWith("module:") || built.has(m.when.slice(7))).map((m) => m.group))];
  if (!keys.length) return false;
  const paintAll = (n: UpdaterStatus): void => pickers.forEach((p) => p.paint(n));
  const pickers = keys.map((k) => picker(k, s, paintAll));
  host.append(h("div", { class: "card" }, ...pickers.map((p) => p.el)));
  paintAll(s);
  onStatus(paintAll);
  return true;
}
