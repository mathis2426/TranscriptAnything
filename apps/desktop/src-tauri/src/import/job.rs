//! One file transcription, from the user's click to the transcript: model
//! check → tools → video → audio extraction → engines → batch job
//! (`ta_pipeline::BatchJob`). Runs on its own thread; every change of
//! [`ImportStatus`] and every `JobEvent` goes to an [`ImportOutput`].
//!
//! For a YouTube URL (unless the user unticked « Utiliser les sous-titres de
//! YouTube »), the subtitles published with the video are tried first
//! ([`ImportStep::Subtitles`], `ta_media::prepare_subtitles`): when there
//! are some, only that file is downloaded and becomes the transcript — no
//! audio, no models. Otherwise the job goes on with the audio as above.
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
use ta_core::transcript::{Chapter, Provenance, SUBTITLES_ENGINE, SourceKind, Transcript};
use ta_media::{
    MediaError, MediaInput, MergeOptions, PrepareEvent, PreparedAudio, SidecarKind, SubtitleFetch,
    SubtitleTrack, VideoInfo,
};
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

fn yes() -> bool {
    true
}

/// Choices of the import form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportOptions {
    /// « Utiliser les sous-titres de YouTube quand ils existent » (default:
    /// on). Ignored for files.
    #[serde(default = "yes")]
    pub use_subtitles: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            use_subtitles: true,
        }
    }
}

/// Subtitle languages wanted for a profile, in order (the video's own
/// language is tried after them by `ta_media::choose_subtitles`).
pub fn subtitle_langs(profile: &LanguageProfile) -> Vec<String> {
    match profile {
        LanguageProfile::French => vec!["fr".into()],
        LanguageProfile::English => vec!["en".into()],
        LanguageProfile::FrEnMixed => vec!["fr".into(), "en".into()],
        LanguageProfile::Other { lang } => lang.iter().cloned().collect(),
    }
}

