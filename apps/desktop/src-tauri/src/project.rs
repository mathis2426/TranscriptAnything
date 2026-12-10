//! « Projets »: several sources (YouTube links, audio or video files,
//! library transcripts, PDF / DOCX / text documents, web pages) digested
//! into one course sheet (`ta_llm::course`, see [`course`]).
//!
//! A single worker thread runs the queue, one source at a time:
//!
//! 1. *transcribing*: a video or file goes through the import job
//!    (`crate::import`, subtitles first), a document is read
//!    (`ta-docs`, no network), a web page is downloaded (the user added
//!    it: a user-requested download) and read;
//! 2. *summarizing*: the transcript summary (`crate::summary`, queued like
//!    any import) or the document digest, then the ideas of the source
//!    (extraction pass); both are cached in `ta-store`;
//! 3. when no source of a project is left in the queue and its sources
//!    changed, the course sheet is written again from the cached ideas
//!    (grouping and scoring, one call per chapter, final calls: adding or
//!    removing a source never reads the other sources again), then the
//!    frames of its chapters are captured.
//!
//! The project may choose its model (« Rapide / Équilibré / Qualité »,
//! [`course::TIERS`]); otherwise the best installed one is used.
//!
//! Without the local AI model the queue waits (`waiting_for_model`) and
//! starts again once a model is downloaded ([`wake`]). Cancelling stops
//! the current source, which is marked as failed (« Réessayer »).
//!
//! Events: `project://changed` ([`ProjectChange`]) and `project://queue`
//! ([`QueueStatus`]).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use ta_core::cancel::CancelToken;
use ta_core::lang::LanguageProfile;
use ta_core::transcript::Summary;
use ta_llm::course::CourseSource;
use ta_llm::project::{ProjectOptions, ProjectProgress};
use ta_store::{
    DocumentKind, NewDocument, ProjectDetail, ProjectItem, ProjectSource, SourceInput,
    SourceStatus, Store,
};
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use crate::summary::{MissingModel, SummaryModel, SummarySession, Unavailable};

pub mod course;
pub mod web;

use course::FrameSource;

#[cfg(test)]
mod tests;

pub const CHANGED_EVENT: &str = "project://changed";
pub const QUEUE_EVENT: &str = "project://queue";
const MAIN_WINDOW: &str = "main";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectChange {
    pub project_id: String,
}

/// What the worker is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueStep {
    /// Transcribing a video (import job).
    Importing,
    /// Reading a document or a web page.
    Reading,
    /// Waiting for the transcript summary.
    Summarizing,
    /// Picking the ideas of the source (extraction pass).
    Themes,
    /// Writing the course sheet ([`QueueStatus::detail`] names the pass).
    Synthesis,
}

/// State of the project queue, sent with every change.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct QueueStatus {
    pub project_id: Option<String>,
    pub source_id: Option<String>,
    pub step: Option<QueueStep>,
    /// Progress of the step, 0 to 1, when known.
    pub fraction: Option<f32>,
    /// French label of the pass (« Chapitre 2 sur 4 »…).
    pub detail: Option<String>,
    /// Sources wait for the local AI model ([`Self::missing`]).
    pub waiting_for_model: bool,
    /// French reason when waiting.
    pub message: Option<String>,
    pub missing: Vec<MissingModel>,
}

/// What the queue needs from the app (tests fake it).
pub trait ProjectBackend: Send + Sync {
    fn store(&self) -> Result<Arc<Store>, String>;
    /// Transcribes a YouTube link or a media file (blocking); returns the
    /// id of the library transcript.
    fn import(
        &self,
        input: &SourceInput,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(Option<f32>),
    ) -> Result<String, String>;
    /// Waits for the library summary of a transcript (queued in the
    /// summary job when it has none).
    fn summary(
        &self,
        transcript_id: &str,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(Option<f32>),
    ) -> Result<Summary, String>;
    /// Whether a local AI model is installed.
    fn llm_available(&self) -> Result<(), Unavailable>;
    /// Starts the local AI engine.
    fn start_llm(&self) -> Result<Arc<dyn SummarySession>, String>;
    /// Reads a local document (no network).
    fn read_document(&self, path: &str) -> Result<ta_docs::ExtractedDocument, String>;
    /// Downloads and reads a web page (the user added it).
    fn fetch_web(
        &self,
        url: &str,
        cancel: &CancelToken,
    ) -> Result<ta_docs::ExtractedDocument, String>;
    /// Plans one model of the catalog (the model chosen for a project).
    fn plan_model(&self, model_id: &str) -> Result<SummaryModel, Unavailable> {
        Err(Unavailable {
            message: format!("Modèle indisponible : {model_id}."),
            missing: Vec::new(),
        })
    }
    /// Starts the local AI engine with a planned model.
    fn start_model(&self, model: &SummaryModel) -> Result<Arc<dyn SummarySession>, String> {
        let _ = model;
        self.start_llm()
    }
    /// Folder of the frames of a project (app data).
    fn frames_dir(&self, project_id: &str) -> Option<PathBuf> {
        let _ = project_id;
        None
    }
    /// Saves the frame of a video at `t` seconds as a JPEG (YouTube: a few
    /// seconds are downloaded, the user added the video).
    fn capture_frame(
        &self,
        video: &FrameSource,
        t: f64,
        output: &Path,
        cancel: &CancelToken,
    ) -> Result<(), String> {
        let _ = (video, t, output, cancel);
        Err("Captures indisponibles.".into())
    }
}

