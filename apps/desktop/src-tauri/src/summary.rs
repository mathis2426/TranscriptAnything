//! Local AI summary of a library transcript (lot 2.5): the map-reduce
//! summarizer of `ta-llm` ([`ta_llm::summarize_segments_with`]) on the
//! llama-server runtime the dictation cleaning already uses
//! ([`crate::llm::start_summary`]). One summary at a time.
//!
//! * Model: the `summary` model of the chosen configuration when it is on
//!   disk (placement planned for the post-meeting phase), else its
//!   `cleaning` model, else the default cleaning model (Qwen3.5 2B, fits a
//!   6 GB GPU), else any other installed llama.cpp model of the catalog.
//!   Without the runtime or a model, the job fails with a French message
//!   and [`SummaryStatus::missing`] lists what to download from the
//!   « Modèles » screen.
//! * Sizes ([`summary_options`]): 10-minute blocks of at most 12 000
//!   characters in an 8 k context ([`crate::llm::SUMMARY_CTX`]): a 1-hour
//!   video is 6 block analyses and one merge.
//! * Cancellation: the token is checked between requests and the server is
//!   stopped at once, so a request in flight ends too.
//! * The summary is stored in the library (`ta-store`,
//!   [`crate::library::save_summary`]) before the UI hears it is finished.
//!
//! Commands: `summary_availability`, `library_summarize`, `summary_status`,
//! `summary_cancel`. Event `summary://status` ([`SummaryStatus`]) on every
//! change. Nothing here reaches the network: the server listens on
//! loopback only.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use ta_core::cancel::CancelToken;
use ta_core::lang::LanguageProfile;
use ta_core::llm::LlmClient;
use ta_core::placement::LaunchPlacement;
use ta_core::transcript::{Summary, Transcript};
use ta_llm::{SummaryOptions, SummaryProgress};
use ta_models::{Catalog, ModelEntry, PlanRole, Role, Runtime as ModelRuntime};
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use crate::lab::ChosenConfiguration;
use crate::llm::CleaningLaunch;

pub const STATUS_EVENT: &str = "summary://status";
const MAIN_WINDOW: &str = "main";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryPhase {
    #[default]
    Idle,
    Running,
    Finished,
    Failed,
    Cancelled,
}

/// Step of a running summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryStep {
    /// Starting the local AI engine (reading the model from disk).
    LoadingModel,
    /// Analysing block `done + 1` of `total - 1`.
    Analysing,
    /// Merging the block analyses.
    Merging,
    Saving,
}

/// A file to download from the « Modèles » screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MissingModel {
    /// Catalog id (`llama-server` for the runtime).
    pub id: String,
    pub name: String,
    /// Download size, when the catalog knows it.
    pub size_mb: Option<u64>,
}

/// State of the summary job, sent with every change.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SummaryStatus {
    pub job_id: Option<String>,
    pub transcript_id: Option<String>,
    pub phase: SummaryPhase,
    pub step: Option<SummaryStep>,
    /// Requests done / planned (blocks, plus the merge when there are
    /// several blocks).
    pub done: usize,
    pub total: usize,
    pub fraction: f32,
    /// Name of the model writing the summary.
    pub model: Option<String>,
    /// Where it runs (« carte graphique », « processeur »).
    pub placement: Option<String>,
    /// Started on its own after an import (not by a click).
    pub automatic: bool,
    /// French reason of a failure.
    pub error: Option<String>,
    /// What to download when the failure is a missing model.
    pub missing: Vec<MissingModel>,
    /// The summary, once finished (also saved in the library).
    pub summary: Option<Summary>,
    /// Transcripts waiting for their summary, in order: started one after
    /// the other, or once the missing model is downloaded.
    pub queued: Vec<String>,
}

/// Whether a summary can be written on this computer, without starting it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SummaryAvailability {
    pub ready: bool,
    /// The model that would be used.
    pub model: Option<String>,
    pub placement: Option<String>,
    /// French reason when not ready.
    pub message: Option<String>,
    pub missing: Vec<MissingModel>,
}

