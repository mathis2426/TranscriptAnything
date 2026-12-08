//! Two-track meeting recorder: microphone ("me") and system audio ("the
//! others") written side by side, aligned on a common timeline.
//!
//! Output directory:
//! - `mic.wav`, `system.wav`: 16 kHz mono 16-bit PCM, same start, same length;
//! - `manifest.json`: devices, durations, padding, measured drift, events.
//!
//! Crash resistance: the WAV headers are rewritten every second
//! (`hound::WavWriter::flush`), so a killed process leaves valid files
//! missing at most the last second; the manifest is rewritten every
//! 10 seconds with `"status": "recording"`.
//!
//! Threads: sources call their sink from their own capture thread; the sink
//! only stamps the arrival time and pushes the chunk into a channel. A single
//! writer thread aligns and writes both tracks.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use ta_core::audio::{AudioChunk, ChunkSink, ENGINE_SAMPLE_RATE, SourceInfo, Track};
use ta_core::{Error, Result};

use crate::CaptureSource;
use crate::convert::{f32_to_i16, to_dbfs};
use crate::diagnostics::{CaptureEvent, Diagnostics, TrackStats, unix_ms_now};

pub const MIC_FILE: &str = "mic.wav";
pub const SYSTEM_FILE: &str = "system.wav";
pub const MANIFEST_FILE: &str = "manifest.json";
pub const MANIFEST_VERSION: u32 = 1;

/// Recorder settings.
#[derive(Debug, Clone)]
pub struct RecorderConfig {
    /// Directory receiving the files. Created if needed; existing recording
    /// files are never overwritten.
    pub out_dir: PathBuf,
    /// How often WAV headers are updated on disk.
    pub flush_every: Duration,
    /// How often the manifest is rewritten while recording.
    pub manifest_every: Duration,
    /// Timestamp mismatches up to this many samples are absorbed (appended
    /// as is); larger ones are padded with silence or trimmed.
    pub tolerance_samples: u64,
    /// Window of the drift measurement.
    pub sync_window: Duration,
}

impl RecorderConfig {
    pub fn new(out_dir: impl Into<PathBuf>) -> Self {
        Self {
            out_dir: out_dir.into(),
            flush_every: Duration::from_secs(1),
            manifest_every: Duration::from_secs(10),
            tolerance_samples: u64::from(ENGINE_SAMPLE_RATE / 1_000) * 5, // 5 ms
            sync_window: Duration::from_secs(5),
        }
    }
}

/// Live view of a track.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TrackStatus {
    /// Seconds of audio written.
    pub written_s: f64,
    /// RMS level of the last full second, in dBFS (-120 = silence).
    pub rms_dbfs: f32,
    /// Peak absolute sample of the last full second.
    pub peak: f32,
}

/// Live view of the recorder, for meters and progress.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RecorderStatus {
    pub elapsed_s: f64,
    pub mic: TrackStatus,
    pub system: TrackStatus,
    /// Change of the mic/system offset since the start, in ms.
    pub drift_ms: Option<f64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManifestStatus {
    Recording,
    Complete,
    Failed,
}

/// One point of the drift series: minimum arrival lag of each track over a
/// window (capture + processing latency; its trend is the clock drift).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncPoint {
    pub t_s: f64,
    pub mic_lag_ms: Option<f64>,
    pub system_lag_ms: Option<f64>,
}

/// Synchronisation measured during the recording.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncReport {
    pub window_s: f64,
    /// Mic lag minus system lag at the start / end of the recording, in ms.
    pub offset_start_ms: Option<f64>,
    pub offset_end_ms: Option<f64>,
    /// `offset_end_ms - offset_start_ms`: drift between the two tracks.
    pub drift_ms: Option<f64>,
    /// Largest deviation of the offset from its start value, in ms.
    pub max_abs_drift_ms: Option<f64>,
    /// Drift of each track against the wall clock (QPC on Windows), in ms.
    pub mic_drift_ms: Option<f64>,
    pub system_drift_ms: Option<f64>,
    pub series: Vec<SyncPoint>,
}

