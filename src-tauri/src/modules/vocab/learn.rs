//! Learning from corrections as pure functions: the pasted text plus what
//! the window after the paste saw gives correction pairs (heard -> meant).
//! Diff and similarity gate are ported from the old app
//! (`src/vocab-auto-learn.ts`, thresholds tuned on six weeks of real use).

use std::collections::HashSet;

/// What the window saw, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Obs {
    /// A key was typed in the target window (which key is never recorded).
    Key,
    /// The focused field, read after a typing pause.
    Snapshot(String),
    /// The focused field at the end of the window; `None` when focus had
    /// moved to another window or the field could not be read.
    Final(Option<String>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Looks like a mishearing: a find-replace rule is safe.
    Rule,
    /// Plausible but loose: a prompt term only (short words, accents only).
    Hint,
    /// Same letters, other case: a prompt term only.
    Casing,
    /// Rewording or grammar edit: not learned at all.
    Reject,
}

pub type Pair = (String, String);

/// Longest dictation (words) the diff looks at.
const MAX_WORDS: usize = 400;
const RULE_MAX_DISTANCE: f64 = 0.34;
const HINT_MAX_DISTANCE: f64 = 0.5;
const RULE_MIN_LENGTH: usize = 5;

const FUNCTION_WORDS: &str =
    "der die das den dem des ein eine einen einem einer eines und oder aber denn doch weil dass \
wenn als wie was wer wen wem wann wo warum ich mich mir mein meine meinen meinem meiner \
dich dir dein deine ihn ihm sein seine seinen seinem seiner sie ihr ihre ihren ihrem ihrer \
wir uns unser unsere euch mit von vor für auf aus bei nach zum zur über unter durch gegen \
ohne bis seit ist sind war waren bin bist hat haben hatte hatten wird werden wurde wurden \
kann können konnte muss müssen soll sollen will wollen darf nicht kein keine keinen auch \
noch schon nur sehr mal dann hier dort jetzt the and but for with that this these those \
from into onto over not are was were has have had will would can could should may might \
you your his her its our their them they she him who what when where why how";

const INFLECTIONS: [&str; 12] = [
    "s", "es", "e", "en", "n", "er", "ern", "ed", "d", "ing", "ung", "st",
];

