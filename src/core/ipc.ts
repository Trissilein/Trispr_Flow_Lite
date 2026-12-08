// The only place the frontend talks to Rust. Command names match
// `#[tauri::command]` functions in src-tauri/src/app.rs.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import type { AppEvent, EngineReport, InputDevice, Settings, Status, SystemStats } from "./types";

/** Event channel name, same as `events::FRONTEND_EVENT` in Rust. */
export const APP_EVENT = "tfl:event";

export const getSettings = () => invoke<Settings>("get_settings");

/** JSON merge patch: only the given fields change. Returns the saved settings.
 * Rejects with a `FieldError` (`{ field, message }`), e.g. for a hotkey that
 * another program holds; the old hotkeys then stay active. */
export const updateSettings = (patch: Record<string, unknown>) =>
  invoke<Settings>("update_settings", { patch });

export const getStatus = () => invoke<Status>("get_status");

/** The input devices, with the Windows default device marked. */
export const listInputDevicesDetailed = () =>
  invoke<InputDevice[]>("list_input_devices_detailed");

/** True when the combination is free (or already ours). Takes nothing over. */
export const probeHotkey = (combo: string) => invoke<boolean>("probe_hotkey", { combo });

let hotkeyCalls: Promise<unknown> = Promise.resolve();
/** Unregister the hotkeys (true) while a new combination is recorded, or register them again (false). Closing the
 * settings window resumes them automatically. One call after the other: the host may run
 * commands in any order, and a resume that overtakes its pause leaves the hotkeys off. */
export const holdHotkeys = (on: boolean): Promise<void> => {
  const p = hotkeyCalls.then(() => invoke<void>(on ? "pause_hotkeys" : "resume_hotkeys"));
  hotkeyCalls = p.catch(() => undefined);
  return p;
};

/** Microphone test: `level` events without a take while it runs. Stops by
 * itself when the settings window closes. In mic mode B it opens the stream. */
export const micTestStart = () => invoke<void>("mic_test_start");
export const micTestStop = () => invoke<void>("mic_test_stop");

/** Open (or focus) the window of an enabled module (`Module::window` in Rust). */
export const openModuleWindow = (module: string) => invoke<void>("open_module_window", { module });

/** VRAM and RAM, read once per call (about 15 ms, the first call about 0.5 s).
 * Nothing polls by itself: call it only while a window shows the figures. */
export const systemStats = () => invoke<SystemStats>("system_stats");

/** Stops the speech engine and the refinement runtime so their video memory is free; they start again with the next
 * dictation. Answers like `systemStats` (read after the stop). */
export const freeMemory = () => invoke<SystemStats>("free_memory");

/** Speech engine and module technology (versions, backend, models, running). */
export const engineInfo = () => invoke<EngineReport>("engine_info");

/** Export all settings as a new file in `dir` (the folder dialog gives it); the path of the file. */
export const exportSettings = (dir: string) => invoke<string>("export_settings", { dir });

/** Import a settings export: `commit` false only reads it and says what it holds (`summary`); true applies it. */
export const importSettings = (path: string, commit: boolean) => invoke<{ summary: string; skipped: number; committed: boolean }>("import_settings", { path, commit });

/** Show an existing folder in Explorer. Rejects anything that is not a folder. */
export const openPath = (path: string) => invoke<void>("open_path", { path });

/** Windows folder dialog (settings window only). Null when cancelled. */
export const pickFolder = async (title?: string, defaultPath?: string) =>
  (await open({ directory: true, multiple: false, title, defaultPath: defaultPath || undefined })) as string | null;

/** Windows file dialog (settings window only), e.g. filters
 * `[{ name: "Models", extensions: ["bin", "gguf"] }]`. Null when cancelled. */
export const pickFile = async (filters: { name: string; extensions: string[] }[] = [], title?: string, defaultPath?: string) =>
  (await open({ directory: false, multiple: false, filters, title, defaultPath: defaultPath || undefined })) as string | null;

/** Generic entry point into a module (`Module::command` in Rust). */
export const moduleCall = <T = unknown>(module: string, method: string, args: unknown = null) =>
  invoke<T>("module_call", { module, method, args });

export const onAppEvent = (handler: (event: AppEvent) => void): Promise<UnlistenFn> =>
  listen<AppEvent>(APP_EVENT, (e) => handler(e.payload));
