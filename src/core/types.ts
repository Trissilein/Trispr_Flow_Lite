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
  | { type: "engine"; running: boolean };
