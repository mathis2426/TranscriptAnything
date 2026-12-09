//! The 3-pass live pipeline (doc 06, §2.2).
//!
//! ```text
//! audio thread ──push_audio──► ingest channel (unbounded, never blocks)
//!                                  │
//!   pass-1 worker:  VAD on every chunk, StreamingAsr on `chunk_ms` blocks,
//!                   LocalAgreement-2 → Provisional revisions; end of
//!                   utterance (VAD silence or `max_utterance_s`) → job
//!                                  │ pass-2 queue (never drops)
//!   pass-2 worker:  AsrEngine on the utterance + context → Final revision;
//!                   schedules cleaning (queue, or rules inline if saturated)
//!                                  │ pass-3 queue (threshold → deferral)
//!   pass-3 worker:  Cleaner (rules + LLM edits) → Cleaned revision
//!   sealing:        `seal_after` after pass 2 → Sealed, no more revision
//! ```
//!
//! Every revision goes through one lock (the segment store), which assigns
//! `rev` and pushes the event to the [`EventStream`], so revisions of a
//! segment are always emitted in increasing `rev` order.
//!
//! [`Scheduling::Threaded`] runs the three workers on their own threads;
//! [`Scheduling::Manual`] runs them only when the caller asks
//! ([`LivePipeline::run_until_idle`] and friends), which, with a
//! [`crate::SimClock`], makes tests fully deterministic.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use ta_core::asr::{AsrEngine, AsrOptions, Hypothesis, StreamingAsr};
use ta_core::audio::{AudioChunk, ChunkSink, ENGINE_SAMPLE_RATE};
use ta_core::edit::validate_edits;
use ta_core::job::JobEvent;
use ta_core::latency::CleaningMode;
use ta_core::transcript::{Segment, SegmentState, Word, join_words};
use ta_core::vad::{Vad, VadEvent};

use crate::clean::{CleanInput, CleanOutput, Cleaner};
use crate::clock::Clock;
use crate::config::{LiveConfig, SaturationPolicy};
use crate::events::{EventStream, LiveWarning, Outbox, WorkQueue};
use crate::metrics::{LiveMetrics, MetricsRecorder};
use crate::stabilize::Stabilizer;

const SR: f64 = ENGINE_SAMPLE_RATE as f64;

/// The engines of one live stream.
pub struct LiveEngines {
    /// Pass 1, one instance per stream.
    pub streaming: Box<dyn StreamingAsr>,
    /// Built with [`LiveConfig::vad_config`].
    pub vad: Box<dyn Vad>,
    /// Pass 2.
    pub asr: Arc<dyn AsrEngine>,
    /// Pass 3.
    pub cleaner: Arc<dyn Cleaner>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheduling {
    /// One thread per pass (production).
    Threaded,
    /// Work runs only in `run_*` calls on the caller's thread (tests,
    /// simulation).
    Manual,
}

/// Result of [`LivePipeline::finish`].
#[derive(Debug, Clone)]
pub struct LiveReport {
    pub segments: Vec<Segment>,
    pub metrics: LiveMetrics,
}

enum Ingest {
    Audio(AudioChunk),
    Flush,
}

/// Cheap handle for the audio thread: pushing never blocks.
#[derive(Clone)]
pub struct AudioSink {
    tx: Sender<Ingest>,
}

impl AudioSink {
    pub fn push(&self, chunk: AudioChunk) {
        // A closed pipeline drops the audio.
        let _ = self.tx.send(Ingest::Audio(chunk));
    }

    /// As a `ta_core::audio::ChunkSink` for `AudioSource::start`.
    pub fn into_chunk_sink(self) -> ChunkSink {
        Box::new(move |chunk| self.push(chunk))
    }
}

struct SegEntry {
    seg: Segment,
    /// Incremented each time the verbatim changes (pass 2).
    words_version: u32,
    final_at: Option<Duration>,
    clean_pending: bool,
    llm_at_end: bool,
    /// `ErasePreviousInjection` already sent for this segment.
    erase_sent: bool,
}

#[derive(Default)]
struct Store {
    segs: BTreeMap<u64, SegEntry>,
    metrics: MetricsRecorder,
    saturated: bool,
}

struct Shared {
    cfg: LiveConfig,
    clock: Arc<dyn Clock>,
    start: Duration,
    engine_id: String,
    asr: Arc<dyn AsrEngine>,
    cleaner: Arc<dyn Cleaner>,
    store: Mutex<Store>,
    outbox: Arc<Outbox>,
    pass2_q: WorkQueue<FinalizeJob>,
    pass3_q: WorkQueue<CleanJob>,
    next_id: AtomicU64,
    bad_rate_warned: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn t_ms(&self) -> f64 {
        self.clock.now().saturating_sub(self.start).as_secs_f64() * 1000.0
    }

