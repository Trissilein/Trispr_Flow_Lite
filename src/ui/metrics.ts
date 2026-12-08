// Number formats of the header strip and the footer strip. Pure; no runtime imports (Node runs the
// tests on this file as it is). Units follow a no-break space, so "50 ms" never breaks across lines.
import type { DictationStats, SystemStats } from "../core/types";

const DASH = "–";

/** "410 ms", "1.2 s", "14 s"; a dash when there is no value yet. */
export function fmtMs(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return DASH;
  if (ms < 1000) return `${Math.round(ms)} ms`;
  return ms < 10_000 ? `${(ms / 1000).toFixed(1)} s` : `${Math.round(ms / 1000)} s`;
}

/** Megabytes as "5.1 GB", or "640 MB" below one GB. */
export function fmtMb(mb: number | null | undefined): string {
  if (mb === null || mb === undefined || !Number.isFinite(mb)) return DASH;
  return mb < 1024 ? `${Math.round(mb)} MB` : `${(mb / 1024).toFixed(1)} GB`;
}

/** "Avg 342 ms · 904 ms" and its tooltip; null before the first transcription. */
export function averages(s: DictationStats | null): { text: string; title: string } | null {
  if (!s || s.avg_transcribe_ms == null) return null;
  const n = Math.min(s.window, Math.max(s.dictations, 1));
  const refine = s.avg_refine_ms == null ? null : fmtMs(s.avg_refine_ms);
  return {
    text: `Whisper ${fmtMs(s.avg_transcribe_ms)}${refine ? ` · Refine ${refine}` : ""}`,
    title: `Average of the last ${n} dictation${n === 1 ? "" : "s"}: transcription ${fmtMs(s.avg_transcribe_ms)}${refine ? `, refinement ${refine}` : ""}`,
  };
}

/** The footer values (labels sit in the footer): video memory used of total, this app's share of it, the memory of this app; the GPU as tooltip. */
export function memoryText(s: SystemStats): { video: string; share: string; app: string; title: string } {
  const used = s.vram_used_mb == null || s.vram_total_mb == null ? DASH : `${(s.vram_used_mb / 1024).toFixed(1)} / ${fmtMb(s.vram_total_mb)}`;
  return { video: used, share: fmtMb(s.vram_app_mb), app: fmtMb(s.ram_app_mb), title: `${s.gpu ?? "GPU"}: video memory used by all programs, then by this app. App memory: this app, its engines and windows.` };
}
