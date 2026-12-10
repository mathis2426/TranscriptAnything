//! « Modèles » screen, model side: catalog, local state, downloads.
//!
//! Network rule (CLAUDE.md): a download only starts from `models_download`,
//! i.e. after the user clicked « Télécharger ». Everything else here is local
//! (catalog embedded in the binary, files on disk).
//!
//! Models live in `<app_data_dir>/models/<model_id>/`, or in `$TA_MODELS_DIR`
//! when that variable is set (development). The engines load them from the
//! same place ([`models_dir`]).
//!
//! Events emitted to the front end:
//! * `models://progress`: download progress, at most every 250 ms per model
//!   and once at the end. Payload: [`ProgressPayload`].
//! * `models://finished`: end of a download (done, cancelled or failed).
//!   Payload: [`FinishedPayload`]. The `models_download` command also returns
//!   the outcome; the event lets a reloaded page catch up.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use ta_core::cancel::CancelToken;
use ta_models::download::available_space;
use ta_models::{
    Catalog, DownloadError, Downloader, DownloaderConfig, ModelEntry, ModelKind, ModelLocalStatus,
    ModelState, ModelStatus, ModelStore, Progress, Role,
};
use tauri::{AppHandle, Emitter, Manager, State};

pub const PROGRESS_EVENT: &str = "models://progress";
pub const FINISHED_EVENT: &str = "models://finished";
/// Overrides the models directory (development, tests on another disk).
pub const MODELS_DIR_ENV: &str = "TA_MODELS_DIR";

/// Minimum delay between two progress events of one download.
const PROGRESS_THROTTLE: Duration = Duration::from_millis(250);
const MIB: u64 = 1024 * 1024;

/// The catalog is embedded so that the installed app needs no extra file.
const EMBEDDED_CATALOG: &str = include_str!("../../../../models/catalog.json");

/// The embedded catalog, parsed once.
pub fn catalog() -> Result<&'static Catalog, ModelError> {
    static CATALOG: OnceLock<Result<Catalog, String>> = OnceLock::new();
    CATALOG
        .get_or_init(|| Catalog::from_json(EMBEDDED_CATALOG).map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| ModelError::new(ModelErrorKind::Other, format!("invalid catalog: {e}")))
}

// ---------------------------------------------------------------------------
// Models directory
// ---------------------------------------------------------------------------

/// Where the models are stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelsDir {
    pub path: PathBuf,
    /// The path comes from `$TA_MODELS_DIR`.
    pub from_env: bool,
}

/// `$TA_MODELS_DIR` when set and non-empty, else `<app_data_dir>/models`.
pub fn resolve_models_dir(
    env: Option<OsString>,
    app_data_dir: Option<PathBuf>,
) -> Result<ModelsDir, ModelError> {
    if let Some(dir) = env.filter(|v| !v.is_empty()) {
        return Ok(ModelsDir {
            path: PathBuf::from(dir),
            from_env: true,
        });
    }
    app_data_dir
        .map(|dir| ModelsDir {
            path: dir.join("models"),
            from_env: false,
        })
        .ok_or_else(|| {
            ModelError::new(
                ModelErrorKind::Disk,
                "cannot find the application data directory".to_owned(),
            )
        })
}

/// Models directory of the running application.
pub fn models_dir(app: &AppHandle) -> Result<ModelsDir, ModelError> {
    resolve_models_dir(
        std::env::var_os(MODELS_DIR_ENV),
        app.path().app_data_dir().ok(),
    )
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Error category, translated into French by the front end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelErrorKind {
    /// Not enough free disk space (`needed_bytes`, `available_bytes`).
    InsufficientSpace,
    /// Connection failed, timed out or was cut.
    Network,
    /// The server answered an HTTP error (`http_status`).
    Http,
    /// Downloaded file has the wrong size or checksum.
    Checksum,
    /// URL outside the allowed download hosts.
    HostNotAllowed,
    /// The catalog has no file to download for this model.
    NoSource,
    /// Reading or writing the disk failed.
    Disk,
    /// Another operation (download, check, deletion) runs on this model.
    Busy,
    /// Not a catalog model.
    UnknownModel,
    Cancelled,
    Other,
}

/// Error returned by the model commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelError {
    pub kind: ModelErrorKind,
    /// Technical detail (English), shown under the French explanation.
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needed_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
}

