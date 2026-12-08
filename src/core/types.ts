// Mirrors of the Rust types in src-tauri/src/core/{settings,events}.rs.
// Keep field names in sync with the serde names there.

export type MicMode = "always_open" | "push_to_talk";

export type PipelineState = "idle" | "recording" | "transcribing" | "refining" | "pasting";

export interface Settings {
  hotkey_ptt: string;
  hotkey_toggle: string;
  /** Pastes the last dictation where the focus is now. */
  hotkey_paste_last: string;
  /** A held-back dictation waits for the next text field and pastes there. */
  paste_on_focus: boolean;
  /** Seconds it waits: 5, 10, 20 or 30. */
  paste_wait_s: number;
  mic_mode: MicMode;
  preroll_ms: number;
  grace_ms: number;
  input_device: string | null;
  language: string;
  engine_dir: string | null;
  model_path: string | null;
  engine_idle_timeout_s: number;
  /** Longest take in seconds; reaching it ends the take like a key release. */
  max_take_s: number;
  accent_color: string;
  /** "system" (default) follows Windows. */
  theme: "system" | "light" | "dark";
  /** Microphone boost in whole dB, -12 to +24, default 0; applies from the next buffer. */
  mic_gain_db: number;
  /** Start with Windows (per-user Run entry in the registry). */
  autostart: boolean;
  /** The first-run card was finished; until then the window opens at app start. */
  first_run_done: boolean;
  /** Per-module settings, keyed by module name. Every entry has `enabled`. */
  modules: Record<string, { enabled: boolean; [key: string]: unknown }>;
}

export interface ModuleInfo {
  name: string;
  enabled: boolean;
}

export interface InputDevice {
  name: string;
  is_default: boolean;
}

/** Error of `update_settings`: the field (if one is to blame) and one sentence. */
export interface FieldError {
  field: string | null;
  message: string;
}

export interface Status {
  version: string;
  state: PipelineState;
  last_error: string | null;
  data_dir: string;
  /** The backup folder (`<data folder>.backup`) and how many backups it holds. */
  backups: { dir: string; count: number };
  /** Modules compiled into this build. A module missing here was removed at build time. */
  modules: ModuleInfo[];
  /** `silent`: open for over half a second and every sample was 0. */
  microphone: { silent: boolean };
  /** True while the settings window records a new hotkey. */
  hotkeys_paused: boolean;
  /** Counters and running averages of this app run. */
  stats: DictationStats;
  /** The last take, `raw`/`cleaned` only as "same or not" and without stage outputs; null before the first. */
  last: Dictation | null;
  /** Whisper engine readiness; null when no engine exists in this build. */
  engine: { status: "ready" | "missing" | "failed"; message: string | null } | null;
}

/** Counters since app start; averages over the last `window` dictations. */
export interface DictationStats {
  dictations: number;
  avg_transcribe_ms: number | null;
  avg_refine_ms: number | null;
  window: number;
}

export type StageOutcome = "changed" | "unchanged" | "rejected" | "failed" | "timeout" | "skipped";

/** What one text stage (vocabulary, refinement) did in one dictation. */
export interface StageTrace {
  module: string;
  outcome: StageOutcome;
  /** Why, for rejected, failed and skipped. */
  reason?: string | null;
  ms: number;
  /** The stage's model file, when it ran. */
  model?: string | null;
  /** What it ran with, e.g. the refinement preset "Summary (rewrite)". */
  detail?: string | null;
  /** Only for rejected: the proposal the stage discarded. */
  output?: string | null;
}

/** Protocol of one take (`dictation_done`), whatever its end. */
export interface Dictation {
  /** Key held (or toggle on), without pre-roll and grace. */
  take_ms: number;
  /** Whisper's text, and the text after the rule-based cleanup. */
  raw: string | null;
  cleaned: string | null;
  stages: StageTrace[];
  /** The engine request alone, without an engine start. */
  transcribe_ms: number | null;
  /** Engine restarts this take needed (failed request, or the engine had ended); 0 normally. */
  engine_restarts: number;
  outcome: "pasted" | "held" | "cancelled" | "dropped" | "failed";
  /** dropped: too_short, silence, hallucination, empty; failed: "<stage>: <message>". */
  reason: string | null;
  stats: DictationStats;
}

/** `system_stats`: null where Windows did not say. */
export interface SystemStats {
  /** GPU with the most dedicated memory. */
  gpu: string | null;
  vram_total_mb: number | null;
  /** Used on that GPU by all programs. */
  vram_used_mb: number | null;
  /** Used on that GPU by this app and its child processes (engine, refinement, WebView2). */
  vram_app_mb: number;
  /** Private working set of this app and its child processes. */
  ram_app_mb: number | null;
}

/** A file or folder the app runs from. `provided`: a module answered; the window tells "models folder" from "found". */
export interface PathInUse {
  label: string;
  /** Null: nothing found or installed. */
  path: string | null;
  /** Where a junction or symlink on the way leads, only when it differs from `path`. */
  real: string | null;
  source: "own" | "dev" | "provided" | "bundled";
  present: boolean;
}

/** `engine_info`. */
export interface EngineReport {
  whisper: {
    /** The engine folder and the speech model. */
    in_use: PathInUse[];
    /** "unknown" when nothing names it. */
    version: string;
    backend: "vulkan" | "cuda" | "cpu" | "unknown";
    model: string | null;
    running: boolean;
    port: number | null;
  };
  /** Technical facts of enabled modules (`Module::info`), e.g. refinement: Runtime, Model. */
  modules: {
    module: string;
    /** Run state of what the module runs (refinement: its server); absent when it runs nothing. */
    state?: "running" | "starting" | "stopped";
    items: { label: string; value: string }[];
    /** What the module runs from (`Module::paths`); absent when it has none. */
    paths?: PathInUse[];
  }[];
}

export type AppEvent =
  | { type: "state_changed"; state: PipelineState }
  | { type: "level"; rms: number }
  | { type: "pasted" }
  | { type: "error"; stage: string; message: string }
  | { type: "settings_changed" }
  | { type: "engine"; running: boolean }
  | { type: "engine_status"; status: "ready" | "missing" | "failed"; message: string | null }
  | ({ type: "dictation_done" } & Dictation);
