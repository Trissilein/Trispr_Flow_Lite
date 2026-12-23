//! Chunking: a long dictation is worked on while it is spoken. Default OFF.
//!
//! While the pipeline is `Recording`, one thread blocks on the capture tap and cuts the take at
//! pauses (`chunker`), a second one transcribes the finished chunks as *background* requests and
//! hands the text so far to the text stages (`TextStages::prepare`). At release the pipeline asks
//! `take_transcript`: only the rest is transcribed and joined to the chunks.
//!
//! The answer is `None`, and the take goes the usual way over its whole audio, for a take under
//! the threshold or without a pause, and on any doubt: a chunk that failed or repeats itself, an
//! answer that does not come in time, or collected audio that is not the take's (`align`: a lagged
//! module thread, a dropped frame, a cancelled or replaced take). A session is used once.

mod align;
mod chunker;
#[cfg(test)]
mod tests;

use super::{Module, ModuleContext};
use crate::core::audio;
use crate::core::cleanup;
use crate::core::detect::RATE;
use crate::core::engine::{Engine, Transcript};
use crate::core::events::{Event, EventBus};
use crate::core::pipeline::PipelineState;
use crate::core::settings::SettingsStore;
use crate::core::{spawn, Lock};
use chunker::Chunker;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const NAME: &str = "chunking";
/// Frames the tap may hold (about 10 s); the reader never waits for a request.
const TAP_FRAMES: usize = 1024;
/// How often a thread looks whether its take ended (mic mode B: no frames after it).
const STOP_POLL: Duration = Duration::from_millis(100);
/// A chunk request that finds the engine busy is tried again for this long.
const BUSY_WAIT: Duration = Duration::from_secs(5);
/// Longest wait at release for chunk requests still running.
const RESULT_WAIT: Duration = Duration::from_secs(15);
/// The end of the text so far that Whisper gets as context.
const PROMPT_CHARS: usize = 200;

type Frames = Receiver<Arc<[f32]>>;

/// Engine and text stages as a take sees them; a fake in tests.
trait Backend: Send + Sync {
    /// A finished chunk, during the take: never queues (`Err("busy")`).
    fn chunk(&self, samples: &[f32], prompt: Option<&str>) -> Result<Transcript, String>;
    /// The rest, after the release: a dictation request like any other.
    fn rest(&self, samples: &[f32], prompt: Option<&str>) -> Result<Transcript, String>;
    fn prepare(&self, text_so_far: &str);
}

struct EngineBackend {
    engine: Arc<Engine>,
    settings: Arc<SettingsStore>,
    bus: Arc<EventBus>,
}

impl Backend for EngineBackend {
    fn chunk(&self, samples: &[f32], prompt: Option<&str>) -> Result<Transcript, String> {
        self.engine
            .transcribe_background(&self.settings.get(), samples, prompt)
    }

    fn rest(&self, samples: &[f32], prompt: Option<&str>) -> Result<Transcript, String> {
        self.engine
            .transcribe_with(&self.settings.get(), samples, prompt, &|| {})
    }

    fn prepare(&self, text_so_far: &str) {
        if let Some(stages) = self.bus.stages() {
            stages.prepare(text_so_far);
        }
    }
}

#[derive(Default)]
struct Collected {
    /// The take ended: no more frames, no more cuts.
    closed: bool,
    audio: Vec<f32>,
    /// Length of the first frame, which is what the take already held (the backlog).
    seam: usize,
    cuts: Vec<usize>,
}

/// One take.
struct Take {
    backend: Arc<dyn Backend>,
    vocabulary: Option<String>,
    /// Cancelled, replaced or used up: no further request.
    dead: AtomicBool,
    collected: Mutex<Collected>,
    /// One transcript per cut, in order; it ends early when a chunk failed.
    results: Mutex<Receiver<Transcript>>,
}

fn join(a: &str, b: &str) -> String {
    format!("{} {}", a.trim(), b.trim()).trim().to_string()
}

