// Settings section of the vocabulary module. The host draws the title and the
// on/off switch; this adds terms, corrections, learning, suggestions, import.
// Markup uses the settings page's classes (row, row-text, hint, row-control,
// switch, text); vocab.css adds buttons and the lists.
import { getSettings, moduleCall, onAppEvent, updateSettings } from "../../core/ipc";
import type { FrontendModule } from "../index";
import "./vocab.css";

interface Pair {
  from: string;
  to: string;
}
interface Suggestion extends Pair {
  count: number;
  adds_rule: boolean;
}
interface State {
  learning: boolean;
  terms: string[];
  rules: Pair[];
  suggestions: Suggestion[];
  old_path: string | null;
}
interface ImportResult {
  path: string;
  terms: number;
  rules: number;
  rules_off: number;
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

let ids = 0;

function row(label: string, hint: string, control: HTMLElement, stack = false): HTMLElement {
  const id = `vc-${++ids}`;
  const lab = el("label", { htmlFor: id }, label);
  const focusable = control.matches("input, button") ? control : control.querySelector("input");
  if (focusable) focusable.id = id;
  focusable?.setAttribute("aria-describedby", `${id}-hint`);
  const text = el("div", { class: "row-text" }, lab, el("p", { class: "hint", id: `${id}-hint` }, hint));
  return stack
    ? el("div", { class: "row stack" }, text, control)
    : el("div", { class: "row" }, text, el("div", { class: "row-control" }, control));
}

const button = (text: string, onClick: () => unknown, extra = ""): HTMLButtonElement => {
  const b = el("button", { type: "button", class: `vc-btn ${extra}` }, text);
  b.addEventListener("click", () => void onClick());
  return b;
};

const input = (placeholder: string, label: string): HTMLInputElement =>
  el("input", { type: "text", class: "text", placeholder, ariaLabel: label, spellcheck: false });

/** Run a call; on failure show its message under the section. */
async function act(msg: HTMLElement, f: () => Promise<unknown>): Promise<boolean> {
  try {
    await f();
    msg.hidden = true;
    return true;
  } catch (e) {
    msg.textContent = String(e);
    msg.hidden = false;
    return false;
  }
}

export const vocab: FrontendModule = {
  name: "vocab",
  order: 120,
  title: "Vocabulary",
  description: "Your terms help the recognizer spell names right; corrections fix words it keeps getting wrong.",

  async mountSettings(host) {
    const msg = el("p", { class: "err", role: "alert", hidden: true });
    const call = (method: string, args: unknown = null) => moduleCall("vocab", method, args);

    const term = input("e.g. Trispr", "New term");
    const terms = el("ul", { class: "vc-list" });
    const addTerm = async () => {
      if (term.value.trim() && (await act(msg, () => call("add_term", { term: term.value })))) term.value = "";
    };
    term.addEventListener("keydown", (e) => e.key === "Enter" && void addTerm());

    const heard = input("Heard, e.g. Kodex", "Heard word");
    const meant = input("Correct, e.g. Codex", "Correct word");
    const rules = el("ul", { class: "vc-list" });
    const addRule = async () => {
      if (!heard.value.trim() || !meant.value.trim()) return;
      if (await act(msg, () => call("add_rule", { from: heard.value, to: meant.value }))) heard.value = meant.value = "";
    };
    meant.addEventListener("keydown", (e) => e.key === "Enter" && void addRule());

    const learning = el("input", { type: "checkbox", class: "switch" });
    learning.setAttribute("role", "switch");
    learning.addEventListener("change", () =>
      void act(msg, () => updateSettings({ modules: { vocab: { learning: learning.checked } } })),
    );
    const suggestions = el("ul", { class: "vc-list vc-suggest" });
    const suggestRow = row(
      "Suggestions",
      "Corrections you typed after a paste. Accept adds a correction, or only a term where a correction could change other words.",
      suggestions,
      true,
    );

    const path = input("Path to the old settings.json", "Old settings file");
    const imported = el("p", { class: "hint", hidden: true });
    const runImport = () =>
      act(msg, async () => {
        const r = await call("import", { path: path.value || null }) as ImportResult;
        const off = r.rules_off ? ` ${r.rules_off} corrections were switched off there and not taken.` : "";
        imported.textContent = `Imported ${r.terms} terms and ${r.rules} corrections from ${r.path}.${off}`;
        imported.hidden = false;
      });

    const chip = (text: string, label: string, remove: () => Promise<unknown>): HTMLLIElement => {
      const x = button("×", () => act(msg, remove), "vc-x");
      x.ariaLabel = `Remove ${label}`;
      return el("li", {}, el("span", {}, text), x);
    };

    async function refresh(): Promise<void> {
      let s: State;
      try {
        s = await call("state") as State;
      } catch {
        return; // module switched off: nothing to show
      }
      learning.checked = s.learning;
      if (!path.value && s.old_path) path.value = s.old_path;
      terms.replaceChildren(...s.terms.map((t) => chip(t, t, () => call("remove_term", { term: t }))));
      rules.replaceChildren(
        ...s.rules.map((r) => chip(`${r.from} → ${r.to}`, r.from, () => call("remove_rule", { from: r.from }))),
      );
      suggestions.replaceChildren(
        ...s.suggestions.map((x) =>
          el(
            "li",
            {},
            el("span", {}, `${x.from} → ${x.to}`),
            el("span", { class: "hint" }, `${x.count}×, ${x.adds_rule ? "correction" : "term only"}`),
            button("Accept", () => act(msg, () => call("accept", { from: x.from, to: x.to }))),
            button("Reject", () => act(msg, () => call("reject", { from: x.from, to: x.to }))),
          ),
        ),
      );
      suggestRow.hidden = !s.suggestions.length;
    }

    host.replaceChildren(
      row(
        "Terms",
        "Names and words the recognizer should spell your way. The newest and the corrected ones are passed first; about 40 fit.",
        el("div", {}, el("div", { class: "vc-add" }, term, button("Add", addTerm)), terms),
        true,
      ),
      row(
        "Corrections",
        "Heard → correct. Replaced after each dictation as whole words, in any case, so Kodex never touches Kodexe.",
        el("div", {}, el("div", { class: "vc-add" }, heard, meant, button("Add", addRule)), rules),
        true,
      ),
      row(
        "Learn from my corrections",
        "After each paste, until 20 seconds pass without typing (2 minutes at most), the app notes that keys are pressed in that window, not which ones, and reads that text field after typing pauses. Password fields are never read. Nothing is learned without your OK. Off: nothing is watched.",
        learning,
      ),
      suggestRow,
      row(
        "Import from Trispr Flow",
        "Takes over the terms and corrections of the old app once. Entries you already have are skipped.",
        el("div", {}, el("div", { class: "vc-add" }, path, button("Import", runImport)), imported),
        true,
      ),
      msg,
    );
    await refresh();
    const settings = await getSettings();
    learning.checked = settings.modules.vocab?.["learning"] === true;
    // Lists change only through calls and learning windows; both publish settings_changed. No timer.
    void onAppEvent((e) => e.type === "settings_changed" && void refresh());
  },
};
