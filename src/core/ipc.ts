// The only place the frontend talks to Rust. Command names match
// `#[tauri::command]` functions in src-tauri/src/app.rs.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { AppEvent, InputDevice, Settings, Status } from "./types";

/** Event channel name, same as `events::FRONTEND_EVENT` in Rust. */
export const APP_EVENT = "tfl:event";

export const getSettings = () => invoke<Settings>("get_settings");

/** JSON merge patch: only the given fields change. Returns the saved settings.
 * Rejects with a `FieldError` (`{ field, message }`), e.g. for a hotkey that
 * another program holds; the old hotkeys then stay active. */
export const updateSettings = (patch: Record<string, unknown>) =>
  invoke<Settings>("update_settings", { patch });

export const getStatus = () => invoke<Status>("get_status");

export const listInputDevices = () => invoke<string[]>("list_input_devices");

/** Same list, with the Windows default device marked. */
export const listInputDevicesDetailed = () =>
  invoke<InputDevice[]>("list_input_devices_detailed");

/** True when the combination is free (or already ours). Takes nothing over. */
export const probeHotkey = (combo: string) => invoke<boolean>("probe_hotkey", { combo });

/** Unregister the hotkeys while a new combination is recorded. Closing the
 * settings window resumes them automatically. */
export const pauseHotkeys = () => invoke<void>("pause_hotkeys");
export const resumeHotkeys = () => invoke<void>("resume_hotkeys");

/** Microphone test: `level` events without a take while it runs. Stops by
 * itself when the settings window closes. In mic mode B it opens the stream. */
export const micTestStart = () => invoke<void>("mic_test_start");
export const micTestStop = () => invoke<void>("mic_test_stop");

export const openSettings = () => invoke<void>("open_settings");

/** Generic entry point into a module (`Module::command` in Rust). */
export const moduleCall = <T = unknown>(module: string, method: string, args: unknown = null) =>
  invoke<T>("module_call", { module, method, args });

export const onAppEvent = (handler: (event: AppEvent) => void): Promise<UnlistenFn> =>
  listen<AppEvent>(APP_EVENT, (e) => handler(e.payload));
