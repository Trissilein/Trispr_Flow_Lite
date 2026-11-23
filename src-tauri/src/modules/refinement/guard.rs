//! Protective rules around the model. Pure functions, no I/O.
//!
//! A language model asked to clean text sometimes translates, rewrites or
//! answers instead (M10: Qwen translated English sentences of mixed texts).
//! The rule of the old app: when in doubt, the raw text wins. A result is
//! discarded when it is clearly shorter or longer than the input, brings in
//! words that were not spoken, or shifts the share of English function words.
//! Very short texts are not sent to the model at all.
//!
//! Those counts miss "lösche nicht die Datenbank" to "lösche die Datenbank", so
//! `meaning` also checks word for word that what carries the sense (negations,
//! numbers, names, nouns) is still there, unless the speaker took it back.

use super::presets::Kind;
use std::collections::{HashMap, HashSet};

/// Below this many words the model is not asked: little to clean, much risk
/// of an answer instead of a copy.
pub const MIN_WORDS: usize = 6;
/// Longer texts do not fit the context and the deadline anyway.
pub const MAX_INPUT_CHARS: usize = 6000;

/// Output words / input words. Cleaning a text full of fillers and
/// self-corrections still keeps over half (M10 text 08: 0.57).
const MIN_RATIO: f32 = 0.45;
const MAX_RATIO: f32 = 1.3;
/// Share of output words that were not in the input. Cleaning only removes
/// words (plus the odd "außerdem"); a translation replaces most of them.
const MAX_NOVEL_SHARE: f32 = 0.2;
/// English function words that may be lost or gained before the language is
/// called changed: more than 15 % of the input's count and more than one word.
/// Catches a single translated sentence in a mixed text, which the novelty
/// share alone misses (M10: "Let's test this mit dem nächsten Playable").
const EN_DRIFT_SHARE: f32 = 0.15;

/// English function words that are not German words ("in", "an", "was" and
/// "will" are left out on purpose).
const EN_WORDS: &[&str] = &[
    "the", "and", "to", "of", "is", "are", "we", "this", "that", "it", "for", "with", "be", "you",
    "should", "could", "would", "let's", "let", "me", "my", "your", "now", "which", "if", "does",
    "do", "not", "within", "can", "have", "has", "what", "there", "they", "our", "from", "by",
    "but", "or", "i'm", "it's", "don't", "that's",
];

pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '’'))
        .filter(|w| !w.is_empty())
        .map(|w| w.replace('’', "'").to_lowercase())
        .collect()
}

pub fn word_count(text: &str) -> usize {
    words(text).len()
}

fn en_count(words: &[String]) -> usize {
    words
        .iter()
        .filter(|w| EN_WORDS.contains(&w.as_str()))
        .count()
}

/// Why the model result must not be used, or `Ok` when it may replace the input.
pub fn check(input: &str, output: &str) -> Result<(), &'static str> {
    counts(input, output)?;
    meaning(input, output)?;
    if respelled(&tokens(input), &tokens(output)) {
        return Err("result changes the spelling of a spoken word");
    }
    Ok(())
}

/// The rules that fit the preset: all of them for a clean one, all but the
/// spelling rule for a grammar one, the basic ones for a rewrite.
pub fn check_for(kind: Kind, input: &str, output: &str) -> Result<(), &'static str> {
    match kind {
        Kind::Clean => check(input, output),
        // A grammar fix swaps a word for a look-alike (das, dass): not `respelled`.
        Kind::Grammar => counts(input, output).and_then(|()| meaning(input, output)),
        Kind::Rewrite => sane(input, output),
    }
}

/// Words below which the model is not asked. A rewrite may work on little
/// ("write an email to Jan" is a fine dictation for a prompt preset).
pub fn min_words(kind: Kind) -> usize {
    match kind {
        Kind::Clean | Kind::Grammar => MIN_WORDS,
        Kind::Rewrite => 3,
    }
}

/// A rewrite may change everything, so only what is never a result is caught:
/// nothing, the model's thoughts, a chat reply to the speaker, a runaway text.
/// Language, negations, numbers and names are NOT checked: a summary drops
/// most of them by design.
pub fn sane(input: &str, output: &str) -> Result<(), &'static str> {
    let (wi, wo) = (words(input), words(output));
    if wo.is_empty() {
        return Err("empty result");
    }
    if output.contains("<think>") || output.contains("</think>") {
        return Err("result contains the model's reasoning");
    }
    if chatty(&wi, &wo) {
        return Err("model replied to the speaker instead of editing");
    }
    if wo.len() > MAX_REWRITE_BASE + MAX_REWRITE_FACTOR * wi.len() {
        return Err("result far longer than the input");
    }
    if loops(&wo) {
        return Err("result repeats itself");
    }
    Ok(())
}

/// Output words allowed: this plus a multiple of the input. A short dictation
/// may grow into a long prompt (about 150 words), a task list into a spec.
const MAX_REWRITE_BASE: usize = 400;
const MAX_REWRITE_FACTOR: usize = 4;

