//! Resumable, checksummed downloads of models and sidecars (lot 2.1).
//!
//! Network rule (CLAUDE.md): this module is the **only** way the application
//! downloads files, and only at the user's request (model, sidecar, CUDA
//! libraries). Every URL, including each redirect hop, must pass a
//! [`HostPolicy`]: Hugging Face and GitHub release hosts over HTTPS, plus
//! origins injected explicitly (local test server, future mirror).
//!
//! - [`Downloader::download_file`]: one file → `dest`, through `dest.part`
//!   (HTTP `Range` resume), SHA-256 computed while streaming, size and
//!   checksum checked, atomic rename. Retries with exponential backoff,
//!   cooperative cancellation ([`CancelToken`]), progress callback, free disk
//!   space checked before writing.
//! - [`Downloader::download_model`]: every file of a catalog entry into
//!   `<models_dir>/<model_id>/`, then a manifest (`.ta-model.json`).
//!   Archives (`.tar.bz2`, `.tar.gz` / `.tgz`, `.zip`, see
//!   [`crate::extract`]) are extracted once checked: into a staging directory
//!   `<model_id>/.ta-extract-<n>/` first, then moved into `<model_id>/` (the
//!   content of a single top-level folder, the sherpa-onnx layout, is moved
//!   up so that the model files sit directly in `<model_id>/`). The manifest
//!   records the archive (name, size, SHA-256) and every extracted file (path,
//!   size, SHA-256), then the archive is deleted. Cancelling during the
//!   extraction keeps the archive: the next attempt only extracts it again.
//! - [`ModelStore`]: local state of each model (absent / partial / present /
//!   corrupt), size on disk, verification, deletion, orphan clean-up.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ureq::Agent;
use ureq::http::Uri;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::catalog::{Catalog, ModelEntry, ModelFile};
use crate::extract::{self, ArchiveKind, extraction_cap};

/// Default Hugging Face endpoint.
pub const DEFAULT_HF_BASE: &str = "https://huggingface.co";
/// Suffix of in-progress downloads (resumable).
pub const PART_SUFFIX: &str = ".part";
/// Suffix used by `huggingface_hub` for in-progress downloads; always an orphan here.
pub const INCOMPLETE_SUFFIX: &str = ".incomplete";
/// Manifest written in a model directory once every file is downloaded.
pub const MODEL_MANIFEST: &str = ".ta-model.json";
/// Prefix of the staging directories of archive extractions (in the model
/// directory). Archive entries whose top-level name starts with `.ta-` are
/// refused so that they never collide with the downloader's own files.
pub const EXTRACT_STAGING_PREFIX: &str = ".ta-extract-";
const RESERVED_PREFIX: &str = ".ta-";

const MAX_REDIRECTS: usize = 10;
const BUFFER_SIZE: usize = 256 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);
const MIB: u64 = 1024 * 1024;

/// Errors raised by downloads and by the [`ModelStore`].
#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("host not allowed by the download policy: {url}")]
    HostNotAllowed { url: String },
    #[error("invalid URL `{0}`")]
    InvalidUrl(String),
    #[error("invalid file path in catalog: `{0}`")]
    InvalidPath(String),
    #[error("model `{0}` has no download source (hf_repo or url)")]
    NoSource(String),
    #[error("HTTP {status} for {url}")]
    Http { url: String, status: u16 },
    #[error("network error for {url}: {message}")]
    Transport { url: String, message: String },
    #[error("too many redirects from {url}")]
    TooManyRedirects { url: String },
    #[error("checksum mismatch for {path}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        path: PathBuf,
        expected: String,
        actual: String,
    },
    #[error("size mismatch for {path}: expected {expected} bytes, got {actual}")]
    SizeMismatch {
        path: PathBuf,
        expected: u64,
        actual: u64,
    },
    #[error("not enough free disk space: {needed_mb} MB needed, {available_mb} MB available")]
    InsufficientSpace { needed_mb: u64, available_mb: u64 },
    #[error("response too large (more than {limit} bytes) from {url}")]
    TooLarge { url: String, limit: u64 },
    #[error("download cancelled")]
    Cancelled,
    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

impl DownloadError {
    /// Whether another attempt may succeed (network hiccup, 5xx, 429...).
    pub fn is_retryable(&self) -> bool {
        match self {
            DownloadError::Transport { .. } => true,
            DownloadError::Http { status, .. } => {
                matches!(status, 408 | 425 | 429) || (500..600).contains(status)
            }
            _ => false,
        }
    }
}

impl From<DownloadError> for ta_core::Error {
    fn from(e: DownloadError) -> Self {
        match e {
            DownloadError::Cancelled => ta_core::Error::Cancelled,
            other => ta_core::Error::ModelUnavailable(other.to_string()),
        }
    }
}

pub(crate) fn io_err(path: &Path) -> impl FnOnce(io::Error) -> DownloadError + '_ {
    move |source| DownloadError::Io {
        path: path.to_path_buf(),
        source,
    }
}

// ---------------------------------------------------------------------------
// Cancellation and progress
// ---------------------------------------------------------------------------

// Shared cancellation flag (core contract). A cancelled download keeps its
// `.part` file, so the next attempt resumes where it stopped.
pub use ta_core::cancel::CancelToken;

/// `Err(DownloadError::Cancelled)` once `cancel` was triggered.
pub(crate) fn checked(cancel: &CancelToken) -> Result<(), DownloadError> {
    if cancel.is_cancelled() {
        Err(DownloadError::Cancelled)
    } else {
        Ok(())
    }
}

/// Step of a model job reported by [`Progress`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressPhase {
    /// Bytes are being downloaded.
    #[default]
    Download,
    /// A downloaded archive is being extracted.
    Extract,
}

/// Progress of a download, reported at most every ~150 ms and once at the
/// end of each file (and of each extraction).
///
/// During an extraction (`phase` = `extract`), `file` / `file_index` name
/// the archive, `file_downloaded` / `file_total` count the compressed bytes
/// read from it (so the per-file fraction keeps moving), `extracted_bytes`
/// the uncompressed bytes written, `downloaded` / `total` keep their final
/// download values and `bytes_per_sec` is 0.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Progress {
    /// Relative path of the current file.
    pub file: String,
    /// Index of the current file (0-based) and number of files.
    pub file_index: usize,
    pub file_count: usize,
    /// Bytes of the current file on disk (resumed bytes included).
    pub file_downloaded: u64,
    pub file_total: Option<u64>,
    /// Bytes of the whole job on disk, and its total when every size is known.
    pub downloaded: u64,
    pub total: Option<u64>,
    /// Smoothed throughput of the current session, in bytes per second.
    pub bytes_per_sec: f64,
    /// Current step (added with archive extraction; `download` otherwise).
    pub phase: ProgressPhase,
    /// Uncompressed bytes written by the current extraction (0 while
    /// downloading).
    pub extracted_bytes: u64,
}

impl Progress {
    /// Completed fraction in `[0, 1]` when the total is known.
    pub fn fraction(&self) -> Option<f64> {
        let total = self.total?;
        if total == 0 {
            return Some(1.0);
        }
        Some((self.downloaded as f64 / total as f64).min(1.0))
    }
}

/// Progress callback.
pub type ProgressFn<'a> = &'a mut dyn FnMut(&Progress);

/// Tracks a multi-file job for progress reporting.
struct Tracker<'a> {
    callback: ProgressFn<'a>,
    progress: Progress,
    /// Bytes of the files already finished in this job.
    done_before: u64,
    last_emit: Option<Instant>,
    rate_mark: Option<(Instant, u64)>,
}

impl<'a> Tracker<'a> {
    fn new(callback: ProgressFn<'a>, file_count: usize, total: Option<u64>) -> Self {
        Self {
            callback,
            progress: Progress {
                file: String::new(),
                file_index: 0,
                file_count,
                file_downloaded: 0,
                file_total: None,
                downloaded: 0,
                total,
                bytes_per_sec: 0.0,
                phase: ProgressPhase::Download,
                extracted_bytes: 0,
            },
            done_before: 0,
            last_emit: None,
            rate_mark: None,
        }
    }

    fn start_file(&mut self, index: usize, name: &str, total: Option<u64>) {
        self.progress.file_index = index;
        self.progress.file = name.to_owned();
        self.progress.file_total = total;
        self.progress.file_downloaded = 0;
        self.rate_mark = None;
    }

    fn set_file_total(&mut self, total: Option<u64>) {
        if total.is_some() {
            self.progress.file_total = total;
        }
    }

    fn update(&mut self, file_downloaded: u64, force: bool) {
        let now = Instant::now();
        self.progress.file_downloaded = file_downloaded;
        self.progress.downloaded = self.done_before + file_downloaded;
        match self.rate_mark {
            None => self.rate_mark = Some((now, file_downloaded)),
            Some((t0, b0)) => {
                let dt = now.duration_since(t0).as_secs_f64();
                if dt >= 0.5 {
                    let rate = file_downloaded.saturating_sub(b0) as f64 / dt;
                    // Exponential smoothing keeps the display stable.
                    self.progress.bytes_per_sec = if self.progress.bytes_per_sec == 0.0 {
                        rate
                    } else {
                        0.7 * self.progress.bytes_per_sec + 0.3 * rate
                    };
                    self.rate_mark = Some((now, file_downloaded));
                }
            }
        }
        let due = self
            .last_emit
            .is_none_or(|t| now.duration_since(t) >= PROGRESS_INTERVAL);
        if force || due {
            self.last_emit = Some(now);
            (self.callback)(&self.progress);
        }
    }

