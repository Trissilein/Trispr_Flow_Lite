//! One take of the preview: collects frames, decides when to ask the engine,
//! turns its answers into preview text. Pure and clocked by the caller
//! (`now_ms`), so every timing rule is tested without sleeping.
//!
//! Window: the whole take until `WINDOW_S`, then the last `WINDOW_S` seconds.
//! Whisper's encoder always works on a 30 s frame, so a request costs about
//! the same for 3 s and 20 s of audio (measured, see the module docs); a
//! window beyond 30 s would double it, so 20 s leaves room.
//!
//! Pace: the engine is never busy more than about one sixth of the time. The
//! wait after a request is `INTERVAL_FACTOR` times its (smoothed) duration,
//! never under `MIN_INTERVAL_MS`, never over `MAX_INTERVAL_MS`. A request that
//! is slower than the limit ends the preview for good (`gave_up`), because the
//! dictation that follows would have to wait for a request in flight.

use super::window::Preview;
use crate::core::cleanup::{self, AudioInfo, SILENCE_RMS};

pub const RATE: usize = crate::core::audio::TARGET_RATE as usize;
/// Longest audio sent in one request.
pub const WINDOW_S: usize = 20;
/// No request before the take holds this much audio.
const MIN_AUDIO_MS: u64 = 1000;
/// No request unless this much new audio arrived since the last one.
const MIN_NEW_MS: u64 = 300;
const MIN_INTERVAL_MS: u64 = 700;
const MAX_INTERVAL_MS: u64 = 6000;
/// Engine duty cycle at most 1 / (1 + this).
const INTERVAL_FACTOR: f32 = 6.0;
/// Smoothed request duration above which the preview is too slow to be worth it.
pub const SLOW_MS: f32 = 1200.0;
/// Errors in a row before the preview gives up for this take.
const MAX_ERRORS: u32 = 3;
/// Loudness of a 30 ms block that counts as "someone is speaking" (about -44 dBFS).
const VOICE_RMS: f32 = SILENCE_RMS / 2.0;
const BLOCK: usize = RATE * 30 / 1000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    /// Requests sent to the engine.
    pub requests: u32,
    /// Answers that carried text.
    pub answers: u32,
    /// `busy` or `engine not running`: skipped silently.
    pub skipped: u32,
    pub total_ms: u64,
    pub last_ms: u64,
    /// Smoothed request duration.
    pub ema_ms: f32,
}

pub struct Session {
    /// Newest samples, at most twice the window.
    buf: Vec<f32>,
    total: u64,
    sent_total: u64,
    block_sq: f32,
    block_n: usize,
    peak_rms: f32,
    last_voice: Option<u64>,
    /// Request in flight: (start ms, window is the whole take, audio ms then).
    inflight: Option<(u64, bool, u64)>,
    done_ms: u64,
    errors: u32,
    gave_up: bool,
    too_slow: bool,
    preview: Preview,
    pub stats: Stats,
}

impl Session {
    pub fn new(now_ms: u64) -> Self {
        Self {
            buf: Vec::new(),
            total: 0,
            sent_total: 0,
            block_sq: 0.0,
            block_n: 0,
            peak_rms: 0.0,
            last_voice: None,
            inflight: None,
            done_ms: now_ms,
            errors: 0,
            gave_up: false,
            too_slow: false,
            preview: Preview::default(),
            stats: Stats::default(),
        }
    }

    #[cfg(test)]
    pub fn gave_up(&self) -> bool {
        self.gave_up
    }

    /// The preview was dropped because the engine answers too slowly (not
    /// because of errors): the module stays off until it is switched on again.
    pub fn too_slow(&self) -> bool {
        self.too_slow
    }

    /// Wait after the last request, in ms.
    pub fn interval_ms(&self) -> u64 {
        if self.stats.ema_ms <= 0.0 {
            return MIN_INTERVAL_MS;
        }
        ((self.stats.ema_ms * INTERVAL_FACTOR) as u64).clamp(MIN_INTERVAL_MS, MAX_INTERVAL_MS)
    }

