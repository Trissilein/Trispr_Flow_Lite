// Mirrors of the Rust types in src-tauri/src/core/{settings,events}.rs.
// Keep field names in sync with the serde names there.

export type MicMode = "always_open" | "push_to_talk";

export type PipelineState = "idle" | "recording" | "transcribing" | "refining" | "pasting";

export interface Settings {
  schema: number;
  hotkey_ptt: string;
  hotkey_toggle: string;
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

export interface MicInfo {
  /** Name of the open (or last opened) device. */
  device: string | null;
  rate: number;
  /** Stream open now: always in mode A, only while recording in mode B. */
  open: boolean;
  /** Open for over half a second and every sample was 0. */
  silent: boolean;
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
  engine_running: boolean;
  last_error: string | null;
  data_dir: string;
  /** Modules compiled into this build. A module missing here was removed at build time. */
  modules: ModuleInfo[];
  microphone: MicInfo;
  /** True while the settings window records a new hotkey. */
  hotkeys_paused: boolean;
  /** Counters and running averages of this app run. */
  stats: DictationStats;
  /** The last take, `raw`/`cleaned` only as "same or not" and without stage outputs; null before the first. */
  last: Dictation | null;
}

/** Counters since app start; averages over the last `window` dictations. */
export interface DictationStats {
  dictations: number;
  pasted: number;
  dropped: number;
  cancelled: number;
  failed: number;
  /** Engine restarts since app start (self-healing after a failed request). */
  engine_restarts: number;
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
  reason?: string;
  ms: number;
  /** The stage's model file, when it ran. */
  model?: string;
  /** What it ran with, e.g. the refinement preset "Summary (rewrite)". */
  detail?: string;
  /** Only for rejected: the proposal the stage discarded. */
  output?: string;
}

/** Protocol of one take (`dictation_done`), whatever its end. */
export interface Dictation {
  /** `id` of the text_ready / pasted of this take; null when no text was ready. */
  id: number | null;
  /** Unix time in ms when the take started. */
  at_ms: number;
  /** Key held (or toggle on), without pre-roll and grace. */
  take_ms: number;
  language: string | null;
  /** Whisper's text, after the rule-based cleanup, and the final text. */
  raw: string | null;
  cleaned: string | null;
  text: string | null;
  stages: StageTrace[];
  /** The engine request alone, without an engine start. */
  transcribe_ms: number | null;
  /** All text stages that ran, when one that is not silent ran. */
  refine_ms: number | null;
  whisper_model: string | null;
  /** Engine restarts this take needed (failed request, or the engine had ended); 0 normally. */
  engine_restarts: number;
  outcome: "pasted" | "cancelled" | "dropped" | "failed";
  /** dropped: too_short, silence, hallucination, empty; failed: "<stage>: <message>". */
  reason: string | null;
  stats: DictationStats;
}

export interface ProcessStats {
  pid: number;
  name: string;
  ram_mb: number | null;
  vram_mb: number;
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
  processes: ProcessStats[];
  ms: number;
}

/** `engine_info`. */
export interface EngineReport {
  whisper: {
    /** "unknown" when nothing names it. */
    version: string;
    backend: "vulkan" | "cuda" | "cpu" | "unknown";
    engine_dir: string | null;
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
  }[];
}

export type AppEvent =
  | { type: "state_changed"; state: PipelineState }
  | { type: "level"; rms: number }
  | {
      type: "text_ready";
      raw: string;
      text: string;
      /** Counts up from 1 per app run. */
      id: number;
      /** Key held (or toggle on), without pre-roll and grace. */
      duration_ms: number;
      /** Language code from settings ("de", "en"); null when set to auto. */
      language: string | null;
      /** Unix time in ms when the take started. */
      at_ms: number;
    }
  | { type: "partial"; text: string }
  | {
      type: "pasted";
      chars: number;
      /** `id` of the `text_ready` this paste belongs to. */
      id: number;
      /** Window the text went to (HWND as a number), if known. */
      target: number | null;
    }
  | { type: "dropped"; reason: string }
  | { type: "error"; stage: string; message: string }
  | { type: "settings_changed" }
  | { type: "tray_changed" }
  | { type: "engine"; running: boolean }
  | ({ type: "dictation_done" } & Dictation);
