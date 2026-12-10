//! « Un fichier ou une vidéo » (lots 2.2 / 2.3): an audio or video file, or
//! a YouTube URL, transcribed on this computer.
//!
//! Network: only the downloads the user starts with « Transcrire » — the
//! missing tools (ffmpeg, yt-dlp, Deno; `ta-media`), the YouTube subtitles
//! (tried first, [`ImportOptions::use_subtitles`]) and the YouTube audio
//! when there are none. Models are never downloaded here: when one is
//! missing (and the video has no subtitles) the job fails with
//! `missing_models` and the UI offers the « Modèles » screen.
//!
//! Every finished transcript starts (or queues) its local AI summary
//! ([`crate::summary::auto_start`]) once saved.
//!
//! Commands: `import_status`, `import_models`, `import_start`,
//! `import_cancel`, `import_result`, `import_pick_file`.
//!
//! Events (main window):
//! * `import://status` — [`ImportStatus`] on every change (throttled
//!   progress);
//! * `import://job-event` — every `ta_core::job::JobEvent` of the batch job
//!   (`progress`, `segment_updated` as segments are transcribed, `warning`,
//!   `completed`, `failed`);
//! * `import://finished` — the finished `ta_core::transcript::Transcript`,
//!   emitted by [`on_transcript_ready`], after the app saved it in the
//!   library (`ta-store`, origin `import`).

pub mod engines;
pub mod job;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use ta_core::cancel::CancelToken;
use ta_core::job::JobEvent;
use ta_core::lang::LanguageProfile;
use ta_core::transcript::Transcript;
use ta_media::{
    MediaError, MediaInput, PrepareEvent, PreparedAudio, SidecarKind, SidecarManager,
    SubtitleFetch, VideoInfo,
};
use ta_models::{Downloader, DownloaderConfig};
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use engines::{ImportModel, ImportPlan, LoadedImport};
pub use job::{
    ImportBackend, ImportOptions, ImportOutput, ImportPhase, ImportSource, ImportStatus, StatusCell,
};

pub const STATUS_EVENT: &str = "import://status";
pub const JOB_EVENT: &str = "import://job-event";
pub const FINISHED_EVENT: &str = "import://finished";
const MAIN_WINDOW: &str = "main";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Called once per finished transcription, on the job thread. Today it
/// hands the transcript to the UI (`import://finished`); the library
/// (`ta-store`) will save it here.
pub fn on_transcript_ready(output: &dyn ImportOutput, transcript: &Transcript) {
    output.finished(transcript);
}

/// The import jobs: one at a time.
pub struct ImportManager {
    backend: Arc<dyn ImportBackend>,
    status: Arc<StatusCell>,
    running: Mutex<Option<CancelToken>>,
    last: Arc<Mutex<Option<Transcript>>>,
}

impl ImportManager {
    pub fn new(
        backend: Arc<dyn ImportBackend>,
        output: Arc<dyn ImportOutput>,
        profile: LanguageProfile,
    ) -> Self {
        Self {
            backend,
            status: Arc::new(StatusCell::new(profile, output)),
            running: Mutex::new(None),
            last: Arc::default(),
        }
    }

    pub fn status(&self) -> ImportStatus {
        self.status.get()
    }

    pub fn models(&self, profile: &LanguageProfile) -> Result<Vec<ImportModel>, String> {
        self.backend.models(profile).map(|(_, m)| m)
    }

    pub fn last(&self) -> Option<Transcript> {
        lock(&self.last).clone()
    }

    fn is_running(&self) -> bool {
        self.status.get().phase == ImportPhase::Running
    }

