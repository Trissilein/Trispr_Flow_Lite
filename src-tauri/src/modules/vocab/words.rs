//! Pure text logic: the Whisper prompt and the correction pass. No settings,
//! no Win32, so all of it is tested here.

use serde::{Deserialize, Serialize};

/// Whisper takes at most 224 prompt tokens (half its 448-token text context)
/// and whisper.cpp keeps only the LAST ones of a longer prompt. Our count is
/// an estimate, so we stop at 200.
const PROMPT_TOKENS: usize = 200;
/// Longest rule key: longer is not a word or phrase correction.
pub const MAX_KEY_CHARS: usize = 128;

/// One correction: `from` as Whisper writes it, `to` as it should be.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub from: String,
    pub to: String,
}

/// Collapse all whitespace, so a term can never break the request body.
pub fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Upper estimate of the tokens of one term plus its ", ". Whisper's byte
/// BPE gives a common word one token; rare names and umlauts split into
/// pieces of about three bytes.
fn est_tokens(term: &str) -> usize {
    term.len().div_ceil(3) + 1
}

/// Whisper prompt from the terms. Ranking: targets of a correction first
/// (Whisper got them wrong before), then the other terms newest first. Terms
/// that do not fit are skipped, a shorter one further down may still fit.
/// Format: "Term, Term, Term." with the most important term LAST, because
/// whisper.cpp keeps the end of an overlong prompt and the end sits next to
/// the audio. The closing period makes the dictation start a new sentence.
pub fn prompt(terms: &[String], targets: &[&str]) -> Option<String> {
    let mut ranked: Vec<String> = terms
        .iter()
        .rev()
        .map(|t| clean(t))
        .filter(|t| !t.is_empty())
        .collect();
    ranked.sort_by_key(|t| !targets.iter().any(|x| same(x, t)));
    let (mut used, mut picked) = (0, Vec::<String>::new());
    for t in ranked {
        let cost = est_tokens(&t);
        if used + cost > PROMPT_TOKENS || picked.iter().any(|p| same(p, &t)) {
            continue;
        }
        used += cost;
        picked.push(t);
    }
    if picked.is_empty() {
        return None;
    }
    picked.reverse();
    Some(format!("{}.", picked.join(", ")))
}