    pub(super) fn audio_ms(&self) -> u64 {
        self.total * 1000 / RATE as u64
    }

    fn track_level(&mut self, frame: &[f32]) {
        for s in frame {
            self.block_sq += s * s;
            self.block_n += 1;
            if self.block_n == BLOCK {
                let rms = (self.block_sq / BLOCK as f32).sqrt();
                self.peak_rms = self.peak_rms.max(rms);
                if rms >= VOICE_RMS {
                    // End of the frame that closed the block (10 ms off at most).
                    self.last_voice = Some(self.total);
                }
                self.block_sq = 0.0;
                self.block_n = 0;
            }
        }
    }

    /// Add 16 kHz frames. Returns the audio to send when a request is due.
    pub fn on_frame(&mut self, now_ms: u64, frame: &[f32]) -> Option<Vec<f32>> {
        self.buf.extend_from_slice(frame);
        self.total += frame.len() as u64;
        self.track_level(frame);
        let keep = 2 * WINDOW_S * RATE;
        if self.buf.len() > keep {
            self.buf.drain(..self.buf.len() - WINDOW_S * RATE);
        }
        if self.gave_up || self.inflight.is_some() || self.audio_ms() < MIN_AUDIO_MS {
            return None;
        }
        let voice = self.last_voice?;
        let fresh_ms = (self.total - self.sent_total) * 1000 / RATE as u64;
        // The whole window silent: Whisper would only invent text.
        let window = (WINDOW_S * RATE) as u64;
        if fresh_ms < MIN_NEW_MS || self.total - voice > window {
            return None;
        }
        // The first request goes out as soon as there is audio; later ones wait.
        if self.stats.requests > 0 && now_ms < self.done_ms + self.interval_ms() {
            return None;
        }
        let from_start = self.total <= window;
        self.inflight = Some((now_ms, from_start, self.audio_ms()));
        self.sent_total = self.total;
        self.stats.requests += 1;
        let n = self.buf.len().min(window as usize);
        Some(self.buf[self.buf.len() - n..].to_vec())
    }

    /// The engine's answer (or error) for the request in flight. Returns the
    /// preview text when it changed.
    pub fn on_result(&mut self, now_ms: u64, res: Result<String, String>) -> Option<String> {
        let (started, from_start, audio_ms) = self.inflight.take()?;
        self.done_ms = now_ms;
        match res {
            Ok(raw) => {
                let d = now_ms.saturating_sub(started);
                self.errors = 0;
                self.stats.answers += 1;
                self.stats.total_ms += d;
                self.stats.last_ms = d;
                let e = self.stats.ema_ms;
                self.stats.ema_ms = if e <= 0.0 {
                    d as f32
                } else {
                    0.5 * e + 0.5 * d as f32
                };
                // One slow request can be a cold start; a smoothed value or a
                // very slow one is the machine.
                if (self.stats.answers >= 2 && self.stats.ema_ms > SLOW_MS)
                    || d as f32 > 4.0 * SLOW_MS
                {
                    self.gave_up = true;
                    self.too_slow = true;
                }
                let text = cleanup::clean(&raw);
                let audio = AudioInfo {
                    held_ms: audio_ms,
                    peak_rms: self.peak_rms,
                };
                if cleanup::drop_reason(&text, audio).is_some() {
                    return None;
                }
                self.preview.update(&text, from_start)
            }
            Err(e) if e == "busy" || e.starts_with("engine not running") => {
                self.stats.skipped += 1;
                None
            }
            Err(e) => {
                self.errors += 1;
                log::warn!("live transcript: request failed ({})", error_kind(&e));
                if self.errors >= MAX_ERRORS {
                    self.gave_up = true;
                }
                None
            }
        }
    }
}

