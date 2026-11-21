//! Stable-prefix text of the preview. Pure, no audio, no engine.
//!
//! Every request returns the text of the whole take (up to `WINDOW_S`) or of
//! its last `WINDOW_S` seconds. Showing each answer as it is would make the
//! middle of the sentence flicker, because Whisper rewrites words it already
//! wrote. So the text is two parts:
//!
//! - `committed`: words that two answers in a row agreed on (local agreement,
//!   as in whisper_streaming). They never change again, whatever a later
//!   answer says.
//! - `tail`: the rest of the latest answer. Only this part moves.
//!
//! A sliding window starts in the middle of the take, so an answer must be
//! lined up with the committed text first: the last words of `committed` are
//! searched in the answer and everything after them is new.

/// Longest run of committed words used to find the join.
const ANCHOR_MAX: usize = 3;
/// Failed joins in a row (sliding window) before the answer is taken as new
/// text: after a pause longer than the window nothing overlaps any more.
const MISSES_BEFORE_RESET: u8 = 2;

/// Comparison key of a word: letters and digits, lower case.
fn key(w: &str) -> String {
    let k: String = w
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    if k.is_empty() {
        w.to_lowercase()
    } else {
        k
    }
}

#[derive(Debug, Default)]
pub struct Preview {
    committed: Vec<String>,
    committed_keys: Vec<String>,
    tail: Vec<String>,
    misses: u8,
    shown: String,
}

impl Preview {
    /// Number of words that will not change any more.
    #[cfg(test)]
    pub fn committed_len(&self) -> usize {
        self.committed.len()
    }

