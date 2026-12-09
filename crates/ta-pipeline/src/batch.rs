//! Batch transcription of a whole file (lots 2.2 / 2.3): « Un fichier ou une
//! vidéo ».
//!
//! ```text
//! BatchAudio (16 kHz mono, streamed) ──► Vad (Silero) ──► utterances
//!   utterances merged into segments of ≈ `target_segment_s` (split above
//!   `max_segment_s`) ──► AsrEngine (profile engine)
//!   French / English: anti-drift guard (`ta_asr::guard`) → re-decode with
//!   the fallback engine (Qwen3-ASR) when the segment drifts
//!   ──► Segment (state `Final`) ──► Transcript
//! ```
//!
//! The audio is read block by block and only the audio of the utterances not
//! transcribed yet is kept in memory (a few tens of seconds), so a long file
//! is never loaded at once. Events: [`JobEvent::Progress`]
//! (`Stage::Transcribing`), [`JobEvent::SegmentUpdated`] for every segment
//! as soon as it is transcribed, [`JobEvent::Warning`] when an engine fails
//! on a segment (the segment is skipped), then [`JobEvent::Completed`] or
//! [`JobEvent::Failed`]. Cancellation: [`CancelToken`], checked between
//! blocks and between segments.
//!
//! No diarisation and no summary yet (lots 2.4 / 2.5): `speakers` is empty,
//! `summary` is `None`.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use ta_asr::guard::{self, DriftGuardConfig};
use ta_asr::resample::Resampler;
use ta_core::asr::{AsrEngine, AsrOptions, AsrOutput};
use ta_core::audio::{ENGINE_SAMPLE_RATE, Track};
use ta_core::cancel::CancelToken;
use ta_core::job::{JobEvent, JobWarning, Stage};
use ta_core::lang::LanguageProfile;
use ta_core::transcript::{
    Chapter, Provenance, Segment, SegmentState, SourceKind, Transcript, join_words,
};
use ta_core::vad::{Vad, VadConfig, VadEvent};
use ta_core::{Error, Result};

const SR: f64 = ENGINE_SAMPLE_RATE as f64;

// ---------------------------------------------------------------------------
// Audio input
// ---------------------------------------------------------------------------

/// Mono 16 kHz audio read block by block.
pub trait BatchAudio: Send {
    /// Appends at most `max` samples to `out`; returns how many were
    /// appended, `0` at the end of the audio.
    fn read(&mut self, out: &mut Vec<f32>, max: usize) -> Result<usize>;
    /// Total duration, in seconds, when known.
    fn duration_s(&self) -> Option<f64>;
}

/// Audio already in memory (tests, short clips).
pub struct MemoryAudio {
    samples: Vec<f32>,
    pos: usize,
}

impl MemoryAudio {
    /// `samples` are mono at 16 kHz.
    pub fn new(samples: Vec<f32>) -> Self {
        Self { samples, pos: 0 }
    }
}

