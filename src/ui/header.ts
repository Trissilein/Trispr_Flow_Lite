// The header strip shared by the windows: state, input level, key figures and the flow line, with a
// small menu for what is shown. Everything it shows comes from events and from `get_status`; memory
// is read only while the window is visible and in front (see `createPoller`). The choices are a
// plain UI preference in localStorage; all windows come from one origin, so they share it.
import "./header.css";
import { getStatus, onAppEvent, systemStats } from "../core/ipc";
import type { AppEvent, DictationStats, PipelineState, SystemStats } from "../core/types";
import { h } from "./dom";
import { idleFlow, onDone, onState, RESULT_LABEL, retarget, stepText, type Flow } from "./flow";
import { CHIPS, createPoller, figure, fmtMs, parsePrefs, wantsMemory, type ChipId, type Prefs } from "./metrics";

const KEY = "tfl.header";
const MEMORY_EVERY_MS = 5000;

const STATE_TEXT: Record<PipelineState, string> = {
  idle: "Ready",
  recording: "Listening",
  transcribing: "Transcribing",
  refining: "Refining",
  pasting: "Pasting",
};

type FigureId = "transcribe" | "refine" | "dictations" | "vram" | "ram";
const FIGURES: [FigureId, string][] = [
  ["transcribe", "Transcription"],
  ["refine", "Refinement"],
  ["dictations", "Dictations"],
  ["vram", "VRAM"],
  ["ram", "App RAM"],
];

function load(): Prefs {
  try {
    return parsePrefs(localStorage.getItem(KEY));
  } catch {
    return parsePrefs(null); // storage blocked: the defaults, nothing remembered
  }
}

let menus = 0;

