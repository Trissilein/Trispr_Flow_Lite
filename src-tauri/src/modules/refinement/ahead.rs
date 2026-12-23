//! Refinement in blocks, partly ahead. While a long take runs, the chunking module hands over the
//! text so far (`Module::prepare`): it is split into blocks of sentences, and every block with a
//! sentence after it is refined in the background and kept. `transform_text` then asks only for
//! the rest. Without `prepare` for the take nothing of this runs: one request for the whole text.

use super::config::{Config, MAX_DEADLINE_MS};
use super::presets::Kind;
use super::{guard, run, Outcome};
use crate::core::{spawn, Lock};
use crate::modules::ModuleContext;
use std::collections::{HashMap, VecDeque};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A block holds at least this much (measured, docs/PLAN-CHUNKING.md).
const BLOCK_CHARS: usize = 200;

/// The sentence ends here: not after a number ("26. November") or an abbreviation ("z. B.").
fn ends_sentence(head: &str) -> bool {
    let last = head.rsplit(char::is_whitespace).next().unwrap_or("");
    let word = last.trim_end_matches(['"', ')', '”', '“', '\'']);
    match word.strip_suffix('.') {
        Some(w) => {
            w.chars().count() > 2 && !w.contains('.') && !w.chars().all(|c| c.is_ascii_digit())
        }
        None => word.ends_with(['!', '?', '…']),
    }
}

/// `text` in blocks of whole sentences, grouped from the start; joined they are `text` again. No
/// block ends before a sentence that takes something back.
pub fn blocks(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if !c.is_whitespace() || i < start {
            continue;
        }
        let (head, next) = (&text[start..i], text[i..].trim_start());
        // "Nee. Warte": a take-back may begin with the last word of the block.
        let last = head
            .rfind(char::is_whitespace)
            .map_or(start, |w| start + w + 1);
        if head.chars().count() >= BLOCK_CHARS
            && ends_sentence(head)
            && next.starts_with(char::is_uppercase)
            && !guard::opens_with_take_back(next)
            && !guard::opens_with_take_back(&text[last..])
        {
            let cut = text.len() - next.len();
            out.push(&text[start..cut]);
            start = cut;
        }
    }
    out.push(&text[start..]);
    out
}

#[derive(Default)]
struct State {
    /// What the blocks are refined with; another preset or prompt voids them.
    cfg: Config,
    done: HashMap<String, Outcome>,
    queue: VecDeque<String>,
    running: Option<String>,
    worker: bool,
    /// Bumped by `reset`: a request made before stores nothing.
    take: u64,
    /// Blocks the last run kept as spoken.
    kept: usize,
}

impl State {
    fn reset(&mut self) {
        self.done.clear();
        self.queue.clear();
        self.running = None;
        self.take += 1;
    }
}

fn shared() -> &'static (Mutex<State>, Condvar) {
    static S: OnceLock<(Mutex<State>, Condvar)> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Forget what was prepared: a new take, or this one is over.
pub fn clear() {
    let (state, changed) = shared();
    state.locked().reset();
    changed.notify_all();
}

/// Refine the finished blocks of the text so far in the background; returns at once.
pub fn prepare(ctx: &ModuleContext, cfg: Config, text: &str) {
    if cfg.active().kind == Kind::Rewrite {
        return; // needs the whole text
    }
    let mut blocks = blocks(text.trim());
    blocks.pop(); // the last sentence may still be taken back
    let mut s = shared().0.locked();
    if s.cfg.active() != cfg.active() {
        s.reset();
    }
    s.cfg = cfg;
    for block in blocks.into_iter().map(str::trim) {
        let known = s.done.contains_key(block)
            || s.running.as_deref() == Some(block)
            || s.queue.iter().any(|q| q == block);
        if !known {
            s.queue.push_back(block.into());
        }
    }
    if !s.worker && !s.queue.is_empty() {
        let ctx = ctx.clone();
        s.worker = spawn("refine-ahead", move || work(&ctx)).is_ok();
    }
}

