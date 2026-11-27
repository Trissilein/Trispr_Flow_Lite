// Refinement in the settings window. The host draws the title and the switch; this adds the preset list
// ("Active: <name>" on top, the list at full height up to 7 entries, then it scrolls with the active one in
// view; on hover or focus each row shows its actions: Edit and Delete for own presets, Copy for built-in
// ones), "New preset", the editor (only for own presets), the active prompt to read, then the status and the sample
// test. The runtime folder and model file are set in Storage, Advanced (`into.storage`, slot "advanced").
import type { FrontendModule } from "../index";
import { engineInfo, moduleCall, onAppEvent, pickFile, pickFolder } from "../../core/ipc";
import { pathRow, row } from "../../settings/controls";
import { diffTags, wordDiff } from "../../ui/diff";
import { button, errText, fold, h } from "../../ui/dom";
import "./refinement.css";

type Kind = "clean" | "grammar" | "rewrite";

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

const STATUS_TEXT: Record<Status["state"], string> = {
  idle: "Ready. The model loads when you dictate.",
  starting: "Loading the model.",
  running: "Running. The model is loaded.",
  error: "Error",
};

const KIND_HINT: Record<Kind, string> = {
  clean: "Strict: the answer must keep your words; a translation, a rewrite or a respelled word is thrown away.",
  grammar: "Grammar fixes allowed: a word may be corrected (das to dass); a translation or rewrite is thrown away.",
  rewrite: "Free rewrite: may change anything; only checked for empty or runaway answers.",
};

/** Clean is the normal case and gets no tag; the other kinds get a neutral one. */
const kindTag = (p: Preset): HTMLElement | null => (p.kind === "clean" ? null : h("span", { class: "tag", title: KIND_HINT[p.kind] }, p.kind === "rewrite" ? "Rewrite" : "Grammar"));

/** A path row of Storage, Advanced, with a line for what runs right now and where it comes from. */
function fileBox(key: string, name: string, hint: string, pick: () => Promise<string | null>) {
  const r = pathRow(`modules.refinement.${key}`, name, hint, pick);
  const inUse = h("p", { class: "hint" });
  r.el.querySelector(".row-text")!.append(inUse);
  return { el: r.el, use: (text: string): void => void (inUse.textContent = `In use: ${text}`) };
}

