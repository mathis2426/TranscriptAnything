//! One file transcription, from the user's click to the transcript: model
//! check → tools → video → audio extraction → engines → batch job
//! (`ta_pipeline::BatchJob`). Runs on its own thread; every change of
//! [`ImportStatus`] and every `JobEvent` goes to an [`ImportOutput`].
//!
//! The steps that touch the disk, the network or the engines are behind
//! [`ImportBackend`] so the runner is tested with fakes.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use ta_core::cancel::CancelToken;
use ta_core::job::JobEvent;
use ta_core::lang::LanguageProfile;
use ta_core::transcript::{Chapter, SourceKind, Transcript};
use ta_media::{MediaError, MediaInput, PrepareEvent, PreparedAudio, SidecarKind};
use ta_pipeline::batch::rfc3339_utc;
use ta_pipeline::{BatchAudio, BatchConfig, BatchJob, BatchReport, TranscriptMeta, WavAudio};

use super::engines::{ImportModel, ImportPlan, LoadedImport, missing_message};

/// What the user gave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImportSource {
    File { path: String },
    Url { url: String },
}

impl ImportSource {
    pub fn media_input(&self) -> MediaInput {
        match self {
            ImportSource::File { path } => MediaInput::File(PathBuf::from(path)),
            ImportSource::Url { url } => MediaInput::Youtube(url.trim().to_owned()),
        }
    }

    fn source_kind(&self, canonical_url: Option<&str>) -> SourceKind {
        match self {
            ImportSource::File { path } => SourceKind::File { path: path.clone() },
            ImportSource::Url { url } => SourceKind::Url {
                url: canonical_url.unwrap_or(url).to_owned(),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportPhase {
    Idle,
    Running,
    Finished,
    Failed,
    Cancelled,
}

/// Steps shown to the user, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportStep {
    /// « Téléchargement des outils » (ffmpeg, yt-dlp, Deno).
    Tools,
    /// « Téléchargement de la vidéo ».
    Video,
    /// « Extraction de l'audio ».
    Extract,
    /// « Chargement des modèles ».
    Models,
    /// « Transcription ».
    Transcribe,
}

/// Snapshot of the import, sent on every change (`import://status`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImportStatus {
    pub job_id: Option<String>,
    pub phase: ImportPhase,
    pub source: Option<ImportSource>,
    pub profile: LanguageProfile,
    /// Steps of this job, in order (depends on the input and on the tools
    /// already installed).
    pub steps: Vec<ImportStep>,
    pub step: Option<ImportStep>,
    /// Progress of the current step in `[0, 1]` (`None`: unknown).
    pub fraction: Option<f32>,
    /// What the step works on (tool name, model name).
    pub detail: Option<String>,
    /// Estimated remaining transcription time, in seconds.
    pub eta_s: Option<f64>,
    /// Video title or file name, once known.
    pub title: Option<String>,
    /// Duration of the audio, once known.
    pub duration_s: Option<f64>,
    /// Segments transcribed so far.
    pub segments: usize,
    /// French message of a failure.
    pub error: Option<String>,
    /// The failure is about models to download (« Modèles » screen).
    pub missing_models: bool,
    /// Non-fatal French notice (guard disabled…).
    pub notice: Option<String>,
    /// Measures of the finished job.
    pub report: Option<BatchReport>,
}

impl ImportStatus {
    pub fn idle(profile: LanguageProfile) -> Self {
        Self {
            job_id: None,
            phase: ImportPhase::Idle,
            source: None,
            profile,
            steps: Vec::new(),
            step: None,
            fraction: None,
            detail: None,
            eta_s: None,
            title: None,
            duration_s: None,
            segments: 0,
            error: None,
            missing_models: false,
            notice: None,
            report: None,
        }
    }
}

/// Where the job reports.
pub trait ImportOutput: Send + Sync + 'static {
    fn status(&self, status: &ImportStatus);
    fn job_event(&self, event: &JobEvent);
    /// The finished transcript (see [`super::on_transcript_ready`]).
    fn finished(&self, transcript: &Transcript);
}

/// Disk, network and engines.
pub trait ImportBackend: Send + Sync + 'static {
    /// Models of the profile and their presence on disk.
    fn models(&self, profile: &LanguageProfile) -> Result<(ImportPlan, Vec<ImportModel>), String>;
    /// Tools the input needs that must be downloaded.
    fn missing_tools(&self, input: &MediaInput) -> Vec<SidecarKind>;
    /// Tools download + video download + extraction.
    fn prepare(
        &self,
        input: &MediaInput,
        work_dir: &Path,
        on_event: &mut dyn FnMut(PrepareEvent),
        cancel: &CancelToken,
    ) -> Result<PreparedAudio, MediaError>;
    fn load(&self, plan: &ImportPlan, profile: &LanguageProfile) -> Result<LoadedImport, String>;
    /// Fresh temporary folder for one job.
    fn work_dir(&self, job_id: &str) -> PathBuf;
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Minimum delay between two status events of the same step.
const STATUS_THROTTLE: Duration = Duration::from_millis(150);

/// The status of the current job, shared with the commands.
pub struct StatusCell {
    status: Mutex<ImportStatus>,
    last_emit: Mutex<Option<Instant>>,
    output: Arc<dyn ImportOutput>,
}

impl StatusCell {
    pub fn new(profile: LanguageProfile, output: Arc<dyn ImportOutput>) -> Self {
        Self {
            status: Mutex::new(ImportStatus::idle(profile)),
            last_emit: Mutex::new(None),
            output,
        }
    }