    fn finish_file(&mut self, size: u64) {
        self.update(size, true);
        self.done_before += size;
    }

    fn start_extract(&mut self, index: usize, name: &str, archive_size: u64) {
        self.progress.phase = ProgressPhase::Extract;
        self.progress.file_index = index;
        self.progress.file = name.to_owned();
        self.progress.bytes_per_sec = 0.0;
        self.extracting(0, 0, archive_size, true);
    }

    /// `consumed` compressed bytes read from the archive, `extracted`
    /// uncompressed bytes written.
    fn extracting(&mut self, consumed: u64, extracted: u64, archive_size: u64, force: bool) {
        let now = Instant::now();
        self.progress.file_downloaded = consumed.min(archive_size);
        self.progress.file_total = Some(archive_size);
        self.progress.extracted_bytes = extracted;
        let due = self
            .last_emit
            .is_none_or(|t| now.duration_since(t) >= PROGRESS_INTERVAL);
        if force || due {
            self.last_emit = Some(now);
            (self.callback)(&self.progress);
        }
    }
}

// ---------------------------------------------------------------------------
// Host policy
// ---------------------------------------------------------------------------

/// Hosts the downloader may contact (network rule of CLAUDE.md).
///
/// [`HostPolicy::official`] allows, over HTTPS only: `huggingface.co`,
/// `hf.co` and its sub-domains (LFS / Xet CDN), `cdn-lfs*.huggingface.co`,
/// `github.com`, `objects.githubusercontent.com` and
/// `release-assets.githubusercontent.com` (GitHub release assets) and
/// `raw.githubusercontent.com` (files of a tagged GitHub revision). Extra
/// origins (`scheme://host[:port]`) can be added for tests or a mirror.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPolicy {
    official: bool,
    origins: Vec<Origin>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    scheme: String,
    host: String,
    port: u16,
}

impl Origin {
    fn parse(url: &str) -> Result<Self, DownloadError> {
        let uri: Uri = url
            .parse()
            .map_err(|_| DownloadError::InvalidUrl(url.to_owned()))?;
        let scheme = uri
            .scheme_str()
            .ok_or_else(|| DownloadError::InvalidUrl(url.to_owned()))?
            .to_ascii_lowercase();
        let authority = uri
            .authority()
            .ok_or_else(|| DownloadError::InvalidUrl(url.to_owned()))?;
        if authority.as_str().contains('@') {
            // Credentials in URLs are never expected and hide the real host.
            return Err(DownloadError::InvalidUrl(url.to_owned()));
        }
        let default_port = match scheme.as_str() {
            "https" => 443,
            "http" => 80,
            _ => return Err(DownloadError::InvalidUrl(url.to_owned())),
        };
        Ok(Self {
            host: authority.host().to_ascii_lowercase(),
            port: authority.port_u16().unwrap_or(default_port),
            scheme,
        })
    }
}

impl Default for HostPolicy {
    fn default() -> Self {
        Self::official()
    }
}

impl HostPolicy {
    /// Hugging Face and GitHub releases, HTTPS only.
    pub fn official() -> Self {
        Self {
            official: true,
            origins: Vec::new(),
        }
    }

    /// No host at all (combine with [`HostPolicy::allow_origin`]).
    pub fn none() -> Self {
        Self {
            official: false,
            origins: Vec::new(),
        }
    }

    /// Also allows `origin` (`scheme://host[:port]`, path ignored).
    pub fn allow_origin(mut self, origin: &str) -> Result<Self, DownloadError> {
        self.origins.push(Origin::parse(origin)?);
        Ok(self)
    }

    /// Whether `host` is one of the official download hosts.
    pub fn is_official_host(host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        matches!(
            host.as_str(),
            "huggingface.co"
                | "hf.co"
                | "github.com"
                | "objects.githubusercontent.com"
                | "release-assets.githubusercontent.com"
                | "raw.githubusercontent.com"
        ) || host.ends_with(".hf.co")
            || (host.starts_with("cdn-lfs") && host.ends_with(".huggingface.co"))
    }

    /// Accepts or refuses `url`.
    pub fn check(&self, url: &str) -> Result<(), DownloadError> {
        let origin = Origin::parse(url)?;
        let official =
            self.official && origin.scheme == "https" && Self::is_official_host(&origin.host);
        if official || self.origins.contains(&origin) {
            Ok(())
        } else {
            Err(DownloadError::HostNotAllowed {
                url: url.to_owned(),
            })
        }
    }
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// Free space (bytes) of the disk holding a path; `None` = unknown (no check).
pub type SpaceProbe = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

/// Downloader settings.
#[derive(Clone)]
pub struct DownloaderConfig {
    /// Hugging Face base URL (`https://huggingface.co`, a mirror, or a local
    /// test server). Its origin must be allowed by `policy`.
    pub hf_base: String,
    /// Optional Hugging Face token for gated models. Sent only to the
    /// `hf_base` origin, never to CDNs or GitHub.
    pub hf_token: Option<String>,
    pub policy: HostPolicy,
    /// Attempts per file after the first one.
    pub retries: u32,
    /// First backoff delay; doubled at each retry, capped at 30 s.
    pub backoff: Duration,
    pub connect_timeout: Duration,
    /// Maximum silence while reading a response.
    pub read_timeout: Duration,
    /// Use the proxy from the environment (`HTTPS_PROXY`...).
    pub use_env_proxy: bool,
    /// Free space kept on top of the bytes to download.
    pub space_margin: u64,
    pub user_agent: String,
}

impl std::fmt::Debug for DownloaderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DownloaderConfig")
            .field("hf_base", &self.hf_base)
            .field("hf_token", &self.hf_token.as_ref().map(|_| "<redacted>"))
            .field("policy", &self.policy)
            .field("retries", &self.retries)
            .field("backoff", &self.backoff)
            .field("use_env_proxy", &self.use_env_proxy)
            .finish_non_exhaustive()
    }
}

impl Default for DownloaderConfig {
    fn default() -> Self {
        Self {
            hf_base: DEFAULT_HF_BASE.to_owned(),
            hf_token: None,
            policy: HostPolicy::official(),
            retries: 4,
            backoff: Duration::from_secs(1),
            connect_timeout: Duration::from_secs(30),
            read_timeout: Duration::from_secs(60),
            use_env_proxy: true,
            space_margin: 256 * MIB,
            user_agent: concat!("TranscriptAnything/", env!("CARGO_PKG_VERSION")).to_owned(),
        }
    }
}

impl DownloaderConfig {
    /// Settings for a local server at `base` (tests): only that origin is
    /// allowed (official hosts stay refused), no proxy, short delays.
    pub fn local(base: &str) -> Result<Self, DownloadError> {
        Ok(Self {
            hf_base: base.trim_end_matches('/').to_owned(),
            policy: HostPolicy::none().allow_origin(base)?,
            retries: 3,
            backoff: Duration::from_millis(10),
            connect_timeout: Duration::from_secs(5),
            read_timeout: Duration::from_secs(5),
            use_env_proxy: false,
            space_margin: 0,
            ..Self::default()
        })
    }
}

/// Expected properties of a downloaded file (from the catalog or a checksum
/// file). Unknown values are not checked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Expected {
    /// Lower-case hex SHA-256.
    pub sha256: Option<String>,
    pub size: Option<u64>,
}

impl From<&ModelFile> for Expected {
    fn from(f: &ModelFile) -> Self {
        Self {
            sha256: f.sha256.as_ref().map(|s| s.to_ascii_lowercase()),
            size: f.size_bytes,
        }
    }
}

/// Result of one file download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileReport {
    pub path: PathBuf,
    pub size: u64,
    /// SHA-256 of the file (computed while streaming, or while verifying an
    /// existing file).
    pub sha256: String,
    /// Bytes already on disk (`.part`) when the download started.
    pub resumed_from: u64,
    /// The file was already complete: nothing was downloaded.
    pub skipped: bool,
    /// The checksum was compared with a known value.
    pub verified: bool,
}

/// Result of a model download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelReport {
    pub model_id: String,
    pub dir: PathBuf,
    pub files: Vec<FileReport>,
    /// The catalog entry is not pinned: revision `main` and no checksum.
    pub unpinned: bool,
}

/// Manifest written after a complete model download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelManifest {
    pub model_id: String,
    pub revision: Option<String>,
    /// Every catalog file as downloaded (archives included, even once
    /// deleted after extraction).
    pub files: Vec<ManifestFile>,
    /// Unix time (seconds).
    pub completed_at: u64,
    /// Archives extracted into the model directory (absent from manifests
    /// written before archive support, and when there is none).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archives: Vec<ManifestArchive>,
}