/// The model chosen for a summary.
#[derive(Debug, Clone)]
pub struct SummaryModel {
    pub id: String,
    pub name: String,
    /// Placement label for the UI.
    pub placement: String,
    /// Files and placement (`None` for test backends).
    pub launch: Option<CleaningLaunch>,
}

/// Why no summary can be written: French message and what to download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unavailable {
    pub message: String,
    pub missing: Vec<MissingModel>,
}

/// A running local AI engine.
pub trait SummarySession: Send + Sync {
    fn client(&self) -> Arc<dyn LlmClient>;
    /// Stops the engine now (cancellation).
    fn abort(&self);
}

/// What the job needs from the app (the real one reads the library, the
/// models folder and starts llama-server; tests fake it).
pub trait SummaryBackend: Send + Sync {
    fn load(&self, transcript_id: &str) -> Result<Transcript, String>;
    fn plan(&self, profile: &LanguageProfile) -> Result<SummaryModel, Unavailable>;
    /// Plans a given model (a project's choice); the default plans the
    /// usual one.
    fn plan_id(&self, model_id: &str) -> Result<SummaryModel, Unavailable> {
        let _ = model_id;
        self.plan(&LanguageProfile::default())
    }
    fn start(&self, model: &SummaryModel) -> Result<Arc<dyn SummarySession>, String>;
    fn save(&self, transcript_id: &str, summary: &Summary) -> Result<(), String>;
}

/// Where the status goes (`summary://status` in the app).
pub trait SummaryOutput: Send + Sync {
    fn status(&self, status: &SummaryStatus);
}

/// Language of the summary: French by default; the transcript's own
/// language when its profile is English or another language.
pub fn summary_language(profile: &LanguageProfile) -> Option<String> {
    match profile {
        LanguageProfile::English => Some("en".into()),
        LanguageProfile::Other { .. } => None,
        LanguageProfile::French | LanguageProfile::FrEnMixed => Some("fr".into()),
    }
}

/// Map-reduce sizes for the 8 k context of [`crate::llm::SUMMARY_CTX`]:
/// a block of 10 minutes (12 at most) and 12 000 characters (≈ 3 500
/// tokens of French; fast speech gives shorter blocks), a 1 024-token
/// analysis; the merge gets at most 16 000 characters of analyses (compact
/// JSON past that; a deterministic merge for many hours).
pub fn summary_options(transcript: &Transcript) -> SummaryOptions {
    SummaryOptions {
        chunk_target_s: 600.0,
        chunk_max_s: 720.0,
        chunk_max_chars: 12_000,
        reduce_max_chars: 16_000,
        language: summary_language(&transcript.profile),
        map_max_tokens: 1024,
        reduce_max_tokens: 1536,
        retries: 1,
    }
}

/// The summary job state: one job at a time, the others queued.
#[derive(Clone)]
pub struct SummaryManager {
    backend: Arc<dyn SummaryBackend>,
    output: Arc<dyn SummaryOutput>,
    status: Arc<Mutex<SummaryStatus>>,
    running: Arc<Mutex<Option<RunningJob>>>,
    queue: Arc<Mutex<std::collections::VecDeque<String>>>,
}

struct RunningJob {
    cancel: CancelToken,
    session: Option<Arc<dyn SummarySession>>,
}

impl SummaryManager {
    pub fn new(backend: Arc<dyn SummaryBackend>, output: Arc<dyn SummaryOutput>) -> Self {
        Self {
            backend,
            output,
            status: Arc::default(),
            running: Arc::default(),
            queue: Arc::default(),
        }
    }

    /// The engine the summaries use (shared with the project queue).
    pub fn backend(&self) -> Arc<dyn SummaryBackend> {
        Arc::clone(&self.backend)
    }