/// Openers of a chat reply ("Sure, here is ...") and sign-offs ("Let me know
/// if ..."), as lower-case words. Only counted when the speaker did not say
/// them: a dictation may well start with "Klar".
const CHAT_OPENERS: &[&str] = &[
    "sure",
    "certainly",
    "of course",
    "here is",
    "here's",
    "here are",
    "i'm sorry",
    "i am sorry",
    "i cannot",
    "i can't",
    "as an ai",
    "natürlich",
    "gerne",
    "selbstverständlich",
    "hier ist",
    "hier sind",
    "entschuldigung",
    "es tut mir leid",
    "ich kann nicht",
    "als ki",
];
const CHAT_CLOSERS: &[&str] = &[
    "let me know if",
    "hope this helps",
    "i hope this helps",
    "feel free to ask",
    "ich hoffe das hilft",
    "sag bescheid",
    "lass mich wissen",
    "melde dich gerne",
];

fn chatty(input: &[String], output: &[String]) -> bool {
    let head = |w: &[String]| w.iter().take(4).cloned().collect::<Vec<_>>().join(" ");
    let (hi, ho) = (head(input), head(output));
    let opens = |h: &str, p: &str| h == p || h.starts_with(&format!("{p} "));
    if CHAT_OPENERS.iter().any(|p| opens(&ho, p) && !opens(&hi, p)) {
        return true;
    }
    let tail = |w: &[String]| w[w.len().saturating_sub(12)..].join(" ");
    let (ti, to) = (tail(input), tail(output));
    CHAT_CLOSERS
        .iter()
        .any(|c| to.contains(c) && !ti.contains(c))
}

/// The same 12 words three times: a model stuck in a loop. Task lists repeat
/// their template, but not for 12 words in a row.
fn loops(words: &[String]) -> bool {
    const SPAN: usize = 12;
    let mut seen: HashMap<&[String], usize> = HashMap::new();
    words.windows(SPAN).any(|w| {
        let n = seen.entry(w).or_default();
        *n += 1;
        *n >= 3
    })
}

/// Length, novelty and language share: the word-count rules.
fn counts(input: &str, output: &str) -> Result<(), &'static str> {
    let (wi, wo) = (words(input), words(output));
    if wo.is_empty() {
        return Err("empty result");
    }
    let ratio = wo.len() as f32 / wi.len().max(1) as f32;
    if ratio < MIN_RATIO {
        return Err("result much shorter than the input");
    }
    if ratio > MAX_RATIO {
        return Err("result much longer than the input");
    }
    let known: HashSet<&str> = wi.iter().map(String::as_str).collect();
    let novel = wo.iter().filter(|w| !known.contains(w.as_str())).count();
    if novel as f32 / wo.len() as f32 > MAX_NOVEL_SHARE {
        return Err("result contains many words that were not spoken");
    }
    let (ei, eo) = (en_count(&wi), en_count(&wo));
    let drift = ei.abs_diff(eo);
    if drift > 1 && drift as f32 > EN_DRIFT_SHARE * ei as f32 {
        return Err("language of the result differs from the input");
    }
    Ok(())
}

/// A token as written, cut to its letters and digits at both ends.
struct Tok {
    core: String,
    lower: String,
    /// First word of a sentence: its capital letter says nothing.
    start: bool,
    comma: bool,
}

fn tokens(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut start = true;
        for chunk in line.split_whitespace() {
            let core = chunk.trim_matches(|c: char| !c.is_alphanumeric());
            if core.is_empty() {
                continue;
            }
            let core = core.replace('’', "'");
            let ordinal = core.chars().all(|c| c.is_ascii_digit());
            let closers = ['"', ')', '”', '“', '\''];
            let ends = chunk.trim_end_matches(closers).ends_with(['.', '!', '?']);
            out.push(Tok {
                lower: core.to_lowercase(),
                core,
                start,
                comma: chunk.ends_with(','),
            });
            start = ends && !ordinal;
        }
    }
    out
}

/// Negation words, merged by meaning: "kein" and "keine" are one.
fn negation(lower: &str) -> Option<&'static str> {
    Some(match lower {
        "nicht" | "not" | "cannot" => "not",
        _ if lower.ends_with("n't") => "not",
        _ if lower.starts_with("kein") => "kein",
        "nie" | "niemals" | "never" => "never",
        "nichts" | "nothing" => "nothing",
        "niemand" | "nobody" => "nobody",
        "ohne" | "without" => "without",
        "nirgends" | "nirgendwo" => "nowhere",
        "weder" | "neither" | "nor" => "neither",
        "nein" | "nee" | "no" => "no",
        "none" => "none",
        _ => return None,
    })
}

/// A word with a digit in it, spelled without separators: 45000, 45.000 and
/// 2,4 / 2.4 are the same number.
fn number(core: &str) -> Option<String> {
    let digit = core.chars().any(|c| c.is_ascii_digit());
    digit.then(|| {
        core.chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
            .to_lowercase()
    })
}

/// Words before a take-back marker that may be dropped with it
/// ("nächste Woche, nein warte, übernächste Woche").
const ZONE_BEFORE: usize = 5;

/// Length of the take-back marker that starts at `i` ("nein warte"), if any.
fn marker_at(toks: &[Tok], i: usize) -> Option<usize> {
    let after_comma = i > 0 && toks[i - 1].comma;
    let next = toks.get(i + 1).map_or("", |t| t.lower.as_str());
    match toks[i].lower.as_str() {
        "nein" | "nee" | "no" if matches!(next, "warte" | "wait" | "moment" | "sorry") => Some(2),
        "nein" | "nee" | "no" if after_comma => Some(1),
        "ich" if after_comma && next == "meine" => Some(2),
        "i" if after_comma && next == "mean" => Some(2),
        _ => None,
    }
}

