// Left navigation and one visible section at a time: WAI-ARIA vertical tabs (arrows, Home, End; Tab leaves the list).
// Links (a module's own window) sit apart at the bottom: they open something, they never swap the pane.
import { h } from "../ui/dom";

export interface Section {
  id: string;
  title: string;
  el: HTMLElement;
  category?: string; // heading above the first section of a category (not focusable)
}

export interface Link {
  title: string;
  open(): void;
  /** False hides the entry (its module is switched off). */
  shown(): boolean;
}

export interface Shell {
  el: HTMLElement;
  select(id: string): void;
  /** Take a section out of the page (the welcome card after Done); the next one is shown. */
  remove(id: string): void;
  /** Show or hide a section's entry (Setup: only while something is missing); a hidden section that was open gives way. */
  show(id: string, on: boolean): void;
  /** Show or hide the links after a settings change. */
  sync(): void;
}

export function buildShell(sections: Section[], first: string, links: Link[] = []): Shell {
  const list = h("div", { class: "tabs", role: "tablist", "aria-orientation": "vertical", "aria-label": "Sections" });
  const pane = h("main", { class: "pane" });
  const tabs = new Map<string, HTMLButtonElement>();
  let order = sections.map((s) => s.id);
  const panels = new Map(sections.map((s) => [s.id, s]));

  let cur = first;
  const select = (id: string, focus = false): void => {
    cur = id;
    for (const [sid, tab] of tabs) {
      const on = sid === id;
      tab.setAttribute("aria-selected", String(on));
      tab.tabIndex = on ? 0 : -1;
      panels.get(sid)!.el.hidden = !on;
      if (on) tab.scrollIntoView({ block: "nearest", inline: "nearest" }); // the top row of a narrow window scrolls
      if (on && focus) tab.focus();
    }
    pane.scrollTop = 0;
    const open = tabs.get(id)?.dataset.cat; // the group of the open section never stays folded
    if (open) fold(open, true);
  };
  const heads = new Map<string, HTMLButtonElement>();
  const fold = (c: string, on: boolean): void => {
    heads.get(c)?.setAttribute("aria-expanded", String(on));
    for (const t of tabs.values()) if (t.dataset.cat === c) t.toggleAttribute("data-folded", !on);
  };

  let cat: string | undefined;
  for (const s of sections) {
    if (s.category && s.category !== cat) {
      const c = (cat = s.category);
      const head = h("button", { type: "button", class: "cat", "aria-expanded": "true" }, c);
      head.addEventListener("click", () => {
        const on = head.getAttribute("aria-expanded") !== "true";
        if (!on && tabs.get(cur)?.dataset.cat === c) return;
        fold(c, on);
        localStorage.setItem(`tfl.cat.${c}`, on ? "1" : "0");
      });
      heads.set(c, head);
      list.append(head);
    }
    const tab = h("button", { type: "button", role: "tab", id: `tab-${s.id}`, "aria-controls": `panel-${s.id}` }, s.title);
    tab.addEventListener("click", () => select(s.id));
    tabs.set(s.id, tab);
    if (s.category) tab.dataset.cat = s.category;
    s.el.id = `panel-${s.id}`;
    s.el.setAttribute("role", "tabpanel");
    s.el.setAttribute("aria-labelledby", tab.id);
    list.append(tab);
    pane.append(s.el);
  }
  // Outside the tab list for screen readers too: a link-like button that opens a window.
  const extras = links.map((l) => {
    const b = h("button", { type: "button", class: "ext", "aria-label": `${l.title}, opens a window` }, h("span", {}, l.title), h("span", { "aria-hidden": "true" }, "↗"));
    b.addEventListener("click", () => l.open());
    return b;
  });
  const sync = (): void => links.forEach((l, i) => (extras[i].hidden = !l.shown()));

  list.addEventListener("keydown", (e) => {
    const vis = order.filter((id) => !tabs.get(id)?.hidden && !tabs.get(id)?.hasAttribute("data-folded"));
    const at = vis.findIndex((id) => tabs.get(id) === document.activeElement);
    if (at < 0) return;
    const next = { ArrowDown: at + 1, ArrowRight: at + 1, ArrowUp: at - 1, ArrowLeft: at - 1, Home: 0, End: vis.length - 1 }[e.key];
    if (next === undefined) return;
    e.preventDefault();
    select(vis[(next + vis.length) % vis.length], true);
  });

  for (const c of heads.keys()) if (localStorage.getItem(`tfl.cat.${c}`) === "0") fold(c, false);
  select(first);
  sync();
  return {
    el: h("div", { class: "shell" }, h("nav", { class: "side" }, list, ...extras), pane),
    select,
    sync,
    remove(id) {
      const at = order.indexOf(id);
      order = order.filter((o) => o !== id);
      tabs.get(id)?.remove();
      tabs.delete(id);
      panels.get(id)?.el.remove();
      panels.delete(id);
      select(order[Math.min(at, order.length - 1)]);
    },
    show(id, on) {
      const tab = tabs.get(id);
      if (!tab) return;
      tab.hidden = !on;
      tab.toggleAttribute("data-badge", on); // a dot while it is shown: only Setup comes and goes
      if (!on && tab.getAttribute("aria-selected") === "true") select(order.find((o) => !tabs.get(o)?.hidden) ?? order[0]);
    },
  };
}