pub trait ProjectOutput: Send + Sync {
    fn changed(&self, project_id: &str);
    fn queue(&self, status: &QueueStatus);
}

/// Why a source stopped.
enum Stop {
    Cancelled,
    /// The local AI model is missing: back to the queue, waiting.
    NoModel(Unavailable),
    Failed(String),
}

impl From<String> for Stop {
    fn from(e: String) -> Self {
        Stop::Failed(e)
    }
}

impl From<&str> for Stop {
    fn from(e: &str) -> Self {
        Stop::Failed(e.to_owned())
    }
}

fn store_error(e: ta_store::Error) -> String {
    e.to_string()
}

/// The project queue.
#[derive(Clone)]
pub struct ProjectManager {
    inner: Arc<Inner>,
}

struct Inner {
    backend: Arc<dyn ProjectBackend>,
    output: Arc<dyn ProjectOutput>,
    status: Mutex<QueueStatus>,
    wake: Mutex<bool>,
    woken: Condvar,
    cancel: Mutex<CancelToken>,
    /// Sources skipped until the next wake (waiting for a model).
    blocked: Mutex<HashSet<String>>,
    options: ProjectOptions,
}

impl ProjectManager {
    pub fn new(
        backend: Arc<dyn ProjectBackend>,
        output: Arc<dyn ProjectOutput>,
        options: ProjectOptions,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                backend,
                output,
                status: Mutex::default(),
                wake: Mutex::new(false),
                woken: Condvar::new(),
                cancel: Mutex::new(CancelToken::new()),
                blocked: Mutex::default(),
                options,
            }),
        }
    }

    pub fn status(&self) -> QueueStatus {
        lock(&self.inner.status).clone()
    }

    fn set_status(&self, f: impl FnOnce(&mut QueueStatus)) {
        let status = {
            let mut s = lock(&self.inner.status);
            f(&mut s);
            s.clone()
        };
        self.inner.output.queue(&status);
    }

    fn changed(&self, project_id: &str) {
        self.inner.output.changed(project_id);
    }

    fn store(&self) -> Result<Arc<Store>, String> {
        self.inner.backend.store()
    }

    /// Wakes the worker: new sources, a downloaded model, a retry.
    pub fn wake(&self) {
        lock(&self.inner.blocked).clear();
        *lock(&self.inner.wake) = true;
        self.inner.woken.notify_all();
    }

    /// Stops the current source (it is marked as failed).
    pub fn cancel(&self) -> QueueStatus {
        lock(&self.inner.cancel).cancel();
        self.status()
    }

    /// Runs the worker on its own thread for the life of the app.
    pub fn spawn_worker(&self) {
        let manager = self.clone();
        let spawned = std::thread::Builder::new()
            .name("ta-projects".into())
            .spawn(move || {
                if let Ok(store) = manager.store()
                    && let Err(e) = store.requeue_interrupted_sources()
                {
                    eprintln!("projects: cannot requeue the sources: {e}");
                }
                loop {
                    manager.run_pending();
                    let mut wake = lock(&manager.inner.wake);
                    if !*wake {
                        // Also looks again now and then.
                        wake = manager
                            .inner
                            .woken
                            .wait_timeout(wake, Duration::from_secs(30))
                            .unwrap_or_else(|e| e.into_inner())
                            .0;
                    }
                    *wake = false;
                }
            });
        if let Err(e) = spawned {
            eprintln!("projects: cannot start the queue: {e}");
        }
    }

    /// Processes every queued source, then writes the stale syntheses.
    /// Blocking; the worker calls it on every wake (tests call it directly).
    pub fn run_pending(&self) {
        let Ok(store) = self.store() else {
            return;
        };
        loop {
            let blocked = lock(&self.inner.blocked).clone();
            let next = match store.queued_sources() {
                Ok(sources) => sources.into_iter().find(|s| !blocked.contains(&s.id)),
                Err(e) => {
                    eprintln!("projects: {e}");
                    None
                }
            };
            let Some(source) = next else {
                break;
            };
            *lock(&self.inner.cancel) = CancelToken::new();
            self.process(&store, &source);
        }
        let waiting = !lock(&self.inner.blocked).is_empty();
        for project_id in store.stale_projects().unwrap_or_default() {
            *lock(&self.inner.cancel) = CancelToken::new();
            match self.synthesize(&store, &project_id) {
                Ok(()) => {}
                Err(Stop::NoModel(u)) => {
                    self.wait_for_model(u);
                    return;
                }
                Err(Stop::Cancelled) => {
                    // Written again at the next wake.
                    let _ = store.mark_project_stale(&project_id);
                    break;
                }
                Err(Stop::Failed(e)) => {
                    eprintln!("projects: synthesis of {project_id} failed: {e}");
                }
            }
            self.changed(&project_id);
        }
        if !waiting {
            self.set_status(|s| *s = QueueStatus::default());
        }
    }

    fn wait_for_model(&self, u: Unavailable) {
        self.set_status(|s| {
            *s = QueueStatus {
                waiting_for_model: true,
                message: Some(u.message),
                missing: u.missing,
                ..QueueStatus::default()
            }
        });
    }

    fn process(&self, store: &Store, source: &ProjectSource) {
        let result = self.process_inner(store, source);
        let update = match result {
            Ok(()) => store.set_source_status(&source.id, SourceStatus::Ready, None),
            Err(Stop::Cancelled) => store.set_source_status(
                &source.id,
                SourceStatus::Error,
                Some("Annulé. Cliquez sur « Réessayer » pour reprendre."),
            ),
            Err(Stop::NoModel(u)) => {
                lock(&self.inner.blocked).insert(source.id.clone());
                self.wait_for_model(u);
                store.set_source_status(&source.id, SourceStatus::Queued, None)
            }
            Err(Stop::Failed(e)) => {
                store.set_source_status(&source.id, SourceStatus::Error, Some(&e))
            }
        };
        if let Err(e) = update {
            eprintln!("projects: cannot update source {}: {e}", source.id);
        }
        self.changed(&source.project_id);
    }

    fn step(&self, source: &ProjectSource, step: QueueStep, fraction: Option<f32>) {
        self.set_status(|s| {
            s.project_id = Some(source.project_id.clone());
            s.source_id = Some(source.id.clone());
            s.step = Some(step);
            s.fraction = fraction;
            s.detail = None;
            s.waiting_for_model = false;
            s.message = None;
            s.missing.clear();
        });
    }

    fn cancel_token(&self) -> CancelToken {
        lock(&self.inner.cancel).clone()
    }

    fn check(&self) -> Result<(), Stop> {
        if self.cancel_token().is_cancelled() {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }

    fn set_status_of(&self, store: &Store, source: &ProjectSource, status: SourceStatus) {
        if store.set_source_status(&source.id, status, None).is_ok() {
            self.changed(&source.project_id);
        }
    }

    fn process_inner(&self, store: &Store, source: &ProjectSource) -> Result<(), Stop> {
        let backend = &self.inner.backend;
        let cancel = self.cancel_token();
        let mut source = source.clone();
        // 1. The text of the source.
        if source.transcript_id.is_none() && source.document_id.is_none() {
            self.set_status_of(store, &source, SourceStatus::Transcribing);
            match &source.input {
                SourceInput::Youtube { .. } | SourceInput::Media { .. } => {
                    self.step(&source, QueueStep::Importing, None);
                    let progress_source = source.clone();
                    let id = backend.import(&source.input, &cancel, &mut |f| {
                        self.step(&progress_source, QueueStep::Importing, f)
                    });
                    self.check()?;
                    let id = id?;
                    source = store
                        .link_source_transcript(&source.id, &id)
                        .map_err(store_error)?;
                }
                SourceInput::Transcript { transcript_id } => {
                    source = store
                        .link_source_transcript(&source.id, transcript_id)
                        .map_err(store_error)?;
                }
                SourceInput::Document { path } => {
                    self.step(&source, QueueStep::Reading, None);
                    let doc = backend.read_document(path)?;
                    source = self.save_document(store, &source, doc, DocumentKind::Text, path)?;
                }
                SourceInput::Web { url } => {
                    self.step(&source, QueueStep::Reading, None);
                    let doc = backend.fetch_web(url, &cancel);
                    self.check()?;
                    source = self.save_document(store, &source, doc?, DocumentKind::Web, url)?;
                }
            }
            if let Some(id) = &source.transcript_id
                && let Ok(Some(item)) = store.item(id)
            {
                source = store
                    .set_source_title(&source.id, &item.title)
                    .map_err(store_error)?;
            }
            self.changed(&source.project_id);
        }
        self.check()?;

        // 2. Its digest and ideas (the local AI).
        let model = self.project_model(store, &source.project_id)?;
        self.set_status_of(store, &source, SourceStatus::Summarizing);
        let opts = &self.inner.options;
        let mut session: Option<Arc<dyn SummarySession>> = None;
        let result = (|| {
            let digest = if let Some(tid) = &source.transcript_id {
                let stored = store
                    .get(tid)
                    .map_err(store_error)?
                    .ok_or("Cette transcription n'est plus dans la bibliothèque.")?;
                let summary = match stored.transcript.summary {
                    Some(s) => s,
                    None => {
                        self.step(&source, QueueStep::Summarizing, None);
                        let progress_source = source.clone();
                        let summary = backend.summary(tid, &cancel, &mut |f| {
                            self.step(&progress_source, QueueStep::Summarizing, f)
                        });
                        self.check()?;
                        summary?
                    }
                };
                ta_llm::project::digest_of_summary(&summary)
            } else {
                let doc_id = source.document_id.as_deref().ok_or("Source sans texte.")?;
                let doc = store
                    .document(doc_id)
                    .map_err(store_error)?
                    .ok_or("Ce document a été supprimé.")?;
                match doc.digest {
                    Some(d) => d,
                    None => {
                        self.step(&source, QueueStep::Summarizing, Some(0.0));
                        let llm = session.insert(self.start_engine(model.as_ref())?).client();
                        let passages: Vec<_> =
                            doc.chunks.into_iter().map(|c| (c.anchor, c.text)).collect();
                        let progress_source = source.clone();
                        let digest = ta_llm::project::digest_document(
                            llm.as_ref(),
                            &doc.item.title,
                            &passages,
                            opts,
                            &mut |p| {
                                if let ProjectProgress::DocumentBlock { index, count } = p {
                                    self.step(
                                        &progress_source,
                                        QueueStep::Summarizing,
                                        Some(index as f32 / count.max(1) as f32),
                                    )
                                }
                            },
                            &cancel,
                        )
                        .map_err(|e| llm_error(&e))?;
                        store
                            .set_document_digest(doc_id, Some(&digest))
                            .map_err(store_error)?;
                        digest
                    }
                }
            };
            self.check()?;
            self.step(&source, QueueStep::Themes, None);
            let llm = match &session {
                Some(s) => s.client(),
                None => session.insert(self.start_engine(model.as_ref())?).client(),
            };
            let extract = ta_llm::course::extract_source(
                llm.as_ref(),
                &source.title,
                &digest,
                opts,
                &mut |_| {},
                &cancel,
            )
            .map_err(|e| llm_error(&e))?;
            store
                .set_source_extract(&source.id, Some(&extract))
                .map_err(store_error)?;
            // « Par source » and older readers.
            let themes = ta_llm::course::themes_of_extract(&source.id, &extract);
            store
                .set_source_themes(&source.id, Some(&themes))
                .map_err(store_error)?;
            Ok(())
        })();
        if let Some(s) = session {
            s.abort();
        }
        result
    }

    fn save_document(
        &self,
        store: &Store,
        source: &ProjectSource,
        doc: ta_docs::ExtractedDocument,
        fallback: DocumentKind,
        origin: &str,
    ) -> Result<ProjectSource, Stop> {
        let kind = match doc.kind {
            ta_docs::DocKind::Pdf => DocumentKind::Pdf,
            ta_docs::DocKind::Docx => DocumentKind::Docx,
            ta_docs::DocKind::Markdown => DocumentKind::Markdown,
            ta_docs::DocKind::Text => DocumentKind::Text,
            ta_docs::DocKind::Html => DocumentKind::Web,
        };
        let kind = if fallback == DocumentKind::Web {
            DocumentKind::Web
        } else {
            kind
        };
        let title = doc.title.clone().unwrap_or_else(|| source.title.clone());
        let saved = store
            .save_document(&NewDocument {
                title: title.clone(),
                kind,
                origin: origin.to_owned(),
                page_count: doc.page_count,
                chunks: doc
                    .chunks
                    .into_iter()
                    .map(|c| ta_store::DocumentChunk {
                        anchor: c.anchor,
                        text: c.text,
                    })
                    .collect(),
            })
            .map_err(store_error)?;
        store
            .link_source_document(&source.id, &saved.id)
            .map_err(store_error)?;
        store
            .set_source_title(&source.id, &saved.title)
            .map_err(store_error)
            .map_err(Stop::from)
    }

    /// The model of a project: its tier, else the best installed tier,
    /// else the usual summary model (`None`). Fails without any model.
    fn project_model(&self, store: &Store, project_id: &str) -> Result<Option<SummaryModel>, Stop> {
        let backend = &self.inner.backend;
        let tier = self.tier_of(store, project_id);
        let plans: Vec<SummaryModel> = course::TIERS
            .iter()
            .filter_map(|t| backend.plan_model(t.model_id).ok())
            .collect();
        let chosen = course::resolve_model(tier.as_deref(), &|id| plans.iter().any(|p| p.id == id));
        if let Some(p) = chosen.and_then(|id| plans.into_iter().find(|p| p.id == id)) {
            return Ok(Some(p));
        }
        backend.llm_available().map_err(Stop::NoModel)?;
        Ok(None)
    }

    fn start_engine(&self, model: Option<&SummaryModel>) -> Result<Arc<dyn SummarySession>, Stop> {
        Ok(match model {
            Some(m) => self.inner.backend.start_model(m)?,
            None => self.inner.backend.start_llm()?,
        })
    }

    fn synthesis_step(&self, project_id: &str, fraction: Option<f32>, detail: &str) {
        self.set_status(|s| {
            *s = QueueStatus {
                project_id: Some(project_id.to_owned()),
                step: Some(QueueStep::Synthesis),
                fraction,
                detail: Some(detail.to_owned()),
                ..QueueStatus::default()
            }
        });
    }

    fn synthesize(&self, store: &Store, project_id: &str) -> Result<(), Stop> {
        let material = store.project_material(project_id).map_err(store_error)?;
        if material.is_empty() {
            store
                .set_project_synthesis(project_id, None)
                .map_err(store_error)?;
            return Ok(());
        }
        let model = self.project_model(store, project_id)?;
        let title = store
            .project(project_id)
            .map_err(store_error)?
            .map(|d| d.project.title)
            .unwrap_or_default();
        let sources: Vec<CourseSource> = material
            .iter()
            .map(|m| CourseSource {
                source_id: m.source.id.clone(),
                title: m.source.title.clone(),
                // Sources read before the course sheet: their themes.
                extract: m.extract.clone().unwrap_or_else(|| {
                    ta_llm::course::extract_of_themes(
                        &course::overview_of(store, &m.source),
                        &m.themes,
                    )
                }),
                video: course::frame_source(store, &m.source).is_some(),
                duration_s: m
                    .source
                    .transcript_id
                    .as_deref()
                    .and_then(|t| store.item(t).ok().flatten())
                    .map(|i| i.duration)
                    .filter(|d| *d > 0.0),
            })
            .collect();
        self.synthesis_step(project_id, Some(0.0), "Démarrage de l'IA locale…");
        let cancel = self.cancel_token();
        let session = self.start_engine(model.as_ref())?;
        let result = ta_llm::course::build_course(
            session.client().as_ref(),
            &title,
            &sources,
            &self.inner.options,
            &mut |p| {
                if let Some((fraction, detail)) = pass_label(&p) {
                    self.synthesis_step(project_id, Some(fraction), &detail);
                }
            },
            &cancel,
        );
        session.abort();
        self.check()?;
        let mut synthesis = result.map_err(|e| llm_error(&e))?;
        if let Some(course) = synthesis.course.as_mut() {
            self.synthesis_step(project_id, Some(0.95), "Captures des vidéos…");
            let all: Vec<ProjectSource> = material.into_iter().map(|m| m.source).collect();
            self.attach_frames(store, project_id, course, &all);
        }
        synthesis.generated_at = ta_store::time::now_rfc3339();
        store
            .set_project_synthesis(project_id, Some(&synthesis))
            .map_err(store_error)?;
        Ok(())
    }

    // --- Commands (also used by the tests) -------------------------------

    /// Adds sources: `text` holds links (one per line: YouTube or web
    /// pages), `paths` local files (media or documents), `transcripts`
    /// library ids. Returns what was added and what was refused.
    pub fn add(&self, project_id: &str, request: &AddRequest) -> Result<AddOutcome, String> {
        let store = self.store()?;
        let mut outcome = AddOutcome::default();
        let mut inputs = Vec::new();
        for line in request.text.as_deref().unwrap_or("").lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match classify_link(line) {
                Ok(input) => inputs.push((input, line.to_owned())),
                Err(reason) => outcome.rejected.push(Rejected {
                    input: line.to_owned(),
                    reason,
                }),
            }
        }
        for path in &request.paths {
            match classify_path(path) {
                Ok(input) => inputs.push((input, file_name(path))),
                Err(reason) => outcome.rejected.push(Rejected {
                    input: file_name(path),
                    reason,
                }),
            }
        }
        for id in &request.transcripts {
            let item = store
                .item(id)
                .map_err(store_error)?
                .ok_or("Cette transcription n'est plus dans la bibliothèque.")?;
            inputs.push((
                SourceInput::Transcript {
                    transcript_id: id.clone(),
                },
                item.title,
            ));
        }
        let existing: Vec<SourceInput> = store
            .project(project_id)
            .map_err(store_error)?
            .ok_or("Ce projet n'existe plus.")?
            .sources
            .into_iter()
            .map(|s| s.input)
            .collect();
        for (input, title) in inputs {
            if existing.contains(&input) || outcome.added.iter().any(|s| s.input == input) {
                outcome.rejected.push(Rejected {
                    input: title,
                    reason: "déjà dans le projet".into(),
                });
                continue;
            }
            outcome.added.push(
                store
                    .add_project_source(project_id, &input, &title)
                    .map_err(store_error)?,
            );
        }
        if !outcome.added.is_empty() {
            self.changed(project_id);
            self.wake();
        }
        Ok(outcome)
    }

    pub fn retry(&self, source_id: &str) -> Result<ProjectSource, String> {
        let store = self.store()?;
        let source = store
            .set_source_status(source_id, SourceStatus::Queued, None)
            .map_err(store_error)?;
        self.changed(&source.project_id);
        self.wake();
        Ok(source)
    }

    pub fn remove(&self, source_id: &str) -> Result<bool, String> {
        let store = self.store()?;
        let Some(source) = store.project_source(source_id).map_err(store_error)? else {
            return Ok(false);
        };
        if self.status().source_id.as_deref() == Some(source_id) {
            self.cancel();
        }
        let removed = store
            .remove_project_source(source_id)
            .map_err(store_error)?;
        self.changed(&source.project_id);
        self.wake();
        Ok(removed)
    }

    /// « Régénérer »: writes the synthesis again from the cached themes.
    pub fn regenerate(&self, project_id: &str) -> Result<(), String> {
        self.store()?
            .mark_project_stale(project_id)
            .map_err(store_error)?;
        self.changed(project_id);
        self.wake();
        Ok(())
    }
}