/// A word the sense depends on, with the keys the output must offer for it.
struct Need {
    keys: Vec<String>,
    why: &'static str,
    /// Inside a take-back: may be dropped.
    free: bool,
}

/// Per token: inside a take-back (the marker and the words before it).
fn free_zones(toks: &[Tok]) -> Vec<bool> {
    let mut free = vec![false; toks.len()];
    for i in 0..toks.len() {
        if let Some(len) = marker_at(toks, i) {
            let to = (i + len).min(toks.len());
            free[i.saturating_sub(ZONE_BEFORE)..to].fill(true);
        }
    }
    free
}

fn needs(toks: &[Tok]) -> Vec<Need> {
    let mut out = Vec::new();
    for (t, free) in toks.iter().zip(free_zones(toks)) {
        let (keys, why) = if let Some(n) = negation(&t.lower) {
            (vec![format!("neg:{n}")], "result drops a negation")
        } else if let Some(n) = number(&t.core) {
            (vec![format!("num:{n}")], "result changes a number")
        } else if t.core.contains('-') {
            // "Jan-Erik" as "Jan Erik" is fine: every part must be there.
            let parts = t.lower.split('-').filter(|p| !p.is_empty());
            (parts.map(String::from).collect(), "result changes a name")
        } else if is_name(t) {
            (vec![t.lower.clone()], "result drops a name or noun")
        } else {
            continue;
        };
        out.push(Need { keys, why, free });
    }
    // Words that must stay claim theirs first: a taken-back twin cannot steal it.
    out.sort_by_key(|n| n.free);
    out
}

/// A capital inside the word (GitHub, API) or at a place where only names and
/// nouns have one.
fn is_name(t: &Tok) -> bool {
    let mut chars = t.core.chars();
    let first = chars.next().is_some_and(char::is_uppercase);
    chars.any(char::is_uppercase)
        || (first && !t.start && t.core != "I" && !t.core.starts_with("I'"))
}

/// Count of each negation kind.
fn negations(toks: &[Tok]) -> HashMap<&'static str, usize> {
    let mut m = HashMap::new();
    for n in toks.iter().filter_map(|t| negation(&t.lower)) {
        *m.entry(n).or_default() += 1;
    }
    m
}

/// "Sie", "Ihnen", ... in the middle of a sentence: the formal address.
fn formal(toks: &[Tok]) -> usize {
    const FORMAL: [&str; 8] = [
        "Sie", "Ihnen", "Ihr", "Ihre", "Ihren", "Ihrem", "Ihrer", "Ihres",
    ];
    toks.iter()
        .filter(|t| !t.start && FORMAL.contains(&t.core.as_str()))
        .count()
}

/// What carries the sense must survive. Counts, not positions: the model may
/// move words, but not lose one, unless the speaker took it back.
fn meaning(input: &str, output: &str) -> Result<(), &'static str> {
    let (ti, to) = (tokens(input), tokens(output));
    let mut have: HashMap<String, usize> = HashMap::new();
    for t in &to {
        let mut keys = vec![t.lower.clone()];
        if let Some(n) = negation(&t.lower) {
            keys.push(format!("neg:{n}"));
        }
        if let Some(n) = number(&t.core) {
            keys.push(format!("num:{n}"));
        }
        keys.extend(
            t.lower
                .split('-')
                .filter(|p| !p.is_empty())
                .map(String::from),
        );
        for k in keys {
            *have.entry(k).or_default() += 1;
        }
    }
    for need in needs(&ti) {
        let there = need
            .keys
            .iter()
            .all(|k| have.get(k).is_some_and(|n| *n > 0));
        if there {
            need.keys
                .iter()
                .for_each(|k| *have.get_mut(k).unwrap() -= 1);
        } else if !need.free {
            return Err(need.why);
        }
    }
    // The other way round: no negation that was not spoken.
    let spoken = negations(&ti);
    if negations(&to)
        .iter()
        .any(|(n, c)| *c > spoken.get(n).copied().unwrap_or(0))
    {
        return Err("result adds a negation");
    }
    // "verlinkt sie" must not become "verlinken Sie".
    if formal(&to) > formal(&ti) {
        return Err("result changes the form of address");
    }
    Ok(())
}

/// A spoken word swapped for a look-alike ("refinen" to "refinieren",
/// "bittere" to "bittre"): a clean preset removes words, it does not correct
/// them, and English words in a German sentence are what such "corrections"
/// hit. Order does not matter: an input word the output lacks next to an output
/// word the input lacks that looks like it is a swap, however far the model
/// moved words around it. A swap for an unlike word ("wollte" to "möchte")
/// stays allowed, see `a_swapped_verb_form_passes_on_purpose`. Numbers and
/// take-backs have their own rules. Hyphenated words are left out here (`meaning`
/// checks their parts; "Jan Erik" for "Jan-Erik" is not a swap).
fn respelled(ti: &[Tok], to: &[Tok]) -> bool {
    // Output words still unclaimed; words that must stay claim theirs first.
    let mut novel: HashMap<&str, usize> = HashMap::new();
    for t in to {
        *novel.entry(&t.lower).or_default() += 1;
    }
    let mut spoken: Vec<_> = ti.iter().zip(free_zones(ti)).collect();
    spoken.sort_by_key(|(_, free)| *free);
    let mut lost = Vec::new();
    for (t, free) in spoken {
        match novel.get_mut(t.lower.as_str()) {
            Some(n) if *n > 0 => *n -= 1,
            _ if !free && number(&t.core).is_none() && !t.lower.contains('-') => {
                lost.push(t.lower.as_str())
            }
            _ => {}
        }
    }
    lost.iter().any(|x| {
        novel
            .iter()
            .any(|(y, n)| *n > 0 && !y.contains('-') && look_alike(x, y))
    })
}

