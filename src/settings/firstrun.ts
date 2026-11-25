// First-run card: two choices (hotkey, refinement) and a microphone check, then "Done" (sticky, always in view).
// It sits above the groups until Done is pressed; the marker is stored with the settings.
import { h } from "../ui/dom";
import { row, toggle, uid } from "./controls";
import { hotkeyRow } from "./hotkey";
import { deviceRow, levelMeter } from "./mic";
import { bind, errorSlot, firstRunDone, markFirstRunDone, settings } from "./store";

export function firstRunCard(hasRefinement: boolean, onDone: () => void): HTMLElement | null {
  if (firstRunDone(settings())) return null;
  const headId = uid("firstrun");
  const err = h("p", { class: "err", role: "alert", hidden: true });
  errorSlot("first_run", (m) => ((err.textContent = m ?? ""), (err.hidden = !m)));

  const check = row("Microphone check", "", levelMeter("meter wide"));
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
        "The download starts only when you click Download under Engine, Updates. The model uses graphics memory while it works. If it translates or rewrites too much, the plain text is pasted instead.",
      ).el
    : null;

  const done = h("button", { type: "button", class: "btn" }, "Done");
  const el = h(
    "section",
    { class: "card", "aria-labelledby": headId },
    h("div", { class: "pad" }, h("h3", { id: headId }, "Welcome to Trispr Flow Lite"), h("p", { class: "hint" }, "Two choices and a microphone check. All of it can change later.")),
    hotkeyRow("hotkey_ptt", "Dictation hotkey", "Hold to talk, release to paste. Click to change.").el,
    refine,
    check.el,
    deviceRow().el,
    h("div", { class: "fr-foot" }, err, done),
  );
  done.addEventListener("click", () =>
    void markFirstRunDone().then(() => {
      if (!firstRunDone(settings())) return;
      el.remove();
      onDone();
    }),
  );
  return el;
}