/// One char lowercased; keeps char positions stable (a char whose lowercase
/// is several chars stays as it is).
fn lower(c: char) -> char {
    let mut l = c.to_lowercase();
    match (l.next(), l.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}

/// Replace whole words and phrases, case-insensitive, in one pass: the
/// longest key wins at a position, a replacement is never matched again, and
/// a key never matches inside a longer word ("Kodex" leaves "Kodexe"). A
/// lowercase replacement at a capitalised position (sentence start) is
/// capitalised.
pub fn apply(text: &str, rules: &[Rule]) -> String {
    let mut keys: Vec<(Vec<char>, &str)> = rules
        .iter()
        .filter(|r| !r.from.is_empty() && r.from.chars().count() <= MAX_KEY_CHARS)
        .map(|r| (r.from.chars().map(lower).collect(), r.to.as_str()))
        .collect();
    if keys.is_empty() || text.is_empty() {
        return text.to_string();
    }
    keys.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    let chars: Vec<char> = text.chars().collect();
    let low: Vec<char> = chars.iter().copied().map(lower).collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let starts = i == 0 || !chars[i - 1].is_alphanumeric();
        let hit = starts
            .then(|| {
                keys.iter().find(|(k, _)| {
                    low[i..].starts_with(k)
                        && chars.get(i + k.len()).is_none_or(|c| !c.is_alphanumeric())
                })
            })
            .flatten();
        let Some((key, to)) = hit else {
            out.push(chars[i]);
            i += 1;
            continue;
        };
        let mut rest = to.chars();
        match rest.next() {
            Some(f) if chars[i].is_uppercase() && f.is_lowercase() => {
                out.extend(f.to_uppercase());
                out.extend(rest);
            }
            _ => out.push_str(to),
        }
        i += key.len();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(pairs: &[(&str, &str)]) -> Vec<Rule> {
        pairs
            .iter()
            .map(|(f, t)| Rule {
                from: f.to_string(),
                to: t.to_string(),
            })
            .collect()
    }

    fn terms(t: &[&str]) -> Vec<String> {
        t.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn prompt_none_without_terms_and_cleans_whitespace() {
        assert_eq!(prompt(&[], &[]), None);
        assert_eq!(prompt(&terms(&["  ", "\n"]), &[]), None);
        assert_eq!(
            prompt(&terms(&["Mem\nPalace", "Codex"]), &[]).as_deref(),
            Some("Mem Palace, Codex."),
            "newest term (Codex) is most important: last"
        );
    }

    #[test]
    fn prompt_puts_correction_targets_last_and_drops_duplicates() {
        let p = prompt(
            &terms(&["WhatsUp", "Gemma", "gemma", "Trispr"]),
            &["WhatsUp"],
        );
        assert_eq!(p.as_deref(), Some("gemma, Trispr, WhatsUp."));
    }

    #[test]
    fn prompt_never_exceeds_the_token_budget_and_keeps_the_best() {
        let many: Vec<String> = (0..500).map(|n| format!("Fachbegriff{n}")).collect();
        let p = prompt(&many, &["Fachbegriff3"]).unwrap();
        let est: usize = p.trim_end_matches('.').split(", ").map(est_tokens).sum();
        assert!(est <= PROMPT_TOKENS, "{est}");
        assert!(p.ends_with("Fachbegriff3."), "target kept and last");
        assert!(p.contains("Fachbegriff499"), "newest kept");
        assert!(!p.contains("Fachbegriff0,"), "oldest dropped");
        // A term too long for what is left is skipped, a short one still fits.
        let mut t = many.clone();
        t.push("x".repeat(700));
        t.push("Kurz".into());
        assert!(prompt(&t, &[]).unwrap().ends_with("Kurz."));
    }

    #[test]
    fn whole_words_only() {
        let r = rules(&[("Kodex", "Codex"), ("can", "CAN")]);
        assert_eq!(
            apply("Kodex, Kodexe und Kodex.", &r),
            "Codex, Kodexe und Codex."
        );
        assert_eq!(
            apply("Americans can scan", &r),
            "Americans CAN scan",
            "no match inside a word"
        );
    }

    #[test]
    fn case_insensitive_and_sentence_start() {
        let r = rules(&[("whats app", "WhatsUp"), ("gamma", "gemma")]);
        assert_eq!(
            apply("Öffne WhatsApp. Whats App und whats app", &rules(&[])),
            "Öffne WhatsApp. Whats App und whats app"
        );
        assert_eq!(apply("Whats App und whats app", &r), "WhatsUp und WhatsUp");
        assert_eq!(
            apply("Gamma läuft, gamma auch", &r),
            "Gemma läuft, gemma auch"
        );
    }

    #[test]
    fn umlauts_are_letters() {
        let r = rules(&[("fur", "für"), ("Gruse", "Grüße"), ("Muller", "Müller")]);
        assert_eq!(
            apply("Danke fur die Furche, Gruse an Muller und Müllers", &r),
            "Danke für die Furche, Grüße an Müller und Müllers"
        );
        // A key with an umlaut, and a word that only differs after the umlaut.
        let r = rules(&[("Schröder", "Schroeder")]);
        assert_eq!(
            apply("SCHRÖDER, Schröders und Schröder!", &r),
            "Schroeder, Schröders und Schroeder!"
        );
    }

    #[test]
    fn longest_wins_and_no_rematch() {
        let r = rules(&[
            ("Palace", "Palast"),
            ("Mem Palace", "MemPalace"),
            ("Codex", "Kodex"),
            ("Kodex", "Codex"),
        ]);
        assert_eq!(apply("Mem Palace und Palace", &r), "MemPalace und Palast");
        assert_eq!(
            apply("Codex Kodex", &r),
            "Kodex Codex",
            "one pass, no ping-pong"
        );
        assert_eq!(apply("$1 Codex", &rules(&[("Codex", "$1")])), "$1 $1");
    }
}