impl ModelManifest {
    /// Extraction record of the catalog file `path`.
    pub fn archive(&self, path: &str) -> Option<&ManifestArchive> {
        self.archives.iter().find(|a| a.path == path)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// An archive extracted into the model directory, then deleted.
///
/// The archive itself can no longer be re-checked once deleted: its size and
/// SHA-256 are those verified at download time (against the catalog when it
/// knows them). [`ModelStore::state`] checks the presence and size of every
/// extracted file, [`ModelStore::verify`] also their SHA-256 recorded at
/// extraction time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestArchive {
    /// Catalog path of the archive (relative to the model directory).
    pub path: String,
    /// Size and SHA-256 of the archive as downloaded.
    pub size: u64,
    pub sha256: String,
    /// Sum of the sizes of `files`.
    pub extracted_bytes: u64,
    /// Extracted regular files, paths relative to the model directory.
    pub files: Vec<ManifestFile>,
}

impl ManifestArchive {
    /// Top-level names created in the model directory by this extraction.
    pub fn roots(&self) -> BTreeSet<String> {
        self.files
            .iter()
            .filter_map(|f| f.path.split('/').next())
            .map(str::to_owned)
            .collect()
    }

    /// `Err(reason)` (French, for the "Modèles" screen) when an extracted
    /// file is missing or has another size than at extraction time.
    fn check_files(&self, dir: &Path) -> Result<(), String> {
        for file in &self.files {
            if validate_relative_path(&file.path).is_err() {
                return Err(format!("{} : chemin invalide dans le manifeste", file.path));
            }
            match fs::metadata(dir.join(&file.path)) {
                Ok(meta) if meta.is_file() => {
                    if meta.len() != file.size {
                        return Err(format!(
                            "{} : {} octets au lieu de {}",
                            file.path,
                            meta.len(),
                            file.size
                        ));
                    }
                }
                _ => {
                    return Err(format!(
                        "{} : fichier extrait de {} manquant",
                        file.path, self.path
                    ));
                }
            }
        }
        Ok(())
    }

    /// Whether this record still describes the catalog file `file`.
    fn matches(&self, file: &ModelFile) -> bool {
        file.size_bytes.is_none_or(|s| s == self.size)
            && file
                .sha256
                .as_ref()
                .is_none_or(|h| h.eq_ignore_ascii_case(&self.sha256))
    }
}

// ---------------------------------------------------------------------------
// Downloader
// ---------------------------------------------------------------------------

/// Blocking downloader (run it on a worker thread).
#[derive(Clone)]
pub struct Downloader {
    config: DownloaderConfig,
    agent: Agent,
    space: SpaceProbe,
    hf_origin: Option<Origin>,
}

impl std::fmt::Debug for Downloader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Downloader")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Downloader {
    pub fn new(config: DownloaderConfig) -> Self {
        let tls = tls_config();
        let proxy = if config.use_env_proxy {
            ureq::Proxy::try_from_env()
        } else {
            None
        };
        let agent_config = Agent::config_builder()
            .tls_config(tls)
            .proxy(proxy)
            // Redirects are followed by hand so that every hop is checked
            // against the host policy.
            .max_redirects(0)
            .http_status_as_error(false)
            .https_only(false)
            .timeout_connect(Some(config.connect_timeout))
            .timeout_per_read(Some(config.read_timeout))
            .user_agent(config.user_agent.as_str())
            .accept_encoding("identity")
            .build();
        let hf_origin = Origin::parse(&config.hf_base).ok();
        Self {
            agent: Agent::new_with_config(agent_config),
            space: Arc::new(available_space),
            hf_origin,
            config,
        }
    }

    /// Replaces the free-space probe (tests, or a platform-specific probe).
    pub fn with_space_probe(mut self, probe: SpaceProbe) -> Self {
        self.space = probe;
        self
    }

    pub fn config(&self) -> &DownloaderConfig {
        &self.config
    }

    /// Download URL of a catalog file: Hugging Face `resolve` URL (revision
    /// or `main`) or `source.url` + path.
    pub fn file_url(&self, entry: &ModelEntry, file: &ModelFile) -> Result<String, DownloadError> {
        validate_relative_path(&file.path)?;
        let path = encode_path(&file.path);
        if let Some(repo) = &entry.source.hf_repo {
            if repo.split('/').count() != 2 || repo.split('/').any(|p| !is_safe_segment(p)) {
                return Err(DownloadError::InvalidPath(repo.clone()));
            }
            let revision = entry.source.revision.as_deref().unwrap_or("main");
            if revision.split('/').any(|p| !is_safe_segment(p)) {
                return Err(DownloadError::InvalidPath(revision.to_owned()));
            }
            Ok(format!(
                "{}/{}/resolve/{}/{}",
                self.config.hf_base.trim_end_matches('/'),
                repo,
                encode_path(revision),
                path
            ))
        } else if let Some(base) = &entry.source.url {
            Ok(format!("{}/{}", base.trim_end_matches('/'), path))
        } else {
            Err(DownloadError::NoSource(entry.id.clone()))
        }
    }

    /// Downloads every file of `entry` into `<models_dir>/<id>/`.
    pub fn download_model(
        &self,
        entry: &ModelEntry,
        models_dir: &Path,
        progress: ProgressFn<'_>,
        cancel: &CancelToken,
    ) -> Result<ModelReport, DownloadError> {
        validate_model_id(&entry.id)?;
        if entry.source.files.is_empty() {
            return Err(DownloadError::NoSource(entry.id.clone()));
        }
        let urls = entry
            .source
            .files
            .iter()
            .map(|f| self.file_url(entry, f))
            .collect::<Result<Vec<_>, _>>()?;
        for url in &urls {
            self.config.policy.check(url)?;
        }
        let dir = models_dir.join(&entry.id);
        fs::create_dir_all(&dir).map_err(io_err(&dir))?;

        // Archives extracted by an earlier run whose files are intact are not
        // downloaded again. Stale extraction records are dropped from the
        // manifest so that an interrupted re-download reads as partial.
        let previous = read_manifest(&dir);
        let reused: Vec<Option<ManifestArchive>> = entry
            .source
            .files
            .iter()
            .map(|f| {
                ArchiveKind::from_path(&f.path)?;
                let record = previous.as_ref()?.archive(&f.path)?;
                (record.matches(f) && record.check_files(&dir).is_ok()).then(|| record.clone())
            })
            .collect();
        let reused_roots: BTreeSet<String> =
            reused.iter().flatten().flat_map(|a| a.roots()).collect();
        if let Some(previous) = &previous {
            let is_reused = |path: &str| reused.iter().flatten().any(|a| a.path == path);
            if previous.archives.iter().any(|a| !is_reused(&a.path)) {
                let mut pruned = previous.clone();
                let stale: Vec<String> = pruned
                    .archives
                    .iter()
                    .filter(|a| !is_reused(&a.path))
                    .map(|a| a.path.clone())
                    .collect();
                pruned.archives.retain(|a| is_reused(&a.path));
                pruned.files.retain(|f| !stale.contains(&f.path));
                write_json_atomic(&dir.join(MODEL_MANIFEST), &pruned)?;
            }
        }
        clean_orphans_in(&dir, &expected_paths(entry), &reused_roots, true)?;

        // Free space for the whole model, before the first byte: the files
        // still to download, plus room for extracting the archives (the
        // archive and its content coexist until the end).
        let est = entry
            .requirements
            .est_size_mb
            .map(|mb| mb.saturating_mul(MIB));
        let to_fetch: Vec<&ModelFile> = entry
            .source
            .files
            .iter()
            .zip(&reused)
            .filter(|(_, r)| r.is_none())
            .map(|(f, _)| f)
            .collect();
        if !to_fetch.is_empty() {
            let known: Option<u64> = to_fetch.iter().map(|f| f.size_bytes).sum();
            let on_disk: u64 = to_fetch
                .iter()
                .map(|f| {
                    let dest = dir.join(&f.path);
                    bytes_on_disk(&dest) + bytes_on_disk(&part_path(&dest))
                })
                .sum();
            let download = known.or(est).map_or(0, |t| t.saturating_sub(on_disk));
            let extraction: u64 = to_fetch
                .iter()
                .filter(|f| ArchiveKind::from_path(&f.path).is_some())
                .map(|f| est.or(f.size_bytes).unwrap_or(0))
                .sum();
            self.ensure_space(&dir, download.saturating_add(extraction))?;
        }

        let known: Option<u64> = entry.source.files.iter().map(|f| f.size_bytes).sum();
        let mut tracker = Tracker::new(progress, entry.source.files.len(), known);
        let mut reports = Vec::with_capacity(urls.len());
        for (index, (file, url)) in entry.source.files.iter().zip(&urls).enumerate() {
            let dest = dir.join(&file.path);
            if let Some(record) = &reused[index] {
                tracker.start_file(index, &file.path, Some(record.size));
                tracker.finish_file(record.size);
                reports.push(FileReport {
                    path: dest,
                    size: record.size,
                    sha256: record.sha256.clone(),
                    resumed_from: record.size,
                    skipped: true,
                    verified: file.sha256.is_some(),
                });
                continue;
            }
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(io_err(parent))?;
            }
            tracker.start_file(index, &file.path, file.size_bytes);
            let report =
                self.fetch_into(url, &dest, &Expected::from(file), &mut tracker, cancel)?;
            reports.push(report);
        }