/// Per-track section of the manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackManifest {
    pub track: Track,
    pub file: String,
    pub device: SourceInfo,
    /// When the source was started, in seconds after the recording start.
    pub start_offset_s: f64,
    /// Timestamp of the first audio received, in recording time.
    pub first_chunk_t0_s: Option<f64>,
    pub samples: u64,
    pub duration_s: f64,
    pub chunks: u64,
    /// Silence inserted by the recorder where timestamps jumped forward.
    pub gap_padding_s: f64,
    /// Audio dropped where timestamps went backwards (overlap).
    pub trimmed_s: f64,
    /// Silence appended at the end so both files have the same length.
    pub end_padding_s: f64,
    /// Chunks refused (wrong sample rate).
    pub rejected_chunks: u64,
    /// Statistics reported by the capture source.
    pub capture: TrackStats,
}

/// `manifest.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format_version: u32,
    pub status: ManifestStatus,
    pub started_at_unix_ms: u64,
    pub sample_rate: u32,
    /// Sample encoding of the WAV files.
    pub encoding: String,
    pub wall_duration_s: f64,
    pub tracks: Vec<TrackManifest>,
    pub sync: SyncReport,
    pub events: Vec<CaptureEvent>,
    pub error: Option<String>,
}

/// Where a chunk goes relative to what is already written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Placement {
    /// Zero samples to write before the chunk.
    pub pad: u64,
    /// Samples to drop from the start of the chunk.
    pub skip: usize,
}

/// Places a chunk starting at sample `start` (recording time) on a track
/// where `written` samples already exist.
pub(crate) fn place(written: u64, start: i64, len: usize, tolerance: u64) -> Placement {
    let written_i = i64::try_from(written).unwrap_or(i64::MAX);
    let tol = i64::try_from(tolerance).unwrap_or(i64::MAX);
    if start > written_i.saturating_add(tol) || (written == 0 && start > 0) {
        Placement {
            pad: (start - written_i) as u64,
            skip: 0,
        }
    } else if start < written_i.saturating_sub(tol) {
        let overlap = usize::try_from(written_i - start).unwrap_or(usize::MAX);
        Placement {
            pad: 0,
            skip: overlap.min(len),
        }
    } else {
        Placement { pad: 0, skip: 0 }
    }
}

/// Minimum arrival lag per window.
#[derive(Debug, Clone, Default)]
struct LagTracker {
    windows: BTreeMap<u64, f64>,
}

impl LagTracker {
    fn observe(&mut self, window_s: f64, arrival: f64, lag: f64) {
        let idx = (arrival / window_s).floor().max(0.0) as u64;
        let slot = self.windows.entry(idx).or_insert(f64::INFINITY);
        *slot = slot.min(lag);
    }
}

fn sync_report(mic: &LagTracker, system: &LagTracker, window_s: f64) -> SyncReport {
    let common: Vec<u64> = mic
        .windows
        .keys()
        .filter(|k| system.windows.contains_key(k))
        .copied()
        .collect();
    let mut keys: Vec<u64> = mic
        .windows
        .keys()
        .chain(system.windows.keys())
        .copied()
        .collect();
    keys.sort_unstable();
    keys.dedup();
    let series = keys
        .iter()
        .map(|k| SyncPoint {
            t_s: *k as f64 * window_s,
            mic_lag_ms: mic.windows.get(k).map(|v| v * 1e3),
            system_lag_ms: system.windows.get(k).map(|v| v * 1e3),
        })
        .collect();
    let mut report = SyncReport {
        window_s,
        series,
        ..SyncReport::default()
    };
    if common.is_empty() {
        return report;
    }
    // Skip the start-up window and the last (partial) window when possible.
    let (start, end) = if common.len() >= 3 {
        (common[1], common[common.len() - 2])
    } else {
        (common[0], common[common.len() - 1])
    };
    let offset = |k: u64| (mic.windows[&k] - system.windows[&k]) * 1e3;
    let offset_start = offset(start);
    report.offset_start_ms = Some(offset_start);
    report.offset_end_ms = Some(offset(end));
    report.drift_ms = Some(offset(end) - offset_start);
    report.max_abs_drift_ms = common
        .iter()
        .filter(|&&k| k >= start && k <= end)
        .map(|&k| (offset(k) - offset_start).abs())
        .reduce(f64::max);
    report.mic_drift_ms = Some((mic.windows[&end] - mic.windows[&start]) * 1e3);
    report.system_drift_ms = Some((system.windows[&end] - system.windows[&start]) * 1e3);
    report
}

