//! « Une réunion » (lot 4, v1): records a video call (Teams, Meet, Zoom…)
//! on two tracks — the microphone (« Moi ») and the sound of the computer
//! (« Participants », WASAPI loopback on Windows) — with
//! `ta_audio::DualTrackRecorder`, then transcribes both tracks with the
//! import's batch pipeline, merges them into one transcript, saves it in
//! the library (origin `meeting`) and starts the local AI summary.
//!
//! No live text in v1: the live pipeline (`crate::live`) owns its own
//! microphone and keeps a streaming engine loaded; running it during a call
//! would compete with the call app for the CPU/GPU and only give a draft
//! that the batch pass replaces anyway. The screen shows the recording
//! status and both input levels instead.
//!
//! Recordings stay in `<app data>/meetings/reunion-<date>/` (`mic.wav`,
//! `system.wav`, `manifest.json`), never overwritten; a failed or cancelled
//! transcription can be started again (`meeting_retry`).
//!
//! Network: none. Models are never downloaded here (missing ones fail the
//! transcription with `missing_models`; the recording is kept).
//!
//! Commands: `meeting_status`, `meeting_start`, `meeting_pause`,
//! `meeting_resume`, `meeting_stop`, `meeting_cancel`, `meeting_retry`.
//!
//! Event (main window): `meeting://status` — [`MeetingStatus`] every
//! 250 ms while recording, and on every change.

pub mod job;
pub mod merge;
pub mod recording;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use ta_audio::recorder::TrackStatus;
use ta_audio::{DualTrackRecorder, RecorderConfig};
use ta_core::audio::Track;
use ta_core::cancel::CancelToken;
use ta_core::lang::LanguageProfile;
use ta_core::transcript::Transcript;
use ta_core::vad::Vad;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use crate::import::engines::{self as import_engines, ImportModel, ImportPlan, LoadedImport};
use crate::live::settings::{MicChoice, looks_hands_free};
use job::{Failure, MeetingEngines, Recorded};
use recording::{MeetingDevices, PausableSource, PauseClock, SilentSource, new_recording_dir};

pub const STATUS_EVENT: &str = "meeting://status";
const MAIN_WINDOW: &str = "main";
/// Level reported while paused or before the first second.
const SILENCE_DBFS: f32 = -120.0;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MeetingPhase {
    Idle,
    Recording,
    Paused,
    Transcribing,
    Finished,
    Failed,
    Cancelled,
}

/// Steps of the transcription, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MeetingStep {
    /// « Chargement des modèles ».
    Models,
    /// « Transcription de votre voix » (microphone).
    TranscribeMic,
    /// « Transcription des participants » (system audio).
    TranscribeSystem,
    /// « Assemblage et enregistrement ».
    Save,
}

/// Snapshot of the meeting (`meeting://status`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MeetingStatus {
    pub phase: MeetingPhase,
    pub title: Option<String>,
    pub profile: LanguageProfile,
    /// Recorded time, pauses excluded.
    pub elapsed_s: f64,
    pub mic: TrackStatus,
    pub system: TrackStatus,
    pub mic_name: Option<String>,
    /// `None`: the system audio is not recorded.
    pub system_name: Option<String>,
    /// The microphone looks like a Bluetooth headset in hands-free mode.
    pub hands_free: bool,
    pub step: Option<MeetingStep>,
    /// Progress of the transcription in `[0, 1]`.
    pub fraction: Option<f32>,
    pub eta_s: Option<f64>,
    pub segments: usize,
    /// Library id of the finished transcript.
    pub transcript_id: Option<String>,
    /// Folder of the recording.
    pub recording_dir: Option<String>,
    pub error: Option<String>,
    /// The failure is about models to install (« Modèles » screen).
    pub missing_models: bool,
    /// French notices, one per line.
    pub notice: Option<String>,
    /// A recording can be transcribed again (`meeting_retry`).
    pub can_retry: bool,
}