        // Extraction of the archives just downloaded (or kept by a cancelled
        // extraction), in catalog order.
        let mut archives: Vec<ManifestArchive> = Vec::new();
        for (index, (file, report)) in entry.source.files.iter().zip(&reports).enumerate() {
            if let Some(record) = &reused[index] {
                archives.push(record.clone());
                continue;
            }
            let Some(kind) = ArchiveKind::from_path(&file.path) else {
                continue;
            };
            let mut taken = reused_roots.clone();
            taken.extend(archives.iter().flat_map(|a| a.roots()));
            let job = ArchiveJob {
                dir: &dir,
                index,
                file,
                kind,
                report,
                cap: extraction_cap(entry.requirements.est_size_mb, report.size),
                reserved: reserved_names(entry, &taken),
                stale: previous
                    .as_ref()
                    .and_then(|m| m.archive(&file.path))
                    .map(ManifestArchive::roots)
                    .unwrap_or_default(),
            };
            archives.push(install_archive(&job, &mut tracker, cancel)?);
        }

        let manifest = ModelManifest {
            model_id: entry.id.clone(),
            revision: entry.source.revision.clone(),
            files: entry
                .source
                .files
                .iter()
                .zip(&reports)
                .map(|(f, r)| ManifestFile {
                    path: f.path.clone(),
                    size: r.size,
                    sha256: r.sha256.clone(),
                })
                .collect(),
            completed_at: unix_now(),
            archives,
        };
        write_json_atomic(&dir.join(MODEL_MANIFEST), &manifest)?;
        // The extraction is recorded: the archives are no longer needed. A
        // failed deletion is harmless (retried by the next download).
        for archive in &manifest.archives {
            let path = dir.join(&archive.path);
            let _ = fs::remove_file(&path);
            let _ = fs::remove_file(part_path(&path));
        }
        Ok(ModelReport {
            model_id: entry.id.clone(),
            dir,
            files: reports,
            unpinned: !entry.pinned,
        })
    }

    /// Downloads `url` into `dest` (through `dest.part`).
    pub fn download_file(
        &self,
        url: &str,
        dest: &Path,
        expected: &Expected,
        progress: ProgressFn<'_>,
        cancel: &CancelToken,
    ) -> Result<FileReport, DownloadError> {
        self.config.policy.check(url)?;
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        let mut tracker = Tracker::new(progress, 1, expected.size);
        let name = dest
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        tracker.start_file(0, &name, expected.size);
        if let Some(size) = expected.size {
            self.ensure_space(dest, size.saturating_sub(bytes_on_disk(dest)))?;
        }
        self.fetch_into(url, dest, expected, &mut tracker, cancel)
    }

    /// Fetches a small text resource (checksum file...) into memory.
    pub fn fetch_text(&self, url: &str, limit: u64) -> Result<String, DownloadError> {
        let mut attempt = 0;
        loop {
            let result = self.open(url, 0).and_then(|(resp, final_url)| {
                if resp.status().as_u16() != 200 {
                    return Err(DownloadError::Http {
                        url: final_url,
                        status: resp.status().as_u16(),
                    });
                }
                let mut body = Vec::new();
                resp.into_body()
                    .into_with_config()
                    .limit(u64::MAX)
                    .reader()
                    .take(limit.saturating_add(1))
                    .read_to_end(&mut body)
                    .map_err(|e| transport(&final_url, &e))?;
                if body.len() as u64 > limit {
                    return Err(DownloadError::TooLarge {
                        url: final_url,
                        limit,
                    });
                }
                Ok(String::from_utf8_lossy(&body).into_owned())
            });
            match result {
                Err(e) if e.is_retryable() && attempt < self.config.retries => {
                    self.sleep_backoff(attempt, &CancelToken::new())?;
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    fn ensure_space(&self, path: &Path, needed: u64) -> Result<(), DownloadError> {
        if needed == 0 {
            return Ok(());
        }
        let Some(available) = (self.space)(path) else {
            return Ok(());
        };
        let needed = needed.saturating_add(self.config.space_margin);
        if available < needed {
            return Err(DownloadError::InsufficientSpace {
                needed_mb: needed.div_ceil(MIB),
                available_mb: available / MIB,
            });
        }
        Ok(())
    }

    fn fetch_into(
        &self,
        url: &str,
        dest: &Path,
        expected: &Expected,
        tracker: &mut Tracker<'_>,
        cancel: &CancelToken,
    ) -> Result<FileReport, DownloadError> {
        checked(cancel)?;
        if let Some(report) = existing_file(dest, expected)? {
            tracker.finish_file(report.size);
            return Ok(report);
        }
        let part = part_path(dest);
        let mut state = PartState::open(&part, expected.size)?;
        let resumed_from = state.len;
        let mut attempt = 0;
        loop {
            checked(cancel)?;
            let before = state.len;
            match self.attempt(url, &part, &mut state, expected, tracker, cancel) {
                Ok(()) => break,
                Err(e) if e.is_retryable() && attempt < self.config.retries => {
                    // An attempt that made progress does not use up the
                    // retries: long downloads survive repeated short cuts.
                    if state.len > before {
                        attempt = 0;
                    }
                    self.sleep_backoff(attempt, cancel)?;
                    attempt += 1;
                }
                Err(e) => return Err(e),
            }
        }

        let size = state.len;
        let sha256 = state.finish();
        let fail = |err: DownloadError| {
            let _ = fs::remove_file(&part);
            Err(err)
        };
        if let Some(want) = expected.size
            && want != size
        {
            return fail(DownloadError::SizeMismatch {
                path: dest.to_path_buf(),
                expected: want,
                actual: size,
            });
        }
        if let Some(want) = &expected.sha256
            && !want.eq_ignore_ascii_case(&sha256)
        {
            return fail(DownloadError::ChecksumMismatch {
                path: dest.to_path_buf(),
                expected: want.clone(),
                actual: sha256,
            });
        }
        fs::rename(&part, dest).map_err(io_err(dest))?;
        tracker.finish_file(size);
        Ok(FileReport {
            path: dest.to_path_buf(),
            size,
            sha256,
            resumed_from,
            skipped: false,
            verified: expected.sha256.is_some(),
        })
    }

    /// One HTTP exchange: appends to the `.part` file from `state.len`.
    fn attempt(
        &self,
        url: &str,
        part: &Path,
        state: &mut PartState,
        expected: &Expected,
        tracker: &mut Tracker<'_>,
        cancel: &CancelToken,
    ) -> Result<(), DownloadError> {
        let (resp, final_url) = self.open(url, state.len)?;
        let status = resp.status().as_u16();
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let content_length = header("content-length").and_then(|v| v.trim().parse::<u64>().ok());
        let total = match status {
            206 => {
                let range = header("content-range").and_then(|v| parse_content_range(&v));
                match range {
                    Some((start, total)) if start == state.len => {
                        total.or(content_length.map(|l| l + start))
                    }
                    _ => {
                        // Unexpected range: restart from scratch.
                        state.reset(part)?;
                        return Err(DownloadError::Transport {
                            url: final_url,
                            message: "unexpected Content-Range, restarting".into(),
                        });
                    }
                }
            }
            200 => {
                if state.len > 0 {
                    // Server ignored the Range header.
                    state.reset(part)?;
                }
                content_length
            }
            416 => {
                let total = header("content-range").and_then(|v| parse_unsatisfied_range(&v));
                if state.len > 0 && (total == Some(state.len) || expected.size == Some(state.len)) {
                    return Ok(()); // The part file is already complete.
                }
                state.reset(part)?;
                return Err(DownloadError::Transport {
                    url: final_url,
                    message: "range not satisfiable, restarting".into(),
                });
            }
            _ => {
                return Err(DownloadError::Http {
                    url: final_url,
                    status,
                });
            }
        };
        if let (Some(want), Some(total)) = (expected.size, total)
            && want != total
        {
            let _ = fs::remove_file(part);
            return Err(DownloadError::SizeMismatch {
                path: part.to_path_buf(),
                expected: want,
                actual: total,
            });
        }
        tracker.set_file_total(total);
        if let Some(total) = total
            && expected.size.is_none()
        {
            self.ensure_space(part, total.saturating_sub(state.len))?;
        }

        let mut reader = resp.into_body().into_with_config().limit(u64::MAX).reader();
        let mut file = state.append(part)?;
        let mut buf = vec![0u8; BUFFER_SIZE];
        tracker.update(state.len, false);
        loop {
            if cancel.is_cancelled() {
                file.flush().map_err(io_err(part))?;
                return Err(DownloadError::Cancelled);
            }
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    file.flush().map_err(io_err(part))?;
                    return Err(DownloadError::Transport {
                        url: final_url,
                        message: e.to_string(),
                    });
                }
            };
            file.write_all(&buf[..n]).map_err(io_err(part))?;
            state.push(&buf[..n]);
            if let Some(total) = total
                && state.len > total
            {
                let _ = fs::remove_file(part);
                return Err(DownloadError::SizeMismatch {
                    path: part.to_path_buf(),
                    expected: total,
                    actual: state.len,
                });
            }
            tracker.update(state.len, false);
        }
        file.flush().map_err(io_err(part))?;
        file.sync_all().map_err(io_err(part))?;
        if let Some(total) = total
            && state.len < total
        {
            return Err(DownloadError::Transport {
                url: final_url,
                message: format!("connection closed after {} of {total} bytes", state.len),
            });
        }
        Ok(())
    }

    /// GET with manual redirects (each hop checked against the policy).
    fn open(
        &self,
        url: &str,
        offset: u64,
    ) -> Result<(ureq::http::Response<ureq::Body>, String), DownloadError> {
        let mut current = url.to_owned();
        for _ in 0..=MAX_REDIRECTS {
            self.config.policy.check(&current)?;
            let mut req = self.agent.get(&current);
            if offset > 0 {
                req = req.header("Range", format!("bytes={offset}-"));
            }
            if let Some(token) = &self.config.hf_token
                && Origin::parse(&current).ok() == self.hf_origin
            {
                req = req.header("Authorization", format!("Bearer {token}"));
            }
            let resp = req.call().map_err(|e| transport(&current, &e))?;
            let status = resp.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let location = resp
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| DownloadError::Http {
                        url: current.clone(),
                        status,
                    })?;
                current = resolve_location(&current, location)?;
                continue;
            }
            return Ok((resp, current));
        }
        Err(DownloadError::TooManyRedirects {
            url: url.to_owned(),
        })
    }

    fn sleep_backoff(&self, attempt: u32, cancel: &CancelToken) -> Result<(), DownloadError> {
        let factor = 1u32 << attempt.min(10);
        let delay = self
            .config
            .backoff
            .saturating_mul(factor)
            .min(Duration::from_secs(30));
        let deadline = Instant::now() + delay;
        while Instant::now() < deadline {
            checked(cancel)?;
            std::thread::sleep((deadline - Instant::now()).min(Duration::from_millis(50)));
        }
        checked(cancel)
    }
}

