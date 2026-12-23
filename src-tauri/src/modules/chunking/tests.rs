use super::chunker::{MIN_CHUNK, THRESHOLD};
use super::*;
use crate::core::audio::{AudioConfig, Capture};
use crate::core::settings::{MicMode, Settings};
use crate::modules::Registry;
use std::sync::mpsc::sync_channel;

/// Speech-like sound: filtered noise (never periodic) with syllables three times a second.
fn speech(secs: f32, amp: f32) -> Vec<f32> {
    let mut x = 0x2545_f491u32 ^ (secs * 1000.0) as u32;
    let mut low = 0.0f32;
    (0..(secs * RATE as f32) as usize)
        .map(|i| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            low = 0.8 * low + 0.2 * (x as f32 / u32::MAX as f32 - 0.5);
            let syllable = (std::f32::consts::TAU * 3.0 * i as f32 / RATE as f32).sin();
            low * (0.55 + 0.45 * syllable) * amp * 6.0
        })
        .collect()
}

fn quiet(secs: f32) -> Vec<f32> {
    vec![0.0; (secs * RATE as f32) as usize]
}

/// `parts`: seconds of speech (positive) or of silence (negative).
fn take_of(parts: &[f32], amp: f32) -> Vec<f32> {
    let part = |&s: &f32| if s > 0.0 { speech(s, amp) } else { quiet(-s) };
    parts.iter().flat_map(part).collect()
}

/// The cuts of a signal fed in tap-sized frames, in seconds.
fn cuts(audio: &[f32]) -> Vec<f32> {
    let mut c = Chunker::default();
    audio
        .chunks(163)
        .flat_map(|f| c.push(f))
        .map(|at| at as f32 / RATE as f32)
        .collect()
}

fn near(got: &[f32], want: &[f32]) -> bool {
    got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.2)
}

#[test]
fn no_pause_no_cut() {
    assert!(cuts(&take_of(&[45.0], 0.2)).is_empty());
    // 300 ms is not a pause.
    assert!(cuts(&take_of(&[12.0, -0.3, 15.0, -0.3, 5.0], 0.2)).is_empty());
}

#[test]
fn a_pause_before_the_threshold_waits_for_it() {
    let audio = take_of(&[12.0, -1.0, 10.0], 0.2);
    assert!(cuts(&audio[..THRESHOLD - 160]).is_empty(), "nothing yet");
    let got = cuts(&audio);
    assert!(near(&got, &[12.25]), "{got:?}");
    // Of two passed pauses the later one.
    let got = cuts(&take_of(&[11.0, -1.0, 3.0, -1.0, 8.0], 0.2));
    assert!(near(&got, &[15.25]), "{got:?}");
}

#[test]
fn chunks_hold_the_minimum_and_later_pauses_cut_at_once() {
    // Pauses at 5 (too early), 22, 27 (only 5 s after the cut) and 35.
    let got = cuts(&take_of(
        &[5.0, -1.0, 16.0, -1.0, 4.0, -1.0, 7.0, -1.0, 2.0],
        0.2,
    ));
    assert!(near(&got, &[22.25, 35.25]), "{got:?}");
    assert!(got[1] - got[0] >= (MIN_CHUNK / RATE) as f32);
}

#[test]
fn a_quiet_microphone_still_has_pauses() {
    let audio = take_of(&[12.0, -1.0, 10.0], 0.004);
    let peak = audio::peak_window_rms(&audio, 480);
    assert!(peak < 0.003, "quiet indeed: {peak}");
    let got = cuts(&audio);
    assert!(near(&got, &[12.25]), "{got:?}");
    // And its last words count as voice; its silence does not.
    assert!(voiced(&speech(1.0, 0.004), &audio));
    assert!(!voiced(&quiet(1.0), &audio));
}

/// Noise gate or stream start: digital silence first, then speech over room noise at -61 dBFS.
#[test]
fn a_silent_start_does_not_hide_the_pauses_in_room_noise() {
    let mut x = 77u32;
    let mut audio = quiet(1.5);
    audio.extend(
        take_of(&[12.0, -1.0, 10.0, -1.0, 5.0], 0.2)
            .iter()
            .map(|s| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                s + (x as f32 / u32::MAX as f32 - 0.5) * 0.0044
            }),
    );
    let got = cuts(&audio);
    assert!(near(&got, &[13.75, 24.75]), "{got:?}");
}

