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
  accent_color: string;
  /** Per-module settings, keyed by module name. Every entry has `enabled`. */
  modules: Record<string, { enabled: boolean; [key: string]: unknown }>;
}

export interface ModuleInfo {
  name: string;
  enabled: boolean;
}

export interface Status {
  version: string;
  state: PipelineState;
  engine_running: boolean;
  last_error: string | null;
  data_dir: string;
  /** Modules compiled into this build. A module missing here was removed at build time. */
  modules: ModuleInfo[];
}

export type AppEvent =
  | { type: "state_changed"; state: PipelineState }
  | { type: "level"; rms: number }
  | { type: "text_ready"; raw: string; text: string }
  | { type: "pasted"; chars: number }
  | { type: "dropped"; reason: string }
  | { type: "error"; stage: string; message: string }
  | { type: "settings_changed" }
  | { type: "engine"; running: boolean };