    fn entry<'a>(&self, st: &'a mut Store, id: u64) -> &'a mut SegEntry {
        st.segs.entry(id).or_insert_with(|| SegEntry {
            seg: Segment {
                id,
                rev: 0,
                state: SegmentState::Provisional,
                track: self.cfg.track,
                speaker: None,
                words: Vec::new(),
                stable_len: 0,
                edits: Vec::new(),
            },
            words_version: 0,
            final_at: None,
            clean_pending: false,
            llm_at_end: false,
            erase_sent: false,
        })
    }

    /// Bumps `rev` and emits the current state of segment `id`.
    fn emit(&self, st: &mut Store, id: u64) {
        let t = self.t_ms();
        let Some(e) = st.segs.get_mut(&id) else {
            return;
        };
        e.seg.rev += 1;
        let seg = e.seg.clone();
        st.metrics.on_revision(&seg, t);
        self.outbox.push(JobEvent::SegmentUpdated {
            job_id: self.cfg.job_id.clone(),
            segment: seg,
        });
    }

    fn warn(&self, st: &mut Store, warning: LiveWarning) {
        st.metrics.counters.warnings += 1;
        self.outbox.push(JobEvent::Warning {
            job_id: self.cfg.job_id.clone(),
            t_ms: self.t_ms(),
            warning,
        });
    }

    fn warn_now(&self, warning: LiveWarning) {
        let mut st = lock(&self.store);
        self.warn(&mut st, warning);
    }

    /// Pass-1 revision. Ignored once the segment is final.
    fn provisional(&self, id: u64, words: Vec<Word>, stable_len: usize) {
        let mut st = lock(&self.store);
        let e = self.entry(&mut st, id);
        if e.seg.state != SegmentState::Provisional {
            st.metrics.counters.stale_partials_ignored += 1;
            return;
        }
        let same = e.seg.stable_len == stable_len
            && e.seg.words.len() == words.len()
            && e.seg
                .words
                .iter()
                .zip(&words)
                .all(|(a, b)| a.text == b.text);
        if same || (e.seg.rev == 0 && words.is_empty()) {
            return;
        }
        e.seg.words = words;
        e.seg.stable_len = stable_len;
        self.emit(&mut st, id);
    }

    /// Applies a cleaning result computed for `words_version`.
    fn apply_clean(&self, id: u64, words_version: u32, out: CleanOutput, end_pass: bool) {
        let mut st = lock(&self.store);
        if out.llm_called {
            st.metrics.counters.llm_calls += 1;
        }
        let Some(e) = st.segs.get_mut(&id) else {
            return;
        };
        let sealed = e.seg.state == SegmentState::Sealed;
        if e.words_version != words_version || (sealed && !end_pass) {
            st.metrics.counters.stale_results_ignored += 1;
            return;
        }
        let edits = if validate_edits(&e.seg.words, &out.edits, &self.cfg.glossary).is_ok() {
            out.edits
        } else {
            Vec::new()
        };
        if end_pass && edits == e.seg.edits && e.seg.state >= SegmentState::Cleaned {
            return;
        }
        e.seg.edits = edits;
        e.clean_pending = false;
        if !sealed {
            e.seg.state = SegmentState::Cleaned;
        }
        // The erase signal goes out *before* the cleaned revision: a
        // per-sentence injector would otherwise inject this segment first
        // and then erase it instead of the previous one. Sent once per
        // segment, by whichever cleaning applies first (at `finish`, the
        // end pass can overtake the pass-2 thread's rules cleaning).
        if out.erase_previous && !e.erase_sent {
            e.erase_sent = true;
            self.outbox.push(JobEvent::ErasePreviousInjection {
                job_id: self.cfg.job_id.clone(),
                segment_id: id,
            });
        }
        self.emit(&mut st, id);
        if let Some(err) = out.llm_error {
            self.warn(
                &mut st,
                LiveWarning::EngineError {
                    pass: 3,
                    error: err,
                },
            );
        }
    }

    /// Seals the segments whose pass 2 is older than `seal_after` (or all
    /// final segments with `all`).
    fn seal_due(&self, all: bool) {
        let now = self.clock.now();
        let mut st = lock(&self.store);
        let due: Vec<u64> = st
            .segs
            .values()
            .filter(|e| e.seg.state != SegmentState::Sealed)
            .filter(|e| {
                e.final_at
                    .is_some_and(|f| all || now >= f + self.cfg.seal_after)
            })
            .map(|e| e.seg.id)
            .collect();
        for id in due {
            let e = st.segs.get_mut(&id).expect("listed above");
            if e.clean_pending {
                // Too late for a live revision: the LLM runs at the end.
                e.clean_pending = false;
                e.llm_at_end = true;
            }
            e.seg.state = SegmentState::Sealed;
            self.emit(&mut st, id);
        }
    }

    /// Updates the saturation state from the current pass-3 queue length.
    fn update_saturation(&self, st: &mut Store, len: usize) {
        let threshold = self.cfg.clean_queue_threshold;
        st.metrics.counters.max_clean_queue = st.metrics.counters.max_clean_queue.max(len);
        if !st.saturated && len >= threshold {
            st.saturated = true;
            let w = match self.cfg.saturation {
                SaturationPolicy::Defer => LiveWarning::CleaningDeferred {
                    queue_len: len,
                    threshold,
                },
                SaturationPolicy::Disable => LiveWarning::CleaningDisabled {
                    queue_len: len,
                    threshold,
                },
            };
            self.warn(st, w);
        } else if st.saturated && len <= threshold / 2 {
            st.saturated = false;
            self.warn(st, LiveWarning::CleaningResumed { queue_len: len });
        }
    }
}

