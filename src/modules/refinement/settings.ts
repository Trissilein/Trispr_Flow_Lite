// Settings section of the refinement module. The host draws the title and the
// on/off switch; this adds the preset list, the editor, the import from the
// old app, the status and the test. Markup uses the settings page's classes
// (row, mode, text, select, btn, pathfield); refinement.css adds a few lines.
import type { FrontendModule } from "../index";
import { moduleCall, onAppEvent, pickFile } from "../../core/ipc";
import "./refinement.css";

type Kind = "clean" | "rewrite";

interface Preset {
  id: string;
  name: string;
  prompt: string;
  kind: Kind;
  origin: "built_in" | "imported" | "user";
  hint: string | null;
}

interface Status {
  state: "idle" | "starting" | "running" | "error";
  error: string | null;
}

interface State {
  presets: Preset[];
  active: string;
  old_path: string | null;
  status: Status;
}

interface TestResult {
  input: string;
  output: string;
  accepted: boolean;
  note: string;
  ms: number;
  preset: string;
  kind: Kind;
}

interface ImportResult {
  added: number;
  present: number;
  skipped: number;
  active: string | null;
}

const STATUS_TEXT: Record<Status["state"], string> = {
  idle: "Ready. The model loads when you start dictating and unloads when idle.",
  starting: "Loading the model.",
  running: "Running. The model is loaded.",
  error: "Error",
};

const KIND_LABEL: Record<Kind, string> = { clean: "Clean", rewrite: "Rewrite" };

const EXPLAIN =
  "Clean presets keep what you said and are checked for it; rewrite presets (a summary, a task list) may change everything and are only checked for nonsense.";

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

const message = (e: unknown): string =>
  typeof e === "string" ? e : ((e as { message?: string } | null)?.message ?? "Something went wrong.");

const label = (name: string, hint: string): HTMLElement =>
  el("div", { class: "row-text" }, el("p", { class: "label" }, name), el("p", { class: "hint" }, hint));

/** Row of the settings page: text on the left, control on the right (below the text when `wide`). */
function row(name: string, hint: string, control: HTMLElement, kind: "" | "wide" = "", ...more: HTMLElement[]): HTMLElement {
  return el("div", { class: `row ${kind}` }, label(name, hint), el("div", { class: "row-control" }, control), ...more);
}

/** Row whose content takes the full width under its text. */
const block = (name: string, hint: string, ...kids: HTMLElement[]): HTMLElement => el("div", { class: "row stack rf" }, label(name, hint), ...kids);

const button = (text: string, extra = "btn sub"): HTMLButtonElement => el("button", { type: "button", class: extra }, text);

/** Button label that says "Saved" for a moment after the action worked. */
function flash(b: HTMLButtonElement, done: string): void {
  const was = b.dataset.label ?? b.textContent ?? "";
  b.dataset.label = was;
  b.textContent = done;
  b.dataset.flash = "";
  setTimeout(() => {
    b.textContent = was;
    delete b.dataset.flash;
  }, 1500);
}