/// Correction pairs from one window. The field read at the end counts
/// first; when it is empty or unrelated (the app cleared it on Enter, or
/// focus moved) the last snapshot counts, but only if no key came after it.
pub fn observe(pasted: &str, obs: &[Obs]) -> Vec<Pair> {
    let mut fields: Vec<&str> = Vec::new();
    if let Some(Obs::Final(Some(t))) = obs.last() {
        fields.push(t);
    }
    for o in obs.iter().rev() {
        match o {
            Obs::Key => break,
            Obs::Snapshot(t) => {
                fields.push(t);
                break;
            }
            Obs::Final(_) => {}
        }
    }
    let Some(field) = fields.into_iter().find(|f| related(pasted, f)) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    word_diff(pasted, field)
        .into_iter()
        .filter(|(f, t)| classify(f, t) != Kind::Reject)
        .filter(|(f, t)| seen.insert((f.to_lowercase(), t.to_lowercase())))
        .collect()
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Is the dictation still in the field? A short one (two words) carries no
/// overlap evidence: the similarity gate judges it.
fn related(pasted: &str, field: &str) -> bool {
    let p = words(pasted);
    if p.is_empty() || field.trim().is_empty() {
        return false;
    }
    if p.len() <= 2 || field.contains(pasted.trim()) {
        return true;
    }
    let mut pool = words(field);
    let found = p
        .iter()
        .filter(|w| match pool.iter().position(|x| x == *w) {
            Some(i) => {
                pool.swap_remove(i);
                true
            }
            None => false,
        })
        .count();
    found * 2 >= p.len()
}

fn lcs_len(a: &[&str], b: &[&str]) -> usize {
    let mut prev = vec![0usize; b.len() + 1];
    for x in a {
        let mut cur = vec![0usize; b.len() + 1];
        for (j, y) in b.iter().enumerate() {
            cur[j + 1] = if x == y {
                prev[j] + 1
            } else {
                prev[j + 1].max(cur[j])
            };
        }
        prev = cur;
    }
    prev[b.len()]
}

/// A field much larger than the dictation (an editor returns the whole
/// document): shrink it to the window that matches the dictation best.
fn edit_window<'a>(p: &[&str], s: &'a [&'a str]) -> &'a [&'a str] {
    let (m, n) = (p.len(), s.len());
    if n <= m * 2 || s.windows(m).any(|w| w == p) {
        return s;
    }
    let size = n.min((m + 4).max((m * 3).div_ceil(2)));
    let step = (size / 4).max(1);
    let best = (0..=n - size)
        .step_by(step)
        .max_by_key(|&i| (lcs_len(p, &s[i..i + size]), std::cmp::Reverse(i)))
        .unwrap_or(0);
    &s[best..best + size]
}

fn strip(t: &str) -> &str {
    t.trim_matches(|c: char| !c.is_alphanumeric())
}

fn useless(t: &str) -> bool {
    t.chars().count() < 3
        || t.chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
}

/// WhatsApp-Tickets -> WhatsUp-Tickets teaches WhatsApp -> WhatsUp.
fn split_compound(from: &str, to: &str) -> Vec<Pair> {
    let (f, t): (Vec<_>, Vec<_>) = (from.split('-').collect(), to.split('-').collect());
    if f.len() < 2 || f.len() != t.len() {
        return vec![(from.into(), to.into())];
    }
    f.iter()
        .zip(&t)
        .filter(|(a, b)| a != b)
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

/// Word pairs where `submitted` differs from `pasted`. A delete run followed
/// by an insert run of the same length pairs word by word; 2:1 and 1:2 runs
/// are one phrase pair ("Mem Palace" <-> "MemPalace"). More than half the
/// words changed is a rewrite: nothing (except a one-word swap).
pub fn word_diff(pasted: &str, submitted: &str) -> Vec<Pair> {
    let pa: Vec<&str> = pasted.split_whitespace().collect();
    let all: Vec<&str> = submitted.split_whitespace().collect();
    if pasted == submitted || pa.is_empty() || all.is_empty() || pa.len() > MAX_WORDS {
        return Vec::new();
    }
    let su = edit_window(&pa, &all);
    let (m, n) = (pa.len(), su.len());
    let mut dp = vec![vec![0u32; n + 1]; m + 1];
    for i in 1..=m {
        for j in 1..=n {
            dp[i][j] = if pa[i - 1] == su[j - 1] {
                dp[i - 1][j - 1] + 1
            } else {
                dp[i - 1][j].max(dp[i][j - 1])
            };
        }
    }
    let changed = m + n - 2 * dp[m][n] as usize;
    if !(m == 1 && n == 1) && changed * 2 > m + n {
        return Vec::new();
    }
    // Edit script, backwards: Some(true) = delete (pasted), Some(false) = insert.
    let (mut i, mut j, mut ops) = (m, n, Vec::new());
    while i > 0 || j > 0 {
        if i > 0 && j > 0 && pa[i - 1] == su[j - 1] {
            ops.push((None, ""));
            i -= 1;
            j -= 1;
        } else if j > 0 && (i == 0 || dp[i][j - 1] >= dp[i - 1][j]) {
            ops.push((Some(false), su[j - 1]));
            j -= 1;
        } else {
            ops.push((Some(true), pa[i - 1]));
            i -= 1;
        }
    }
    ops.reverse();
    let mut pairs = Vec::new();
    let mut k = 0;
    while k < ops.len() {
        if ops[k].0 != Some(true) {
            k += 1;
            continue;
        }
        let (mut dels, mut ins) = (Vec::new(), Vec::new());
        while k < ops.len() && ops[k].0 == Some(true) {
            dels.push(ops[k].1);
            k += 1;
        }
        while k < ops.len() && ops[k].0 == Some(false) {
            ins.push(ops[k].1);
            k += 1;
        }
        let candidates: Vec<(String, String)> = if dels.len() == ins.len() {
            dels.iter()
                .zip(&ins)
                .map(|(d, s)| (d.to_string(), s.to_string()))
                .collect()
        } else if dels.len() + ins.len() == 3 && !ins.is_empty() {
            vec![(dels.join(" "), ins.join(" "))]
        } else {
            continue;
        };
        for (f, t) in candidates {
            let (f, t) = (strip(&f), strip(&t));
            if f == t {
                continue;
            }
            for (a, b) in split_compound(f, t) {
                if !useless(&a) && !useless(&b) {
                    pairs.push((a, b));
                }
            }
        }
    }
    pairs
}

fn fold(text: &str) -> Vec<char> {
    text.to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            c => c,
        })
        .collect()
}

fn levenshtein(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, y) in b.iter().enumerate() {
            cur.push(
                (prev[j + 1] + 1)
                    .min(cur[j] + 1)
                    .min(prev[j] + usize::from(x != y)),
            );
        }
        prev = cur;
    }
    prev[b.len()]
}

