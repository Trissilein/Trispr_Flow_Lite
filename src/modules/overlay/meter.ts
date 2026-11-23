// Level to meter size. Pure: no DOM, no clock, so meter.test.mjs runs it with `node --test`.
// Fixed values, no settings. Dot and bar take the old app's way (audio.rs `emit_level`):
// amplitude 2.5 x rms, then ^0.62, smoothed with rise 60 ms and fall 140 ms (the old code
// multiplies them by 1.15 and 1.05). Speech sits at rms 0.03 to 0.1, which is 0.2 to 0.45 of the
// range: it moves the meter clearly and only a loud shout (rms 0.4) reaches the end.

const GAIN = 2.5;
const CURVE = 0.62;
const RISE_MS = 60 * 1.15;
const FALL_MS = 140 * 1.05;

/** rms 0..1 to 0..1 for dot and bar. */
export function levelUnit(rms: number): number {
  return Math.min(1, GAIN * (rms > 0 ? rms : 0)) ** CURVE;
}

/** The card's small bar keeps its dB scale: as in 0.2.0: -54 dB is empty, 0 dB full. */
export function cardUnit(rms: number): number {
  const db = rms > 0 ? 20 * Math.log10(rms) : -Infinity;
  return Math.min(1, Math.max(0, (db + 54) / 54));
}

/** One step of exponential smoothing over `dtMs`: fast up, slower down. */
export function smooth(prev: number, next: number, dtMs: number): number {
  const tau = next > prev ? RISE_MS : FALL_MS;
  return prev + (next - prev) * (1 - Math.exp(-Math.max(0, dtMs) / tau));
}

/** The old app's cap: a bar at most half the monitor's width, a dot half its smaller side. */
export function capFor(style: string, width: number, height: number): number {
  return (style === "bar" ? width : Math.min(width, height)) / 2;
}

/** Width of the bar or diameter of the dot in px, always inside min..max and below the cap.
 *  Transcribing is a calm ring at twice the minimum (the old app reset to the minimum and added a ring). */
export function meterSize(kind: string, unit: number, min: number, max: number, cap = Infinity): number {
  const top = Math.max(min, Math.min(max, cap));
  if (kind === "transcribing") return Math.min(top, min * 2);
  return min + (top - min) * (kind === "recording" ? Math.min(1, Math.max(0, unit)) : 0);
}
