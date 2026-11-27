// History window (label "module-history"): the dictations of this PC, newest first, in day groups. A list on
// the left, the selected one on the right: final text, Whisper's original, one word diff, what each stage did.
// In a narrow window list and detail swap places ("Back"). Dictated text is only ever set as text, never as
// HTML. Nothing runs while idle: the list reloads when `dictation_done` arrives.
import "../../core/base.css";
import "../../settings/settings.css";
import "./history.css";
import { getSettings, moduleCall, onAppEvent, openPath, pickFile, pickFolder, updateSettings } from "../../core/ipc";
import type { AppEvent, StageTrace } from "../../core/types";
import { diffTags, wordDiff } from "../../ui/diff";
import { errText, h } from "../../ui/dom";
import { mountFooter } from "../../ui/footer";
import { mountHeader } from "../../ui/header";
import { applyLook } from "../../ui/theme";
import { dayLabel, differs, monthLabel, seconds, sizeLabel, splitMatches, stageLine, statusFull, whisperLine } from "./logic";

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
  /** `label` fits a tag; `why` is the reason in full. The tone comes from Rust: alert only when nothing was pasted. */
  status: { tone: "ok" | "plain" | "alert"; label: string; why: string | null };
}
interface Page {
  total: number;
  entries: Entry[];
  /** Dictations in the list that the history file does not hold yet (disk write failed). */
  unsaved: number;
  /** Older months are still being read in the background: the list grows, look again soon. */
  loading: boolean;
}

interface Months {
  dir: string;
  months: { month: string; count: number; bytes: number }[];
}

const PAGE = 50;
const RANGES: [string, string][] = [["today", "Today"], ["yesterday", "Yesterday"], ["7d", "Last 7 days"], ["30d", "Last 30 days"], ["all", "Everything"]];
const FORMATS: [string, string][] = [["md", "Markdown (.md)"], ["txt", "Plain text (.txt)"], ["json", "JSON (.json)"]];
const wide = window.matchMedia("(min-width: 761px)");