    pub fn status(&self) -> SummaryStatus {
        let mut status = lock(&self.status).clone();
        status.queued = lock(&self.queue).iter().cloned().collect();
        status
    }

    fn emit_status(&self) {
        self.output.status(&self.status());
    }

    /// A summary the user did not ask for (after an import, for a project):
    /// started now when possible, else queued until the running summary
    /// ends or the missing model is downloaded ([`Self::start_next`]).
    /// Returns `true` when it started now.
    pub fn enqueue(&self, transcript_id: &str) -> bool {
        let current = self.status();
        if current.phase == SummaryPhase::Running
            && current.transcript_id.as_deref() == Some(transcript_id)
        {
            return true;
        }
        {
            let mut queue = lock(&self.queue);
            if !queue.iter().any(|q| q == transcript_id) {
                queue.push_back(transcript_id.to_owned());
            }
        }
        if self.start_next() {
            return self.status().transcript_id.as_deref() == Some(transcript_id)
                && self.status().phase == SummaryPhase::Running;
        }
        self.emit_status();
        false
    }

    /// Starts the first queued summary when none is running and a model is
    /// installed. Returns `true` when one started.
    pub fn start_next(&self) -> bool {
        loop {
            if self.status().phase == SummaryPhase::Running {
                return false;
            }
            if lock(&self.queue).is_empty() || !self.availability().ready {
                return false;
            }
            let Some(next) = lock(&self.queue).pop_front() else {
                return false;
            };
            match self.start(&next, true) {
                Ok(_) => return true,
                Err(e) => eprintln!("summary: queued summary not started: {e}"),
            }
        }
    }

    /// Removes a transcript from the queue (deleted, or summarised by hand).
    pub fn dequeue(&self, transcript_id: &str) {
        lock(&self.queue).retain(|q| q != transcript_id);
    }

    pub fn availability(&self) -> SummaryAvailability {
        let profile = LanguageProfile::default();
        match self.backend.plan(&profile) {
            Ok(model) => SummaryAvailability {
                ready: true,
                model: Some(model.name),
                placement: Some(model.placement),
                message: None,
                missing: Vec::new(),
            },
            Err(u) => SummaryAvailability {
                ready: false,
                model: None,
                placement: None,
                message: Some(u.message),
                missing: u.missing,
            },
        }
    }

    /// Starts a summary of the library transcript `transcript_id` on its
    /// own thread. The same transcript already being summarised: its
    /// status. Another one: refused.
    pub fn start(&self, transcript_id: &str, automatic: bool) -> Result<SummaryStatus, String> {
        let mut running = lock(&self.running);
        let current = self.status();
        if current.phase == SummaryPhase::Running {
            if current.transcript_id.as_deref() == Some(transcript_id) {
                return Ok(current);
            }
            return Err(
                "Un résumé est déjà en cours pour une autre transcription : attendez la fin ou annulez-le."
                    .into(),
            );
        }
        let job_id = new_job_id();
        let cancel = CancelToken::new();
        self.dequeue(transcript_id);
        *running = Some(RunningJob {
            cancel: cancel.clone(),
            session: None,
        });
        let job = Job {
            job_id: job_id.clone(),
            transcript_id: transcript_id.to_owned(),
            backend: Arc::clone(&self.backend),
            output: Arc::clone(&self.output),
            status: Arc::clone(&self.status),
            running: Arc::clone(&self.running),
            cancel,
            manager: self.clone(),
        };
        let first = SummaryStatus {
            job_id: Some(job_id),
            transcript_id: Some(transcript_id.to_owned()),
            phase: SummaryPhase::Running,
            step: Some(SummaryStep::LoadingModel),
            automatic,
            ..SummaryStatus::default()
        };
        *lock(&self.status) = first;
        self.emit_status();
        drop(running);
        std::thread::Builder::new()
            .name("ta-summary".into())
            .spawn(move || job.run())
            .map_err(|e| format!("Impossible de démarrer le résumé : {e}"))?;
        Ok(self.status())
    }