    pub fn get(&self) -> ImportStatus {
        lock(&self.status).clone()
    }

    /// Applies `f`, then emits the status unless it is a small progress
    /// update shortly after the previous event.
    pub fn update(&self, f: impl FnOnce(&mut ImportStatus)) {
        let snapshot = {
            let mut s = lock(&self.status);
            let before = (s.phase, s.step, s.segments, s.title.clone());
            f(&mut s);
            let important = before != (s.phase, s.step, s.segments, s.title.clone());
            let mut last = lock(&self.last_emit);
            let due = last.is_none_or(|t| t.elapsed() >= STATUS_THROTTLE);
            if !(important || due) {
                return;
            }
            *last = Some(Instant::now());
            s.clone()
        };
        self.output.status(&snapshot);
    }

    pub fn output(&self) -> &Arc<dyn ImportOutput> {
        &self.output
    }
}

/// Everything a job needs.
pub struct JobContext {
    pub job_id: String,
    pub source: ImportSource,
    pub profile: LanguageProfile,
    pub backend: Arc<dyn ImportBackend>,
    pub status: Arc<StatusCell>,
    pub cancel: CancelToken,
}

/// How a job ended.
enum Failure {
    Cancelled,
    Error { message: String, models: bool },
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure::Error {
            message,
            models: false,
        }
    }
}

/// Runs a job to its end (blocking). `on_ready` receives the transcript
/// before the status turns `finished`.
pub fn run(ctx: &JobContext, on_ready: impl FnOnce(&Transcript)) -> Option<Transcript> {
    let work_dir = ctx.backend.work_dir(&ctx.job_id);
    let result = run_inner(ctx, &work_dir);
    let _ = std::fs::remove_dir_all(&work_dir);
    match result {
        Ok((transcript, report)) => {
            on_ready(&transcript);
            ctx.status.update(|s| {
                s.phase = ImportPhase::Finished;
                s.step = None;
                s.fraction = Some(1.0);
                s.eta_s = None;
                s.detail = None;
                s.segments = transcript.segments.len();
                s.duration_s = Some(transcript.duration);
                s.report = Some(report);
            });
            Some(transcript)
        }
        Err(failure) => {
            ctx.status.update(|s| {
                s.eta_s = None;
                match failure {
                    Failure::Cancelled => {
                        s.phase = ImportPhase::Cancelled;
                    }
                    Failure::Error { message, models } => {
                        s.phase = ImportPhase::Failed;
                        s.error = Some(message);
                        s.missing_models = models;
                    }
                }
            });
            None
        }
    }
}

/// Whether `path` is a WAV the batch job reads directly (no ffmpeg needed).
fn direct_wav(source: &ImportSource) -> Option<PathBuf> {
    let ImportSource::File { path } = source else {
        return None;
    };
    let path = PathBuf::from(path);
    let is_wav = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
    (is_wav && WavAudio::open(&path).is_ok()).then_some(path)
}

fn media_failure(e: MediaError) -> Failure {
    match e {
        MediaError::Cancelled | MediaError::Download(ta_models::DownloadError::Cancelled) => {
            Failure::Cancelled
        }
        other => Failure::from(media_message(&other)),
    }
}

/// French message for a media error.
pub fn media_message(e: &MediaError) -> String {
    match e {
        MediaError::InvalidUrl(m) => format!("Adresse refusée : {m}."),
        MediaError::Io { path, source } if source.kind() == std::io::ErrorKind::NotFound => {
            format!("Fichier introuvable : {}.", path.display())
        }
        MediaError::Download(d) => format!(
            "Le téléchargement a échoué ({d}). Vérifiez la connexion à Internet, puis réessayez."
        ),
        MediaError::UnsupportedPlatform { kind, .. } => {
            format!("L'outil « {kind} » n'est pas disponible pour cet ordinateur.")
        }
        MediaError::ProcessFailed { program, .. } if program.contains("yt-dlp") => format!(
            "YouTube a refusé le téléchargement ({e}). La vidéo est peut-être privée, réservée aux membres ou bloquée dans votre pays."
        ),
        MediaError::ProcessFailed { .. } => {
            format!("Le fichier n'a pas pu être lu ({e}). Est-ce bien un fichier audio ou vidéo ?")
        }
        other => format!("Préparation de l'audio impossible : {other}."),
    }
}