/// Different words within half their length of edits of each other; a
/// hyphen or apostrophe alone ("E-Mail", "gibt's") is spelling, not a new word.
fn look_alike(x: &str, y: &str) -> bool {
    let letters =
        |s: &str| -> Vec<char> { s.chars().filter(|c| !matches!(c, '-' | '\'')).collect() };
    let (x, y) = (letters(x), letters(y));
    if x == y || y.iter().any(char::is_ascii_digit) {
        return false;
    }
    let mut row: Vec<usize> = (0..=y.len()).collect();
    for (i, cx) in x.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cy) in y.iter().enumerate() {
            let next = (prev + usize::from(cx != cy))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[y.len()] * 2 <= x.len().max(y.len())
}

/// Model output as plain text: trimmed, no reasoning block left over.
pub fn tidy(output: &str) -> String {
    let mut s = output.trim();
    if let Some(end) = s.find("</think>") {
        s = s[end + "</think>".len()..].trim();
    }
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const R03: &str = "Wir müssen den Core Loop vereinfachen. The player should understand the goal within the first ten seconds, sonst steigen sie aus. Ich würde die Belohnung früher zeigen und den Call to Action größer machen. Let's test this with the next playable, und dann vergleichen wir die Retention nach dem ersten Tag.";
    const R06: &str = "So, das war der erste Teil. Now let me explain the second part. Die Engine rendert alles in einem Pass, which keeps the frame time low. Auf schwächeren Handys müssen wir allerdings die Auflösung reduzieren. If that does not help, we cut the shadows. Das entscheiden wir aber erst nach dem Performance Test.";
    const R08: &str = "Also ähm ich wollte kurz sagen, dass wir das Update, ähm, nächste Woche, nein warte, übernächste Woche veröffentlichen. Äh, das liegt daran, dass der Build noch nicht durch ist, also, ja, genau. Und dann brauchen wir noch, ähm, den Changelog, nein, die Release Notes, die müssen vorher fertig sein.";

    #[test]
    fn tokens_ignore_punctuation_and_case() {
        assert_eq!(words("Let’s go, Jan-Erik!"), ["let's", "go", "jan", "erik"]);
        assert_eq!(word_count("  \n "), 0);
    }

    #[test]
    fn unchanged_or_only_punctuated_text_passes() {
        assert_eq!(check(R03, R03), Ok(()));
        assert_eq!(check(R06, R06), Ok(()));
        let punct =
            "Ich möchte kurz über den Release Plan sprechen Zuerst brauchen wir den Feature Freeze";
        let fixed = "Ich möchte kurz über den Release Plan sprechen. Zuerst brauchen wir den Feature Freeze.";
        assert_eq!(check(punct, fixed), Ok(()));
    }

    #[test]
    fn cleaning_a_filler_heavy_text_passes() {
        // M10 target for text 08 and the Qwen result with the minimal prompt.
        let clean = "Also ich wollte kurz sagen, dass wir das Update übernächste Woche veröffentlichen, weil der Build noch nicht durch ist. Außerdem müssen vorher noch die Release Notes fertig sein.";
        assert_eq!(check(R08, clean), Ok(()));
        let qwen = "Ich möchte kurz sagen, dass wir das Update übernächste Woche veröffentlichen. Das liegt daran, dass der Build noch nicht durch ist. Und dann brauchen wir noch die Release Notes, die müssen vorher fertig sein.";
        assert_eq!(check(R08, qwen), Ok(()));
    }

    #[test]
    fn translation_of_english_sentences_is_discarded() {
        // Qwen with the old prompt, M10 text 03: translated every English sentence.
        let all = "Wir müssen den Core Loop vereinfachen. Der Spieler sollte das Ziel innerhalb der ersten zehn Sekunden verstehen, sonst steigen sie aus. Ich würde die Belohnung früher zeigen und den Call to Action größer machen. Lassen Sie uns dies mit dem nächsten Playable testen, und dann vergleichen wir die Retention nach dem ersten Tag.";
        assert!(check(R03, all).is_err());
        let all06 = "So, das war der erste Teil. Jetzt erkläre ich den zweiten Teil. Die Engine rendert alles in einem Pass, was die Frame Time niedrig hält. Auf schwächeren Handys müssen wir allerdings die Auflösung reduzieren. Wenn das nicht hilft, schneiden wir die Schatten. Das entscheiden wir aber erst nach dem Performance Test.";
        assert!(check(R06, all06).is_err());
    }

    #[test]
    fn one_translated_phrase_is_discarded() {
        // M10: e-copy-words on Qwen turned "with the next" into "mit dem nächsten".
        let part = R03.replace(
            "Let's test this with the next playable",
            "Let's test this mit dem nächsten Playable",
        );
        assert_eq!(
            check(R03, &part),
            Err("language of the result differs from the input")
        );
    }

    #[test]
    fn german_text_translated_to_english_is_discarded() {
        let de = "Ich möchte kurz über den Release Plan sprechen und danach die Termine für den Rollout festlegen";
        let en = "I would like to talk briefly about the release plan and then set the dates for the rollout";
        assert!(check(de, en).is_err());
    }

    #[test]
    fn length_and_empty_guards() {
        let t = "eins zwei drei vier fünf sechs sieben acht neun zehn";
        assert_eq!(check(t, ""), Err("empty result"));
        assert_eq!(
            check(t, "eins zwei drei"),
            Err("result much shorter than the input")
        );
        let long = format!("{t} eins zwei drei vier fünf sechs sieben acht");
        assert_eq!(check(t, &long), Err("result much longer than the input"));
    }

    #[test]
    fn answering_instead_of_copying_is_discarded() {
        let q = "Kannst du mir bitte erklären wie der Build auf dem Staging Server läuft";
        let a = "Der Build läuft über die Pipeline und wird danach automatisch ausgeliefert";
        assert_eq!(
            check(q, a),
            Err("result contains many words that were not spoken")
        );
    }

    #[test]
    fn tidy_strips_whitespace_and_reasoning() {
        assert_eq!(tidy("  Hallo Welt.\n"), "Hallo Welt.");
        assert_eq!(tidy("<think>\nhm\n</think>\n\nHallo."), "Hallo.");
    }

    #[test]
    fn very_short_texts_are_below_the_minimum() {
        assert!(word_count("Okay, mach das.") < MIN_WORDS);
        assert!(word_count(R03) >= MIN_WORDS);
    }

    const R04: &str = "Das Meeting verschieben wir auf Donnerstag, den 26. November, um 14:30 Uhr. Die Version 2.4 soll am 3. Dezember erscheinen. Wir rechnen mit etwa 1200 neuen Nutzern pro Tag und einem Budget von 45000 Euro für die ersten vier Wochen. Die Ticketnummer dazu ist 5127, bitte verlinkt sie in der Besprechung.";

    #[test]
    fn a_dropped_negation_is_discarded() {
        // Codex review: passes the length, novelty and language rules.
        let said = "Bitte lösche nicht die Produktionsdatenbank heute.";
        let model = "Bitte lösche die Produktionsdatenbank heute.";
        assert_eq!(counts(said, model), Ok(()), "the count rules let it pass");
        assert_eq!(check(said, model), Err("result drops a negation"));
        // English: "not" is also a language word, so the count rules see part of it.
        // `meaning` alone names the reason.
        assert_eq!(
            meaning(
                "Please do not delete the production database today",
                "Please delete the production database today"
            ),
            Err("result drops a negation")
        );
        assert_eq!(
            meaning(
                "We don't ship it without the review today",
                "We ship it with the review today"
            ),
            Err("result drops a negation")
        );
        // Same word in another form is the same negation (the spelling rule
        // below discards the swap itself).
        assert_eq!(
            meaning(
                "Das ist kein Problem heute Morgen",
                "Das ist keine Problem heute Morgen"
            ),
            Ok(())
        );
    }

    #[test]
    fn a_spoken_word_corrected_into_a_look_alike_is_discarded() {
        // R5: Qwen with Minimal turned an English verb with a German ending into German.
        let said = "Wir müssen den Prompt noch refinen, bevor wir ihn morgen ausrollen.";
        let why = Err("result changes the spelling of a spoken word");
        assert_eq!(check(said, &said.replace("refinen", "refinieren")), why);
        let said = "Das war eine bittere Erfahrung für das ganze Team heute.";
        assert_eq!(check(said, &said.replace("bittere", "bittre")), why);
        // at the very end too
        let said = "Hast du die Mail von gestern schon lesen?";
        assert_eq!(check(said, &said.replace("lesen", "gelesen")), why);
        // What stays allowed: fillers out, punctuation, an unlike word, a take-back.
        let filler = "Also ähm wir müssen den Prompt noch refinen bevor wir ihn ausrollen";
        let clean = "Wir müssen den Prompt noch refinen, bevor wir ihn ausrollen.";
        assert_eq!(check(filler, clean), Ok(()));
        let said = "Also ich wollte kurz sagen, dass wir das Update veröffentlichen";
        assert_eq!(
            check(said, &said.replace("Also ich wollte", "Ich möchte")),
            Ok(())
        );
        assert!(look_alike("nächste", "übernächste"), "a take-back is free");
        let said = "Wir veröffentlichen das Update nächste Woche, nein, übernächste Woche, und dann die Notes.";
        let clean = "Wir veröffentlichen das Update übernächste Woche, und dann die Notes.";
        assert_eq!(check(said, clean), Ok(()));
        assert!(!look_alike("2.4", "2,4") && !look_alike("wollte", "möchte"));
        assert!(!look_alike("e-mail", "email") && !look_alike("gibt's", "gibts"));
    }

    /// Real-model run (0.4.0, Minimal-like preset of kind Clean): "gestern" moved in
    /// the same step, so the gap was "den Kollegen" against "Kollegen" and the swap
    /// den -> dem slipped through the sequence walk.
    #[test]
    fn a_respelled_word_is_found_when_words_moved_around_it() {
        let why = Err("result changes the spelling of a spoken word");
        let g2 = "Ich habe gestern den Kollegen das neue Ticket gegeben und wegen dem Bild konnten wir nicht früher anfangen.";
        let model = g2.replace("gestern den Kollegen", "dem Kollegen gestern");
        assert_eq!(check_for(Kind::Clean, g2, &model), why);
        assert_eq!(check_for(Kind::Grammar, g2, &model), Ok(()), "grammar may");
        // an English word in a German sentence, the model also moves "noch"
        let en = "Wir müssen den Prompt refinen, bevor wir ihn noch morgen ausrollen.";
        let model = "Wir müssen den Prompt noch refinieren, bevor wir ihn morgen ausrollen.";
        assert_eq!(check_for(Kind::Clean, en, model), why);
        // dropped and inserted words around the swap
        let model = "Wir müssen jetzt den Prompt refinieren, bevor wir ihn ausrollen.";
        assert_eq!(check_for(Kind::Clean, en, model), why);
        // what must pass: words moved, fillers out, a take-back resolved
        let moved = g2.replace("gestern den Kollegen", "den Kollegen gestern");
        assert_eq!(check_for(Kind::Clean, g2, &moved), Ok(()));
        let en_moved = "Wir müssen den Prompt noch refinen, bevor wir ihn morgen ausrollen.";
        assert_eq!(check_for(Kind::Clean, en, en_moved), Ok(()));
        let filler = "Also ähm wir müssen den Prompt refinen, bevor wir ihn noch morgen ausrollen.";
        assert_eq!(check_for(Kind::Clean, filler, en_moved), Ok(()));
        let said = "Wir veröffentlichen das Update nächste Woche, nein warte, übernächste Woche, und dann die Notes.";
        let clean = "Wir veröffentlichen übernächste Woche das Update, und dann die Notes.";
        assert_eq!(check_for(Kind::Clean, said, clean), Ok(()));
    }

    /// A grammar preset corrects words (das, dass); a copy edit may not respell
    /// one. Both still discard a translation and a lost negation.
    #[test]
    fn a_grammar_preset_may_correct_a_word_a_copy_edit_may_not() {
        let said = "Ich glaube das wir das Update morgen veröffentlichen sollten wirklich";
        let fixed = "Ich glaube, dass wir das Update morgen veröffentlichen sollten, wirklich.";
        let why = Err("result changes the spelling of a spoken word");
        assert_eq!(check(said, fixed), why, "the rule as it was");
        assert_eq!(check_for(Kind::Clean, said, fixed), why);
        assert_eq!(check_for(Kind::Grammar, said, fixed), Ok(()));
        // An English word in a German sentence: only the copy edit keeps it as spoken.
        let en = "Wir müssen den Prompt noch refinen, bevor wir ihn morgen ausrollen.";
        let wrong = en.replace("refinen", "refinieren");
        assert_eq!(check_for(Kind::Clean, en, &wrong), why);
        assert_eq!(check_for(Kind::Grammar, en, &wrong), Ok(()));
        // What stays caught under grammar: translation, a dropped negation.
        let de = "Ich möchte kurz über den Release Plan sprechen und danach die Termine für den Rollout festlegen";
        let tr = "I would like to talk briefly about the release plan and then set the dates for the rollout";
        assert!(check_for(Kind::Grammar, de, tr).is_err());
        let neg = "Bitte lösche die Datenbank nicht heute Abend noch";
        assert!(check_for(
            Kind::Grammar,
            neg,
            "Bitte lösche die Datenbank heute Abend noch"
        )
        .is_err());
        assert_eq!(min_words(Kind::Grammar), MIN_WORDS);
    }

    #[test]
    fn a_new_negation_is_discarded() {
        let said = "Bitte lösche die Produktionsdatenbank heute Abend noch";
        assert_eq!(
            check(
                said,
                "Bitte lösche nicht die Produktionsdatenbank heute Abend noch"
            ),
            Err("result adds a negation")
        );
    }

    #[test]
    fn a_changed_number_is_discarded_but_a_separator_is_not() {
        assert_eq!(check(R04, R04), Ok(()));
        let sep = R04.replace("45000", "45.000").replace("1200", "1.200");
        assert_eq!(
            check(R04, &sep),
            Ok(()),
            "thousands separator is formatting"
        );
        let time = R04.replace("14:30", "14.30").replace("2.4", "2,4");
        assert_eq!(check(R04, &time), Ok(()));
        for (from, to) in [
            ("45000", "54000"),
            ("5127", "5172"),
            ("14:30", "13:30"),
            ("2.4", "2.5"),
        ] {
            assert_eq!(
                check(R04, &R04.replace(from, to)),
                Err("result changes a number"),
                "{from}"
            );
        }
        assert_eq!(
            check(R04, &R04.replace("1200 neuen", "neuen")),
            Err("result drops a name or noun").or(Err("result changes a number"))
        );
    }

    #[test]
    fn names_nouns_and_identifiers_must_stay() {
        let said =
            "Bitte schickt die Unterlagen an Lukas Hänsel und an Jan-Erik in Bremen heute noch";
        assert_eq!(check(said, said), Ok(()));
        // sentence start and fillers may go
        assert_eq!(check("Also ähm bitte schickt die Unterlagen an Lukas Hänsel und an Jan-Erik in Bremen heute noch", said), Ok(()));
        assert_eq!(
            check(said, &said.replace("Bremen ", "")),
            Err("result drops a name or noun")
        );
        assert_eq!(
            check(said, &said.replace("Hänsel", "Köhler")),
            Err("result drops a name or noun")
        );
        assert_eq!(
            check(said, &said.replace("Jan-Erik", "Jan Erik")),
            Ok(()),
            "same parts"
        );
        assert_eq!(
            check(said, &said.replace("Jan-Erik", "Jan")),
            Err("result changes a name")
        );
        let id = "Der Fehler steckt im GitHub Workflow und nicht im Code";
        assert_eq!(
            check(id, "Der Fehler steckt im Workflow und nicht im Code"),
            Err("result drops a name or noun")
        );
    }

    #[test]
    fn taking_back_a_phrase_may_drop_it() {
        // M10 text 08: "nächste Woche, nein warte, übernächste Woche".
        let said = "Wir veröffentlichen das Update nächste Woche, nein warte, übernächste Woche, und das Meeting um 14 Uhr, nein, um 15 Uhr dazu.";
        let clean =
            "Wir veröffentlichen das Update übernächste Woche, und das Meeting um 15 Uhr dazu.";
        assert_eq!(check(said, clean), Ok(()));
        // ... but only there: the second Woche and the unrelated name stay required.
        let lost = "Wir veröffentlichen das Update, und das Meeting um 15 Uhr dazu.";
        assert_eq!(check(said, lost), Err("result drops a name or noun"));
        // a negation outside the take-back is still protected
        let said = "Das schicken wir nicht heute, sondern morgen. Am Montag, nein warte, am Dienstag treffen wir uns.";
        let model = "Das schicken wir heute, sondern morgen. Am Dienstag treffen wir uns.";
        assert_eq!(check(said, model), Err("result drops a negation"));
    }

    #[test]
    fn a_change_of_address_is_discarded() {
        // M10 text 04: "bitte verlinkt sie" is "please link it", not "please link, formal".
        let model = R04.replace("verlinkt sie", "verlinken Sie");
        assert_eq!(counts(R04, &model), Ok(()), "the count rules let it pass");
        assert_eq!(
            check(R04, &model),
            Err("result changes the form of address")
        );
        // Sie that was spoken as Sie stays fine, at the start of a sentence too.
        let said = "Bitte melden Sie sich morgen früh bei uns. Sie bekommen dann den Zugang";
        assert_eq!(check(said, said), Ok(()));
    }

    /// The model answers of the M10 dry run (`spikes/m10`, not in git) against
    /// the count rules alone and against all rules. Prints one line per answer
    /// that one of them discards. `TFL_M10_DIR` overrides the folder.
    #[test]
    #[ignore = "reads spikes/m10, which is not in git; run by hand"]
    fn m10_answers_before_and_after() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../");
        let spikes = std::env::var("TFL_M10_DIR").unwrap_or_else(|_| format!("{root}spikes/m10"));
        let refs = format!("{root}tools/measure/dictations/ref/");
        let mut rows = std::fs::read_dir(&spikes)
            .expect("spikes/m10")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".txt") && n.as_bytes()[0].is_ascii_digit())
            .collect::<Vec<_>>();
        rows.sort();
        let (mut old_ok, mut new_ok) = (0, 0);
        // text x (model, prompt): "ok" both accept, "NEW" only the count rules
        // accept, "x" the count rules already discard.
        let mut grid: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for name in &rows {
            let input = std::fs::read_to_string(format!("{refs}{}.txt", &name[..2])).unwrap();
            let output = tidy(&std::fs::read_to_string(format!("{spikes}/{name}")).unwrap());
            let (old, new) = (counts(&input, &output), check(&input, &output));
            old_ok += old.is_ok() as u32;
            new_ok += new.is_ok() as u32;
            let cell = match (&old, &new) {
                (Ok(()), Ok(())) => "ok",
                (Ok(()), Err(_)) => "NEW",
                _ => "x",
            };
            let part: Vec<&str> = name.split('.').collect();
            let col = format!("{}-{}", &part[1][..4], &part[part.len() - 2][..1]);
            grid.entry(name[..2].to_string())
                .or_default()
                .push(format!("{col}={cell}"));
            if old != new {
                println!(
                    "{name}: before {old:?}, after {new:?}
    {output}"
                );
            }
        }
        for (text, cells) in &grid {
            println!("{text}: {}", cells.join(" "));
        }
        println!(
            "answers {}, accepted before {old_ok}, after {new_ok}",
            rows.len()
        );
    }

    // ---- rewrite presets: only the basic rules ----

    const SUMMARY_08: &str = "- Das Update erscheint übernächste Woche, weil der Build noch nicht durch ist.\n- Die Release Notes müssen vorher fertig sein.";

    #[test]
    fn a_summary_breaks_the_clean_rules_but_passes_the_basic_ones() {
        // The reason for two kinds: a summary of M10 text 08 fails the clean rules.
        assert!(
            check(R08, SUMMARY_08).is_err(),
            "clean rules would discard it"
        );
        assert_eq!(
            check_for(Kind::Clean, R08, SUMMARY_08),
            check(R08, SUMMARY_08)
        );
        assert_eq!(check_for(Kind::Rewrite, R08, SUMMARY_08), Ok(()));
        assert_eq!(sane(R03, R03), Ok(()), "unchanged text is fine too");
    }

    #[test]
    fn a_rewrite_may_translate_drop_negations_numbers_and_names() {
        // Each of these is a reason to discard a clean result; for a rewrite it is the job.
        let en = "- We must simplify the core loop.\n- Show the reward earlier.";
        assert!(check(R03, en).is_err());
        assert_eq!(sane(R03, en), Ok(()));
        let said =
            "Bitte lösche nicht die Produktionsdatenbank von Lukas Hänsel heute um 14:30 Uhr";
        let short = "- Produktionsdatenbank löschen";
        assert!(check(said, short).is_err());
        assert_eq!(sane(said, short), Ok(()));
        // a language model prompt grows a short dictation into a long text
        let prompt = format!(
            "You are a helpful assistant. {}",
            (1..=12)
                .map(|n| format!("Step {n}: write a clear, friendly email to Jan about part {n} of the release plan."))
                .collect::<Vec<_>>()
                .join(" ")
        );
        assert!(prompt.split_whitespace().count() > 100);
        assert_eq!(sane("Schreib eine Mail an Jan", &prompt), Ok(()));
    }

    #[test]
    fn nonsense_is_discarded_for_a_rewrite_too() {
        assert_eq!(sane(R03, ""), Err("empty result"));
        assert_eq!(sane(R03, " \n - "), Err("empty result"));
        assert_eq!(
            sane(R03, "<think>\nhm"),
            Err("result contains the model's reasoning")
        );
        for chat in [
            "Sure! Here is a summary:\n- Core loop",
            "Certainly, the bullet points are: - Core loop",
            "Hier ist die Zusammenfassung:\n- Core Loop vereinfachen",
            "Natürlich! - Core Loop vereinfachen",
            "I'm sorry, I cannot help with that.",
            "Ich kann nicht sagen, was du meinst.",
            "- Core Loop vereinfachen\nLet me know if you want more detail.",
            "- Core Loop vereinfachen\nIch hoffe, das hilft. Sag Bescheid, wenn du mehr brauchst.",
        ] {
            assert_eq!(
                sane(R03, chat),
                Err("model replied to the speaker instead of editing"),
                "{chat}"
            );
        }
        // what the speaker said is not a chat reply
        let said =
            "Klar, wir machen das so wie besprochen und schicken die Unterlagen morgen früh raus";
        assert_eq!(
            sane(said, "Klar, wir schicken die Unterlagen morgen früh."),
            Ok(())
        );
        assert_eq!(
            sane(
                "Hier ist der Plan für morgen früh",
                "Hier ist der Plan für morgen früh."
            ),
            Ok(())
        );
        let long = "wort ".repeat(MAX_REWRITE_BASE + MAX_REWRITE_FACTOR * 10 + 1);
        assert_eq!(
            sane(
                "eins zwei drei vier fünf sechs sieben acht neun zehn",
                &long
            ),
            Err("result far longer than the input")
        );
        let looped =
            "Der Build ist noch nicht durch, deshalb warten wir mit dem Update bis nächste Woche. "
                .repeat(4);
        assert_eq!(sane(R08, &looped), Err("result repeats itself"));
        // a task list repeats its template, but never 12 words in a row
        let tasks = "- Release Notes schreiben, Owner: unknown, Due: unknown, Notes: none\n- Changelog prüfen, Owner: unknown, Due: unknown, Notes: none\n- Update veröffentlichen, Owner: unknown, Due: unknown, Notes: none";
        assert_eq!(sane(R08, tasks), Ok(()));
    }

    #[test]
    fn a_swapped_verb_form_passes_on_purpose() {
        // Known limit. A rule that keeps modal verbs (wollte, möchte, soll, kann ...) in their
        // form would catch "wollte" -> "möchte", but it also discards all 5 Qwen answers to
        // M10 text 08, which say "möchte" and are otherwise good (accepted 68 -> 63 in
        // `m10_answers_before_and_after`). The sample test shows such a change as chips instead.
        let said = "Also ich wollte kurz sagen, dass wir das Update veröffentlichen";
        let model = "Ich möchte kurz sagen, dass wir das Update veröffentlichen";
        assert_eq!(check(said, model), Ok(()));
    }

    #[test]
    fn the_minimum_length_depends_on_the_kind() {
        assert_eq!(min_words(Kind::Clean), MIN_WORDS);
        assert!(min_words(Kind::Rewrite) < MIN_WORDS);
        assert!(word_count("Schreib eine Mail an Jan") >= min_words(Kind::Rewrite));
    }

    #[test]
    fn a_reason_never_carries_the_dictated_text() {
        // The reasons are static strings (the type says so); here the proof by output.
        let secret = "Zebrafinkenquartett";
        let input =
            format!("Wir treffen {secret} nicht heute sondern morgen in Bremen wegen dem Budget");
        let doubled = format!("{secret} {secret}");
        for kind in [Kind::Clean, Kind::Rewrite] {
            for output in [
                "",
                "I cannot help with that, sorry.",
                &doubled,
                &"x ".repeat(3000),
            ] {
                if let Err(why) = check_for(kind, &input, output) {
                    assert!(
                        !why.to_lowercase().contains(&secret.to_lowercase()),
                        "{why}"
                    );
                    assert!(why.len() < 80, "{why}");
                }
            }
        }
    }
}
