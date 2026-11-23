// Vocabulary in the settings window. Visible: adding a term (the host draws the switch). Closed folds with
// counts: Terms, Corrections, Learn from my corrections (switch in the title, the explanation inside),
// Suggestions (open while there are some), Import from Trispr Flow. Lists change only through calls and
// learning windows; both publish settings_changed. No timer.
import { moduleCall, onAppEvent, updateSettings } from "../../core/ipc";
import { row } from "../../settings/controls";
import { button, errText, fold, h } from "../../ui/dom";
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

const input = (placeholder: string, label: string): HTMLInputElement => h("input", { type: "text", class: "text", placeholder, "aria-label": label, spellcheck: false });

async function mountSettings(host: HTMLElement): Promise<void> {
  const msg = h("p", { class: "err pad", role: "alert", hidden: true });
  const call = <T,>(method: string, args: unknown = null) => moduleCall<T>("vocab", method, args);
  /** Run a call; on failure show its message under the section. */
  const act = async (f: () => Promise<unknown>): Promise<boolean> => {
    try {
      await f();
      msg.hidden = true;
      return true;
    } catch (e) {
      msg.textContent = errText(e);
      msg.hidden = false;
      return false;
    }
  };

  const term = input("e.g. Trispr", "New term");
  const addTerm = async (): Promise<void> => {
    if (term.value.trim() && (await act(() => call("add_term", { term: term.value })))) term.value = "";
  };
  term.addEventListener("keydown", (e) => e.key === "Enter" && void addTerm());
  const terms = h("ul", { class: "vc-list pad" });

  const heard = input("Heard, e.g. Kodex", "Heard word");
  const meant = input("Correct, e.g. Codex", "Correct word");
  const addRule = async (): Promise<void> => {
    if (!heard.value.trim() || !meant.value.trim()) return;
    if (await act(() => call("add_rule", { from: heard.value, to: meant.value }))) heard.value = meant.value = "";
  };
  meant.addEventListener("keydown", (e) => e.key === "Enter" && void addRule());
  const rules = h("ul", { class: "vc-list pad" });

  const learning = h("input", { type: "checkbox", class: "switch", role: "switch", "aria-label": "Learn from my corrections" });
  learning.addEventListener("change", () => void act(() => updateSettings({ modules: { vocab: { learning: learning.checked } } })));
  const suggestions = h("ul", { class: "vc-list vc-suggest pad" });

  const path = input("Path to the old settings.json", "Old settings file");
  const imported = h("p", { class: "hint", hidden: true });
  const runImport = () =>
    act(async () => {
      const r = await call<ImportResult>("import", { path: path.value || null });
      const off = r.rules_off ? ` ${r.rules_off} corrections were off there and not taken.` : "";
      imported.textContent = `Imported ${r.terms} terms and ${r.rules} corrections from ${r.path}.${off}`;
      imported.hidden = false;
    });

  const chip = (text: string, label: string, remove: () => Promise<unknown>): HTMLLIElement =>
    h("li", {}, h("span", {}, text), h("button", { type: "button", "aria-label": `Remove ${label}`, onclick: () => void act(remove) }, "×"));

  const termsFold = fold({ key: "vocab.terms", title: "Terms", note: "Names spelled your way, newest first" }, terms);
  const rulesFold = fold(
    { key: "vocab.rules", title: "Corrections", note: "Heard → correct, replaced as whole words" },
    h("div", { class: "pad vc-add" }, heard, meant, button("Add", addRule)),
    rules,
  );
  const learnFold = fold(
    { key: "vocab.learning", title: "Learn from my corrections", note: "Off: nothing is watched", control: learning },
    h("p", { class: "pad hint" }, "After each paste, until 20 seconds pass without typing (2 minutes at most), the app notes that keys are pressed in that window, not which ones, and reads that text field after typing pauses. Password fields are never read. Nothing is learned without your OK."),
  );
  const suggestFold = fold({ key: "vocab.suggest", title: "Suggestions", note: "Corrections you typed after a paste" }, suggestions);

  async function refresh(): Promise<void> {
    let s: State;
    try {
      s = await call<State>("state");
    } catch {
      return; // module switched off: nothing to show
    }
    learning.checked = s.learning;
    if (!path.value && s.old_path) path.value = s.old_path;
    terms.replaceChildren(...s.terms.map((t) => chip(t, t, () => call("remove_term", { term: t }))));
    termsFold.setNote(`${s.terms.length} · names spelled your way, about 40 fit`);
    rules.replaceChildren(...s.rules.map((r) => chip(`${r.from} → ${r.to}`, r.from, () => call("remove_rule", { from: r.from }))));
    rulesFold.setNote(`${s.rules.length} · heard → correct, as whole words`);
    suggestions.replaceChildren(
      ...s.suggestions.map((x) =>
        h(
          "li",
          {},
          h("span", {}, `${x.from} → ${x.to}`),
          h("span", { class: "hint" }, `${x.count}×, ${x.adds_rule ? "correction" : "term only"}`),
          button("Accept", () => act(() => call("accept", { from: x.from, to: x.to })), "btn sub sm"),
          button("Reject", () => act(() => call("reject", { from: x.from, to: x.to })), "btn sub sm"),
        ),
      ),
    );
    suggestFold.setNote(`${s.suggestions.length} · accept adds a correction or a term`);
    suggestFold.el.hidden = !s.suggestions.length;
    if (s.suggestions.length) suggestFold.details.open = true;
  }

  host.replaceChildren(
    row("Add a term", "A name the recognizer should spell your way.", h("div", { class: "vc-add" }, term, button("Add", addTerm))).el,
    termsFold.el,
    rulesFold.el,
    learnFold.el,
    suggestFold.el,
    fold(
      { key: "vocab.import", title: "Import from Trispr Flow", note: "Terms and corrections of the old app" },
      h("div", { class: "pad vc-add" }, path, button("Import", runImport)),
      h("div", { class: "pad" }, imported),
    ).el,
    msg,
  );
  await refresh();
  void onAppEvent((e) => e.type === "settings_changed" && void refresh());
}

export const vocab: FrontendModule = {
  name: "vocab",
  order: 120,
  title: "Vocabulary",
  description: "Terms help spelling; corrections fix words it keeps getting wrong.",
  mountSettings,
};
