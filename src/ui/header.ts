// The header strip of every window, one row of 40 px (UI review, variant A): dot and state, the level only
// while listening; the flow of the last dictation; the average times, muted, on the right. Everything comes
// from events and one `get_status` at start (it carries the last take, so a window opened later shows it too). Nothing polls; memory figures live in the Engine section.
import "./header.css";
import { getStatus, onAppEvent } from "../core/ipc";
import type { AppEvent, PipelineState } from "../core/types";
import { h, meter } from "./dom";
import { idleFlow, onDone, onState, restore, resultText, retarget, stepText, type Flow } from "./flow";
import { averages } from "./metrics";

const STATE_TEXT: Record<PipelineState, string> = {
  idle: "Ready",
  recording: "Listening",
  transcribing: "Transcribing",
  refining: "Refining",
  pasting: "Pasting",
};

/** Fill `host` with the strip. Returns a function that stops it. */
export function mountHeader(host: HTMLElement): () => void {
  let flow: Flow = idleFlow([]);
  let modules = "";
  /** Why the last take failed. The pipeline says "failed" and then "idle": the strip stays on "Error" until the next take. */
  let failure: string | null = null;
  /** The engine is missing or failed (`engine_status`): the idle word says so before a take. */
  let noEngine = false;
  let cur: PipelineState = "idle";

  const dot = h("span", { class: "dot", "data-state": "idle" });
  const word = h("span", {}, STATE_TEXT.idle);
  const level = meter();
  const state = h("p", { class: "state", role: "status" }, dot, word, level.el);
  const flowEl = h("ol", { class: "flow", "aria-label": "Last dictation" });
  const avg = h("p", { class: "avg" });
  const ver = h("p", { class: "avg", title: "Trispr Flow Lite version" });
  host.classList.add("hdr");
  host.append(state, flowEl, avg, ver);

  // Nothing wraps: when the steps do not fit, first the arrows go, then the steps that went normally.
  const fit = (): void => {
    for (const level of ["", "1", "2"]) {
      flowEl.dataset.tight = level;
      if (flowEl.scrollWidth <= flowEl.clientWidth) return;
    }
  };
  const watch = new ResizeObserver(fit);
  watch.observe(host);

  const paintFlow = (): void => {
    if (!flow.result && flow.steps.every((s) => s.state === "idle")) return void flowEl.replaceChildren(h("li", { class: "hint" }, "No dictation yet"));
    const steps = flow.steps.map((s) => h("li", { class: "step", "data-s": s.state, "data-f": s.flag ? "1" : undefined, title: stepText(s) }, s.label, s.note && h("small", {}, s.note)));
    const r = flow.result;
    const tone = r?.kind === "refined" ? "ok" : r?.kind === "failed" ? "alert" : undefined;
    if (r) steps.push(h("li", {}, h("span", { class: "tag", "data-tone": tone, title: r.why ?? "" }, resultText(r))));
    flowEl.replaceChildren(...steps);
    fit();
  };

  const setState = (s: PipelineState): void => {
    cur = s;
    if (s !== "idle") failure = null;
    const bad = s === "idle" && failure !== null;
    dot.dataset.state = bad ? "error" : s;
    word.textContent = bad ? "Error" : s === "idle" && noEngine ? "Whisper missing" : STATE_TEXT[s];
    state.title = bad ? failure! : "";
    if (s !== "recording") level.feed(null);
    flow = onState(flow, s);
    paintFlow();
  };

  const paintAvg = (stats: Parameters<typeof averages>[0]): void => {
    const a = averages(stats);
    avg.textContent = a?.text ?? "";
    avg.title = a?.title ?? "";
  };

  async function refresh(first = false): Promise<void> {
    const st = await getStatus();
    paintAvg(st.stats);
    ver.textContent = `v${st.version}`;
    if (first && st.state === "idle" && st.last?.outcome === "failed") failure = st.last.reason ?? "The dictation failed.";
    noEngine = !!st.engine && st.engine.status !== "ready";
    if (first) setState(st.state);
    const names = st.modules.filter((m) => m.enabled).map((m) => m.name).join();
    if (names !== modules) {
      modules = names;
      flow = retarget(flow, names.split(","));
    }
    if (first) flow = restore(flow, st.state, st.last);
    paintFlow();
  }

  const onEvent = (e: AppEvent): void => {
    if (e.type === "state_changed") return setState(e.state);
    if (e.type === "level") return level.feed(e.rms);
    if (e.type === "engine_status") return ((noEngine = e.status !== "ready"), setState(cur));
    if (e.type === "settings_changed") return void refresh().catch(() => undefined);
    if (e.type !== "dictation_done") return;
    failure = e.outcome === "failed" ? (e.reason ?? "The dictation failed.") : null;
    flow = onDone(flow, e);
    paintAvg(e.stats);
    paintFlow();
  };

  paintFlow();
  // Listen first, then read, so no event between the two is lost.
  const unlisten = onAppEvent(onEvent).then(async (off) => {
    await refresh(true).catch(() => undefined);
    return off;
  });
  return () => {
    watch.disconnect();
    void unlisten.then((off) => off());
  };
}