impl MeetingStatus {
    pub fn idle(profile: LanguageProfile) -> Self {
        Self {
            phase: MeetingPhase::Idle,
            title: None,
            profile,
            elapsed_s: 0.0,
            mic: silent_track(),
            system: silent_track(),
            mic_name: None,
            system_name: None,
            hands_free: false,
            step: None,
            fraction: None,
            eta_s: None,
            segments: 0,
            transcript_id: None,
            recording_dir: None,
            error: None,
            missing_models: false,
            notice: None,
            can_retry: false,
        }
    }

    fn busy(&self) -> bool {
        matches!(
            self.phase,
            MeetingPhase::Recording | MeetingPhase::Paused | MeetingPhase::Transcribing
        )
    }
}

fn silent_track() -> TrackStatus {
    TrackStatus {
        written_s: 0.0,
        rms_dbfs: SILENCE_DBFS,
        peak: 0.0,
    }
}

/// Applies a change to the shared status and emits it (job thread).
pub type StatusUpdate = Arc<dyn Fn(&dyn Fn(&mut MeetingStatus)) + Send + Sync>;

/// Appends a notice line (once).
pub fn add_notice(s: &mut MeetingStatus, line: &str) {
    match &mut s.notice {
        Some(n) if n.lines().any(|l| l == line) => {}
        Some(n) => {
            n.push('\n');
            n.push_str(line);
        }
        None => s.notice = Some(line.to_owned()),
    }
}

/// What « Démarrer » sends.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct MeetingRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub profile: Option<LanguageProfile>,
    /// `None`: the system default microphone.
    #[serde(default)]
    pub mic: Option<MicChoice>,
}

/// Where the meeting reports.
pub trait MeetingOutput: Send + Sync + 'static {
    fn status(&self, status: &MeetingStatus);
    /// Saves the finished transcript in the library and starts the summary.
    fn finished(&self, transcript: &Transcript) -> Result<(), String>;
}

struct Recording {
    recorder: DualTrackRecorder,
    paused: Arc<AtomicBool>,
    clock: PauseClock,
    recorded: Recorded,
}

struct Inner {
    devices: Arc<dyn MeetingDevices>,
    engines: Arc<dyn MeetingEngines>,
    output: Arc<dyn MeetingOutput>,
    root: PathBuf,
    default_profile: LanguageProfile,
    tick: Duration,
    status: Mutex<MeetingStatus>,
    recording: Mutex<Option<Recording>>,
    cancel: Mutex<Option<CancelToken>>,
    last: Mutex<Option<Recorded>>,
}

impl Inner {
    /// Applies `f` to the status and emits it.
    fn update(&self, f: impl FnOnce(&mut MeetingStatus)) -> MeetingStatus {
        let snapshot = {
            let mut s = lock(&self.status);
            f(&mut s);
            s.clone()
        };
        self.output.status(&snapshot);
        snapshot
    }

    /// Live levels and elapsed time; `false` once the recording is over.
    fn tick(&self) -> bool {
        let (rec, elapsed, paused) = {
            let guard = lock(&self.recording);
            let Some(r) = guard.as_ref() else {
                return false;
            };
            (
                r.recorder.status(),
                r.clock.elapsed(Instant::now()),
                r.clock.is_paused(),
            )
        };
        self.update(|s| {
            s.elapsed_s = elapsed.as_secs_f64();
            if paused {
                s.mic = silent_track();
                s.system = silent_track();
            } else {
                s.mic = rec.mic.clone();
                s.system = rec.system.clone();
            }
            if let Some(e) = &rec.error {
                add_notice(s, &format!("Problème d'enregistrement : {e}"));
            }
        });
        true
    }
}

/// The meeting of the app: one at a time.
pub struct MeetingManager {
    inner: Arc<Inner>,
}