/// The last `PROMPT_CHARS` of the text so far, from a word boundary, then the vocabulary.
fn prompt(text: &str, vocabulary: Option<&str>) -> Option<String> {
    let start = text.char_indices().rev().nth(PROMPT_CHARS - 1);
    let start = start.map_or(0, |c| c.0);
    let mut tail = &text[start..];
    if start > 0 && !text[..start].ends_with(' ') {
        tail = tail.split_once(' ').map_or("", |t| t.1);
    }
    let prompt = join(tail, vocabulary.unwrap_or(""));
    (!prompt.is_empty()).then_some(prompt)
}

/// Voice-like sound in `rest`, judged against the take's own loudness: a quiet microphone must
/// not lose its last words.
fn voiced(rest: &[f32], take: &[f32]) -> bool {
    let gain = (0.1 / audio::peak_window_rms(take, RATE * 30 / 1000)).max(1.0);
    let boosted: Vec<f32> = rest.iter().map(|s| s * gain).collect();
    audio::voiced_ms(&boosted) > 0
}

impl Take {
    fn start(
        frames: Frames,
        backend: Arc<dyn Backend>,
        vocabulary: Option<String>,
    ) -> Option<Arc<Take>> {
        let (jobs, chunks) = channel();
        let (answers, results) = channel();
        let take = Arc::new(Take {
            backend,
            vocabulary,
            dead: AtomicBool::new(false),
            collected: Mutex::default(),
            results: Mutex::new(results),
        });
        let (reader, requester) = (take.clone(), take.clone());
        spawn("chunk-request", move || {
            requester.transcribe(chunks, answers)
        })
        .and_then(|()| spawn("chunk-tap", move || reader.collect(frames, jobs)))
        .map_err(|e| log::warn!("chunking: no thread for this take: {e}"))
        .ok()
        .map(|()| take)
    }

    fn close(&self) {
        self.collected.locked().closed = true;
    }

    fn abandon(&self) {
        self.dead.store(true, Ordering::Release);
        self.close();
    }