struct FinalizeJob {
    id: u64,
    samples: Vec<f32>,
    t0: f64,
    /// Words whose midpoint is outside `[keep_from, keep_to)` belong to
    /// another segment.
    keep_from: f64,
    keep_to: f64,
    pass1_words: Vec<Word>,
}

struct CleanJob {
    id: u64,
    words_version: u32,
    words: Vec<Word>,
    context: Vec<Word>,
}

struct OpenUtt {
    id: u64,
    first_t0: f64,
}

/// Pass 1: VAD, streaming ASR, stabilisation, utterance cuts.
struct Pass1 {
    shared: Arc<Shared>,
    rx: Receiver<Ingest>,
    asr: Box<dyn StreamingAsr>,
    vad: Box<dyn Vad>,
    stab: Stabilizer,
    chunk_samples: usize,
    /// Samples not yet given to the streaming engine.
    pending: Vec<f32>,
    origin: Option<f64>,
    samples_in: u64,
    /// Samples given to the streaming engine since the session start.
    asr_fed: u64,
    /// Samples given to the streaming engine since its last reset.
    asr_utt_fed: u64,
    /// Stream time of the first sample given to the streaming engine since
    /// its last reset: streaming word times are relative to it
    /// (`ta_core::asr::StreamingAsr` timing rule).
    asr_base: f64,
    /// Audio since the last cut (trimmed), for pass 2.
    audio: VecDeque<f32>,
    audio_t0: f64,
    open: Option<OpenUtt>,
    vad_start: Option<f64>,
    last_cut: f64,
    /// The last cut was forced: speech continues across it.
    last_cut_forced: bool,
    flushed: bool,
}

impl Pass1 {
    /// Start of the open utterance: its first word, or the forced cut it
    /// continues from.
    fn open_start(&self, open: &OpenUtt) -> f64 {
        if self.last_cut_forced {
            self.last_cut
        } else {
            open.first_t0.max(self.last_cut)
        }
    }

    fn now_s(&self) -> f64 {
        self.origin.unwrap_or(0.0) + self.samples_in as f64 / SR
    }

    /// Processes everything already received. Returns `false` after a flush.
    fn drain(&mut self) -> bool {
        loop {
            match self.rx.try_recv() {
                Ok(msg) => {
                    if !self.handle(msg) {
                        return false;
                    }
                }
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => {
                    self.flush();
                    return false;
                }
            }
        }
    }

