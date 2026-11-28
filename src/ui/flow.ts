// The flow line: which step of a dictation runs and how each step ended. Pure functions, no DOM,
// no runtime imports (Node runs the tests on this file as it is). Events in, steps out.
import type { Dictation, PipelineState } from "../core/types";

export type StepState = "idle" | "active" | "ok" | "unchanged" | "bypassed" | "rejected" | "failed" | "timeout" | "stopped";

export interface Step {
  id: string;
  label: string;
  state: StepState;
  /** Short word shown next to the label, only where the step went differently ("skipped", "rejected"). */
  note?: string;
  /** Duration of the step in ms, when known. */
  ms?: number;
  /** Why, for the tooltip and the screen reader. */
  why?: string;
  /** Something unusual happened in an otherwise normal step (the engine had to restart). */
  flag?: boolean;
}

export type ResultKind = "raw" | "refined" | "unchanged" | "held" | "cancelled" | "dropped" | "failed";

export interface Flow {
  steps: Step[];
  /** How the last dictation ended; null until one ended. It stays until the next one starts. */
  result: { kind: ResultKind; why?: string; short?: string } | null;
}

/** What `dictation_done` gives the flow. */
export type Done = Pick<Dictation, "outcome" | "reason" | "take_ms" | "raw" | "cleaned" | "stages" | "transcribe_ms" | "engine_restarts">;

/** Text stages the flow knows by name, in the order they run. Others are appended as they appear. */
const STAGE_LABELS: [string, string][] = [
  ["vocab", "Vocabulary"],
  ["refinement", "Refinement"],
];
/** The stage that `state_changed(refining)` stands for. */
const REFINING = "refinement";

const HEAD: [string, string][] = [
  ["record", "Record"],
  ["whisper", "Whisper"],
  ["rules", "Rules"],
];

const titleCase = (s: string): string => s.charAt(0).toUpperCase() + s.slice(1).replace(/[_-]+/g, " ");

/** The steps for the enabled modules (names as in `get_status().modules`). */
export function stepList(enabledModules: string[]): Step[] {
  const stages = STAGE_LABELS.filter(([id]) => enabledModules.includes(id));
  return [...HEAD, ...stages, ["output", "Output"]].map(([id, label]) => ({ id, label, state: "idle" as const }));
}

export const idleFlow = (enabledModules: string[]): Flow => ({ steps: stepList(enabledModules), result: null });

/** The module list changed: keep what is known about the steps that stay. */
export function retarget(flow: Flow, enabledModules: string[]): Flow {
  const old = new Map(flow.steps.map((s) => [s.id, s]));
  return { ...flow, steps: stepList(enabledModules).map((s) => old.get(s.id) ?? s) };
}

/** Everything up to `id` is done, `id` runs, the rest waits. */
function advance(flow: Flow, id: string): Flow {
  const at = flow.steps.findIndex((s) => s.id === id);
  if (at < 0) return flow;
  const steps = flow.steps.map((s, i): Step => {
    if (i < at) return s.state === "idle" || s.state === "active" ? { ...s, state: "ok" } : s;
    return i === at ? { ...s, state: "active" } : { ...s, state: "idle" };
  });
  return { ...flow, steps };
}

/** `state_changed`. The last result stays on screen until a new recording starts. */
export function onState(flow: Flow, state: PipelineState): Flow {
  switch (state) {
    case "recording":
      return advance({ steps: flow.steps.map((s) => ({ id: s.id, label: s.label, state: "idle" })), result: null }, "record");
    case "transcribing":
      return advance(flow, "whisper");
    case "refining": {
      const stages = flow.steps.filter((s) => !HEAD.some(([id]) => id === s.id) && s.id !== "output");
      const target = stages.find((s) => s.id === REFINING) ?? stages[stages.length - 1];
      return target ? advance(flow, target.id) : flow;
    }
    case "pasting":
      return advance(flow, "output");
    default:
      return flow;
  }
}

/** A window opened later: `get_status().last` is the last take (without its texts), shown while nothing runs. */
export const restore = (flow: Flow, state: PipelineState, last: Done | null): Flow => (last && state === "idle" ? onDone(flow, last) : flow);

/** Where a take that did not reach the end stopped. */
function stopStep(d: Done): string | null {
  if (d.outcome === "cancelled") return "record";
  if (d.outcome === "held") return "output";
  if (d.outcome === "dropped") return d.reason === "too_short" ? "record" : d.reason === "empty" ? "whisper" : "rules";
  if (d.outcome === "failed") {
    const stage = (d.reason ?? "").split(":")[0];
    return stage === "microphone" ? "record" : stage === "transcription" ? "whisper" : stage === "paste" ? "output" : "whisper";
  }
  return null;
}

/** No text field had the focus: nothing was pasted, the text waits for the paste hotkey. */
const HELD = "No text field had the focus, so nothing was pasted. Paste last dictation pastes it.";

const DROPPED: Record<string, string> = {
  too_short: "The key was held too briefly to count as a dictation.",
  silence: "Very quiet audio with a very short text is treated as noise.",
  hallucination: "A phrase the speech engine invents on silence was removed.",
  empty: "The speech engine returned no text.",
};

