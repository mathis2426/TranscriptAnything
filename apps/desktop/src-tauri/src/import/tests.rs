//! Import jobs with a fake backend (scripted engines, fake media) and the
//! model plan of each profile.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ta_core::cancel::CancelToken;
use ta_core::job::JobEvent;
use ta_core::lang::LanguageProfile;
use ta_core::testing::EnergyVad;
use ta_core::transcript::{Provenance, SourceKind, Transcript};
use ta_media::captions::parse_subtitles;
use ta_media::youtube::VideoChapter;
use ta_media::{
    DownloadProgress, FfmpegProgress, MediaError, MediaInput, PrepareEvent, PreparedAudio,
    SidecarKind, SubtitleChoice, SubtitleTrack, VideoInfo,
};
use ta_pipeline::sim::Scenario;
use ta_pipeline::{BatchConfig, BatchEngines};

use super::engines::{self, ImportModel, ImportPlan, ImportPurpose, LoadedImport};
use super::job::{ImportStep, eta};
use super::*;

#[derive(Default)]
struct Recorder {
    statuses: Mutex<Vec<ImportStatus>>,
    events: Mutex<Vec<JobEvent>>,
    finished: Mutex<Vec<Transcript>>,
    /// Phase seen in the last status when the transcript arrived.
    phase_at_finish: Mutex<Option<ImportPhase>>,
}

impl ImportOutput for Recorder {
    fn status(&self, status: &ImportStatus) {
        self.statuses.lock().unwrap().push(status.clone());
    }
    fn job_event(&self, event: &JobEvent) {
        self.events.lock().unwrap().push(event.clone());
    }
    fn finished(&self, transcript: &Transcript) {
        let phase = self.statuses.lock().unwrap().last().map(|s| s.phase);
        *self.phase_at_finish.lock().unwrap() = phase;
        self.finished.lock().unwrap().push(transcript.clone());
    }
}

fn scenario() -> Scenario {
    Scenario::new()
        .say(0.5, "bonjour à tous")
        .say(4.0, "on commence la réunion")
        .with_tail(1.0)
}

fn write_wav(path: &Path, samples: &[f32]) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for s in samples {
        w.write_sample((s * 32767.0) as i16).unwrap();
    }
    w.finalize().unwrap();
}

struct FakeBackend {
    dir: PathBuf,
    models_present: bool,
    tools_missing: bool,
    /// `prepare` waits for the cancellation.
    hang: bool,
    prepare_calls: AtomicUsize,
    /// Subtitles the video offers (`fetch_subtitles`).
    subtitles: Option<SubtitleChoice>,
    /// Their download fails with this reason.
    subtitle_problem: Option<String>,
    subtitle_calls: AtomicUsize,
    load_calls: AtomicUsize,
}

/// The realistic YouTube auto captions of the `ta-media` tests.
const AUTO_VTT: &str =
    include_str!("../../../../../crates/ta-media/tests/fixtures/youtube_auto.fr.vtt");

fn video_info() -> VideoInfo {
    VideoInfo {
        id: "dQw4w9WgXcQ".into(),
        title: "Ma vidéo".into(),
        duration_s: Some(7.0),
        uploader: None,
        webpage_url: Some("https://www.youtube.com/watch?v=dQw4w9WgXcQ".into()),
        language: Some("fr".into()),
        is_live: false,
        chapters: vec![VideoChapter {
            start_s: 0.0,
            end_s: 7.0,
            title: "Intro".into(),
        }],
        subtitle_langs: Vec::new(),
        automatic_caption_langs: vec!["fr-orig".into(), "en-fr".into()],
    }
}

fn no_subs() -> ImportOptions {
    ImportOptions {
        use_subtitles: false,
    }
}

impl FakeBackend {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ta-import-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self {
            dir,
            models_present: true,
            tools_missing: true,
            hang: false,
            prepare_calls: AtomicUsize::new(0),
            subtitles: None,
            subtitle_problem: None,
            subtitle_calls: AtomicUsize::new(0),
            load_calls: AtomicUsize::new(0),
        }
    }
}

