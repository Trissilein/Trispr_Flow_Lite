//! Rule-based cleanup, always on: non-speech tags, spacing, capitalisation,
//! the hallucination filter (the old app's phrase list and 1200 ms rule, plus
//! its unused limits as one rule: a very short text on near-silent audio).

/// Audio facts the filter needs.
#[derive(Clone, Copy, Debug, Default)]
pub struct AudioInfo {
    /// How long the key was held (or toggle on), without pre-roll and grace.
    pub held_ms: u64,
    /// Loudest 30 ms window, RMS 0..1.
    pub peak_rms: f32,
}

pub const HALLUCINATION_MAX_DURATION_MS: u64 = 1200;
pub const SILENCE_RMS: f32 = 0.012; // about -38 dBFS
pub const SILENCE_MAX_WORDS: usize = 2;
pub const SILENCE_MAX_CHARS: usize = 12;

/// Whisper writes these on short noise (`|`-separated). Dropped only on short takes.
const SHORT_HALLUCINATIONS: &str = "uh|um|hmm|huh|ah|oh|uh huh|yes|no|okay|ok|yeah|right|sure|\
    fine|good|great|nice|wow|cool|really|exactly|absolutely|definitely|correct|true|hey|hi|\
    hello|bye|goodbye|welcome|please|wait|sorry|you|thank you|thanks|all right|alright|oh no|\
    oh yeah|oh well|oh wow|oh my|come on|go on|hold on|i see|me too|of course|no no|yes yes|\
    good job|well done|no problem|no worries|for sure|see ya|take care|good luck|good night|\
    good morning|thats right|youre right|youre welcome|not bad";

/// Training-data credits Whisper invents on silence. Never real dictation.
const ALWAYS_HALLUCINATIONS: &str = "thanks for watching|thank you for watching|\
    vielen dank fürs zuschauen|untertitel der amaraorgcommunity|\
    untertitel im auftrag des zdf für funk 2017|untertitel im auftrag des zdf 2017";

/// Clean one transcript. Pure; safe on any input.
pub fn clean(raw: &str) -> String {
    let stripped = strip_tags(raw);
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(collapsed.len());
    for c in collapsed.chars() {
        if matches!(c, ',' | '.' | '!' | '?' | ';' | ':') && out.ends_with(' ') {
            out.pop();
        }
        out.push(c);
    }
    let trimmed = out.trim_start_matches(|c: char| c.is_whitespace() || ".,;:!?-".contains(c));
    capitalize(trimmed.trim_end())
}

/// Remove `[...]` and `*...*` spans (Whisper's non-speech annotations). An
/// opener without a closer is dictated text ("the * operator"): it stays.
fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(['[', '*']) {
        out.push_str(&rest[..i]);
        let end = if rest[i..].starts_with('[') { ']' } else { '*' };
        let after = &rest[i + 1..];
        match after.find(end) {
            Some(j) => rest = &after[j + 1..],
            None => {
                out.push_str(&rest[i..i + 1]);
                rest = after;
            }
        }
    }
    out + rest
}

/// Upper-case the first letter and the first letter after `. ! ?` (not after "..").
fn capitalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut upper_next = true;
    let mut prev: [char; 2] = [' ', ' '];
    for c in s.chars() {
        if upper_next && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            upper_next = false;
        } else {
            out.push(c);
            if c.is_alphanumeric() {
                upper_next = false;
            }
        }
        if c == ' ' && matches!(prev[1], '.' | '!' | '?') && prev[0] != '.' {
            upper_next = true;
        }
        prev = [prev[1], c];
    }
    out
}

fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `Some(reason)` when the cleaned text must not be pasted.
pub fn drop_reason(text: &str, audio: AudioInfo) -> Option<&'static str> {
    let n = normalize(text);
    if n.is_empty() {
        return Some("empty");
    }
    if ALWAYS_HALLUCINATIONS.split('|').any(|h| h == n) {
        return Some("hallucination");
    }
    if SHORT_HALLUCINATIONS.split('|').any(|h| h == n)
        && audio.held_ms <= HALLUCINATION_MAX_DURATION_MS
    {
        return Some("hallucination");
    }
    let words = n.split(' ').count();
    if audio.peak_rms < SILENCE_RMS
        && words <= SILENCE_MAX_WORDS
        && n.chars().count() <= SILENCE_MAX_CHARS
    {
        return Some("silence");
    }
    None
}

