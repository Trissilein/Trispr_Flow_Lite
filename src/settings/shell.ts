// Left navigation and one visible section at a time: WAI-ARIA vertical tabs (arrows, Home, End; Tab leaves the list).
import { h } from "./dom";

export interface Section {
  id: string;
  title: string;
  el: HTMLElement;
}

export interface Shell {
  el: HTMLElement;
  select(id: string): void;
  /** Take a section out of the page (the welcome card after Done); the next one is shown. */
  remove(id: string): void;
  rename(id: string, title: string): void;
}

export function buildShell(sections: Section[], first: string): Shell {
  const list = h("div", { class: "side", role: "tablist", "aria-orientation": "vertical", "aria-label": "Sections" });
  const pane = h("main", { class: "pane" });
  const tabs = new Map<string, HTMLButtonElement>();
  let order = sections.map((s) => s.id);
  const panels = new Map(sections.map((s) => [s.id, s.el]));

  const select = (id: string, focus = false): void => {
    for (const [sid, tab] of tabs) {
      const on = sid === id;
      tab.setAttribute("aria-selected", String(on));
      tab.tabIndex = on ? 0 : -1;
      panels.get(sid)!.hidden = !on;
      if (on) tab.scrollIntoView({ block: "nearest", inline: "nearest" }); // the top row of a narrow window scrolls
      if (on && focus) tab.focus();
    }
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

  list.addEventListener("keydown", (e) => {
    const at = order.findIndex((id) => tabs.get(id) === document.activeElement);
    if (at < 0) return;
    const next = { ArrowDown: at + 1, ArrowRight: at + 1, ArrowUp: at - 1, ArrowLeft: at - 1, Home: 0, End: order.length - 1 }[e.key];
    if (next === undefined) return;
    e.preventDefault();
    select(order[(next + order.length) % order.length], true);
  });

  select(first);
  return {
    el: h("div", { class: "shell" }, list, pane),
    select,
    remove(id) {
      const at = order.indexOf(id);
      order = order.filter((o) => o !== id);
      tabs.get(id)?.remove();
      tabs.delete(id);
      panels.get(id)?.remove();
      panels.delete(id);
      select(order[Math.min(at, order.length - 1)]);
    },
    rename(id, title) {
      const tab = tabs.get(id);
      if (tab) tab.textContent = title;
    },
  };
}
