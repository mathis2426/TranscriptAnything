//! « Un fichier ou une vidéo »: any input the user gives (a local audio or
//! video file, or a YouTube URL) → a 16 kHz mono WAV ready for the batch
//! transcription, installing first the sidecars the input needs (on the
//! user's request: the job starts from a click).
//!
//! Steps, reported through [`PrepareEvent`]: missing tools downloaded
//! ([`PrepareEvent::Tool`]), video metadata and audio download (URL only,
//! [`PrepareEvent::Video`]), conversion ([`PrepareEvent::Extract`]).
//! Everything is cancellable with the [`CancelToken`].
//!
//! For a URL, [`prepare_subtitles`] is the shortcut: metadata, then only
//! the subtitle file of the best track ([`crate::captions`]), no audio.

use std::path::{Path, PathBuf};

use serde::Serialize;
use ta_core::transcript::Chapter;
use ta_models::download::{CancelToken, Progress};

use crate::captions::{self, CaptionLine, SubtitleChoice};
use crate::error::MediaError;
use crate::ffmpeg::FfmpegProgress;
use crate::sidecar::{SidecarKind, SidecarManager};
use crate::youtube::{DownloadProgress, SubtitleRequest, VideoInfo, validate_youtube_url};

/// What the user asked to transcribe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaInput {
    /// A local audio or video file.
    File(PathBuf),
    /// A YouTube URL (checked by [`validate_youtube_url`]).
    Youtube(String),
}

impl MediaInput {
    /// Sidecars this input needs.
    pub fn needed_sidecars(&self) -> &'static [SidecarKind] {
        match self {
            MediaInput::File(_) => &[SidecarKind::Ffmpeg],
            // yt-dlp needs a JavaScript runtime (Deno) for YouTube.
            MediaInput::Youtube(_) => &[SidecarKind::YtDlp, SidecarKind::Ffmpeg, SidecarKind::Deno],
        }
    }
}

/// Sidecars of `input` that are neither installed by the app nor found on
/// the system: they will be downloaded.
pub fn missing_sidecars(manager: &SidecarManager, input: &MediaInput) -> Vec<SidecarKind> {
    input
        .needed_sidecars()
        .iter()
        .copied()
        .filter(|k| manager.locate(*k).is_none())
        .collect()
}

/// Progress of [`prepare_audio`] and [`prepare_subtitles`].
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
    /// Video metadata read (URL only).
    Metadata {
        title: String,
        duration_s: Option<f64>,
    },
    /// The subtitle track being downloaded instead of the audio
    /// ([`prepare_subtitles`]).
    Subtitles { lang: String, automatic: bool },
    /// Audio stream download (URL only).
    Video(DownloadProgress),
    /// Conversion to 16 kHz mono.
    Extract(FfmpegProgress),
}

/// Result of [`prepare_audio`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PreparedAudio {
    /// The 16 kHz mono WAV (inside the work directory: the caller deletes it).
    pub wav: PathBuf,
    /// Duration reported by ffmpeg or by YouTube.
    pub duration_s: Option<f64>,
    /// File name without extension, or video title.
    pub title: String,
    /// Metadata of the video (URL only).
    pub info: Option<VideoInfo>,
}

impl PreparedAudio {
    /// Chapters of the video, in the transcript format.
    pub fn chapters(&self) -> Vec<Chapter> {
        chapters_of(self.info.as_ref())
    }
}

fn chapters_of(info: Option<&VideoInfo>) -> Vec<Chapter> {
    info.iter()
        .flat_map(|i| &i.chapters)
        .map(|c| Chapter {
            title: c.title.clone(),
            t0: c.start_s,
            t1: c.end_s,
        })
        .collect()
}

/// Name of the WAV written in the work directory.
pub const PREPARED_WAV: &str = "audio-16k.wav";

/// Installs the `missing` sidecars, reporting [`PrepareEvent::Tool`].
fn install_missing(
    manager: &SidecarManager,
    missing: &[SidecarKind],
    on_event: &mut dyn FnMut(PrepareEvent),
    cancel: &CancelToken,
) -> Result<(), MediaError> {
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
    Ok(())
}

/// Installs the missing sidecars of `input`, then produces its 16 kHz mono
/// WAV in `work_dir`.
pub fn prepare_audio(
    manager: &SidecarManager,
    input: &MediaInput,
    work_dir: &Path,
    on_event: &mut dyn FnMut(PrepareEvent),
    cancel: &CancelToken,
) -> Result<PreparedAudio, MediaError> {
    prepare_audio_with(manager, input, work_dir, None, on_event, cancel)
}