impl BatchAudio for MemoryAudio {
    fn read(&mut self, out: &mut Vec<f32>, max: usize) -> Result<usize> {
        let n = max.min(self.samples.len() - self.pos);
        out.extend_from_slice(&self.samples[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }

    fn duration_s(&self) -> Option<f64> {
        Some(self.samples.len() as f64 / SR)
    }
}

/// A PCM WAV file (integer 8–32 bits or float 32 bits, any rate, any number
/// of channels) streamed as mono 16 kHz: channels are averaged, the rate is
/// converted on the fly ([`Resampler`]). ffmpeg's output (16 kHz mono s16le)
/// goes straight through.
pub struct WavAudio {
    reader: hound::WavReader<BufReader<File>>,
    channels: usize,
    float: bool,
    /// Scale of integer samples to `[-1, 1]`.
    scale: f32,
    resampler: Option<Resampler>,
    /// Converted samples not handed out yet.
    ready: Vec<f32>,
    frames_left: u64,
    duration: f64,
    flushed: bool,
}

/// Frames read from the file per block.
const WAV_BLOCK_FRAMES: usize = 4096;

impl WavAudio {
    pub fn open(path: &Path) -> Result<Self> {
        let reader = hound::WavReader::open(path).map_err(|e| wav_error(path, e))?;
        let spec = reader.spec();
        let float = match spec.sample_format {
            hound::SampleFormat::Float if spec.bits_per_sample == 32 => true,
            hound::SampleFormat::Int if (8..=32).contains(&spec.bits_per_sample) => false,
            _ => {
                return Err(Error::Unsupported(format!(
                    "{}: WAV {:?} {} bits",
                    path.display(),
                    spec.sample_format,
                    spec.bits_per_sample
                )));
            }
        };
        if spec.channels == 0 || spec.sample_rate == 0 {
            return Err(Error::Audio(format!(
                "{}: empty WAV header",
                path.display()
            )));
        }
        let frames = u64::from(reader.duration());
        Ok(Self {
            channels: usize::from(spec.channels),
            float,
            scale: 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32,
            resampler: (spec.sample_rate != ENGINE_SAMPLE_RATE)
                .then(|| Resampler::new(spec.sample_rate, ENGINE_SAMPLE_RATE)),
            ready: Vec::new(),
            frames_left: frames,
            duration: frames as f64 / f64::from(spec.sample_rate),
            flushed: false,
            reader,
        })
    }

    /// Reads one block of frames, downmixed, into `self.ready`.
    fn fill(&mut self) -> Result<()> {
        let frames = (self.frames_left as usize).min(WAV_BLOCK_FRAMES);
        let mut mono = Vec::with_capacity(frames);
        if frames > 0 {
            let wanted = frames * self.channels;
            let mut interleaved: Vec<f32> = Vec::with_capacity(wanted);
            if self.float {
                for s in self.reader.samples::<f32>().take(wanted) {
                    interleaved.push(s.map_err(|e| Error::Audio(e.to_string()))?);
                }
            } else {
                for s in self.reader.samples::<i32>().take(wanted) {
                    interleaved
                        .push(s.map_err(|e| Error::Audio(e.to_string()))? as f32 * self.scale);
                }
            }
            for frame in interleaved.chunks(self.channels) {
                mono.push(frame.iter().sum::<f32>() / self.channels as f32);
            }
            // A truncated file ends early.
            self.frames_left = if interleaved.len() < wanted {
                0
            } else {
                self.frames_left - frames as u64
            };
        }
        match self.resampler.as_mut() {
            None => self.ready.extend_from_slice(&mono),
            Some(r) => {
                r.process(&mono, &mut self.ready);
                if self.frames_left == 0 && !self.flushed {
                    r.flush(&mut self.ready);
                }
            }
        }
        if self.frames_left == 0 {
            self.flushed = true;
        }
        Ok(())
    }
}

fn wav_error(path: &Path, e: hound::Error) -> Error {
    match e {
        hound::Error::IoError(io) => Error::Io(io),
        other => Error::Audio(format!("{}: {other}", path.display())),
    }
}

impl BatchAudio for WavAudio {
    fn read(&mut self, out: &mut Vec<f32>, max: usize) -> Result<usize> {
        while self.ready.len() < max && !self.flushed {
            self.fill()?;
        }
        let n = max.min(self.ready.len());
        out.extend(self.ready.drain(..n));
        Ok(n)
    }

    fn duration_s(&self) -> Option<f64> {
        Some(self.duration)
    }
}

// ---------------------------------------------------------------------------
// Configuration and engines
// ---------------------------------------------------------------------------

/// Settings of a batch job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchConfig {
    /// Id copied into every [`JobEvent`].
    pub job_id: String,
    pub profile: LanguageProfile,
    /// User glossary (hotwords for the engines that support it).
    pub glossary: Vec<String>,
    /// Configuration the VAD was built with (kept for the report).
    pub vad: VadConfig,
    /// Audio kept before and after each segment, in seconds.
    pub pad_s: f64,
    /// Consecutive utterances separated by at most this silence are merged…
    pub merge_gap_s: f64,
    /// …while the merged segment stays under this length (seconds).
    pub target_segment_s: f64,
    /// Longer speech is cut into equal parts (engines are trained on short
    /// segments; Qwen3-ASR loses words past ≈ 30 s).
    pub max_segment_s: f64,
    /// Thresholds of the anti-drift guard (used when a fallback engine is
    /// given).
    pub guard: DriftGuardConfig,
    /// Give the text of the previous segment as decoding context.
    pub context: bool,
}

impl BatchConfig {
    pub fn new(job_id: impl Into<String>, profile: LanguageProfile) -> Self {
        Self {
            job_id: job_id.into(),
            profile,
            glossary: Vec::new(),
            vad: Self::vad_config(),
            pad_s: 0.25,
            merge_gap_s: 1.0,
            target_segment_s: 15.0,
            max_segment_s: 28.0,
            guard: DriftGuardConfig::default(),
            context: true,
        }
    }