/// One block after the other until the queue is empty.
fn work(ctx: &ModuleContext) {
    let (state, changed) = shared();
    let mut s = state.locked();
    while let Some(block) = s.queue.pop_front() {
        let (cfg, take) = (s.cfg.clone(), s.take);
        s.running = Some(block.clone());
        drop(s);
        let until = Instant::now() + Duration::from_millis(MAX_DEADLINE_MS);
        let outcome = run(ctx, &cfg, &block, until);
        s = state.locked();
        if s.take == take {
            s.running = None;
            match outcome {
                Ok(o) => drop(s.done.insert(block, o)),
                Err(e) => log::warn!("refinement: {e}"),
            }
        }
        changed.notify_all();
    }
    s.worker = false;
}

/// At release: was something prepared with this preset? Nothing further is started ahead.
pub fn prepared(cfg: &Config) -> bool {
    let mut s = shared().0.locked();
    s.queue.clear();
    s.kept = 0;
    s.cfg.active() == cfg.active() && (s.running.is_some() || !s.done.is_empty())
}

/// How many blocks the last run kept as spoken, for the stage trace.
pub fn kept() -> usize {
    shared().0.locked().kept
}

/// The block's prepared outcome, waiting while its request runs; `None`: not asked yet.
fn ready(block: &str, until: Instant) -> Option<Result<Outcome, String>> {
    let (state, changed) = shared();
    let mut s = state.locked();
    while s.running.as_deref() == Some(block) {
        let Some(left) = until.checked_duration_since(Instant::now()) else {
            return Some(Err("refinement request timed out".into()));
        };
        s = changed
            .wait_timeout(s, left)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    s.done.get(block).cloned().map(Ok)
}

/// Refine `text` block by block, prepared ones taken as they are. A rejected or failed block
/// keeps its spoken text; only when no block could be refined is the whole run rejected or failed.
pub fn refine(
    ctx: &ModuleContext,
    cfg: &Config,
    text: &str,
    until: Instant,
) -> Result<Outcome, String> {
    let blocks = blocks(text.trim());
    let (mut out, mut proposals) = (String::new(), Vec::new());
    let (mut accepted, mut kept) = (false, 0);
    let (mut rejected, mut failed, mut skipped) = (None, None, "");
    for block in &blocks {
        let input = block.trim();
        let outcome = ready(input, until).unwrap_or_else(|| run(ctx, cfg, input, until));
        match outcome {
            Ok(Outcome::Accepted(o)) => {
                accepted = true;
                out.push_str(&o);
            }
            other => {
                out.push_str(input);
                match other {
                    Ok(Outcome::Rejected { output, reason }) => {
                        kept += 1;
                        rejected = Some(reason);
                        proposals.push(output);
                    }
                    Ok(Outcome::Skipped(why)) => skipped = why,
                    Err(e) => {
                        kept += 1;
                        log::warn!("refinement: {e}");
                        failed.get_or_insert(e);
                    }
                    Ok(Outcome::Accepted(_)) => {}
                }
            }
        }
        out.push_str(&block[block.trim_end().len()..]);
    }
    shared().0.locked().kept = kept;
    if accepted {
        if kept > 0 {
            let all = blocks.len();
            log::info!("refinement: {kept} of {all} blocks kept as spoken");
        }
        return Ok(Outcome::Accepted(out));
    }
    match (rejected, failed) {
        (Some(reason), _) => Ok(Outcome::Rejected {
            output: proposals.join(" "),
            reason,
        }),
        (None, Some(e)) => Err(e),
        (None, None) => Ok(Outcome::Skipped(skipped)),
    }
}

#[cfg(test)]
mod tests {
    use super::super::server::tests::{fake_server, set_override, SERIAL};
    use super::super::Refinement;
    use super::*;
    use crate::core::events::{Event, EventBus};
    use crate::core::pipeline::{PipelineState, TextStages};
    use crate::core::settings::{Settings, SettingsStore};
    use crate::modules::{Module, Registry};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// A sentence of over 200 characters, so one block; "ähm" shows that it was refined.
    fn long(word: &str) -> String {
        format!("Also ähm wir haben gestern lange über den Plan für das Projekt {word} gesprochen und dabei entschieden, dass wir die Termine für die nächsten Wochen noch einmal gemeinsam ansehen und danach allen im Team eine kurze Übersicht schicken.")
    }

    fn refined(text: &str) -> String {
        text.replace("ähm ", "")
    }

    fn three() -> String {
        [long("Alpha"), long("Beta"), long("Gamma")].join(" ")
    }

    fn ctx() -> ModuleContext {
        let mut s = Settings::default();
        let on = json!({"enabled": true, "deadline_ms": 3000});
        s.modules.insert("refinement".into(), on);
        ModuleContext {
            app: None,
            settings: Arc::new(SettingsStore::in_memory(s)),
            bus: Arc::new(EventBus::default()),
            data_dir: std::env::temp_dir(),
        }
    }

    fn echo(delay_ms: u64) -> Arc<AtomicUsize> {
        clear();
        let (conn, hits) = fake_server(Duration::from_millis(delay_ms), "*echo*");
        set_override(Some(conn));
        hits
    }

    fn settled(blocks: usize) {
        for _ in 0..1000 {
            if shared().0.locked().done.len() == blocks {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("blocks not refined ahead");
    }

    fn count(hits: &AtomicUsize) -> usize {
        hits.load(Ordering::SeqCst)
    }

    #[test]
    fn blocks_are_sentences_and_lose_nothing() {
        let text = three();
        let got = blocks(&text);
        assert_eq!(got.len(), 3);
        assert_eq!(got.concat(), text);
        assert_eq!(got[0], format!("{} ", long("Alpha")));
        // No end of sentence: one block.
        let endless = "und dann noch etwas ".repeat(30);
        assert_eq!(blocks(&endless), [endless.as_str()]);
        assert_eq!(blocks(""), [""]);
        // Short sentences group until a block is full.
        let short = "Das ist ein Satz.  Noch einer folgt. ".repeat(12);
        let got = blocks(short.trim());
        assert_eq!(got.concat(), short.trim());
        assert!(
            got[0].chars().count() >= BLOCK_CHARS && got.len() == 3,
            "{got:?}"
        );
        // Numbers and abbreviations do not end a sentence.
        let full = "a".repeat(BLOCK_CHARS);
        for part in [
            "am 26. November",
            "z. B. Montag",
            "Version 2.4 kommt",
            "z.B. Berlin",
        ] {
            let text = format!("{full} {part}");
            assert_eq!(blocks(&text).len(), 1, "{part}");
        }
        for end in ["fertig.", "fertig?", "fertig!", "\"fertig.\""] {
            let text = format!("{full} {end} Dann weiter");
            assert_eq!(blocks(&text).len(), 2, "{end}");
        }
    }

    #[test]
    fn no_block_ends_before_a_take_back() {
        let first = long("Alpha");
        for back in [
            "Nein warte, am Freitag.",
            "No wait, on Friday.",
            "Nee. Warte, Freitag.",
        ] {
            let text = format!("{first} {back} {}", long("Beta"));
            let got = blocks(&text);
            assert_eq!(got.concat(), text);
            assert!(got[0].contains(back), "{got:?}");
        }
    }

    #[test]
    fn without_prepare_one_request_for_the_whole_text() {
        let _g = SERIAL.locked();
        let hits = echo(0);
        let c = ctx();
        let text = three();
        assert_eq!(Refinement.transform_text(&c, &text), Ok(refined(&text)));
        assert_eq!(count(&hits), 1);
        // A rewrite preset needs the whole text: nothing is prepared.
        let mut cfg = super::super::config(&c);
        cfg.presets.push(super::super::presets::Preset {
            id: "sum".into(),
            kind: Kind::Rewrite,
            ..Default::default()
        });
        cfg.preset = "sum".into();
        prepare(&c, cfg, &text);
        assert!(shared().0.locked().queue.is_empty() && count(&hits) == 1);
        set_override(None);
    }

    #[test]
    fn prepared_blocks_are_not_asked_again_and_the_last_sentence_waits() {
        let _g = SERIAL.locked();
        let hits = echo(0);
        let c = ctx();
        let text = three();
        // The text so far grows chunk by chunk.
        Refinement.prepare(&c, &long("Alpha"));
        assert_eq!(count(&hits), 0, "one sentence: it may still be taken back");
        Refinement.prepare(&c, &format!("{} {}", long("Alpha"), long("Beta")));
        settled(1);
        Refinement.prepare(&c, &text);
        settled(2);
        assert_eq!(count(&hits), 2, "each block once, the last one held back");
        assert_eq!(Refinement.transform_text(&c, &text), Ok(refined(&text)));
        assert_eq!(count(&hits), 3, "only the rest");
        // Consumed: the same text again goes as a whole.
        assert_eq!(Refinement.transform_text(&c, &text), Ok(refined(&text)));
        assert_eq!(count(&hits), 4);
        set_override(None);
    }

    #[test]
    fn a_block_still_running_at_release_is_awaited_not_asked_twice() {
        let _g = SERIAL.locked();
        let hits = echo(300);
        let c = ctx();
        let text = three();
        Refinement.prepare(&c, &text);
        for _ in 0..400 {
            if count(&hits) == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // One block runs, one waits: the running one is awaited, the waiting one asked here.
        assert_eq!(Refinement.transform_text(&c, &text), Ok(refined(&text)));
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(count(&hits), 3);
        set_override(None);
    }

    #[test]
    fn a_rejected_block_keeps_its_spoken_text_and_the_others_stay_refined() {
        let _g = SERIAL.locked();
        echo(0);
        let c = ctx();
        let text = [long("Alpha"), long("Zebra"), long("Gamma")].join(" ");
        Refinement.prepare(&c, &text);
        settled(2);
        let want = [
            refined(&long("Alpha")),
            long("Zebra"),
            refined(&long("Gamma")),
        ]
        .join(" ");
        assert_eq!(Refinement.transform_text(&c, &text), Ok(want));
        assert!(Refinement
            .stage_detail(&c)
            .unwrap()
            .ends_with(", blocks kept as spoken: 1"));
        // All rejected: reported as such, like one request.
        let all = [long("Zebra"), long("Zebra zwei")].join(" ");
        Refinement.prepare(&c, &all);
        settled(1);
        let e = Refinement.transform_text(&c, &all).unwrap_err();
        assert!(e.starts_with("rejected: result much shorter"), "{e}");
        set_override(None);
    }

    #[test]
    fn a_new_take_or_another_preset_voids_what_was_prepared() {
        let _g = SERIAL.locked();
        let hits = echo(0);
        let c = ctx();
        let text = three();
        for state in [PipelineState::Recording, PipelineState::Idle] {
            Refinement.prepare(&c, &text);
            settled(2);
            Refinement.on_event(&c, &Event::StateChanged { state });
            let before = count(&hits);
            assert_eq!(Refinement.transform_text(&c, &text), Ok(refined(&text)));
            assert_eq!(count(&hits), before + 1, "{state:?}");
        }
        // Release does not clear it.
        Refinement.prepare(&c, &text);
        settled(2);
        let state = PipelineState::Transcribing;
        Refinement.on_event(&c, &Event::StateChanged { state });
        assert_eq!(shared().0.locked().done.len(), 2);
        // Another preset: its prompt did not make these.
        let pick = json!({"id": "copy_words"});
        Refinement.command(&c, "select", pick).unwrap();
        let before = count(&hits);
        assert_eq!(Refinement.transform_text(&c, &text), Ok(refined(&text)));
        assert_eq!(count(&hits), before + 1);
        set_override(None);
    }

    /// Through the registry: preparing is not a stage run, so the real one is neither skipped as
    /// busy nor counted as late.
    #[test]
    fn preparing_never_skips_the_real_run() {
        let _g = SERIAL.locked();
        let hits = echo(200);
        let c = ctx();
        let r = Registry::new(vec![Arc::new(Refinement)]);
        r.start(c);
        let text = three();
        let t = std::time::Instant::now();
        r.prepare(&text);
        assert!(t.elapsed() < Duration::from_millis(150), "returns at once");
        let (out, traces) = r.run_traced(&text);
        assert_eq!(traces[0].outcome, "changed", "{traces:?}");
        assert_eq!(out, refined(&text));
        assert_eq!(count(&hits), 3);
        set_override(None);
    }
}