/// Progress (0 to 1) and French label of a pass of the course sheet.
fn pass_label(p: &ProjectProgress) -> Option<(f32, String)> {
    Some(match *p {
        ProjectProgress::Cluster { .. } => (0.1, "Regroupement des idées…".to_owned()),
        ProjectProgress::Chapter { index, count } => (
            0.15 + 0.6 * index as f32 / count.max(1) as f32,
            format!("Chapitre {} sur {count}…", index + 1),
        ),
        ProjectProgress::Finish { index, count } => (
            0.75 + 0.2 * index as f32 / count.max(1) as f32,
            "Résumé, carte des notions et checklist…".to_owned(),
        ),
        _ => return None,
    })
}

fn llm_error(e: &ta_core::Error) -> Stop {
    match e {
        ta_core::Error::Cancelled => Stop::Cancelled,
        e => Stop::Failed(format!("L'IA locale n'a pas pu lire cette source ({e}).")),
    }
}

/// Sources to add to a project.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AddRequest {
    /// Links, one per line.
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub transcripts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Rejected {
    pub input: String,
    /// French reason.
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AddOutcome {
    pub added: Vec<ProjectSource>,
    pub rejected: Vec<Rejected>,
}

/// A YouTube link, else a web page (http or https only).
pub fn classify_link(line: &str) -> Result<SourceInput, String> {
    if let Ok(url) = ta_media::validate_youtube_url(line) {
        return Ok(SourceInput::Youtube { url });
    }
    let lower = line.to_ascii_lowercase();
    let looks_youtube = lower.contains("youtube.com") || lower.contains("youtu.be");
    if looks_youtube {
        return Err("lien YouTube non reconnu (vidéo seule, pas de playlist)".into());
    }
    web::validate_url(line).map(|url| SourceInput::Web { url })
}

/// A media file (transcribed) or a document (read).
pub fn classify_path(path: &str) -> Result<SourceInput, String> {
    let p = Path::new(path);
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if crate::import::MEDIA_EXTENSIONS.contains(&ext.as_str()) {
        Ok(SourceInput::Media {
            path: path.to_owned(),
        })
    } else if ta_docs::DOCUMENT_EXTENSIONS.contains(&ext.as_str()) {
        Ok(SourceInput::Document {
            path: path.to_owned(),
        })
    } else {
        Err("type de fichier non pris en charge (audio, vidéo, PDF, DOCX, TXT, Markdown)".into())
    }
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_owned())
}

