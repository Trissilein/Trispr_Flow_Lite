// Settings section of the history module: search, list, copy, delete, clear,
// export. The host already draws the title and the on/off switch. The list
// refreshes by itself when a dictation finishes.
import { getSettings, moduleCall, onAppEvent, updateSettings } from "../../core/ipc";
import type { FrontendModule } from "../index";
import "./history.css";

interface Entry {
  id: number;
  at_ms: number;
  duration_ms: number;
  language: string | null;
  raw: string;
  text: string;
  pasted: boolean;
}
interface Page {
  total: number;
  entries: Entry[];
  /** Dictations in the list that the history file does not hold yet (disk write failed). */
  unsaved: number;
}

const PAGE = 50;
const FORMATS = [
  ["md", "Markdown (.md)"],
  ["txt", "Plain text (.txt)"],
  ["json", "JSON (.json)"],
] as const;

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Partial<HTMLElementTagNameMap[K]> & { class?: string } = {},
  ...kids: (Node | string)[]
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  const { class: cls, ...rest } = props;
  if (cls) node.className = cls;
  Object.assign(node, rest);
  node.append(...kids);
  return node;
}

const btn = (text: string, onClick: (b: HTMLButtonElement) => void, extra = "") => {
  const b = el("button", { type: "button", class: `hs-btn ${extra}`.trim() }, text);
  b.addEventListener("click", (ev) => {
    ev.preventDefault(); // inside <summary>: do not toggle the entry
    ev.stopPropagation();
    onClick(b);
  });
  return b;
};

const errText = (e: unknown) =>
  typeof e === "string" ? e : ((e as { message?: string } | null)?.message ?? "Unknown error");

function when(ms: number): string {
  const d = new Date(ms);
  const time = d.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
  if (d.toDateString() === new Date().toDateString()) return time;
  return `${d.toLocaleDateString("en-GB", { day: "numeric", month: "short" })}, ${time}`;
}

async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const ta = el("textarea", { value: text });
    document.body.append(ta);
    ta.select();
    const ok = document.execCommand("copy");
    ta.remove();
    return ok;
  }
}