impl MeetingManager {
    pub fn new(
        devices: Arc<dyn MeetingDevices>,
        engines: Arc<dyn MeetingEngines>,
        output: Arc<dyn MeetingOutput>,
        root: PathBuf,
        default_profile: LanguageProfile,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                devices,
                engines,
                output,
                root,
                status: Mutex::new(MeetingStatus::idle(default_profile.clone())),
                default_profile,
                tick: Duration::from_millis(250),
                recording: Mutex::new(None),
                cancel: Mutex::new(None),
                last: Mutex::new(None),
            }),
        }
    }

    #[cfg(test)]
    fn with_tick(mut self, tick: Duration) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.tick = tick;
        }
        self
    }

    pub fn status(&self) -> MeetingStatus {
        lock(&self.inner.status).clone()
    }

    /// Opens the devices and starts recording.
    pub fn start(&self, req: MeetingRequest) -> Result<MeetingStatus, String> {
        let inner = &self.inner;
        let mut recording = lock(&inner.recording);
        if recording.is_some() || self.status().busy() {
            return Err(
                "Une réunion est déjà en cours d'enregistrement ou de transcription.".into(),
            );
        }
        let profile = req.profile.unwrap_or_else(|| inner.default_profile.clone());
        if let Some(message) = import_engines::unsupported_profile(&profile) {
            return Err(message);
        }
        let opened = inner.devices.open(req.mic.as_ref())?;
        let mut notices = opened.notices;
        let mic_name = ta_core::audio::AudioSource::info(opened.mic.as_ref()).name;
        let system_name = opened
            .system
            .as_ref()
            .map(|s| ta_core::audio::AudioSource::info(s.as_ref()).name);
        let system_captured = opened.system.is_some();
        let system = opened
            .system
            .unwrap_or_else(|| Box::new(SilentSource::new(Track::System)));

        let created_at = job::now_rfc3339();
        let dir = new_recording_dir(&inner.root, &created_at)
            .map_err(|e| format!("Impossible de créer le dossier de l'enregistrement : {e}"))?;
        let paused = Arc::new(AtomicBool::new(false));
        let mut recorder = DualTrackRecorder::new(
            Box::new(PausableSource::new(opened.mic, Arc::clone(&paused))),
            Box::new(PausableSource::new(system, Arc::clone(&paused))),
            RecorderConfig::new(&dir),
        );
        if let Err(e) = recorder.start() {
            drop(recorder);
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!("Impossible de démarrer l'enregistrement : {e}"));
        }

        // Missing models do not prevent recording: warn now rather than
        // after an hour of meeting.
        if let Ok((_, models)) = inner.engines.models(&profile)
            && import_engines::missing_message(&models).is_some()
        {
            notices.push("Des modèles de transcription manquent : l'enregistrement fonctionne, mais installez-les (écran « Modèles ») avant de terminer la réunion.".into());
        }

        let title = req
            .title
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Réunion".into());
        let recorded = Recorded {
            id: format!("meeting-{}", unix_ms()),
            dir: dir.clone(),
            title: title.clone(),
            profile: profile.clone(),
            system_captured,
            created_at,
        };
        *recording = Some(Recording {
            recorder,
            paused,
            clock: PauseClock::start(Instant::now()),
            recorded,
        });
        drop(recording);
        *lock(&inner.last) = None;

        let status = inner.update(|s| {
            *s = MeetingStatus::idle(profile);
            s.phase = MeetingPhase::Recording;
            s.title = Some(title);
            s.hands_free = looks_hands_free(&mic_name);
            s.mic_name = Some(mic_name);
            s.system_name = system_name;
            s.recording_dir = Some(dir.display().to_string());
            for n in &notices {
                add_notice(s, n);
            }
        });
        let ticker = Arc::clone(inner);
        std::thread::Builder::new()
            .name("ta-meeting-meter".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(ticker.tick);
                    if !ticker.tick() {
                        break;
                    }
                }
            })
            .map_err(|e| format!("Impossible de suivre l'enregistrement : {e}"))?;
        Ok(status)
    }

    fn set_paused(&self, pause: bool) -> Result<MeetingStatus, String> {
        let inner = &self.inner;
        let mut guard = lock(&inner.recording);
        let r = guard.as_mut().ok_or("Aucun enregistrement en cours.")?;
        let now = Instant::now();
        if pause {
            r.clock.pause(now);
        } else {
            r.clock.resume(now);
        }
        r.paused.store(pause, Ordering::SeqCst);
        let elapsed = r.clock.elapsed(now).as_secs_f64();
        drop(guard);
        Ok(inner.update(|s| {
            s.phase = if pause {
                MeetingPhase::Paused
            } else {
                MeetingPhase::Recording
            };
            s.elapsed_s = elapsed;
            if pause {
                s.mic = silent_track();
                s.system = silent_track();
            }
        }))
    }

    pub fn pause(&self) -> Result<MeetingStatus, String> {
        self.set_paused(true)
    }

    pub fn resume(&self) -> Result<MeetingStatus, String> {
        self.set_paused(false)
    }

    /// Stops the recording and starts its transcription.
    pub fn stop(&self) -> Result<MeetingStatus, String> {
        let inner = &self.inner;
        let Some(mut r) = lock(&inner.recording).take() else {
            return Err("Aucun enregistrement en cours.".into());
        };
        let elapsed = r.clock.elapsed(Instant::now()).as_secs_f64();
        let manifest = r.recorder.stop();
        let recorded = r.recorded;
        *lock(&inner.last) = Some(recorded.clone());
        match manifest {
            Ok(m) => {
                if let Some(e) = &m.error {
                    inner.update(|s| add_notice(s, &format!("Problème d'enregistrement : {e}")));
                }
            }
            Err(e) => {
                // The files hold what was written so far: try them anyway.
                eprintln!("meeting: recorder stop failed: {e}");
                inner.update(|s| {
                    add_notice(s, &format!("L'enregistrement s'est mal terminé ({e})."))
                });
            }
        }
        inner.update(|s| {
            s.elapsed_s = elapsed;
            s.mic = silent_track();
            s.system = silent_track();
        });
        self.transcribe(recorded)
    }

    fn transcribe(&self, recorded: Recorded) -> Result<MeetingStatus, String> {
        let inner = Arc::clone(&self.inner);
        let cancel = CancelToken::new();
        *lock(&inner.cancel) = Some(cancel.clone());
        let status = inner.update(|s| {
            s.phase = MeetingPhase::Transcribing;
            s.step = Some(MeetingStep::Models);
            s.fraction = None;
            s.eta_s = None;
            s.segments = 0;
            s.error = None;
            s.missing_models = false;
            s.transcript_id = None;
            s.can_retry = false;
        });
        std::thread::Builder::new()
            .name("ta-meeting".into())
            .spawn(move || run_transcription(&inner, &recorded, &cancel))
            .map_err(|e| format!("Impossible de démarrer la transcription : {e}"))?;
        Ok(status)
    }

    /// Stops the transcription (the recording is kept).
    pub fn cancel(&self) -> MeetingStatus {
        if let Some(token) = lock(&self.inner.cancel).as_ref() {
            token.cancel();
        }
        self.status()
    }

    /// Transcribes the last recording again (after a failure or a cancel).
    pub fn retry(&self) -> Result<MeetingStatus, String> {
        if self.status().busy() {
            return Err("Une réunion est déjà en cours.".into());
        }
        let recorded = lock(&self.inner.last)
            .clone()
            .ok_or("Aucun enregistrement à transcrire.")?;
        self.transcribe(recorded)
    }
}