fn run_inner(ctx: &JobContext, work_dir: &Path) -> Result<(Transcript, BatchReport), Failure> {
    let status = &ctx.status;
    // 1. Models first: nothing is downloaded if they are missing.
    let (plan, models) = ctx.backend.models(&ctx.profile)?;
    if let Some(message) = missing_message(&models) {
        return Err(Failure::Error {
            message: format!(
                "Il manque des modèles pour transcrire en « {} » :\n{message}",
                crate::engines::profile_label(&ctx.profile)
            ),
            models: true,
        });
    }

    // 2. The audio.
    let input = ctx.source.media_input();
    let direct = direct_wav(&ctx.source);
    let mut steps = Vec::new();
    if direct.is_none() {
        if !ctx.backend.missing_tools(&input).is_empty() {
            steps.push(ImportStep::Tools);
        }
        if matches!(ctx.source, ImportSource::Url { .. }) {
            steps.push(ImportStep::Video);
        }
        steps.push(ImportStep::Extract);
    }
    steps.extend([ImportStep::Models, ImportStep::Transcribe]);
    let first = steps[0];
    status.update(|s| {
        s.steps = steps;
        s.step = Some(first);
        s.fraction = None;
    });
    if ctx.cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }

    let (wav, title, chapters, canonical_url) = match direct {
        Some(path) => {
            let title = ta_media::prepare::file_title(&path);
            (path, title, Vec::<Chapter>::new(), None)
        }
        None => {
            let prepared = ctx
                .backend
                .prepare(
                    &input,
                    work_dir,
                    &mut |e| on_prepare_event(status, &e),
                    &ctx.cancel,
                )
                .map_err(media_failure)?;
            let url = prepared.info.as_ref().and_then(|i| i.webpage_url.clone());
            let chapters = prepared.chapters();
            (prepared.wav, prepared.title, chapters, url)
        }
    };
    status.update(|s| s.title = Some(title.clone()));
    let mut audio = WavAudio::open(&wav)
        .map_err(|e| Failure::from(format!("Audio illisible après extraction : {e}.")))?;
    status.update(|s| s.duration_s = audio.duration_s());

    // 3. Engines.
    status.update(|s| {
        s.step = Some(ImportStep::Models);
        s.fraction = None;
        s.detail = Some(plan.batch.name.clone());
    });
    if ctx.cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    let loaded = ctx.backend.load(&plan, &ctx.profile)?;
    if ctx.cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }

    // 4. Transcription.
    status.update(|s| {
        s.step = Some(ImportStep::Transcribe);
        s.fraction = Some(0.0);
        s.notice = loaded.notice.clone();
    });
    let started = Instant::now();
    let output = Arc::clone(status.output());
    let cell = Arc::clone(status);
    let job = BatchJob::new(
        BatchConfig::new(ctx.job_id.clone(), ctx.profile.clone()),
        loaded.engines,
        move |event: JobEvent| {
            output.job_event(&event);
            match &event {
                JobEvent::Progress { fraction, .. } => {
                    let f = f64::from(*fraction);
                    let elapsed = started.elapsed().as_secs_f64();
                    cell.update(|s| {
                        s.fraction = Some(*fraction);
                        s.eta_s = eta(elapsed, f);
                    });
                }
                JobEvent::SegmentUpdated { .. } => cell.update(|s| s.segments += 1),
                _ => {}
            }
        },
    );
    let meta = TranscriptMeta {
        id: ctx.job_id.clone(),
        title,
        source: ctx.source.source_kind(canonical_url.as_deref()),
        created_at: rfc3339_utc(SystemTime::now()),
        chapters,
    };
    let out = job
        .run(&mut audio, meta, &ctx.cancel)
        .map_err(|e| match e {
            ta_core::Error::Cancelled => Failure::Cancelled,
            other => Failure::from(format!("La transcription a échoué : {other}.")),
        })?;
    Ok((out.transcript, out.report))
}

/// Remaining time from the elapsed time and the done fraction (`None` until
/// the estimate means something).
pub fn eta(elapsed_s: f64, fraction: f64) -> Option<f64> {
    ((0.02..1.0).contains(&fraction) && elapsed_s >= 2.0)
        .then(|| elapsed_s * (1.0 - fraction) / fraction)
}

fn on_prepare_event(status: &StatusCell, e: &PrepareEvent) {
    status.update(|s| match e {
        PrepareEvent::Tool {
            kind,
            index,
            count,
            progress,
        } => {
            s.step = Some(ImportStep::Tools);
            s.detail = Some(kind.name().to_owned());
            s.fraction = progress
                .fraction()
                .map(|f| ((*index as f64 + f) / (*count).max(1) as f64) as f32);
        }
        PrepareEvent::Metadata { title, duration_s } => {
            s.step = Some(ImportStep::Video);
            s.title = Some(title.clone());
            s.duration_s = *duration_s;
            s.detail = None;
            s.fraction = None;
        }
        PrepareEvent::Video(p) => {
            s.step = Some(ImportStep::Video);
            s.detail = None;
            s.fraction = p.fraction().map(|f| f as f32);
        }
        PrepareEvent::Extract(p) => {
            s.step = Some(ImportStep::Extract);
            s.detail = None;
            s.fraction = p.fraction().map(|f| f as f32);
        }
    });
}