/** `dictation_done`: the whole truth about one take. Replaces every step. */
export function onDone(flow: Flow, d: Done): Flow {
  const traces = new Map(d.stages.map((t) => [t.module, t]));
  const known = new Set(flow.steps.map((s) => s.id));
  const extra = d.stages.filter((t) => !known.has(t.module)).map((t): Step => ({ id: t.module, label: titleCase(t.module), state: "idle" }));
  const list = [...flow.steps.slice(0, -1), ...extra, flow.steps[flow.steps.length - 1]];
  const stop = stopStep(d);
  const stopAt = stop === null ? list.length : list.findIndex((s) => s.id === stop);
  const reasonText = d.reason ? (DROPPED[d.reason] ?? d.reason) : undefined;

  const steps = list.map((s, i): Step => {
    const base: Step = { id: s.id, label: s.label, state: "idle" };
    if (i > stopAt) return base;
    const atStop = i === stopAt;
    switch (s.id) {
      case "record":
        if (!atStop) return { ...base, state: "ok", ms: d.take_ms };
        return d.outcome === "failed"
          ? { ...base, state: "failed", note: "failed", why: reasonText }
          : { ...base, state: "stopped", note: d.outcome === "cancelled" ? "cancelled" : "too short", why: d.outcome === "cancelled" ? "Cancelled with Esc." : reasonText };
      case "whisper": {
        const n = d.engine_restarts ?? 0;
        const restarted = n > 0 ? [n === 1 ? "Speech engine restarted once." : `Speech engine restarted ${n} times.`] : [];
        const mark = { flag: n > 0 || undefined };
        const why = [...restarted, ...(atStop && reasonText ? [reasonText] : [])].join(" ") || undefined;
        if (!atStop) return { ...base, ...mark, state: "ok", ms: d.transcribe_ms ?? undefined, why };
        return d.outcome === "failed" ? { ...base, ...mark, state: "failed", note: "failed", why } : { ...base, ...mark, state: "stopped", note: "no text", why };
      }
      case "rules":
        if (atStop) return { ...base, state: "stopped", note: d.reason === "silence" ? "silence" : "filtered", why: reasonText };
        return { ...base, state: d.raw !== d.cleaned ? "ok" : "unchanged" };
      case "output":
        if (d.outcome === "held") return { ...base, state: "stopped", note: "held", why: HELD };
        return d.outcome === "failed" ? { ...base, state: "failed", note: "failed", why: reasonText } : { ...base, state: "ok" };
      default:
        return stageStep(base, traces.get(s.id));
    }
  });

  const ran = d.stages.find((t) => t.module === REFINING)?.outcome;
  const refined = ran === "changed";
  const bad = d.stages.find((t) => t.outcome === "rejected" || t.outcome === "failed" || t.outcome === "timeout");
  // "Unchanged": refinement kept the text and no other stage changed it or failed.
  const unchanged = ran === "unchanged" && !bad && !d.stages.some((t) => t.outcome === "changed");
  const result: Flow["result"] =
    d.outcome === "pasted"
      ? { kind: refined ? "refined" : unchanged ? "unchanged" : "raw", why: unchanged ? "Refinement ran and kept your text as it was." : bad ? `Raw text was pasted: ${titleCase(bad.module)} ${bad.outcome === "rejected" ? "was rejected" : bad.outcome === "timeout" ? "took too long" : "failed"}.` : undefined, short: bad && SHORT[bad.outcome] }
      : { kind: d.outcome, why: d.outcome === "held" ? HELD : reasonText, short: d.outcome === "failed" ? (d.reason ?? "").split(":")[0] || undefined : SHORT[d.reason ?? ""] };
  return { steps, result };
}

function stageStep(base: Step, t: Done["stages"][number] | undefined): Step {
  if (!t) return { ...base, state: "bypassed", note: "not run", why: "This step left no result." };
  const why = t.reason;
  switch (t.outcome) {
    case "changed":
      return { ...base, state: "ok", ms: t.ms };
    case "unchanged":
      return { ...base, state: "unchanged", ms: t.ms };
    case "skipped":
      return { ...base, state: "bypassed", note: "skipped", why: why ? `Skipped: ${why}.` : "Skipped." };
    case "rejected":
      return { ...base, state: "rejected", note: "rejected", ms: t.ms, why: `The guard rejected the result${why ? `: ${why}` : ""}. The raw text was pasted.` };
    case "timeout":
      return { ...base, state: "timeout", note: "timeout", ms: t.ms, why: "It took longer than allowed. The raw text was pasted." };
    case "failed":
      return { ...base, state: "failed", note: "failed", ms: t.ms, why: `${why ?? "It failed"}. The raw text was pasted.` };
  }
}

export const RESULT_LABEL: Record<ResultKind, string> = { raw: "Raw", refined: "Refined", unchanged: "Unchanged", held: "Held", cancelled: "Cancelled", dropped: "Dropped", failed: "Failed" };

/** Short reasons for the result tag ("Raw · guard"). */
const SHORT: Record<string, string> = { rejected: "guard", timeout: "timeout", failed: "failed", too_short: "too short", silence: "silence", hallucination: "filtered", empty: "no text" };

/** Text of the result tag: the kind and, where it went differently, a short reason. */
export const resultText = (r: NonNullable<Flow["result"]>): string => (r.short ? `${RESULT_LABEL[r.kind]} · ${r.short}` : RESULT_LABEL[r.kind]);

const STATE_WORD: Record<StepState, string> = {
  idle: "waiting",
  active: "running",
  ok: "done",
  unchanged: "no change",
  bypassed: "bypassed",
  rejected: "rejected",
  failed: "failed",
  timeout: "timed out",
  stopped: "stopped",
};

/** One sentence per step for the tooltip and the screen reader. */
export const stepText = (s: Step): string => `${s.label}: ${STATE_WORD[s.state]}${s.why ? `. ${s.why}` : ""}`;
