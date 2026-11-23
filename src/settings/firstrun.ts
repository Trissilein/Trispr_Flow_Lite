// First-run card: two choices (hotkey, refinement) and a microphone check, then "Done".
// It sits above the groups until Done is pressed; the marker is stored with the settings.
import { row, toggle, uid } from "./controls";
import { h } from "./dom";
import { hotkeyRow } from "./hotkey";
import { deviceRow, levelMeter } from "./mic";
import { bind, errorSlot, firstRunDone, markFirstRunDone, settings } from "./store";

export function firstRunCard(hasRefinement: boolean, onDone: () => void): HTMLElement | null {
  if (firstRunDone(settings())) return null;
  const headId = uid("firstrun");
  const err = h("p", { class: "err", role: "alert", hidden: true });
  errorSlot("first_run", (m) => ((err.textContent = m ?? ""), (err.hidden = !m)));

  const check = row("Microphone check", "", levelMeter("wide"));
  const hint = check.el.querySelector(".hint");
  bind((s) => hint && (hint.textContent = `Say a few words: the bar moves while you speak. To try dictation, hold ${s.hotkey_ptt}.`));

  const refine = hasRefinement
    ? row(
        "Refinement",
        "Tidies punctuation and wording with a local language model. It needs a download of about 2.7 GB, which starts only when you click Download in Updates, and it uses graphics memory while it works. If the model translates or rewrites too much, the plain text is pasted instead.",
        toggle(
          (s) => s.modules.refinement?.enabled === true,
          (on) => ({ modules: { refinement: { enabled: on } } }),
          "module:refinement",
        ),
        "module:refinement",
      ).el
    : null;

  const done = h("button", { type: "button", class: "btn" }, "Done");
  const el = h(
    "section",
    { class: "card firstrun", "aria-labelledby": headId },
    h(
      "div",
      { class: "fr-head" },
      h("h2", { id: headId }, "Welcome to Trispr Flow Lite"),
      h("p", { class: "hint" }, "Two choices and a microphone check. You can change all of this later in the settings."),
    ),
    hotkeyRow("hotkey_ptt", "Dictation hotkey", "Hold it to talk, release to paste. Click it to change it.").el,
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
