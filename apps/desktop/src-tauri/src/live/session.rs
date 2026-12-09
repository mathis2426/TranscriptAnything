//! One live dictation session, independent of Tauri:
//!
//! ```text
//! audio source thread ──AudioSink (never blocks)──► LivePipeline (3 threads)
//!                                                         │ EventStream
//! forwarder thread: JobEvent ──► LiveOutput::job_event (UI), preview text
//!                         └────► DictationEvents ──► injection thread
//! injection thread: InjectionMachine + injector (clipboard paste / typing)
//! session thread:   starts the source, waits for the stop request, stops the
//!                   source, flushes the pipeline, then sends `End` (`Cancel`
//!                   after Escape: nothing more is injected)
//! ```
//!
//! The audio sink also measures the input level ([`LevelMeter`], every
//! 100 ms of audio) for the meter of the Dictation screen.
//!
//! Nothing here blocks the audio thread: the source only pushes into the
//! pipeline's unbounded channel, and injection (which sleeps while the target
//! application reads the clipboard) runs on its own thread.

use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use serde::Serialize;
use ta_core::audio::AudioSource;
use ta_core::cancel::CancelToken;
use ta_core::job::JobEvent;
use ta_core::transcript::{Segment, SegmentState};
use ta_dictate::{DictationEvent, InjectionAction, InjectionPolicy, MachineConfig};
use ta_pipeline::{EventStream, LiveConfig, LiveEngines, LivePipeline, Scheduling, SystemClock};

use super::settings::{AudioLevel, LevelMeter};

/// Period of the input level reports.
const LEVEL_EVERY: Duration = Duration::from_millis(100);

/// Where a session reports (Tauri events in the app, recorders in tests).
pub trait LiveOutput: Send + Sync + 'static {
    /// Every pipeline event, in order (segment revisions, warnings, erase
    /// signal, failure).
    fn job_event(&self, event: &JobEvent);
    /// Text of the floating preview window, `None` to hide it.
    fn preview(&self, text: Option<String>);
    /// Injection performed (or failed) in the focused application.
    fn injection(&self, report: &InjectionReport);
    /// Input level of the microphone, while listening. Called from the
    /// audio thread: must return quickly.
    fn level(&self, _level: &AudioLevel) {}

    /// The session is over and its pipeline flushed (called once, on the
    /// session thread, after the last event). The app saves the dictation in
    /// the library from here ([`crate::library`]). Default: nothing.
    fn session_finished(&self, _record: &SessionRecord) {}
}

/// What a finished session produced (see [`LiveOutput::session_finished`]).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRecord {
    pub job_id: String,
    pub profile: ta_core::lang::LanguageProfile,
    /// When the microphone started, in milliseconds since the Unix epoch.
    pub started_ms: i64,
    /// Seconds between the start and the stop of the microphone.
    pub duration_s: f64,
    /// Final segments of the session (empty ones included).
    pub segments: Vec<Segment>,
    /// The session could not run (e.g. no microphone).
    pub failed: bool,
}

/// Runs dictation events through the injection machine and the injector.
pub trait InjectionSink: Send + Sync + 'static {
    fn machine_config(&self) -> MachineConfig;
    /// Blocking: injecting sleeps while the target reads the clipboard.
    fn run(&self, events: Vec<DictationEvent>) -> Result<Vec<InjectionAction>, String>;
}

/// Payload of `live://injection`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InjectionReport {
    pub job_id: String,
    pub actions: Vec<InjectionAction>,
    /// French message when the injection failed.
    pub error: Option<String>,
}

/// Translates a pipeline event into injection-machine events.
///
/// `Final` revisions are only forwarded when the policy injects them
/// (`LiveTyping`, or `PerSentence` without waiting for the cleaned text):
/// otherwise the machine waits for the `Cleaned`/`Sealed` revision, which
/// the pipeline always emits for a final segment, and which comes *after*
/// the erase signal of the same segment. That is the order `ta-dictate`
/// expects ("efface ça" before the text of the utterance holding it), so the
/// erase targets the previous utterance, never the command itself.
pub fn dictation_events(event: &JobEvent, config: &MachineConfig) -> Vec<DictationEvent> {
    match event {
        JobEvent::SegmentUpdated { segment, .. } => {
            let wanted = match segment.state {
                SegmentState::Provisional => config.policy == InjectionPolicy::LiveTyping,
                SegmentState::Final => match config.policy {
                    InjectionPolicy::LiveTyping => true,
                    InjectionPolicy::PerSentence => !config.wait_for_cleaned,
                    InjectionPolicy::AtEnd => false,
                },
                SegmentState::Cleaned | SegmentState::Sealed => true,
            };
            if wanted {
                vec![DictationEvent::from_segment(segment)]
            } else {
                Vec::new()
            }
        }
        JobEvent::ErasePreviousInjection { .. } => vec![DictationEvent::Erase],
        _ => Vec::new(),
    }
}

