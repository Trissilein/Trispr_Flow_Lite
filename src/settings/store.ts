// Settings state of the window: the last stored settings, the controls that
// show them, and the one save path (merge patch, errors shown at the field).
import { getSettings, updateSettings } from "../core/ipc";
import type { FieldError, Settings } from "../core/types";
import { errText } from "../ui/dom";
import { applyLook } from "../ui/theme";

type Sync = (s: Settings) => void;

let current: Settings;
const syncs: Sync[] = [];
/** Error places per field. A field can sit on the page twice (first-run card and its group): both show the error. */
const errSlots = new Map<string, ((msg: string | null) => void)[]>();

export const settings = (): Settings => current;

/** Register a control: `sync` is called whenever stored settings change. */
export function bind(sync: Sync): void {
  syncs.push(sync);
  if (current) sync(current);
}

export function errorSlot(key: string, show: (msg: string | null) => void): void {
  errSlots.set(key, [...(errSlots.get(key) ?? []), show]);
}

export function setError(key: string, msg: string | null): void {
  errSlots.get(key)?.forEach((show) => show(msg));
}

/** First-run marker (`first_run_done`). */
export const firstRunDone = (s: Settings): boolean => s.first_run_done === true;
export const markFirstRunDone = (): Promise<void> => save({ first_run_done: true }, "first_run");

/** Show stored settings in every control. Controls skip the field the user is typing in. */
export function apply(s: Settings): void {
  current = s;
  applyLook(s);
  syncs.forEach((f) => f(s));
}

export async function reload(): Promise<void> {
  apply(await getSettings());
}

/** Row that shows an error for `field` ("modules.vad.enabled" belongs to the switch of that module). */
function slotFor(field: string | null | undefined, fallback: string): string {
  if (field && errSlots.has(field)) return field;
  const mod = /^modules\.([^.]+)/.exec(field ?? "");
  return mod ? `module:${mod[1]}` : fallback;
}

/** Save a merge patch right away. On failure nothing changed: show the error at its field (else at `key`) and restore the controls. */
export async function save(patch: Record<string, unknown>, key: string): Promise<void> {
  try {
    apply(await updateSettings(patch));
    setError(key, null);
  } catch (e) {
    const err = (typeof e === "object" && e ? e : {}) as Partial<FieldError>;
    setError(slotFor(err.field, key), errText(e));
    apply(current);
  }
}