// --- The app backend -------------------------------------------------------

struct AppBackend<R: Runtime> {
    app: AppHandle<R>,
}

impl<R: Runtime> AppBackend<R> {
    fn summary_backend(&self) -> Result<Arc<dyn crate::summary::SummaryBackend>, String> {
        self.app
            .try_state::<crate::summary::SummaryManager>()
            .map(|m| m.backend())
            .ok_or_else(|| "Résumé indisponible.".into())
    }
}

/// Polls every quarter of a second (the import and summary jobs report
/// through events made for the UI).
const POLL: Duration = Duration::from_millis(250);

impl<R: Runtime> ProjectBackend for AppBackend<R> {
    fn store(&self) -> Result<Arc<Store>, String> {
        self.app.state::<crate::library::Library>().store()
    }

    fn import(
        &self,
        input: &SourceInput,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(Option<f32>),
    ) -> Result<String, String> {
        use crate::import::{ImportManager, ImportOptions, ImportPhase, ImportSource};
        let source = match input {
            SourceInput::Youtube { url } => ImportSource::Url { url: url.clone() },
            SourceInput::Media { path } => ImportSource::File { path: path.clone() },
            _ => return Err("Cette source ne se transcrit pas.".into()),
        };
        let manager = self.app.state::<ImportManager>();
        // One import at a time: wait for the user's own import to end.
        let job_id = loop {
            if cancel.is_cancelled() {
                return Err("Annulé.".into());
            }
            let profile = manager.status().profile;
            if manager.status().phase != ImportPhase::Running {
                match manager.start(source.clone(), profile, ImportOptions::default()) {
                    Ok(status) => break status.job_id.unwrap_or_default(),
                    Err(e) if manager.status().phase == ImportPhase::Running => {
                        eprintln!("projects: import busy: {e}");
                    }
                    Err(e) => return Err(e),
                }
            }
            std::thread::sleep(POLL);
        };
        loop {
            let status = manager.status();
            if status.job_id.as_deref() != Some(&job_id) {
                return Err("La transcription a été remplacée par une autre.".into());
            }
            match status.phase {
                ImportPhase::Running => {
                    if cancel.is_cancelled() {
                        manager.cancel();
                    }
                    progress(status.fraction);
                }
                ImportPhase::Finished => return Ok(job_id),
                ImportPhase::Cancelled => return Err("Transcription annulée.".into()),
                ImportPhase::Failed | ImportPhase::Idle => {
                    return Err(status
                        .error
                        .unwrap_or_else(|| "La transcription a échoué.".into()));
                }
            }
            std::thread::sleep(POLL);
        }
    }