    /// Asks the running summary to stop; the engine is stopped at once.
    pub fn cancel(&self) -> SummaryStatus {
        if let Some(job) = lock(&self.running).as_ref() {
            job.cancel.cancel();
            if let Some(session) = &job.session {
                session.abort();
            }
        }
        self.status()
    }
}

fn new_job_id() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("summary-{ms}")
}

struct Job {
    job_id: String,
    transcript_id: String,
    backend: Arc<dyn SummaryBackend>,
    output: Arc<dyn SummaryOutput>,
    status: Arc<Mutex<SummaryStatus>>,
    running: Arc<Mutex<Option<RunningJob>>>,
    cancel: CancelToken,
    /// To start the next queued summary once this one ends.
    manager: SummaryManager,
}

/// How a job ended before its summary.
enum Stop {
    Cancelled,
    Failed(String, Vec<MissingModel>),
}

impl From<String> for Stop {
    fn from(message: String) -> Self {
        Stop::Failed(message, Vec::new())
    }
}

impl Job {
    fn update(&self, f: impl FnOnce(&mut SummaryStatus)) {
        let status = {
            let mut s = lock(&self.status);
            if s.job_id.is_some() && s.job_id.as_deref() != Some(&self.job_id) {
                return;
            }
            f(&mut s);
            s.fraction = if s.total == 0 {
                0.0
            } else {
                (s.done as f32 / s.total as f32).clamp(0.0, 1.0)
            };
            let mut s = s.clone();
            s.queued = lock(&self.manager.queue).iter().cloned().collect();
            s
        };
        self.output.status(&status);
    }

    fn check(&self) -> Result<(), Stop> {
        if self.cancel.is_cancelled() {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }

    fn run(self) {
        let result = self.summarize();
        // The engine is stopped before the final status.
        if let Some(job) = lock(&self.running).take()
            && let Some(session) = job.session
        {
            session.abort();
        }
        match result {
            Ok(summary) => self.update(|s| {
                s.phase = SummaryPhase::Finished;
                s.step = None;
                s.done = s.total.max(1);
                s.total = s.total.max(1);
                s.summary = Some(summary);
            }),
            Err(Stop::Cancelled) => self.update(|s| {
                s.phase = SummaryPhase::Cancelled;
                s.step = None;
            }),
            Err(Stop::Failed(error, missing)) => self.update(|s| {
                s.phase = SummaryPhase::Failed;
                s.step = None;
                s.error = Some(error);
                s.missing = missing;
            }),
        }
        self.manager.start_next();
    }

    fn summarize(&self) -> Result<Summary, Stop> {
        let transcript = self.backend.load(&self.transcript_id)?;
        if transcript
            .segments
            .iter()
            .all(|s| s.clean().trim().is_empty())
        {
            return Err("Cette transcription est vide : il n'y a rien à résumer."
                .to_owned()
                .into());
        }
        let model = self
            .backend
            .plan(&transcript.profile)
            .map_err(|u| Stop::Failed(u.message, u.missing))?;
        eprintln!("summary: model {} on {}", model.id, model.placement);
        self.update(|s| {
            s.model = Some(model.name.clone());
            s.placement = Some(model.placement.clone());
        });
        self.check()?;
        let session = self.backend.start(&model)?;
        {
            let mut running = lock(&self.running);
            match running.as_mut() {
                Some(job) => job.session = Some(Arc::clone(&session)),
                None => session.abort(),
            }
        }
        // Cancelled while the model was loading.
        if self.cancel.is_cancelled() {
            session.abort();
            return Err(Stop::Cancelled);
        }
        let llm = session.client();
        let opts = summary_options(&transcript);
        let mut on_progress = |p: SummaryProgress| match p {
            SummaryProgress::Chunk { index, count } => self.update(|s| {
                s.step = Some(SummaryStep::Analysing);
                s.done = index;
                s.total = if count > 1 { count + 1 } else { 1 };
            }),
            SummaryProgress::Reduce { count } => self.update(|s| {
                s.step = Some(SummaryStep::Merging);
                s.done = count;
                s.total = count + 1;
            }),
        };
        let outcome = ta_llm::summarize_segments_with(
            llm.as_ref(),
            &transcript.segments,
            &transcript.speakers,
            &opts,
            &mut on_progress,
            &self.cancel,
        );
        session.abort();
        self.check()?;
        let outcome = outcome.map_err(|e| match e {
            ta_core::Error::Cancelled => Stop::Cancelled,
            e => {
                eprintln!("summary: failed: {e}");
                Stop::from(format!(
                    "Le modèle « {} » n'a pas pu écrire le résumé ({e}).",
                    model.name
                ))
            }
        })?;
        if !outcome.failed_chunks.is_empty() {
            eprintln!(
                "summary: {} block(s) of {} could not be analysed",
                outcome.failed_chunks.len(),
                outcome.chunks.len()
            );
        }
        self.update(|s| s.step = Some(SummaryStep::Saving));
        self.backend
            .save(&self.transcript_id, &outcome.summary)
            .map_err(|e| format!("Le résumé n'a pas pu être enregistré : {e}"))?;
        Ok(outcome.summary)
    }
}

// --- Model choice --------------------------------------------------------

fn runtime_missing(runtime: &ModelEntry) -> MissingModel {
    MissingModel {
        id: crate::llm::RUNTIME_ID.into(),
        name: crate::llm::RUNTIME_NAME.into(),
        size_mb: runtime.size_mb(),
    }
}

fn missing_of(entry: &ModelEntry) -> MissingModel {
    MissingModel {
        id: entry.id.clone(),
        name: entry.name.clone(),
        size_mb: entry.size_mb(),
    }
}

/// A candidate model and the placement to try it with.
struct Candidate<'a> {
    entry: &'a ModelEntry,
    placement: Result<LaunchPlacement, String>,
}