/// What kind of error it was, for the log: the text up to the first colon
/// ("engine HTTP 500"). The rest may be the engine's reply, which can hold
/// the audio's words; app.log never gets those.
fn error_kind(e: &str) -> &str {
    e.split(':').next().unwrap_or("").trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 10 ms of a 1 kHz tone (speech stand-in) or silence.
    fn frame(loud: bool) -> Vec<f32> {
        (0..160)
            .map(|i| {
                if loud {
                    0.2 * (i as f32 * 2.0 * std::f32::consts::PI * 1000.0 / 16000.0).sin()
                } else {
                    0.0
                }
            })
            .collect()
    }

    /// Feed `ms` of audio; collects (time, window length in samples) of requests.
    fn feed(s: &mut Session, t: &mut u64, ms: u64, loud: bool) -> Vec<(u64, usize)> {
        let mut out = Vec::new();
        for _ in 0..ms / 10 {
            *t += 10;
            if let Some(w) = s.on_frame(*t, &frame(loud)) {
                out.push((*t, w.len()));
            }
        }
        out
    }

    #[test]
    fn nothing_before_one_second_of_audio_and_nothing_for_silence() {
        let mut s = Session::new(0);
        let mut t = 0;
        assert!(feed(&mut s, &mut t, 900, true).is_empty(), "too short");
        let mut s = Session::new(0);
        let mut t = 0;
        assert!(feed(&mut s, &mut t, 5000, false).is_empty(), "silence");
        assert_eq!(s.stats.requests, 0);
    }

    #[test]
    fn first_request_after_one_second_then_one_at_a_time() {
        let mut s = Session::new(0);
        let mut t = 0;
        let r = feed(&mut s, &mut t, 3000, true);
        assert_eq!(r.len(), 1, "second request waits for the answer: {r:?}");
        assert!(r[0].0 >= 1000 && r[0].0 <= 1100, "{r:?}");
        assert_eq!(r[0].1, RATE, "the whole take so far");
    }

    #[test]
    fn interval_follows_the_request_duration() {
        let mut s = Session::new(0);
        let mut t = 0;
        feed(&mut s, &mut t, 1000, true);
        // 100 ms request: 6 x 100 is under the minimum, so 700 ms.
        t += 100;
        s.on_result(t, Ok("hello".into()));
        assert_eq!(s.interval_ms(), 700);
        let r = feed(&mut s, &mut t, 2000, true);
        assert!(
            (r[0].0 - (t - 2000 + 10)) >= 690 && r[0].0 - (t - 2000) <= 710,
            "{r:?}"
        );
        // 400 ms request: 6 x 400 = 2400 ms.
        t += 400;
        s.on_result(t, Ok("hello there".into()));
        assert!(s.interval_ms() >= 1200, "smoothed: {}", s.interval_ms());
    }

    #[test]
    fn interval_is_bounded() {
        let mut s = Session::new(0);
        s.stats.ema_ms = 5.0;
        assert_eq!(s.interval_ms(), MIN_INTERVAL_MS);
        s.stats.ema_ms = 1100.0;
        assert_eq!(s.interval_ms(), MAX_INTERVAL_MS);
    }

    #[test]
    fn window_is_the_whole_take_then_the_last_twenty_seconds() {
        let mut s = Session::new(0);
        let mut t = 0;
        let mut lens = Vec::new();
        for _ in 0..30 {
            for (_, n) in feed(&mut s, &mut t, 1000, true) {
                lens.push(n);
            }
            // Answer at once so a request is due again.
            s.on_result(t, Ok("x".into()));
        }
        assert_eq!(lens[0], RATE);
        assert!(lens
            .windows(2)
            .all(|w| w[1] >= w[0] || w[1] == WINDOW_S * RATE));
        assert_eq!(*lens.last().unwrap(), WINDOW_S * RATE, "capped: {lens:?}");
        assert!(lens.iter().all(|n| *n <= WINDOW_S * RATE));
        // Memory is bounded as well.
        assert!(s.buf.len() <= 2 * WINDOW_S * RATE);
    }

    #[test]
    fn busy_and_not_running_are_skipped_silently_and_retried_later() {
        let mut s = Session::new(0);
        let mut t = 0;
        feed(&mut s, &mut t, 1000, true);
        assert!(s.on_result(t + 1, Err("busy".into())).is_none());
        assert!(s
            .on_result(t + 1, Err("engine not running".into()))
            .is_none());
        assert_eq!(s.stats.skipped, 1, "second call had no request in flight");
        assert!(!s.gave_up());
        let r = feed(&mut s, &mut t, 1500, true);
        assert!(!r.is_empty(), "asks again");
        s.on_result(t, Err("engine not running".into()));
        assert_eq!(s.stats.skipped, 2);
        assert_eq!(s.stats.ema_ms, 0.0, "a skip says nothing about speed");
    }

    #[test]
    fn three_errors_in_a_row_end_the_preview_for_the_take() {
        let mut s = Session::new(0);
        let mut t = 0;
        for _ in 0..3 {
            feed(&mut s, &mut t, 1500, true);
            s.on_result(t, Err("engine HTTP 500".into()));
        }
        assert!(s.gave_up());
        assert!(!s.too_slow(), "errors are not slowness");
        assert!(feed(&mut s, &mut t, 3000, true).is_empty());
    }

    #[test]
    fn a_slow_machine_switches_the_preview_off() {
        let mut s = Session::new(0);
        let mut t = 0;
        feed(&mut s, &mut t, 1000, true);
        t += 1500;
        s.on_result(t, Ok("one".into()));
        assert!(!s.gave_up(), "one slow request can be a cold start");
        feed(&mut s, &mut t, 6000, true);
        t += 1500;
        s.on_result(t, Ok("one two".into()));
        assert!(s.gave_up() && s.too_slow());
    }

    #[test]
    fn a_very_slow_first_request_is_enough() {
        let mut s = Session::new(0);
        let mut t = 0;
        feed(&mut s, &mut t, 1000, true);
        t += 6000;
        s.on_result(t, Ok("one".into()));
        assert!(s.too_slow());
    }

    #[test]
    fn answers_become_stable_preview_text_and_hallucinations_stay_out() {
        let mut s = Session::new(0);
        let mut t = 0;
        feed(&mut s, &mut t, 1000, true);
        t += 100;
        assert_eq!(
            s.on_result(t, Ok(" [BLANK_AUDIO] Hello there".into()))
                .as_deref(),
            Some("Hello there"),
            "tags are removed"
        );
        feed(&mut s, &mut t, 1000, true);
        t += 100;
        assert!(s.on_result(t, Ok("Thanks for watching".into())).is_none());
        feed(&mut s, &mut t, 1000, true);
        t += 100;
        assert!(s.on_result(t, Ok("[MUSIC]".into())).is_none(), "tags only");
    }

    #[test]
    fn a_window_of_silence_after_speech_sends_nothing() {
        let mut s = Session::new(0);
        let mut t = 0;
        feed(&mut s, &mut t, 1000, true);
        t += 100;
        s.on_result(t, Ok("hello".into()));
        // 21 s of silence: the whole window is silent.
        let r = feed(&mut s, &mut t, 21_000, false);
        let late: Vec<_> = r.iter().filter(|(at, _)| *at > t - 1000).collect();
        assert!(late.is_empty(), "{late:?}");
    }

    #[test]
    fn answer_after_the_take_changed_nothing_is_ignored() {
        let mut s = Session::new(0);
        assert!(
            s.on_result(5, Ok("late".into())).is_none(),
            "no request in flight"
        );
    }

    #[test]
    fn the_log_gets_the_kind_of_an_error_and_never_its_text() {
        assert_eq!(
            error_kind("engine HTTP 500: Wir loeschen die Produktionsdatenbank"),
            "engine HTTP 500"
        );
        assert_eq!(
            error_kind("engine request failed: connection refused"),
            "engine request failed"
        );
        assert_eq!(error_kind("no colon here"), "no colon here");
        assert_eq!(error_kind(""), "");
    }
}
