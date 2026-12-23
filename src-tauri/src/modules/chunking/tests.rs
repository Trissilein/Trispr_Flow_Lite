use super::chunker::{MIN_CHUNK, THRESHOLD};
use super::*;
use crate::core::audio::{resample, AudioConfig, Capture};
use crate::core::settings::{MicMode, Settings};
use crate::modules::Registry;
use std::sync::atomic::AtomicUsize;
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

/// Answers from a list (then "busy"), notes what it was asked.
#[derive(Default)]
struct Fake {
    answers: Mutex<Vec<Result<String, String>>>,
    rest_answer: Mutex<Option<String>>,
    prompts: Mutex<Vec<Option<String>>>,
    rests: Mutex<Vec<(usize, Option<String>)>>,
    prepared: Mutex<Vec<String>>,
    chunks: AtomicUsize,
    /// Held: a chunk request never answers until the sender is dropped.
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
    fn new(chunks: &[Result<&str, &str>], rest: &str) -> Arc<Self> {
        let fake = Self::default();
        *fake.answers.locked() = chunks
            .iter()
            .rev()
            .map(|a| a.map(String::from).map_err(String::from))
            .collect();
        *fake.rest_answer.locked() = Some(rest.into());
        Arc::new(fake)
    }
}

impl Backend for Fake {
    fn chunk(&self, _: &[f32], prompt: Option<&str>) -> Result<Transcript, String> {
        self.chunks.fetch_add(1, Ordering::SeqCst);
        self.prompts.locked().push(prompt.map(String::from));
        if let Some(hold) = self.hold.locked().take() {
            let _ = hold.recv();
        }
        let answer = self.answers.locked().pop();
        answer.unwrap_or(Err("busy".into())).map(transcript)
    }