    fn run_thread(mut self) {
        loop {
            match self.rx.recv_timeout(Duration::from_millis(50)) {
                Ok(msg) => {
                    if !self.handle(msg) {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.flush();
                    break;
                }
            }
            self.shared.seal_due(false);
        }
        self.shared.pass2_q.close();
    }

    fn handle(&mut self, msg: Ingest) -> bool {
        match msg {
            Ingest::Audio(chunk) => {
                self.process_chunk(chunk);
                true
            }
            Ingest::Flush => {
                self.flush();
                false
            }
        }
    }

    fn process_chunk(&mut self, chunk: AudioChunk) {
        if self.flushed {
            return;
        }
        if chunk.sample_rate != ENGINE_SAMPLE_RATE {
            if !self.shared.bad_rate_warned.swap(true, Ordering::Relaxed) {
                self.shared.warn_now(LiveWarning::UnsupportedAudio {
                    sample_rate: chunk.sample_rate,
                });
            }
            return;
        }
        if self.origin.is_none() {
            self.origin = Some(chunk.t0);
            self.audio_t0 = chunk.t0;
            self.last_cut = chunk.t0;
        }
        let origin = self.origin.unwrap_or(0.0);
        self.samples_in += chunk.samples.len() as u64;
        self.audio.extend(&chunk.samples);
        let vad_events = match self.vad.push(&chunk.samples) {
            Ok(ev) => ev,
            Err(e) => {
                self.shared.warn_now(LiveWarning::EngineError {
                    pass: 1,
                    error: format!("vad: {e}"),
                });
                Vec::new()
            }
        };
        self.pending.extend_from_slice(&chunk.samples);
        while self.pending.len() >= self.chunk_samples {
            let block: Vec<f32> = self.pending.drain(..self.chunk_samples).collect();
            self.feed_asr(&block);
        }
        for ev in vad_events {
            self.on_vad(ev, origin);
        }
        if let Some(open) = &self.open {
            let start = self.open_start(open);
            let now = self.now_s();
            if now - start >= f64::from(self.shared.cfg.params.max_utterance_s) {
                self.cut(start, now, true);
            }
        }
        self.trim_audio();
    }

    fn on_vad(&mut self, ev: VadEvent, origin: f64) {
        match ev {
            VadEvent::SpeechStart { t } => self.vad_start = Some(origin + t),
            VadEvent::SpeechEnd { t } => {
                let end = origin + t;
                let start = self
                    .vad_start
                    .take()
                    .or(self.open.as_ref().map(|o| o.first_t0))
                    .unwrap_or(self.last_cut)
                    .max(self.last_cut);
                self.cut(start, end.max(start), false);
            }
        }
    }

    fn feed_asr(&mut self, block: &[f32]) {
        if block.is_empty() {
            return;
        }
        if self.asr_utt_fed == 0 {
            self.asr_base = self.origin.unwrap_or(0.0) + self.asr_fed as f64 / SR;
        }
        self.asr_fed += block.len() as u64;
        self.asr_utt_fed += block.len() as u64;
        match self.asr.push_audio(block) {
            Ok(Some(mut h)) => {
                self.to_stream_time(&mut h);
                self.on_hypothesis(&h);
            }
            Ok(None) => {}
            Err(e) => self.shared.warn_now(LiveWarning::EngineError {
                pass: 1,
                error: e.to_string(),
            }),
        }
    }

    /// Shifts utterance-relative streaming word times to stream time.
    fn to_stream_time(&self, h: &mut Hypothesis) {
        for w in &mut h.words {
            w.t0 += self.asr_base;
            w.t1 += self.asr_base;
        }
    }

    fn on_hypothesis(&mut self, h: &Hypothesis) {
        if self.open.is_none() && h.words.is_empty() {
            return;
        }
        let st = self.stab.update(h);
        if self.open.is_none() {
            let Some(first) = st.words.first() else {
                return;
            };
            self.open = Some(OpenUtt {
                id: self.shared.next_id.fetch_add(1, Ordering::Relaxed),
                first_t0: first.t0,
            });
        }
        let id = self.open.as_ref().map_or(0, |o| o.id);
        let (words, stable_len) = if self.shared.cfg.params.show_unstable_tail {
            (st.words, st.stable_len)
        } else {
            let mut w = st.words;
            w.truncate(st.stable_len);
            (w, st.stable_len)
        };
        self.shared.provisional(id, words, stable_len);
    }

    /// Ends the current utterance and queues its pass 2.
    fn cut(&mut self, start: f64, end: f64, forced: bool) {
        // The streaming engine must see all the audio up to the cut.
        if !self.pending.is_empty() {
            let rest = std::mem::take(&mut self.pending);
            self.feed_asr(&rest);
        }
        let open = self.open.take();
        let pass1_words = match self.asr.finish_utterance() {
            Ok(h) if open.is_some() => {
                let mut h = h;
                self.to_stream_time(&mut h);
                h.stable_len = h.words.len();
                self.stab.update(&h).words
            }
            Ok(_) => Vec::new(),
            Err(e) => {
                self.shared.warn_now(LiveWarning::EngineError {
                    pass: 1,
                    error: e.to_string(),
                });
                self.stab.committed().to_vec()
            }
        };
        self.asr.reset();
        self.asr_utt_fed = 0;
        self.stab.reset();
        let (min_utterance_s, pad_s) = (self.shared.cfg.min_utterance_s, self.shared.cfg.pad_s);
        if open.is_none() && end - start < min_utterance_s {
            self.last_cut = self.last_cut.max(end);
            self.last_cut_forced = false;
            self.drop_audio_before(self.last_cut);
            return;
        }
        let id = open.map_or_else(
            || self.shared.next_id.fetch_add(1, Ordering::Relaxed),
            |o| o.id,
        );
        let now = self.now_s();
        // After a forced cut, the audio since that cut belongs to this
        // utterance (a word may straddle the cut).
        let lo = if self.last_cut_forced {
            self.last_cut
        } else {
            start - pad_s
        }
        .max(self.audio_t0);
        let hi = (end + pad_s).min(now);
        let samples = self.audio_range(lo, hi);
        let keep_from = self.last_cut;
        let new_cut = if forced { now } else { end };
        {
            let mut st = lock(&self.shared.store);
            st.metrics.on_cut(id, start, end, forced);
            let len = self.shared.pass2_q.len() + 1;
            st.metrics.counters.max_pass2_queue = st.metrics.counters.max_pass2_queue.max(len);
        }
        self.shared.pass2_q.push(FinalizeJob {
            id,
            samples,
            t0: lo,
            keep_from,
            keep_to: if forced { now } else { f64::INFINITY },
            pass1_words,
        });
        self.last_cut = new_cut;
        self.last_cut_forced = forced;
        self.drop_audio_before(new_cut);
    }

    fn audio_range(&self, lo: f64, hi: f64) -> Vec<f32> {
        let a = ((lo - self.audio_t0) * SR).round().max(0.0) as usize;
        let b = (((hi - self.audio_t0) * SR).round().max(0.0) as usize).min(self.audio.len());
        self.audio.range(a.min(b)..b).copied().collect()
    }

    fn drop_audio_before(&mut self, t: f64) {
        let n = (((t - self.audio_t0) * SR).round().max(0.0) as usize).min(self.audio.len());
        self.audio.drain(..n);
        self.audio_t0 += n as f64 / SR;
    }

    /// Keeps at most one maximal utterance of audio (plus margins).
    fn trim_audio(&mut self) {
        let p = &self.shared.cfg.params;
        let keep_s = f64::from(p.max_utterance_s) + f64::from(p.end_silence_ms) / 1000.0 + 2.0;
        let max = (keep_s * SR) as usize;
        if self.audio.len() > max {
            let t = self.audio_t0 + (self.audio.len() - max) as f64 / SR;
            self.drop_audio_before(t);
        }
    }

    fn flush(&mut self) {
        if self.flushed {
            return;
        }
        self.flushed = true;
        let origin = self.origin.unwrap_or(0.0);
        if !self.pending.is_empty() {
            let rest = std::mem::take(&mut self.pending);
            self.feed_asr(&rest);
        }
        for ev in self.vad.flush() {
            self.on_vad(ev, origin);
        }
        if let Some(open) = &self.open {
            let start = self.open_start(open);
            let now = self.now_s();
            self.cut(start, now, false);
        }
    }
}

/// Pass 2: final verbatim, then cleaning scheduling.
struct Pass2 {
    shared: Arc<Shared>,
    history: VecDeque<String>,
    prev_words: Vec<Word>,
}

impl Pass2 {
    fn run_thread(mut self) {
        while let Some(job) = self.shared.pass2_q.pop_blocking() {
            self.process(job);
            self.shared.seal_due(false);
        }
        self.shared.pass3_q.close();
    }