impl ModelError {
    pub fn new(kind: ModelErrorKind, message: String) -> Self {
        Self {
            kind,
            message,
            needed_bytes: None,
            available_bytes: None,
            http_status: None,
        }
    }
}

impl From<DownloadError> for ModelError {
    fn from(e: DownloadError) -> Self {
        let message = e.to_string();
        let kind = match &e {
            DownloadError::InsufficientSpace {
                needed_mb,
                available_mb,
            } => {
                return Self {
                    needed_bytes: Some(needed_mb * MIB),
                    available_bytes: Some(available_mb * MIB),
                    ..Self::new(ModelErrorKind::InsufficientSpace, message)
                };
            }
            DownloadError::Http { status, .. } => {
                return Self {
                    http_status: Some(*status),
                    ..Self::new(ModelErrorKind::Http, message)
                };
            }
            DownloadError::Transport { .. } | DownloadError::TooManyRedirects { .. } => {
                ModelErrorKind::Network
            }
            DownloadError::ChecksumMismatch { .. } | DownloadError::SizeMismatch { .. } => {
                ModelErrorKind::Checksum
            }
            DownloadError::HostNotAllowed { .. } | DownloadError::InvalidUrl(_) => {
                ModelErrorKind::HostNotAllowed
            }
            DownloadError::NoSource(_) | DownloadError::InvalidPath(_) => ModelErrorKind::NoSource,
            DownloadError::Io { .. } => ModelErrorKind::Disk,
            DownloadError::Cancelled => ModelErrorKind::Cancelled,
            DownloadError::TooLarge { .. } => ModelErrorKind::Other,
        };
        Self::new(kind, message)
    }
}

fn join_error(e: impl std::fmt::Display) -> ModelError {
    ModelError::new(
        ModelErrorKind::Other,
        format!("background task failed: {e}"),
    )
}

fn entry(id: &str) -> Result<&'static ModelEntry, ModelError> {
    // The local AI engine (llama.cpp) is downloaded like a model.
    if id == crate::llm::RUNTIME_ID
        && let Some(runtime) = crate::llm::runtime_entry()
    {
        return Ok(runtime);
    }
    catalog()?
        .get(id)
        .filter(|m| m.status != ModelStatus::Rejected)
        .ok_or_else(|| {
            ModelError::new(
                ModelErrorKind::UnknownModel,
                format!("unknown model `{id}`"),
            )
        })
}

// ---------------------------------------------------------------------------
// Running operations
// ---------------------------------------------------------------------------

/// Long operation running on a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Download,
    Verify,
    Delete,
}

type JobMap = HashMap<String, (JobKind, CancelToken)>;

/// Managed state: one operation at most per model, each with its
/// [`CancelToken`].
#[derive(Debug, Default, Clone)]
pub struct ModelJobs {
    jobs: Arc<Mutex<JobMap>>,
}

fn lock(m: &Mutex<JobMap>) -> MutexGuard<'_, JobMap> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Removes the job from [`ModelJobs`] when dropped.
#[derive(Debug)]
pub struct JobGuard {
    jobs: Arc<Mutex<JobMap>>,
    id: String,
    pub cancel: CancelToken,
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        lock(&self.jobs).remove(&self.id);
    }
}

impl ModelJobs {
    /// Registers an operation, or fails with [`ModelErrorKind::Busy`].
    pub fn start(&self, id: &str, kind: JobKind) -> Result<JobGuard, ModelError> {
        let mut jobs = lock(&self.jobs);
        if let Some((running, _)) = jobs.get(id) {
            return Err(ModelError::new(
                ModelErrorKind::Busy,
                format!("`{id}`: {running:?} already running"),
            ));
        }
        let cancel = CancelToken::new();
        jobs.insert(id.to_owned(), (kind, cancel.clone()));
        Ok(JobGuard {
            jobs: Arc::clone(&self.jobs),
            id: id.to_owned(),
            cancel,
        })
    }

    /// Requests cancellation; `false` when nothing runs on that model.
    pub fn cancel(&self, id: &str) -> bool {
        match lock(&self.jobs).get(id) {
            Some((_, token)) => {
                token.cancel();
                true
            }
            None => false,
        }
    }

    pub fn running(&self, id: &str) -> Option<JobKind> {
        lock(&self.jobs).get(id).map(|(kind, _)| *kind)
    }
}

// ---------------------------------------------------------------------------
// Overview
// ---------------------------------------------------------------------------