fn run_transcription(inner: &Arc<Inner>, recorded: &Recorded, cancel: &CancelToken) {
    let up = Arc::clone(inner);
    let update: StatusUpdate = Arc::new(move |f: &dyn Fn(&mut MeetingStatus)| {
        up.update(f);
    });
    let result = job::transcribe(recorded, inner.engines.as_ref(), cancel, update)
        .and_then(|t| inner.output.finished(&t).map(|()| t).map_err(Failure::from));
    *lock(&inner.cancel) = None;
    inner.update(|s| {
        s.eta_s = None;
        match result {
            Ok(t) => {
                s.phase = MeetingPhase::Finished;
                s.step = None;
                s.fraction = Some(1.0);
                s.segments = t.segments.len();
                s.transcript_id = Some(t.id);
            }
            Err(Failure::Cancelled) => {
                s.phase = MeetingPhase::Cancelled;
                s.can_retry = true;
            }
            Err(Failure::Error { message, models }) => {
                s.phase = MeetingPhase::Failed;
                s.error = Some(message);
                s.missing_models = models;
                s.can_retry = true;
            }
        }
    });
}

fn unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

// ------------------------------------------------------------------ Tauri

/// The import's models and engines, from the models folder.
pub struct DiskEngines {
    pub models_root: Option<PathBuf>,
    pub config_dir: Option<PathBuf>,
}