/** Fill `host` with the strip. `title` adds the app name in front. Returns a function that stops everything. */
export function mountHeader(host: HTMLElement, opts: { title?: string } = {}): () => void {
  let prefs = load();
  let stats: DictationStats | null = null;
  let sys: SystemStats | null = null;
  let flow: Flow = idleFlow([]);
  let modules = "";
  let dead = false;
  let shown = 0;

  // ---- parts
  const dot = h("span", { class: "dot", "data-state": "idle" });
  const stateText = h("span", {}, STATE_TEXT.idle);
  const state = h("p", { class: "state", role: "status" }, dot, stateText);
  const bar = h("i");
  const meter = h("div", { class: "meter", "aria-hidden": "true" }, bar);
  const chips = new Map(
    FIGURES.map(([id, label]) => {
      const value = h("b", {}, "–");
      return [id, { li: h("li", { class: "chip" }, label, " ", value), value }] as const;
    }),
  );
  const flowEl = h("ol", { class: "flow", "aria-label": "Last dictation" });

  const popId = `hdr-pop-${++menus}`;
  const boxes = new Map<ChipId, HTMLInputElement>();
  const list = h("fieldset", { class: "hdr-list" }, h("legend", {}, "Show in the header"));
  for (const c of CHIPS) {
    const box = h("input", { type: "checkbox" });
    box.addEventListener("change", () => choose(c.id, box.checked));
    boxes.set(c.id, box);
    list.append(h("label", {}, box, c.label));
  }
  const pop = h("div", { class: "hdr-pop", id: popId, popover: "auto" }, list);
  const button = h("button", { type: "button", class: "hdr-menu", popovertarget: popId, "aria-haspopup": "true" }, "Customize");
  pop.addEventListener("toggle", (e) => {
    if ((e as ToggleEvent).newState !== "open") return;
    const r = button.getBoundingClientRect();
    pop.style.top = `${r.bottom + 4}px`;
    pop.style.right = `${document.documentElement.clientWidth - r.right}px`;
  });

  host.classList.add("hdr");
  host.append(
    h("div", { class: "hdr-row" }, opts.title && h("h1", {}, opts.title), state, meter, h("ul", { class: "chips", "aria-label": "Key figures" }, ...[...chips.values()].map((c) => c.li)), button, pop),
    flowEl,
  );

  // ---- painting
  const paintChips = (): void => {
    for (const [id, c] of chips) {
      const f = figure(id, stats, sys);
      c.value.textContent = f.value;
      c.li.title = f.title;
    }
  };

  const paintFlow = (): void => {
    const steps = flow.steps.map((s, i) => {
      const note = s.note ?? (s.ms !== undefined ? fmtMs(s.ms) : "");
      // The arrow belongs to its step, so a line break never starts a line with one.
      const arrow = i < flow.steps.length - 1 && h("i", { class: "arr", "aria-hidden": "true" }, "→");
      return h("li", { class: "step", "data-s": s.state, title: stepText(s), "aria-label": stepText(s) }, h("span", {}, s.label), note && h("small", {}, note), arrow);
    });
    const r = flow.result;
    if (r) steps.push(h("li", { class: "res", "data-r": r.kind, title: r.why ?? "", "aria-label": `Result: ${RESULT_LABEL[r.kind]}${r.why ? `. ${r.why}` : ""}` }, RESULT_LABEL[r.kind]));
    flowEl.replaceChildren(...steps);
  };

  const paintPrefs = (): void => {
    state.hidden = !prefs.state;
    meter.hidden = !prefs.level;
    flowEl.hidden = !prefs.flow;
    for (const [id, c] of chips) c.li.hidden = !prefs[id];
    for (const [id, box] of boxes) box.checked = prefs[id];
  };

  /** Why the last take failed. The pipeline says "failed" and then "idle": the strip stays on "Error" until the next take. */
  let failure: string | null = null;
  const setState = (s: PipelineState): void => {
    if (s !== "idle") failure = null;
    const bad = s === "idle" && failure !== null;
    dot.dataset.state = bad ? "error" : s;
    stateText.textContent = bad ? "Error" : STATE_TEXT[s];
    state.title = bad ? failure! : "";
    if (s !== "recording") feed(null);
    flow = onState(flow, s);
    paintFlow();
  };

  /** Level bar: falls by 0.1 per event so peaks stay readable (same curve as the settings page). */
  const feed = (rms: number | null): void => {
    const raw = rms === null ? 0 : Math.min(1, Math.max(0, (20 * Math.log10(Math.max(rms, 1e-5)) + 60) / 60));
    shown = rms === null ? 0 : Math.max(raw, shown - 0.1);
    bar.style.transform = `scaleX(${shown})`;
  };

  // ---- memory: read only while someone can see it
  const poller = createPoller({
    every: MEMORY_EVERY_MS,
    active: () => !dead && wantsMemory(prefs, document.visibilityState === "visible", document.hasFocus()),
    read: () =>
      systemStats().then((s) => {
        sys = s;
        paintChips();
      }),
  });
  const sync = (): void => poller.sync();

  function choose(id: ChipId, on: boolean): void {
    prefs = { ...prefs, [id]: on };
    try {
      localStorage.setItem(KEY, JSON.stringify(prefs));
    } catch {
      // not remembered, still applied in this window
    }
    paintPrefs();
    sync();
  }

  const onStorage = (e: StorageEvent): void => {
    if (e.key !== KEY && e.key !== null) return;
    prefs = load();
    paintPrefs();
    sync();
  };

  // ---- data
  async function refresh(first = false): Promise<void> {
    const st = await getStatus();
    stats = st.stats;
    if (first) setState(st.state);
    const names = st.modules.filter((m) => m.enabled).map((m) => m.name);
    if (names.join() !== modules) {
      modules = names.join();
      flow = retarget(flow, names);
    }
    paintChips();
    paintFlow();
  }

  const onEvent = (e: AppEvent): void => {
    switch (e.type) {
      case "state_changed":
        return setState(e.state);
      case "level":
        return feed(e.rms);
      case "dictation_done":
        stats = e.stats;
        failure = e.outcome === "failed" ? (e.reason ?? "The dictation failed.") : null;
        flow = onDone(flow, e);
        paintChips();
        paintFlow();
        return poller.kick();
      case "settings_changed":
        return void refresh().catch(() => undefined);
    }
  };

  paintPrefs();
  paintChips();
  paintFlow();
  window.addEventListener("focus", sync);
  window.addEventListener("blur", sync);
  window.addEventListener("storage", onStorage);
  document.addEventListener("visibilitychange", sync);
  // Listen first, then read, so no event between the two is lost.
  const unlisten = onAppEvent(onEvent).then(async (off) => {
    await refresh(true).catch(() => undefined);
    return off;
  });
  sync();

  return () => {
    dead = true;
    sync();
    window.removeEventListener("focus", sync);
    window.removeEventListener("blur", sync);
    window.removeEventListener("storage", onStorage);
    document.removeEventListener("visibilitychange", sync);
    void unlisten.then((off) => off());
  };
}