async function mountSettings(host: HTMLElement): Promise<void> {
  const call = <T,>(method: string, args: unknown = null) => moduleCall<T>("refinement", method, args);

  // ---- status ----
  const status = el("span", { class: "val" });
  const paintStatus = (s: Status): void => {
    status.textContent = s.state === "error" ? `Error: ${s.error ?? "unknown"}` : STATUS_TEXT[s.state];
    status.classList.toggle("bad", s.state === "error");
  };

  // ---- list ----
  const list = el("div", { class: "modes rf-list", role: "radiogroup", ariaLabel: "Preset" });
  let listKey = "";
  const paintList = (s: State): void => {
    const key = JSON.stringify(s.presets.map((p) => [p.id, p.name, p.kind, p.origin, p.hint, p.hint ? "" : p.prompt.slice(0, 120)]));
    if (key !== listKey) {
      const hadFocus = list.contains(document.activeElement);
      listKey = key;
      list.replaceChildren(
        ...s.presets.map((p) => {
          const radio = el("input", { type: "radio", name: "rf-preset", value: p.id });
          radio.addEventListener("change", () => void act(() => call("select", { id: p.id })));
          const tags = [el("span", { class: "rf-tag", title: p.kind === "clean" ? "Result is checked against what you said" : "Result may differ from what you said" }, KIND_LABEL[p.kind])];
          tags[0].dataset.kind = p.kind;
          if (p.origin === "imported") tags.push(el("span", { class: "rf-tag" }, "Imported"));
          return el(
            "label",
            { class: "mode" },
            radio,
            el("span", { class: "mode-title" }, p.name, ...tags),
            el("span", { class: "hint", title: p.prompt }, p.hint ?? p.prompt.replace(/\s+/g, " ")),
          );
        }),
      );
      if (hadFocus) list.querySelector<HTMLInputElement>("input:checked")?.focus();
    }
    list.querySelectorAll<HTMLInputElement>("input").forEach((r) => (r.checked = r.value === s.active));
  };

  // ---- editor ----
  const name = el("input", { type: "text", class: "text", ariaLabel: "Preset name", spellcheck: false, maxLength: 48 });
  const kind = el("select", { class: "select", ariaLabel: "Kind of preset" });
  kind.append(el("option", { value: "clean" }, "Clean: keeps what you said"), el("option", { value: "rewrite" }, "Rewrite: may change anything"));
  const prompt = el("textarea", { class: "text", ariaLabel: "Prompt", spellcheck: false, rows: 7 });
  const save = button("Save", "btn");
  const copy = button("Make a copy");
  const del = button("Delete");
  const editErr = el("p", { class: "err", role: "alert", hidden: true });
  const builtinNote = el("p", { class: "hint" }, "Built-in presets cannot be changed. Make a copy to edit the prompt.");
  let loaded: Preset | undefined;
  const differs = (p: Preset): boolean => name.value.trim() !== p.name || prompt.value.trim() !== p.prompt || kind.value !== p.kind;
  const dirty = (): boolean => !!loaded && loaded.origin !== "built_in" && differs(loaded);
  const paintSave = (): void => {
    save.disabled = !dirty();
  };
  const load = (p: Preset): void => {
    loaded = p;
    const own = p.origin !== "built_in";
    [name, kind, prompt].forEach((c) => ((c as HTMLInputElement).disabled = !own));
    name.value = p.name;
    kind.value = p.kind;
    prompt.value = p.prompt;
    save.hidden = del.hidden = !own;
    copy.textContent = own ? "Make a copy" : "Make an editable copy";
    builtinNote.hidden = own;
    editErr.hidden = true;
    resetDelete();
    paintSave();
  };
  [name, kind, prompt].forEach((c) => c.addEventListener("input", paintSave));
  save.addEventListener("click", () =>
    void act(async () => {
      if (!loaded) return;
      await call("update", { id: loaded.id, name: name.value, prompt: prompt.value, kind: kind.value });
      flash(save, "Saved");
    }, editErr),
  );
  copy.addEventListener("click", () => void act(() => call("duplicate", { id: loaded?.id }), editErr));
  // Deleting cannot be undone: the first click asks, the second deletes.
  let armed: ReturnType<typeof setTimeout> | undefined;
  function resetDelete(): void {
    clearTimeout(armed);
    armed = undefined;
    del.textContent = "Delete";
  }
  del.addEventListener("click", () => {
    if (!armed) {
      del.textContent = "Click again to delete";
      armed = setTimeout(resetDelete, 3000);
      return;
    }
    resetDelete();
    void act(() => call("delete", { id: loaded?.id }), editErr);
  });

  // ---- import ----
  const importPath = el("input", { type: "text", class: "text", placeholder: "Path to the Trispr Flow settings.json", ariaLabel: "Trispr Flow settings file", spellcheck: false, autocomplete: "off" });
  const importOk = el("button", { type: "button", class: "path-ok" }, "Import");
  const importBrowse = button("Browse…");
  const importMsg = el("p", { class: "hint", hidden: true });
  const importErr = el("p", { class: "err", role: "alert", hidden: true });
  const paintImport = (done = false): void => {
    importOk.dataset.state = done ? "saved" : importPath.value.trim() ? "dirty" : "idle";
    importOk.textContent = done ? "Imported" : "Import";
    importOk.disabled = !done && !importPath.value.trim();
  };
  const runImport = async (): Promise<void> => {
    importErr.hidden = importMsg.hidden = true;
    try {
      const r = await call<ImportResult>("import", { path: importPath.value.trim() || null });
      const already = r.present ? ` ${r.present} already here.` : "";
      const skipped = r.skipped ? ` ${r.skipped} skipped: prompt too long.` : "";
      const active = r.active ? ` Active preset: ${r.active}.` : "";
      importMsg.textContent = `Imported ${r.added} ${r.added === 1 ? "preset" : "presets"}.${already}${skipped}${active}`;
      importMsg.hidden = false;
      paintImport(true);
      setTimeout(() => paintImport(), 1500);
    } catch (e) {
      importErr.textContent = message(e);
      importErr.hidden = false;
    }
  };
  importPath.addEventListener("input", () => paintImport());
  importPath.addEventListener("keydown", (e) => e.key === "Enter" && void runImport());
  importOk.addEventListener("click", () => void runImport());
  importBrowse.addEventListener("click", () => {
    pickFile([{ name: "Settings", extensions: ["json"] }], "Trispr Flow settings").then(
      (p) => p && ((importPath.value = p), paintImport(), void runImport()),
      (e) => ((importErr.textContent = message(e)), (importErr.hidden = false)),
    );
  });

  // ---- test ----
  const test = button("Try with sample text");
  const out = el("div", { class: "rf-out", hidden: true });
  const part = (label: string, body: string): Node[] => [el("p", { class: "hint" }, label), el("p", {}, body)];
  test.addEventListener("click", () =>
    void (async () => {
      test.disabled = true;
      out.hidden = false;
      out.replaceChildren(el("p", { class: "hint" }, "Working. The first run loads the model and can take several seconds."));
      try {
        const r = await call<TestResult>("test", {});
        const verdict = !r.accepted
          ? `${r.note} Your text would be pasted as spoken.`
          : r.kind === "clean"
            ? "Protection: the result keeps what you said and would be pasted."
            : "Protection: passed the basic checks. A rewrite is not compared with your wording.";
        out.replaceChildren(
          ...part("Input", r.input),
          ...part(`Output (${r.preset})`, r.output),
          el("p", { class: r.accepted ? "rf-ok" : "bad" }, verdict),
          el("p", { class: "hint" }, `${r.ms} ms`),
        );
      } catch (e) {
        out.replaceChildren(el("p", { class: "bad" }, message(e)));
      }
      test.disabled = false;
      void refreshStatus();
    })(),
  );

  // ---- wiring ----
  async function act(f: () => Promise<unknown>, err?: HTMLElement): Promise<void> {
    try {
      await f();
      if (err) err.hidden = true;
      await refresh();
    } catch (e) {
      if (err) ((err.textContent = message(e)), (err.hidden = false));
      else void refresh(); // a radio that failed goes back to the stored choice
    }
  }

  async function refresh(): Promise<void> {
    let state: State;
    try {
      state = await call<State>("state");
    } catch {
      return; // switched off: the host hides the section
    }
    paintList(state);
    paintStatus(state.status);
    if (!importPath.value && state.old_path) importPath.value = state.old_path;
    paintImport();
    const active = state.presets.find((p) => p.id === state.active);
    // Show the stored preset unless the user is in the middle of an edit (what was just saved counts as stored).
    const changed = !loaded || loaded.id !== active?.id || JSON.stringify(loaded) !== JSON.stringify(active);
    if (active && changed && (!loaded || loaded.id !== active.id || !dirty() || !differs(active))) load(active);
    test.disabled = false;
  }

  async function refreshStatus(): Promise<void> {
    try {
      paintStatus(await call<Status>("status"));
    } catch {
      /* switched off */
    }
  }

  host.replaceChildren(
    el("div", { class: "row info" }, el("p", { class: "label" }, "Status"), status),
    block("Preset", EXPLAIN, list),
    block(
      "Prompt",
      "What the model is told to do with your text.",
      el("div", { class: "rf-edit" }, el("div", { class: "rf-bar" }, name, kind), prompt, builtinNote, editErr, el("div", { class: "rf-bar" }, save, copy, del)),
    ),
    row(
      "Import from Trispr Flow",
      "Takes over your own presets and edited built-in presets from the old app. Imported presets are rewrite until you change them.",
      el("div", { class: "pathfield", role: "group" }, el("div", { class: "path-in" }, importPath, importOk), importBrowse),
      "wide",
      importMsg,
      importErr,
    ),
    block("Try it", "Runs the selected preset on a short sample with fillers and a self-correction, and shows whether the protection would keep the result.", test, out),
  );
  paintImport();
  await refresh();
  // Lists change only through calls; status only when a take starts or ends. No timer.
  void onAppEvent((e) => {
    if (e.type === "settings_changed") void refresh();
    else if (e.type === "state_changed" || (e.type === "error" && e.stage === "refinement")) void refreshStatus();
  });
  refreshSection = refresh;
}

let refreshSection: (() => Promise<void>) | undefined;

export const refinement: FrontendModule = {
  name: "refinement",
  order: 110,
  title: "Refinement",
  description: "Tidies or rewrites the text with a local language model before it is pasted. If the model is slow or fails, the text is pasted as spoken.",
  mountSettings,
  onEnabledChange: (on) => on && void refreshSection?.(),
};
