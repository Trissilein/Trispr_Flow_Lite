// First-run card: two choices (hotkey, refinement) and a microphone check, then "Done" (sticky, always in view).
// It sits above the groups until Done is pressed; the marker is stored with the settings.
import { onAppEvent } from "../core/ipc";
import { h } from "../ui/dom";
import { row, toggle, uid } from "./controls";
import { hotkeyRow } from "./hotkey";
import { deviceRow, levelMeter } from "./mic";
import { untouchedAsk } from "./rules";
import { bind, errorSlot, firstRunDone, markFirstRunDone, settings } from "./store";

export function firstRunCard(hasRefinement: boolean, onDone: () => void): HTMLElement | null {
  if (firstRunDone(settings())) return null;
  const headId = uid("firstrun");
  const err = h("p", { class: "err", role: "alert", hidden: true });
  errorSlot("first_run", (m) => ((err.textContent = m ?? ""), (err.hidden = !m)));

  let touch = (_: number): void => undefined;
  const check = row("Microphone check", "", levelMeter("meter wide", () => touch(hasRefinement ? 2 : 1)));
  const hint = check.el.querySelector(".hint");
  bind((s) => hint && (hint.textContent = `Speak: the bar moves. To dictate, hold ${s.hotkey_ptt}.`));

  const refine = hasRefinement
    ? row(
        "Refinement",
        "Tidies punctuation and wording with a local model (2.7 GB).",
        toggle(
          (s) => s.modules.refinement?.enabled === true,
          (on) => ({ modules: { refinement: { enabled: on } } }),
          "module:refinement",
        ),
        "module:refinement",
        "Download the model under Engine, Updates. If it changes your words too much, the plain text is pasted.",
      ).el
    : null;

  const done = h("button", { type: "button", class: "btn" }, "Done");
  const ask = h("p", { class: "hint fr-ask", hidden: true });
  const hot = hotkeyRow("hotkey_ptt", "Dictation hotkey", "Hold to talk, release to paste. Click to change.");
  const dev = deviceRow();
  const steps = [
    { name: "Dictation hotkey", el: hot.el, on: ["click"] },
    ...(refine ? [{ name: "Refinement", el: refine, on: ["click"] }] : []),
    { name: "Microphone check", el: check.el, on: [] },
    { name: "Input device", el: dev.el, on: ["focusin", "change"] },
  ].map((s, i) => ({ ...s, i, got: false, badge: h("span", { class: "fr-n", "aria-hidden": "true" }, String(i + 1)) }));
  let asking = false;
  const paint = (): void => {
    const open = steps.filter((s) => !s.got);
    steps.forEach((s) => ((s.badge.textContent = s.got ? "✓" : String(s.i + 1)), (s.el.dataset.step = s.got ? "done" : asking ? "open" : "")));
    ask.hidden = !asking || !open.length;
    ask.textContent = untouchedAsk(open.map((s) => ({ n: s.i + 1, name: s.name })));
    done.textContent = asking && open.length ? "Keep and finish" : "Done";
  };
  touch = (i) => {
    if (steps[i].got) return;
    steps[i].got = true;
    paint();
  };
  steps.forEach((s) => {
    s.el.querySelector(".row-text label")?.prepend(s.badge);
    s.on.forEach((ev) => s.el.addEventListener(ev, () => touch(s.i)));
  });
  void onAppEvent((e) => e.type === "state_changed" && e.state === "recording" && touch(0)).catch(() => undefined);
  const el = h(
    "section",
    { class: "card", "aria-labelledby": headId },
    h("div", { class: "pad" }, h("h3", { id: headId }, "Welcome to Trispr Flow Lite"), h("p", { class: "hint" }, "Two choices and a microphone check. All of it can change later.")),
    hot.el,
    refine,
    check.el,
    dev.el,
    h("div", { class: "fr-foot" }, err, ask, done),
  );
  done.addEventListener("click", () => {
    if (!asking && steps.some((s) => !s.got)) return (asking = true), paint();
    void markFirstRunDone().then(() => {
      if (!firstRunDone(settings())) return;
      el.remove();
      onDone();
    });
  });
  return el;
}
