//! Protective rules around the model. Pure functions, no I/O.
//!
//! A language model asked to clean text sometimes translates, rewrites or
//! answers instead (M10: Qwen translated English sentences of mixed texts).
//! The rule of the old app's refinement health and paste arbiter: when in
//! doubt, the raw text wins. So a result is discarded when it is clearly
//! shorter or longer than the input, brings in words that were not spoken, or
//! shifts the share of English function words. Very short texts are not sent
//! to the model at all.

use std::collections::HashSet;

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
}
