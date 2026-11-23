// Model picker at the top of the Engine section: one dropdown per kind of model (speech, refinement). Each
// entry shows name, size, state, its action and a link to the page it is downloaded from. Opening the list
// or moving through it does nothing; only "Use" and "Download" act, and a pick takes effect with the next
// dictation. The list is `components/manifest.json` (entries with `choice`). Repaints on `tfl:updater`.
import { getStatus, moduleCall } from "../../core/ipc";
import { row } from "../../settings/controls";
import { button, errText, h } from "../../ui/dom";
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
  return m.used ? ["In use", "ok"] : ["Installed"];
}

function picker(key: string, first: UpdaterStatus, paintAll: (s: UpdaterStatus) => void): { el: HTMLElement; paint(s: UpdaterStatus): void } {
  const list = h("ul", { class: "md-list card", hidden: true });
  const toggle = h("button", { type: "button", class: "select md-btn", "aria-expanded": "false" });
  const open = (on: boolean): void => {
    list.hidden = !on;
    toggle.setAttribute("aria-expanded", String(on));
  };
  toggle.addEventListener("click", () => open(!!list.hidden));
  const box = h("div", { class: "md" }, toggle, list);
  box.addEventListener("keydown", (e) => void (e.key === "Escape" && (open(false), toggle.focus())));
  document.addEventListener("click", (e) => void (box.contains(e.target as Node) || open(false)));
  const r = row(first.models.find((m) => m.group === key)!.title, "", box);
  const hint = r.el.querySelector(".hint")!;
  const act = (method: string, id: string) => call(method, id).then((s) => (r.error(null), paintAll(s)), (e) => r.error(errText(e)));

  function entry(m: Model, s: UpdaterStatus): HTMLElement {
    const [text, tone] = state(m, s);
    const use = !m.used && (m.here || m.default) && button("Use", () => act("use", m.id), "btn sm");
    const get = !m.here && m.available && button("Download", () => act("download", m.id), "btn sub sm");
    for (const b of [use, get]) if (b) b.disabled = s.busy;
    const source = h("a", { class: "md-link", href: m.page, title: m.page }, "Source");
    source.addEventListener("click", (e) => (e.preventDefault(), void call("source", m.id).catch((x) => r.error(errText(x)))));
    return h(
      "li",
      { class: "md-item" },
      h("div", {}, h("span", { class: "label" }, m.name), h("p", { class: "hint" }, m.note ?? "")),
      h("span", { class: "hint val" }, gb(m.size)),
      h("span", { class: "tag", "data-tone": tone }, text),
      h("span", { class: "row-control" }, use, get, source),
    );
  }

  return {
    el: r.el,
    paint(s) {
      const all = s.models.filter((m) => m.group === key);
      const used = all.find((m) => m.used) ?? all[0];
      const own = all.find((m) => m.own)?.own;
      hint.textContent = own ? `Your own file is used (Advanced): ${own.split(/[\\/]/).pop()}` : (used.note ?? "");
      toggle.textContent = `${used.name} · ${gb(used.size)}`;
      list.replaceChildren(...all.map((m) => entry(m, s)));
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