/// One catalog model as shown in the list.
#[derive(Debug, Clone, Serialize)]
pub struct ModelRow {
    pub id: String,
    pub name: String,
    pub kind: ModelKind,
    pub roles: Vec<Role>,
    pub catalog_status: ModelStatus,
    /// SPDX identifier (or licence name).
    pub license: String,
    /// Page with the licence text.
    pub license_url: Option<String>,
    pub license_verified: bool,
    pub commercial_use: bool,
    pub attribution: Option<String>,
    pub gated: bool,
    /// Model page (Hugging Face, GitHub release).
    pub page_url: Option<String>,
    /// Download size: exact when the catalog pins every file, else estimated.
    pub size_bytes: Option<u64>,
    pub size_is_estimate: bool,
    /// The catalog lists files to download.
    pub downloadable: bool,
    /// Revision and checksums are frozen in the catalog.
    pub pinned: bool,
    pub local: ModelLocalStatus,
    /// Operation running now, if any.
    pub job: Option<JobKind>,
}

/// Content of the « Modèles » list.
#[derive(Debug, Clone, Serialize)]
pub struct ModelsOverview {
    pub models_dir: ModelsDir,
    /// Free space of the disk holding the models directory.
    pub disk_free_bytes: Option<u64>,
    pub models: Vec<ModelRow>,
}

/// Licence page for well-known SPDX identifiers.
pub fn license_url(license: &str) -> Option<String> {
    const SPDX: [&str; 6] = [
        "Apache-2.0",
        "MIT",
        "CC-BY-4.0",
        "CC-BY-NC-4.0",
        "BSD-3-Clause",
        "BSD-2-Clause",
    ];
    SPDX.contains(&license)
        .then(|| format!("https://spdx.org/licenses/{license}.html"))
}

/// Human page of the model: Hugging Face repository, or the GitHub release
/// page for a release download URL.
pub fn page_url(entry: &ModelEntry) -> Option<String> {
    if let Some(repo) = &entry.source.hf_repo {
        return Some(format!("https://huggingface.co/{repo}"));
    }
    let url = entry.source.url.as_deref()?;
    Some(match url.split_once("/releases/download/") {
        Some((repo, tag)) => format!("{repo}/releases/tag/{tag}"),
        None => url.to_owned(),
    })
}

fn row(entry: &ModelEntry, store: &ModelStore, jobs: &ModelJobs) -> ModelRow {
    let files = &entry.source.files;
    let exact: Option<u64> = if files.is_empty() {
        None
    } else {
        files.iter().map(|f| f.size_bytes).sum()
    };
    let estimate = entry.requirements.est_size_mb.map(|mb| mb * MIB);
    let state = store.state(entry).unwrap_or_else(|e| ModelState::Corrupt {
        reason: e.to_string(),
    });
    ModelRow {
        id: entry.id.clone(),
        name: entry.name.clone(),
        kind: entry.kind,
        roles: entry.roles.clone(),
        catalog_status: entry.status,
        license: entry.license.clone(),
        license_url: license_url(&entry.license).or_else(|| page_url(entry)),
        license_verified: entry.license_verified,
        commercial_use: entry.commercial_use,
        attribution: entry.attribution.clone(),
        gated: entry.gated,
        page_url: page_url(entry),
        size_bytes: exact.or(estimate),
        size_is_estimate: exact.is_none(),
        downloadable: !files.is_empty(),
        pinned: entry.pinned,
        local: ModelLocalStatus {
            model_id: entry.id.clone(),
            state,
            size_on_disk: store.size_on_disk(&entry.id).unwrap_or(0),
        },
        job: jobs.running(&entry.id),
    }
}

/// Every non-rejected catalog model with its local state, then the local AI
/// engine (llama.cpp, id [`crate::llm::RUNTIME_ID`]) of this platform.
pub fn overview(catalog: &Catalog, dir: &ModelsDir, jobs: &ModelJobs) -> ModelsOverview {
    let store = ModelStore::new(&dir.path);
    ModelsOverview {
        models_dir: dir.clone(),
        disk_free_bytes: available_space(&dir.path),
        models: catalog
            .models
            .iter()
            .filter(|m| m.status != ModelStatus::Rejected)
            .chain(crate::llm::runtime_entry())
            .map(|m| row(m, &store, jobs))
            .collect(),
    }
}

// ---------------------------------------------------------------------------
// Downloads
// ---------------------------------------------------------------------------