    /// Index in `keys` just after the committed text, if it is found there.
    /// `from_start`: the answer covers the whole take, so the committed text
    /// must end near where it did before.
    fn join(&self, keys: &[String], from_start: bool) -> Option<usize> {
        let c = &self.committed_keys;
        if c.is_empty() {
            return Some(0);
        }
        // One word is a weak anchor; use two as soon as there are two.
        let min = c.len().min(2);
        for n in (min..=c.len().min(ANCHOR_MAX)).rev() {
            let pat = &c[c.len() - n..];
            let mut ends = keys
                .windows(n)
                .enumerate()
                .filter(|(_, w)| *w == pat)
                .map(|(i, _)| i + n);
            let found = if from_start {
                ends.min_by_key(|e| e.abs_diff(c.len()))
            } else {
                ends.next_back()
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// Take a new answer. Returns the full preview text when it changed.
    pub fn update(&mut self, answer: &str, from_start: bool) -> Option<String> {
        let words: Vec<&str> = answer.split_whitespace().collect();
        if words.is_empty() {
            return None;
        }
        let keys: Vec<String> = words.iter().map(|w| key(w)).collect();
        let skip = match self.join(&keys, from_start) {
            Some(s) => {
                self.misses = 0;
                s
            }
            // The whole take again, but the committed words were rewritten:
            // trust the count.
            None if from_start => {
                self.misses = 0;
                self.committed.len().min(words.len())
            }
            None => {
                self.misses += 1;
                if self.misses < MISSES_BEFORE_RESET {
                    return None;
                }
                self.misses = 0;
                0
            }
        };
        let new = &words[skip..];
        let agree = self
            .tail
            .iter()
            .zip(new)
            .take_while(|(a, b)| key(a) == key(b))
            .count();
        for w in &new[..agree] {
            self.committed.push((*w).to_string());
            self.committed_keys.push(key(w));
        }
        self.tail = new[agree..].iter().map(|w| (*w).to_string()).collect();
        let text = self
            .committed
            .iter()
            .chain(&self.tail)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        if text == self.shown {
            return None;
        }
        self.shown.clone_from(&text);
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(p: &mut Preview, answers: &[&str], from_start: bool) -> Vec<String> {
        answers
            .iter()
            .filter_map(|a| p.update(a, from_start))
            .collect()
    }

    #[test]
    fn first_answer_is_shown_whole() {
        let mut p = Preview::default();
        assert_eq!(
            p.update("And so my fellow", true).as_deref(),
            Some("And so my fellow")
        );
        assert_eq!(p.committed_len(), 0, "one answer commits nothing");
    }

    #[test]
    fn two_agreeing_answers_commit_the_shared_prefix() {
        let mut p = Preview::default();
        p.update("And so my fellow", true);
        let t = p.update("And so my fellow Americans, ask", true).unwrap();
        assert_eq!(t, "And so my fellow Americans, ask");
        assert_eq!(p.committed_len(), 4);
    }

    #[test]
    fn committed_words_never_change_only_the_tail_does() {
        let mut p = Preview::default();
        let shown = run(
            &mut p,
            &[
                "And so my fellow",
                "And so my fellow Americans ask",
                // Whisper rewrites the middle: "so" -> "though", "fellow" -> "fella".
                "And though my fella Americans ask not what",
                "And so my fellow Americans, ask not what your country",
            ],
            true,
        );
        // The rewrite of committed words ("so my fellow") is ignored, the
        // new tail words arrive.
        assert_eq!(shown[2], "And so my fellow Americans ask not what");
        assert!(shown[3].starts_with("And so my fellow Americans"));
        assert_eq!(
            shown.last().unwrap(),
            "And so my fellow Americans ask not what your country"
        );
    }

    #[test]
    fn prefix_only_grows_over_a_flickering_tail() {
        let mut p = Preview::default();
        let answers = [
            "I think we",
            "I think we should go",
            "I think we should go to",
            "I think we should go too",
            "I think we should go to the store",
            "I think we should go to the store now",
        ];
        let mut prev_committed = 0;
        for a in answers {
            p.update(a, true);
            assert!(p.committed_len() >= prev_committed);
            prev_committed = p.committed_len();
        }
        assert!(prev_committed >= 6, "{prev_committed}");
    }

    #[test]
    fn identical_answer_publishes_nothing() {
        let mut p = Preview::default();
        p.update("hello there", true);
        assert!(p.update("hello there", true).is_none());
        assert!(p.update("   ", true).is_none(), "empty answer");
    }

    #[test]
    fn punctuation_and_case_do_not_break_agreement() {
        let mut p = Preview::default();
        p.update("Hello, world", true);
        p.update("hello world and", true);
        assert_eq!(p.committed_len(), 2);
    }

    #[test]
    fn sliding_window_joins_on_the_last_committed_words() {
        let mut p = Preview::default();
        // The first 20 s: whole take.
        run(
            &mut p,
            &[
                "one two three four five six",
                "one two three four five six seven eight",
            ],
            true,
        );
        // Window now starts later: "two three" is cut to "ee four" and so on.
        let t = p
            .update("ee four five six seven eight nine ten", false)
            .unwrap();
        assert_eq!(t, "one two three four five six seven eight nine ten");
        let t = p
            .update("four five six seven eight nine ten eleven twelve", false)
            .unwrap();
        assert_eq!(
            t,
            "one two three four five six seven eight nine ten eleven twelve"
        );
        assert!(p.committed_len() >= 8);
    }

    #[test]
    fn sliding_window_does_not_repeat_when_a_word_was_inserted() {
        let mut p = Preview::default();
        run(&mut p, &["a b c d", "a b c d e f"], true);
        // Same words, "very" inserted inside the overlap: only the join counts.
        let t = p.update("b very c d e f g", false).unwrap();
        assert_eq!(t, "a b c d e f g");
    }

    #[test]
    fn sliding_window_after_a_long_pause_starts_new_text_after_two_misses() {
        let mut p = Preview::default();
        run(&mut p, &["red green blue", "red green blue yellow"], true);
        // Nothing of the old text is in the window any more.
        assert!(
            p.update("purple orange", false).is_none(),
            "first miss waits"
        );
        let t = p.update("purple orange pink", false).unwrap();
        assert!(t.starts_with("red green blue"), "{t}");
        assert!(t.ends_with("purple orange pink"), "{t}");
    }

    #[test]
    fn whole_take_with_rewritten_committed_words_keeps_the_count() {
        let mut p = Preview::default();
        run(
            &mut p,
            &["so the cat sat", "so the cat sat on the mat"],
            true,
        );
        // The last committed words ("cat sat") are gone: positional fallback.
        let t = p.update("sew a dog stood on the mat now", true).unwrap();
        assert!(t.starts_with("so the cat sat"), "{t}");
        assert!(t.ends_with("on the mat now"), "{t}");
    }

    #[test]
    fn repeated_words_in_the_tail_do_not_fool_the_join() {
        let mut p = Preview::default();
        run(&mut p, &["no no stop", "no no stop no no stop now"], true);
        let t = p.update("no no stop no no stop now please", true).unwrap();
        assert_eq!(t, "no no stop no no stop now please");
    }
}