    /// VAD settings for files: a slightly longer end-of-utterance silence
    /// than the live default, so sentences are not cut at every breath.
    pub fn vad_config() -> VadConfig {
        VadConfig {
            end_silence_ms: 700,
            ..VadConfig::default()
        }
    }
}

/// The engines of a batch job.
pub struct BatchEngines {
    /// Built with [`BatchConfig::vad`].
    pub vad: Box<dyn Vad>,
    /// Engine of the language profile.
    pub asr: Arc<dyn AsrEngine>,
    /// Re-decodes the segments the anti-drift guard rejects (French and
    /// English profiles: Qwen3-ASR behind Parakeet). `None`: no guard.
    pub fallback: Option<Arc<dyn AsrEngine>>,
}

/// What the finished transcript is about (filled by the caller).
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptMeta {
    pub id: String,
    pub title: String,
    pub source: SourceKind,
    /// RFC 3339; see [`rfc3339_utc`].
    pub created_at: String,
    /// Chapters of the source (YouTube), when known.
    pub chapters: Vec<Chapter>,
}

/// Measures of a finished job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchReport {
    /// Audio read, in seconds.
    pub audio_s: f64,
    /// Wall-clock time of the job, in seconds.
    pub elapsed_s: f64,
    /// `elapsed_s / audio_s` (below 1: faster than real time).
    pub rtf: f64,
    pub segments: usize,
    /// Segments decoded again by the fallback engine.
    pub redecoded: usize,
    /// Segments skipped because the engines failed on them.
    pub failed: usize,
    pub engine: String,
    pub fallback: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BatchOutput {
    pub transcript: Transcript,
    pub report: BatchReport,
}

// ---------------------------------------------------------------------------
// Job
// ---------------------------------------------------------------------------

/// A span of audio, in seconds of the file.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Span {
    t0: f64,
    t1: f64,
}

impl Span {
    fn len(&self) -> f64 {
        self.t1 - self.t0
    }
}

/// Samples pushed to the VAD at once: one Silero window (32 ms), so the
/// start estimated at detection time stays precise.
const VAD_FRAME: usize = 512;
/// Samples read from the source at once (0.5 s).
const READ_BLOCK: usize = 8000;
/// Audio kept behind the read position while no utterance is known to be
/// open: a VAD may report the start of speech late (Silero: detection delay
/// ≈ 0.3 s; some only at the end of the utterance). Silero cuts speech at
/// 30 s, so 32 s always cover an utterance (≈ 2 MB of samples).
const KEEP_BACK_S: f64 = 32.0;
/// Wait this long after the pending segment before transcribing it alone:
/// covers the detection delay of a mergeable next utterance.
const MERGE_WAIT_S: f64 = 2.0;
/// Utterances shorter than this are VAD noise.
const MIN_UTTERANCE_S: f64 = 0.1;

/// One batch transcription.
pub struct BatchJob {
    config: BatchConfig,
    engines: BatchEngines,
    events: Box<dyn FnMut(JobEvent) + Send>,
    started: Instant,
    /// Audio not dropped yet; `buffer[0]` is sample `buf_start` of the file.
    buffer: Vec<f32>,
    buf_start: u64,
    read: u64,
    /// Start of the utterance being heard.
    open: Option<f64>,
    /// Utterances waiting to be merged with the next one.
    pending: Option<Span>,
    /// End of the audio already transcribed (segments never overlap).
    done_until: f64,
    total_s: Option<f64>,
    last_fraction: f32,
    segments: Vec<Segment>,
    previous_text: String,
    redecoded: usize,
    failed: usize,
    attempted: usize,
}

impl BatchJob {
    /// `events` receives every [`JobEvent`] of the job, on the calling
    /// thread of [`BatchJob::run`].
    pub fn new(
        config: BatchConfig,
        engines: BatchEngines,
        events: impl FnMut(JobEvent) + Send + 'static,
    ) -> Self {
        Self {
            config,
            engines,
            events: Box::new(events),
            started: Instant::now(),
            buffer: Vec::new(),
            buf_start: 0,
            read: 0,
            open: None,
            pending: None,
            done_until: 0.0,
            total_s: None,
            last_fraction: -1.0,
            segments: Vec::new(),
            previous_text: String::new(),
            redecoded: 0,
            failed: 0,
            attempted: 0,
        }
    }

    /// Transcribes `audio` (blocking: run it on a worker thread). Emits
    /// [`JobEvent::Failed`] before returning an error (`"cancelled"` for
    /// [`Error::Cancelled`]).
    pub fn run(
        mut self,
        audio: &mut dyn BatchAudio,
        meta: TranscriptMeta,
        cancel: &CancelToken,
    ) -> Result<BatchOutput> {
        self.started = Instant::now();
        match self.transcribe_all(audio, cancel) {
            Ok(()) => Ok(self.finish(meta)),
            Err(e) => {
                let job_id = self.config.job_id.clone();
                (self.events)(JobEvent::Failed {
                    job_id,
                    error: e.to_string(),
                });
                Err(e)
            }
        }
    }

    fn transcribe_all(&mut self, audio: &mut dyn BatchAudio, cancel: &CancelToken) -> Result<()> {
        self.total_s = audio.duration_s().filter(|d| *d > 0.0);
        self.progress(0.0);
        let mut block = Vec::with_capacity(READ_BLOCK);
        loop {
            cancel.check()?;
            block.clear();
            if audio.read(&mut block, READ_BLOCK)? == 0 {
                break;
            }
            self.buffer.extend_from_slice(&block);
            for frame in block.chunks(VAD_FRAME) {
                self.read += frame.len() as u64;
                let events = self.engines.vad.push(frame)?;
                self.on_vad(&events, cancel)?;
            }
            self.flush_stale_pending(cancel)?;
            self.trim();
            self.progress(self.done_s() / self.total_s.unwrap_or(f64::INFINITY));
        }
        let events = self.engines.vad.flush();
        self.on_vad(&events, cancel)?;
        if let Some(p) = self.pending.take() {
            self.transcribe_span(p, cancel)?;
        }
        if self.attempted > 0 && self.failed == self.attempted {
            return Err(Error::Inference(format!(
                "the engines failed on all {} segments",
                self.attempted
            )));
        }
        Ok(())
    }