    /// Starts a job on its own thread. Refused while another one runs.
    pub fn start(
        &self,
        source: ImportSource,
        profile: LanguageProfile,
        options: ImportOptions,
    ) -> Result<ImportStatus, String> {
        let mut running = lock(&self.running);
        if self.is_running() {
            return Err(
                "Une transcription est déjà en cours : attendez la fin ou annulez-la.".into(),
            );
        }
        if let Some(message) = engines::unsupported_profile(&profile) {
            return Err(message);
        }
        match &source {
            ImportSource::Url { url } => {
                ta_media::validate_youtube_url(url).map_err(|e| job::media_message(&e))?;
            }
            ImportSource::File { path } if path.trim().is_empty() => {
                return Err("Choisissez un fichier.".into());
            }
            ImportSource::File { .. } => {}
        }
        let job_id = new_job_id();
        let cancel = CancelToken::new();
        *running = Some(cancel.clone());
        self.status.update(|s| {
            *s = ImportStatus::idle(profile.clone());
            s.job_id = Some(job_id.clone());
            s.phase = ImportPhase::Running;
            s.source = Some(source.clone());
        });
        let ctx = job::JobContext {
            job_id,
            source,
            profile,
            options,
            backend: Arc::clone(&self.backend),
            status: Arc::clone(&self.status),
            cancel,
        };
        let last = Arc::clone(&self.last);
        std::thread::Builder::new()
            .name("ta-import".into())
            .spawn(move || {
                let output = Arc::clone(ctx.status.output());
                job::run(&ctx, |t| {
                    *lock(&last) = Some(t.clone());
                    on_transcript_ready(output.as_ref(), t);
                });
            })
            .map_err(|e| format!("Impossible de démarrer la transcription : {e}"))?;
        Ok(self.status.get())
    }

    /// Asks the running job to stop (it reports `cancelled` when it has).
    pub fn cancel(&self) -> ImportStatus {
        if let Some(token) = lock(&self.running).as_ref() {
            token.cancel();
        }
        self.status.get()
    }
}

fn new_job_id() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("import-{ms}")
}

/// Real backend: models folder, sidecars folder, temporary folder.
pub struct DiskBackend {
    pub models_root: Option<PathBuf>,
    pub config_dir: Option<PathBuf>,
    pub sidecars: SidecarManager,
    pub temp_root: PathBuf,
}

impl ImportBackend for DiskBackend {
    fn models(&self, profile: &LanguageProfile) -> Result<(ImportPlan, Vec<ImportModel>), String> {
        let chosen = crate::engines::read_chosen(self.config_dir.as_deref());
        let plan = engines::plan_import(profile, chosen.as_ref())?;
        let models = engines::presence(self.models_root.as_deref(), &plan);
        Ok((plan, models))
    }

    fn missing_tools(&self, input: &MediaInput) -> Vec<SidecarKind> {
        ta_media::missing_sidecars(&self.sidecars, input)
    }

    fn missing_subtitle_tools(&self) -> Vec<SidecarKind> {
        ta_media::missing_subtitle_sidecars(&self.sidecars)
    }

    fn fetch_subtitles(
        &self,
        url: &str,
        work_dir: &Path,
        langs: &[String],
        on_event: &mut dyn FnMut(PrepareEvent),
        cancel: &CancelToken,
    ) -> Result<SubtitleFetch, MediaError> {
        ta_media::prepare_subtitles(&self.sidecars, url, work_dir, langs, on_event, cancel)
    }

    fn prepare(
        &self,
        input: &MediaInput,
        work_dir: &Path,
        known: Option<VideoInfo>,
        on_event: &mut dyn FnMut(PrepareEvent),
        cancel: &CancelToken,
    ) -> Result<PreparedAudio, MediaError> {
        ta_media::prepare_audio_with(&self.sidecars, input, work_dir, known, on_event, cancel)
    }

    fn load(&self, plan: &ImportPlan, profile: &LanguageProfile) -> Result<LoadedImport, String> {
        let root = self
            .models_root
            .as_deref()
            .ok_or("Dossier des modèles introuvable.")?;
        engines::load(root, plan, profile)
    }

    fn work_dir(&self, job_id: &str) -> PathBuf {
        self.temp_root.join(job_id)
    }
}

struct TauriOutput<R: Runtime>(AppHandle<R>);

impl<R: Runtime> TauriOutput<R> {
    fn emit<S: Serialize + Clone>(&self, event: &str, payload: S) {
        if let Err(e) = self.0.emit_to(MAIN_WINDOW, event, payload) {
            eprintln!("import: cannot emit {event}: {e}");
        }
    }
}