    fn summary(
        &self,
        transcript_id: &str,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(Option<f32>),
    ) -> Result<Summary, String> {
        use crate::summary::{SummaryManager, SummaryPhase};
        let manager = self.app.state::<SummaryManager>();
        let store = self.store()?;
        let before = manager.status().job_id;
        manager.enqueue(transcript_id);
        loop {
            if let Ok(Some(stored)) = store.get(transcript_id)
                && let Some(summary) = stored.transcript.summary
            {
                return Ok(summary);
            }
            let status = manager.status();
            let ours = status.transcript_id.as_deref() == Some(transcript_id);
            if ours && status.phase == SummaryPhase::Running {
                if cancel.is_cancelled() {
                    manager.cancel();
                }
                progress(Some(status.fraction));
            } else if ours && status.job_id != before {
                match status.phase {
                    SummaryPhase::Failed => {
                        return Err(status.error.unwrap_or_else(|| "Le résumé a échoué.".into()));
                    }
                    SummaryPhase::Cancelled => return Err("Résumé annulé.".into()),
                    _ => {}
                }
            } else if cancel.is_cancelled() {
                manager.dequeue(transcript_id);
                return Err("Annulé.".into());
            } else if !status.queued.iter().any(|q| q == transcript_id)
                && status.phase != SummaryPhase::Running
            {
                // Dropped from the queue (model removed...): ask again.
                manager.enqueue(transcript_id);
            }
            std::thread::sleep(POLL);
        }
    }

