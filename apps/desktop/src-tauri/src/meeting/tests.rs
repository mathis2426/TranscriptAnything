//! Meetings with fake sound devices (chunks pushed by the test) and fake
//! engines (energy VAD, scripted ASR): no sound card, no model, no network.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ta_audio::recorder::{MANIFEST_FILE, MIC_FILE, SYSTEM_FILE};
use ta_audio::{CaptureSource, PlainSource};
use ta_core::audio::{AudioChunk, AudioSource, ChunkSink, ENGINE_SAMPLE_RATE, SourceInfo};
use ta_core::testing::EnergyVad;
use ta_core::transcript::SourceKind;
use ta_pipeline::sim::Scenario;
use ta_pipeline::{BatchConfig, BatchEngines};

use super::merge::{ME, ME_LABEL, OTHERS, OTHERS_LABEL};
use super::recording::{OpenedSources, PauseClock, new_recording_dir, no_system_notice};
use super::*;

type SharedSink = Arc<Mutex<Option<ChunkSink>>>;

/// Hands its sink to the test, which pushes the chunks.
struct ManualSource {
    track: Track,
    name: String,
    sink: SharedSink,
}

impl AudioSource for ManualSource {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: format!("fake:{:?}", self.track),
            name: self.name.clone(),
            track: self.track,
        }
    }
    fn start(&mut self, sink: ChunkSink) -> ta_core::Result<()> {
        *self.sink.lock().unwrap() = Some(sink);
        Ok(())
    }
    fn stop(&mut self) -> ta_core::Result<()> {
        *self.sink.lock().unwrap() = None;
        Ok(())
    }
}

struct FakeDevices {
    mic_name: String,
    with_system: bool,
    mic: SharedSink,
    system: SharedSink,
}

impl FakeDevices {
    fn new() -> Self {
        Self {
            mic_name: "Micro intégré".into(),
            with_system: true,
            mic: Arc::default(),
            system: Arc::default(),
        }
    }

    fn push(sink: &SharedSink, chunks: Vec<AudioChunk>) {
        let mut guard = sink.lock().unwrap();
        let sink = guard.as_mut().expect("source started");
        for c in chunks {
            sink(c);
        }
    }
}

impl MeetingDevices for FakeDevices {
    fn open(&self, _mic: Option<&MicChoice>) -> Result<OpenedSources, String> {
        let source = |track, name: &str, sink: &SharedSink| -> Box<dyn CaptureSource> {
            Box::new(PlainSource::new(ManualSource {
                track,
                name: name.into(),
                sink: Arc::clone(sink),
            }))
        };
        Ok(OpenedSources {
            mic: source(Track::Mic, &self.mic_name, &self.mic),
            system: self
                .with_system
                .then(|| source(Track::System, "Haut-parleurs", &self.system)),
            notices: if self.with_system {
                Vec::new()
            } else {
                vec![no_system_notice("test")]
            },
        })
    }
}

struct FakeEngines {
    /// Words of both tracks: the scripted ASR answers by time window.
    script: Scenario,
    models_present: AtomicBool,
    load_delay: Duration,
    load_vad_calls: AtomicUsize,
}

impl FakeEngines {
    fn new(script: Scenario) -> Self {
        Self {
            script,
            models_present: AtomicBool::new(true),
            load_delay: Duration::ZERO,
            load_vad_calls: AtomicUsize::new(0),
        }
    }
}

impl MeetingEngines for FakeEngines {
    fn models(&self, profile: &LanguageProfile) -> Result<(ImportPlan, Vec<ImportModel>), String> {
        let plan = import_engines::plan_import(profile, None)?;
        let mut models = import_engines::presence(Some(Path::new("/nonexistent")), &plan);
        if self.models_present.load(Ordering::SeqCst) {
            for m in &mut models {
                m.presence.present = true;
                m.presence.problem = None;
            }
        }
        Ok((plan, models))
    }