/// Answers from a list (then "busy"), notes what it was asked.
#[derive(Default)]
struct Fake {
    answers: Mutex<Vec<Result<String, String>>>,
    /// Samples and prompt of every request.
    calls: Mutex<Vec<(usize, Option<String>)>>,
    prepared: Mutex<Vec<String>>,
    /// Held: a request never answers until the sender is dropped.
    hold: Mutex<Option<Receiver<()>>>,
}

fn transcript(text: String) -> Transcript {
    Transcript {
        text,
        language: Some("de".into()),
        ms: 7,
        model: Some("m.bin".into()),
    }
}

impl Fake {
    fn new(answers: &[Result<&str, &str>]) -> Arc<Self> {
        let fake = Self::default();
        *fake.answers.locked() = answers
            .iter()
            .rev()
            .map(|a| a.map(String::from).map_err(String::from))
            .collect();
        Arc::new(fake)
    }

    fn count(&self) -> usize {
        self.calls.locked().len()
    }
}

impl Backend for Fake {
    fn transcribe(&self, samples: &[f32], prompt: Option<&str>) -> Result<Transcript, String> {
        let call = (samples.len(), prompt.map(String::from));
        self.calls.locked().push(call);
        if let Some(hold) = self.hold.locked().take() {
            let _ = hold.recv();
        }
        let answer = self.answers.locked().pop();
        answer.unwrap_or(Err("busy".into())).map(transcript)
    }

    fn prepare(&self, text_so_far: &str) {
        self.prepared.locked().push(text_so_far.into());
    }
}