/// The TLS setup of the downloads (OS certificate store), for the other
/// user-requested HTTPS calls of the app (web pages, Notion).
pub fn https_tls_config() -> TlsConfig {
    tls_config()
}

/// Windows: SChannel with the Windows certificate store.
#[cfg(windows)]
fn tls_config() -> TlsConfig {
    TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build()
}

/// Elsewhere: rustls + ring with the OS certificate store.
#[cfg(not(windows))]
fn tls_config() -> TlsConfig {
    // rustls deprecates its `ring` provider only because it lacks the
    // post-quantum key exchange; that is acceptable to fetch public files whose
    // SHA-256 is checked, and `ring` builds without cmake (aws-lc-rs does not).
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(provider))
        .build()
}

fn transport(url: &str, e: &dyn std::fmt::Display) -> DownloadError {
    DownloadError::Transport {
        url: url.to_owned(),
        message: e.to_string(),
    }
}

/// `.part` file and the hash of its bytes.
struct PartState {
    len: u64,
    hasher: Sha256,
}

impl PartState {
    /// Opens (or starts) the part file and hashes what is already there.
    fn open(part: &Path, expected_size: Option<u64>) -> Result<Self, DownloadError> {
        let mut state = Self {
            len: 0,
            hasher: Sha256::new(),
        };
        let len = bytes_on_disk(part);
        if len == 0 || expected_size.is_some_and(|s| len > s) {
            state.reset(part)?;
            return Ok(state);
        }
        let mut file = File::open(part).map_err(io_err(part))?;
        let mut buf = vec![0u8; BUFFER_SIZE];
        loop {
            let n = file.read(&mut buf).map_err(io_err(part))?;
            if n == 0 {
                break;
            }
            state.push(&buf[..n]);
        }
        Ok(state)
    }

    fn push(&mut self, bytes: &[u8]) {
        self.hasher.update(bytes);
        self.len += bytes.len() as u64;
    }

    fn reset(&mut self, part: &Path) -> Result<(), DownloadError> {
        File::create(part).map_err(io_err(part))?;
        self.len = 0;
        self.hasher = Sha256::new();
        Ok(())
    }

    fn append(&self, part: &Path) -> Result<File, DownloadError> {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(part)
            .map_err(io_err(part))?;
        // Guard against a part file changed behind our back.
        let end = file.seek(SeekFrom::End(0)).map_err(io_err(part))?;
        if end != self.len {
            return Err(DownloadError::Io {
                path: part.to_path_buf(),
                source: io::Error::other("part file changed during download"),
            });
        }
        Ok(file)
    }

    fn finish(self) -> String {
        hex(&self.hasher.finalize())
    }
}

/// A complete `dest` matching `expected` is reused without downloading.
fn existing_file(dest: &Path, expected: &Expected) -> Result<Option<FileReport>, DownloadError> {
    let Ok(meta) = fs::metadata(dest) else {
        return Ok(None);
    };
    if !meta.is_file() || expected.size.is_some_and(|s| s != meta.len()) {
        fs::remove_file(dest).map_err(io_err(dest))?;
        return Ok(None);
    }
    let sha256 = sha256_file(dest, &CancelToken::new())?;
    if let Some(want) = &expected.sha256
        && !want.eq_ignore_ascii_case(&sha256)
    {
        fs::remove_file(dest).map_err(io_err(dest))?;
        return Ok(None);
    }
    Ok(Some(FileReport {
        path: dest.to_path_buf(),
        size: meta.len(),
        sha256,
        resumed_from: meta.len(),
        skipped: true,
        verified: expected.sha256.is_some(),
    }))
}

// ---------------------------------------------------------------------------
// Archive installation
// ---------------------------------------------------------------------------

/// One downloaded archive to extract into its model directory.
struct ArchiveJob<'a> {
    dir: &'a Path,
    index: usize,
    file: &'a ModelFile,
    kind: ArchiveKind,
    report: &'a FileReport,
    /// Maximum uncompressed bytes ([`extraction_cap`]).
    cap: u64,
    /// Lower-case top-level names the archive may not create.
    reserved: BTreeSet<String>,
    /// Top-level names left by an earlier extraction of the same archive.
    stale: BTreeSet<String>,
}

/// Staging directory, removed however the extraction ends.
struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Top-level names an archive of `entry` may not create: the catalog files
/// (and their `.part`), plus `taken` (roots of the model's other archives).
/// Names starting with `.ta-` (manifest, staging) are always refused.
fn reserved_names(entry: &ModelEntry, taken: &BTreeSet<String>) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = taken.iter().map(|n| n.to_lowercase()).collect();
    for file in &entry.source.files {
        if let Some(first) = file.path.split('/').next() {
            names.insert(first.to_lowercase());
            names.insert(format!("{first}{PART_SUFFIX}").to_lowercase());
        }
    }
    names
}

fn is_reserved(name: &str, reserved: &BTreeSet<String>) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with(RESERVED_PREFIX) || reserved.contains(&lower)
}

/// Extracts the archive of `job` into a staging directory, then moves the
/// result into the model directory, replacing an earlier extraction. On
/// error or cancellation nothing extracted is left behind and the archive
/// is kept.
fn install_archive(
    job: &ArchiveJob<'_>,
    tracker: &mut Tracker<'_>,
    cancel: &CancelToken,
) -> Result<ManifestArchive, DownloadError> {
    let staging = Staging(
        job.dir
            .join(format!("{EXTRACT_STAGING_PREFIX}{}", job.index)),
    );
    remove_path(&staging.0)?;
    fs::create_dir(&staging.0).map_err(io_err(&staging.0))?;
    let size = job.report.size;
    tracker.start_extract(job.index, &job.file.path, size);
    let mut files = extract::extract(
        &job.report.path,
        job.kind,
        &staging.0,
        job.cap,
        &mut |consumed, written| tracker.extracting(consumed, written, size, false),
        cancel,
    )?;

    // A single top-level folder (the sherpa-onnx layout) is unwrapped so that
    // the model files sit directly in the model directory.
    let top = list_dir(&staging.0)?;
    let content = match top.as_slice() {
        [only] if staging.0.join(only).is_dir() => {
            let prefix = format!("{only}/");
            for file in &mut files {
                if let Some(rest) = file.path.strip_prefix(&prefix) {
                    file.path = rest.to_owned();
                }
            }
            files.sort_by(|a, b| a.path.cmp(&b.path));
            staging.0.join(only)
        }
        _ => staging.0.clone(),
    };
    let names = list_dir(&content)?;
    if let Some(name) = names.iter().find(|n| is_reserved(n, &job.reserved)) {
        return Err(DownloadError::Io {
            path: job.report.path.clone(),
            source: io::Error::new(
                io::ErrorKind::InvalidData,
                format!("archive entry `{name}` would replace a file managed by the downloader"),
            ),
        });
    }
    checked(cancel)?;

    // Replace what an earlier extraction left, then move the new tree in.
    for name in job.stale.iter().chain(&names) {
        if !is_reserved(name, &job.reserved) {
            remove_path(&job.dir.join(name))?;
        }
    }
    let mut moved: Vec<PathBuf> = Vec::with_capacity(names.len());
    for name in &names {
        let to = job.dir.join(name);
        if let Err(source) = fs::rename(content.join(name), &to) {
            for done in &moved {
                let _ = remove_path(done);
            }
            return Err(DownloadError::Io { path: to, source });
        }
        moved.push(to);
    }
    drop(staging);

    let extracted_bytes = files.iter().map(|f| f.size).sum();
    tracker.extracting(size, extracted_bytes, size, true);
    Ok(ManifestArchive {
        path: job.file.path.clone(),
        size,
        sha256: job.report.sha256.clone(),
        extracted_bytes,
        files,
    })
}