    fn process(&mut self, job: FinalizeJob) {
        let sh = Arc::clone(&self.shared);
        let cfg = &sh.cfg;
        let n = cfg.context_utterances;
        let context = (n > 0 && !self.history.is_empty()).then(|| {
            let skip = self.history.len().saturating_sub(n);
            self.history
                .iter()
                .skip(skip)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ")
        });
        let opts = AsrOptions {
            profile: cfg.profile.clone(),
            context,
            glossary: if cfg.pass2_glossary {
                cfg.glossary.clone()
            } else {
                Vec::new()
            },
        };
        let mut words = match sh.asr.transcribe(&job.samples, job.t0, &opts) {
            Ok(out) => out
                .words
                .into_iter()
                .filter(|w| {
                    let mid = (w.t0 + w.t1) / 2.0;
                    mid >= job.keep_from - 1e-6 && mid < job.keep_to
                })
                .collect(),
            Err(e) => {
                sh.warn_now(LiveWarning::EngineError {
                    pass: 2,
                    error: e.to_string(),
                });
                Vec::new()
            }
        };
        if words.is_empty() {
            words = job.pass1_words;
        }

        let version;
        {
            let mut st = lock(&sh.store);
            let e = sh.entry(&mut st, job.id);
            if e.seg.state != SegmentState::Provisional {
                st.metrics.counters.stale_results_ignored += 1;
                return;
            }
            e.seg.words = words.clone();
            e.seg.stable_len = words.len();
            e.seg.edits.clear();
            e.seg.state = SegmentState::Final;
            e.words_version += 1;
            e.final_at = Some(sh.clock.now());
            version = e.words_version;
            if words.is_empty() && e.seg.rev == 0 {
                // Nothing was ever shown and nothing was heard.
                st.segs.remove(&job.id);
                return;
            }
            sh.emit(&mut st, job.id);
            if words.is_empty() {
                // Retract what pass 1 showed: final and empty.
                let e = sh.entry(&mut st, job.id);
                e.seg.state = SegmentState::Sealed;
                sh.emit(&mut st, job.id);
                return;
            }
        }

        let context_words = if cfg.params.cleaning == CleaningMode::LlmTwoSentences {
            std::mem::take(&mut self.prev_words)
        } else {
            Vec::new()
        };
        self.history
            .push_back(join_words(words.iter().map(|w| w.text.as_str())));
        while self.history.len() > 2 {
            self.history.pop_front();
        }
        self.prev_words.clone_from(&words);

        let queue_len = sh.pass3_q.len();
        let llm_live = cfg.uses_live_llm() && {
            let mut st = lock(&sh.store);
            sh.update_saturation(&mut st, queue_len);
            !st.saturated
        };
        if llm_live {
            {
                let mut st = lock(&sh.store);
                if let Some(e) = st.segs.get_mut(&job.id) {
                    e.clean_pending = true;
                }
                let len = queue_len + 1;
                st.metrics.counters.max_clean_queue = st.metrics.counters.max_clean_queue.max(len);
            }
            sh.pass3_q.push(CleanJob {
                id: job.id,
                words_version: version,
                words,
                context: context_words,
            });
            return;
        }
        // Rules now (pass 3a, microseconds), on this thread.
        let out = sh.cleaner.clean(&CleanInput {
            words: &words,
            context: &[],
            use_llm: false,
        });
        {
            let mut st = lock(&sh.store);
            let deferred = !cfg.uses_live_llm() || cfg.saturation == SaturationPolicy::Defer;
            if let Some(e) = st.segs.get_mut(&job.id) {
                e.llm_at_end = deferred;
            }
            if cfg.uses_live_llm() {
                let c = &mut st.metrics.counters;
                if deferred {
                    c.cleanings_deferred += 1;
                } else {
                    c.cleanings_disabled += 1;
                }
            }
            if let Some(u) = st.metrics.utts.get_mut(&job.id) {
                u.llm_deferred = deferred;
            }
        }
        sh.apply_clean(job.id, version, out, false);
    }
}

/// Pass 3: LLM cleaning.
struct Pass3 {
    shared: Arc<Shared>,
}

impl Pass3 {
    fn run_thread(self) {
        while let Some(job) = self.shared.pass3_q.pop_blocking() {
            self.process(job);
            self.shared.seal_due(false);
        }
    }

