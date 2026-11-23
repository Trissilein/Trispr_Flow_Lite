import type { FrontendModule } from "../index";
import { getSettings, moduleCall, onAppEvent, updateSettings } from "../../core/ipc";
import "./refinement.css";

type PresetId = "minimal" | "copy_words";

interface RefinementSettings {
  enabled: boolean;
  preset?: PresetId;
  custom_prompt?: string;
  deadline_ms?: number;
}

interface Status {
  state: "idle" | "starting" | "running" | "error";
  error: string | null;
  model: string | null;
  deadline_ms: number;
}

interface TestResult {
  input: string;
  output: string;
  accepted: boolean;
  note: string;
  ms: number;
}

const PRESETS: { id: PresetId; label: string; hint: string }[] = [
  {
    id: "minimal",
    label: "Minimal",
    hint: "Removes fillers and self-corrections, changes nothing else. The safest choice: it never translated in our tests.",
  },
  {
    id: "copy_words",
    label: "Copy words",
    hint: "Also adds punctuation and paragraphs. Cleaner text, but it can occasionally reword a phrase; those results are discarded.",
  },
];

const STATUS_TEXT: Record<Status["state"], string> = {
  idle: "Ready. The model loads when you start dictating and unloads when idle.",
  starting: "Loading the model.",
  running: "Running. The model is loaded.",
  error: "Error",
};

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Partial<HTMLElementTagNameMap[K]> & { className?: string } = {},
  ...children: (Node | string)[]
): HTMLElementTagNameMap[K] {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

function field(label: string, hint: string, control: HTMLElement): HTMLElement {
  return el(
    "label",
    { className: "rf-field" },
    el("span", { className: "rf-label" }, label),
    control,
    el("span", { className: "rf-hint" }, hint),
  );
}

async function mountSettings(host: HTMLElement): Promise<void> {
  const settings = await getSettings();
  const cfg = (settings.modules.refinement ?? { enabled: false }) as RefinementSettings;
  const save = (patch: Partial<RefinementSettings>) =>
    updateSettings({ modules: { refinement: patch } }).then(() => refresh());

  const enabled = el("input", { type: "checkbox", checked: cfg.enabled, id: "rf-enabled" });
  enabled.addEventListener("change", () => void save({ enabled: enabled.checked }));

  const presetGroup = el("fieldset", { className: "rf-presets" }, el("legend", {}, "Prompt preset"));
  for (const p of PRESETS) {
    const radio = el("input", {
      type: "radio",
      name: "rf-preset",
      value: p.id,
      checked: (cfg.preset ?? "minimal") === p.id,
    });
    radio.addEventListener("change", () => void save({ preset: p.id }));
    presetGroup.append(
      el(
        "label",
        { className: "rf-preset" },
        radio,
        el("span", { className: "rf-preset-text" }, el("strong", {}, p.label), el("span", { className: "rf-hint" }, p.hint)),
      ),
    );
  }

  const custom = el("textarea", { rows: 4, value: cfg.custom_prompt ?? "", spellcheck: false });
  custom.addEventListener("change", () => void save({ custom_prompt: custom.value }));

  const deadline = el("input", {
    type: "number",
    min: "500",
    max: "15000",
    step: "100",
    value: String(cfg.deadline_ms ?? 2500),
  });
  deadline.addEventListener("change", () => {
    const ms = Math.round(Number(deadline.value));
    if (Number.isFinite(ms)) void save({ deadline_ms: Math.min(15000, Math.max(500, ms)) });
  });

  const status = el("p", { className: "rf-status" });
  const result = el("div", { className: "rf-result", hidden: true });
  const test = el("button", { type: "button", className: "rf-button" }, "Try with sample text");
  test.addEventListener("click", () => void runTest());

  async function refresh(): Promise<void> {
    const on = (await getSettings()).modules.refinement?.enabled ?? false;
    enabled.checked = on;
    test.disabled = !on;
    status.dataset.state = on ? "" : "off";
    if (!on) {
      status.textContent = "Off. Dictated text is pasted as spoken.";
      return;
    }
    try {
      const s = await moduleCall<Status>("refinement", "status");
      status.dataset.state = s.state;
      status.textContent = s.state === "error" ? `Error: ${s.error ?? "unknown"}` : STATUS_TEXT[s.state];
    } catch (e) {
      status.dataset.state = "error";
      status.textContent = `Error: ${String(e)}`;
    }
  }

  async function runTest(): Promise<void> {
    test.disabled = true;
    result.hidden = false;
    result.replaceChildren(el("p", { className: "rf-hint" }, "Working. The first run loads the model and can take several seconds."));
    try {
      const r = await moduleCall<TestResult>("refinement", "test", {});
      result.replaceChildren(
        el("p", { className: "rf-hint" }, `Before: ${r.input}`),
        el("p", {}, r.output),
        el("p", { className: "rf-hint" }, `${r.ms} ms${r.note ? `. ${r.note}` : ""}`),
      );
    } catch (e) {
      result.replaceChildren(el("p", { className: "rf-error" }, String(e)));
    }
    test.disabled = false;
    await refresh();
  }

  host.append(
    el(
      "div",
      { className: "rf" },
      el("h2", {}, "Refinement"),
      el(
        "p",
        { className: "rf-hint" },
        "Cleans up the dictated text with a small local language model before it is pasted. Off by default. The model uses graphics memory only while you dictate. If it is slow or fails, the text is pasted as spoken.",
      ),
      el("label", { className: "rf-switch" }, enabled, el("span", {}, "Refine dictated text")),
      status,
      presetGroup,
      field("Custom prompt", "Optional. When filled, it replaces the preset. Leave empty to use the preset.", custom),
      field("Deadline (ms)", "How long to wait for the model. After that the text is pasted as spoken.", deadline),
      el("div", { className: "rf-actions" }, test),
      result,
    ),
  );

  await refresh();
  // Status changes only when something happens: no timer. The listener lives as long as the window.
  void onAppEvent((e) => {
    if (e.type === "settings_changed" || e.type === "state_changed" || (e.type === "error" && e.stage === "refinement")) {
      void refresh();
    }
  });
}

export const refinement: FrontendModule = {
  name: "refinement",
  order: 110,
  title: "Refinement",
  description: "Tidies the text with a local language model before it is pasted. Results that translate or rewrite are discarded.",
  mountSettings,
};