    /// Blocks on the tap until the take ends; a cut sends the chunk off.
    fn collect(&self, frames: Frames, jobs: Sender<Vec<f32>>) {
        let mut chunker = Chunker::default();
        loop {
            let frame = match frames.recv_timeout(STOP_POLL) {
                Ok(f) => Some(f),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let mut c = self.collected.locked();
            if c.closed {
                return;
            }
            let Some(frame) = frame else { continue };
            if c.audio.is_empty() {
                c.seam = frame.len();
            }
            c.audio.extend_from_slice(&frame);
            for cut in chunker.push(&frame) {
                let from = c.cuts.last().copied().unwrap_or(0);
                c.cuts.push(cut);
                let _ = jobs.send(c.audio[from..cut].to_vec());
            }
        }
    }

    /// One chunk after the other. Returning drops `answers`: the take is given up.
    fn transcribe(&self, chunks: Receiver<Vec<f32>>, answers: Sender<Transcript>) {
        let mut text = String::new();
        while let Ok(audio) = chunks.recv() {
            let prompt = prompt(&text, self.vocabulary.as_deref());
            let until = Instant::now() + BUSY_WAIT;
            let answer = loop {
                if self.dead.load(Ordering::Acquire) {
                    return;
                }
                match self.backend.chunk(&audio, prompt.as_deref()) {
                    Err(e) if e == "busy" && Instant::now() < until => {
                        std::thread::sleep(STOP_POLL)
                    }
                    other => break other,
                }
            };
            match answer {
                Ok(t) if !cleanup::has_loop(&t.text) => {
                    text = join(&text, &t.text);
                    let _ = answers.send(t);
                    if !self.collected.locked().closed {
                        self.backend.prepare(&cleanup::clean(&text));
                    }
                }
                Ok(_) => return log::warn!("chunking: a chunk repeats itself, giving up"),
                // Only the kind of the error: the rest may quote the dictation.
                Err(e) => {
                    let kind = e.split(':').next().unwrap_or("");
                    return log::warn!("chunking: a chunk failed ({kind}), giving up");
                }
            }
        }
    }

    /// The transcript of the take in `samples`, or `None` for the usual single pass.
    fn finish(&self, samples: &[f32], wait: Duration) -> Option<Transcript> {
        let released = Instant::now();
        let (audio, seam, cuts) = {
            let mut c = self.collected.locked();
            c.closed = true;
            (
                std::mem::take(&mut c.audio),
                c.seam,
                std::mem::take(&mut c.cuts),
            )
        };
        // No cut: a short take, or one without a pause.
        let Some(from) = align::follows(&audio[..*cuts.last()?], seam, samples) else {
            log::warn!("chunking: the collected audio is not this take's, giving up");
            return None;
        };
        let results = self.results.locked();
        let (mut text, mut last) = (String::new(), None);
        for _ in &cuts {
            let left = (released + wait).saturating_duration_since(Instant::now());
            let Ok(t) = results.recv_timeout(left) else {
                log::warn!("chunking: a chunk has no transcript, giving up");
                return None;
            };
            text = join(&text, &t.text);
            last = Some(t);
        }
        let rest = &samples[from..];
        if voiced(rest, samples) {
            let prompt = prompt(&text, self.vocabulary.as_deref());
            let t = self.backend.rest(rest, prompt.as_deref()).ok()?;
            if cleanup::has_loop(&t.text) {
                return None;
            }
            text = join(&text, &t.text);
            last = Some(t);
        }
        if text.is_empty() || cleanup::has_loop(&text) {
            return None;
        }
        let ms = released.elapsed().as_millis() as u64;
        log::info!(
            "chunking: {} chunks ready, {} ms of audio left at release, {ms} ms",
            cuts.len(),
            rest.len() * 1000 / RATE
        );
        Some(Transcript { text, ms, ..last? })
    }
}

#[derive(Default)]
pub struct Chunking {
    /// The take that runs or waits for `take_transcript`.
    current: Mutex<Option<Arc<Take>>>,
}

impl Chunking {
    /// React to a pipeline state. `subscribe` is called only when a take starts.
    fn on_state(
        &self,
        state: PipelineState,
        subscribe: impl FnOnce() -> Option<(Frames, Arc<dyn Backend>, Option<String>)>,
    ) {
        let old = match state {
            PipelineState::Recording => {
                let new = subscribe().and_then(|(f, b, v)| Take::start(f, b, v));
                std::mem::replace(&mut *self.current.locked(), new)
            }
            // Cancelled, dropped or done: nothing of it may reach a later take.
            PipelineState::Idle => self.current.locked().take(),
            // Released: stop collecting, keep it for `take_transcript`.
            _ => {
                if let Some(t) = self.current.locked().as_ref() {
                    t.close();
                }
                None
            }
        };
        if let Some(t) = old {
            t.abandon();
        }
    }
}

impl Module for Chunking {
    fn name(&self) -> &'static str {
        NAME
    }

    fn default_enabled(&self) -> bool {
        false
    }

    fn on_event(&self, ctx: &ModuleContext, event: &Event) {
        if let Event::StateChanged { state } = event {
            self.on_state(*state, || {
                let (capture, engine) = (ctx.capture()?, ctx.engine()?);
                let backend = EngineBackend {
                    engine,
                    settings: ctx.settings.clone(),
                    bus: ctx.bus.clone(),
                };
                // tap_take: what the take already holds comes first (pre-roll).
                Some((
                    capture.tap_take(TAP_FRAMES),
                    Arc::new(backend) as Arc<dyn Backend>,
                    ctx.engine_prompt(),
                ))
            });
        }
    }

    fn take_transcript(&self, _ctx: &ModuleContext, samples: &[f32]) -> Option<Transcript> {
        let take = self.current.locked().take()?;
        let transcript = take.finish(samples, RESULT_WAIT);
        take.abandon();
        transcript
    }

    fn shutdown(&self, _ctx: &ModuleContext) {
        self.on_state(PipelineState::Idle, || None);
    }
}