    fn llm_available(&self) -> Result<(), Unavailable> {
        self.summary_backend()
            .map_err(|message| Unavailable {
                message,
                missing: Vec::new(),
            })?
            .plan(&LanguageProfile::default())
            .map(|_| ())
    }

    fn start_llm(&self) -> Result<Arc<dyn SummarySession>, String> {
        let backend = self.summary_backend()?;
        let model = backend
            .plan(&LanguageProfile::default())
            .map_err(|u| u.message)?;
        backend.start(&model)
    }

    fn read_document(&self, path: &str) -> Result<ta_docs::ExtractedDocument, String> {
        ta_docs::extract_file(Path::new(path)).map_err(|e| {
            let mut s = e.to_string();
            if let Some(first) = s.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            s + "."
        })
    }

    fn fetch_web(
        &self,
        url: &str,
        cancel: &CancelToken,
    ) -> Result<ta_docs::ExtractedDocument, String> {
        web::fetch(url, cancel)
    }

    fn plan_model(&self, model_id: &str) -> Result<SummaryModel, Unavailable> {
        self.summary_backend()
            .map_err(|message| Unavailable {
                message,
                missing: Vec::new(),
            })?
            .plan_id(model_id)
    }

    fn start_model(&self, model: &SummaryModel) -> Result<Arc<dyn SummarySession>, String> {
        self.summary_backend()?.start(model)
    }

