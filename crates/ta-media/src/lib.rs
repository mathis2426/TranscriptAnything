//! Media sidecars and audio extraction (lot 2.2, spike S6).
//!
//! - [`sidecar`]: the ffmpeg sidecar (LGPL build) downloaded on demand
//!   (ADR-010) through the `ta-models` downloader (host allow-list, resume,
//!   SHA-256), version recorded.
//! - [`ffmpeg`]: any local audio / video file → WAV 16 kHz mono, with
//!   progress and cancellation.
//! - [`prepare`]: « Un fichier audio ou vidéo » — a local file → the 16 kHz
//!   WAV of the batch transcription, ffmpeg installed first if missing.
//!
//! Sidecars run without a shell, without a console window on Windows, and
//! are killed with their whole process tree on cancellation. Network access
//! happens only for the ffmpeg download the user asked for (CLAUDE.md).

pub mod error;
pub mod ffmpeg;
pub mod prepare;
mod process;
pub mod sidecar;

pub use error::MediaError;
pub use ffmpeg::{ExtractedAudio, Ffmpeg, FfmpegProgress, TARGET_SAMPLE_RATE};
pub use prepare::{NEEDED_SIDECARS, PrepareEvent, PreparedAudio, missing_sidecars, prepare_audio};
pub use process::Stream;
pub use sidecar::{
    Packaging, SidecarKind, SidecarManager, SidecarRecord, SidecarSource, SidecarStatus,
};
pub use ta_models::download::{CancelToken, Progress as DownloadFileProgress};
