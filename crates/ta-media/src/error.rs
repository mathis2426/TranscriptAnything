use std::path::PathBuf;

use ta_models::download::DownloadError;

use crate::sidecar::SidecarKind;

/// Errors of the media layer (sidecars, extraction, YouTube).
#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("URL refusée : {0}")]
    InvalidUrl(String),
    #[error("no official {kind} build for this platform ({platform})")]
    UnsupportedPlatform { kind: SidecarKind, platform: String },
    #[error("{0} is not installed")]
    SidecarMissing(SidecarKind),
    #[error("no checksum published for {asset} in {url}")]
    ChecksumUnavailable { asset: String, url: String },
    #[error(transparent)]
    Download(#[from] DownloadError),
    #[error("invalid archive {path}: {message}")]
    Archive { path: PathBuf, message: String },
    #[error("cannot start {program}: {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{program} failed (exit code {code:?}): {stderr_tail}")]
    ProcessFailed {
        program: String,
        code: Option<i32>,
        stderr_tail: String,
    },
    #[error("unexpected output: {0}")]
    Parse(String),
    #[error("cancelled")]
    Cancelled,
    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl MediaError {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> MediaError {
        let path = path.into();
        move |source| MediaError::Io { path, source }
    }
}

impl From<MediaError> for ta_core::Error {
    fn from(e: MediaError) -> Self {
        match e {
            MediaError::Cancelled | MediaError::Download(DownloadError::Cancelled) => {
                ta_core::Error::Cancelled
            }
            MediaError::Io { source, .. } => ta_core::Error::Io(source),
            other => ta_core::Error::Audio(other.to_string()),
        }
    }
}