    fn frames_dir(&self, project_id: &str) -> Option<PathBuf> {
        let safe = !project_id.is_empty()
            && project_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        let data = self.app.path().app_data_dir().ok()?;
        safe.then(|| data.join("projects").join(project_id).join("frames"))
    }

    fn capture_frame(
        &self,
        video: &FrameSource,
        t: f64,
        output: &Path,
        cancel: &CancelToken,
    ) -> Result<(), String> {
        let data = self.app.path().app_data_dir().map_err(|e| e.to_string())?;
        let sidecars = ta_media::SidecarManager::new(
            data.join("sidecars"),
            ta_models::Downloader::new(ta_models::DownloaderConfig::default()),
        );
        let ffmpeg = sidecars.ffmpeg().map_err(|e| e.to_string())?;
        if let Some(dir) = output.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        match video {
            FrameSource::File { path } => {
                ta_media::frames::capture_file_frame(&ffmpeg, path, t, output, cancel)
            }
            FrameSource::Youtube { url } => {
                let ytdlp = sidecars.ytdlp().map_err(|e| e.to_string())?;
                let work = self
                    .app
                    .path()
                    .app_cache_dir()
                    .unwrap_or_else(|_| std::env::temp_dir().join("transcript-anything"))
                    .join("frames")
                    .join(output.file_stem().unwrap_or_default());
                ta_media::frames::capture_youtube_frame(
                    &ytdlp, &ffmpeg, url, t, &work, output, cancel,
                )
            }
        }
        .map(|_| ())
        .map_err(|e| e.to_string())
    }
}

struct TauriOutput<R: Runtime>(AppHandle<R>);