type Wav = hound::WavWriter<BufWriter<File>>;

struct TrackWriter {
    track: Track,
    file: String,
    device: SourceInfo,
    diagnostics: Diagnostics,
    start_offset_s: f64,
    wav: Option<Wav>,
    written: u64,
    chunks: u64,
    padded: u64,
    trimmed: u64,
    end_padding: u64,
    rejected: u64,
    first_t0: Option<f64>,
    level_sum: f64,
    level_peak: f32,
    level_n: u32,
    status: TrackStatus,
    lags: LagTracker,
}

fn create_wav(path: &Path) -> Result<Wav> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: ENGINE_SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    // `create_new`: never overwrite a previous recording.
    let file = OpenOptions::new().write(true).create_new(true).open(path)?;
    hound::WavWriter::new(BufWriter::new(file), spec).map_err(wav_error)
}

fn wav_error(e: hound::Error) -> Error {
    match e {
        hound::Error::IoError(io) => Error::Io(io),
        other => Error::Audio(format!("wav: {other}")),
    }
}

impl TrackWriter {
    fn new(track: Track, file: &str, wav: Wav, source: &dyn CaptureSource) -> Self {
        Self {
            track,
            file: file.to_owned(),
            device: source.info(),
            diagnostics: source.diagnostics(),
            start_offset_s: 0.0,
            wav: Some(wav),
            written: 0,
            chunks: 0,
            padded: 0,
            trimmed: 0,
            end_padding: 0,
            rejected: 0,
            first_t0: None,
            level_sum: 0.0,
            level_peak: 0.0,
            level_n: 0,
            status: TrackStatus {
                rms_dbfs: -120.0,
                ..TrackStatus::default()
            },
            lags: LagTracker::default(),
        }
    }

    fn write_sample(&mut self, s: f32) -> Result<()> {
        if let Some(wav) = self.wav.as_mut() {
            wav.write_sample(f32_to_i16(s)).map_err(wav_error)?;
        }
        self.written += 1;
        self.level_sum += f64::from(s) * f64::from(s);
        self.level_peak = self.level_peak.max(s.abs());
        self.level_n += 1;
        if self.level_n >= ENGINE_SAMPLE_RATE {
            let rms = (self.level_sum / f64::from(self.level_n)).sqrt() as f32;
            self.status.rms_dbfs = to_dbfs(rms);
            self.status.peak = self.level_peak;
            self.level_sum = 0.0;
            self.level_peak = 0.0;
            self.level_n = 0;
        }
        Ok(())
    }

    fn write_zeros(&mut self, n: u64) -> Result<()> {
        for _ in 0..n {
            self.write_sample(0.0)?;
        }
        Ok(())
    }