/// [`prepare_audio`] for a video whose metadata is already known (`known`,
/// from [`prepare_subtitles`]): `yt-dlp -J` is not run a second time.
pub fn prepare_audio_with(
    manager: &SidecarManager,
    input: &MediaInput,
    work_dir: &Path,
    known: Option<VideoInfo>,
    on_event: &mut dyn FnMut(PrepareEvent),
    cancel: &CancelToken,
) -> Result<PreparedAudio, MediaError> {
    // Checked before anything is downloaded.
    let url = match input {
        MediaInput::Youtube(url) => Some(validate_youtube_url(url)?),
        MediaInput::File(path) if !path.is_file() => {
            return Err(MediaError::Io {
                path: path.clone(),
                source: std::io::Error::new(std::io::ErrorKind::NotFound, "file not found"),
            });
        }
        MediaInput::File(_) => None,
    };
    install_missing(manager, &missing_sidecars(manager, input), on_event, cancel)?;
    let ffmpeg = manager.ffmpeg()?;
    let wav = work_dir.join(PREPARED_WAV);
    match (input, url) {
        (MediaInput::Youtube(_), Some(url)) => {
            // Same steps as `fetch_audio_16k`, with the title reported as
            // soon as it is known.
            let ytdlp = manager.ytdlp()?;
            let info = match known {
                Some(info) => info,
                None => ytdlp.metadata(&url, cancel)?,
            };
            if info.is_live {
                return Err(MediaError::InvalidUrl(
                    "les directs en cours ne sont pas pris en charge".into(),
                ));
            }
            on_event(PrepareEvent::Metadata {
                title: info.title.clone(),
                duration_s: info.duration_s,
            });
            let download_dir = work_dir.join("download");
            let source = ytdlp.download_audio(
                &url,
                &download_dir,
                &mut |p| on_event(PrepareEvent::Video(p.clone())),
                cancel,
            )?;
            let audio = ffmpeg.extract_wav16k(
                &source,
                &wav,
                info.duration_s,
                &mut |p| on_event(PrepareEvent::Extract(p.clone())),
                cancel,
            );
            let _ = std::fs::remove_file(&source);
            let _ = std::fs::remove_dir(&download_dir);
            let audio = audio?;
            Ok(PreparedAudio {
                wav: audio.wav,
                duration_s: audio.duration_s.or(info.duration_s),
                title: info.title.clone(),
                info: Some(info),
            })
        }
        (MediaInput::File(path), _) => {
            let audio = ffmpeg.extract_wav16k(
                path,
                &wav,
                None,
                &mut |p| on_event(PrepareEvent::Extract(p.clone())),
                cancel,
            )?;
            Ok(PreparedAudio {
                wav: audio.wav,
                duration_s: audio.duration_s,
                title: file_title(path),
                info: None,
            })
        }
        (MediaInput::Youtube(_), None) => unreachable!("URL validated above"),
    }
}

/// Sidecars [`prepare_subtitles`] needs: yt-dlp and its JavaScript runtime
/// (no ffmpeg: the subtitle file is used as published).
pub const SUBTITLE_SIDECARS: &[SidecarKind] = &[SidecarKind::YtDlp, SidecarKind::Deno];

/// Sidecars of [`SUBTITLE_SIDECARS`] that will be downloaded.
pub fn missing_subtitle_sidecars(manager: &SidecarManager) -> Vec<SidecarKind> {
    SUBTITLE_SIDECARS
        .iter()
        .copied()
        .filter(|k| manager.locate(*k).is_none())
        .collect()
}

/// Subtitles found by [`prepare_subtitles`].
#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleTrack {
    pub choice: SubtitleChoice,
    /// The text, each line once, timed.
    pub lines: Vec<CaptionLine>,
}

/// Result of [`prepare_subtitles`].
#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleFetch {
    /// Metadata of the video (reused for the audio if needed).
    pub info: VideoInfo,
    /// `None`: no usable subtitles, transcribe the audio.
    pub track: Option<SubtitleTrack>,
    /// Why existing subtitles could not be used (download refused,
    /// unreadable file), for a notice. `None` when there were none.
    pub problem: Option<String>,
}

impl SubtitleFetch {
    /// Chapters of the video, in the transcript format.
    pub fn chapters(&self) -> Vec<Chapter> {
        chapters_of(Some(&self.info))
    }
}