fn wait(what: &str, f: impl Fn() -> bool) {
    for _ in 0..2000 {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timeout: {what}");
}

/// A take whose recorder holds `heard` (16 kHz), as take number 1.
fn source_of(heard: &[f32]) -> Source {
    let heard = heard.to_vec();
    Box::new(move |from| Some((1, RATE as u32, heard[from..].to_vec())))
}

/// A running take that has read `heard`.
fn running(heard: &[f32], fake: &Arc<Fake>) -> Arc<Take> {
    let backend: Arc<dyn Backend> = fake.clone();
    let take = Take::start(source_of(heard), backend, Some("Trispr".into())).unwrap();
    wait("audio read", || {
        take.collected.locked().audio.len() == heard.len()
    });
    take
}

const WAIT: Duration = Duration::from_secs(10);

/// Two pauses past the threshold: two chunks and a rest.
fn long() -> Vec<f32> {
    take_of(&[12.0, -1.0, 10.0, -1.0, 5.0], 0.2)
}

#[test]
fn chunks_and_rest_are_joined_and_carry_the_text_on_as_prompt() {
    let audio = long();
    let fake = Fake::new(&[Ok(" First part."), Ok(" Second part."), Ok(" Third.")]);
    let take = running(&audio, &fake);
    wait("chunks done", || fake.prepared.locked().len() == 2);
    let t = take.finish(&audio, WAIT).unwrap();
    assert_eq!(t.text, "First part. Second part. Third.");
    assert_eq!(
        (t.model.as_deref(), t.language.as_deref()),
        (Some("m.bin"), Some("de"))
    );
    let calls = fake.calls.locked();
    let prompts: Vec<_> = calls.iter().map(|c| c.1.as_deref().unwrap()).collect();
    assert_eq!(
        prompts,
        [
            "Trispr",
            "First part. Trispr",
            "First part. Second part. Trispr"
        ]
    );
    let want = audio.len() - (23.25 * RATE as f32) as usize;
    assert!(
        calls[2].0.abs_diff(want) < RATE / 5,
        "{} {want}",
        calls[2].0
    );
    assert_eq!(
        *fake.prepared.locked(),
        ["First part.", "First part. Second part."]
    );
}

#[test]
fn a_rest_without_voice_is_not_transcribed() {
    let audio = take_of(&[12.0, -10.0], 0.2);
    let fake = Fake::new(&[Ok("All of it."), Ok("Thank you.")]);
    let t = running(&audio, &fake).finish(&audio, WAIT).unwrap();
    assert_eq!((t.text.as_str(), fake.count()), ("All of it.", 1));
}

#[test]
fn a_take_under_the_threshold_or_without_a_pause_gives_nothing() {
    for audio in [take_of(&[12.0, -1.0, 5.0], 0.2), take_of(&[25.0], 0.2)] {
        let fake = Fake::new(&[]);
        assert_eq!(running(&audio, &fake).finish(&audio, WAIT), None);
        assert_eq!(fake.count(), 0);
    }
}

#[test]
fn a_failed_looping_or_unpunctuated_answer_gives_the_take_up() {
    let audio = long();
    let looping = "und so weiter ".repeat(12);
    let plain = "wollte kurz den stand zum nächsten release zusammenfassen die installation läuft";
    for bad in [
        Err("engine HTTP 500: secret"),
        Ok(looping.as_str()),
        Ok(plain),
    ] {
        // As the first chunk and as the rest.
        for answers in [[bad, Ok("two"), Ok("x")], [Ok("one"), Ok("two"), bad]] {
            let fake = Fake::new(&answers);
            assert_eq!(running(&audio, &fake).finish(&audio, WAIT), None);
        }
    }
}

#[test]
fn a_busy_engine_is_tried_again() {
    let audio = take_of(&[12.0, -10.0], 0.2);
    let fake = Fake::new(&[Err("busy"), Err("busy"), Ok("At last.")]);
    let t = running(&audio, &fake).finish(&audio, WAIT).unwrap();
    assert_eq!((t.text.as_str(), fake.count()), ("At last.", 3));
}

#[test]
fn an_engine_that_never_answers_does_not_hold_the_dictation() {
    assert!(RESULT_WAIT <= Duration::from_secs(3));
    let audio = long();
    let fake = Fake::new(&[Ok("one"), Ok("two")]);
    let (release, hold) = sync_channel(1);
    *fake.hold.locked() = Some(hold);
    let take = running(&audio, &fake);
    let t = Instant::now();
    assert_eq!(take.finish(&audio, Duration::from_millis(300)), None);
    assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
    take.abandon();
    drop(release);
}

#[test]
fn audio_that_is_not_the_takes_gives_nothing() {
    let audio = long();
    let gives = |samples: &[f32]| {
        let fake = Fake::new(&[Ok("one"), Ok("two"), Ok("three")]);
        running(&audio, &fake).finish(samples, WAIT)
    };
    assert!(gives(&audio).is_some());
    // Another recording, a shorter one, and one sample that differs.
    assert_eq!(gives(&take_of(&[27.0, -1.0, 2.0], 0.1)), None);
    assert_eq!(gives(&audio[..15 * RATE]), None);
    let mut changed = audio.clone();
    changed[6 * RATE] += 1e-4;
    assert_eq!(gives(&changed), None);
}

/// Before the take starts there is nothing to read; a newer take ends the reading.
#[test]
fn only_one_take_is_read() {
    let audio = take_of(&[2.0], 0.2);
    let (mut polls, a) = (0, audio.clone());
    let source: Source = Box::new(move |_| {
        polls += 1;
        match polls {
            1 => None,
            2 => Some((4, RATE as u32, a[..RATE].to_vec())),
            _ => Some((5, RATE as u32, a.clone())),
        }
    });
    let backend: Arc<dyn Backend> = Fake::new(&[]);
    let take = Take::start(source, backend, None).unwrap();
    // The reader is gone when it has dropped its handle.
    wait("reader ends", || Arc::strong_count(&take) == 1);
    assert_eq!(take.collected.locked().audio, audio[..RATE]);
}

/// The real capture path: what is read while the take runs is, bit for bit, the start of what the
/// take hands over, in both mic modes, when reading begins before the key press and after it.
#[test]
fn audio_read_from_a_running_take_starts_the_finished_one() {
    let signal: Vec<f32> = take_of(&[9.0], 0.2).repeat(3);
    for (mode, rate) in [(MicMode::AlwaysOpen, 48_000), (MicMode::PushToTalk, 44_100)] {
        let config = AudioConfig {
            mode,
            device: None,
            preroll_ms: 1500,
        };
        let (capture, fed) = Capture::spawn_fed(config, signal.clone(), rate);
        std::thread::sleep(Duration::from_millis(1700));
        for late in [false, true] {
            let read = capture.clone();
            let source: Source = Box::new(move |from| read.take_since(from));
            let backend: Arc<dyn Backend> = Fake::new(&[]);
            if late {
                capture.start().unwrap();
                std::thread::sleep(Duration::from_millis(400));
            }
            let take = Take::start(source, backend.clone(), None).unwrap();
            if !late {
                std::thread::sleep(Duration::from_millis(250));
                capture.start().unwrap();
            }
            std::thread::sleep(Duration::from_millis(1500));
            let samples = capture.finish(0).unwrap().samples;
            take.abandon();
            let read = take.collected.locked().audio.clone();
            assert!(read.len() > RATE, "{mode:?} late={late}: {}", read.len());
            assert!(samples.starts_with(&read), "{mode:?} late={late}");
        }
        drop(fed);
    }
}

fn source(audio: &[f32], fake: &Arc<Fake>) -> Option<(Source, Arc<dyn Backend>, Option<String>)> {
    let backend: Arc<dyn Backend> = fake.clone();
    Some((source_of(audio), backend, None))
}

fn ctx() -> ModuleContext {
    ModuleContext {
        app: None,
        settings: Arc::new(SettingsStore::in_memory(Settings::default())),
        bus: Arc::new(EventBus::default()),
        data_dir: std::env::temp_dir(),
    }
}

#[test]
fn off_or_idle_means_nothing_is_read() {
    let chunking = Chunking::default();
    for s in [
        PipelineState::Idle,
        PipelineState::Transcribing,
        PipelineState::Refining,
        PipelineState::Pasting,
    ] {
        chunking.on_state(s, || panic!("subscribed in {s:?}"));
    }
    assert!(chunking.current.locked().is_none());
    // Off by default: the registry neither starts it nor asks it.
    let r = Registry::new(vec![Arc::new(Chunking::default())]);
    r.start(ctx());
    assert!(!r.infos()[0].enabled);
    assert_eq!(
        crate::core::pipeline::TextStages::take_transcript(&*r, &long()),
        None
    );
}

/// The take's session is used once and never serves a cancelled or a later take.
#[test]
fn a_session_is_used_once_and_never_leaks_into_another_take() {
    let audio = long();
    let chunking = Chunking::default();
    let start = |fake: &Arc<Fake>| {
        chunking.on_state(PipelineState::Recording, || source(&audio, fake));
        let take = chunking.current.locked().clone().unwrap();
        wait("audio read", || {
            take.collected.locked().audio.len() == audio.len()
        });
        take
    };
    // Cancelled.
    start(&Fake::new(&[Ok("one"), Ok("two")]));
    chunking.on_state(PipelineState::Idle, || None);
    assert_eq!(chunking.take_transcript(&ctx(), &audio), None);
    // Replaced before anything asked for it.
    let old = start(&Fake::new(&[Ok("one"), Ok("two")]));
    chunking.on_state(PipelineState::Recording, || None);
    assert!(old.dead.load(Ordering::SeqCst));
    assert_eq!(chunking.take_transcript(&ctx(), &audio), None);
    // Used once.
    start(&Fake::new(&[Ok("one"), Ok("two"), Ok("three")]));
    chunking.on_state(PipelineState::Transcribing, || None);
    let first = chunking.take_transcript(&ctx(), &audio);
    assert_eq!(first.unwrap().text, "one two three");
    assert_eq!(chunking.take_transcript(&ctx(), &audio), None);
}

#[test]
fn the_prompt_is_the_end_of_the_text_from_a_word_boundary() {
    assert_eq!(prompt("", None), None);
    assert_eq!(prompt("", Some("Trispr")).as_deref(), Some("Trispr"));
    assert_eq!(prompt("short text", None).as_deref(), Some("short text"));
    let long = "Übergrößenträger ".repeat(30);
    let got = prompt(&long, Some("Trispr")).unwrap();
    let tail = got.strip_suffix(" Trispr").unwrap();
    assert!(tail.chars().count() <= PROMPT_CHARS, "{tail}");
    assert!(tail.starts_with("Übergrößenträger "), "{tail}");
    assert!(
        prompt(&"ß".repeat(500), None).is_none(),
        "no boundary, no half word"
    );
}