async function mountSettings(host: HTMLElement): Promise<void> {
  const call = <T,>(method: string, args: unknown = null) => moduleCall<T>("refinement", method, args);
  let state: State | undefined;
  /** The own preset in the editor, or null when the editor is closed. */
  let editing: string | null = null;

  // ---- list ----
  const activeLine = h("p", { class: "label" });
  const listErr = h("p", { class: "err", role: "alert", hidden: true });
  const list = h("div", { class: "rf-list", role: "radiogroup", "aria-label": "Preset" });
  const newBtn = button("New preset", () => run(async () => openEditor((await call<{ id: string }>("create", {})).id), listErr), "btn sub sm");

  /** Delete asks in place: the first click arms it for 3 s, the second deletes. */
  function deleteButton(p: Preset): HTMLButtonElement {
    const b = h("button", { type: "button", class: "btn danger sm" }, "Delete");
    let armed: ReturnType<typeof setTimeout> | undefined;
    b.addEventListener("click", () => {
      if (!armed) return void ((b.textContent = "Delete?"), (armed = setTimeout(() => ((armed = undefined), (b.textContent = "Delete")), 3000)));
      clearTimeout(armed);
      if (editing === p.id) editing = null;
      void run(() => call("delete", { id: p.id }), listErr);
    });
    return b;
  }

  function paintList(s: State): void {
    const hadFocus = list.contains(document.activeElement) ? (document.activeElement as HTMLElement).dataset.id : undefined;
    const active = s.presets.find((p) => p.id === s.active);
    activeLine.replaceChildren(`Active: ${active?.name ?? "none"}`, " ", active ? (kindTag(active) ?? "") : "");
    list.replaceChildren(
      ...s.presets.map((p) => {
        const radio = h("input", { type: "radio", name: "rf-preset", value: p.id, checked: p.id === s.active, "data-id": p.id });
        radio.addEventListener("change", () => void run(() => call("select", { id: p.id }), listErr));
        const own = p.origin !== "built_in";
        const acts = own
          ? [h("button", { type: "button", class: "btn sub sm", onclick: () => openEditor(p.id) }, "Edit"), deleteButton(p)]
          : [button("Copy", () => run(async () => openEditor((await call<{ id: string }>("duplicate", { id: p.id })).id), listErr), "btn sub sm")];
        const text = p.hint ?? p.prompt.replace(/\s+/g, " ");
        return h(
          "div",
          { class: "rf-row", "data-on": p.id === s.active ? "1" : undefined },
          h("label", {}, radio, h("span", { class: "rf-name" }, p.name), kindTag(p), !own && h("span", { class: "tag" }, "Built in"), h("span", { class: "hint", title: p.prompt }, text)),
          h("span", { class: "rf-acts" }, ...acts),
        );
      }),
    );
    if (hadFocus) list.querySelector<HTMLInputElement>(`input[data-id="${hadFocus}"]`)?.focus();
    scrollActive();
  }
  /** Past 7 entries the list scrolls: keep the active one in view, also when the section becomes visible. */
  const scrollActive = (): void => {
    const on = list.querySelector<HTMLElement>("[data-on]");
    if (on && (on.offsetTop < list.scrollTop || on.offsetTop + on.offsetHeight > list.scrollTop + list.clientHeight)) list.scrollTop = on.offsetTop - list.clientHeight / 2;
  };
  new ResizeObserver(scrollActive).observe(list);

  // ---- editor (own presets only) and the active prompt to read ----
  const name = h("input", { type: "text", class: "text", "aria-label": "Preset name", spellcheck: false, maxLength: 48 });
  const kind = h("select", { class: "select", "aria-label": "Answer check" }, h("option", { value: "clean" }, "Strict: same words"), h("option", { value: "grammar" }, "Grammar fixes allowed"), h("option", { value: "rewrite" }, "Free rewrite"));
  const kindHint = h("p", { class: "hint" });
  const prompt = h("textarea", { class: "text", "aria-label": "Prompt", spellcheck: false, rows: 7 });
  const editErr = h("p", { class: "err", role: "alert", hidden: true });
  const save = h("button", { type: "button", class: "btn" }, "Save");
  const cancel = h("button", { type: "button", class: "btn sub" }, "Close");
  const editor = h("div", { class: "pad rf-edit", hidden: true }, h("div", { class: "rf-bar" }, name, kind), kindHint, prompt, editErr, h("div", { class: "rf-bar" }, save, cancel));
  const readPrompt = h("p", { class: "pad rf-prompt" });
  const promptFold = fold({ key: "refinement.prompt", title: "Prompt", note: "What the active preset asks the model" }, readPrompt);

  const loaded = (): Preset | undefined => state?.presets.find((p) => p.id === editing);
  const paintSave = (): void => {
    const p = loaded();
    kindHint.textContent = `The prompt is always used; this sets how the answer is checked: ${KIND_HINT[kind.value as Kind]}`;
    save.disabled = !p || (name.value.trim() === p.name && prompt.value.trim() === p.prompt && kind.value === p.kind);
  };
  function openEditor(id: string | null): void {
    editing = id;
    const p = loaded();
    editor.hidden = !p;
    editErr.hidden = true;
    if (!p) return;
    name.value = p.name;
    kind.value = p.kind;
    prompt.value = p.prompt;
    paintSave();
    name.focus();
  }
  [name, kind, prompt].forEach((c) => c.addEventListener("input", paintSave));
  save.addEventListener("click", () =>
    void run(async () => {
      await call("update", { id: editing, name: name.value, prompt: prompt.value, kind: kind.value });
      editing = null;
      editor.hidden = true;
    }, editErr),
  );
  cancel.addEventListener("click", () => openEditor(null));

  // ---- files ----
  const runtimeFile = fileBox("server_dir", "Runtime folder (llama-server)", "The program that runs the model. Empty uses the installed one.", () => pickFolder("Refinement runtime folder"));
  const modelFile = fileBox("model_path", "Model file (.gguf)", "The language model that tidies your text. Empty uses the picked one.", () => pickFile([{ name: "GGUF model", extensions: ["gguf"] }], "Refinement model"));
  files = h("div", { "data-slot": "advanced" }, runtimeFile.el, modelFile.el);
  /** What is in use right now and where it comes from. */
  async function paintUse(): Promise<void> {
    const [info, upd] = await Promise.all([engineInfo().catch(() => null), moduleCall<{ models: { group: string; used: boolean; default: boolean }[] }>("updater", "status").catch(() => null)]);
    const items = info?.modules.find((m) => m.module === "refinement")?.items ?? [];
    const get = (label: string): string => items.find((i) => i.label === label)?.value ?? "unknown";
    const picked = upd?.models.find((m) => m.group === "modules.refinement.model_path" && m.used);
    runtimeFile.use(`${get("Runtime")} · ${state?.server_dir ? "your own folder" : "default"}`);
    modelFile.use(`${get("Model")} · ${state?.model_path ? "your own file" : picked && !picked.default ? "picked in the model list" : "default"}`);
  }

  // ---- test ----
  const status = h("span", {});
  const out = h("div", { class: "pad rf-out", hidden: true });
  const part = (label: string, body: string): Node[] => [h("p", { class: "hint" }, label), h("p", {}, body)];
  const test = button("Try with sample text", async () => {
    out.hidden = false;
    out.replaceChildren(h("p", { class: "hint" }, "Working. The first run loads the model and can take several seconds."));
    try {
      const r = await call<TestResult>("test", {});
      const verdict = !r.accepted
        ? `${r.note} Your text would be pasted as spoken.`
        : r.kind !== "rewrite"
          ? "Passed the checks: same language; negations, numbers and names kept."
          : "Passed the basic checks. A rewrite is not compared with your wording.";
      const d = wordDiff(r.input, r.output);
      out.replaceChildren(
        ...part("Input", r.input),
        ...part(`Output (${r.preset})`, r.output),
        ...(r.kind !== "rewrite" ? [h("p", { class: "hint" }, d.chips.length ? "Changed words" : "No words changed (punctuation and case may have)"), h("div", { class: "tags" }, ...diffTags(d, h))] : []),
        h("p", { class: r.accepted ? "" : "bad" }, verdict),
        h("p", { class: "hint" }, `${r.ms} ms`),
      );
    } catch (e) {
      out.replaceChildren(h("p", { class: "bad" }, errText(e)));
    }
    void refresh();
  });

  // ---- wiring ----
  async function run(f: () => Promise<unknown>, err: HTMLElement): Promise<void> {
    try {
      await f();
      if (err.classList.contains("err")) err.hidden = true;
    } catch (e) {
      err.textContent = errText(e);
      err.hidden = false;
    }
    await refresh(); // a radio that failed goes back to the stored choice
  }

  function paintStatus(s: Status): void {
    status.textContent = s.state === "error" ? `Error: ${s.error ?? "unknown"}` : STATUS_TEXT[s.state];
    status.classList.toggle("bad", s.state === "error");
  }

  async function refresh(): Promise<void> {
    try {
      state = await call<State>("state");
    } catch {
      return; // switched off: the host hides the section
    }
    paintList(state);
    paintStatus(state.status);
    void paintUse();
    const active = state.presets.find((p) => p.id === state!.active);
    readPrompt.textContent = active?.prompt ?? "";
    promptFold.setNote(active ? `What “${active.name}” asks the model` : "");
    if (editing && !loaded()) openEditor(null);
  }

  const tryRow = row("Try it", "", test);
  tryRow.el.querySelector(".hint")!.append(status);
  host.replaceChildren(
    h("div", { class: "pad rf-top" }, activeLine, list, h("div", { class: "rf-bar" }, newBtn), listErr),
    editor,
    promptFold.el,
    tryRow.el,
    out,
  );
  await refresh();
  // Lists change only through calls; status only when a take starts or ends. No timer.
  void onAppEvent((e) => {
    if (e.type === "settings_changed") void refresh();
    else if (e.type === "state_changed" || (e.type === "error" && e.stage === "refinement")) void call<Status>("status").then(paintStatus, () => undefined);
  });
  refreshSection = refresh;
}

let refreshSection: (() => Promise<void>) | undefined;
/** The path rows, built by `mountSettings` (which the settings window awaits before it asks `into`). */
let files: HTMLElement | undefined;

export const refinement: FrontendModule = {
  name: "refinement",
  order: 110,
  title: "Refinement",
  description: "Tidies or rewrites your text with a local model.",
  mountSettings,
  onEnabledChange: (on) => on && void refreshSection?.(),
  into: { storage: async () => files ?? h("span") },
};