    fn process(&self, job: CleanJob) {
        let sh = &self.shared;
        let still_wanted = {
            let st = lock(&sh.store);
            st.segs.get(&job.id).is_some_and(|e| {
                e.words_version == job.words_version && e.seg.state != SegmentState::Sealed
            })
        };
        if still_wanted {
            let out = sh.cleaner.clean(&CleanInput {
                words: &job.words,
                context: &job.context,
                use_llm: true,
            });
            sh.apply_clean(job.id, job.words_version, out, false);
        } else {
            lock(&sh.store).metrics.counters.stale_results_ignored += 1;
        }
        let len = sh.pass3_q.len();
        let mut st = lock(&sh.store);
        sh.update_saturation(&mut st, len);
    }
}

enum Runtime {
    Threaded(Vec<JoinHandle<()>>),
    Manual {
        pass1: Box<Pass1>,
        pass2: Pass2,
        pass3: Pass3,
    },
    Finished,
}

/// Live pipeline for one audio track. See the module documentation.
pub struct LivePipeline {
    shared: Arc<Shared>,
    tx: Sender<Ingest>,
    rt: Runtime,
}

impl LivePipeline {
    pub fn new(
        cfg: LiveConfig,
        engines: LiveEngines,
        clock: Arc<dyn Clock>,
        scheduling: Scheduling,
    ) -> Self {
        let engine_id = format!(
            "{}+{}",
            engines.streaming.info().model_id,
            engines.asr.info().model_id
        );
        let chunk_samples = cfg.chunk_samples();
        let stab = Stabilizer::new(cfg.stability);
        let shared = Arc::new(Shared {
            start: clock.now(),
            clock,
            engine_id,
            asr: engines.asr,
            cleaner: engines.cleaner,
            store: Mutex::new(Store::default()),
            outbox: Arc::new(Outbox::new()),
            pass2_q: WorkQueue::new(),
            pass3_q: WorkQueue::new(),
            next_id: AtomicU64::new(1),
            bad_rate_warned: AtomicBool::new(false),
            cfg,
        });
        let (tx, rx) = channel();
        let pass1 = Pass1 {
            shared: Arc::clone(&shared),
            rx,
            asr: engines.streaming,
            vad: engines.vad,
            stab,
            chunk_samples,
            pending: Vec::new(),
            origin: None,
            samples_in: 0,
            asr_fed: 0,
            asr_utt_fed: 0,
            asr_base: 0.0,
            audio: VecDeque::new(),
            audio_t0: 0.0,
            open: None,
            vad_start: None,
            last_cut: 0.0,
            last_cut_forced: false,
            flushed: false,
        };
        let pass2 = Pass2 {
            shared: Arc::clone(&shared),
            history: VecDeque::new(),
            prev_words: Vec::new(),
        };
        let pass3 = Pass3 {
            shared: Arc::clone(&shared),
        };
        let rt = match scheduling {
            Scheduling::Manual => Runtime::Manual {
                pass1: Box::new(pass1),
                pass2,
                pass3,
            },
            Scheduling::Threaded => {
                let spawn = |name: &str, f: Box<dyn FnOnce() + Send>| {
                    std::thread::Builder::new()
                        .name(name.into())
                        .spawn(f)
                        .expect("spawn live pipeline worker")
                };
                Runtime::Threaded(vec![
                    spawn("ta-live-pass1", Box::new(move || pass1.run_thread())),
                    spawn("ta-live-pass2", Box::new(move || pass2.run_thread())),
                    spawn("ta-live-pass3", Box::new(move || pass3.run_thread())),
                ])
            }
        };
        Self { shared, tx, rt }
    }