impl ImportBackend for FakeBackend {
    fn models(&self, profile: &LanguageProfile) -> Result<(ImportPlan, Vec<ImportModel>), String> {
        let plan = engines::plan_import(profile, None)?;
        let mut models = engines::presence(Some(&self.dir.join("models")), &plan);
        if self.models_present {
            for m in &mut models {
                m.presence.present = true;
                m.presence.problem = None;
            }
        }
        Ok((plan, models))
    }

    fn missing_tools(&self, input: &MediaInput) -> Vec<SidecarKind> {
        if self.tools_missing {
            input.needed_sidecars().to_vec()
        } else {
            Vec::new()
        }
    }

    fn missing_subtitle_tools(&self) -> Vec<SidecarKind> {
        if self.tools_missing {
            vec![SidecarKind::YtDlp]
        } else {
            Vec::new()
        }
    }

    fn fetch_subtitles(
        &self,
        _url: &str,
        _work_dir: &Path,
        langs: &[String],
        on_event: &mut dyn FnMut(PrepareEvent),
        _cancel: &CancelToken,
    ) -> Result<SubtitleFetch, MediaError> {
        self.subtitle_calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(langs.first().map(String::as_str), Some("fr"));
        let info = video_info();
        on_event(PrepareEvent::Metadata {
            title: info.title.clone(),
            duration_s: info.duration_s,
        });
        let track = self.subtitles.clone().map(|choice| {
            on_event(PrepareEvent::Subtitles {
                lang: choice.lang.clone(),
                automatic: choice.automatic,
            });
            SubtitleTrack {
                choice,
                lines: parse_subtitles(AUTO_VTT),
            }
        });
        let (track, problem) = match &self.subtitle_problem {
            Some(p) => (None, Some(p.clone())),
            None => (track, None),
        };
        Ok(SubtitleFetch {
            info,
            track,
            problem,
        })
    }

    fn prepare(
        &self,
        input: &MediaInput,
        work_dir: &Path,
        _known: Option<VideoInfo>,
        on_event: &mut dyn FnMut(PrepareEvent),
        cancel: &CancelToken,
    ) -> Result<PreparedAudio, MediaError> {
        self.prepare_calls.fetch_add(1, Ordering::SeqCst);
        std::fs::create_dir_all(work_dir).unwrap();
        if self.tools_missing {
            on_event(PrepareEvent::Tool {
                kind: SidecarKind::Ffmpeg,
                index: 0,
                count: 1,
                progress: ta_models::download::Progress {
                    file: "ffmpeg.zip".into(),
                    file_index: 0,
                    file_count: 1,
                    file_downloaded: 50,
                    file_total: Some(100),
                    downloaded: 50,
                    total: Some(100),
                    bytes_per_sec: 1.0,
                    phase: Default::default(),
                    extracted_bytes: 0,
                },
            });
        }
        if self.hang {
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            return Err(MediaError::Cancelled);
        }
        let info = match input {
            MediaInput::Youtube(_) => {
                on_event(PrepareEvent::Metadata {
                    title: "Ma vidéo".into(),
                    duration_s: Some(7.0),
                });
                on_event(PrepareEvent::Video(DownloadProgress {
                    downloaded: 10,
                    total: Some(20),
                    speed: None,
                }));
                Some(video_info())
            }
            MediaInput::File(_) => None,
        };
        on_event(PrepareEvent::Extract(FfmpegProgress {
            out_time_s: 7.0,
            duration_s: Some(7.0),
            speed: None,
            done: true,
        }));
        let wav = work_dir.join("audio.wav");
        write_wav(&wav, &scenario().audio());
        Ok(PreparedAudio {
            wav,
            duration_s: Some(7.0),
            title: info.as_ref().map_or("fichier".into(), |i| i.title.clone()),
            info,
        })
    }