impl<R: Runtime> ProjectOutput for TauriOutput<R> {
    fn changed(&self, project_id: &str) {
        let change = ProjectChange {
            project_id: project_id.to_owned(),
        };
        if let Err(e) = self.0.emit_to(MAIN_WINDOW, CHANGED_EVENT, change) {
            eprintln!("projects: cannot emit {CHANGED_EVENT}: {e}");
        }
    }

    fn queue(&self, status: &QueueStatus) {
        if let Err(e) = self.0.emit_to(MAIN_WINDOW, QUEUE_EVENT, status) {
            eprintln!("projects: cannot emit {QUEUE_EVENT}: {e}");
        }
    }
}

/// Sizes for the 8 k context of [`crate::llm::SUMMARY_CTX`].
pub fn project_options() -> ProjectOptions {
    ProjectOptions::default()
}

/// Registers the project queue and starts its worker.
pub fn setup<R: Runtime>(app: &AppHandle<R>) {
    let manager = ProjectManager::new(
        Arc::new(AppBackend { app: app.clone() }),
        Arc::new(TauriOutput(app.clone())),
        project_options(),
    );
    manager.spawn_worker();
    app.manage(manager);
}

/// Wakes the project queue (a model was downloaded...).
pub fn wake<R: Runtime>(app: &AppHandle<R>) {
    if let Some(m) = app.try_state::<ProjectManager>() {
        m.wake();
    }
}

// --- Commands ----------------------------------------------------------------

fn store_of(state: &State<'_, ProjectManager>) -> Result<Arc<Store>, String> {
    state.store()
}

#[tauri::command]
pub fn projects_list(state: State<'_, ProjectManager>) -> Result<Vec<ProjectItem>, String> {
    store_of(&state)?.list_projects().map_err(store_error)
}

#[tauri::command]
pub fn project_create(
    state: State<'_, ProjectManager>,
    title: String,
) -> Result<ProjectItem, String> {
    store_of(&state)?
        .create_project(&title)
        .map_err(store_error)
}

#[tauri::command]
pub fn project_rename(
    state: State<'_, ProjectManager>,
    id: String,
    title: String,
) -> Result<ProjectItem, String> {
    let item = store_of(&state)?
        .rename_project(&id, &title)
        .map_err(store_error)?;
    state.changed(&id);
    Ok(item)
}

#[tauri::command]
pub fn project_delete(state: State<'_, ProjectManager>, id: String) -> Result<bool, String> {
    if state.status().project_id.as_deref() == Some(&id) {
        state.cancel();
    }
    let deleted = store_of(&state)?.delete_project(&id).map_err(store_error)?;
    if deleted && let Some(frames) = state.frames_dir(&id) {
        // `projects/<id>/frames`: the whole project folder goes.
        if let Some(dir) = frames.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    Ok(deleted)
}

#[tauri::command]
pub fn project_get(
    state: State<'_, ProjectManager>,
    id: String,
) -> Result<Option<ProjectDetail>, String> {
    store_of(&state)?.project(&id).map_err(store_error)
}

#[tauri::command]
pub fn project_add(
    state: State<'_, ProjectManager>,
    id: String,
    request: AddRequest,
) -> Result<AddOutcome, String> {
    state.add(&id, &request)
}

#[tauri::command]
pub fn project_remove_source(
    state: State<'_, ProjectManager>,
    source_id: String,
) -> Result<bool, String> {
    state.remove(&source_id)
}

#[tauri::command]
pub fn project_retry_source(
    state: State<'_, ProjectManager>,
    source_id: String,
) -> Result<ProjectSource, String> {
    state.retry(&source_id)
}

#[tauri::command]
pub fn project_regenerate(state: State<'_, ProjectManager>, id: String) -> Result<(), String> {
    state.regenerate(&id)
}

#[tauri::command]
pub fn project_queue_status(state: State<'_, ProjectManager>) -> QueueStatus {
    state.status()
}

#[tauri::command]
pub fn project_cancel(state: State<'_, ProjectManager>) -> QueueStatus {
    state.cancel()
}

/// Native « open files » dialog: media and documents, several at once.
#[tauri::command]
pub async fn project_pick_files(app: AppHandle) -> Vec<String> {
    use tauri_plugin_dialog::DialogExt;
    let mut all: Vec<&str> = crate::import::MEDIA_EXTENSIONS.to_vec();
    all.extend_from_slice(ta_docs::DOCUMENT_EXTENSIONS);
    let (tx, rx) = std::sync::mpsc::channel();
    app.dialog()
        .file()
        .set_title("Ajouter des fichiers au projet")
        .add_filter("Audio, vidéo et documents", &all)
        .add_filter("Documents", ta_docs::DOCUMENT_EXTENSIONS)
        .add_filter("Audio et vidéo", crate::import::MEDIA_EXTENSIONS)
        .pick_files(move |paths| {
            let _ = tx.send(paths.unwrap_or_default());
        });
    tauri::async_runtime::spawn_blocking(move || rx.recv().unwrap_or_default())
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.into_path().ok())
        .map(|p| p.display().to_string())
        .collect()
}