/// The models to try, best first (see the module doc), without duplicates.
fn candidates<'a>(
    catalog: &'a Catalog,
    chosen: Option<&ChosenConfiguration>,
    profile: &LanguageProfile,
) -> Vec<Candidate<'a>> {
    let llama = |e: &&ModelEntry| e.runtime == Some(ModelRuntime::LlamaCpp);
    let mut entries: Vec<&ModelEntry> = Vec::new();
    for role in ["summary", "cleaning"] {
        if let Some(e) = chosen
            .and_then(|c| c.models.iter().find(|m| m.role == role))
            .and_then(|m| catalog.get(&m.model_id))
            .filter(llama)
        {
            entries.push(e);
        }
    }
    entries.extend(crate::llm::default_cleaning_model(catalog, profile));
    for role in [Role::Summary, Role::Cleaning] {
        let mut others: Vec<&ModelEntry> = catalog
            .for_profile(profile, role)
            .into_iter()
            .filter(llama)
            .collect();
        others.sort_by_key(|m| m.size_mb().unwrap_or(u64::MAX));
        entries.extend(others);
    }
    let mut seen = std::collections::HashSet::new();
    entries.retain(|e| seen.insert(e.id.clone()));
    entries
        .into_iter()
        .map(|entry| Candidate {
            entry,
            placement: placement_for(chosen, &entry.id),
        })
        .collect()
}

/// Placement of a model for a summary: the calibration's post-meeting plan,
/// else its live plan (the speech models are not loaded during a summary,
/// so what fit next to them fits alone), else the processor.
fn placement_for(
    chosen: Option<&ChosenConfiguration>,
    model_id: &str,
) -> Result<LaunchPlacement, String> {
    let Some(config) = chosen.map(|c| &c.configuration) else {
        return Ok(LaunchPlacement::default());
    };
    if let Some(p) = crate::llm::planned_placement_for(config, model_id, PlanRole::Summary)? {
        return Ok(p);
    }
    Ok(
        crate::llm::planned_placement_for(config, model_id, PlanRole::Cleaning)
            .ok()
            .flatten()
            .unwrap_or_default(),
    )
}

