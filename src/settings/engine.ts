// Engine section: what technology runs (speech engine and version, backend, the facts each module reports).
// Which model is in use is the picker's business (updater module, file name in its row); memory is in the
// footer strip. The two time limits and the speech engine folder and model file sit in the closed "Advanced"
// fold (the only place to set them); Updates (a module) docks after it.
import { engineInfo, pickFile, pickFolder } from "../core/ipc";
import type { EngineReport } from "../core/types";
import { frontendModules } from "../modules";
import { fold, h, titleCase } from "../ui/dom";
import { card, group, pathField, row, select, uid } from "./controls";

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
function fact(label: string, hint: string, extra?: HTMLElement): { el: HTMLElement; set(value: string | Node, hint?: string, title?: string): void } {
  const out = h("output", { class: "val", id: uid("fact") });
  const r = row(label, hint, extra ? h("span", { class: "row-control" }, out, extra) : out);
  const hintEl = r.el.querySelector(".hint")!;
  return {
    el: r.el,
    set(value, newHint, title) {
      out.replaceChildren(value);
      out.title = title ?? "";
      if (newHint !== undefined) hintEl.textContent = newHint;
    },
  };
}

const running = (on: boolean, text: string): HTMLElement => h("span", { class: "row-control" }, h("span", { class: "dot", "data-state": on ? "on" : "idle" }), text);

export interface Engine {
  el: HTMLElement;
  /** Read `engine_info` again (engine started or stopped, settings changed, window in front). */
  refresh(): void;
}

export function engineGroup(): Engine {
  const engine = fact("Speech engine", "Speech recognition runs on this PC.");
  const state = fact("State", "Starts with your first dictation.");
  const model = fact("Speech model", "Loaded by the engine.");
  const facts = card(engine.el, state.el);

  const modelFilters = [{ name: "Whisper model", extensions: ["bin"] }];
  const stack = (label: string, hint: string, field: HTMLElement, key: string): HTMLElement => {
    const r = row(label, hint, field, key).el;
    r.classList.add("stack");
    return r;
  };
  const advanced = fold(
    { key: "engine.advanced", title: "Advanced", note: "Time limits, engine folder, model file" },
    row("Stop after idle", "Frees graphics memory after this time without dictation.", select("engine_idle_timeout_s", IDLE_OPTIONS, String, Number, (v) => `${Math.round(Number(v) / 60)} minutes`), "engine_idle_timeout_s").el,
    row("Longest recording", "Applies to every mode. When it is reached, the recording ends like a key release, is still transcribed and pasted, and you hear a short sound.", select("max_take_s", TAKE_OPTIONS, String, Number, (v) => `${v} seconds`), "max_take_s").el,
    stack("Engine folder", "The speech engine (whisper-server). Empty uses the default.", pathField("engine_dir", "engine folder", "Default", pickFolder), "engine_dir"),
    stack("Model file", "The Whisper speech model (.bin). Empty uses the picked one.", pathField("model_path", "model file", "Default", () => pickFile(modelFilters)), "model_path"),
  );
  const el = group("Engine", facts, card(advanced.el));

  function paint(r: EngineReport): void {
    const w = r.whisper;
    const backend = BACKEND[w.backend];
    // "unknown (tested with 1.9.5)": a folder of the user's own; say so in the hint, keep the value short.
    const unknown = w.version.startsWith("unknown");
    const tested = /tested with ([^)]+)/.exec(w.version)?.[1];
    engine.set(
      `whisper.cpp${unknown ? "" : ` ${w.version}`}${backend ? ` · ${backend}` : ""}`,
      unknown ? `Version unknown: not a build we know.${tested ? ` Tested with ${tested}.` : ""}` : "Speech recognition runs on this PC.",
    );
    state.set(running(w.running, w.running ? `Running${w.port ? `, port ${w.port}` : ""}` : "Stopped"));
    model.set(w.model ?? "none found");
    facts.replaceChildren(
      engine.el,
      state.el,
      // With the model picker the file name is in its row; without it (no updater) the fact stays.
      ...(el.querySelector(".md") ? [] : [model.el]),
      ...r.modules.flatMap((m) => {
        const title = frontendModules.find((f) => f.name === m.module)?.title ?? titleCase(m.module);
        const rows = m.items.filter((i) => i.label.toLowerCase() !== "model").map((i) => {
          const f = fact(`${title} ${i.label.toLowerCase()}`, "");
          f.set(i.value);
          return f.el;
        });
        // A module that runs something reports its run state apart from its items (`ModuleTech.state`); it gets the same dot as the speech engine.
        if (m.state) {
          const f = fact(`${title} state`, "");
          f.set(running(m.state === "running", titleCase(m.state)));
          rows.unshift(f.el);
        }
        return rows;
      }),
    );
  }

  const refresh = (): void => void engineInfo().then(paint, () => state.set("Not available"));
  refresh();
  window.addEventListener("focus", refresh);
  return { el, refresh };
}