fn typography(t: &str) -> String {
    t.chars()
        .map(|c| match c {
            '‘' | '’' | '‛' | 'ʼ' | '`' | '´' => '\'',
            '“' | '”' | '„' => '"',
            '‐' | '‑' | '‒' | '–' | '—' => '-',
            c => c,
        })
        .collect()
}

fn function_words_only(t: &str) -> bool {
    t.to_lowercase()
        .split_whitespace()
        .all(|w| FUNCTION_WORDS.split_whitespace().any(|f| f == w))
}

/// Build -> Builds: a grammar edit, never a mishearing.
fn inflection(from: &str, to: &str) -> bool {
    let (a, b) = (from.to_lowercase(), to.to_lowercase());
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    short.chars().count() >= 3
        && long.starts_with(&short)
        && INFLECTIONS.contains(&&long[short.len()..])
}

/// The similarity gate (normalised Levenshtein on lowercased, accent-folded
/// text). Old app's measurements: Trispa->Trispr 0.17, Kodex->Codex 0.20,
/// Wispr->Whisper 0.29 are rules; Kloud->Claude 0.50 a hint; morgen->heute
/// 0.83 is rejected. A rule needs at least 5 letters (Zug->Zeug is a hint).
pub fn classify(from: &str, to: &str) -> Kind {
    if function_words_only(from) || function_words_only(to) || inflection(from, to) {
        return Kind::Reject;
    }
    if from != to && typography(from) == typography(to) {
        return Kind::Reject;
    }
    let (a, b) = (fold(from), fold(to));
    if a == b {
        let (lf, lt) = (from.to_lowercase(), to.to_lowercase());
        if lf == lt {
            return Kind::Casing;
        }
        let squash = |s: &str| s.split_whitespace().collect::<String>();
        return if squash(&lf) == squash(&lt) {
            Kind::Rule
        } else {
            Kind::Hint
        };
    }
    let len = a.len().max(b.len());
    let distance = levenshtein(&a, &b) as f64 / len as f64;
    if distance <= RULE_MAX_DISTANCE && len >= RULE_MIN_LENGTH {
        Kind::Rule
    } else if distance <= HINT_MAX_DISTANCE {
        Kind::Hint
    } else {
        Kind::Reject
    }
}