async function mountSettings(host: HTMLElement): Promise<void> {
  const settings = await getSettings();
  let items: Entry[] = [];
  let total = 0;
  let unsaved = 0;
  let query = "";
  let seq = 0;
  const open = new Set<number>();

  // ---- export row (page row classes)
  const format = el("select", { class: "select hs-format", id: "hs-format" });
  for (const [v, label] of FORMATS) format.append(el("option", { value: v }, label));
  format.value = String(settings.modules["history"]?.["export_format"] ?? "md");
  format.addEventListener("change", () =>
    void updateSettings({ modules: { history: { export_format: format.value } } }),
  );
  const note = el("p", { class: "hint hs-note", role: "status" });
  const warn = el("p", { class: "hint hs-warn", role: "status" });
  const exportBtn = btn("Export", async (b) => {
    b.disabled = true;
    try {
      const r = await moduleCall<{ path: string; count: number }>("history", "export", {
        tz_offset_min: -new Date().getTimezoneOffset(),
      });
      note.textContent = `Saved ${r.count} dictations to ${r.path}`;
    } catch (e) {
      note.textContent = `Export failed: ${errText(e)}`;
    }
    b.disabled = false;
  });
  const exportRow = el(
    "div",
    { class: "row" },
    el(
      "div",
      { class: "row-text" },
      el("label", { htmlFor: "hs-format" }, "Export"),
      el("p", { class: "hint" }, "Writes all entries, oldest first, to one file in your Documents folder."),
    ),
    el("div", { class: "row-control hs-export" }, format, exportBtn),
  );

  // ---- search, list, footer
  const search = el("input", {
    type: "search",
    class: "text",
    placeholder: "Search your dictations",
  });
  search.setAttribute("aria-label", "Search your dictations");
  const list = el("div", { class: "hs-list", role: "list" });
  const more = btn("Show more", () => void load(true));
  const count = el("span", { class: "hint" });
  const foot = el("div", { class: "hs-foot" });

  function render(error?: string): void {
    warn.textContent = unsaved
      ? `${unsaved} dictation${unsaved === 1 ? " is" : "s are"} not saved to the history file yet (disk full or file locked). They stay in this list and are saved with the next dictation.`
      : "";
    list.replaceChildren();
    list.hidden = !items.length;
    for (const e of items) {
      const details = el("details", { class: "hs-item", open: open.has(e.id) });
      details.addEventListener("toggle", () =>
        details.open ? open.add(e.id) : open.delete(e.id),
      );
      const acts = el(
        "span",
        { class: "hs-acts" },
        btn("Copy", async (b) => {
          const r = await moduleCall<{ text: string }>("history", "copy", { id: e.id });
          b.textContent = (await copyText(r.text)) ? "Copied" : "Not copied";
          setTimeout(() => (b.textContent = "Copy"), 1200);
        }),
        btn("Delete", async () => {
          await moduleCall("history", "delete", { id: e.id });
          open.delete(e.id);
          void load();
        }, "hs-del"),
      );
      const meta = [`${(e.duration_ms / 1000).toFixed(1)} s`, e.language, e.pasted ? null : "not pasted"];
      const full = el(
        "div",
        { class: "hs-full" },
        el("p", { class: "hint" }, meta.filter(Boolean).join(" · ")),
      );
      if (e.raw.trim() && e.raw.trim() !== e.text.trim()) {
        full.append(el("p", { class: "hint" }, `Raw: ${e.raw.trim()}`));
      }
      details.append(
        el(
          "summary",
          {},
          el("time", { class: "hs-time", dateTime: new Date(e.at_ms).toISOString() }, when(e.at_ms)),
          el("span", { class: "hs-text" }, e.text),
          acts,
        ),
        full,
      );
      list.append(details);
    }
    empty.hidden = items.length > 0;
    empty.textContent =
      error ??
      (query.trim()
        ? "No dictation matches that search."
        : "Nothing here yet. Your dictations show up after you dictate.");
    more.hidden = items.length >= total;
    count.textContent = query.trim() ? `${total} found` : total ? `${total} dictation${total === 1 ? "" : "s"}` : "";
    clearBtn.hidden = total === 0 || !!error;
    foot.replaceChildren(count, more, clearBtn);
  }

  const clearBtn = btn("Clear all", () => {
    const sure = btn("Delete all", async () => {
      await moduleCall("history", "clear");
      open.clear();
      void load();
    }, "hs-del");
    const cancel = btn("Keep", () => render());
    foot.replaceChildren(el("span", { class: "hint" }, `Delete all ${total} dictations? This cannot be undone.`), sure, cancel);
    cancel.focus();
  });
  const empty = el("p", { class: "empty" });
  const wrap = el("div", { class: "hs" }, search, list, empty, foot);

  /** Fetch the first page again (or the next one with `next`) and redraw. */
  async function load(next = false): Promise<void> {
    const mine = ++seq;
    const offset = next ? items.length : 0;
    const limit = next ? PAGE : Math.min(Math.max(items.length, PAGE), 200);
    try {
      const page = await moduleCall<Page>("history", "list", { query, offset, limit });
      if (mine !== seq) return;
      items = next ? [...items, ...page.entries] : page.entries;
      total = page.total;
      unsaved = page.unsaved;
      render();
    } catch (e) {
      if (mine !== seq) return;
      items = [];
      total = 0;
      unsaved = 0;
      render(`History is not available: ${errText(e)}`);
    }
  }

  search.addEventListener("input", () => {
    query = search.value;
    void load();
  });

  let pending: number | undefined;
  void onAppEvent((e) => {
    const mine = e.type === "error" && e.stage === "history";
    if (!mine && e.type !== "text_ready" && e.type !== "pasted" && e.type !== "settings_changed") return;
    // The module writes on its own thread; give it a moment.
    clearTimeout(pending);
    pending = window.setTimeout(() => host.isConnected && void load(), 250);
  });

  host.replaceChildren(exportRow, note, warn, wrap);
  render();
  await load();
}

export const history: FrontendModule & { title: string; description: string } = {
  name: "history",
  title: "History",
  description:
    "Keeps your dictations so you can search, copy and export them. They stay on this device and are never sent anywhere.",
  mountSettings,
  placement: "group",
};