impl<R: Runtime> ImportOutput for TauriOutput<R> {
    fn status(&self, status: &ImportStatus) {
        self.emit(STATUS_EVENT, status);
    }
    fn job_event(&self, event: &JobEvent) {
        self.emit(JOB_EVENT, event);
    }
    fn finished(&self, transcript: &Transcript) {
        // Saved in the library before the front end hears about it, so the
        // « Bibliothèque » and « Récemment » lists already hold it.
        let saved = crate::library::save_transcript(&self.0, transcript, ta_store::Origin::Import);
        if let Err(e) = &saved {
            eprintln!("import: cannot save the transcript in the library: {e}");
        }
        // Importing a video means « summarise it »: every import (subtitles
        // or local transcription, standalone or for a project) queues its
        // summary, started now or once the local AI model is downloaded.
        // Queued before the front end hears about it, so the Compte rendu
        // opens on a running (or waiting) summary.
        if saved.is_ok() {
            crate::summary::auto_start(&self.0, &transcript.id);
        }
        self.emit(FINISHED_EVENT, transcript);
    }
}

/// Default profile: the one of the configuration chosen on the « Modèles »
/// screen, else French + English mixed.
pub(crate) fn default_profile(config_dir: Option<&Path>) -> LanguageProfile {
    crate::engines::read_chosen(config_dir)
        .map(|c| c.profile)
        .filter(|p| engines::unsupported_profile(p).is_none())
        .unwrap_or_default()
}

/// Registers the import state.
pub fn setup<R: Runtime>(app: &AppHandle<R>) {
    let data_dir = app.path().app_data_dir().ok();
    let models_root = crate::models::resolve_models_dir(
        std::env::var_os(crate::models::MODELS_DIR_ENV),
        data_dir.clone(),
    )
    .ok()
    .map(|d| d.path);
    let config_dir = app.path().app_config_dir().ok();
    let sidecars_dir = data_dir
        .clone()
        .unwrap_or_else(std::env::temp_dir)
        .join("sidecars");
    let temp_root = app
        .path()
        .app_cache_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("transcript-anything"))
        .join("import");
    // Leftovers of a previous run that was killed.
    let _ = std::fs::remove_dir_all(&temp_root);
    let profile = default_profile(config_dir.as_deref());
    let backend = DiskBackend {
        models_root,
        config_dir,
        sidecars: SidecarManager::new(sidecars_dir, Downloader::new(DownloaderConfig::default())),
        temp_root,
    };
    app.manage(ImportManager::new(
        Arc::new(backend),
        Arc::new(TauriOutput(app.clone())),
        profile,
    ));
}

#[tauri::command]
pub fn import_status(state: State<'_, ImportManager>) -> ImportStatus {
    state.status()
}

/// Models the profile needs for a file and whether they are on disk.
#[tauri::command]
pub async fn import_models(
    app: AppHandle,
    profile: LanguageProfile,
) -> Result<Vec<ImportModel>, String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<ImportManager>().models(&profile))
        .await
        .map_err(|e| e.to_string())?
}

/// Starts a transcription (user click). Downloads the missing tools and the
/// YouTube audio if needed.
#[tauri::command]
pub fn import_start(
    state: State<'_, ImportManager>,
    source: ImportSource,
    profile: LanguageProfile,
    options: Option<ImportOptions>,
) -> Result<ImportStatus, String> {
    state.start(source, profile, options.unwrap_or_default())
}

#[tauri::command]
pub fn import_cancel(state: State<'_, ImportManager>) -> ImportStatus {
    state.cancel()
}

/// The last finished transcript of this session.
#[tauri::command]
pub fn import_result(state: State<'_, ImportManager>) -> Option<Transcript> {
    state.last()
}

/// Native « open file » dialog filtered on audio and video files.
#[tauri::command]
pub async fn import_pick_file(app: AppHandle) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = std::sync::mpsc::channel();
    app.dialog()
        .file()
        .set_title("Choisir un fichier audio ou vidéo")
        .add_filter("Audio et vidéo", MEDIA_EXTENSIONS)
        .add_filter("Tous les fichiers", &["*"])
        .pick_file(move |path| {
            let _ = tx.send(path.and_then(|p| p.into_path().ok()));
        });
    tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten())
        .await
        .ok()
        .flatten()
        .map(|p| p.display().to_string())
}

/// Extensions offered by the file dialog (ffmpeg reads many more).
pub const MEDIA_EXTENSIONS: &[&str] = &[
    "mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "wma", "aiff", "mp4", "mkv", "mov", "avi",
    "webm", "wmv", "m4v", "mpg", "mpeg", "3gp",
];
