// Level to meter size. Pure: no DOM, no clock, so meter.test.mjs runs it with `node --test`.
// Fixed values on purpose (no settings): attack at once, release 0.7 per level event
// (about 20 a second, so roughly 150 ms), speech lands in the upper half of the range.

const FLOOR_DB = -54;
const CEIL_DB = -12;
const RELEASE = 0.7;
/** The "working" ring of dot and bar sits at this share of the range, calm and still. */
const WORKING = 0.35;

/** rms 0..1 to 0..1: -54 dB is empty, -12 dB (loud speech) is full. */
export function levelUnit(rms: number): number {
  const db = rms > 0 ? 20 * Math.log10(rms) : -Infinity;
  return Math.min(1, Math.max(0, (db - FLOOR_DB) / (CEIL_DB - FLOOR_DB)));
}

/** Rises with the level at once, falls slowly. */
export function smooth(prev: number, next: number): number {
  return Math.max(next, prev * RELEASE);
}

/** Width of the bar or diameter of the dot in px, always inside min..max. */
export function meterSize(kind: string, unit: number, min: number, max: number): number {
  const u = kind === "recording" ? unit : kind === "transcribing" ? WORKING : 0;
  return min + (max - min) * Math.min(1, Math.max(0, u));
}