/// Chooses the summary model among the installed ones (pure but for file
/// checks under `root`).
pub fn plan_model(
    root: Option<&Path>,
    catalog: &Catalog,
    runtime: Option<&ModelEntry>,
    chosen: Option<&ChosenConfiguration>,
    profile: &LanguageProfile,
) -> Result<SummaryModel, Unavailable> {
    let Some(runtime) = runtime else {
        return Err(Unavailable {
            message: "Le résumé par IA locale n'est pas disponible sur ce système (aucun moteur llama.cpp n'y est publié).".into(),
            missing: Vec::new(),
        });
    };
    let Some(root) = root else {
        return Err(Unavailable {
            message:
                "Dossier des modèles introuvable : le résumé par IA locale ne peut pas démarrer."
                    .into(),
            missing: Vec::new(),
        });
    };
    let server = crate::llm::locate_runtime(root, runtime);
    let candidates = candidates(catalog, chosen, profile);
    let mut refused = None;
    let installed = candidates.iter().find_map(|c| {
        let model = crate::llm::locate_gguf(root, c.entry).ok()?;
        match &c.placement {
            Ok(placement) => Some((c.entry, model, *placement)),
            Err(reason) => {
                refused.get_or_insert_with(|| reason.clone());
                None
            }
        }
    });
    match (server, installed) {
        (Ok(server), Some((entry, model, placement))) => {
            let variant = crate::llm::runtime_variant();
            Ok(SummaryModel {
                id: entry.id.clone(),
                name: entry.name.clone(),
                placement: crate::llm::placement_label(&placement, variant),
                launch: Some(CleaningLaunch {
                    server,
                    model,
                    model_name: entry.name.clone(),
                    placement,
                    variant,
                }),
            })
        }
        (server, installed) => {
            let mut missing = Vec::new();
            if server.is_err() {
                missing.push(runtime_missing(runtime));
            }
            if installed.is_none() {
                // The first candidate: the chosen model, else Qwen3.5 2B.
                missing.extend(candidates.first().map(|c| missing_of(c.entry)));
            }
            let names: Vec<String> = missing.iter().map(|m| format!("« {} »", m.name)).collect();
            let mut message = format!(
                "Pour écrire le résumé sur cet ordinateur, téléchargez {} depuis l'écran « Modèles ».",
                names.join(" et ")
            );
            if let Some(reason) = refused.filter(|_| installed.is_none()) {
                message.push_str(&format!(
                    " (Le modèle installé ne convient pas : {reason}.)"
                ));
            }
            Err(Unavailable { message, missing })
        }
    }
}

/// Plans one given model (the model chosen for a project). Its placement
/// is the calibration's when it planned this model (post-meeting plan,
/// else live plan), else `machine` (the memory planner on this computer:
/// a 9B on a 6 GB card is split between the card and the RAM), else the
/// processor.
pub fn plan_model_id(
    root: Option<&Path>,
    catalog: &Catalog,
    runtime: Option<&ModelEntry>,
    chosen: Option<&ChosenConfiguration>,
    model_id: &str,
    machine: &dyn Fn(&ModelEntry) -> Option<LaunchPlacement>,
) -> Result<SummaryModel, Unavailable> {
    let entry = catalog
        .get(model_id)
        .filter(|e| e.runtime == Some(ModelRuntime::LlamaCpp))
        .ok_or_else(|| Unavailable {
            message: format!("Modèle inconnu : {model_id}."),
            missing: Vec::new(),
        })?;
    let (Some(runtime), Some(root)) = (runtime, root) else {
        return Err(Unavailable {
            message: "Le moteur d'IA locale n'est pas disponible sur ce système.".into(),
            missing: Vec::new(),
        });
    };
    let server = crate::llm::locate_runtime(root, runtime);
    let model = crate::llm::locate_gguf(root, entry);
    let (Ok(server), Ok(model)) = (server.as_ref(), model) else {
        let mut missing = Vec::new();
        if server.is_err() {
            missing.push(runtime_missing(runtime));
        }
        missing.push(missing_of(entry));
        return Err(Unavailable {
            message: format!(
                "« {} » n'est pas installé : téléchargez-le depuis l'écran « Modèles ».",
                entry.name
            ),
            missing,
        });
    };
    let planned = chosen.map(|c| &c.configuration).and_then(|config| {
        [PlanRole::Summary, PlanRole::Cleaning]
            .into_iter()
            .find_map(|role| crate::llm::planned_placement_for(config, model_id, role).ok()?)
    });
    let placement = planned.or_else(|| machine(entry)).unwrap_or_default();
    let variant = crate::llm::runtime_variant();
    Ok(SummaryModel {
        id: entry.id.clone(),
        name: entry.name.clone(),
        placement: crate::llm::placement_label(&placement, variant),
        launch: Some(CleaningLaunch {
            server: server.clone(),
            model,
            model_name: entry.name.clone(),
            placement,
            variant,
        }),
    })
}

