//! DualTrackRecorder end to end with fake sources (no sound card needed).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ta_audio::recorder::{MANIFEST_FILE, MIC_FILE, ManifestStatus, SYSTEM_FILE};
use ta_audio::{DualTrackRecorder, Manifest, PlainSource, RecorderConfig};
use ta_core::audio::{AudioChunk, AudioSource, ChunkSink, ENGINE_SAMPLE_RATE, SourceInfo, Track};
use ta_core::{Error, Result};

/// Emits a scripted list of chunks from its own thread, optionally paced.
struct FakeSource {
    track: Track,
    script: Vec<AudioChunk>,
    pace: Option<Duration>,
    fail_on_start: bool,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeSource {
    fn new(track: Track, script: Vec<AudioChunk>) -> Self {
        Self {
            track,
            script,
            pace: None,
            fail_on_start: false,
            stop: Arc::new(AtomicBool::new(false)),
            handle: None,
        }
    }
}

impl AudioSource for FakeSource {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: format!("fake:{:?}", self.track),
            name: "Fake device".into(),
            track: self.track,
        }
    }

    fn start(&mut self, mut sink: ChunkSink) -> Result<()> {
        if self.fail_on_start {
            return Err(Error::Audio("fake device unavailable".into()));
        }
        let script = std::mem::take(&mut self.script);
        let pace = self.pace;
        let stop = self.stop.clone();
        self.handle = Some(thread::spawn(move || {
            for chunk in script {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                if let Some(p) = pace {
                    thread::sleep(p);
                }
                sink(chunk);
            }
        }));
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        // An unpaced script is delivered in full (it takes microseconds):
        // interrupting it would make the number of written samples racy.
        if self.pace.is_some() {
            self.stop.store(true, Ordering::SeqCst);
        }
        if let Some(h) = self.handle.take() {
            h.join().unwrap();
        }
        Ok(())
    }
}

fn chunks(track: Track, start: f64, seconds: f64, value: f32) -> Vec<AudioChunk> {
    let per_chunk = 320; // 20 ms
    let n = (seconds * f64::from(ENGINE_SAMPLE_RATE)) as usize / per_chunk;
    (0..n)
        .map(|i| AudioChunk {
            track,
            sample_rate: ENGINE_SAMPLE_RATE,
            t0: start + (i * per_chunk) as f64 / f64::from(ENGINE_SAMPLE_RATE),
            samples: vec![value; per_chunk],
        })
        .collect()
}

fn read_wav(path: &std::path::Path) -> (hound::WavSpec, Vec<i16>) {
    let mut reader = hound::WavReader::open(path).unwrap();
    let spec = reader.spec();
    let samples = reader.samples::<i16>().map(|s| s.unwrap()).collect();
    (spec, samples)
}

fn recorder(dir: &std::path::Path, mic: FakeSource, system: FakeSource) -> DualTrackRecorder {
    let mut config = RecorderConfig::new(dir);
    config.flush_every = Duration::from_millis(100);
    DualTrackRecorder::new(
        Box::new(PlainSource::new(mic)),
        Box::new(PlainSource::new(system)),
        config,
    )
}