    fn load(&self, _plan: &ImportPlan, _profile: &LanguageProfile) -> Result<LoadedImport, String> {
        std::thread::sleep(self.load_delay);
        Ok(LoadedImport {
            engines: BatchEngines {
                vad: Box::new(EnergyVad::new(BatchConfig::vad_config())),
                asr: Arc::new(self.script.batch_asr()),
                fallback: None,
            },
            notice: None,
        })
    }

    fn load_vad(
        &self,
        _plan: &ImportPlan,
        _profile: &LanguageProfile,
    ) -> Result<Box<dyn Vad>, String> {
        self.load_vad_calls.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(EnergyVad::new(BatchConfig::vad_config())))
    }
}

#[derive(Default)]
struct Output {
    statuses: Mutex<Vec<MeetingStatus>>,
    finished: Mutex<Vec<Transcript>>,
}

impl MeetingOutput for Output {
    fn status(&self, status: &MeetingStatus) {
        self.statuses.lock().unwrap().push(status.clone());
    }
    fn finished(&self, transcript: &Transcript) -> Result<(), String> {
        self.finished.lock().unwrap().push(transcript.clone());
        Ok(())
    }
}

struct Harness {
    manager: MeetingManager,
    devices: Arc<FakeDevices>,
    engines: Arc<FakeEngines>,
    output: Arc<Output>,
    root: PathBuf,
}