/// Removes a file or a directory tree; a missing path is not an error.
fn remove_path(path: &Path) -> Result<(), DownloadError> {
    let result = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => Err(e),
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    };
    result.map_err(io_err(path))
}

/// Sorted entry names of a directory.
fn list_dir(dir: &Path) -> Result<Vec<String>, DownloadError> {
    let mut names = fs::read_dir(dir)
        .map_err(io_err(dir))?
        .map(|e| {
            e.map(|e| e.file_name().to_string_lossy().into_owned())
                .map_err(io_err(dir))
        })
        .collect::<Result<Vec<_>, _>>()?;
    names.sort();
    Ok(names)
}

// ---------------------------------------------------------------------------
// Model store
// ---------------------------------------------------------------------------

/// Local state of a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ModelState {
    Absent,
    /// Some files or `.part` files are on disk.
    Partial {
        downloaded_bytes: u64,
        expected_bytes: Option<u64>,
    },
    /// Every file is there with the expected size. `verified` = checksums
    /// recorded at download time match the catalog (or were rehashed).
    Present {
        verified: bool,
    },
    /// Wrong size or checksum: delete and download again.
    Corrupt {
        reason: String,
    },
}

/// [`ModelState`] plus disk usage, for the "Modèles" screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelLocalStatus {
    pub model_id: String,
    pub state: ModelState,
    pub size_on_disk: u64,
}

/// Models directory (`<models_dir>/<model_id>/...`).
#[derive(Debug, Clone)]
pub struct ModelStore {
    root: PathBuf,
}

impl ModelStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn model_dir(&self, id: &str) -> Result<PathBuf, DownloadError> {
        validate_model_id(id)?;
        Ok(self.root.join(id))
    }

    /// Fast state from sizes and the download manifest (no hashing).
    ///
    /// An archive counts as present once its extraction is recorded in the
    /// manifest and every extracted file is there with its recorded size
    /// (the archive itself is gone); a missing or resized extracted file
    /// makes the model corrupt. A downloaded archive not extracted yet
    /// (cancelled extraction) counts as partial.
    pub fn state(&self, entry: &ModelEntry) -> Result<ModelState, DownloadError> {
        let dir = self.model_dir(&entry.id)?;
        if !dir.is_dir() {
            return Ok(ModelState::Absent);
        }
        let manifest = read_manifest(&dir);
        let mut present = 0usize;
        let mut downloaded = 0u64;
        let mut verified = true;
        for file in &entry.source.files {
            validate_relative_path(&file.path)?;
            let path = dir.join(&file.path);
            let is_archive = ArchiveKind::from_path(&file.path).is_some();
            let recorded = manifest
                .as_ref()
                .and_then(|m| m.files.iter().find(|f| f.path == file.path));
            let check_sha = |verified: &mut bool| match (&file.sha256, recorded) {
                (Some(want), Some(rec)) if !want.eq_ignore_ascii_case(&rec.sha256) => {
                    Err(ModelState::Corrupt {
                        reason: format!("{} : somme SHA-256 différente", file.path),
                    })
                }
                (Some(_), Some(_)) => Ok(()),
                _ => {
                    *verified = false;
                    Ok(())
                }
            };
            let extracted = manifest
                .as_ref()
                .and_then(|m| m.archive(&file.path))
                .filter(|_| is_archive);
            if let Some(archive) = extracted {
                if let Some(want) = file.size_bytes
                    && want != archive.size
                {
                    return Ok(ModelState::Corrupt {
                        reason: format!(
                            "{} : {} octets au lieu de {want}",
                            file.path, archive.size
                        ),
                    });
                }
                if let Err(reason) = archive.check_files(&dir) {
                    return Ok(ModelState::Corrupt { reason });
                }
                if let Err(state) = check_sha(&mut verified) {
                    return Ok(state);
                }
                present += 1;
                downloaded += archive.extracted_bytes;
                continue;
            }
            match fs::metadata(&path) {
                Ok(meta) if meta.is_file() => {
                    if let Some(want) = file.size_bytes
                        && want != meta.len()
                    {
                        return Ok(ModelState::Corrupt {
                            reason: format!(
                                "{} : {} octets au lieu de {want}",
                                file.path,
                                meta.len()
                            ),
                        });
                    }
                    downloaded += meta.len();
                    if is_archive {
                        // Downloaded, not extracted yet.
                        continue;
                    }
                    if let Err(state) = check_sha(&mut verified) {
                        return Ok(state);
                    }
                    present += 1;
                }
                _ => downloaded += bytes_on_disk(&part_path(&path)),
            }
        }
        let all = present == entry.source.files.len() && !entry.source.files.is_empty();
        if all {
            Ok(ModelState::Present { verified })
        } else if downloaded > 0 || present > 0 {
            Ok(ModelState::Partial {
                downloaded_bytes: downloaded,
                expected_bytes: entry.source.files.iter().map(|f| f.size_bytes).sum(),
            })
        } else {
            Ok(ModelState::Absent)
        }
    }

    /// Rehashes every file and compares with the catalog. Slow (reads the
    /// whole model); cancellable.
    ///
    /// For an extracted archive, the archive is gone and its SHA-256 cannot
    /// be checked again: each extracted file is rehashed and compared with
    /// the SHA-256 recorded at extraction time, and `verified` reflects the
    /// catalog check of the archive made at download time.
    pub fn verify(
        &self,
        entry: &ModelEntry,
        cancel: &CancelToken,
    ) -> Result<ModelState, DownloadError> {
        let state = self.state(entry)?;
        if !matches!(state, ModelState::Present { .. }) {
            return Ok(state);
        }
        let dir = self.model_dir(&entry.id)?;
        let manifest = read_manifest(&dir);
        let mut all_known = true;
        for file in &entry.source.files {
            let extracted = manifest
                .as_ref()
                .and_then(|m| m.archive(&file.path))
                .filter(|_| ArchiveKind::from_path(&file.path).is_some());
            if let Some(archive) = extracted {
                for f in &archive.files {
                    let actual = sha256_file(&dir.join(&f.path), cancel)?;
                    if !f.sha256.eq_ignore_ascii_case(&actual) {
                        return Ok(ModelState::Corrupt {
                            reason: format!(
                                "{} : somme SHA-256 différente de celle relevée à l'extraction",
                                f.path
                            ),
                        });
                    }
                }
                all_known &= file.sha256.is_some();
                continue;
            }
            let Some(want) = &file.sha256 else {
                all_known = false;
                continue;
            };
            let actual = sha256_file(&dir.join(&file.path), cancel)?;
            if !want.eq_ignore_ascii_case(&actual) {
                return Ok(ModelState::Corrupt {
                    reason: format!("{} : somme SHA-256 différente", file.path),
                });
            }
        }
        Ok(ModelState::Present {
            verified: all_known,
        })
    }

    /// Bytes used by the model directory (files, `.part` and manifest).
    pub fn size_on_disk(&self, id: &str) -> Result<u64, DownloadError> {
        Ok(dir_size(&self.model_dir(id)?))
    }

    /// State and size of every catalog model.
    pub fn statuses(&self, catalog: &Catalog) -> Vec<ModelLocalStatus> {
        catalog
            .models
            .iter()
            .map(|m| ModelLocalStatus {
                model_id: m.id.clone(),
                state: self.state(m).unwrap_or_else(|e| ModelState::Corrupt {
                    reason: e.to_string(),
                }),
                size_on_disk: self.size_on_disk(&m.id).unwrap_or(0),
            })
            .collect()
    }

    /// Deletes the model directory (files, `.part`, manifest).
    pub fn delete(&self, id: &str) -> Result<(), DownloadError> {
        let dir = self.model_dir(id)?;
        match fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(DownloadError::Io {
                path: dir,
                source: e,
            }),
        }
    }

    /// Removes `.part` / `.incomplete` files that no catalog file can resume:
    /// every `.incomplete`, and `.part` files of unknown files (old revision)
    /// or of models absent from the catalog. Returns the deleted paths.
    pub fn clean_orphans(&self, catalog: &Catalog) -> Result<Vec<PathBuf>, DownloadError> {
        let mut removed = Vec::new();
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Ok(removed);
        };
        for dir in entries.flatten() {
            let path = dir.path();
            if !path.is_dir() {
                continue;
            }
            let name = dir.file_name().to_string_lossy().into_owned();
            let keep = catalog.get(&name).map(expected_paths).unwrap_or_default();
            let extracted: BTreeSet<String> = read_manifest(&path)
                .map(|m| m.archives.iter().flat_map(ManifestArchive::roots).collect())
                .unwrap_or_default();
            removed.extend(clean_orphans_in(&path, &keep, &extracted, false)?);
        }
        Ok(removed)
    }
}

fn expected_paths(entry: &ModelEntry) -> Vec<PathBuf> {
    entry
        .source
        .files
        .iter()
        .map(|f| PathBuf::from(&f.path))
        .collect()
}

