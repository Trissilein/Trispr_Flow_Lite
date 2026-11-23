// History window (label "module-history"): the dictations of this PC, newest first. A list on the left,
// the selected one on the right: final text, Whisper's original, the words that differ, what each stage did.
// One column in a narrow window (the detail opens under its row). Dictated text is only ever set as text,
// never as HTML. Nothing runs while idle: the list reloads when `dictation_done` arrives.
import "../../core/base.css";
import "../../settings/settings.css";
import "./history.css";
import { getSettings, moduleCall, onAppEvent, openPath, pickFolder, updateSettings } from "../../core/ipc";
import type { AppEvent } from "../../core/types";
import { errText, h } from "../../settings/dom";
import { mountHeader } from "../../ui/header";
import { differs, seconds, splitMatches, stageLine, statusFull, whisperLine, wordDiff, type StageTrace } from "./logic";

interface Entry {
  id: number;
  at_ms: number;
  duration_ms: number;
  language: string | null;
  raw: string;
  text: string;
  pasted: boolean;
  stages: StageTrace[];
  transcribe_ms: number | null;
  whisper_model: string | null;
  engine_restarts: number;
  /** `label` fits a chip; `why` is the reason in full. */
  status: { tone: "ok" | "plain" | "alert"; label: string; why: string | null };
}
interface Page {
  total: number;
  entries: Entry[];
  /** Dictations in the list that the history file does not hold yet (disk write failed). */
  unsaved: number;
}

const PAGE = 50;
const RANGES: [string, string][] = [["today", "Today"], ["yesterday", "Yesterday"], ["7d", "Last 7 days"], ["30d", "Last 30 days"], ["all", "Everything"]];
const FORMATS: [string, string][] = [["md", "Markdown (.md)"], ["txt", "Plain text (.txt)"], ["json", "JSON (.json)"]];
const wide = window.matchMedia("(min-width: 761px)");

const day = (ms: number): string => new Date(ms).toDateString();
const clock = (ms: number): string => new Date(ms).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
const when = (ms: number): string => (day(ms) === day(Date.now()) ? clock(ms) : `${new Date(ms).toLocaleDateString("en-GB", { day: "numeric", month: "short" })}, ${clock(ms)}`);
const whenLong = (ms: number): string => new Date(ms).toLocaleString("en-GB", { weekday: "short", day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit" });

/** `text` with the search words marked. Set as text nodes, so nothing dictated can become markup. */
function marked(text: string, query: string): (Node | string)[] {
  return splitMatches(text, query).map((p) => (p.hit ? h("mark", {}, p.text) : p.text));
}

async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const ta = h("textarea", { value: text });
    document.body.append(ta);
    ta.select();
    const ok = document.execCommand("copy");
    ta.remove();
    return ok;
  }
}

function accent(color: string): void {
  if (!/^#[0-9a-f]{6}$/i.test(color)) return;
  document.documentElement.style.setProperty("--accent", color);
  // Dark text on a light accent, white on a dark one.
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(color.slice(i, i + 2), 16));
  document.documentElement.style.setProperty("--on-accent", 0.299 * r + 0.587 * g + 0.114 * b > 140 ? "#0b0d12" : "#ffffff");
}