    pub fn config(&self) -> &LiveConfig {
        &self.shared.cfg
    }

    /// Queues audio (16 kHz mono). Never blocks; callable from any thread
    /// through [`LivePipeline::audio_sink`].
    pub fn push_audio(&self, chunk: AudioChunk) {
        let _ = self.tx.send(Ingest::Audio(chunk));
    }

    pub fn audio_sink(&self) -> AudioSink {
        AudioSink {
            tx: self.tx.clone(),
        }
    }

    /// The output events (segment revisions and notices).
    pub fn events(&self) -> EventStream {
        EventStream {
            outbox: Arc::clone(&self.shared.outbox),
        }
    }

    pub fn metrics(&self) -> LiveMetrics {
        lock(&self.shared.store).metrics.snapshot(
            self.shared.cfg.preset_label.clone(),
            self.shared.engine_id.clone(),
        )
    }

    /// Current state of every segment.
    pub fn segments(&self) -> Vec<Segment> {
        lock(&self.shared.store)
            .segs
            .values()
            .map(|e| e.seg.clone())
            .collect()
    }

    /// Pending LLM cleanings.
    pub fn clean_queue_len(&self) -> usize {
        self.shared.pass3_q.len()
    }

    /// Manual mode: runs pass 1 on all received audio. Returns whether
    /// anything was processed.
    pub fn run_pass1(&mut self) -> bool {
        if let Runtime::Manual { pass1, .. } = &mut self.rt {
            let before = self.shared.pass2_q.len();
            let had_audio = pass1.samples_in;
            pass1.drain();
            return pass1.samples_in != had_audio || self.shared.pass2_q.len() != before;
        }
        false
    }