/// Placement of `entry` alone after a meeting on this computer (memory
/// planner, hardware probed once).
pub fn machine_placement(
    entry: &ModelEntry,
    models_root: Option<&Path>,
) -> Option<LaunchPlacement> {
    static BUDGET: std::sync::OnceLock<ta_models::MemoryBudget> = std::sync::OnceLock::new();
    let budget = BUDGET.get_or_init(|| {
        ta_models::MemoryBudget::from_hardware(&ta_models::hardware::HardwareInfo::detect(
            models_root,
        ))
    });
    let request = ta_models::calibration::request_for(entry, PlanRole::Summary)?;
    let plan = ta_models::memory::plan_phase(budget, &[request], ta_models::Phase::PostMeeting);
    plan.get(PlanRole::Summary)?.placement.to_launch()
}

// --- The app backend -----------------------------------------------------

/// Real backend: the library, the models folder, llama-server.
#[derive(Clone)]
pub struct DiskBackend<R: Runtime> {
    app: AppHandle<R>,
    models_root: Option<PathBuf>,
    config_dir: Option<PathBuf>,
}

/// One local AI engine at a time (a 6 GB card holds one model): the
/// summaries and the project queue take turns.
pub mod gate {
    use std::sync::{Condvar, Mutex};

    static BUSY: Mutex<bool> = Mutex::new(false);
    static FREED: Condvar = Condvar::new();

    /// Held while an engine runs; released on drop.
    pub struct Pass(());

    /// Waits until no other engine runs.
    pub fn acquire() -> Pass {
        let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        while *busy {
            busy = FREED.wait(busy).unwrap_or_else(|e| e.into_inner());
        }
        *busy = true;
        Pass(())
    }

    impl Drop for Pass {
        fn drop(&mut self) {
            *BUSY.lock().unwrap_or_else(|e| e.into_inner()) = false;
            FREED.notify_one();
        }
    }
}

