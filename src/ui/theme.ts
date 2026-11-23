// Theme and accent for every window: `data-theme` on :root ("system" follows Windows live), the accent,
// `--accent-ink` (the accent moved toward the text colour until it reads at 4.5:1 on bg and surface) and
// `--on-accent`. The colour maths is pure and tested in theme.test.mjs; only `applyLook` touches the DOM.

export type Theme = "system" | "light" | "dark";

const HEX = /^#[0-9a-f]{6}$/i;
const channels = (hex: string): number[] => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
const toHex = (c: number[]): string => `#${c.map((x) => Math.round(x).toString(16).padStart(2, "0")).join("")}`;

/** WCAG relative luminance of `#rrggbb`. */
export function luminance(hex: string): number {
  const [r, g, b] = channels(hex).map((c) => (c / 255 <= 0.04045 ? c / 255 / 12.92 : ((c / 255 + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** WCAG contrast ratio, 1 to 21. */
export function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

/** The accent as text: unchanged when it reaches `min` on every background, else mixed toward black (light themes) or white. */
export function accentInk(accent: string, backgrounds: string[], min = 4.5): string {
  const to = luminance(backgrounds[0]) > 0.5 ? 0 : 255;
  const from = channels(accent);
  for (let t = 0; t <= 1.001; t += 0.05) {
    const c = toHex(from.map((x) => x + (to - x) * t));
    if (backgrounds.every((bg) => contrast(c, bg) >= min)) return c;
  }
  return toHex([to, to, to]);
}

/** Text on an accent fill: dark on light accents, white on dark ones (equal contrast at luminance 0.18). */
export const onAccent = (accent: string): string => (luminance(accent) > 0.18 ? "#0b0d12" : "#ffffff");

let media: MediaQueryList | undefined;

/** Apply `theme` and `accent_color` of the settings to this window. */
export function applyLook(s: { theme?: Theme; accent_color: string }): void {
  const root = document.documentElement;
  const theme = s.theme ?? "system";
  media ??= window.matchMedia("(prefers-color-scheme: light)");
  media.onchange = theme === "system" ? () => applyLook(s) : null;
  root.dataset.theme = theme === "system" ? (media.matches ? "light" : "dark") : theme;
  if (!HEX.test(s.accent_color)) return;
  root.style.setProperty("--accent", s.accent_color);
  const css = getComputedStyle(root);
  const bgs = ["--bg", "--surface"].map((v) => css.getPropertyValue(v).trim()).filter((v) => HEX.test(v));
  root.style.setProperty("--accent-ink", bgs.length ? accentInk(s.accent_color, bgs) : s.accent_color);
  root.style.setProperty("--on-accent", onAccent(s.accent_color));
}