/// Removes temp files under `dir` except the `.part` of `keep` (relative
/// paths). Extracted content (top-level names in `extracted`) is left
/// untouched. Staging directories of interrupted extractions are removed
/// when `staging` is set (only by the download of that model, so that a
/// running extraction is never disturbed), skipped otherwise.
fn clean_orphans_in(
    dir: &Path,
    keep: &[PathBuf],
    extracted: &BTreeSet<String>,
    staging: bool,
) -> Result<Vec<PathBuf>, DownloadError> {
    let keep_parts: Vec<PathBuf> = keep.iter().map(|p| part_path(&dir.join(p))).collect();
    let mut removed = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        let top = current == dir;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if top && extracted.contains(&name) {
                continue;
            }
            if kind.is_dir() {
                if top && name.starts_with(EXTRACT_STAGING_PREFIX) {
                    if staging {
                        fs::remove_dir_all(&path).map_err(io_err(&path))?;
                        removed.push(path);
                    }
                    continue;
                }
                stack.push(path);
                continue;
            }
            let orphan = name.ends_with(INCOMPLETE_SUFFIX)
                || (name.ends_with(PART_SUFFIX) && !keep_parts.contains(&path));
            if orphan {
                fs::remove_file(&path).map_err(io_err(&path))?;
                removed.push(path);
            }
        }
    }
    Ok(removed)
}

fn read_manifest(dir: &Path) -> Option<ModelManifest> {
    let text = fs::read_to_string(dir.join(MODEL_MANIFEST)).ok()?;
    serde_json::from_str(&text).ok()
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// SHA-256 (lower-case hex) of a file, streamed.
pub fn sha256_file(path: &Path, cancel: &CancelToken) -> Result<String, DownloadError> {
    let mut file = File::open(path).map_err(io_err(path))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; BUFFER_SIZE];
    loop {
        checked(cancel)?;
        let n = file.read(&mut buf).map_err(io_err(path))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

/// SHA-256 (lower-case hex) of bytes.
pub fn sha256_bytes(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Finds the SHA-256 of `asset` in a checksum file. Accepts `sha256sum`
/// output (`<hash>  <name>`), BSD style (`SHA256 (name) = <hash>`) and the
/// PowerShell `Get-FileHash` table; a file holding a single hash matches any
/// asset.
pub fn parse_checksum_file(text: &str, asset: &str) -> Option<String> {
    fn hash_in(line: &str) -> Option<String> {
        line.split(|c: char| c.is_whitespace() || c == '=' || c == '*')
            .find(|t| t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase)
    }
    let names_asset = |line: &str| {
        line.split(|c: char| c.is_whitespace() || c == '*' || c == '(' || c == ')')
            .any(|t| t == asset || t.rsplit(['/', '\\']).next() == Some(asset))
    };
    if let Some(hash) = text.lines().filter(|l| names_asset(l)).find_map(hash_in) {
        return Some(hash);
    }
    let all: Vec<String> = text.lines().filter_map(hash_in).collect();
    match all.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    }
}

/// `<dest>.part`.
pub fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_owned();
    name.push(PART_SUFFIX);
    PathBuf::from(name)
}

fn bytes_on_disk(path: &Path) -> u64 {
    fs::metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .map_or(0, |m| m.len())
}

fn dir_size(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(entry.path()),
                Ok(t) if t.is_file() => total += entry.metadata().map_or(0, |m| m.len()),
                _ => {}
            }
        }
    }
    total
}

/// Free space of the disk holding `path` (deepest matching mount point).
pub fn available_space(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|p| p.exists())?;
    let target = std::path::absolute(existing).ok()?;
    let target = normalized(&target);
    let disks = sysinfo::Disks::new_with_refreshed_list_specifics(
        sysinfo::DiskRefreshKind::nothing().with_storage(),
    )
    .ok()?;
    disks
        .iter()
        .filter(|d| Path::new(&target).starts_with(Path::new(&normalized(d.mount_point()))))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space())
}

fn normalized(path: &Path) -> String {
    let s = path.to_string_lossy();
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.into_owned()
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), DownloadError> {
    let tmp = part_path(path);
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| io_err(path)(io::Error::other(e.to_string())))?;
    fs::write(&tmp, text).map_err(io_err(&tmp))?;
    fs::rename(&tmp, path).map_err(io_err(path))
}

/// Same rule as the catalog schema: `^[a-z0-9][a-z0-9._-]*$`, no `..`.
fn validate_model_id(id: &str) -> Result<(), DownloadError> {
    let ok = id
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
        && !id.contains("..");
    if ok {
        Ok(())
    } else {
        Err(DownloadError::InvalidPath(id.to_owned()))
    }
}

/// Relative, forward-slash path without `..`, drive or root.
fn validate_relative_path(path: &str) -> Result<(), DownloadError> {
    let bad = path.is_empty()
        || path.contains('\\')
        || path.contains(':')
        || path.chars().any(char::is_control)
        || path.split('/').any(|s| !is_safe_segment(s))
        || Path::new(path)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)));
    if bad {
        Err(DownloadError::InvalidPath(path.to_owned()))
    } else {
        Ok(())
    }
}

fn is_safe_segment(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".."
}

/// Percent-encodes a path, keeping `/` and RFC 3986 unreserved characters.
fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Resolves a `Location` header against the current URL.
fn resolve_location(current: &str, location: &str) -> Result<String, DownloadError> {
    let location = location.trim();
    let lower = location.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Ok(location.to_owned());
    }
    let uri: Uri = current
        .parse()
        .map_err(|_| DownloadError::InvalidUrl(current.to_owned()))?;
    let scheme = uri.scheme_str().unwrap_or("https");
    let authority = uri
        .authority()
        .ok_or_else(|| DownloadError::InvalidUrl(current.to_owned()))?;
    if let Some(rest) = location.strip_prefix("//") {
        return Ok(format!("{scheme}://{rest}"));
    }
    if location.starts_with('/') {
        return Ok(format!("{scheme}://{authority}{location}"));
    }
    let dir = uri.path().rsplit_once('/').map_or("", |(d, _)| d);
    Ok(format!("{scheme}://{authority}{dir}/{location}"))
}

/// `bytes <start>-<end>/<total|*>` → `(start, total)`.
fn parse_content_range(value: &str) -> Option<(u64, Option<u64>)> {
    let rest = value.trim().strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let (start, _end) = range.split_once('-')?;
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse().ok()?),
    };
    Some((start.trim().parse().ok()?, total))
}

/// `bytes */<total>` (416 response) → total.
fn parse_unsatisfied_range(value: &str) -> Option<u64> {
    value
        .trim()
        .strip_prefix("bytes")?
        .trim_start()
        .strip_prefix("*/")?
        .trim()
        .parse()
        .ok()
}

// ---------------------------------------------------------------------------
// Local test server
// ---------------------------------------------------------------------------

#[cfg(any(test, feature = "testing"))]
pub mod testing {
    //! Minimal HTTP/1.1 file server on 127.0.0.1 for download tests: `Range`
    //! support, redirects, status codes, connections cut after N bytes,
    //! throttling. Never reaches the Internet.

    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    /// What the server answers for a path.
    #[derive(Debug, Clone)]
    pub enum Route {
        File {
            body: Vec<u8>,
            /// Close the connection after this many body bytes, for the
            /// first `cut_times` requests.
            cut_after: Option<usize>,
            cut_times: usize,
            /// Answer 200 with the whole body even when a Range is asked.
            ignore_range: bool,
            /// Pause between 16 KiB chunks.
            throttle: Option<Duration>,
        },
        Redirect(String),
        Status(u16),
    }

    impl Route {
        pub fn file(body: impl Into<Vec<u8>>) -> Self {
            Route::File {
                body: body.into(),
                cut_after: None,
                cut_times: 0,
                ignore_range: false,
                throttle: None,
            }
        }
    }

