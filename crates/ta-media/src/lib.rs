//! Media sidecars and audio extraction (lot 2.2, spike S6).
//!
//! - [`sidecar`]: yt-dlp, ffmpeg (LGPL build) and Deno downloaded on demand
//!   (ADR-010) through the `ta-models` downloader (host allow-list, resume,
//!   SHA-256), versions recorded, yt-dlp updated independently of the app.
//! - [`ffmpeg`]: any local audio / video file → WAV 16 kHz mono, with
//!   progress and cancellation.
//! - [`youtube`]: URL validation, metadata (`yt-dlp -J`), existing subtitles,
//!   audio download then conversion; [`youtube::YOUTUBE_TOS_WARNING_FR`] for
//!   the UI.
//! - [`prepare`]: « Un fichier ou une vidéo » — a file or a URL → the 16 kHz
//!   WAV of the batch transcription, missing sidecars installed first; or,
//!   for a URL, the existing subtitles only ([`prepare::prepare_subtitles`]).
//! - [`captions`]: which subtitle track to take, WebVTT / SubRip parsing
//!   (YouTube rolling captions deduplicated) and transcript segments.
//!
//! Sidecars run without a shell, without a console window on Windows, and
//! are killed with their whole process tree on cancellation. Network access
//! happens only for downloads the user asked for (CLAUDE.md).

pub mod captions;
pub mod error;
pub mod ffmpeg;
pub mod frames;
pub mod prepare;
mod process;
pub mod sidecar;
pub mod youtube;

pub use captions::{CaptionLine, MergeOptions, SubtitleChoice, choose_subtitles};
pub use error::MediaError;
pub use ffmpeg::{ExtractedAudio, Ffmpeg, FfmpegProgress, TARGET_SAMPLE_RATE};
pub use prepare::{
    MediaInput, PrepareEvent, PreparedAudio, SUBTITLE_SIDECARS, SubtitleFetch, SubtitleTrack,
    missing_sidecars, missing_subtitle_sidecars, prepare_audio, prepare_audio_with,
    prepare_subtitles,
};
pub use process::Stream;
pub use sidecar::{
    Packaging, SidecarKind, SidecarManager, SidecarRecord, SidecarSource, SidecarStatus,
};
pub use ta_models::download::{CancelToken, Progress as DownloadFileProgress};
pub use youtube::{
    AudioRequest, DownloadProgress, MediaProgress, SubtitleFile, SubtitleRequest, VideoInfo,
    YOUTUBE_TOS_WARNING_FR, YoutubeAudio, YtDlp, YtDlpOptions, fetch_audio_16k,
    validate_youtube_url,
};