async function main(app: HTMLElement): Promise<void> {
  const settings = await getSettings();
  accent(settings.accent_color);

  let items: Entry[] = [];
  let total = 0;
  let unsaved = 0;
  let query = "";
  let selected: number | null = null;
  /** The entry the detail pane showed last: its scroll position is kept only for the same one. */
  let shown: number | null = null;
  let failure: string | null = null;
  let seq = 0;
  let typing: number | undefined;
  let reload: number | undefined;

  // ---- bar: search, count, export, clear
  const search = h("input", { type: "search", class: "text", placeholder: "Search your dictations", "aria-label": "Search your dictations" });
  const count = h("span", { class: "hint", role: "status" });
  const exportBtn = h("button", { type: "button", class: "btn sub", "aria-expanded": "false" }, "Export");
  const clearBtn = h("button", { type: "button", class: "btn sub h-del" }, "Clear all");
  const confirm = h("span", { class: "h-confirm", hidden: true });
  const bar = h("div", { class: "h-bar" }, search, count, confirm, exportBtn, clearBtn);
  const warn = h("p", { class: "hint h-warn", role: "status", hidden: true });

  // ---- export panel
  const range = h("select", { class: "select", id: "h-range" });
  for (const [v, l] of RANGES) range.append(h("option", { value: v }, l));
  range.value = "7d";
  const format = h("select", { class: "select", id: "h-format" });
  for (const [v, l] of FORMATS) format.append(h("option", { value: v }, l));
  format.value = String(settings.modules["history"]?.["export_format"] ?? "md");
  const original = h("input", { type: "checkbox", id: "h-orig", checked: true });
  const doExport = h("button", { type: "submit", class: "btn" }, "Export");
  const folder = h("button", { type: "button", class: "btn sub", hidden: true }, "Open folder");
  const result = h("p", { class: "hint", role: "status" });
  const out = h("div", { class: "h-result", hidden: true }, folder, result);
  let exportDir = "";
  /** The folder chosen for exports; null = Documents. Kept in `modules.history.export_dir`. */
  let saveDir = typeof settings.modules["history"]?.["export_dir"] === "string" ? String(settings.modules["history"]["export_dir"]) : null;
  const dest = h("span", { class: "hint" });
  const choose = h("button", { type: "button", class: "btn sub" }, "Choose folder…");
  const reset = h("button", { type: "button", class: "btn sub" }, "Use Documents");
  const showDest = (): void => {
    dest.textContent = saveDir ?? "Your Documents folder";
    reset.hidden = !saveDir;
  };
  showDest();
  const field = (label: string, id: string, control: HTMLElement) => h("div", { class: "h-field" }, h("label", { htmlFor: id }, label), control);
  const panel = h(
    "form",
    { class: "h-export", hidden: true },
    field("Period", "h-range", range),
    field("Format", "h-format", format),
    h("label", { class: "h-field" }, original, "Include original text"),
    doExport,
    h("div", { class: "h-field h-dest" }, h("span", {}, "Save to"), dest, choose, reset),
    out,
  );
  format.addEventListener("change", () => {
    original.disabled = format.value === "json";
    original.title = original.disabled ? "JSON always holds every field, including the original." : "";
    void updateSettings({ modules: { history: { export_format: format.value } } }).catch(() => {});
  });
  original.disabled = format.value === "json";
  const saveFolder = async (dir: string | null): Promise<void> => {
    try {
      await updateSettings({ modules: { history: { export_dir: dir } } });
      saveDir = dir;
      showDest();
    } catch (e) {
      out.hidden = false;
      result.textContent = errText(e);
    }
  };
  choose.addEventListener("click", async () => {
    try {
      const dir = await pickFolder("Folder for the export");
      if (dir) await saveFolder(dir);
    } catch (e) {
      out.hidden = false;
      result.textContent = `The folder dialog did not open: ${errText(e)}`;
    }
  });
  reset.addEventListener("click", () => void saveFolder(null));
  exportBtn.addEventListener("click", () => {
    panel.hidden = !panel.hidden;
    exportBtn.setAttribute("aria-expanded", String(!panel.hidden));
    if (!panel.hidden) range.focus();
  });
  panel.addEventListener("submit", async (ev) => {
    ev.preventDefault();
    doExport.disabled = true;
    folder.hidden = true;
    out.hidden = false;
    result.textContent = "";
    try {
      const r = await moduleCall<{ path: string; count: number }>("history", "export", {
        range: range.value,
        format: format.value,
        with_original: original.checked,
        tz_offset_min: -new Date().getTimezoneOffset(),
      });
      exportDir = r.path.replace(/[\\/][^\\/]*$/, "");
      result.textContent = `Saved ${r.count} dictation${r.count === 1 ? "" : "s"} to ${r.path}`;
      folder.hidden = false;
    } catch (e) {
      result.textContent = errText(e);
    }
    doExport.disabled = false;
  });
  folder.addEventListener("click", () => void openPath(exportDir).catch((e) => (result.textContent = errText(e))));

  // ---- list and detail
  const list = h("div", { class: "h-list", role: "listbox", "aria-label": "Dictations" });
  const detail = h("section", { class: "h-detail", "aria-label": "Selected dictation" });
  const body = h("div", { class: "h-body" }, list);
  const emptyNote = h("p", { class: "h-empty", role: "status" });

  const current = (): Entry | undefined => items.find((e) => e.id === selected);

  function rowOf(e: Entry): HTMLElement {
    const row = h(
      "button",
      { type: "button", class: "h-row", role: "option", id: `h-${e.id}`, "aria-selected": String(e.id === selected), tabindex: e.id === selected ? 0 : -1 },
      h("span", { class: "h-meta" }, `${when(e.at_ms)} · ${seconds(e.duration_ms)}`),
      h("span", { class: "h-chip", "data-tone": e.status.tone, title: statusFull(e.status), "aria-label": statusFull(e.status) }, e.status.label),
      h("span", { class: "h-snip" }, ...marked(e.text, query)),
    );
    row.addEventListener("click", () => select(e.id, false));
    return row;
  }

  function block(label: string, text: string): HTMLElement {
    return h("div", { class: "h-block" }, h("p", { class: "h-label" }, label), h("p", { class: "h-text" }, ...marked(text, query)));
  }

  /** The words that differ between two texts, as chips (or a calm sentence when there are none). */
  function chipsOf(a: string, b: string): HTMLElement {
    const d = wordDiff(a, b);
    const chips = h("div", { class: "h-diff", "aria-label": "Words that differ" });
    for (const c of d.chips) chips.append(h("span", { class: c.kind === "added" ? "add" : "del" }, `${c.kind === "added" ? "+" : "−"}${c.word}`));
    if (d.more) chips.append(h("span", {}, `${d.more} more`));
    if (!d.chips.length) chips.append(h("span", { class: "none" }, "No words added or removed; only punctuation and capitals differ."));
    if (d.capped) chips.append(h("span", { class: "none" }, "Long text: only the beginning is compared."));
    return chips;
  }

  function renderDetail(): void {
    const e = current();
    detail.replaceChildren();
    if (!e) {
      detail.append(h("p", { class: "hint" }, "Select a dictation to see what changed."));
      return;
    }
    const refined = e.stages.some((s) => s.module === "refinement" && s.outcome === "changed");
    const showOriginal = e.raw.trim() !== "" && differs(e.raw, e.text);
    const flash = (b: HTMLButtonElement, text: string) => async () => {
      const ok = await copyText(text);
      b.textContent = ok ? "Copied" : "Not copied";
      window.setTimeout(() => (b.textContent = b.dataset.label ?? ""), 1200);
    };
    const act = (label: string, run: (b: HTMLButtonElement) => void, cls = "btn sub") => {
      const b = h("button", { type: "button", class: cls, "data-label": label }, label);
      b.addEventListener("click", () => run(b));
      return b;
    };
    const acts = h("div", { class: "h-acts" });
    const copy = act("Copy", (b) => void flash(b, e.text)());
    acts.append(copy);
    if (showOriginal) acts.append(act("Copy original", (b) => void flash(b, e.raw)()));
    acts.append(act("Delete", () => void remove(e.id), "btn sub h-del"));
    detail.append(
      h("div", { class: "h-head" }, h("h3", {}, whenLong(e.at_ms)), h("span", { class: "h-chip", "data-tone": e.status.tone }, statusFull(e.status)), acts),
      block(refined ? "Refined" : "Text", e.text),
    );
    if (showOriginal) detail.append(block("Original", e.raw));
    // What the refinement proposed and the guard threw away, against what Whisper said.
    for (const s of e.stages) {
      if (!s.output) continue;
      const against = e.raw.trim() || e.text;
      detail.append(
        block("Rejected suggestion", s.output),
        h("div", { class: "h-block" }, h("p", { class: "h-label" }, "Suggestion against the original"), chipsOf(against, s.output)),
      );
    }
    if (showOriginal) detail.append(h("div", { class: "h-block" }, h("p", { class: "h-label" }, "Changed words"), chipsOf(e.raw, e.text)));
    const lines = [whisperLine(e), ...e.stages.map(stageLine), `Take ${seconds(e.duration_ms)}`].filter((l): l is string => !!l);
    detail.append(h("div", { class: "h-block" }, h("p", { class: "h-label" }, "Steps"), ...lines.map((l) => h("p", { class: "hint h-step" }, l))));
  }

  function render(): void {
    const focus = (document.activeElement as HTMLElement | null)?.closest(".h-row")?.id;
    const top = [list.scrollTop, body.scrollTop];
    const detailTop = detail.scrollTop;
    warn.hidden = !unsaved;
    warn.textContent = unsaved
      ? `${unsaved} dictation${unsaved === 1 ? " is" : "s are"} not saved to the history file yet (disk full or file locked). They stay in this list and are saved with the next dictation.`
      : "";
    count.textContent = failure ? "" : query.trim() ? `${total} found` : total ? `${total} dictation${total === 1 ? "" : "s"}` : "";
    clearBtn.hidden = total === 0 || !!failure;
    if (selected === null || !current()) selected = wide.matches && items.length ? items[0].id : null;
    detail.remove();
    list.replaceChildren();
    for (const e of items) {
      list.append(rowOf(e));
      if (!wide.matches && e.id === selected) {
        renderDetail();
        list.append(detail);
      }
    }
    body.hidden = !items.length;
    emptyNote.hidden = !!items.length;
    emptyNote.textContent = failure ?? (query.trim() ? "No dictation matches that search." : "Nothing here yet. Your dictations show up here after you dictate.");
    if (items.length < total) {
      const more = h("button", { type: "button", class: "btn sub h-more" }, "Show more");
      more.addEventListener("click", () => void load(true));
      list.append(more);
    }
    if (wide.matches) {
      renderDetail();
      body.append(detail);
    }
    if (!list.querySelector('[tabindex="0"]')) list.querySelector(".h-row")?.setAttribute("tabindex", "0");
    [list.scrollTop, body.scrollTop] = top;
    detail.scrollTop = shown === selected ? detailTop : 0;
    shown = selected;
    if (focus) document.getElementById(focus)?.focus({ preventScroll: true });
  }

  function select(id: number, focusRow = true): void {
    selected = wide.matches || id !== selected ? id : null; // a second click closes the open one in the narrow layout
    render();
    if (focusRow && selected !== null) document.getElementById(`h-${selected}`)?.focus();
  }

  async function load(next = false): Promise<void> {
    const mine = ++seq;
    try {
      const page = await moduleCall<Page>("history", "list", {
        query,
        offset: next ? items.length : 0,
        limit: next ? PAGE : Math.min(Math.max(items.length, PAGE), 200),
      });
      if (mine !== seq) return;
      items = next ? [...items, ...page.entries] : page.entries;
      total = page.total;
      unsaved = page.unsaved;
      failure = null;
    } catch (e) {
      if (mine !== seq) return;
      items = [];
      total = unsaved = 0;
      failure = `History is not available: ${errText(e)}`;
    }
    render();
  }

  async function remove(id: number): Promise<void> {
    const at = items.findIndex((e) => e.id === id);
    await moduleCall("history", "delete", { id });
    selected = items[at + 1]?.id ?? items[at - 1]?.id ?? null;
    if (!wide.matches) selected = null;
    await load();
    if (selected !== null) document.getElementById(`h-${selected}`)?.focus();
  }

  // ---- wiring
  const closeConfirm = (): void => {
    confirm.hidden = true;
    clearBtn.hidden = total === 0;
    clearBtn.focus();
  };
  clearBtn.addEventListener("click", () => {
    const sure = h("button", { type: "button", class: "btn sub h-del" }, "Delete all");
    const keep = h("button", { type: "button", class: "btn sub" }, "Keep");
    sure.addEventListener("click", async () => {
      await moduleCall("history", "clear");
      selected = null;
      confirm.hidden = true;
      await load();
    });
    keep.addEventListener("click", closeConfirm);
    confirm.replaceChildren(h("span", { class: "hint" }, `Delete all ${total} dictations? This cannot be undone.`), sure, keep);
    confirm.hidden = false;
    clearBtn.hidden = true;
    keep.focus();
  });
  confirm.addEventListener("keydown", (ev) => ev.key === "Escape" && closeConfirm());

  search.addEventListener("input", () => {
    window.clearTimeout(typing);
    typing = window.setTimeout(() => {
      query = search.value;
      void load();
    }, 150);
  });
  search.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape" && search.value) {
      search.value = query = "";
      void load();
    }
  });
  list.addEventListener("keydown", (ev) => {
    const at = items.findIndex((e) => e.id === selected);
    const to = ev.key === "ArrowDown" ? at + 1 : ev.key === "ArrowUp" ? at - 1 : ev.key === "Home" ? 0 : ev.key === "End" ? items.length - 1 : -2;
    if (to === -2 || !items.length || (ev.target as HTMLElement).closest(".h-detail")) return;
    ev.preventDefault();
    select(items[Math.max(0, Math.min(items.length - 1, to))].id);
  });
  wide.addEventListener("change", () => {
    selected = null;
    render();
  });

  await onAppEvent((e: AppEvent) => {
    if (e.type === "settings_changed") return void getSettings().then((s) => accent(s.accent_color));
    // The module writes on its own thread: give it a moment, once per event.
    if (e.type === "dictation_done" || (e.type === "error" && e.stage === "history")) {
      window.clearTimeout(reload);
      reload = window.setTimeout(() => void load(), 250);
    }
  });

  app.append(bar, warn, panel, emptyNote, body);
  render();
  await load();
}

const app = document.getElementById("app");
const header = document.getElementById("app-header");
if (header) mountHeader(header);
if (app) {
  main(app).catch((e) => app.append(h("p", { class: "err", role: "alert" }, `Could not load the history: ${errText(e)}`)));
}
