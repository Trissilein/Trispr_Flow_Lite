// Key figures of the header strip: which ones exist, how they read, which are shown, and the rule for
// when memory is read. Pure; no runtime imports (Node runs the tests on this file as it is).
import type { DictationStats, SystemStats } from "../core/types";

/** "410 ms", "1.2 s", "14 s"; a dash when there is no value yet. */
export function fmtMs(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return "\u2013";
  if (ms < 1000) return `${Math.round(ms)} ms`;
  return ms < 10_000 ? `${(ms / 1000).toFixed(1)} s` : `${Math.round(ms / 1000)} s`;
}

/** Megabytes as "5.1 GB", or "640 MB" below one GB. */
export function fmtMb(mb: number | null | undefined): string {
  if (mb === null || mb === undefined || !Number.isFinite(mb)) return "\u2013";
  return mb < 1024 ? `${Math.round(mb)} MB` : `${(mb / 1024).toFixed(1)} GB`;
}

/** A path cut in the middle so that drive and the last folders stay: `D:\...\rt195\vulkan`. */
export function shortPath(path: string, max = 52): string {
  if (path.length <= max) return path;
  const parts = path.split(/[\\/]/);
  const sep = path.includes("\\") ? "\\" : "/";
  let tail = parts[parts.length - 1];
  for (let i = parts.length - 2; i > 0; i--) {
    const next = `${parts[i]}${sep}${tail}`;
    if (parts[0].length + 4 + next.length > max) break;
    tail = next;
  }
  return `${parts[0]}${sep}\u2026${sep}${tail}`;
}

export type ChipId = "state" | "level" | "transcribe" | "refine" | "vram" | "ram" | "flow";

/** What the menu offers, in order. `on`: shown until the user says otherwise. Memory is off: it costs a read. */
export const CHIPS: { id: ChipId; label: string; on: boolean }[] = [
  { id: "state", label: "State", on: true },
  { id: "level", label: "Input level", on: true },
  { id: "transcribe", label: "Transcription time", on: true },
  { id: "refine", label: "Refinement time", on: true },
  { id: "vram", label: "Video memory", on: false },
  { id: "ram", label: "App memory", on: false },
  { id: "flow", label: "Flow line", on: true },
];

export type Prefs = Record<ChipId, boolean>;

/** Stored text -> choices; anything unreadable falls back to the defaults. */
export function parsePrefs(raw: string | null): Prefs {
  let saved: unknown = null;
  try {
    saved = raw ? JSON.parse(raw) : null;
  } catch {
    // damaged value: defaults
  }
  const o = saved && typeof saved === "object" ? (saved as Record<string, unknown>) : {};
  return Object.fromEntries(CHIPS.map((c) => [c.id, typeof o[c.id] === "boolean" ? o[c.id] : c.on])) as Prefs;
}

export interface Figure {
  value: string;
  /** Longer explanation for the tooltip. */
  title: string;
  /** An old reading, shown dimmed: the window is not in front, so nothing is read now. */
  dim?: boolean;
}

/** Figures in the order they are kept when the row is too narrow; the last one leaves first. */
export const KEEP_ORDER: ChipId[] = ["transcribe", "refine", "vram", "ram"];

/** The figures that fit: drops the one with the lowest priority until `fits(shown)` says yes. */
export function dropToFit(shown: ChipId[], fits: (shown: ChipId[]) => boolean): ChipId[] {
  const left = [...shown];
  while (left.length && !fits(left)) {
    const rank = (id: ChipId): number => KEEP_ORDER.indexOf(id);
    left.splice(left.indexOf(left.reduce((a, b) => (rank(b) > rank(a) ? b : a))), 1);
  }
  return left;
}

/** A stored memory reading `{ sys, at }`, or null when it is missing, damaged or older than `maxAgeMs`. */
export function parseReading(raw: string | null, now: number, maxAgeMs = 30 * 60_000): { sys: SystemStats; at: number } | null {
  try {
    const o = raw ? JSON.parse(raw) : null;
    if (o && typeof o.at === "number" && now - o.at >= 0 && now - o.at <= maxAgeMs && o.sys && typeof o.sys === "object") return { sys: o.sys as SystemStats, at: o.at };
  } catch {
    // damaged value: no reading
  }
  return null;
}

/** The text of one figure. `sys` is null until a memory read has come back; `fresh` is false while the window is not in front. */
export function figure(id: "transcribe" | "refine" | "vram" | "ram", stats: DictationStats | null, sys: SystemStats | null, fresh = true): Figure {
  const avg = (ms: number | null | undefined, what: string): Figure => ({
    value: fmtMs(ms),
    title: stats && ms != null ? `Average ${what} time of the last ${Math.min(stats.window, Math.max(stats.dictations, 1))} dictations` : `No ${what} time yet`,
  });
  switch (id) {
    case "transcribe":
      return avg(stats?.avg_transcribe_ms, "transcription");
    case "refine":
      return avg(stats?.avg_refine_ms, "refinement");
    case "vram": {
      const used = sys?.vram_used_mb;
      const total = sys?.vram_total_mb;
      if (!sys || used == null || total == null) return { value: "\u2013", title: "Video memory in use. Read while this window is in front." };
      const gb = (mb: number): string => (mb / 1024).toFixed(1);
      return {
        value: `${gb(used)}/${gb(total)} GB`,
        title: `${sys.gpu ?? "GPU"}: ${fmtMb(used)} in use by all programs, ${fmtMb(sys.vram_app_mb)} of it by this app`,
        dim: !fresh,
      };
    }
    case "ram": {
      const mb = sys?.ram_app_mb;
      if (mb == null) return { value: "\u2013", title: "Memory held by this app. Read while this window is in front." };
      return { value: fmtMb(mb), title: "Memory held by this app, its speech engine and its windows", dim: !fresh };
    }
  }
}

/** Memory is read only while someone can see it: window visible, in front, and at least one memory figure on. */
export const wantsMemory = (p: Prefs, visible: boolean, focused: boolean): boolean => visible && focused && (p.vram || p.ram);

export interface PollDeps {
  /** One read. Never awaited by the caller: the first one takes about half a second. */
  read(): Promise<unknown>;
  /** Asked before every read and every time the timer might start. */
  active(): boolean;
  every: number;
  setTimer?(fn: () => void, ms: number): unknown;
  clearTimer?(t: unknown): void;
}

/**
 * The reading rule. A timer exists only while `active()`; `sync()` starts or stops it when visibility,
 * focus or the choices change, and reads once on start. `kick()` reads now (after a dictation). A read
 * in flight is never doubled. No timer while the window is hidden or not in front.
 */
export function createPoller(d: PollDeps): { sync(): void; kick(): void; running(): boolean } {
  const set = d.setTimer ?? ((fn, ms) => setInterval(fn, ms));
  const clear = d.clearTimer ?? ((t) => clearInterval(t as ReturnType<typeof setInterval>));
  let timer: unknown;
  let busy = false;
  const kick = (): void => {
    if (busy || !d.active()) return;
    busy = true;
    d.read().then(
      () => (busy = false),
      () => (busy = false),
    );
  };
  return {
    kick,
    running: () => timer !== undefined,
    sync() {
      if (d.active() && timer === undefined) {
        timer = set(kick, d.every);
        kick();
      } else if (!d.active() && timer !== undefined) {
        clear(timer);
        timer = undefined;
      }
    },
  };
}
