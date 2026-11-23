// Left navigation and one visible section at a time: WAI-ARIA vertical tabs (arrows, Home, End; Tab leaves the list).
// Links (a module's own window) sit apart at the bottom: they open something, they never swap the pane.
import { h } from "../ui/dom";

export interface Section {
  id: string;
  title: string;
  el: HTMLElement;
  /** Called each time the section is shown (the Engine section reads memory then). */
  onShow?(): void;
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
  rename(id: string, title: string): void;
  /** Show or hide the links after a settings change. */
  sync(): void;
}

export function buildShell(sections: Section[], first: string, links: Link[] = []): Shell {
  const list = h("div", { class: "tabs", role: "tablist", "aria-orientation": "vertical", "aria-label": "Sections" });
  const pane = h("main", { class: "pane" });
  const tabs = new Map<string, HTMLButtonElement>();
  let order = sections.map((s) => s.id);
  const panels = new Map(sections.map((s) => [s.id, s]));

  const select = (id: string, focus = false): void => {
    for (const [sid, tab] of tabs) {
      const on = sid === id;
      tab.setAttribute("aria-selected", String(on));
      tab.tabIndex = on ? 0 : -1;
      panels.get(sid)!.el.hidden = !on;
      if (on) tab.scrollIntoView({ block: "nearest", inline: "nearest" }); // the top row of a narrow window scrolls
      if (on && focus) tab.focus();
    }
    panels.get(id)?.onShow?.();
    pane.scrollTop = 0;
  };

  for (const s of sections) {
    const tab = h("button", { type: "button", role: "tab", id: `tab-${s.id}`, "aria-controls": `panel-${s.id}` }, s.title);
    tab.addEventListener("click", () => select(s.id));
    tabs.set(s.id, tab);
    s.el.id = `panel-${s.id}`;
    s.el.setAttribute("role", "tabpanel");
    s.el.setAttribute("aria-labelledby", tab.id);
    list.append(tab);
    pane.append(s.el);
  }
  // Outside the tab list for screen readers too: a link-like button that opens a window.
  const extras = links.map((l) => {
    const b = h("button", { type: "button", class: "ext", "aria-label": `${l.title}, opens a window` }, `${l.title} ↗`);
    b.addEventListener("click", () => l.open());
    return b;
  });
  const sync = (): void => links.forEach((l, i) => (extras[i].hidden = !l.shown()));

  list.addEventListener("keydown", (e) => {
    const at = order.findIndex((id) => tabs.get(id) === document.activeElement);
    if (at < 0) return;
    const next = { ArrowDown: at + 1, ArrowRight: at + 1, ArrowUp: at - 1, ArrowLeft: at - 1, Home: 0, End: order.length - 1 }[e.key];
    if (next === undefined) return;
    e.preventDefault();
    select(order[(next + order.length) % order.length], true);
  });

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
    rename(id, title) {
      const tab = tabs.get(id);
      if (tab) tab.textContent = title;
    },
  };
}