/// Largest subtitle file read (a 10-hour video is about 5 MB of WebVTT).
const MAX_SUBTITLE_BYTES: u64 = 32 * 1024 * 1024;

/// Formats [`crate::captions`] reads, best first.
const READABLE_FORMATS: &[&str] = &["vtt", "srt"];

/// Installs yt-dlp and Deno if needed, reads the video metadata, then — if
/// the video has subtitles in one of `langs` or in its own language
/// ([`captions::choose_subtitles`]) — downloads only that subtitle file
/// into `work_dir` and parses it. Neither the video nor its audio is
/// downloaded.
///
/// Errors: invalid URL, tools or metadata unavailable (the audio would fail
/// the same way), cancellation. A refused subtitle download is not an
/// error: [`SubtitleFetch::problem`] says why and `track` is `None`.
pub fn prepare_subtitles(
    manager: &SidecarManager,
    url: &str,
    work_dir: &Path,
    langs: &[String],
    on_event: &mut dyn FnMut(PrepareEvent),
    cancel: &CancelToken,
) -> Result<SubtitleFetch, MediaError> {
    let url = validate_youtube_url(url)?;
    install_missing(
        manager,
        &missing_subtitle_sidecars(manager),
        on_event,
        cancel,
    )?;
    let ytdlp = manager.ytdlp()?;
    let info = ytdlp.metadata(&url, cancel)?;
    if info.is_live {
        return Err(MediaError::InvalidUrl(
            "les directs en cours ne sont pas pris en charge".into(),
        ));
    }
    on_event(PrepareEvent::Metadata {
        title: info.title.clone(),
        duration_s: info.duration_s,
    });
    let Some(choice) = captions::choose_subtitles(&info, langs) else {
        return Ok(SubtitleFetch {
            info,
            track: None,
            problem: None,
        });
    };
    on_event(PrepareEvent::Subtitles {
        lang: choice.lang.clone(),
        automatic: choice.automatic,
    });
    let dir = work_dir.join("subtitles");
    let request = SubtitleRequest {
        langs: vec![choice.key.clone()],
        include_automatic: choice.automatic,
    };
    let unusable = |info: VideoInfo, problem: String| SubtitleFetch {
        info,
        track: None,
        problem: Some(problem),
    };
    let files = match ytdlp.subtitles(&url, &dir, &request, cancel) {
        Ok(files) => files,
        Err(MediaError::Cancelled) => return Err(MediaError::Cancelled),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Ok(unusable(
                info,
                format!("YouTube n'a pas fourni les sous-titres ({e})"),
            ));
        }
    };
    let file = READABLE_FORMATS.iter().find_map(|fmt| {
        files
            .iter()
            .find(|f| f.lang == choice.key && f.format == *fmt)
    });
    let text = match file {
        None => Err("les sous-titres sont dans un format illisible".to_owned()),
        Some(file) => match std::fs::metadata(&file.path) {
            Ok(m) if m.len() > MAX_SUBTITLE_BYTES => {
                Err("le fichier de sous-titres est trop gros".to_owned())
            }
            Ok(_) => std::fs::read(&file.path).map_err(|e| format!("sous-titres illisibles ({e})")),
            Err(e) => Err(format!("sous-titres illisibles ({e})")),
        },
    };
    let _ = std::fs::remove_dir_all(&dir);
    let lines = match text {
        Ok(bytes) => captions::parse_subtitles(&String::from_utf8_lossy(&bytes)),
        Err(problem) => return Ok(unusable(info, problem)),
    };
    if lines.is_empty() {
        return Ok(unusable(info, "les sous-titres sont vides".into()));
    }
    Ok(SubtitleFetch {
        info,
        track: Some(SubtitleTrack { choice, lines }),
        problem: None,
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
    fn needed_tools_and_titles() {
        assert_eq!(
            MediaInput::File("a.mp4".into()).needed_sidecars(),
            [SidecarKind::Ffmpeg]
        );
        assert_eq!(MediaInput::Youtube("x".into()).needed_sidecars().len(), 3);
        assert!(!SUBTITLE_SIDECARS.contains(&SidecarKind::Ffmpeg));
        assert_eq!(
            file_title(Path::new("/x/réunion d'équipe.mp4")),
            "réunion d'équipe"
        );
        assert_eq!(file_title(Path::new("son")), "son");
    }
}