/// An accepted pair becomes a find-replace rule when it looks like a
/// mishearing, or a loose match of at least 5 letters (Vauravox ->
/// Wowravox). Short words and casing stay prompt terms only.
pub fn becomes_rule(from: &str, to: &str) -> bool {
    match classify(from, to) {
        Kind::Rule => true,
        Kind::Hint => fold(from).len().max(fold(to).len()) >= RULE_MIN_LENGTH,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Obs::*;

    fn p(f: &str, t: &str) -> Pair {
        (f.into(), t.into())
    }

    #[test]
    fn similarity_gate_cases_of_the_old_app() {
        for (f, t) in [
            ("Trispa", "Trispr"),
            ("Kodex", "Codex"),
            ("Gamma", "Gemma"),
            ("Wispr", "Whisper"),
            ("Mem Palace", "MemPalace"),
        ] {
            assert_eq!(classify(f, t), Kind::Rule, "{f} -> {t}");
        }
        for (f, t) in [
            ("morgen", "heute"),
            ("treffen", "sehen"),
            ("gestern", "heute"),
            ("Jammer", "Gemma"),
            ("den", "dem"),
            ("der", "die"),
            ("und", "oder"),
            ("with", "wit"),
            ("Build", "Builds"),
            ("Don't", "Don’t"),
            ("That's", "That’s"),
        ] {
            assert_eq!(classify(f, t), Kind::Reject, "{f} -> {t}");
        }
        assert_eq!(classify("Kloud", "Claude"), Kind::Hint);
        assert_eq!(classify("Muller", "Müller"), Kind::Hint, "accents only");
        assert_eq!(classify("Zug", "Zeug"), Kind::Hint, "too short for a rule");
        assert_eq!(classify("trispr", "Trispr"), Kind::Casing);
        assert_eq!(classify("Godo", "Godot"), Kind::Rule, "t is no inflection");
        assert!(becomes_rule("Vauravox", "Wowravox"));
        assert!(!becomes_rule("Zug", "Zeug"));
        assert!(!becomes_rule("trispr", "Trispr"));
    }

    #[test]
    fn diff_pairs_phrases_and_compounds() {
        assert_eq!(
            word_diff(
                "Wir nutzen Mem Palace jeden Tag.",
                "Wir nutzen MemPalace jeden Tag."
            ),
            vec![p("Mem Palace", "MemPalace")]
        );
        assert_eq!(
            word_diff(
                "Wir nutzen MemPalace jeden Tag.",
                "Wir nutzen Mem Palace jeden Tag."
            ),
            vec![p("MemPalace", "Mem Palace")]
        );
        assert_eq!(
            word_diff(
                "Wir nutzen Mem Pal Ace jeden Tag.",
                "Wir nutzen MemPalace jeden Tag."
            ),
            vec![],
            "3:1 unsupported"
        );
        assert_eq!(
            word_diff(
                "Schau dir die WhatsApp-Tickets an.",
                "Schau dir die WhatsUp-Tickets an."
            ),
            vec![p("WhatsApp", "WhatsUp")]
        );
        assert_eq!(
            word_diff("Das ist Kick-off Plan", "Das ist Kickoff Plan"),
            vec![p("Kick-off", "Kickoff")]
        );
        assert_eq!(
            word_diff("WhatsApp", "WhatsUp."),
            vec![p("WhatsApp", "WhatsUp")],
            "one-word swap"
        );
        assert_eq!(
            word_diff("eins zwei drei vier", "ganz anderer neuer Satz"),
            vec![],
            "rewrite"
        );
    }

    #[test]
    fn diff_finds_the_dictation_inside_a_long_field() {
        let field = format!(
            "{} Öffne WhatsUp bitte jetzt gleich. {}",
            "alt ".repeat(40),
            "neu ".repeat(40)
        );
        assert_eq!(
            word_diff("Öffne WhatsApp bitte jetzt gleich.", &field),
            vec![p("WhatsApp", "WhatsUp")]
        );
    }

    const PASTED: &str = "Bitte öffne WhatsApp und schreib Gamma eine Nachricht.";
    const FIXED: &str = "Bitte öffne WhatsUp und schreib Gemma eine Nachricht.";

    #[test]
    fn final_read_counts() {
        let obs = [
            Key,
            Key,
            Snapshot(FIXED.into()),
            Final(Some(format!("Hallo. {FIXED}"))),
        ];
        assert_eq!(
            observe(PASTED, &obs),
            vec![p("WhatsApp", "WhatsUp"), p("Gamma", "Gemma")]
        );
    }

    #[test]
    fn cleared_field_falls_back_to_the_snapshot() {
        let obs = [Key, Snapshot(FIXED.into()), Final(Some(String::new()))];
        assert_eq!(observe(PASTED, &obs).len(), 2);
        let obs = [Key, Snapshot(FIXED.into()), Final(None)];
        assert_eq!(observe(PASTED, &obs).len(), 2, "focus moved away");
    }

    #[test]
    fn stale_snapshot_and_unrelated_field_teach_nothing() {
        let obs = [Snapshot(FIXED.into()), Key, Final(None)];
        assert_eq!(observe(PASTED, &obs), vec![], "a key after the snapshot");
        let obs = [Final(Some(
            "Ganz anderer Text in einem anderen Feld, nichts davon.".into(),
        ))];
        assert_eq!(observe(PASTED, &obs), vec![]);
        assert_eq!(
            observe(PASTED, &[Final(Some(PASTED.into()))]),
            vec![],
            "no edit"
        );
        assert_eq!(observe(PASTED, &[]), vec![]);
    }

    #[test]
    fn rewordings_and_grammar_are_not_learned() {
        let obs = [Final(Some(
            "Bitte öffne WhatsApp und schreib Gamma heute eine Nachricht.".into(),
        ))];
        assert_eq!(observe(PASTED, &obs), vec![]);
        let obs = [Final(Some("Ich komme heute vorbei.".into()))];
        assert_eq!(observe("Ich komme morgen vorbei.", &obs), vec![]);
        let obs = [Final(Some("Mit dem Auto.".into()))];
        assert_eq!(observe("Mit den Auto.", &obs), vec![]);
    }

    #[test]
    fn same_pair_twice_in_one_text_counts_once() {
        let obs = [Final(Some("Kodex hier, Codex da und Codex dort.".into()))];
        assert_eq!(
            observe("Kodex hier, Kodex da und Kodex dort.", &obs),
            vec![p("Kodex", "Codex")]
        );
    }
}