/// « Sous-titres de l'auteur (fr) » / « Sous-titres automatiques de YouTube
/// (en) ».
pub fn subtitle_label(automatic: bool, lang: &str) -> String {
    if automatic {
        format!("Sous-titres automatiques de YouTube ({lang})")
    } else {
        format!("Sous-titres de l'auteur ({lang})")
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
    /// « Sous-titres de YouTube »: looking for them, then downloading them.
    Subtitles,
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
    /// Measures of the finished job (local transcription only).
    pub report: Option<BatchReport>,
    /// Where the text of the finished transcript comes from (subtitles or
    /// local transcription).
    pub provenance: Option<Provenance>,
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
            provenance: None,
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
    /// Tools the subtitle shortcut needs that must be downloaded.
    fn missing_subtitle_tools(&self) -> Vec<SidecarKind>;
    /// Tools download + video metadata + subtitle file only
    /// (`ta_media::prepare_subtitles`).
    fn fetch_subtitles(
        &self,
        url: &str,
        work_dir: &Path,
        langs: &[String],
        on_event: &mut dyn FnMut(PrepareEvent),
        cancel: &CancelToken,
    ) -> Result<SubtitleFetch, MediaError>;
    /// Tools download + video download + extraction. `known`: metadata
    /// already read by [`ImportBackend::fetch_subtitles`].
    fn prepare(
        &self,
        input: &MediaInput,
        work_dir: &Path,
        known: Option<VideoInfo>,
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
            let key = |s: &ImportStatus| {
                (
                    s.phase,
                    s.step,
                    s.segments,
                    s.title.clone(),
                    s.detail.clone(),
                )
            };
            let before = key(&s);
            f(&mut s);
            let important = before != key(&s);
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
    pub options: ImportOptions,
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
                s.report = report;
                s.provenance = transcript.provenance.clone();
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

/// The transcript made of the subtitles of a video.
fn subtitle_transcript(ctx: &JobContext, url: &str, fetch: &SubtitleFetch) -> Option<Transcript> {
    let SubtitleTrack { choice, lines } = fetch.track.as_ref()?;
    let segments = ta_media::captions::segments_from_lines(lines, &MergeOptions::default());
    let spoken = segments.iter().filter_map(|s| s.t1()).fold(0.0, f64::max);
    Some(Transcript {
        id: ctx.job_id.clone(),
        title: fetch.info.title.clone(),
        source: SourceKind::Url {
            url: fetch
                .info
                .webpage_url
                .clone()
                .unwrap_or_else(|| url.to_owned()),
        },
        created_at: rfc3339_utc(SystemTime::now()),
        duration: fetch.info.duration_s.unwrap_or(0.0).max(spoken),
        profile: ctx.profile.clone(),
        speakers: Vec::new(),
        segments,
        chapters: fetch.chapters(),
        summary: None,
        provenance: Some(Provenance::Subtitles {
            engine: SUBTITLES_ENGINE.into(),
            automatic: choice.automatic,
            lang: choice.lang.clone(),
        }),
    })
}

/// What the subtitle step left for the audio path.
struct SubtitleAttempt {
    info: VideoInfo,
    notice: String,
}

/// Step « Sous-titres de YouTube »: `Ok(Ok(transcript))` when the video's
/// subtitles make the transcript, `Ok(Err(attempt))` to go on with the
/// audio.
fn try_subtitles(
    ctx: &JobContext,
    url: &str,
    work_dir: &Path,
) -> Result<Result<Transcript, SubtitleAttempt>, Failure> {
    let status = &ctx.status;
    let mut steps = Vec::new();
    if !ctx.backend.missing_subtitle_tools().is_empty() {
        steps.push(ImportStep::Tools);
    }
    steps.push(ImportStep::Subtitles);
    let first = steps[0];
    status.update(|s| {
        s.steps = steps;
        s.step = Some(first);
        s.fraction = None;
    });
    if ctx.cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    let fetch = ctx
        .backend
        .fetch_subtitles(
            url,
            work_dir,
            &subtitle_langs(&ctx.profile),
            &mut |e| on_prepare_event(status, &e),
            &ctx.cancel,
        )
        .map_err(media_failure)?;
    if ctx.cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    if let Some(transcript) = subtitle_transcript(ctx, url, &fetch) {
        return Ok(Ok(transcript));
    }
    let notice = match &fetch.problem {
        Some(problem) => format!(
            "Les sous-titres de la vidéo n'ont pas pu être utilisés ({problem}) : la vidéo est transcrite sur cet ordinateur."
        ),
        None => "Cette vidéo n'a pas de sous-titres utilisables : elle est transcrite sur cet ordinateur.".into(),
    };
    Ok(Err(SubtitleAttempt {
        info: fetch.info,
        notice,
    }))
}

fn run_inner(
    ctx: &JobContext,
    work_dir: &Path,
) -> Result<(Transcript, Option<BatchReport>), Failure> {
    let status = &ctx.status;
    // 1. Models first: nothing is downloaded if they are missing — unless
    // the video's subtitles can do without them.
    let (plan, models) = ctx.backend.models(&ctx.profile)?;
    let missing = missing_message(&models).map(|message| Failure::Error {
        message: format!(
            "Il manque des modèles pour transcrire en « {} » :\n{message}",
            crate::engines::profile_label(&ctx.profile)
        ),
        models: true,
    });
    let subtitles_url = match &ctx.source {
        ImportSource::Url { url } if ctx.options.use_subtitles => Some(url.trim().to_owned()),
        _ => None,
    };
    let mut attempt = None;
    if let Some(url) = &subtitles_url {
        match try_subtitles(ctx, url, work_dir)? {
            Ok(transcript) => return Ok((transcript, None)),
            Err(a) => {
                status.update(|s| s.notice = Some(a.notice.clone()));
                attempt = Some(a);
            }
        }
    }
    if let Some(failure) = missing {
        return Err(failure);
    }

    // 2. The audio.
    let input = ctx.source.media_input();
    let direct = direct_wav(&ctx.source);
    let mut steps = Vec::new();
    if attempt.is_some() {
        steps.push(ImportStep::Subtitles);
    }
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
    let first = steps[usize::from(attempt.is_some())];
    status.update(|s| {
        s.steps = steps;
        s.step = Some(first);
        s.fraction = None;
        s.detail = None;
    });
    if ctx.cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    let subtitle_notice = attempt.as_ref().map(|a| a.notice.clone());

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
                    attempt.map(|a| a.info),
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
    let notice = [subtitle_notice, loaded.notice.clone()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
    status.update(|s| {
        s.step = Some(ImportStep::Transcribe);
        s.fraction = Some(0.0);
        s.notice = (!notice.is_empty()).then_some(notice);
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
    Ok((out.transcript, Some(out.report)))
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
            // The subtitle step reads the metadata too.
            s.step = Some(if s.steps.contains(&ImportStep::Video) {
                ImportStep::Video
            } else {
                ImportStep::Subtitles
            });
            s.title = Some(title.clone());
            s.duration_s = *duration_s;
            s.detail = None;
            s.fraction = None;
        }
        PrepareEvent::Subtitles { lang, automatic } => {
            s.step = Some(ImportStep::Subtitles);
            s.detail = Some(subtitle_label(*automatic, lang));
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
