// The model lists of the Engine and Refinement sections (a fold each, added by the updater module): a table, one row per
// model: name and note, size, state, one action (Download, or Use) and Source / Delete (a file of the user's own:
// Open folder). The model in use has no Use and no Delete; Delete asks a second click and only removes what the app
// downloaded. A pick takes effect with the next dictation. The list is `components/manifest.json` (entries with
// `choice`). The caller repaints with the status every action returns.
import { moduleCall } from "../../core/ipc";
import { button, errText, h, linkTo } from "../../ui/dom";
import { gb, type UpdaterStatus } from "./settings";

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
  /** Found in a folder of the user's and used there: Delete only takes it off the list. */
  found: boolean;
}

const call = (method: string, id: string) => moduleCall<UpdaterStatus>("updater", method, { id });

function state(m: Model, s: UpdaterStatus): [string, string?] {
  const { phase, title, done, total } = s.live;
  if (s.busy && phase === "downloading" && title === m.title && total > 0) return [`Downloading ${Math.floor((done * 100) / total)} %`];
  if (!m.here) return [m.available ? "Not downloaded" : "Not published"];
  return m.used ? ["In use", "ok"] : [m.installed ? "Installed" : "On this PC"];
}

// One click at a time (a second one waits for the reply); the model whose Delete waits for a second click; the last error.
let busy = false;
let ask = "";
let err = "";

/** The table of the models of one kind (`group`: the setting they fill); `paint` gets every new status. */
export function modelTable(group: string, s: UpdaterStatus, paint: (s: UpdaterStatus) => void): HTMLElement {
  const all = s.models.filter((m) => m.group === group);
  const act = (method: string, id: string): Promise<void> => {
    if (busy) return Promise.resolve();
    busy = true;
    paint(s);
    return call(method, id).then(
      (n) => ((err = ""), (busy = false), paint(n)),
      (e) => ((err = errText(e)), (busy = false), paint(s)),
    );
  };
  function entry(m: Model, s: UpdaterStatus): HTMLElement {
    const [text, tone] = state(m, s);
    const use = !m.used && (m.here || m.default) && button("Use", () => act("use", m.id), "btn sm");
    const get = !m.here && m.available && button("Download", () => act("download", m.id), "btn sub sm");
    const sure = ask === m.id;
    // A file of the user's own: the app never deletes it; Explorer opens its folder and he does.
    const mine = m.here && !m.installed && button("Open folder", () => void act("reveal", m.id), "link");
    if (mine) mine.title = "Your own file. Delete it in Explorer if you no longer need it.";
    const del = mine || m.installed && !m.used && (sure ? button("Confirm", () => ((ask = ""), act("delete", m.id)), "btn danger sm") : button("Delete", () => ((ask = m.id), paint(s)), "link md-del"));
    for (const b of [use, get, del]) if (b && b !== mine) b.disabled = s.busy || busy;
    if (del && !mine) del.title = m.found ? `Takes ${m.name} off the list. The file stays where it is.` : sure ? `Deletes ${m.name} from this PC. Download it again to get it back.` : `Delete ${m.name} from this PC`;
    const source = h("a", { class: "link", href: m.page, title: m.page }, "Source");
    // Click and middle click both open the page in the browser, never inside the window.
    for (const ev of ["click", "auxclick"])
      source.addEventListener(ev, (e) => {
        if ((e as MouseEvent).button === 2) return; // the context menu is the browser's
        e.preventDefault();
        void call("source", m.id).catch((x) => (err = errText(x)));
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
  const own = all.find((m) => m.own)?.own;
  const change = group === "model_path" ? linkTo("Change in Advanced", "engine", "engine.advanced") : linkTo("Change under Refinement", "refinement", "refinement.files");
  return h(
    "div",
    {},
    own && h("p", { class: "hint" }, `Your own file: ${own.split(/[\/]/).pop()}. `, change),
    all.length ? h("ul", { class: "md-table" }, head, ...all.map((m) => entry(m, s))) : h("p", { class: "hint" }, "No model listed."),
    err && h("p", { class: "err", role: "alert" }, err),
  );
}