    fn write_chunk(&mut self, chunk: &AudioChunk, tolerance: u64) -> Result<()> {
        if chunk.sample_rate != ENGINE_SAMPLE_RATE {
            self.rejected += 1;
            return Ok(());
        }
        self.chunks += 1;
        self.first_t0.get_or_insert(chunk.t0);
        let start = (chunk.t0 * f64::from(ENGINE_SAMPLE_RATE)).round() as i64;
        let p = place(self.written, start, chunk.samples.len(), tolerance);
        self.padded += p.pad;
        self.trimmed += p.skip as u64;
        self.write_zeros(p.pad)?;
        for &s in &chunk.samples[p.skip..] {
            self.write_sample(s)?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if let Some(wav) = self.wav.as_mut() {
            wav.flush().map_err(wav_error)?;
        }
        self.status.written_s = self.written as f64 / f64::from(ENGINE_SAMPLE_RATE);
        Ok(())
    }

    fn finalize(&mut self) -> Result<()> {
        if let Some(wav) = self.wav.take() {
            wav.finalize().map_err(wav_error)?;
        }
        self.status.written_s = self.written as f64 / f64::from(ENGINE_SAMPLE_RATE);
        Ok(())
    }

    fn manifest(&self) -> TrackManifest {
        let rate = f64::from(ENGINE_SAMPLE_RATE);
        TrackManifest {
            track: self.track,
            file: self.file.clone(),
            device: self.device.clone(),
            start_offset_s: self.start_offset_s,
            first_chunk_t0_s: self.first_t0,
            samples: self.written,
            duration_s: self.written as f64 / rate,
            chunks: self.chunks,
            gap_padding_s: self.padded as f64 / rate,
            trimmed_s: self.trimmed as f64 / rate,
            end_padding_s: self.end_padding as f64 / rate,
            rejected_chunks: self.rejected,
            capture: self.diagnostics.stats(),
        }
    }
}

enum WriterMsg {
    Chunk {
        idx: usize,
        arrival: f64,
        chunk: AudioChunk,
    },
    Stop {
        failed: Option<String>,
        reply: Sender<Result<Manifest>>,
    },
}

struct Writer {
    config: RecorderConfig,
    epoch: Instant,
    started_at_unix_ms: u64,
    tracks: [TrackWriter; 2],
    status: Arc<Mutex<RecorderStatus>>,
    error: Option<String>,
}

impl Writer {
    fn handle_chunk(&mut self, idx: usize, arrival: f64, chunk: &AudioChunk) {
        let window = self.config.sync_window.as_secs_f64();
        let lag = arrival - (chunk.t0 + chunk.duration());
        let tolerance = self.config.tolerance_samples;
        let track = &mut self.tracks[idx];
        track.lags.observe(window, arrival, lag);
        if let Err(e) = track.write_chunk(chunk, tolerance) {
            self.fail(&e);
        }
    }

    fn fail(&mut self, e: &Error) {
        if self.error.is_none() {
            self.error = Some(e.to_string());
        }
    }

    fn sync(&self) -> SyncReport {
        sync_report(
            &self.tracks[0].lags,
            &self.tracks[1].lags,
            self.config.sync_window.as_secs_f64(),
        )
    }

    fn flush(&mut self) {
        for i in 0..2 {
            if let Err(e) = self.tracks[i].flush() {
                self.fail(&e);
            }
        }
        let drift_ms = self.sync().drift_ms;
        let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        status.elapsed_s = self.epoch.elapsed().as_secs_f64();
        status.mic = self.tracks[0].status.clone();
        status.system = self.tracks[1].status.clone();
        status.drift_ms = drift_ms;
        status.error.clone_from(&self.error);
    }

    fn manifest(&self, status: ManifestStatus) -> Manifest {
        let mut events: Vec<CaptureEvent> = self
            .tracks
            .iter()
            .flat_map(|t| t.diagnostics.events())
            .collect();
        events.sort_by_key(|e| e.at_unix_ms);
        Manifest {
            format_version: MANIFEST_VERSION,
            status,
            started_at_unix_ms: self.started_at_unix_ms,
            sample_rate: ENGINE_SAMPLE_RATE,
            encoding: "pcm_s16le_mono".into(),
            wall_duration_s: self.epoch.elapsed().as_secs_f64(),
            tracks: self.tracks.iter().map(TrackWriter::manifest).collect(),
            sync: self.sync(),
            events,
            error: self.error.clone(),
        }
    }

    fn write_manifest(&mut self, status: ManifestStatus) -> Manifest {
        let manifest = self.manifest(status);
        if let Err(e) = write_json_atomic(&self.config.out_dir.join(MANIFEST_FILE), &manifest) {
            self.fail(&e);
        }
        manifest
    }

    fn finish(&mut self, failed: Option<String>) -> Result<Manifest> {
        if let Some(reason) = failed {
            self.error.get_or_insert(reason);
        }
        // Same length for both files.
        let end = self.tracks.iter().map(|t| t.written).max().unwrap_or(0);
        for i in 0..2 {
            let missing = end - self.tracks[i].written;
            self.tracks[i].end_padding = missing;
            let result = self.tracks[i]
                .write_zeros(missing)
                .and_then(|()| self.tracks[i].finalize());
            if let Err(e) = result {
                self.fail(&e);
            }
        }
        self.flush();
        let status = if self.error.is_some() {
            ManifestStatus::Failed
        } else {
            ManifestStatus::Complete
        };
        let manifest = self.write_manifest(status);
        match &self.error {
            Some(e) => Err(Error::Audio(format!("recording failed: {e}"))),
            None => Ok(manifest),
        }
    }