impl DiskEngines {
    fn root(&self) -> Result<&Path, String> {
        self.models_root
            .as_deref()
            .ok_or_else(|| "Dossier des modèles introuvable.".into())
    }
}

impl MeetingEngines for DiskEngines {
    fn models(&self, profile: &LanguageProfile) -> Result<(ImportPlan, Vec<ImportModel>), String> {
        let chosen = crate::engines::read_chosen(self.config_dir.as_deref());
        let plan = import_engines::plan_import(profile, chosen.as_ref())?;
        let models = import_engines::presence(self.models_root.as_deref(), &plan);
        Ok((plan, models))
    }

    fn load(&self, plan: &ImportPlan, profile: &LanguageProfile) -> Result<LoadedImport, String> {
        import_engines::load(self.root()?, plan, profile)
    }

    fn load_vad(
        &self,
        plan: &ImportPlan,
        profile: &LanguageProfile,
    ) -> Result<Box<dyn Vad>, String> {
        import_engines::load_vad(self.root()?, plan, profile)
    }
}

struct TauriOutput<R: Runtime>(AppHandle<R>);

impl<R: Runtime> MeetingOutput for TauriOutput<R> {
    fn status(&self, status: &MeetingStatus) {
        if let Err(e) = self.0.emit_to(MAIN_WINDOW, STATUS_EVENT, status) {
            eprintln!("meeting: cannot emit {STATUS_EVENT}: {e}");
        }
    }

    fn finished(&self, transcript: &Transcript) -> Result<(), String> {
        crate::library::save_transcript(&self.0, transcript, ta_store::Origin::Meeting).map_err(
            |e| {
                format!(
                    "La transcription n'a pas pu être enregistrée dans la bibliothèque : {e}. L'enregistrement audio est conservé."
                )
            },
        )?;
        // The goal of a meeting is its compte rendu: queued right away; it
        // waits for the local AI model when missing (the Compte rendu
        // screen offers the download, then it starts by itself).
        crate::summary::auto_start(&self.0, &transcript.id);
        Ok(())
    }
}

/// Registers the meeting state.
pub fn setup<R: Runtime>(app: &AppHandle<R>) {
    let data_dir = app.path().app_data_dir().ok();
    let models_root = crate::models::resolve_models_dir(
        std::env::var_os(crate::models::MODELS_DIR_ENV),
        data_dir.clone(),
    )
    .ok()
    .map(|d| d.path);
    let config_dir = app.path().app_config_dir().ok();
    let root = data_dir
        .unwrap_or_else(|| std::env::temp_dir().join("transcript-anything"))
        .join("meetings");
    let profile = crate::import::default_profile(config_dir.as_deref());
    app.manage(MeetingManager::new(
        Arc::new(recording::SoundCard),
        Arc::new(DiskEngines {
            models_root,
            config_dir,
        }),
        Arc::new(TauriOutput(app.clone())),
        root,
        profile,
    ));
}

#[tauri::command]
pub fn meeting_status(state: State<'_, MeetingManager>) -> MeetingStatus {
    state.status()
}

/// « Démarrer l'enregistrement » (opens the sound devices: blocking).
#[tauri::command]
pub async fn meeting_start(
    app: AppHandle,
    request: Option<MeetingRequest>,
) -> Result<MeetingStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<MeetingManager>()
            .start(request.unwrap_or_default())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn meeting_pause(state: State<'_, MeetingManager>) -> Result<MeetingStatus, String> {
    state.pause()
}

#[tauri::command]
pub fn meeting_resume(state: State<'_, MeetingManager>) -> Result<MeetingStatus, String> {
    state.resume()
}

/// « Terminer »: closes the files and starts the transcription.
#[tauri::command]
pub async fn meeting_stop(app: AppHandle) -> Result<MeetingStatus, String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<MeetingManager>().stop())
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn meeting_cancel(state: State<'_, MeetingManager>) -> MeetingStatus {
    state.cancel()
}

#[tauri::command]
pub fn meeting_retry(state: State<'_, MeetingManager>) -> Result<MeetingStatus, String> {
    state.retry()
}
