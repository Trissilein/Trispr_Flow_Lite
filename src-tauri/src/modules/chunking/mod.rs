//! Chunking: a long dictation is worked on while it is spoken. Default OFF.
//!
//! While the pipeline is `Recording`, one thread reads the take's own buffer every 100 ms and
//! cuts it at pauses (`chunker`), a second one transcribes the finished chunks as *background*
//! requests and hands the text so far to the text stages (`TextStages::prepare`). At release the
//! pipeline asks `take_transcript`: only the rest is transcribed and joined to the chunks.
//!
//! The answer is `None`, and the take goes the usual way over its whole audio, for a take under
//! the threshold or without a pause, and on any doubt: a chunk that failed or repeats itself, an
//! answer that does not come in time, or audio read here that the take's samples do not start
//! with, bit for bit (a cancelled or replaced take). A session is used once.

mod chunker;
#[cfg(test)]
mod tests;

use super::{Module, ModuleContext};
use crate::core::audio::{self, StreamResampler, TARGET_RATE};
use crate::core::cleanup;
use crate::core::detect::RATE;
use crate::core::engine::{Engine, Transcript};
use crate::core::events::{Event, EventBus};
use crate::core::pipeline::PipelineState;
use crate::core::settings::SettingsStore;
use crate::core::{spawn, Lock};
use chunker::Chunker;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const NAME: &str = "chunking";
/// How often the take's new audio is read while it records.
const POLL: Duration = Duration::from_millis(100);
/// A chunk request that finds the engine busy is tried again for this long.
const BUSY_WAIT: Duration = Duration::from_secs(5);
/// Longest wait at release for chunk requests still running.
const RESULT_WAIT: Duration = Duration::from_secs(3);
/// The end of the text so far that Whisper gets as context.
const PROMPT_CHARS: usize = 200;

/// `Capture::take_since`: the running take's number, device rate and new samples.
type Source = Box<dyn FnMut(usize) -> Option<(u64, u32, Vec<f32>)> + Send>;

/// Engine and text stages as a take sees them; a fake in tests.
trait Backend: Send + Sync {
    /// A background request: never queues (`Err("busy")`), never restarts the engine.
    fn transcribe(&self, samples: &[f32], prompt: Option<&str>) -> Result<Transcript, String>;
    fn prepare(&self, text_so_far: &str);
}

struct EngineBackend {
    engine: Arc<Engine>,
    settings: Arc<SettingsStore>,
    bus: Arc<EventBus>,
}

impl Backend for EngineBackend {
    fn transcribe(&self, samples: &[f32], prompt: Option<&str>) -> Result<Transcript, String> {
        self.engine
            .transcribe_background(&self.settings.get(), samples, prompt)
    }

    fn prepare(&self, text_so_far: &str) {
        if let Some(stages) = self.bus.stages() {
            stages.prepare(text_so_far);
        }
    }
}

#[derive(Default)]
struct Collected {
    /// The take ended: no more reading, no more cuts.
    closed: bool,
    /// At 16 kHz, from the take's first sample.
    audio: Vec<f32>,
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

/// Whisper sometimes writes a chunk in lower case without any punctuation. As the context of the next
/// chunk it would hand that style on to the whole dictation, and nothing could be refined ahead.
fn unpunctuated(text: &str) -> bool {
    let text = text.trim();
    text.split_whitespace().nth(7).is_some()
        && text.starts_with(char::is_lowercase)
        && !text.contains(['.', ',', '!', '?'])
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
        source: Source,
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
        .and_then(|()| spawn("chunk-read", move || reader.collect(source, jobs)))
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

    /// Reads the take while it records; a cut sends the chunk off. The same buffer through the
    /// same filter as the finished take (`StreamResampler` and `resample` agree bit for bit).
    fn collect(&self, mut source: Source, jobs: Sender<Vec<f32>>) {
        let mut chunker = Chunker::default();
        let (mut latched, mut read) = (None, 0);
        while !self.collected.locked().closed {
            std::thread::sleep(POLL);
            let (take, rate, new) = match source(read) {
                Some(s) if !s.2.is_empty() => s,
                Some(_) => continue,
                // Over, or (nothing read yet) not started.
                None if latched.is_some() => return,
                None => continue,
            };
            let (number, resampler) =
                latched.get_or_insert_with(|| (take, StreamResampler::new(rate, TARGET_RATE)));
            if *number != take {
                return;
            }
            read += new.len();
            let mut frame = Vec::new();
            resampler.push(&new, &mut frame);
            let mut c = self.collected.locked();
            if c.closed {
                return;
            }
            c.audio.extend_from_slice(&frame);
            for cut in chunker.push(&frame) {
                let from = c.cuts.last().copied().unwrap_or(0);
                c.cuts.push(cut);
                let _ = jobs.send(c.audio[from..cut].to_vec());
            }
        }
    }

    /// One background request; a busy engine is asked again for a while, a looping text fails.
    fn request(&self, audio: &[f32], text_so_far: &str) -> Result<Transcript, String> {
        let prompt = prompt(text_so_far, self.vocabulary.as_deref());
        let until = Instant::now() + BUSY_WAIT;
        loop {
            if self.dead.load(Ordering::Acquire) {
                return Err("cancelled".into());
            }
            match self.backend.transcribe(audio, prompt.as_deref()) {
                Err(e) if e == "busy" && Instant::now() < until => std::thread::sleep(POLL),
                Ok(t) if cleanup::has_loop(&t.text) => return Err("repeats itself".into()),
                Ok(t) if unpunctuated(&t.text) => return Err("no punctuation".into()),
                other => return other,
            }
        }
    }

    /// One chunk after the other. Returning drops `answers`: the take is given up.
    fn transcribe(&self, chunks: Receiver<Vec<f32>>, answers: Sender<Transcript>) {
        let mut text = String::new();
        while let Ok(audio) = chunks.recv() {
            match self.request(&audio, &text) {
                Ok(t) => {
                    text = join(&text, &t.text);
                    let _ = answers.send(t);
                    if !self.collected.locked().closed {
                        self.backend.prepare(&cleanup::clean(&text));
                    }
                }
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
        let (audio, cuts) = {
            let mut c = self.collected.locked();
            c.closed = true;
            (std::mem::take(&mut c.audio), std::mem::take(&mut c.cuts))
        };
        // No cut: a short take, or one without a pause.
        let from = *cuts.last()?;
        if !samples.starts_with(&audio[..from]) {
            log::warn!("chunking: the audio read is not this take's, giving up");
            return None;
        }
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
            let t = self.request(rest, &text).ok()?;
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
        subscribe: impl FnOnce() -> Option<(Source, Arc<dyn Backend>, Option<String>)>,
    ) {
        let old = match state {
            PipelineState::Recording => {
                let new = subscribe().and_then(|(s, b, v)| Take::start(s, b, v));
                std::mem::replace(&mut *self.current.locked(), new)
            }
            // Cancelled, dropped or done: nothing of it may reach a later take.
            PipelineState::Idle => self.current.locked().take(),
            // Released: stop reading, keep it for `take_transcript`.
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
                Some((
                    Box::new(move |from| capture.take_since(from)) as Source,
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