/// A loop: a run of words (1 to `LOOP_MAX_GRAM`) repeated back to back at
/// least this often and over at least `LOOP_MIN_WORDS` words, so "no no no",
/// "very very good" and "ha ha ha ha ha" stay speech.
const LOOP_MIN_REPEATS: usize = 5;
const LOOP_MIN_WORDS: usize = 10;
const LOOP_MAX_GRAM: usize = 40;

/// The first loop in `text` as byte offsets: where its first occurrence ends
/// and where the whole run ends (a cut-off last repeat included).
fn find_loop(text: &str) -> Option<(usize, usize)> {
    let words: Vec<(usize, usize, String)> = text
        .split_whitespace()
        .filter_map(|w| {
            let key: String = w
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect();
            let start = w.as_ptr() as usize - text.as_ptr() as usize;
            (!key.is_empty()).then(|| (start, start + w.len(), key))
        })
        .collect();
    let same = |a: usize, b: usize| words[a].2 == words[b].2;
    for i in 0..words.len() {
        for n in 1..=LOOP_MAX_GRAM.min((words.len() - i) / 2) {
            let mut k = 1;
            while i + (k + 1) * n <= words.len() && (0..n).all(|j| same(i + j, i + k * n + j)) {
                k += 1;
            }
            if k >= LOOP_MIN_REPEATS && k * n >= LOOP_MIN_WORDS {
                let tail = i + k * n;
                let partial =
                    (0..n).take_while(|&j| tail + j < words.len() && same(tail + j, i + j));
                return Some((words[i + n - 1].1, words[tail + partial.count() - 1].1));
            }
        }
    }
    None
}

pub fn has_loop(text: &str) -> bool {
    find_loop(text).is_some()
}

