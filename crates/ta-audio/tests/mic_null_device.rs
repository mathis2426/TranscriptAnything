//! Exercises the real cpal capture path (thread, callback, resampler) on the
//! ALSA `null` device, which produces zeros without a sound card. Skipped
//! when the device cannot be opened (other OSes, minimal containers).

#![cfg(target_os = "linux")]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ta_audio::{
    CaptureSource, DeviceSelector, DualTrackRecorder, MicSource, PlainSource, RecorderConfig,
};
use ta_core::audio::{AudioChunk, AudioSource, ChunkSink, ENGINE_SAMPLE_RATE, SourceInfo, Track};

#[test]
fn null_device_delivers_contiguous_16k_chunks_in_real_time() {
    let Ok(mut mic) = MicSource::new(DeviceSelector::Id("alsa:null".into())) else {
        eprintln!("ALSA null device not available: skipped");
        return;
    };
    let chunks: Arc<Mutex<Vec<AudioChunk>>> = Arc::default();
    let store = chunks.clone();
    if mic
        .start(Box::new(move |c| store.lock().unwrap().push(c)))
        .is_err()
    {
        eprintln!("ALSA null device cannot be started: skipped");
        return;
    }
    std::thread::sleep(Duration::from_millis(1_500));
    mic.stop().unwrap();

    let chunks = chunks.lock().unwrap();
    assert!(!chunks.is_empty());
    let mut expected_t0 = 0.0;
    for c in chunks.iter() {
        assert_eq!(c.track, Track::Mic);
        assert_eq!(c.sample_rate, ENGINE_SAMPLE_RATE);
        assert!(
            (c.t0 - expected_t0).abs() < 1e-9,
            "chunks must be contiguous"
        );
        expected_t0 += c.duration();
    }
    // About 1.5 s of audio, whatever the null device's pacing.
    assert!(
        (1.2..1.8).contains(&expected_t0),
        "{expected_t0} s captured in 1.5 s"
    );
    let stats = mic.diagnostics().stats();
    assert!(stats.native_rate > 0);
    assert_eq!(stats.samples_out, (expected_t0 * 16_000.0).round() as u64);
}

/// System source that never delivers anything.
struct MuteSource;

impl AudioSource for MuteSource {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "mute".into(),
            name: "Mute".into(),
            track: Track::System,
        }
    }

    fn start(&mut self, _sink: ChunkSink) -> ta_core::Result<()> {
        Ok(())
    }

    fn stop(&mut self) -> ta_core::Result<()> {
        Ok(())
    }
}

#[test]
fn recorder_with_real_mic_writes_equal_length_tracks() {
    let Ok(mic) = MicSource::new(DeviceSelector::Id("alsa:null".into())) else {
        eprintln!("ALSA null device not available: skipped");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut rec = DualTrackRecorder::new(
        Box::new(mic),
        Box::new(PlainSource::new(MuteSource)),
        RecorderConfig::new(dir.path()),
    );
    if rec.start().is_err() {
        eprintln!("ALSA null device cannot be started: skipped");
        return;
    }
    std::thread::sleep(Duration::from_millis(1_200));
    let manifest = rec.stop().unwrap();
    let mic = &manifest.tracks[0];
    let sys = &manifest.tracks[1];
    assert!((1.0..1.5).contains(&mic.duration_s), "{}", mic.duration_s);
    assert_eq!(mic.samples, sys.samples);
    assert!((sys.end_padding_s - sys.duration_s).abs() < 1e-9);
    assert!(mic.capture.native_rate > 0);
    let reader = hound::WavReader::open(dir.path().join("mic.wav")).unwrap();
    assert_eq!(u64::from(reader.len()), mic.samples);
}