    /// Manual mode: runs up to `max` pass-2 jobs.
    pub fn run_pass2(&mut self, max: usize) -> usize {
        let mut n = 0;
        if let Runtime::Manual { pass2, .. } = &mut self.rt {
            while n < max {
                let Some(job) = self.shared.pass2_q.try_pop() else {
                    break;
                };
                pass2.process(job);
                n += 1;
            }
        }
        n
    }

    /// Manual mode: runs up to `max` pass-3 jobs.
    pub fn run_pass3(&mut self, max: usize) -> usize {
        let mut n = 0;
        if let Runtime::Manual { pass3, .. } = &self.rt {
            while n < max {
                let Some(job) = self.shared.pass3_q.try_pop() else {
                    break;
                };
                pass3.process(job);
                n += 1;
            }
        }
        n
    }

    /// Seals the segments that are due (manual mode; workers do it
    /// themselves in threaded mode).
    pub fn tick(&self) {
        self.shared.seal_due(false);
    }

    /// Manual mode: runs every pass until no work is left, then seals.
    pub fn run_until_idle(&mut self) {
        loop {
            let a = self.run_pass1();
            let b = self.run_pass2(usize::MAX);
            let c = self.run_pass3(usize::MAX);
            if !a && b == 0 && c == 0 {
                break;
            }
        }
        self.tick();
    }

    /// Ends the session: flushes the audio, drains every queue, runs the
    /// end-of-session LLM pass (preset Instant, deferred cleanings), seals
    /// every segment and closes the event stream.
    ///
    /// The end pass is the only revision allowed on an already sealed
    /// segment (it keeps the `Sealed` state).
    pub fn finish(mut self) -> LiveReport {
        let _ = self.tx.send(Ingest::Flush);
        match std::mem::replace(&mut self.rt, Runtime::Finished) {
            Runtime::Threaded(handles) => {
                for h in handles {
                    let _ = h.join();
                }
            }
            Runtime::Manual {
                mut pass1,
                mut pass2,
                pass3,
            } => {
                pass1.drain();
                pass1.flush();
                while let Some(job) = self.shared.pass2_q.try_pop() {
                    pass2.process(job);
                }
                while let Some(job) = self.shared.pass3_q.try_pop() {
                    pass3.process(job);
                }
            }
            Runtime::Finished => {}
        }
        self.end_pass();
        self.shared.seal_due(true);
        self.shared.outbox.close();
        LiveReport {
            segments: self.segments(),
            metrics: self.metrics(),
        }
    }

    fn end_pass(&self) {
        let sh = &self.shared;
        let todo: Vec<(u64, u32, Vec<Word>, Vec<Word>)> = {
            let st = lock(&sh.store);
            let mut prev: Vec<Word> = Vec::new();
            let mut todo = Vec::new();
            for e in st.segs.values() {
                if e.llm_at_end && !e.seg.words.is_empty() {
                    let context = if sh.cfg.params.cleaning == CleaningMode::LlmTwoSentences {
                        prev.clone()
                    } else {
                        Vec::new()
                    };
                    todo.push((e.seg.id, e.words_version, e.seg.words.clone(), context));
                }
                prev.clone_from(&e.seg.words);
            }
            todo
        };
        for (id, version, words, context) in todo {
            let out = sh.cleaner.clean(&CleanInput {
                words: &words,
                context: &context,
                use_llm: true,
            });
            sh.apply_clean(id, version, out, true);
        }
    }
}

impl Drop for LivePipeline {
    fn drop(&mut self) {
        if let Runtime::Threaded(handles) = std::mem::replace(&mut self.rt, Runtime::Finished) {
            let _ = self.tx.send(Ingest::Flush);
            for h in handles {
                let _ = h.join();
            }
            self.shared.outbox.close();
        }
    }
}