    /// One request seen by the server.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Seen {
        pub path: String,
        pub range: Option<String>,
        pub authorization: Option<String>,
    }

    #[derive(Default)]
    struct Shared {
        routes: HashMap<String, Route>,
        served: HashMap<String, usize>,
        seen: Vec<Seen>,
    }

    /// The server lives as long as the process (tests are short-lived).
    #[derive(Clone)]
    pub struct FileServer {
        base: String,
        shared: Arc<Mutex<Shared>>,
    }

    impl FileServer {
        pub fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1");
            let base = format!("http://{}", listener.local_addr().expect("local addr"));
            let shared = Arc::new(Mutex::new(Shared::default()));
            let accept_shared = Arc::clone(&shared);
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let shared = Arc::clone(&accept_shared);
                    thread::spawn(move || {
                        let _ = handle(stream, &shared);
                    });
                }
            });
            Self { base, shared }
        }

        /// `http://127.0.0.1:<port>`.
        pub fn base(&self) -> &str {
            &self.base
        }

        pub fn url(&self, path: &str) -> String {
            format!("{}{path}", self.base)
        }

        pub fn route(&self, path: &str, route: Route) {
            self.lock().routes.insert(path.to_owned(), route);
        }

        pub fn seen(&self) -> Vec<Seen> {
            self.lock().seen.clone()
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
            self.shared.lock().unwrap_or_else(|e| e.into_inner())
        }
    }

    fn handle(stream: TcpStream, shared: &Mutex<Shared>) -> std::io::Result<()> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut request_line = String::new();
        reader.read_line(&mut request_line)?;
        let path = request_line
            .split_whitespace()
            .nth(1)
            .unwrap_or("/")
            .to_owned();
        let mut range = None;
        let mut authorization = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                let value = value.trim().to_owned();
                match name.trim().to_ascii_lowercase().as_str() {
                    "range" => range = Some(value),
                    "authorization" => authorization = Some(value),
                    _ => {}
                }
            }
        }
        let (route, served) = {
            let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
            s.seen.push(Seen {
                path: path.clone(),
                range: range.clone(),
                authorization,
            });
            let served = *s
                .served
                .entry(path.clone())
                .and_modify(|n| *n += 1)
                .or_insert(1);
            (s.routes.get(&path).cloned(), served)
        };
        let mut out = stream;
        match route {
            None => write_status(&mut out, 404),
            Some(Route::Status(code)) => write_status(&mut out, code),
            Some(Route::Redirect(location)) => write!(
                out,
                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ),
            Some(Route::File {
                body,
                cut_after,
                cut_times,
                ignore_range,
                throttle,
            }) => {
                let total = body.len();
                let start = range
                    .as_deref()
                    .filter(|_| !ignore_range)
                    .and_then(|r| r.strip_prefix("bytes="))
                    .and_then(|r| r.strip_suffix('-'))
                    .and_then(|s| s.parse::<usize>().ok());
                let (status, start) = match start {
                    Some(s) if s >= total => {
                        return write!(
                            out,
                            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                    }
                    Some(s) => (206, s),
                    None => (200, 0),
                };
                let slice = &body[start..];
                let mut head = format!(
                    "HTTP/1.1 {status} {}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n",
                    if status == 206 {
                        "Partial Content"
                    } else {
                        "OK"
                    },
                    slice.len()
                );
                if status == 206 {
                    head.push_str(&format!(
                        "Content-Range: bytes {start}-{}/{total}\r\n",
                        total - 1
                    ));
                }
                head.push_str("\r\n");
                out.write_all(head.as_bytes())?;
                let limit = match cut_after {
                    Some(n) if served <= cut_times => n.min(slice.len()),
                    _ => slice.len(),
                };
                for chunk in slice[..limit].chunks(16 * 1024) {
                    out.write_all(chunk)?;
                    if let Some(d) = throttle {
                        out.flush()?;
                        thread::sleep(d);
                    }
                }
                out.flush()?;
                if limit < slice.len() {
                    // Abrupt close: the client sees a truncated body.
                    let _ = out.shutdown(std::net::Shutdown::Both);
                }
                Ok(())
            }
        }
    }

    fn write_status(out: &mut TcpStream, code: u16) -> std::io::Result<()> {
        write!(
            out,
            "HTTP/1.1 {code} Status\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_hosts() {
        let p = HostPolicy::official();
        for ok in [
            "https://huggingface.co/a/b/resolve/main/x.bin",
            "https://cdn-lfs.huggingface.co/x",
            "https://cdn-lfs-us-1.huggingface.co/x",
            "https://cdn-lfs.hf.co/x",
            "https://cas-bridge.xethub.hf.co/x?sig=1",
            "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/latest/ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip",
            "https://objects.githubusercontent.com/x",
            "https://release-assets.githubusercontent.com/x",
            "https://raw.githubusercontent.com/snakers4/silero-vad/v6.3/src/silero_vad/data/silero_vad.onnx",
        ] {
            assert!(p.check(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://huggingface.co/x",
            "https://evil.com/x",
            "https://huggingface.co.evil.com/x",
            "https://evilhf.co/x",
            "http://raw.githubusercontent.com/x",
            "https://gist.githubusercontent.com/x",
            "https://api.huggingface.co/x",
            "https://user@huggingface.co/x",
            "ftp://github.com/x",
            "https://127.0.0.1:8080/x",
            "not a url",
        ] {
            assert!(p.check(bad).is_err(), "{bad}");
        }
    }

    /// Every file of the shipped catalog must be downloadable under the
    /// official policy (regression: Silero VAD lives on
    /// `raw.githubusercontent.com`, which was refused at first).
    #[test]
    fn shipped_catalog_urls_are_allowed() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/catalog.json");
        let catalog = crate::catalog::Catalog::load(path).expect("catalog loads");
        let downloader = Downloader::new(DownloaderConfig::default());
        let policy = HostPolicy::official();
        let mut checked = 0;
        for entry in &catalog.models {
            if entry.source.hf_repo.is_none() && entry.source.url.is_none() {
                continue;
            }
            for file in &entry.source.files {
                let url = downloader.file_url(entry, file).expect("file url");
                policy
                    .check(&url)
                    .unwrap_or_else(|e| panic!("{}: {e}", entry.id));
                checked += 1;
            }
        }
        assert!(checked > 0);
    }

    #[test]
    fn injected_origin_is_exact() {
        let p = HostPolicy::none()
            .allow_origin("http://127.0.0.1:4000")
            .unwrap();
        assert!(p.check("http://127.0.0.1:4000/a").is_ok());
        assert!(p.check("http://127.0.0.1:4001/a").is_err());
        assert!(p.check("https://127.0.0.1:4000/a").is_err());
        assert!(p.check("https://huggingface.co/a").is_err());
    }

    #[test]
    fn paths_and_ids_are_validated() {
        for ok in ["model.gguf", "onnx/encoder.onnx", "a b+c.bin"] {
            assert!(validate_relative_path(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "../x",
            "a/../../x",
            "/etc/passwd",
            "C:/x",
            "a\\b",
            "a//b",
            "./x",
        ] {
            assert!(validate_relative_path(bad).is_err(), "{bad}");
        }
        assert!(validate_model_id("qwen3.5-4b-q4_k_m").is_ok());
        for bad in ["", "..", "a..b", "A", "a/b", "-x"] {
            assert!(validate_model_id(bad).is_err(), "{bad}");
        }
        assert_eq!(encode_path("dir/a b+c.bin"), "dir/a%20b%2Bc.bin");
    }

    #[test]
    fn content_range_parsing() {
        assert_eq!(
            parse_content_range("bytes 10-99/100"),
            Some((10, Some(100)))
        );
        assert_eq!(parse_content_range("bytes 10-99/*"), Some((10, None)));
        assert_eq!(parse_content_range("items 1-2/3"), None);
        assert_eq!(parse_unsatisfied_range("bytes */100"), Some(100));
    }

    #[test]
    fn location_resolution() {
        let cur = "https://huggingface.co/org/repo/resolve/main/f.bin";
        assert_eq!(
            resolve_location(cur, "https://cdn-lfs.hf.co/x?y=1").unwrap(),
            "https://cdn-lfs.hf.co/x?y=1"
        );
        assert_eq!(
            resolve_location(cur, "/api/resolve-cache/x").unwrap(),
            "https://huggingface.co/api/resolve-cache/x"
        );
        assert_eq!(
            resolve_location(cur, "//cdn-lfs.hf.co/z").unwrap(),
            "https://cdn-lfs.hf.co/z"
        );
        assert_eq!(
            resolve_location(cur, "g.bin").unwrap(),
            "https://huggingface.co/org/repo/resolve/main/g.bin"
        );
    }

    #[test]
    fn checksum_files() {
        let h = "a".repeat(64);
        let other = "b".repeat(64);
        let gnu = format!("{other}  ffmpeg\n{h}  ffmpeg.exe\n");
        assert_eq!(parse_checksum_file(&gnu, "ffmpeg.exe"), Some(h.clone()));
        assert_eq!(parse_checksum_file(&gnu, "ffmpeg"), Some(other.clone()));
        let star = format!("{h} *ffmpeg.zip\n");
        assert_eq!(parse_checksum_file(&star, "ffmpeg.zip"), Some(h.clone()));
        let bsd = format!("SHA256 (tool.zip) = {h}\n");
        assert_eq!(parse_checksum_file(&bsd, "tool.zip"), Some(h.clone()));
        let ps = format!(
            "\nAlgorithm       Hash        Path\n---------       ----        ----\nSHA256          {}       D:\\a\\tool\\target\\release\\tool.zip\n",
            h.to_uppercase()
        );
        assert_eq!(parse_checksum_file(&ps, "tool.zip"), Some(h.clone()));
        let single = format!("{h}\n");
        assert_eq!(parse_checksum_file(&single, "whatever"), Some(h.clone()));
        assert_eq!(parse_checksum_file(&gnu, "missing.exe"), None);
    }

    #[test]
    fn sha256_of_known_vector() {
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn progress_fraction() {
        let mut p = Progress {
            file: String::new(),
            file_index: 0,
            file_count: 1,
            file_downloaded: 5,
            file_total: Some(10),
            downloaded: 5,
            total: Some(10),
            bytes_per_sec: 0.0,
            phase: ProgressPhase::Download,
            extracted_bytes: 0,
        };
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(json["phase"], "download");
        assert_eq!(json["extracted_bytes"], 0);
        assert_eq!(p.fraction(), Some(0.5));
        p.total = None;
        assert_eq!(p.fraction(), None);
    }
}