/// `text` with every loop cut down to its first occurrence; `None` without a loop.
pub fn cut_loops(text: &str) -> Option<String> {
    let mut cut = text.to_string();
    let mut found = false;
    while let Some((keep, end)) = find_loop(&cut) {
        cut = format!("{}{}", &cut[..keep], &cut[end..]);
        found = true;
    }
    found.then_some(cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOUD: AudioInfo = AudioInfo {
        held_ms: 3000,
        peak_rms: 0.2,
    };

    #[test]
    fn jfk_passes_unchanged() {
        let raw = " And so, my fellow Americans, ask not what your country can do for you, ask what you can do for your country.";
        let t = clean(raw);
        assert_eq!(t, raw.trim());
        assert_eq!(drop_reason(&t, LOUD), None);
    }

    #[test]
    fn spacing_and_whitespace() {
        assert_eq!(clean("  hallo ,  welt  !  ja ? "), "Hallo, welt! Ja?");
        assert_eq!(clean("Zahl 3.5 bleibt"), "Zahl 3.5 bleibt");
    }

    #[test]
    fn an_unclosed_tag_keeps_the_rest_of_the_dictation() {
        assert_eq!(clean("Use the * operator"), "Use the * operator");
        assert_eq!(clean("Index [0 is the first"), "Index [0 is the first");
        // A later complete span is still removed.
        assert_eq!(clean("a * b [noise] c"), "A * b c");
        assert_eq!(clean("Hi *music* there [BLANK_AUDIO]"), "Hi there");
    }

    #[test]
    fn capitalisation() {
        assert_eq!(
            clean("erste. zweite! dritte? vierte"),
            "Erste. Zweite! Dritte? Vierte"
        );
        assert_eq!(clean("also... dann"), "Also... dann");
        assert_eq!(clean("über alles"), "Über alles");
    }

    #[test]
    fn tags_and_leading_punctuation() {
        assert_eq!(clean(" *Best sound*"), "");
        assert_eq!(clean(" ."), "");
        assert_eq!(clean("[BLANK_AUDIO] hallo [Musik]"), "Hallo");
    }

    #[test]
    fn empty_is_dropped() {
        assert_eq!(drop_reason("", LOUD), Some("empty"));
        assert_eq!(drop_reason(" . ", LOUD), Some("empty"));
    }

    #[test]
    fn short_hallucination_dropped_only_on_short_take() {
        let short = AudioInfo {
            held_ms: 500,
            peak_rms: 0.2,
        };
        assert_eq!(drop_reason("Thank you.", short), Some("hallucination"));
        assert_eq!(drop_reason("Thank you.", LOUD), None);
        assert_eq!(drop_reason("Bitte speichere das", short), None);
    }

    #[test]
    fn credits_always_dropped() {
        assert_eq!(
            drop_reason("Untertitel der Amara.org-Community", LOUD),
            Some("hallucination")
        );
        assert_eq!(
            drop_reason("Thanks for watching!", LOUD),
            Some("hallucination")
        );
    }

    #[test]
    fn short_text_on_silence_dropped() {
        let quiet = AudioInfo {
            held_ms: 3000,
            peak_rms: 0.005,
        };
        assert_eq!(drop_reason("Tschüss.", quiet), Some("silence"));
        assert_eq!(drop_reason("Das ist ein ganzer Satz.", quiet), None);
        assert_eq!(drop_reason("Tschüss.", LOUD), None);
    }

    const LOOP: &str = "I will call you back later today.";

    fn looped(times: usize) -> String {
        format!("Hello there. {}", vec![LOOP; times].join(" "))
    }

    #[test]
    fn a_looping_sentence_is_found_and_cut_to_one() {
        let text = format!("{} And then more.", looped(43));
        assert!(has_loop(&text));
        assert_eq!(
            cut_loops(&text).unwrap(),
            format!("Hello there. {LOOP} And then more.")
        );
    }

    #[test]
    fn a_cut_off_last_repeat_goes_with_the_loop() {
        let text = format!("{} I will call you", looped(8));
        assert_eq!(cut_loops(&text).unwrap(), format!("Hello there. {LOOP}"));
    }

    #[test]
    fn single_words_and_short_phrases_loop_too() {
        assert!(has_loop(&"yes ".repeat(10)));
        assert_eq!(cut_loops(&"Yes, ".repeat(12)).unwrap().trim(), "Yes,");
        assert!(has_loop(&"a b, a b. A B ".repeat(5)));
    }

    #[test]
    fn natural_repeats_are_no_loop() {
        for text in [
            "No no no, that is not what I meant.",
            "It was very very good.",
            "Ha ha ha ha ha, that was funny.",
            "Go go go go go!",
            "The the the the the the the the.",
            "one two three four five six seven eight nine ten",
            &[LOOP; 4].join(" "),
        ] {
            assert!(!has_loop(text), "{text}");
            assert_eq!(cut_loops(text), None, "{text}");
        }
        assert!(!has_loop(""));
    }

    #[test]
    fn two_loops_in_one_text_are_both_cut() {
        let text = format!(
            "{} Next topic. {}",
            "yes ".repeat(11),
            "so it goes. ".repeat(6)
        );
        let cut = cut_loops(&text).unwrap();
        assert_eq!(
            cut.split_whitespace().collect::<Vec<_>>().join(" "),
            "yes Next topic. so it goes."
        );
    }

    /// The phrase lists are one string each: 67 and 6 clean entries.
    #[test]
    fn phrase_lists_split_cleanly() {
        let short: Vec<&str> = SHORT_HALLUCINATIONS.split('|').collect();
        let always: Vec<&str> = ALWAYS_HALLUCINATIONS.split('|').collect();
        assert_eq!((short.len(), always.len()), (67, 6));
        for p in short.iter().chain(&always) {
            assert!(
                !p.is_empty() && p.trim() == *p && !p.contains("  "),
                "{p:?}"
            );
            assert_eq!(normalize(p), *p, "{p:?}");
        }
    }
}