    fn run(mut self, rx: mpsc::Receiver<WriterMsg>) {
        let tick = Duration::from_millis(200).min(self.config.flush_every);
        let mut last_flush = Instant::now();
        let mut last_manifest = Instant::now();
        self.write_manifest(ManifestStatus::Recording);
        loop {
            match rx.recv_timeout(tick) {
                Ok(WriterMsg::Chunk {
                    idx,
                    arrival,
                    chunk,
                }) => self.handle_chunk(idx, arrival, &chunk),
                Ok(WriterMsg::Stop { failed, reply }) => {
                    // Chunks sent before Stop are already handled (FIFO).
                    let _ = reply.send(self.finish(failed));
                    return;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    let _ = self.finish(Some("recorder dropped".into()));
                    return;
                }
            }
            if last_flush.elapsed() >= self.config.flush_every {
                last_flush = Instant::now();
                self.flush();
            }
            if last_manifest.elapsed() >= self.config.manifest_every {
                last_manifest = Instant::now();
                self.write_manifest(ManifestStatus::Recording);
            }
        }
    }
}

fn write_json_atomic(path: &Path, value: &impl Serialize) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_vec_pretty(value)?;
    fs::write(&tmp, json)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

struct Running {
    tx: Sender<WriterMsg>,
    writer: JoinHandle<()>,
    status: Arc<Mutex<RecorderStatus>>,
}

/// Records a microphone and the system audio into two aligned WAV files.
pub struct DualTrackRecorder {
    config: RecorderConfig,
    sources: [Box<dyn CaptureSource>; 2],
    running: Option<Running>,
}

impl DualTrackRecorder {
    pub fn new(
        mic: Box<dyn CaptureSource>,
        system: Box<dyn CaptureSource>,
        config: RecorderConfig,
    ) -> Self {
        Self {
            config,
            sources: [mic, system],
            running: None,
        }
    }

    pub fn out_dir(&self) -> &Path {
        &self.config.out_dir
    }