/// Payload of `models://progress`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProgressPayload {
    pub model_id: String,
    pub file: String,
    pub file_index: usize,
    pub file_count: usize,
    /// Bytes on disk for the whole model (resumed bytes included).
    pub downloaded: u64,
    pub total: Option<u64>,
    pub bytes_per_sec: f64,
    /// `downloaded / total` in `[0, 1]`, when the total is known.
    pub fraction: Option<f64>,
}

impl ProgressPayload {
    fn new(model_id: &str, p: &Progress) -> Self {
        Self {
            model_id: model_id.to_owned(),
            file: p.file.clone(),
            file_index: p.file_index,
            file_count: p.file_count,
            downloaded: p.downloaded,
            total: p.total,
            bytes_per_sec: p.bytes_per_sec,
            fraction: p.fraction(),
        }
    }
}

/// Limits the event rate: at most one event per `interval`, plus forced ones.
#[derive(Debug, Clone)]
pub struct Throttle {
    interval: Duration,
    last: Option<Instant>,
}

impl Throttle {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            last: None,
        }
    }

    /// Whether an event may be sent at `now`; `force` always passes.
    pub fn ready(&mut self, now: Instant, force: bool) -> bool {
        let due = self
            .last
            .is_none_or(|t| now.saturating_duration_since(t) >= self.interval);
        if force || due {
            self.last = Some(now);
            true
        } else {
            false
        }
    }
}

/// How a download ended.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum DownloadOutcome {
    Done {
        /// Some bytes came from an earlier, interrupted download.
        resumed: bool,
        /// The catalog entry has no checksums yet (files not verifiable).
        unpinned: bool,
    },
    /// Stopped by the user; the partial files are kept for a resume.
    Cancelled,
    Error {
        error: ModelError,
    },
}

/// Payload of `models://finished`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FinishedPayload {
    pub model_id: String,
    #[serde(flatten)]
    pub outcome: DownloadOutcome,
}

/// Downloads `entry` into `<models_dir>/<id>/`, reporting throttled progress
/// to `emit`. Blocking: run it on a worker thread.
pub fn run_download(
    downloader: &Downloader,
    entry: &ModelEntry,
    models_dir: &Path,
    cancel: &CancelToken,
    emit: &mut dyn FnMut(ProgressPayload),
) -> DownloadOutcome {
    let mut throttle = Throttle::new(PROGRESS_THROTTLE);
    let mut on_progress = |p: &Progress| {
        let last_file = p.file_index + 1 >= p.file_count;
        let file_done = p.file_total.is_some_and(|t| p.file_downloaded >= t);
        if throttle.ready(Instant::now(), last_file && file_done) {
            emit(ProgressPayload::new(&entry.id, p));
        }
    };
    match downloader.download_model(entry, models_dir, &mut on_progress, cancel) {
        Ok(report) => DownloadOutcome::Done {
            resumed: report.files.iter().any(|f| f.resumed_from > 0),
            unpinned: report.unpinned,
        },
        Err(DownloadError::Cancelled) => DownloadOutcome::Cancelled,
        Err(e) => DownloadOutcome::Error { error: e.into() },
    }
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// Catalog models with their local state (reads the disk: worker thread).
#[tauri::command]
pub async fn models_overview(
    app: AppHandle,
    jobs: State<'_, ModelJobs>,
) -> Result<ModelsOverview, ModelError> {
    let dir = models_dir(&app)?;
    let catalog = catalog()?;
    let jobs = jobs.inner().clone();
    tauri::async_runtime::spawn_blocking(move || overview(catalog, &dir, &jobs))
        .await
        .map_err(join_error)
}

/// Downloads a catalog model (user click only). Resolves when the download
/// ends; progress goes through `models://progress`.
#[tauri::command]
pub async fn models_download(
    app: AppHandle,
    jobs: State<'_, ModelJobs>,
    model_id: String,
) -> Result<DownloadOutcome, ModelError> {
    let entry = entry(&model_id)?;
    let dir = models_dir(&app)?;
    let guard = jobs.start(&model_id, JobKind::Download)?;
    let emitter = app.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let downloader = Downloader::new(DownloaderConfig::default());
        let mut emit = |payload: ProgressPayload| {
            if let Err(e) = emitter.emit(PROGRESS_EVENT, payload) {
                eprintln!("models: cannot emit {PROGRESS_EVENT}: {e}");
            }
        };
        let outcome = run_download(&downloader, entry, &dir.path, &guard.cancel, &mut emit);
        drop(guard);
        outcome
    })
    .await
    .map_err(join_error)?;
    let payload = FinishedPayload {
        model_id,
        outcome: outcome.clone(),
    };
    if let Err(e) = app.emit(FINISHED_EVENT, payload) {
        eprintln!("models: cannot emit {FINISHED_EVENT}: {e}");
    }
    // Summaries waiting for the local AI model can start now.
    crate::summary::on_model_downloaded(&app);
    Ok(outcome)
}