fn harness(name: &str, devices: FakeDevices, engines: FakeEngines) -> Harness {
    let root = std::env::temp_dir().join(format!("ta-meeting-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let devices = Arc::new(devices);
    let engines = Arc::new(engines);
    let output = Arc::new(Output::default());
    let manager = MeetingManager::new(
        devices.clone(),
        engines.clone(),
        output.clone(),
        root.clone(),
        LanguageProfile::French,
    )
    .with_tick(Duration::from_millis(10));
    Harness {
        manager,
        devices,
        engines,
        output,
        root,
    }
}

fn wait_done(m: &MeetingManager) -> MeetingStatus {
    let start = Instant::now();
    loop {
        let s = m.status();
        if s.phase != MeetingPhase::Transcribing {
            return s;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "stuck: {s:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn request() -> MeetingRequest {
    MeetingRequest {
        title: Some("  Point projet  ".into()),
        profile: Some(LanguageProfile::French),
        mic: None,
    }
}

const ME_SAYS: &str = "bonjour à tous je présente le projet";
const THEY_SAY: &str = "merci on commence par le budget";

fn me() -> Scenario {
    Scenario::new().say(0.5, ME_SAYS).with_tail(1.0)
}

fn them() -> Scenario {
    Scenario::new().say(6.0, THEY_SAY).with_tail(1.0)
}

fn both() -> Scenario {
    Scenario::new().say(0.5, ME_SAYS).say(6.0, THEY_SAY)
}

fn read_samples(path: &Path) -> Vec<i16> {
    hound::WavReader::open(path)
        .unwrap()
        .samples::<i16>()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn records_both_tracks_then_transcribes_them_as_me_and_the_participants() {
    let h = harness("both", FakeDevices::new(), FakeEngines::new(both()));
    let s = h.manager.start(request()).unwrap();
    assert_eq!(s.phase, MeetingPhase::Recording);
    assert_eq!(s.title.as_deref(), Some("Point projet"));
    assert_eq!(s.system_name.as_deref(), Some("Haut-parleurs"));
    assert!(!s.hands_free);
    assert!(h.manager.start(request()).is_err(), "one meeting at a time");

    FakeDevices::push(&h.devices.mic, me().chunks(20, Track::Mic));
    FakeDevices::push(&h.devices.system, them().chunks(20, Track::System));
    std::thread::sleep(Duration::from_millis(50));
    let s = h.manager.stop().unwrap();
    assert_eq!(s.phase, MeetingPhase::Transcribing);
    let s = wait_done(&h.manager);
    assert_eq!(s.phase, MeetingPhase::Finished, "{s:?}");

    let dir = PathBuf::from(s.recording_dir.clone().unwrap());
    assert!(dir.starts_with(&h.root));
    for f in [MIC_FILE, SYSTEM_FILE, MANIFEST_FILE] {
        assert!(dir.join(f).is_file(), "{f} missing");
    }
    // Both tracks have the length of the longest one.
    let mic = read_samples(&dir.join(MIC_FILE));
    let system = read_samples(&dir.join(SYSTEM_FILE));
    assert_eq!(mic.len(), system.len());
    assert!(mic.len() as f64 >= them().duration_s() * f64::from(ENGINE_SAMPLE_RATE) * 0.99);

    let finished = h.output.finished.lock().unwrap();
    let t = &finished[0];
    assert_eq!(s.transcript_id.as_deref(), Some(t.id.as_str()));
    assert!(t.id.starts_with("meeting-"));
    assert_eq!(t.title, "Point projet");
    assert_eq!(t.source, SourceKind::Meeting);
    let lines: Vec<_> = t
        .segments
        .iter()
        .map(|s| (s.speaker, s.track, s.verbatim()))
        .collect();
    assert_eq!(
        lines,
        vec![
            (Some(ME), Track::Mic, ME_SAYS.to_owned()),
            (Some(OTHERS), Track::System, THEY_SAY.to_owned()),
        ]
    );
    let labels: Vec<_> = t.speakers.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, [ME_LABEL, OTHERS_LABEL]);
    assert!(t.duration >= them().duration_s() - 0.1);
    assert_eq!(h.engines.load_vad_calls.load(Ordering::SeqCst), 1);

    // The progress went through both tracks, in order.
    let steps: Vec<_> = h
        .output
        .statuses
        .lock()
        .unwrap()
        .iter()
        .filter_map(|s| s.step)
        .fold(Vec::new(), |mut v, step| {
            if v.last() != Some(&step) {
                v.push(step);
            }
            v
        });
    assert_eq!(
        steps,
        [
            MeetingStep::Models,
            MeetingStep::TranscribeMic,
            MeetingStep::TranscribeSystem,
            MeetingStep::Save,
        ]
    );
}

#[test]
fn my_voice_played_back_by_the_call_app_is_kept_once() {
    let h = harness("echo", FakeDevices::new(), FakeEngines::new(me()));
    h.manager.start(request()).unwrap();
    FakeDevices::push(&h.devices.mic, me().chunks(20, Track::Mic));
    FakeDevices::push(&h.devices.system, me().chunks(20, Track::System));
    h.manager.stop().unwrap();
    let s = wait_done(&h.manager);
    assert_eq!(s.phase, MeetingPhase::Finished, "{s:?}");
    let t = &h.output.finished.lock().unwrap()[0];
    assert_eq!(t.segments.len(), 1);
    assert_eq!(t.segments[0].speaker, Some(ME));
    assert!(s.notice.unwrap().contains("écho"));
}

#[test]
fn without_system_audio_the_microphone_alone_is_transcribed() {
    let devices = FakeDevices {
        with_system: false,
        mic_name: "Casque (AirPods de Marie Mains libres)".into(),
        ..FakeDevices::new()
    };
    let h = harness("mic-only", devices, FakeEngines::new(me()));
    let s = h.manager.start(request()).unwrap();
    assert_eq!(s.system_name, None);
    assert!(s.hands_free);
    assert!(s.notice.unwrap().contains("seule votre voix"));
    FakeDevices::push(&h.devices.mic, me().chunks(20, Track::Mic));
    h.manager.stop().unwrap();
    let s = wait_done(&h.manager);
    assert_eq!(s.phase, MeetingPhase::Finished, "{s:?}");
    let t = &h.output.finished.lock().unwrap()[0];
    assert_eq!(t.speakers.len(), 1);
    assert_eq!(t.segments.len(), 1);
    assert_eq!(h.engines.load_vad_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn pause_keeps_the_timeline_with_silence_and_stops_the_clock() {
    let h = harness(
        "pause",
        FakeDevices::new(),
        FakeEngines::new(Scenario::new()),
    );
    h.manager.start(request()).unwrap();
    let second = |start: f64, value: f32| -> Vec<AudioChunk> {
        (0..50)
            .map(|i| AudioChunk {
                track: Track::Mic,
                sample_rate: ENGINE_SAMPLE_RATE,
                t0: start + f64::from(i) * 0.02,
                samples: vec![value; 320],
            })
            .collect()
    };
    FakeDevices::push(&h.devices.mic, second(0.0, 0.5));
    let s = h.manager.pause().unwrap();
    assert_eq!(s.phase, MeetingPhase::Paused);
    FakeDevices::push(&h.devices.mic, second(1.0, 0.5));
    std::thread::sleep(Duration::from_millis(60));
    let paused_at = h.manager.status().elapsed_s;
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(h.manager.status().elapsed_s, paused_at, "clock stopped");
    let s = h.manager.resume().unwrap();
    assert_eq!(s.phase, MeetingPhase::Recording);
    FakeDevices::push(&h.devices.mic, second(2.0, 0.5));
    let s = h.manager.stop().unwrap();
    let dir = PathBuf::from(s.recording_dir.unwrap());
    // Constant tones, no scripted words: nothing to transcribe.
    let s = wait_done(&h.manager);
    assert_eq!(s.phase, MeetingPhase::Failed);
    assert!(s.error.unwrap().contains("Aucune parole"));
    assert!(h.output.finished.lock().unwrap().is_empty());

    let mic = read_samples(&dir.join(MIC_FILE));
    let sr = ENGINE_SAMPLE_RATE as usize;
    assert!(mic.len() >= 3 * sr);
    let loud = |r: std::ops::Range<usize>| mic[r].iter().all(|&v| v > 10_000);
    assert!(loud(0..sr), "first second kept");
    assert!(
        mic[sr + 100..2 * sr - 100].iter().all(|&v| v == 0),
        "pause is silence"
    );
    assert!(loud(2 * sr..3 * sr), "after the pause kept");
}

#[test]
fn missing_models_keep_the_recording_for_a_retry() {
    let engines = FakeEngines::new(me());
    engines.models_present.store(false, Ordering::SeqCst);
    let h = harness("models", FakeDevices::new(), engines);
    let s = h.manager.start(request()).unwrap();
    assert!(s.notice.unwrap().contains("modèles"));
    FakeDevices::push(&h.devices.mic, me().chunks(20, Track::Mic));
    h.manager.stop().unwrap();
    let s = wait_done(&h.manager);
    assert_eq!(s.phase, MeetingPhase::Failed);
    assert!(s.missing_models && s.can_retry);
    assert!(h.output.finished.lock().unwrap().is_empty());

    h.engines.models_present.store(true, Ordering::SeqCst);
    h.manager.retry().unwrap();
    let s = wait_done(&h.manager);
    assert_eq!(s.phase, MeetingPhase::Finished, "{s:?}");
    assert_eq!(h.output.finished.lock().unwrap()[0].segments.len(), 1);
}

#[test]
fn cancel_stops_the_transcription_and_keeps_the_recording() {
    let mut engines = FakeEngines::new(me());
    engines.load_delay = Duration::from_millis(200);
    let h = harness("cancel", FakeDevices::new(), engines);
    h.manager.start(request()).unwrap();
    FakeDevices::push(&h.devices.mic, me().chunks(20, Track::Mic));
    h.manager.stop().unwrap();
    h.manager.cancel();
    let s = wait_done(&h.manager);
    assert_eq!(s.phase, MeetingPhase::Cancelled);
    assert!(s.can_retry);
    assert!(
        PathBuf::from(s.recording_dir.unwrap())
            .join(MIC_FILE)
            .is_file()
    );
    assert!(h.output.finished.lock().unwrap().is_empty());
}

#[test]
fn commands_out_of_order_are_refused() {
    let h = harness("order", FakeDevices::new(), FakeEngines::new(me()));
    assert!(h.manager.stop().is_err());
    assert!(h.manager.pause().is_err());
    assert!(h.manager.retry().is_err());
    let other = MeetingRequest {
        profile: Some(LanguageProfile::Other { lang: None }),
        ..request()
    };
    assert!(h.manager.start(other).is_err());
    assert_eq!(h.manager.status().phase, MeetingPhase::Idle);
}

#[test]
fn recordings_never_overwrite_each_other() {
    let root = std::env::temp_dir().join(format!("ta-meeting-dirs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let a = new_recording_dir(&root, "2026-12-10T13:05:00Z").unwrap();
    let b = new_recording_dir(&root, "2026-12-10T13:05:00Z").unwrap();
    assert_ne!(a, b);
    assert_eq!(a.file_name().unwrap(), "reunion-2026-12-10T13-05-00Z");
    assert_eq!(b.file_name().unwrap(), "reunion-2026-12-10T13-05-00Z-2");
}

#[test]
fn pause_clock_excludes_pauses() {
    let t0 = Instant::now();
    let s = Duration::from_secs;
    let mut c = PauseClock::start(t0);
    c.pause(t0 + s(10));
    assert_eq!(c.elapsed(t0 + s(15)), s(10));
    c.pause(t0 + s(12)); // already paused: the first pause counts
    c.resume(t0 + s(20));
    assert_eq!(c.elapsed(t0 + s(25)), s(15));
    assert!(!c.is_paused());
}

/// The front end's guard (`src/lib/meeting.ts`) is tested on the same file.
const STATUS_FIXTURE: &str = include_str!("../../../src/fixtures/meeting-status.json");

/// JavaScript writes `130.0` as `130`: compare every number as an `f64`.
fn normalize(value: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::Number(n) => Value::from(n.as_f64().unwrap()),
        Value::Array(items) => Value::Array(items.iter().map(normalize).collect()),
        Value::Object(map) => {
            Value::Object(map.iter().map(|(k, v)| (k.clone(), normalize(v))).collect())
        }
        other => other.clone(),
    }
}

#[test]
fn status_json_is_what_the_front_end_reads() {
    let fixture: serde_json::Value = serde_json::from_str(STATUS_FIXTURE).unwrap();
    let track = |written_s, rms_dbfs, peak| TrackStatus {
        written_s,
        rms_dbfs,
        peak,
    };
    let recording = MeetingStatus {
        phase: MeetingPhase::Paused,
        title: Some("Point projet".into()),
        elapsed_s: 125.5,
        mic: track(130.0, -24.5, 0.5),
        system: track(130.0, -120.0, 0.0),
        mic_name: Some("Casque (AirPods Mains libres)".into()),
        hands_free: true,
        recording_dir: Some(
            r"C:\Users\marie\AppData\Roaming\transcript-anything\meetings\reunion-2026-12-10T13-05-00Z"
                .into(),
        ),
        notice: Some("Le son de l'ordinateur ne peut pas être enregistré ici.".into()),
        ..MeetingStatus::idle(LanguageProfile::French)
    };
    let transcribing = MeetingStatus {
        phase: MeetingPhase::Transcribing,
        title: Some("Point projet".into()),
        elapsed_s: 3600.0,
        mic: track(3600.0, -120.0, 0.0),
        system: track(3600.0, -120.0, 0.0),
        mic_name: Some("Micro intégré".into()),
        system_name: Some("Haut-parleurs".into()),
        step: Some(MeetingStep::TranscribeSystem),
        fraction: Some(0.75),
        eta_s: Some(120.0),
        segments: 42,
        recording_dir: Some("/data/meetings/reunion-x".into()),
        ..MeetingStatus::idle(LanguageProfile::FrEnMixed)
    };
    for (key, status) in [("recording", recording), ("transcribing", transcribing)] {
        assert_eq!(
            normalize(&serde_json::to_value(&status).unwrap()),
            normalize(&fixture[key]),
            "{key}"
        );
    }
}