    fn load(&self, _plan: &ImportPlan, _profile: &LanguageProfile) -> Result<LoadedImport, String> {
        self.load_calls.fetch_add(1, Ordering::SeqCst);
        let sc = scenario();
        Ok(LoadedImport {
            engines: BatchEngines {
                vad: Box::new(EnergyVad::new(BatchConfig::vad_config())),
                asr: Arc::new(sc.batch_asr()),
                fallback: None,
            },
            notice: Some("garde-fou désactivé".into()),
        })
    }

    fn work_dir(&self, job_id: &str) -> PathBuf {
        self.dir.join("work").join(job_id)
    }
}

fn manager(backend: FakeBackend) -> (ImportManager, Arc<Recorder>, Arc<FakeBackend>) {
    let rec = Arc::new(Recorder::default());
    let backend = Arc::new(backend);
    let m = ImportManager::new(backend.clone(), rec.clone(), LanguageProfile::French);
    (m, rec, backend)
}

fn wait_done(m: &ImportManager) -> ImportStatus {
    let start = Instant::now();
    loop {
        let s = m.status();
        if s.phase != ImportPhase::Running {
            return s;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "job stuck: {s:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn steps_seen(rec: &Recorder) -> Vec<ImportStep> {
    let mut seen = Vec::new();
    for s in rec.statuses.lock().unwrap().iter() {
        if let Some(step) = s.step
            && seen.last() != Some(&step)
        {
            seen.push(step);
        }
    }
    seen
}

const URL: &str = "https://youtu.be/dQw4w9WgXcQ";

#[test]
fn a_youtube_url_goes_through_every_step() {
    let (m, rec, backend) = manager(FakeBackend::new("url"));
    let started = m
        .start(
            ImportSource::Url { url: URL.into() },
            LanguageProfile::French,
            no_subs(),
        )
        .unwrap();
    assert_eq!(started.phase, ImportPhase::Running);
    let done = wait_done(&m);
    assert_eq!(done.phase, ImportPhase::Finished, "{done:?}");
    assert_eq!(
        done.steps,
        [
            ImportStep::Tools,
            ImportStep::Video,
            ImportStep::Extract,
            ImportStep::Models,
            ImportStep::Transcribe
        ]
    );
    assert_eq!(steps_seen(&rec), done.steps);
    assert_eq!(done.title.as_deref(), Some("Ma vidéo"));
    assert_eq!(done.segments, 2);
    assert_eq!(done.notice.as_deref(), Some("garde-fou désactivé"));
    assert!(done.report.is_some() && done.error.is_none());

    let finished = rec.finished.lock().unwrap();
    assert_eq!(finished.len(), 1);
    let t = &finished[0];
    assert_eq!(t.title, "Ma vidéo");
    assert_eq!(
        t.source,
        SourceKind::Url {
            url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ".into()
        }
    );
    assert_eq!(t.chapters.len(), 1);
    assert_eq!(t.segments[0].verbatim(), "bonjour à tous");
    assert_eq!(t.id, done.job_id.clone().unwrap());
    // The transcript is out before the status says « finished ».
    assert_eq!(
        *rec.phase_at_finish.lock().unwrap(),
        Some(ImportPhase::Running)
    );
    assert_eq!(m.last().as_ref(), Some(t));

    let events = rec.events.lock().unwrap();
    assert_eq!(events.iter().filter(|e| e.segment().is_some()).count(), 2);
    assert!(matches!(events.last(), Some(JobEvent::Completed { .. })));
    // The temporary folder is gone.
    assert!(!backend.work_dir(&t.id).exists());
}

#[test]
fn missing_models_fail_before_any_download() {
    let mut b = FakeBackend::new("missing");
    b.models_present = false;
    let (m, rec, backend) = manager(b);
    m.start(
        ImportSource::Url { url: URL.into() },
        LanguageProfile::French,
        no_subs(),
    )
    .unwrap();
    let done = wait_done(&m);
    assert_eq!(done.phase, ImportPhase::Failed);
    assert!(done.missing_models);
    let error = done.error.unwrap();
    assert!(error.contains("Il manque des modèles"), "{error}");
    assert!(error.contains("Parakeet"), "{error}");
    // The guard model is optional: not listed as missing.
    assert!(!error.contains("Qwen3"), "{error}");
    assert_eq!(backend.prepare_calls.load(Ordering::SeqCst), 0);
    assert!(rec.finished.lock().unwrap().is_empty());
}

#[test]
fn a_job_can_be_cancelled_and_only_one_runs_at_a_time() {
    let mut b = FakeBackend::new("cancel");
    b.hang = true;
    let (m, rec, _) = manager(b);
    m.start(
        ImportSource::Url { url: URL.into() },
        LanguageProfile::French,
        no_subs(),
    )
    .unwrap();
    // Wait until the tools step is reported.
    let start = Instant::now();
    while m.status().step != Some(ImportStep::Tools) {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
    let err = m
        .start(
            ImportSource::File {
                path: "x.mp4".into(),
            },
            LanguageProfile::French,
            no_subs(),
        )
        .unwrap_err();
    assert!(err.contains("déjà en cours"), "{err}");
    m.cancel();
    let done = wait_done(&m);
    assert_eq!(done.phase, ImportPhase::Cancelled);
    assert!(done.error.is_none());
    assert!(rec.finished.lock().unwrap().is_empty());

    // A new job can start afterwards.
    assert!(
        m.start(
            ImportSource::File {
                path: "x.mp4".into()
            },
            LanguageProfile::French,
            no_subs()
        )
        .is_ok()
    );
    m.cancel();
    wait_done(&m);
}

#[test]
fn a_wav_file_is_read_directly() {
    let b = FakeBackend::new("wav");
    let wav = b.dir.join("dictée.wav");
    write_wav(&wav, &scenario().audio());
    let (m, rec, backend) = manager(b);
    m.start(
        ImportSource::File {
            path: wav.display().to_string(),
        },
        LanguageProfile::FrEnMixed,
        no_subs(),
    )
    .unwrap();
    let done = wait_done(&m);
    assert_eq!(done.phase, ImportPhase::Finished, "{done:?}");
    assert_eq!(done.steps, [ImportStep::Models, ImportStep::Transcribe]);
    assert_eq!(backend.prepare_calls.load(Ordering::SeqCst), 0);
    let t = rec.finished.lock().unwrap()[0].clone();
    assert_eq!(t.title, "dictée");
    assert_eq!(t.profile, LanguageProfile::FrEnMixed);
    assert!(matches!(t.source, SourceKind::File { ref path } if path.ends_with("dictée.wav")));
    assert!(wav.exists(), "the user's file is never deleted");
}

#[test]
fn bad_requests_are_refused_at_once() {
    let (m, _, _) = manager(FakeBackend::new("bad"));
    let err = m
        .start(
            ImportSource::Url {
                url: "https://example.com/video".into(),
            },
            LanguageProfile::French,
            no_subs(),
        )
        .unwrap_err();
    assert!(err.starts_with("Adresse refusée"), "{err}");
    let err = m
        .start(
            ImportSource::Url { url: URL.into() },
            LanguageProfile::Other { lang: None },
            no_subs(),
        )
        .unwrap_err();
    assert!(err.contains("Autre langue"), "{err}");
    assert_eq!(m.status().phase, ImportPhase::Idle);
}

#[test]
fn import_models_per_profile() {
    let ids = |p: &LanguageProfile| -> Vec<(ImportPurpose, String)> {
        let plan = engines::plan_import(p, None).unwrap();
        plan.picks()
            .into_iter()
            .map(|(purpose, pick)| (purpose, pick.model_id.clone()))
            .collect()
    };
    for p in [LanguageProfile::French, LanguageProfile::English] {
        assert_eq!(
            ids(&p),
            [
                (ImportPurpose::Vad, "silero-vad-v6".into()),
                (ImportPurpose::Transcription, "parakeet-tdt-0.6b-v3".into()),
                (ImportPurpose::Guard, "qwen3-asr-0.6b".into()),
            ]
        );
    }
    assert_eq!(
        ids(&LanguageProfile::FrEnMixed),
        [
            (ImportPurpose::Vad, "silero-vad-v6".into()),
            (ImportPurpose::Transcription, "qwen3-asr-0.6b".into()),
        ]
    );
    assert!(engines::plan_import(&LanguageProfile::Other { lang: None }, None).is_err());

    // Presence: nothing on disk → the required ones are reported.
    let root = std::env::temp_dir().join(format!("ta-import-presence-{}", std::process::id()));
    let plan = engines::plan_import(&LanguageProfile::French, None).unwrap();
    let models = engines::presence(Some(&root), &plan);
    assert!(models.iter().all(|m| !m.presence.present));
    assert_eq!(models.iter().filter(|m| m.required).count(), 2);
    let message = engines::missing_message(&models).unwrap();
    assert_eq!(message.lines().count(), 2, "{message}");
    // JSON shape for the UI: the presence is flattened.
    let json = serde_json::to_value(&models[2]).unwrap();
    assert_eq!(json["model_id"], "qwen3-asr-0.6b");
    assert_eq!(json["purpose"], "guard");
    assert_eq!(json["required"], false);
}

#[test]
fn remaining_time_estimate() {
    assert_eq!(eta(10.0, 0.5), Some(10.0));
    assert_eq!(eta(10.0, 0.01), None, "too early");
    assert_eq!(eta(1.0, 0.5), None, "too early");
    assert_eq!(eta(10.0, 1.0), None);
}

#[test]
fn media_errors_in_french() {
    let m = job::media_message(&MediaError::InvalidUrl("pas YouTube".into()));
    assert_eq!(m, "Adresse refusée : pas YouTube.");
    let m = job::media_message(&MediaError::Io {
        path: "/x/a.mp4".into(),
        source: std::io::Error::new(std::io::ErrorKind::NotFound, "nf"),
    });
    assert!(m.starts_with("Fichier introuvable"), "{m}");
    let m = job::media_message(&MediaError::ProcessFailed {
        program: "yt-dlp".into(),
        code: Some(1),
        stderr_tail: "Private video".into(),
    });
    assert!(m.contains("YouTube a refusé"), "{m}");
}

#[test]
fn status_json_shape() {
    let s = ImportStatus::idle(LanguageProfile::French);
    let json = serde_json::to_value(&s).unwrap();
    assert_eq!(json["phase"], "idle");
    assert_eq!(json["profile"]["kind"], "french");
    let src = serde_json::to_value(ImportSource::Url { url: URL.into() }).unwrap();
    assert_eq!(src, serde_json::json!({"kind": "url", "url": URL}));
}

fn auto_fr() -> SubtitleChoice {
    SubtitleChoice {
        key: "fr-orig".into(),
        lang: "fr".into(),
        automatic: true,
    }
}

#[test]
fn youtube_subtitles_replace_the_download_and_the_models() {
    let mut b = FakeBackend::new("subs");
    b.subtitles = Some(auto_fr());
    // No speech model on disk: the subtitles do not need them.
    b.models_present = false;
    let (m, rec, backend) = manager(b);
    m.start(
        ImportSource::Url { url: URL.into() },
        LanguageProfile::FrEnMixed,
        ImportOptions::default(),
    )
    .unwrap();
    let done = wait_done(&m);
    assert_eq!(done.phase, ImportPhase::Finished, "{done:?}");
    assert_eq!(done.steps, [ImportStep::Tools, ImportStep::Subtitles]);
    assert_eq!(steps_seen(&rec), done.steps);
    assert!(done.report.is_none() && done.error.is_none());
    assert_eq!(
        done.provenance,
        Some(Provenance::Subtitles {
            engine: "youtube-subtitles".into(),
            automatic: true,
            lang: "fr".into(),
        })
    );
    // Neither audio nor speech models.
    assert_eq!(backend.prepare_calls.load(Ordering::SeqCst), 0);
    assert_eq!(backend.load_calls.load(Ordering::SeqCst), 0);
    // The progress named the subtitles used.
    assert!(
        rec.statuses
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.detail.as_deref() == Some("Sous-titres automatiques de YouTube (fr)"))
    );

    let t = rec.finished.lock().unwrap()[0].clone();
    assert_eq!(t.title, "Ma vidéo");
    assert_eq!(t.chapters.len(), 1);
    assert_eq!(t.provenance, done.provenance);
    assert_eq!(t.profile, LanguageProfile::FrEnMixed);
    // Each sentence once, without timing tags or entities.
    let all = t
        .segments
        .iter()
        .map(|s| s.verbatim())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        all.starts_with("bonjour à tous et bienvenue dans cette vidéo"),
        "{all}"
    );
    assert_eq!(all.matches("bonjour à tous").count(), 1, "{all}");
    assert!(all.contains("l'équipe & moi"), "{all}");
    assert!(!all.contains('<'), "{all}");
    assert!(!backend.work_dir(&t.id).exists());
}

#[test]
fn without_subtitles_the_video_is_transcribed() {
    let (m, rec, backend) = manager(FakeBackend::new("nosubs"));
    m.start(
        ImportSource::Url { url: URL.into() },
        LanguageProfile::French,
        ImportOptions::default(),
    )
    .unwrap();
    let done = wait_done(&m);
    assert_eq!(done.phase, ImportPhase::Finished, "{done:?}");
    assert_eq!(
        done.steps,
        [
            ImportStep::Subtitles,
            ImportStep::Tools,
            ImportStep::Video,
            ImportStep::Extract,
            ImportStep::Models,
            ImportStep::Transcribe
        ]
    );
    let notice = done.notice.unwrap();
    assert!(notice.contains("pas de sous-titres"), "{notice}");
    assert!(notice.contains("garde-fou"), "{notice}");
    assert!(matches!(done.provenance, Some(Provenance::Asr { .. })));
    assert_eq!(backend.subtitle_calls.load(Ordering::SeqCst), 1);
    assert_eq!(backend.prepare_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        rec.finished.lock().unwrap()[0].segments[0].verbatim(),
        "bonjour à tous"
    );
}

#[test]
fn unusable_subtitles_and_missing_models_fail_before_the_audio() {
    let mut b = FakeBackend::new("subs-problem");
    b.subtitles = Some(auto_fr());
    b.subtitle_problem = Some("YouTube a refusé le téléchargement".into());
    b.models_present = false;
    let (m, rec, backend) = manager(b);
    m.start(
        ImportSource::Url { url: URL.into() },
        LanguageProfile::French,
        ImportOptions::default(),
    )
    .unwrap();
    let done = wait_done(&m);
    assert_eq!(done.phase, ImportPhase::Failed);
    assert!(done.missing_models);
    assert!(done.notice.unwrap().contains("YouTube a refusé"));
    assert_eq!(backend.prepare_calls.load(Ordering::SeqCst), 0);
    assert!(rec.finished.lock().unwrap().is_empty());
}

#[test]
fn unticking_the_option_skips_the_subtitles() {
    let mut b = FakeBackend::new("subs-off");
    b.subtitles = Some(auto_fr());
    let (m, _rec, backend) = manager(b);
    m.start(
        ImportSource::Url { url: URL.into() },
        LanguageProfile::French,
        no_subs(),
    )
    .unwrap();
    let done = wait_done(&m);
    assert_eq!(done.phase, ImportPhase::Finished, "{done:?}");
    assert_eq!(backend.subtitle_calls.load(Ordering::SeqCst), 0);
    assert!(matches!(done.provenance, Some(Provenance::Asr { .. })));
}

#[test]
fn subtitle_languages_follow_the_profile() {
    assert_eq!(job::subtitle_langs(&LanguageProfile::French), ["fr"]);
    assert_eq!(job::subtitle_langs(&LanguageProfile::English), ["en"]);
    assert_eq!(
        job::subtitle_langs(&LanguageProfile::FrEnMixed),
        ["fr", "en"]
    );
    assert_eq!(
        job::subtitle_label(false, "fr"),
        "Sous-titres de l'auteur (fr)"
    );
    // Options sent by an older front end: subtitles on.
    let o: ImportOptions = serde_json::from_str("{}").unwrap();
    assert!(o.use_subtitles);
}