/// Preview text: cleaned layer for cleaned segments, verbatim otherwise.
fn preview_text(segments: &std::collections::BTreeMap<u64, Segment>) -> String {
    segments
        .values()
        .map(|s| {
            if s.state >= SegmentState::Cleaned {
                s.clean()
            } else {
                s.verbatim()
            }
        })
        .filter(|t| !t.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Text shown in the preview window before the first word.
pub const LISTENING_PREVIEW: &str = "J'écoute…";

type InjectMsg = Vec<DictationEvent>;

/// Injection thread: one machine run per message, in order.
struct InjectionWorker {
    tx: Sender<InjectMsg>,
    thread: JoinHandle<()>,
}

impl InjectionWorker {
    fn spawn(sink: Arc<dyn InjectionSink>, output: Arc<dyn LiveOutput>, job_id: String) -> Self {
        let (tx, rx) = channel::<InjectMsg>();
        let thread = std::thread::Builder::new()
            .name("ta-live-inject".into())
            .spawn(move || {
                while let Ok(events) = rx.recv() {
                    let report = match sink.run(events) {
                        Ok(actions) if actions.is_empty() => continue,
                        Ok(actions) => InjectionReport {
                            job_id: job_id.clone(),
                            actions,
                            error: None,
                        },
                        Err(e) => InjectionReport {
                            job_id: job_id.clone(),
                            actions: Vec::new(),
                            error: Some(format!(
                                "Le texte n'a pas pu être inséré dans l'application active : {e}"
                            )),
                        },
                    };
                    output.injection(&report);
                }
            })
            .expect("spawn injection thread");
        Self { tx, thread }
    }

    fn send(&self, events: Vec<DictationEvent>) {
        if !events.is_empty() {
            let _ = self.tx.send(events);
        }
    }

    fn finish(self) {
        drop(self.tx);
        let _ = self.thread.join();
    }
}

/// Forwards pipeline events until the stream is closed and drained. After
/// `cancel` (Escape) nothing more goes to the injector or the preview.
fn forward(
    events: EventStream,
    output: Arc<dyn LiveOutput>,
    injector: Option<(Sender<InjectMsg>, MachineConfig)>,
    preview: bool,
    cancel: CancelToken,
) {
    let mut view = std::collections::BTreeMap::<u64, Segment>::new();
    let mut shown = String::new();
    loop {
        let Some(event) = events.recv_timeout(Duration::from_millis(100)) else {
            if events.is_closed() {
                break;
            }
            continue;
        };
        output.job_event(&event);
        if cancel.is_cancelled() {
            continue;
        }
        if let Some((tx, config)) = &injector {
            let d = dictation_events(&event, config);
            if !d.is_empty() {
                let _ = tx.send(d);
            }
        }
        if preview && let Some(seg) = event.segment() {
            let newer = view.get(&seg.id).is_none_or(|cur| seg.rev > cur.rev);
            if newer {
                view.insert(seg.id, seg.clone());
                let text = preview_text(&view);
                if text != shown && !text.is_empty() {
                    output.preview(Some(text.clone()));
                    shown = text;
                }
            }
        }
    }
}

/// Phase of a running session, reported to the manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The audio source runs: the user can speak.
    Listening,
    /// Stop requested: flushing the pipeline and injecting.
    Finishing,
}

/// What to run.
pub struct SessionSpec {
    pub config: LiveConfig,
    /// Inject the text into the focused application (shortcut sessions).
    pub inject: bool,
    /// Show the floating preview window (shortcut sessions).
    pub preview: bool,
}

/// Result of a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOutcome {
    pub segments: usize,
    /// French message when the session could not run (e.g. no microphone).
    pub error: Option<String>,
}