struct EngineSession(crate::llm::SummaryEngine, #[allow(dead_code)] gate::Pass);

impl SummarySession for EngineSession {
    fn client(&self) -> Arc<dyn LlmClient> {
        self.0.client()
    }
    fn abort(&self) {
        self.0.stop();
    }
}

impl<R: Runtime> SummaryBackend for DiskBackend<R> {
    fn load(&self, transcript_id: &str) -> Result<Transcript, String> {
        crate::library::load_transcript(&self.app, transcript_id)
    }

    fn plan(&self, profile: &LanguageProfile) -> Result<SummaryModel, Unavailable> {
        let catalog = crate::models::catalog().map_err(|e| Unavailable {
            message: format!("Catalogue des modèles illisible : {}", e.message),
            missing: Vec::new(),
        })?;
        let chosen = crate::engines::read_chosen(self.config_dir.as_deref());
        plan_model(
            self.models_root.as_deref(),
            catalog,
            crate::llm::runtime_entry(),
            chosen.as_ref(),
            profile,
        )
    }

    fn plan_id(&self, model_id: &str) -> Result<SummaryModel, Unavailable> {
        let catalog = crate::models::catalog().map_err(|e| Unavailable {
            message: format!("Catalogue des modèles illisible : {}", e.message),
            missing: Vec::new(),
        })?;
        let chosen = crate::engines::read_chosen(self.config_dir.as_deref());
        let root = self.models_root.as_deref();
        plan_model_id(
            root,
            catalog,
            crate::llm::runtime_entry(),
            chosen.as_ref(),
            model_id,
            &|entry| machine_placement(entry, root),
        )
    }

    fn start(&self, model: &SummaryModel) -> Result<Arc<dyn SummarySession>, String> {
        let launch = model
            .launch
            .as_ref()
            .ok_or("Modèle de résumé introuvable.")?;
        let pass = gate::acquire();
        crate::llm::start_summary(launch)
            .map(|engine| Arc::new(EngineSession(engine, pass)) as Arc<dyn SummarySession>)
            .map_err(|e| format!("Le résumé n'a pas pu démarrer : {e}."))
    }

    fn save(&self, transcript_id: &str, summary: &Summary) -> Result<(), String> {
        crate::library::save_summary(&self.app, transcript_id, summary).map(|_| ())
    }
}

struct TauriOutput<R: Runtime>(AppHandle<R>);

impl<R: Runtime> SummaryOutput for TauriOutput<R> {
    fn status(&self, status: &SummaryStatus) {
        if let Err(e) = self.0.emit_to(MAIN_WINDOW, STATUS_EVENT, status) {
            eprintln!("summary: cannot emit {STATUS_EVENT}: {e}");
        }
    }
}

/// Registers the summary state.
pub fn setup<R: Runtime>(app: &AppHandle<R>) {
    let data_dir = app.path().app_data_dir().ok();
    let models_root = crate::models::resolve_models_dir(
        std::env::var_os(crate::models::MODELS_DIR_ENV),
        data_dir,
    )
    .ok()
    .map(|d| d.path);
    let backend = DiskBackend {
        app: app.clone(),
        models_root,
        config_dir: app.path().app_config_dir().ok(),
    };
    app.manage(SummaryManager::new(
        Arc::new(backend),
        Arc::new(TauriOutput(app.clone())),
    ));
}

/// Summarises a transcript that was just imported (every import: the user
/// imports a video to get its summary): started now, or queued until the
/// running summary ends or the missing model is downloaded.
pub fn auto_start<R: Runtime>(app: &AppHandle<R>, transcript_id: &str) {
    if let Some(manager) = app.try_state::<SummaryManager>() {
        manager.enqueue(transcript_id);
    }
}

/// A model finished downloading: start the queued summaries, and wake the
/// project queue.
pub fn on_model_downloaded<R: Runtime>(app: &AppHandle<R>) {
    if let Some(manager) = app.try_state::<SummaryManager>() {
        manager.start_next();
    }
    crate::project::wake(app);
}

#[tauri::command]
pub async fn summary_availability(app: AppHandle) -> Result<SummaryAvailability, String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<SummaryManager>().availability())
        .await
        .map_err(|e| e.to_string())
}

/// Starts (or joins) the summary of a library transcript (user click). The
/// final status carries the summary, which is saved in the library.
#[tauri::command]
pub fn library_summarize(
    state: State<'_, SummaryManager>,
    id: String,
) -> Result<SummaryStatus, String> {
    state.start(&id, false)
}

#[tauri::command]
pub fn summary_status(state: State<'_, SummaryManager>) -> SummaryStatus {
    state.status()
}

#[tauri::command]
pub fn summary_cancel(state: State<'_, SummaryManager>) -> SummaryStatus {
    state.cancel()
}

#[cfg(test)]
mod tests;