#[test]
fn writes_two_aligned_tracks_and_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("rec");

    let mic = FakeSource::new(Track::Mic, chunks(Track::Mic, 0.0, 2.0, 0.5));
    // System: starts 300 ms late, then a 500 ms hole (nothing played), then
    // a chunk at the wrong rate that must be rejected.
    let mut sys_script = chunks(Track::System, 0.3, 0.5, -0.25);
    sys_script.extend(chunks(Track::System, 1.3, 0.4, -0.25));
    sys_script.push(AudioChunk {
        track: Track::System,
        sample_rate: 48_000,
        t0: 1.7,
        samples: vec![0.0; 480],
    });
    let system = FakeSource::new(Track::System, sys_script);

    let mut rec = recorder(&out, mic, system);
    rec.start().unwrap();
    thread::sleep(Duration::from_millis(300));
    let manifest = rec.stop().unwrap();

    let (mic_spec, mic_samples) = read_wav(&out.join(MIC_FILE));
    let (sys_spec, sys_samples) = read_wav(&out.join(SYSTEM_FILE));
    assert_eq!(mic_spec.sample_rate, 16_000);
    assert_eq!(mic_spec.channels, 1);
    assert_eq!(mic_spec.bits_per_sample, 16);
    assert_eq!(sys_spec, mic_spec);

    // Same length: the system track is padded at the end to match.
    assert_eq!(mic_samples.len(), sys_samples.len());
    let rate = 16_000_f64;
    // Mic starts at 0 + its start offset (a few microseconds).
    assert!(mic_samples.len() as f64 >= 2.0 * rate);
    assert!(mic_samples.len() as f64 <= 2.0 * rate + 0.05 * rate);

    let at = |s: &[i16], t: f64| s[(t * rate) as usize];
    // Leading silence on system until 0.3 s, audio, hole, audio.
    assert_eq!(at(&sys_samples, 0.1), 0);
    assert!(at(&sys_samples, 0.5) < -8_000);
    assert_eq!(at(&sys_samples, 1.0), 0);
    assert!(at(&sys_samples, 1.5) < -8_000);
    assert_eq!(at(&sys_samples, 1.9), 0);
    assert!(at(&mic_samples, 1.0) > 16_000);

    // Manifest on disk equals the returned one.
    let on_disk: Manifest =
        serde_json::from_slice(&std::fs::read(out.join(MANIFEST_FILE)).unwrap()).unwrap();
    assert_eq!(on_disk.status, ManifestStatus::Complete);
    assert_eq!(on_disk.tracks.len(), 2);
    assert_eq!(manifest.status, ManifestStatus::Complete);
    let sys = &manifest.tracks[1];
    assert_eq!(sys.track, Track::System);
    assert_eq!(sys.rejected_chunks, 1);
    assert!((sys.first_chunk_t0_s.unwrap() - 0.3).abs() < 0.01);
    // 0.3 s leading + 0.5 s hole are recorder padding.
    assert!(
        (sys.gap_padding_s - 0.8).abs() < 0.01,
        "{}",
        sys.gap_padding_s
    );
    assert!(
        (sys.end_padding_s - 0.3).abs() < 0.01,
        "{}",
        sys.end_padding_s
    );
    assert_eq!(manifest.tracks[0].device.name, "Fake device");
    assert!((manifest.tracks[0].duration_s - sys.duration_s).abs() < 1e-9);
    assert!(manifest.sync.drift_ms.is_some());
}

#[test]
fn files_are_readable_while_recording() {
    let dir = tempfile::tempdir().unwrap();
    let mut mic = FakeSource::new(Track::Mic, chunks(Track::Mic, 0.0, 10.0, 0.1));
    mic.pace = Some(Duration::from_millis(5));
    let mut system = FakeSource::new(Track::System, chunks(Track::System, 0.0, 10.0, 0.1));
    system.pace = Some(Duration::from_millis(5));
    let mut rec = recorder(dir.path(), mic, system);
    rec.start().unwrap();
    thread::sleep(Duration::from_millis(600));

    // Simulates a crash: the files are read without finalising them.
    let (spec, samples) = read_wav(&dir.path().join(MIC_FILE));
    assert_eq!(spec.sample_rate, 16_000);
    assert!(!samples.is_empty(), "header updated by periodic flush");
    let partial: Manifest =
        serde_json::from_slice(&std::fs::read(dir.path().join(MANIFEST_FILE)).unwrap()).unwrap();
    assert_eq!(partial.status, ManifestStatus::Recording);

    let status = rec.status();
    assert!(status.mic.written_s > 0.0);

    let manifest = rec.stop().unwrap();
    assert_eq!(manifest.status, ManifestStatus::Complete);
}

#[test]
fn failing_source_aborts_start_and_marks_manifest_failed() {
    let dir = tempfile::tempdir().unwrap();
    let mic = FakeSource::new(Track::Mic, chunks(Track::Mic, 0.0, 0.2, 0.1));
    let mut system = FakeSource::new(Track::System, Vec::new());
    system.fail_on_start = true;
    let mut rec = recorder(dir.path(), mic, system);
    let err = rec.start().unwrap_err();
    assert!(err.to_string().contains("fake device unavailable"));
    assert!(!rec.is_running());
    let manifest: Manifest =
        serde_json::from_slice(&std::fs::read(dir.path().join(MANIFEST_FILE)).unwrap()).unwrap();
    assert_eq!(manifest.status, ManifestStatus::Failed);
}

#[test]
fn never_overwrites_a_previous_recording() {
    let dir = tempfile::tempdir().unwrap();
    let mut rec = recorder(
        dir.path(),
        FakeSource::new(Track::Mic, chunks(Track::Mic, 0.0, 0.1, 0.1)),
        FakeSource::new(Track::System, chunks(Track::System, 0.0, 0.1, 0.1)),
    );
    rec.start().unwrap();
    rec.stop().unwrap();

    let mut again = recorder(
        dir.path(),
        FakeSource::new(Track::Mic, Vec::new()),
        FakeSource::new(Track::System, Vec::new()),
    );
    assert!(again.start().is_err());
    // The first recording is intact.
    let (_, samples) = read_wav(&dir.path().join(MIC_FILE));
    // 100 ms, plus a start offset of the second source that depends on the
    // scheduler (a few ms on slow CI runners).
    assert!((1_600..1_760).contains(&samples.len()), "{}", samples.len());
}