/// Runs a whole session on the calling thread (the session thread): starts
/// `source`, waits until `stop` is cancelled, then flushes everything.
/// `cancel` (Escape, set with `stop`) drops the text instead of injecting it.
pub fn run_session(
    spec: SessionSpec,
    engines: LiveEngines,
    mut source: Box<dyn AudioSource>,
    output: Arc<dyn LiveOutput>,
    sink: Option<Arc<dyn InjectionSink>>,
    (stop, cancel): (&CancelToken, &CancelToken),
    on_phase: &dyn Fn(Phase),
) -> SessionOutcome {
    let job_id = spec.config.job_id.clone();
    let profile = spec.config.profile.clone();
    let pipeline = LivePipeline::new(
        spec.config,
        engines,
        Arc::new(SystemClock::new()),
        Scheduling::Threaded,
    );
    let injector = sink.filter(|_| spec.inject).map(|sink| {
        let config = sink.machine_config();
        let worker = InjectionWorker::spawn(sink, Arc::clone(&output), job_id.clone());
        worker.send(vec![DictationEvent::Start]);
        (worker, config)
    });
    let forwarder = {
        let events = pipeline.events();
        let output = Arc::clone(&output);
        let inj = injector.as_ref().map(|(w, c)| (w.tx.clone(), *c));
        let preview = spec.preview;
        let cancel = cancel.clone();
        std::thread::Builder::new()
            .name("ta-live-events".into())
            .spawn(move || forward(events, output, inj, preview, cancel))
            .expect("spawn event forwarder")
    };
    if spec.preview {
        output.preview(Some(LISTENING_PREVIEW.into()));
    }

    let started_ms = ta_store::time::now_ms();
    let started = std::time::Instant::now();
    let audio_sink = {
        let mut sink = pipeline.audio_sink().into_chunk_sink();
        let output = Arc::clone(&output);
        let mut meter = LevelMeter::new(LEVEL_EVERY);
        Box::new(move |chunk: ta_core::audio::AudioChunk| {
            if let Some(level) = meter.push(&chunk.samples, chunk.sample_rate) {
                output.level(&level);
            }
            sink(chunk);
        }) as ta_core::audio::ChunkSink
    };
    let error = match source.start(audio_sink) {
        Ok(()) => {
            on_phase(Phase::Listening);
            while !stop.is_cancelled() {
                std::thread::sleep(Duration::from_millis(10));
            }
            if let Err(e) = source.stop() {
                output.job_event(&JobEvent::Warning {
                    job_id: job_id.clone(),
                    t_ms: 0.0,
                    warning: ta_core::job::JobWarning::EngineError {
                        pass: 0,
                        error: format!("arrêt du micro : {e}"),
                    },
                });
            }
            None
        }
        Err(e) => {
            let message = format!("Impossible de démarrer le micro : {e}");
            output.job_event(&JobEvent::Failed {
                job_id: job_id.clone(),
                error: message.clone(),
            });
            Some(message)
        }
    };
    let duration_s = started.elapsed().as_secs_f64();
    if cancel.is_cancelled() && spec.preview {
        output.preview(None);
    }
    on_phase(Phase::Finishing);
    let report = pipeline.finish();
    let _ = forwarder.join();
    if let Some((worker, _)) = injector {
        worker.send(vec![if error.is_some() || cancel.is_cancelled() {
            DictationEvent::Cancel
        } else {
            DictationEvent::End
        }]);
        worker.finish();
    }
    if spec.preview && !cancel.is_cancelled() {
        output.preview(None);
    }
    let outcome = SessionOutcome {
        segments: report
            .segments
            .iter()
            .filter(|s| !s.words.is_empty())
            .count(),
        error,
    };
    output.session_finished(&SessionRecord {
        job_id,
        profile,
        started_ms,
        duration_s,
        segments: report.segments,
        failed: outcome.error.is_some(),
    });
    outcome
}

/// Builds the pipeline configuration of a dictation session.
pub fn dictation_config(
    job_id: &str,
    profile: &ta_core::lang::LanguageProfile,
    slider: f32,
) -> LiveConfig {
    let mut cfg = LiveConfig::from_params(
        ta_core::latency::LiveParams::from_slider(slider),
        ta_pipeline::SessionMode::Dictation,
    );
    cfg.job_id = job_id.into();
    cfg.profile = profile.clone();
    cfg
}
