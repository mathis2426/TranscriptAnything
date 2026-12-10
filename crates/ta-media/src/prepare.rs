//! « Un fichier audio ou vidéo »: a local audio or video file → a 16 kHz
//! mono WAV ready for the batch transcription, installing first the ffmpeg
//! sidecar when it is missing (on the user's request: the job starts from a
//! click).
//!
//! Steps, reported through [`PrepareEvent`]: ffmpeg downloaded
//! ([`PrepareEvent::Tool`]), conversion ([`PrepareEvent::Extract`]).
//! Everything is cancellable with the [`CancelToken`].

use std::path::{Path, PathBuf};

use serde::Serialize;
use ta_models::download::{CancelToken, Progress};

use crate::error::MediaError;
use crate::ffmpeg::FfmpegProgress;
use crate::sidecar::{SidecarKind, SidecarManager};

/// Sidecars decoding a local file.
pub const NEEDED_SIDECARS: &[SidecarKind] = &[SidecarKind::Ffmpeg];

/// Sidecars that are neither installed by the app nor found on the system:
/// they will be downloaded.
pub fn missing_sidecars(manager: &SidecarManager) -> Vec<SidecarKind> {
    NEEDED_SIDECARS
        .iter()
        .copied()
        .filter(|k| manager.locate(*k).is_none())
        .collect()
}

/// Progress of [`prepare_audio`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum PrepareEvent {
    /// Download of a missing tool (`index` among `count` tools to fetch).
    Tool {
        kind: SidecarKind,
        index: usize,
        count: usize,
        progress: Progress,
    },
    /// Conversion to 16 kHz mono.
    Extract(FfmpegProgress),
}

/// Result of [`prepare_audio`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PreparedAudio {
    /// The 16 kHz mono WAV (inside the work directory: the caller deletes it).
    pub wav: PathBuf,
    /// Duration reported by ffmpeg.
    pub duration_s: Option<f64>,
    /// File name without extension.
    pub title: String,
}

/// Name of the WAV written in the work directory.
pub const PREPARED_WAV: &str = "audio-16k.wav";

/// Installs the missing ffmpeg if needed, then produces the 16 kHz mono WAV
/// of `input` in `work_dir`.
pub fn prepare_audio(
    manager: &SidecarManager,
    input: &Path,
    work_dir: &Path,
    on_event: &mut dyn FnMut(PrepareEvent),
    cancel: &CancelToken,
) -> Result<PreparedAudio, MediaError> {
    // Checked before anything is downloaded.
    if !input.is_file() {
        return Err(MediaError::Io {
            path: input.to_path_buf(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "file not found"),
        });
    }
    let missing = missing_sidecars(manager);
    for (index, kind) in missing.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        manager.install(
            *kind,
            &mut |p| {
                on_event(PrepareEvent::Tool {
                    kind: *kind,
                    index,
                    count: missing.len(),
                    progress: p.clone(),
                })
            },
            cancel,
        )?;
    }
    if cancel.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    let ffmpeg = manager.ffmpeg()?;
    let wav = work_dir.join(PREPARED_WAV);
    let audio = ffmpeg.extract_wav16k(
        input,
        &wav,
        None,
        &mut |p| on_event(PrepareEvent::Extract(p.clone())),
        cancel,
    )?;
    Ok(PreparedAudio {
        wav: audio.wav,
        duration_s: audio.duration_s,
        title: file_title(input),
    })
}

/// File name without its extension (« réunion.mp4 » → « réunion »).
pub fn file_title(path: &Path) -> String {
    path.file_stem()
        .or_else(|| path.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(
            file_title(Path::new("/x/réunion d'équipe.mp4")),
            "réunion d'équipe"
        );
        assert_eq!(file_title(Path::new("son")), "son");
    }
}