const clock = (ms: number): string => new Date(ms).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
const whenLong = (ms: number): string => new Date(ms).toLocaleString("en-GB", { weekday: "short", day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit" });
const options = (sel: HTMLSelectElement, list: [string, string][]): void => sel.append(...list.map(([v, l]) => h("option", { value: v }, l)));

/** `text` with the search words marked. Set as text nodes, so nothing dictated can become markup. */
const marked = (text: string, query: string): (Node | string)[] => splitMatches(text, query).map((p) => (p.hit ? h("mark", {}, p.text) : p.text));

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

async function main(app: HTMLElement): Promise<void> {
  const settings = await getSettings();
  applyLook(settings);

  let items: Entry[] = [];
  let total = 0;
  let unsaved = 0;
  let loading = false;
  let query = "";
  let selected: number | null = null;
  /** The entry the detail pane showed last: its scroll position is kept only for the same one. */
  let shown: number | null = null;
  let failure: string | null = null;
  let seq = 0;
  let typing: number | undefined;
  let reload: number | undefined;
  let again: number | undefined;

  // ---- bar: search, count, export
  const search = h("input", { type: "search", class: "text", placeholder: "Search your dictations", "aria-label": "Search your dictations" });
  const count = h("span", { class: "hint", role: "status" });
  const exportBtn = h("button", { type: "button", class: "btn sub", "aria-expanded": "false" }, "Export…");
  const storageBtn = h("button", { type: "button", class: "btn sub", "aria-expanded": "false" }, "Storage…");
  const importBtn = h("button", { type: "button", class: "btn sub" }, "Import…");
  const bar = h("div", { class: "h-bar" }, search, count, storageBtn, importBtn, exportBtn);
  const warn = h("p", { class: "bad", role: "status", hidden: true });

  // ---- export panel
  const range = h("select", { class: "select", id: "h-range" });
  options(range, RANGES);
  range.value = "7d";
  const format = h("select", { class: "select", id: "h-format" });
  options(format, FORMATS);
  format.value = String(settings.modules["history"]?.["export_format"] ?? "md");
  const original = h("input", { type: "checkbox", id: "h-orig", checked: true });
  const doExport = h("button", { type: "submit", class: "btn" }, "Save file");
  const folder = h("button", { type: "button", class: "btn sub sm", hidden: true }, "Open folder");
  const result = h("p", { class: "hint", role: "status" });
  let exportDir = "";
  /** The folder chosen for exports; null = Documents. Kept in `modules.history.export_dir`. */
  let saveDir = typeof settings.modules["history"]?.["export_dir"] === "string" ? String(settings.modules["history"]["export_dir"]) : null;
  const dest = h("span", { class: "hint" });
  const choose = h("button", { type: "button", class: "btn sub sm" }, "Choose folder…");
  const reset = h("button", { type: "button", class: "btn sub sm" }, "Use Documents");
  const showDest = (): void => {
    dest.textContent = saveDir ?? "Your Documents folder";
    reset.hidden = !saveDir;
  };
  showDest();
  const field = (label: string, id: string, control: HTMLElement) => h("label", { class: "h-field", htmlFor: id }, label, control);
  const panel = h(
    "form",
    { class: "card h-export", hidden: true },
    field("Period", "h-range", range),
    field("Format", "h-format", format),
    h("label", { class: "h-field" }, original, "Include original text"),
    h("div", { class: "h-line" }, h("span", {}, "Save to"), dest, choose, reset),
    h("div", { class: "h-line" }, doExport, result, folder),
  );
  const syncOriginal = (): void => {
    original.disabled = format.value === "json";
    original.title = original.disabled ? "JSON always holds every field, including the original." : "";
  };
  format.addEventListener("change", () => {
    syncOriginal();
    void updateSettings({ modules: { history: { export_format: format.value } } }).catch(() => {});
  });
  syncOriginal();
  const saveFolder = async (dir: string | null): Promise<void> => {
    try {
      await updateSettings({ modules: { history: { export_dir: dir } } });
      saveDir = dir;
      showDest();
    } catch (e) {
      result.textContent = errText(e);
    }
  };
  choose.addEventListener("click", () =>
    pickFolder("Folder for the export").then(
      (dir) => (dir ? saveFolder(dir) : undefined),
      (e) => (result.textContent = `The folder dialog did not open: ${errText(e)}`),
    ),
  );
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

  // ---- import: an export of this app (JSON), merged; the file is read and counted first, nothing is written until "Import"
  const importPanel = h("div", { class: "card h-export", hidden: true });
  importBtn.addEventListener("click", async () => {
    const say = (text: string, ...btns: HTMLElement[]): void => ((importPanel.hidden = false), importPanel.replaceChildren(h("span", { role: "status" }, text), ...btns));
    try {
      const path = await pickFile([{ name: "History export", extensions: ["json"] }], "History export to import (JSON)");
      if (!path) return;
      const r = await moduleCall<{ added: number; duplicates: number; expired: number }>("history", "import", { path });
      const n = (c: number, w: string): string => `${c} ${w}${c === 1 ? "" : "s"}`;
      const text = `${n(r.added, "new dictation")}, ${r.duplicates} already here${r.expired ? `, ${r.expired} older than your retention (left out)` : ""}.`;
      const close = h("button", { type: "button", class: "btn sub sm" }, r.added ? "Cancel" : "Close");
      close.addEventListener("click", () => (importPanel.hidden = true));
      const go = h("button", { type: "button", class: "btn sm" }, "Import");
      go.addEventListener("click", () =>
        moduleCall("history", "import", { path, commit: true }).then(
          () => (say(`Imported ${n(r.added, "dictation")}.`), load()),
          (e) => say(errText(e)),
        ),
      );
      say(text, ...(r.added ? [go] : []), close);
    } catch (e) {
      say(errText(e));
    }
  });

  // ---- storage panel: one file per month; delete a month, or open the folder
  const monthRows = h("div", { class: "h-months" });
  const storageNote = h("span", { class: "hint", role: "status" });
  const openDir = h("button", { type: "button", class: "btn sub sm" }, "Open folder");
  // The retention: whole months older than this are deleted at the start and when it changes (asks first).
  const keepSel = h("select", { class: "select", id: "h-keep" });
  options(keepSel, [["3", "3 months"], ["12", "12 months"], ["0", "Forever"]]);
  let kept = Number(settings.modules["history"]?.["retention_months"] ?? 12);
  if (![...keepSel.options].some((o) => o.value === String(kept))) options(keepSel, [[String(kept), `${kept} months`]]);
  keepSel.value = String(kept);
  const keepNote = h("span", { class: "hint" });
  const keepAsk = h("div", { class: "h-line", hidden: true });
  const showKeep = (): void => void (keepNote.textContent = kept ? `Keeps this month and the ${kept} before. Older months are deleted when the app starts or when you change this.` : "Nothing is deleted automatically.");
  showKeep();
  async function setKeep(months: number, confirm: boolean): Promise<void> {
    try {
      const r = await moduleCall<{ applied: boolean; expired?: string[] }>("history", "retention", { months, confirm });
      if (r.applied) {
        [kept, keepAsk.hidden] = [months, true];
        showKeep();
        return void (await load());
      }
      const yes = h("button", { type: "button", class: "btn danger sm" }, "Delete");
      const no = h("button", { type: "button", class: "btn sub sm" }, "Keep them");
      yes.addEventListener("click", () => void setKeep(months, true));
      no.addEventListener("click", () => ((keepSel.value = String(kept)), (keepAsk.hidden = true)));
      keepAsk.replaceChildren(h("span", {}, `Delete ${(r.expired ?? []).map(monthLabel).join(", ")}? This cannot be undone.`), yes, no);
      keepAsk.hidden = false;
      no.focus();
    } catch (e) {
      storageNote.textContent = errText(e);
      keepSel.value = String(kept);
    }
  }
  keepSel.addEventListener("change", () => void setKeep(Number(keepSel.value), false));
  const storage = h(
    "div",
    { class: "card h-export", hidden: true },
    h("p", { class: "hint h-line" }, "Your dictations are kept in one file per month, encrypted for your Windows account. Delete a month to free its space."),
    monthRows,
    h("label", { class: "h-field h-line", htmlFor: "h-keep" }, "Keep dictations for", keepSel, keepNote),
    keepAsk,
    h("div", { class: "h-line" }, openDir, storageNote),
  );
  let monthsDir = "";
  async function loadMonths(): Promise<void> {
    try {
      const r = await moduleCall<Months>("history", "months");
      monthsDir = r.dir;
      monthRows.replaceChildren(...r.months.map((m) => monthRow(m.month, m.count, m.bytes)));
    } catch (e) {
      storageNote.textContent = errText(e);
    }
  }
  function monthRow(month: string, n: number, bytes: number): HTMLElement {
    const del = h("button", { type: "button", class: "btn danger sm" }, "Delete…");
    const row = h("div", { class: "h-line h-month" }, h("span", {}, monthLabel(month)), h("span", { class: "hint" }, `${n} dictation${n === 1 ? "" : "s"} · ${sizeLabel(bytes)}`), del);
    del.addEventListener("click", () => {
      const sure = h("button", { type: "button", class: "btn danger sm" }, "Delete");
      const keep = h("button", { type: "button", class: "btn sub sm" }, "Keep");
      sure.addEventListener("click", () => {
        moduleCall("history", "delete_month", { month }).then(
          () => load(),
          (e) => ((storageNote.textContent = errText(e)), loadMonths()),
        );
      });
      keep.addEventListener("click", () => void loadMonths());
      row.replaceChildren(h("span", {}, `Delete ${monthLabel(month)}? This cannot be undone.`), sure, keep);
      keep.focus();
    });
    return row;
  }
  storageBtn.addEventListener("click", () => {
    storage.hidden = !storage.hidden;
    storageBtn.setAttribute("aria-expanded", String(!storage.hidden));
    if (!storage.hidden) void loadMonths();
  });
  openDir.addEventListener("click", () => void openPath(monthsDir).catch((e) => (storageNote.textContent = errText(e))));

  // ---- list and detail
  const list = h("div", { class: "card h-list", role: "listbox", "aria-label": "Dictations" });
  const detail = h("section", { class: "card h-detail", "aria-label": "Selected dictation" });
  const body = h("div", { class: "h-body" }, list, detail);
  const emptyNote = h("p", { class: "h-empty hint", role: "status" });
  const clearBtn = h("button", { type: "button", class: "btn danger sm" }, "Clear all…");
  const foot = h("div", { class: "h-foot" }, clearBtn);

  const current = (): Entry | undefined => items.find((e) => e.id === selected);

  function rowOf(e: Entry): HTMLElement {
    const row = h(
      "button",
      { type: "button", class: "h-row", role: "option", id: `h-${e.id}`, "aria-selected": String(e.id === selected), tabindex: !wide.matches || e.id === selected ? 0 : -1 },
      h("span", { class: "hint" }, `${clock(e.at_ms)} · ${seconds(e.duration_ms)}`),
      h("span", { class: "tag", "data-tone": e.status.tone, title: statusFull(e.status) }, e.status.label),
      e.text.trim() ? h("span", { class: "h-snip" }, ...marked(e.text, query)) : h("span", { class: "h-snip hint" }, "(no text)"),
    );
    row.addEventListener("click", () => select(e.id, false));
    return row;
  }

  const block = (label: string, ...kids: (Node | string)[]): HTMLElement => h("div", {}, h("p", { class: "h-label" }, label), ...kids);
  const textBlock = (label: string, text: string): HTMLElement => block(label, h("p", { class: "h-text" }, ...marked(text, query)));
  /** The one diff block: the words that differ, or a calm sentence when only punctuation (or case) differs. */
  function diffBlock(label: string, a: string, b: string, caseSensitive: boolean): HTMLElement {
    const d = wordDiff(a, b, caseSensitive);
    const none = caseSensitive ? "No words differ; only punctuation does." : "No words added or removed; only punctuation and capitals differ.";
    return block(label, h("div", { class: "tags", "aria-label": "Words that differ" }, ...diffTags(d, h), !d.chips.length && h("span", { class: "hint" }, none), d.capped && h("span", { class: "hint" }, "Long text: only the beginning is compared.")));
  }

  function renderDetail(): void {
    const e = current();
    if (!e) return void detail.replaceChildren(h("p", { class: "hint" }, "Select a dictation to see what changed."));
    const refined = e.stages.some((s) => s.module === "refinement" && s.outcome === "changed");
    const showOriginal = e.raw.trim() !== "" && differs(e.raw, e.text);
    const act = (label: string, run: (b: HTMLButtonElement) => void, cls = "btn sub sm") => {
      const b = h("button", { type: "button", class: cls }, label);
      b.addEventListener("click", () => run(b));
      return b;
    };
    const copy = (text: string) => async (b: HTMLButtonElement) => {
      const label = b.textContent;
      b.textContent = (await copyText(text)) ? "Copied" : "Not copied";
      window.setTimeout(() => (b.textContent = label), 1200);
    };
    const back = !wide.matches && act("← Back", () => select(null));
    const rejected = e.stages.find((s) => s.output);
    const parts = [
      h("div", { class: "h-head" }, back, h("h3", {}, whenLong(e.at_ms)), h("span", { class: "tag", "data-tone": e.status.tone }, statusFull(e.status))),
      h("div", { class: "h-acts" }, act("Copy", copy(e.text)), showOriginal && act("Copy original", copy(e.raw)), act("Delete", () => void remove(e.id), "btn danger sm")),
      textBlock(refined ? "Refined" : "Text", e.text),
      showOriginal && textBlock("Original", e.raw),
      // What the refinement proposed and the guard threw away, against the text it got (which was pasted).
      rejected?.output && textBlock("Rejected suggestion", rejected.output),
      rejected?.output ? diffBlock("Suggestion against the pasted text", e.text, rejected.output, true) : showOriginal ? diffBlock("Changed words", e.raw, e.text, false) : null,
      block("Steps", ...[whisperLine(e), ...e.stages.map(stageLine), `Take ${seconds(e.duration_ms)}`].filter((l): l is string => !!l).map((l) => h("p", { class: "hint h-step" }, l))),
    ];
    detail.replaceChildren(...parts.filter((p): p is HTMLElement => !!p));
  }

  function render(): void {
    const focus = (document.activeElement as HTMLElement | null)?.closest(".h-row")?.id;
    const [top, detailTop] = [list.scrollTop, detail.scrollTop];
    warn.hidden = !unsaved;
    warn.textContent = unsaved ? `${unsaved} dictation${unsaved === 1 ? " is" : "s are"} not saved to the history file yet (disk full or file locked). They are saved with the next dictation.` : "";
    count.textContent = failure ? "" : (query.trim() ? `${total} found` : total ? `${total} dictation${total === 1 ? "" : "s"}` : "") + (loading ? " so far, reading older months…" : "");
    if (!current()) selected = wide.matches && items.length ? items[0].id : null;
    // Narrow: the list or the selected dictation, never both.
    body.dataset.view = !wide.matches && selected !== null ? "detail" : "list";
    let day = "";
    list.replaceChildren();
    for (const e of items) {
      const label = dayLabel(e.at_ms, Date.now());
      if (label !== day) list.append(h("p", { class: "h-day", role: "presentation" }, (day = label)));
      list.append(rowOf(e));
    }
    if (items.length < total) {
      const more = h("button", { type: "button", class: "btn sub sm h-more" }, "Show more");
      more.addEventListener("click", () => void load(true));
      list.append(more);
    }
    if (total && !failure && !query.trim()) list.append(foot);
    body.hidden = !items.length;
    emptyNote.hidden = !!items.length;
    emptyNote.textContent = failure ?? (query.trim() ? "No dictation matches that search." : "Nothing here yet. Your dictations show up here after you dictate.");
    renderDetail();
    if (!list.querySelector('[tabindex="0"]')) list.querySelector(".h-row")?.setAttribute("tabindex", "0");
    list.scrollTop = top;
    detail.scrollTop = shown === selected ? detailTop : 0;
    shown = selected;
    if (focus) document.getElementById(focus)?.focus({ preventScroll: true });
  }

  function select(id: number | null, focusRow = true): void {
    selected = id;
    render();
    if (focusRow && selected !== null && wide.matches) document.getElementById(`h-${selected}`)?.focus();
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
      loading = page.loading;
      window.clearTimeout(again);
      if (loading) again = window.setTimeout(() => void load(), 1000); // only while the start still reads
      failure = null;
      if (!storage.hidden) void loadMonths();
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
    selected = wide.matches ? (items[at + 1]?.id ?? items[at - 1]?.id ?? null) : null;
    await load();
    if (selected !== null) document.getElementById(`h-${selected}`)?.focus();
  }

  // ---- wiring: "Clear all" asks in place, at the end of the list
  const closeConfirm = (): void => {
    foot.replaceChildren(clearBtn);
    clearBtn.focus();
  };
  clearBtn.addEventListener("click", () => {
    const sure = h("button", { type: "button", class: "btn danger sm" }, "Delete all");
    const keep = h("button", { type: "button", class: "btn sub sm" }, "Keep");
    sure.addEventListener("click", async () => {
      await moduleCall("history", "clear");
      selected = null;
      foot.replaceChildren(clearBtn);
      await load();
    });
    keep.addEventListener("click", closeConfirm);
    foot.replaceChildren(h("span", { class: "hint" }, `Delete all ${total} dictations? This cannot be undone.`), sure, keep);
    keep.focus();
  });
  foot.addEventListener("keydown", (ev) => ev.key === "Escape" && closeConfirm());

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
    if (to === -2 || !items.length || !wide.matches || !(ev.target as HTMLElement).closest(".h-row")) return;
    ev.preventDefault();
    select(items[Math.max(0, Math.min(items.length - 1, to))].id);
  });
  wide.addEventListener("change", () => select(wide.matches ? selected : null));

  await onAppEvent((e: AppEvent) => {
    if (e.type === "settings_changed") return void getSettings().then(applyLook);
    // The module writes on its own thread: give it a moment, once per event.
    if (e.type === "dictation_done" || (e.type === "error" && e.stage === "history")) {
      window.clearTimeout(reload);
      reload = window.setTimeout(() => void load(), 250);
    }
  });

  app.append(bar, warn, storage, panel, importPanel, emptyNote, body);
  render();
  await load();
}

const app = document.getElementById("app");
const header = document.getElementById("app-header");
if (header) mountHeader(header);
const footer = document.getElementById("app-footer");
if (footer) mountFooter(footer);
if (app) {
  main(app).catch((e) => app.append(h("p", { class: "err", role: "alert" }, `Could not load the history: ${errText(e)}`)));
}