/// Stops the download or check running on a model (partial files are kept).
#[tauri::command]
pub fn models_cancel(jobs: State<'_, ModelJobs>, model_id: String) -> bool {
    jobs.cancel(&model_id)
}

/// Re-reads every file of a model and compares its checksum (slow,
/// cancellable with `models_cancel`).
#[tauri::command]
pub async fn models_verify(
    app: AppHandle,
    jobs: State<'_, ModelJobs>,
    model_id: String,
) -> Result<ModelLocalStatus, ModelError> {
    let entry = entry(&model_id)?;
    let dir = models_dir(&app)?;
    let guard = jobs.start(&model_id, JobKind::Verify)?;
    tauri::async_runtime::spawn_blocking(move || {
        let store = ModelStore::new(&dir.path);
        let state = store.verify(entry, &guard.cancel)?;
        Ok(ModelLocalStatus {
            model_id: entry.id.clone(),
            state,
            size_on_disk: store.size_on_disk(&entry.id).unwrap_or(0),
        })
    })
    .await
    .map_err(join_error)?
}

/// Deletes a model directory (files, partial files, manifest).
#[tauri::command]
pub async fn models_delete(
    app: AppHandle,
    jobs: State<'_, ModelJobs>,
    model_id: String,
) -> Result<ModelLocalStatus, ModelError> {
    let entry = entry(&model_id)?;
    let dir = models_dir(&app)?;
    let guard = jobs.start(&model_id, JobKind::Delete)?;
    tauri::async_runtime::spawn_blocking(move || {
        let store = ModelStore::new(&dir.path);
        store.delete(&entry.id)?;
        drop(guard);
        Ok(ModelLocalStatus {
            model_id: entry.id.clone(),
            state: store.state(entry)?,
            size_on_disk: 0,
        })
    })
    .await
    .map_err(join_error)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use ta_models::download::sha256_bytes;
    use ta_models::download::testing::{FileServer, Route};

    /// Fresh, empty directory under the system temp dir.
    fn temp_dir(name: &str) -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "ta-desktop-models-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A catalog entry served by the local test server.
    fn local_entry(server: &FileServer, body: &[u8]) -> ModelEntry {
        let json = serde_json::json!({
            "id": "test-model",
            "name": "Test model",
            "kind": "llm",
            "runtime": "llama_cpp",
            "languages": ["fr"],
            "code_switching": null,
            "license": "Apache-2.0",
            "commercial_use": true,
            "attribution": null,
            "gated": false,
            "redistributable": true,
            "license_verified": true,
            "source": {
                "hf_repo": null,
                "url": server.url("/m"),
                "revision": "v1",
                "files": [{
                    "path": "weights.bin",
                    "sha256": sha256_bytes(body),
                    "size_bytes": body.len(),
                }],
            },
            "pinned": true,
            "requirements": { "min_ram_gb": 1, "recommended_accel": ["cpu"] },
            "profiles": ["french"],
            "roles": ["summary"],
            "status": "candidate",
            "notes": "",
        });
        serde_json::from_value(json).expect("valid entry")
    }

    fn body(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 31 % 251) as u8).collect()
    }

    #[test]
    fn models_dir_prefers_the_environment() {
        let app_data = Some(PathBuf::from("/data/app"));
        let from_env = resolve_models_dir(Some("/mnt/models".into()), app_data.clone()).unwrap();
        assert_eq!(from_env.path, PathBuf::from("/mnt/models"));
        assert!(from_env.from_env);

        let default = resolve_models_dir(None, app_data.clone()).unwrap();
        assert_eq!(default.path, PathBuf::from("/data/app").join("models"));
        assert!(!default.from_env);

        // An empty variable is ignored.
        let empty = resolve_models_dir(Some(OsString::new()), app_data).unwrap();
        assert!(!empty.from_env);

        let none = resolve_models_dir(None, None).unwrap_err();
        assert_eq!(none.kind, ModelErrorKind::Disk);
    }

    #[test]
    fn throttle_limits_the_event_rate() {
        let mut t = Throttle::new(Duration::from_millis(250));
        let t0 = Instant::now();
        assert!(t.ready(t0, false), "first event always passes");
        assert!(!t.ready(t0 + Duration::from_millis(100), false));
        assert!(!t.ready(t0 + Duration::from_millis(249), false));
        assert!(t.ready(t0 + Duration::from_millis(250), false));
        // Forced events (end of download) always pass and restart the delay.
        assert!(t.ready(t0 + Duration::from_millis(260), true));
        assert!(!t.ready(t0 + Duration::from_millis(400), false));
        assert!(t.ready(t0 + Duration::from_millis(510), false));
    }

    #[test]
    fn embedded_catalog_overview_on_an_empty_directory() {
        let dir = ModelsDir {
            path: temp_dir("overview").join("not-yet-created"),
            from_env: false,
        };
        let jobs = ModelJobs::default();
        let catalog = catalog().unwrap();
        let ov = overview(catalog, &dir, &jobs);
        assert!(!ov.models.is_empty());
        assert!(
            ov.models
                .iter()
                .all(|m| m.catalog_status != ModelStatus::Rejected)
        );
        for m in &ov.models {
            assert_eq!(m.local.state, ModelState::Absent, "{}", m.id);
            assert!(m.job.is_none());
            assert!(m.license_url.is_some(), "{}: licence link", m.id);
        }
        let kyutai = ov
            .models
            .iter()
            .find(|m| m.id == "kyutai-stt-1b-en_fr")
            .expect("kyutai in catalog");
        assert_eq!(
            kyutai.page_url.as_deref(),
            Some("https://huggingface.co/kyutai/stt-1b-en_fr-candle")
        );
        assert_eq!(
            kyutai.license_url.as_deref(),
            Some("https://spdx.org/licenses/CC-BY-4.0.html")
        );
        assert!(kyutai.size_bytes.is_some());
        // The serialized row is what the TypeScript types expect.
        let json = serde_json::to_value(kyutai).unwrap();
        assert_eq!(json["local"]["state"]["state"], "absent");
        assert_eq!(json["catalog_status"], "default");
    }

    /// Keys of a JSON object, recursively for nested objects.
    fn shape(v: &serde_json::Value) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(map) = v.as_object() {
            for (k, child) in map {
                out.push(k.clone());
                if child.is_object() && k != "state" {
                    out.extend(shape(child).into_iter().map(|c| format!("{k}.{c}")));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn front_end_demo_fixture_has_the_row_shape() {
        // `src/fixtures/models-overview.json` feeds the browser preview and
        // the Vitest tests: it must look like what the command returns.
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../src/fixtures/models-overview.json")).unwrap();
        let dir = ModelsDir {
            path: temp_dir("shape"),
            from_env: false,
        };
        let real = serde_json::to_value(overview(catalog().unwrap(), &dir, &ModelJobs::default()))
            .unwrap();
        assert_eq!(shape(&fixture), shape(&real));
        assert_eq!(shape(&fixture["models"][0]), shape(&real["models"][0]));
        assert_eq!(
            fixture["models"].as_array().unwrap().len(),
            real["models"].as_array().unwrap().len()
        );
    }

    #[test]
    fn github_release_urls_point_to_the_release_page() {
        let catalog = catalog().unwrap();
        let nemotron = catalog.get("nemotron-3.5-asr-streaming-0.6b").unwrap();
        let page = page_url(nemotron).unwrap();
        assert!(page.starts_with("https://github.com/"), "{page}");
        assert!(page.contains("/releases/tag/"), "{page}");
        assert_eq!(license_url("OpenMDW-1.1"), None);
    }

    #[test]
    fn jobs_are_exclusive_per_model_and_released_on_drop() {
        let jobs = ModelJobs::default();
        let guard = jobs.start("a", JobKind::Download).unwrap();
        assert_eq!(jobs.running("a"), Some(JobKind::Download));
        let busy = jobs.start("a", JobKind::Delete).unwrap_err();
        assert_eq!(busy.kind, ModelErrorKind::Busy);
        // Another model is independent.
        let _other = jobs.start("b", JobKind::Verify).unwrap();

        assert!(jobs.cancel("a"));
        assert!(guard.cancel.is_cancelled());
        assert!(!jobs.cancel("unknown"));
        drop(guard);
        assert_eq!(jobs.running("a"), None);
        assert!(jobs.start("a", JobKind::Download).is_ok());
    }

    #[test]
    fn unknown_or_rejected_models_are_refused() {
        assert_eq!(
            entry("does-not-exist").unwrap_err().kind,
            ModelErrorKind::UnknownModel
        );
        assert_eq!(
            entry("diarizen-wavlm-large-s80-md").unwrap_err().kind,
            ModelErrorKind::UnknownModel
        );
    }

    #[test]
    fn download_cancel_then_resume() {
        let server = FileServer::start();
        // 2 MiB served in 16 KiB chunks every 4 ms: about half a second.
        let data = body(2 * 1024 * 1024);
        server.route(
            "/m/weights.bin",
            Route::File {
                body: data.clone(),
                cut_after: None,
                cut_times: 0,
                ignore_range: false,
                throttle: Some(Duration::from_millis(4)),
            },
        );
        let entry = local_entry(&server, &data);
        let downloader = Downloader::new(DownloaderConfig::local(server.base()).unwrap());
        let dir = temp_dir("resume");

        // Cancel as soon as some bytes are on disk.
        let cancel = CancelToken::new();
        let mut events = Vec::new();
        let outcome = run_download(&downloader, &entry, &dir, &cancel, &mut |p| {
            if p.downloaded > 0 {
                cancel.cancel();
            }
            events.push(p);
        });
        assert_eq!(outcome, DownloadOutcome::Cancelled);
        assert!(!events.is_empty());
        let store = ModelStore::new(&dir);
        assert!(
            matches!(store.state(&entry).unwrap(), ModelState::Partial { .. }),
            "partial files are kept after a cancel"
        );

        // A new download resumes and completes.
        let mut events = Vec::new();
        let outcome = run_download(&downloader, &entry, &dir, &CancelToken::new(), &mut |p| {
            events.push(p)
        });
        assert_eq!(
            outcome,
            DownloadOutcome::Done {
                resumed: true,
                unpinned: false
            }
        );
        let last = events.last().expect("final progress event");
        assert_eq!(last.model_id, "test-model");
        assert_eq!(last.downloaded, data.len() as u64);
        assert_eq!(last.fraction, Some(1.0));
        assert_eq!(
            store.state(&entry).unwrap(),
            ModelState::Present { verified: true }
        );
        assert!(
            server.seen().iter().any(|s| s
                .range
                .as_deref()
                .is_some_and(|r| !r.starts_with("bytes=0-"))),
            "the second request asks for the missing range only"
        );
    }

    #[test]
    fn insufficient_space_is_reported_with_sizes() {
        let server = FileServer::start();
        let data = body(64 * 1024);
        server.route("/m/weights.bin", Route::file(data.clone()));
        let entry = local_entry(&server, &data);
        let downloader = Downloader::new(DownloaderConfig::local(server.base()).unwrap())
            .with_space_probe(Arc::new(|_| Some(1024)));
        let dir = temp_dir("space");
        let outcome = run_download(&downloader, &entry, &dir, &CancelToken::new(), &mut |_| {});
        let DownloadOutcome::Error { error } = outcome else {
            panic!("expected an error, got {outcome:?}");
        };
        assert_eq!(error.kind, ModelErrorKind::InsufficientSpace);
        assert!(error.needed_bytes.is_some());
        assert!(error.available_bytes.is_some());
        let json = serde_json::to_value(FinishedPayload {
            model_id: "test-model".into(),
            outcome: DownloadOutcome::Error { error },
        })
        .unwrap();
        assert_eq!(json["outcome"], "error");
        assert_eq!(json["model_id"], "test-model");
        assert_eq!(json["error"]["kind"], "insufficient_space");
    }

    #[test]
    fn http_errors_keep_their_status() {
        let server = FileServer::start();
        let data = body(1024);
        server.route("/m/weights.bin", Route::Status(404));
        let entry = local_entry(&server, &data);
        let downloader = Downloader::new(DownloaderConfig::local(server.base()).unwrap());
        let outcome = run_download(
            &downloader,
            &entry,
            &temp_dir("http"),
            &CancelToken::new(),
            &mut |_| {},
        );
        let DownloadOutcome::Error { error } = outcome else {
            panic!("expected an error, got {outcome:?}");
        };
        assert_eq!(error.kind, ModelErrorKind::Http);
        assert_eq!(error.http_status, Some(404));
    }
}