    fn rest(&self, samples: &[f32], prompt: Option<&str>) -> Result<Transcript, String> {
        let prompt = prompt.map(String::from);
        self.rests.locked().push((samples.len(), prompt));
        let answer = self.rest_answer.locked().clone();
        answer.map(transcript).ok_or("engine gone".into())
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

/// A running take that has collected `heard`.
fn running(heard: &[f32], fake: &Arc<Fake>) -> Arc<Take> {
    let (tx, rx) = sync_channel(1 << 14);
    let backend: Arc<dyn Backend> = fake.clone();
    let take = Take::start(rx, backend, Some("Trispr".into())).unwrap();
    for f in heard.chunks(160) {
        tx.send(Arc::from(f)).unwrap();
    }
    wait("frames read", || {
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
    let fake = Fake::new(&[Ok(" First part."), Ok(" Second part.")], " Third.");
    let take = running(&audio, &fake);
    wait("chunks done", || fake.prepared.locked().len() == 2);
    let t = take.finish(&audio, WAIT).unwrap();
    assert_eq!(t.text, "First part. Second part. Third.");
    assert_eq!(
        (t.model.as_deref(), t.language.as_deref()),
        (Some("m.bin"), Some("de"))
    );
    assert_eq!(
        *fake.prompts.locked(),
        [Some("Trispr".into()), Some("First part. Trispr".into())]
    );
    let rests = fake.rests.locked();
    assert_eq!(rests.len(), 1);
    assert_eq!(
        rests[0].1.as_deref(),
        Some("First part. Second part. Trispr")
    );
    let want = audio.len() - (23.25 * RATE as f32) as usize;
    assert!(
        rests[0].0.abs_diff(want) < RATE / 5,
        "{} {want}",
        rests[0].0
    );
    assert_eq!(
        *fake.prepared.locked(),
        ["First part.", "First part. Second part."]
    );
}

#[test]
fn a_rest_without_voice_is_not_transcribed() {
    let audio = take_of(&[12.0, -10.0], 0.2);
    let fake = Fake::new(&[Ok("All of it.")], "Thank you.");
    let t = running(&audio, &fake).finish(&audio, WAIT).unwrap();
    assert_eq!(t.text, "All of it.");
    assert!(fake.rests.locked().is_empty());
}

#[test]
fn a_take_under_the_threshold_or_without_a_pause_gives_nothing() {
    for audio in [take_of(&[12.0, -1.0, 5.0], 0.2), take_of(&[25.0], 0.2)] {
        let fake = Fake::new(&[], "x");
        assert_eq!(running(&audio, &fake).finish(&audio, WAIT), None);
        assert_eq!(fake.chunks.load(Ordering::SeqCst), 0);
        assert!(fake.rests.locked().is_empty());
    }
}

#[test]
fn a_failed_or_looping_chunk_gives_the_take_up() {
    let audio = long();
    let looping = "und so weiter ".repeat(12);
    for first in [Err("engine HTTP 500: secret"), Ok(looping.as_str())] {
        let fake = Fake::new(&[first, Ok("two")], "x");
        assert_eq!(running(&audio, &fake).finish(&audio, WAIT), None);
        assert!(fake.rests.locked().is_empty());
    }
    // A failing rest too.
    let fake = Fake::new(&[Ok("one"), Ok("two")], "x");
    *fake.rest_answer.locked() = None;
    assert_eq!(running(&audio, &fake).finish(&audio, WAIT), None);
}

#[test]
fn a_busy_engine_is_tried_again() {
    let audio = take_of(&[12.0, -10.0], 0.2);
    let fake = Fake::new(&[Err("busy"), Err("busy"), Ok("At last.")], "");
    let t = running(&audio, &fake).finish(&audio, WAIT).unwrap();
    assert_eq!(
        (t.text.as_str(), fake.chunks.load(Ordering::SeqCst)),
        ("At last.", 3)
    );
}

#[test]
fn an_engine_that_never_answers_does_not_hold_the_dictation() {
    let audio = long();
    let fake = Fake::new(&[Ok("one"), Ok("two")], "x");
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
    // One 10 ms frame lost on the way, in the middle of the first chunk.
    let mut heard = audio.clone();
    heard.drain(6 * RATE..6 * RATE + 160);
    let fake = Fake::new(&[Ok("one"), Ok("two")], "x");
    assert_eq!(running(&heard, &fake).finish(&audio, WAIT), None);
    // Another recording altogether.
    let other = take_of(&[27.0, -1.0, 2.0], 0.1);
    let fake = Fake::new(&[Ok("one"), Ok("two")], "x");
    assert_eq!(running(&audio, &fake).finish(&other, WAIT), None);
    // A take that is shorter than what was collected.
    let fake = Fake::new(&[Ok("one"), Ok("two")], "x");
    assert_eq!(
        running(&audio, &fake).finish(&audio[..15 * RATE], WAIT),
        None
    );
    assert!(fake.rests.locked().is_empty());
}

#[test]
fn a_start_before_the_take_and_a_shifted_resampler_still_match() {
    let audio = take_of(&[5.0], 0.2);
    // The tap began 500 samples before the take did.
    let mut early = speech(0.1, 0.2)[..500].to_vec();
    early.extend_from_slice(&audio);
    assert_eq!(align::follows(&early, 0, &audio), Some(audio.len()));
    // A resampler whose phase is one device sample off (48 kHz).
    let device = resample(&audio, RATE as u32, 48_000);
    let take = resample(&device, 48_000, RATE as u32);
    let tapped = resample(&device[1..], 48_000, RATE as u32);
    let end = align::follows(&tapped[..4 * RATE], 0, &take).unwrap();
    assert!(end.abs_diff(4 * RATE) <= 1, "{end}");
}

/// The real capture path at 48 kHz (backlog, live resampler, pre-roll) in both mic modes,
/// subscribed before the take starts and then, with the resampler holding history, after it.
#[test]
fn collected_tap_audio_is_recognised_as_the_take() {
    let signal = resample(&take_of(&[9.0], 0.2), RATE as u32, 48_000);
    for mode in [MicMode::AlwaysOpen, MicMode::PushToTalk] {
        let config = AudioConfig {
            mode,
            device: None,
            preroll_ms: 1500,
        };
        let (capture, fed) = Capture::spawn_fed(config, signal.clone(), 48_000);
        std::thread::sleep(Duration::from_millis(1700));
        for late in [false, true] {
            let early = (!late).then(|| capture.tap_take(4096));
            capture.start().unwrap();
            std::thread::sleep(Duration::from_millis(if late { 500 } else { 0 }));
            let rx = early.unwrap_or_else(|| capture.tap_take(4096));
            std::thread::sleep(Duration::from_millis(2500));
            let take = capture.finish(0).unwrap().samples;
            let frames: Vec<_> = rx.try_iter().collect();
            let heard: Vec<f32> = frames.iter().flat_map(|f| f.to_vec()).collect();
            let part = &heard[..2 * RATE];
            let end = align::follows(part, frames[0].len(), &take);
            let end = end.unwrap_or_else(|| panic!("{mode:?} late={late}: not recognised"));
            assert!(end.abs_diff(part.len()) < RATE / 10, "{mode:?} {end}");
            std::thread::sleep(Duration::from_millis(200));
        }
        drop(fed);
    }
}

fn frames_of(
    audio: &[f32],
    fake: &Arc<Fake>,
) -> Option<(Frames, Arc<dyn Backend>, Option<String>)> {
    let (tx, rx) = sync_channel(1 << 14);
    for f in audio.chunks(160) {
        tx.send(Arc::from(f)).unwrap();
    }
    let backend: Arc<dyn Backend> = fake.clone();
    Some((rx, backend, None))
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
fn off_or_idle_means_no_tap_and_no_thread() {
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
        chunking.on_state(PipelineState::Recording, || frames_of(&audio, fake));
        let take = chunking.current.locked().clone().unwrap();
        wait("frames read", || {
            take.collected.locked().audio.len() == audio.len()
        });
        take
    };
    // Cancelled.
    start(&Fake::new(&[Ok("one"), Ok("two")], "x"));
    chunking.on_state(PipelineState::Idle, || None);
    assert_eq!(chunking.take_transcript(&ctx(), &audio), None);
    // Replaced before anything asked for it.
    let old = start(&Fake::new(&[Ok("one"), Ok("two")], "x"));
    chunking.on_state(PipelineState::Recording, || None);
    assert!(old.dead.load(Ordering::SeqCst));
    assert_eq!(chunking.take_transcript(&ctx(), &audio), None);
    // Used once.
    start(&Fake::new(&[Ok("one"), Ok("two")], "three"));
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