    /// Creates the files, starts the microphone then the system audio, then
    /// the writer thread (chunks delivered meanwhile wait in the channel).
    pub fn start(&mut self) -> Result<()> {
        if self.running.is_some() {
            return Err(Error::Audio("recorder already started".into()));
        }
        let dir = &self.config.out_dir;
        fs::create_dir_all(dir)?;
        let mic_wav = create_wav(&dir.join(MIC_FILE))?;
        let system_wav = match create_wav(&dir.join(SYSTEM_FILE)) {
            Ok(w) => w,
            Err(e) => {
                drop(mic_wav);
                let _ = fs::remove_file(dir.join(MIC_FILE));
                return Err(e);
            }
        };

        let epoch = Instant::now();
        let status = Arc::new(Mutex::new(RecorderStatus::default()));
        let (tx, rx) = mpsc::channel();
        let [mic, system] = &self.sources;
        let mut writer = Writer {
            config: self.config.clone(),
            epoch,
            started_at_unix_ms: unix_ms_now(),
            tracks: [
                TrackWriter::new(Track::Mic, MIC_FILE, mic_wav, mic.as_ref()),
                TrackWriter::new(Track::System, SYSTEM_FILE, system_wav, system.as_ref()),
            ],
            status: status.clone(),
            error: None,
        };

        // Start the sources; their offsets are known before the writer runs.
        let mut started = 0;
        let mut failure = None;
        for i in 0..2 {
            let offset = epoch.elapsed().as_secs_f64();
            writer.tracks[i].start_offset_s = offset;
            match self.sources[i].start(make_sink(i, offset, epoch, tx.clone())) {
                Ok(()) => {
                    writer.tracks[i].device = self.sources[i].info();
                    started += 1;
                }
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
        let handle = thread::Builder::new()
            .name("ta-audio-writer".into())
            .spawn(move || writer.run(rx))?;
        let running = Running {
            tx,
            writer: handle,
            status,
        };
        if let Some(e) = failure {
            for source in self.sources.iter_mut().take(started) {
                let _ = source.stop();
            }
            let _ = finish(running, Some(format!("start failed: {e}")));
            return Err(e);
        }
        self.running = Some(running);
        Ok(())
    }

    /// Live status (levels, written duration, drift).
    pub fn status(&self) -> RecorderStatus {
        self.running
            .as_ref()
            .map(|r| r.status.lock().unwrap_or_else(|e| e.into_inner()).clone())
            .unwrap_or_default()
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Stops both sources, finalises the files and returns the manifest.
    pub fn stop(&mut self) -> Result<Manifest> {
        let Some(running) = self.running.take() else {
            return Err(Error::Audio("recorder not started".into()));
        };
        let mut errors = Vec::new();
        for source in &mut self.sources {
            if let Err(e) = source.stop() {
                errors.push(e.to_string());
            }
        }
        let failed = (!errors.is_empty()).then(|| errors.join("; "));
        finish(running, failed)
    }
}

impl Drop for DualTrackRecorder {
    fn drop(&mut self) {
        if self.running.is_some() {
            let _ = self.stop();
        }
    }
}

fn finish(running: Running, failed: Option<String>) -> Result<Manifest> {
    let (reply_tx, reply_rx) = mpsc::channel();
    running
        .tx
        .send(WriterMsg::Stop {
            failed,
            reply: reply_tx,
        })
        .map_err(|_| Error::Audio("writer thread is gone".into()))?;
    let result = reply_rx
        .recv()
        .map_err(|_| Error::Audio("writer thread is gone".into()))?;
    let _ = running.writer.join();
    result
}

fn make_sink(idx: usize, offset: f64, epoch: Instant, tx: Sender<WriterMsg>) -> ChunkSink {
    Box::new(move |mut chunk: AudioChunk| {
        let arrival = epoch.elapsed().as_secs_f64();
        chunk.t0 += offset;
        // Unbounded channel: returns immediately, never blocks the capture.
        let _ = tx.send(WriterMsg::Chunk {
            idx,
            arrival,
            chunk,
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_rules() {
        // First chunk late: leading silence.
        assert_eq!(place(0, 800, 10, 80), Placement { pad: 800, skip: 0 });
        // Small jitter absorbed.
        assert_eq!(place(1_000, 1_050, 10, 80), Placement { pad: 0, skip: 0 });
        assert_eq!(place(1_000, 950, 10, 80), Placement { pad: 0, skip: 0 });
        // Gap padded.
        assert_eq!(
            place(1_000, 2_000, 10, 80),
            Placement {
                pad: 1_000,
                skip: 0
            }
        );
        // Overlap trimmed, never more than the chunk.
        assert_eq!(place(1_000, 900, 50, 80), Placement { pad: 0, skip: 50 });
        assert_eq!(place(1_000, 900, 500, 80), Placement { pad: 0, skip: 100 });
    }

    #[test]
    fn sync_report_measures_relative_drift() {
        let mut mic = LagTracker::default();
        let mut sys = LagTracker::default();
        for w in 0..10 {
            let t = w as f64 * 5.0 + 1.0;
            mic.observe(5.0, t, 0.020);
            // System latency grows by 2 ms per window.
            sys.observe(5.0, t, 0.010 + 0.002 * w as f64);
        }
        let r = sync_report(&mic, &sys, 5.0);
        // Windows 1..=8 are used: system drifts +14 ms, offset -14 ms.
        assert!((r.system_drift_ms.unwrap() - 14.0).abs() < 1e-6);
        assert!((r.mic_drift_ms.unwrap()).abs() < 1e-9);
        assert!((r.drift_ms.unwrap() + 14.0).abs() < 1e-6);
        assert!((r.max_abs_drift_ms.unwrap() - 14.0).abs() < 1e-6);
        assert_eq!(r.series.len(), 10);
    }

    #[test]
    fn sync_report_without_overlap_is_empty() {
        let mut mic = LagTracker::default();
        mic.observe(5.0, 1.0, 0.01);
        let r = sync_report(&mic, &LagTracker::default(), 5.0);
        assert!(r.drift_ms.is_none());
        assert_eq!(r.series.len(), 1);
    }
}