    fn now_s(&self) -> f64 {
        self.read as f64 / SR
    }

    fn on_vad(&mut self, events: &[VadEvent], cancel: &CancelToken) -> Result<()> {
        for e in events {
            match *e {
                VadEvent::SpeechStart { t } => {
                    self.open.get_or_insert(t);
                }
                VadEvent::SpeechEnd { t } => {
                    let start = self.open.take().unwrap_or(t).min(t);
                    let span = Span { t0: start, t1: t };
                    if span.len() >= MIN_UTTERANCE_S {
                        self.add_utterance(span, cancel)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Merges `span` into the pending segment, or transcribes the pending one
    /// and keeps `span` pending.
    fn add_utterance(&mut self, span: Span, cancel: &CancelToken) -> Result<()> {
        let merged = match self.pending {
            Some(p)
                if span.t0 - p.t1 <= self.config.merge_gap_s
                    && span.t1 - p.t0 <= self.config.target_segment_s =>
            {
                Span {
                    t0: p.t0,
                    t1: span.t1,
                }
            }
            Some(p) => {
                self.pending = None;
                self.transcribe_span(p, cancel)?;
                span
            }
            None => span,
        };
        if merged.len() >= self.config.target_segment_s {
            self.pending = None;
            self.transcribe_span(merged, cancel)?;
        } else {
            self.pending = Some(merged);
        }
        Ok(())
    }

    /// Nobody speaks and the pending segment can no longer be merged:
    /// transcribe it now (progress and memory follow the file).
    fn flush_stale_pending(&mut self, cancel: &CancelToken) -> Result<()> {
        if self.open.is_none()
            && let Some(p) = self.pending
            && self.now_s() - p.t1 > self.config.merge_gap_s + MERGE_WAIT_S
        {
            self.pending = None;
            self.transcribe_span(p, cancel)?;
        }
        Ok(())
    }

    /// Position up to which the file is fully handled.
    fn done_s(&self) -> f64 {
        let mut t = self.now_s();
        if let Some(o) = self.open {
            t = t.min(o);
        }
        if let Some(p) = self.pending {
            t = t.min(p.t0);
        }
        t.max(self.done_until.min(self.now_s()))
    }

    /// Drops the audio no future segment can need.
    fn trim(&mut self) {
        let pad = self.config.pad_s;
        let mut keep = self.now_s() - KEEP_BACK_S - pad;
        if let Some(o) = self.open {
            keep = keep.min(o - pad);
        }
        if let Some(p) = self.pending {
            keep = keep.min(p.t0 - pad);
        }
        let keep = ((keep.max(0.0) * SR) as u64).min(self.read);
        // Drain by whole seconds: cheap and rare.
        if keep >= self.buf_start + ENGINE_SAMPLE_RATE as u64 {
            let n = (keep - self.buf_start) as usize;
            self.buffer.drain(..n);
            self.buf_start = keep;
        }
    }

    fn transcribe_span(&mut self, span: Span, cancel: &CancelToken) -> Result<()> {
        let parts = (span.len() / self.config.max_segment_s).ceil().max(1.0) as usize;
        let step = span.len() / parts as f64;
        for i in 0..parts {
            cancel.check()?;
            let t0 = span.t0 + step * i as f64;
            let t1 = if i + 1 == parts { span.t1 } else { t0 + step };
            // No padding inside a cut speech span, and no overlap with the
            // previous segment.
            let a = if i == 0 { t0 - self.config.pad_s } else { t0 };
            let b = if i + 1 == parts {
                t1 + self.config.pad_s
            } else {
                t1
            };
            let first = (a.max(self.done_until).max(0.0) * SR).round() as u64;
            let last = ((b * SR).round() as u64).min(self.read);
            let first = first.max(self.buf_start);
            if last <= first {
                continue;
            }
            let lo = (first - self.buf_start) as usize;
            let hi = (last - self.buf_start) as usize;
            let samples = self.buffer[lo..hi].to_vec();
            self.done_until = last as f64 / SR;
            self.transcribe_samples(&samples, first as f64 / SR);
            self.progress(self.done_s() / self.total_s.unwrap_or(f64::INFINITY));
        }
        Ok(())
    }

    fn options(&self) -> AsrOptions {
        AsrOptions {
            profile: self.config.profile.clone(),
            context: (self.config.context && !self.previous_text.is_empty())
                .then(|| self.previous_text.clone()),
            glossary: self.config.glossary.clone(),
        }
    }

    fn warn(&mut self, error: &Error) {
        let event = JobEvent::Warning {
            job_id: self.config.job_id.clone(),
            t_ms: self.started.elapsed().as_secs_f64() * 1000.0,
            warning: JobWarning::EngineError {
                pass: 2,
                error: error.to_string(),
            },
        };
        (self.events)(event);
    }

    /// Runs the engines on one segment and emits it.
    fn transcribe_samples(&mut self, samples: &[f32], t0: f64) {
        self.attempted += 1;
        let opts = self.options();
        let fallback = self.engines.fallback.clone();
        let mut out: Option<AsrOutput> = match self.engines.asr.transcribe(samples, t0, &opts) {
            Ok(o) => Some(o),
            Err(e) => {
                self.warn(&e);
                None
            }
        };
        if let Some(fb) = fallback {
            let drifted = out.as_ref().is_some_and(|o| {
                !o.words.is_empty()
                    && guard::check(o, &self.config.profile, &self.config.guard).needs_redecode()
            });
            if drifted || out.is_none() {
                match fb.transcribe(samples, t0, &opts) {
                    Ok(o) if !o.words.is_empty() => {
                        if drifted {
                            self.redecoded += 1;
                        }
                        out = Some(o);
                    }
                    Ok(_) => {}
                    Err(e) => self.warn(&e),
                }
            }
        }
        let Some(out) = out else {
            self.failed += 1;
            return;
        };
        let words: Vec<_> = out
            .words
            .into_iter()
            .filter(|w| !w.text.trim().is_empty())
            .collect();
        if words.is_empty() {
            return;
        }
        let segment = Segment {
            id: self.segments.len() as u64 + 1,
            rev: 1,
            state: SegmentState::Final,
            track: Track::File,
            speaker: None,
            stable_len: words.len(),
            words,
            edits: Vec::new(),
        };
        self.previous_text = segment.verbatim();
        (self.events)(JobEvent::SegmentUpdated {
            job_id: self.config.job_id.clone(),
            segment: segment.clone(),
        });
        self.segments.push(segment);
    }

    /// Emits a progress event when the fraction moved by at least 0.5 %.
    fn progress(&mut self, fraction: f64) {
        let f = fraction.clamp(0.0, 1.0) as f32;
        if !f.is_finite() || (f - self.last_fraction < 0.005 && f < 1.0) {
            return;
        }
        self.last_fraction = f;
        (self.events)(JobEvent::Progress {
            job_id: self.config.job_id.clone(),
            stage: Stage::Transcribing,
            fraction: f,
        });
    }

    fn finish(mut self, meta: TranscriptMeta) -> BatchOutput {
        self.progress(1.0);
        let audio_s = self.now_s();
        let elapsed_s = self.started.elapsed().as_secs_f64();
        let report = BatchReport {
            audio_s,
            elapsed_s,
            rtf: if audio_s > 0.0 {
                elapsed_s / audio_s
            } else {
                0.0
            },
            segments: self.segments.len(),
            redecoded: self.redecoded,
            failed: self.failed,
            engine: self.engines.asr.info().model_id,
            fallback: self.engines.fallback.as_ref().map(|f| f.info().model_id),
        };
        let transcript = Transcript {
            id: meta.id,
            title: meta.title,
            source: meta.source,
            created_at: meta.created_at,
            duration: audio_s,
            profile: self.config.profile.clone(),
            speakers: Vec::new(),
            segments: std::mem::take(&mut self.segments),
            chapters: meta.chapters,
            summary: None,
            provenance: Some(Provenance::Asr {
                model: report.engine.clone(),
            }),
        };
        (self.events)(JobEvent::Completed {
            job_id: self.config.job_id.clone(),
            transcript_id: transcript.id.clone(),
        });
        BatchOutput { transcript, report }
    }
}

/// Plain text of a transcript: one line per segment, `[mm:ss] text`.
pub fn transcript_text(transcript: &Transcript) -> String {
    transcript
        .segments
        .iter()
        .map(|s| {
            format!(
                "[{}] {}",
                format_clock(s.t0().unwrap_or(0.0)),
                join_words(s.words.iter().map(|w| w.text.as_str()))
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `m:ss`, or `h:mm:ss` from one hour.
pub fn format_clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// RFC 3339 UTC timestamp (`2026-12-09T14:03:07Z`) of `time`.
pub fn rfc3339_utc(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from days since 1970-01-01 (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem / 60) % 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use ta_core::asr::EngineInfo;
    use ta_core::lang::Lang;
    use ta_core::testing::EnergyVad;
    use ta_core::transcript::Word;

    use super::*;
    use crate::sim::Scenario;

    fn meta() -> TranscriptMeta {
        TranscriptMeta {
            id: "t1".into(),
            title: "Essai".into(),
            source: SourceKind::File {
                path: "essai.wav".into(),
            },
            created_at: "2026-12-09T00:00:00Z".into(),
            chapters: Vec::new(),
        }
    }

    fn engines(sc: &Scenario, fallback: Option<Arc<dyn AsrEngine>>) -> BatchEngines {
        BatchEngines {
            vad: Box::new(EnergyVad::new(BatchConfig::vad_config())),
            asr: Arc::new(sc.batch_asr()),
            fallback,
        }
    }

    type Events = Arc<Mutex<Vec<JobEvent>>>;

    fn recorder() -> (Events, impl FnMut(JobEvent) + Send + 'static) {
        let events: Events = Arc::default();
        let sink = Arc::clone(&events);
        (events, move |e| sink.lock().unwrap().push(e))
    }

    fn texts(t: &Transcript) -> Vec<String> {
        t.segments.iter().map(Segment::verbatim).collect()
    }

    #[test]
    fn transcribes_utterances_into_segments() {
        let sc = Scenario::new()
            .say(0.5, "bonjour à tous")
            .say(5.0, "on doit push@en la feature@en")
            .say(10.0, "merci")
            .with_tail(1.0);
        let (events, sink) = recorder();
        let job = BatchJob::new(
            BatchConfig::new("job", LanguageProfile::French),
            engines(&sc, None),
            sink,
        );
        let out = job
            .run(
                &mut MemoryAudio::new(sc.audio()),
                meta(),
                &CancelToken::new(),
            )
            .unwrap();
        let t = &out.transcript;
        assert_eq!(
            texts(t),
            ["bonjour à tous", "on doit push la feature", "merci"]
        );
        assert!((t.duration - sc.duration_s()).abs() < 1e-3);
        assert_eq!(t.segments[1].words[2].lang, Some(Lang::En));
        assert!((t.segments[1].t0().unwrap() - 5.0).abs() < 1e-6);
        assert!(t.segments.iter().all(|s| s.state == SegmentState::Final
            && s.track == Track::File
            && s.stable_len == s.words.len()));
        assert!(t.speakers.is_empty() && t.summary.is_none());
        assert_eq!(out.report.segments, 3);
        assert_eq!(out.report.engine, "sim-final");

        let events = events.lock().unwrap();
        let fractions: Vec<f32> = events
            .iter()
            .filter_map(|e| match e {
                JobEvent::Progress {
                    stage: Stage::Transcribing,
                    fraction,
                    ..
                } => Some(*fraction),
                _ => None,
            })
            .collect();
        assert!(fractions.windows(2).all(|w| w[0] <= w[1]), "{fractions:?}");
        assert_eq!(fractions.first(), Some(&0.0));
        assert_eq!(fractions.last(), Some(&1.0));
        assert!(fractions.len() > 5, "{fractions:?}");
        let segment_events = events.iter().filter(|e| e.segment().is_some()).count();
        assert_eq!(segment_events, 3);
        assert!(matches!(
            events.last(),
            Some(JobEvent::Completed { transcript_id, .. }) if transcript_id == "t1"
        ));
    }

    #[test]
    fn close_utterances_are_merged_and_long_speech_is_cut() {
        // Two utterances 0.8 s apart → one segment.
        let sc = Scenario::new()
            .say(0.5, "un deux trois")
            .say(2.5, "quatre cinq")
            .with_tail(1.5);
        let (_, sink) = recorder();
        let mut cfg = BatchConfig::new("job", LanguageProfile::French);
        cfg.vad.end_silence_ms = 300;
        let mut eng = engines(&sc, None);
        eng.vad = Box::new(EnergyVad::new(cfg.vad));
        let out = BatchJob::new(cfg, eng, sink)
            .run(
                &mut MemoryAudio::new(sc.audio()),
                meta(),
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(texts(&out.transcript), ["un deux trois quatre cinq"]);

        // 40 words of continuous speech (16 s) with max 6 s → 3 segments,
        // every word exactly once.
        let words: Vec<String> = (0..40).map(|i| format!("w{i}")).collect();
        let sc = Scenario::new().say(0.5, &words.join(" "));
        let (_, sink) = recorder();
        let mut cfg = BatchConfig::new("job", LanguageProfile::French);
        cfg.max_segment_s = 6.0;
        cfg.target_segment_s = 6.0;
        let out = BatchJob::new(cfg, engines(&sc, None), sink)
            .run(
                &mut MemoryAudio::new(sc.audio()),
                meta(),
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(out.transcript.segments.len(), 3);
        let all: Vec<String> = out
            .transcript
            .segments
            .iter()
            .flat_map(|s| s.words.iter().map(|w| w.text.clone()))
            .collect();
        assert_eq!(all, words);
    }

    /// Engine that answers in English (drift) with a low confidence.
    struct Drifting;

    impl AsrEngine for Drifting {
        fn info(&self) -> EngineInfo {
            EngineInfo {
                model_id: "drifting".into(),
                languages: vec![Lang::Fr, Lang::En],
                code_switching: false,
                streaming: false,
            }
        }
        fn transcribe(&self, samples: &[f32], t0: f64, _: &AsrOptions) -> Result<AsrOutput> {
            let t1 = t0 + samples.len() as f64 / SR;
            Ok(AsrOutput {
                words: ["we", "must", "push", "the", "feature"]
                    .iter()
                    .map(|w| Word::new(*w, t0, t1))
                    .collect(),
                detected_lang: None,
                avg_confidence: Some(0.6),
            })
        }
    }

    #[test]
    fn drifting_segments_are_decoded_again_by_the_fallback() {
        let sc = Scenario::new()
            .say(0.5, "on doit push@en la feature@en")
            .with_tail(1.5);
        let (_, sink) = recorder();
        let fallback = Arc::new(sc.batch_asr());
        let job = BatchJob::new(
            BatchConfig::new("job", LanguageProfile::French),
            BatchEngines {
                vad: Box::new(EnergyVad::new(BatchConfig::vad_config())),
                asr: Arc::new(Drifting),
                fallback: Some(fallback.clone()),
            },
            sink,
        );
        let out = job
            .run(
                &mut MemoryAudio::new(sc.audio()),
                meta(),
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(texts(&out.transcript), ["on doit push la feature"]);
        assert_eq!(out.report.redecoded, 1);
        assert_eq!(out.report.fallback.as_deref(), Some("sim-final"));
        assert_eq!(fallback.requests.lock().unwrap().len(), 1);

        // A good segment is kept as is: the fallback is not called.
        let fallback = Arc::new(sc.batch_asr());
        let (_, sink) = recorder();
        let out = BatchJob::new(
            BatchConfig::new("job", LanguageProfile::French),
            engines(&sc, Some(fallback.clone())),
            sink,
        )
        .run(
            &mut MemoryAudio::new(sc.audio()),
            meta(),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(out.report.redecoded, 0);
        assert!(fallback.requests.lock().unwrap().is_empty());
    }

    /// Fails on every call.
    struct Broken;

    impl AsrEngine for Broken {
        fn info(&self) -> EngineInfo {
            Drifting.info()
        }
        fn transcribe(&self, _: &[f32], _: f64, _: &AsrOptions) -> Result<AsrOutput> {
            Err(Error::Inference("boom".into()))
        }
    }

    #[test]
    fn engine_failures_warn_and_fail_the_job_only_when_nothing_worked() {
        let sc = Scenario::new().say(0.5, "bonjour").with_tail(1.5);
        let (events, sink) = recorder();
        let err = BatchJob::new(
            BatchConfig::new("job", LanguageProfile::French),
            BatchEngines {
                vad: Box::new(EnergyVad::new(BatchConfig::vad_config())),
                asr: Arc::new(Broken),
                fallback: None,
            },
            sink,
        )
        .run(
            &mut MemoryAudio::new(sc.audio()),
            meta(),
            &CancelToken::new(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("failed on all 1"), "{err}");
        let events = events.lock().unwrap();
        assert!(events.iter().any(|e| e.warning().is_some()));
        assert!(matches!(events.last(), Some(JobEvent::Failed { .. })));

        // The fallback takes over when the main engine fails.
        let (_, sink) = recorder();
        let out = BatchJob::new(
            BatchConfig::new("job", LanguageProfile::French),
            BatchEngines {
                vad: Box::new(EnergyVad::new(BatchConfig::vad_config())),
                asr: Arc::new(Broken),
                fallback: Some(Arc::new(sc.batch_asr())),
            },
            sink,
        )
        .run(
            &mut MemoryAudio::new(sc.audio()),
            meta(),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(texts(&out.transcript), ["bonjour"]);
    }

    /// Cancels the token after `after` transcriptions.
    struct CancelAfter {
        inner: crate::sim::ScriptedAsr,
        token: CancelToken,
        after: usize,
        calls: Mutex<usize>,
    }

    impl AsrEngine for CancelAfter {
        fn info(&self) -> EngineInfo {
            self.inner.info()
        }
        fn transcribe(&self, s: &[f32], t0: f64, o: &AsrOptions) -> Result<AsrOutput> {
            let mut calls = self.calls.lock().unwrap();
            *calls += 1;
            if *calls >= self.after {
                self.token.cancel();
            }
            self.inner.transcribe(s, t0, o)
        }
    }

    #[test]
    fn cancellation_stops_the_job() {
        let mut sc = Scenario::new();
        for i in 0..10 {
            sc = sc.say(0.5 + 4.0 * i as f64, "un mot");
        }
        let token = CancelToken::new();
        let asr = Arc::new(CancelAfter {
            inner: sc.batch_asr(),
            token: token.clone(),
            after: 2,
            calls: Mutex::new(0),
        });
        let (events, sink) = recorder();
        let err = BatchJob::new(
            BatchConfig::new("job", LanguageProfile::French),
            BatchEngines {
                vad: Box::new(EnergyVad::new(BatchConfig::vad_config())),
                asr: asr.clone(),
                fallback: None,
            },
            sink,
        )
        .run(&mut MemoryAudio::new(sc.audio()), meta(), &token)
        .unwrap_err();
        assert!(matches!(err, Error::Cancelled));
        assert_eq!(*asr.calls.lock().unwrap(), 2, "no segment after the cancel");
        let events = events.lock().unwrap();
        assert!(matches!(
            events.last(),
            Some(JobEvent::Failed { error, .. }) if error == "cancelled"
        ));
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, JobEvent::Completed { .. }))
        );

        // Already cancelled: nothing is read.
        let token = CancelToken::new();
        token.cancel();
        let (_, sink) = recorder();
        let err = BatchJob::new(
            BatchConfig::new("job", LanguageProfile::French),
            engines(&sc, None),
            sink,
        )
        .run(&mut MemoryAudio::new(sc.audio()), meta(), &token)
        .unwrap_err();
        assert!(matches!(err, Error::Cancelled));
    }

    /// Counts the samples alive in the job buffer through the engine calls.
    #[test]
    fn memory_stays_bounded_on_a_long_file() {
        // 10 minutes, one short utterance every 10 s.
        let mut sc = Scenario::new();
        for i in 0..60 {
            sc = sc.say(1.0 + 10.0 * i as f64, "encore une phrase");
        }
        struct Audio {
            inner: MemoryAudio,
        }
        impl BatchAudio for Audio {
            fn read(&mut self, out: &mut Vec<f32>, max: usize) -> Result<usize> {
                self.inner.read(out, max)
            }
            fn duration_s(&self) -> Option<f64> {
                self.inner.duration_s()
            }
        }
        let (_, sink) = recorder();
        let mut job = BatchJob::new(
            BatchConfig::new("job", LanguageProfile::French),
            engines(&sc, None),
            sink,
        );
        let mut audio = Audio {
            inner: MemoryAudio::new(sc.audio()),
        };
        // Drive the job by hand to look at its buffer.
        job.total_s = audio.duration_s();
        let cancel = CancelToken::new();
        let mut block = Vec::new();
        let mut max_buffer = 0;
        loop {
            block.clear();
            if audio.read(&mut block, READ_BLOCK).unwrap() == 0 {
                break;
            }
            job.buffer.extend_from_slice(&block);
            for frame in block.chunks(VAD_FRAME) {
                job.read += frame.len() as u64;
                let events = job.engines.vad.push(frame).unwrap();
                job.on_vad(&events, &cancel).unwrap();
            }
            job.flush_stale_pending(&cancel).unwrap();
            job.trim();
            max_buffer = max_buffer.max(job.buffer.len());
        }
        assert!(job.segments.len() >= 59, "{}", job.segments.len());
        assert!(
            max_buffer < (KEEP_BACK_S as usize + 2) * ENGINE_SAMPLE_RATE as usize,
            "buffer peaked at {} s",
            max_buffer as f64 / SR
        );
    }

    #[test]
    fn wav_files_are_streamed_as_mono_16k() {
        let dir = std::env::temp_dir().join(format!("ta-batch-wav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("stereo48k.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        // 1.5 s: left = 0.5, right = 0 → mono 0.25.
        for _ in 0..72_000 {
            w.write_sample((0.5 * 32768.0) as i16).unwrap();
            w.write_sample(0i16).unwrap();
        }
        w.finalize().unwrap();

        let mut audio = WavAudio::open(&path).unwrap();
        assert!((audio.duration_s().unwrap() - 1.5).abs() < 1e-9);
        let mut out = Vec::new();
        while audio.read(&mut out, 1000).unwrap() > 0 {}
        assert!((out.len() as i64 - 24_000).abs() <= 2, "{}", out.len());
        let mid = &out[2000..22_000];
        assert!(mid.iter().all(|s| (s - 0.25).abs() < 0.01), "downmix");
        std::fs::remove_dir_all(dir).unwrap();

        assert!(WavAudio::open(Path::new("/nonexistent/x.wav")).is_err());
    }

    #[test]
    fn helpers() {
        assert_eq!(format_clock(65.4), "1:05");
        assert_eq!(format_clock(3725.0), "1:02:05");
        let t = UNIX_EPOCH + Duration::from_secs(1_796_830_987);
        assert_eq!(rfc3339_utc(t), "2026-12-09T15:43:07Z");
        assert_eq!(rfc3339_utc(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        let sc = Scenario::new().say(61.0, "salut").with_tail(0.5);
        let (_, sink) = recorder();
        let out = BatchJob::new(
            BatchConfig::new("job", LanguageProfile::French),
            engines(&sc, None),
            sink,
        )
        .run(
            &mut MemoryAudio::new(sc.audio()),
            meta(),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(transcript_text(&out.transcript), "[1:01] salut");
    }
}
