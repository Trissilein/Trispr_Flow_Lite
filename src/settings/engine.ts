// Engine section: what technology runs (speech engine and version, backend, model, the facts each
// module reports) and the two engine settings. The folder and file paths sit under "Advanced".
import { engineInfo } from "../core/ipc";
import type { EngineReport } from "../core/types";
import { frontendModules } from "../modules";
import { card, group, pathField, pickFile, pickFolder, row, select, uid } from "./controls";
import { h, titleCase } from "./dom";

const IDLE_OPTIONS: [string, string][] = [
  ["60", "1 minute"],
  ["300", "5 minutes"],
  ["900", "15 minutes"],
  ["1800", "30 minutes"],
  ["3600", "1 hour"],
  ["14400", "4 hours"],
];

const TAKE_OPTIONS: [string, string][] = [
  ["60", "1 minute"],
  ["120", "2 minutes"],
  ["300", "5 minutes"],
  ["600", "10 minutes"],
  ["1800", "30 minutes"],
  ["3600", "1 hour"],
];

const BACKEND: Record<string, string> = { vulkan: "Vulkan", cuda: "CUDA", cpu: "CPU" };

/** A read-only row: label, one-line explanation, value. The value can change later. */
function fact(label: string, hint: string): { el: HTMLElement; set(value: string | Node, hint?: string): void } {
  const out = h("output", { class: "val", id: uid("fact") });
  const r = row(label, hint, out);
  const hintEl = r.el.querySelector(".hint")!;
  return {
    el: r.el,
    set(value, newHint) {
      out.replaceChildren(value);
      if (newHint !== undefined) hintEl.textContent = newHint;
    },
  };
}

export interface Engine {
  el: HTMLElement;
  /** Read `engine_info` again (engine started or stopped, settings changed, window in front). */
  refresh(): void;
  /** Open "Advanced" and put the cursor in the field of this setting. */
  reveal(key: string): void;
}

export function engineGroup(): Engine {
  const engine = fact("Speech engine", "Speech recognition runs on this PC.");
  const state = fact("State", "Starts with your first dictation and loads the model.");
  const model = fact("Speech model", "Loaded by the engine.");
  const facts = card(engine.el, state.el, model.el);

  const modelFilters = [{ name: "Whisper model", extensions: ["bin"] }];
  const wide = (label: string, hint: string, field: HTMLElement, key: string): HTMLElement => {
    const r = row(label, hint, field, key).el;
    r.classList.add("wide");
    return r;
  };
  const advanced = h(
    "details",
    { class: "adv" },
    h("summary", {}, "Advanced"),
    card(
      wide("Engine folder", "Folder with whisper-server. Empty uses the built-in location.", pathField("engine_dir", "engine folder", "Default", pickFolder), "engine_dir"),
      wide("Model file", "Whisper model (.bin). Empty uses the default model.", pathField("model_path", "model file", "Default", () => pickFile(modelFilters)), "model_path"),
    ),
  );

  const el = group(
    "Engine",
    null,
    facts,
    card(
      row("Stop after idle", "The engine stops after this time without dictation and gives back graphics memory.", select("engine_idle_timeout_s", IDLE_OPTIONS, String, Number, (v) => `${Math.round(Number(v) / 60)} minutes`), "engine_idle_timeout_s").el,
      row("Longest recording", "A recording ends by itself after this time, in case a toggle is left on.", select("max_take_s", TAKE_OPTIONS, String, Number, (v) => `${v} seconds`), "max_take_s").el,
    ),
    advanced,
  );

  function paint(r: EngineReport): void {
    const w = r.whisper;
    // The core fills in the version a module reports under the label "whisper.cpp".
    const version = w.version;
    const backend = BACKEND[w.backend];
    // "unknown (tested with 1.9.5)": a folder of the user's own; say so in the hint, keep the value short.
    const unknown = version.startsWith("unknown");
    const tested = /tested with ([^)]+)/.exec(version)?.[1];
    engine.set(
      `whisper.cpp${unknown ? "" : ` ${version}`}${backend ? ` · ${backend}` : ""}`,
      unknown ? `Version unknown: this is not a build we know.${tested ? ` Tested with ${tested}.` : ""}` : "Speech recognition runs on this PC.",
    );
    const dot = h("span", { class: "dot", "data-state": w.running ? "on" : "idle" });
    state.set(h("span", { class: "engine-state" }, dot, w.running ? `Running${w.port ? `, port ${w.port}` : ""}` : "Stopped"));
    model.set(w.model ?? "none found");
    facts.replaceChildren(
      engine.el,
      state.el,
      model.el,
      ...r.modules.flatMap((m) => {
        const title = frontendModules.find((f) => f.name === m.module)?.title ?? titleCase(m.module);
        return m.items.map((i) => {
          const f = fact(`${title} ${i.label.toLowerCase()}`, "");
          // A module that reports its running state does so as an item labelled "State"; it gets the same dot as the speech engine.
          f.set(i.label.toLowerCase() === "state" ? h("span", { class: "engine-state" }, h("span", { class: "dot", "data-state": /^(running|ready|loaded)/i.test(i.value) ? "on" : "idle" }), i.value) : i.value);
          return f.el;
        });
      }),
    );
  }

  const refresh = (): void => void engineInfo().then(paint, () => state.set("Not available"));
  refresh();
  window.addEventListener("focus", refresh);
  return {
    el,
    refresh,
    reveal(key) {
      advanced.open = true;
      advanced.querySelector<HTMLInputElement>(`[data-key="${key}"] input`)?.focus();
    },
  };
}
