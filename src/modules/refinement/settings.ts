// Settings section of the refinement module. The host draws the title and the
// on/off switch; this adds the preset list, the editor, the import from the
// old app, the status and the test. Markup uses the settings page's classes
// (row, mode, text, select, btn, pathfield); refinement.css adds a few lines.
import type { FrontendModule } from "../index";
import { moduleCall, onAppEvent, pickFile, pickFolder, updateSettings } from "../../core/ipc";
import { changedWords } from "./diff";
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
  server_dir: string | null;
  model_path: string | null;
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
  idle: "Ready. The model loads when you dictate.",
  starting: "Loading the model.",
  running: "Running. The model is loaded.",
  error: "Error",
};

const KIND_LABEL: Record<Kind, string> = { clean: "Clean", rewrite: "Rewrite" };

const EXPLAIN = "Clean presets are checked against what you said; rewrite presets may change it all.";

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

/** Row whose content takes the full width under its text. */
const block = (name: string, hint: string, ...kids: HTMLElement[]): HTMLElement => el("div", { class: "row stack rf" }, label(name, hint), ...kids);

/** A closed section: one line (title and a short hint) until it is opened. */
function more(title: string, hint: string, ...kids: HTMLElement[]) {
  const t = el("span", { class: "label" }, title);
  const h = el("span", { class: "hint" }, hint);
  const d = el("details", { class: "row stack rf rf-more" }, el("summary", {}, t, h), el("div", { class: "rf-body" }, ...kids));
  return { el: d, title: t, hint: h };
}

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
  // The status is the hint line of the "Try it" row: one row less.
  const status = el("p", { class: "hint" });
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
            el("span", { class: "hint", title: p.hint ?? p.prompt }, p.hint ?? p.prompt.replace(/\s+/g, " ")),
          );
        }),
      );
      if (hadFocus) list.querySelector<HTMLInputElement>("input:checked")?.focus();
    }
    list.querySelectorAll<HTMLInputElement>("input").forEach((r) => (r.checked = r.value === s.active));
    // The list scrolls by itself from 7 entries on: keep the chosen one in view.
    const row = list.querySelector<HTMLElement>(".mode:has(:checked)");
    if (row && (row.offsetTop < list.scrollTop || row.offsetTop + row.offsetHeight > list.scrollTop + list.clientHeight)) list.scrollTop = row.offsetTop - 4;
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
  const promptBox = more("Prompt", "", el("div", { class: "rf-edit" }, el("div", { class: "rf-bar" }, name, kind), prompt, builtinNote, editErr, el("div", { class: "rf-bar" }, save, copy, del)));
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
    promptBox.title.textContent = own ? "Edit prompt" : "View prompt";
    promptBox.hint.textContent = own ? p.name : `${p.name}, built in`;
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
  const importBox = more(
    "Import from Trispr Flow",
    "Your own and edited presets from the old app",
    el("p", { class: "hint" }, "Imported presets are rewrite until you change them. Nothing is imported twice."),
    el("div", { class: "pathfield", role: "group" }, el("div", { class: "path-in" }, importPath, importOk), importBrowse),
    importMsg,
    importErr,
  );
  importPath.addEventListener("input", () => paintImport());
  importPath.addEventListener("keydown", (e) => e.key === "Enter" && void runImport());
  importOk.addEventListener("click", () => void runImport());
  importBrowse.addEventListener("click", () => {
    pickFile([{ name: "Settings", extensions: ["json"] }], "Trispr Flow settings").then(
      (p) => p && ((importPath.value = p), paintImport(), void runImport()),
      (e) => ((importErr.textContent = message(e)), (importErr.hidden = false)),
    );
  });

  // ---- files ----
  function fileBox(key: "server_dir" | "model_path", name: string, pick: () => Promise<string | null>) {
    const input = el("input", { type: "text", class: "text", placeholder: "Default", ariaLabel: name, spellcheck: false, autocomplete: "off" });
    const ok = el("button", { type: "button", class: "path-ok", ariaLabel: `Save ${name}` }, "Save");
    const browse = button("Browse…");
    const err = el("p", { class: "err", role: "alert", hidden: true });
    let stored = "";
    let edited = false;
    let saved = false;
    const paint = (): void => {
      const dirty = input.value.trim() !== stored;
      ok.dataset.state = saved ? "saved" : dirty ? "dirty" : "idle";
      ok.textContent = saved ? "Saved" : "Save";
      ok.disabled = !dirty && !saved;
    };
    const commit = async (value: string): Promise<void> => {
      const v = value.trim();
      if (v === stored) return;
      try {
        await updateSettings({ modules: { refinement: { [key]: v || null } } });
      } catch (e) {
        err.textContent = message(e);
        err.hidden = false;
        return;
      }
      (err.hidden = true), (stored = v), (edited = false), (saved = true);
      paint();
      setTimeout(() => ((saved = false), paint()), 1500);
    };
    input.addEventListener("input", () => ((edited = true), paint()));
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") void commit(input.value);
      else if (e.key === "Escape" && edited) ((edited = false), (input.value = stored), paint());
    });
    ok.addEventListener("click", () => void commit(input.value));
    browse.addEventListener("click", () =>
      pick().then(
        (p) => p && ((input.value = p), void commit(p)),
        (e) => ((err.textContent = message(e)), (err.hidden = false)),
      ),
    );
    const field = el("div", { class: "pathfield", role: "group" }, el("div", { class: "path-in" }, input, ok), browse);
    field.setAttribute("data-key", `modules.refinement.${key}`);
    return {
      el: el("div", { class: "rf-file" }, el("p", { class: "hint" }, name), field, err),
      set(v: string | null): void {
        stored = v ?? "";
        if (!edited) input.value = stored;
        paint();
      },
      focus: () => input.focus(),
    };
  }
  const runtimeFile = fileBox("server_dir", "Runtime folder (llama-server)", () => pickFolder("Refinement runtime folder"));
  const modelFile = fileBox("model_path", "Model file (.gguf)", () => pickFile([{ name: "GGUF model", extensions: ["gguf"] }], "Refinement model"));
  const filesBox = more("Runtime and model files", "Where llama-server and the model are; empty uses the default", runtimeFile.el, modelFile.el);
  // "Change..." in the Updates block lands here.
  window.addEventListener("tfl:goto", (e) => {
    const { section, field } = (e as CustomEvent<{ section: string; field?: string }>).detail;
    if (section !== "refinement" || (field && !field.startsWith("modules.refinement."))) return;
    filesBox.el.open = true;
    (filesBox.el.querySelector<HTMLInputElement>(`[data-key="${field ?? ""}"] input`) ?? filesBox.el.querySelector("input"))?.focus();
  });

  // ---- test ----
  const test = button("Try with sample text");
  const out = el("div", { class: "rf-out", hidden: true });
  const part = (label: string, body: string): Node[] => [el("p", { class: "hint" }, label), el("p", {}, body)];
  /** What the model changed, as chips: shown for clean presets, where "what changed" is the question. */
  const changes = (before: string, after: string): Node[] => {
    const { chips, more } = changedWords(before, after);
    if (!chips.length) return [el("p", { class: "hint" }, "No words changed (punctuation and case may have)")];
    return [
      el("p", { class: "hint" }, "Changed words"),
      el("p", { class: "rf-chips" }, ...chips.map((c) => el("span", { class: `rf-chip ${c.kind}` }, c.word)), ...(more ? [el("span", { class: "hint" }, `+${more} more`)] : [])),
    ];
  };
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
            ? "Passed the checks: same language, and negations, numbers and names are still there. Wording and verb forms can still change."
            : "Passed the basic checks (not empty, not a chat reply, not runaway). A rewrite is not compared with your wording.";
        out.replaceChildren(
          ...part("Input", r.input),
          ...part(`Output (${r.preset})`, r.output),
          ...(r.kind === "clean" ? changes(r.input, r.output) : []),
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
    runtimeFile.set(state.server_dir);
    modelFile.set(state.model_path);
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
    block("Preset", EXPLAIN, list),
    promptBox.el,
    importBox.el,
    filesBox.el,
    el("div", { class: "row" }, el("div", { class: "row-text" }, el("p", { class: "label" }, "Try it"), status), el("div", { class: "row-control" }, test), out),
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
  description: "Tidies or rewrites your text with a local model.",
  mountSettings,
  onEnabledChange: (on) => on && void refreshSection?.(),
};
