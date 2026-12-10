//! YouTube through the yt-dlp sidecar (downloads requested by the user only).
//!
//! 1. [`YtDlp::metadata`] (`yt-dlp -J`): title, duration, chapters, available
//!    subtitles.
//! 2. [`YtDlp::subtitles`] (`--write-subs --skip-download`): existing
//!    subtitles, a shortcut that avoids transcribing.
//! 3. [`YtDlp::download_audio`] (audio only), then [`fetch_audio_16k`]
//!    converts it into a 16 kHz mono WAV with the ffmpeg sidecar.
//!
//! URLs are validated strictly ([`validate_youtube_url`]) and always passed
//! after `--`, as a separate argument, never through a shell.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ta_models::download::CancelToken;

use crate::error::MediaError;
use crate::ffmpeg::{ExtractedAudio, Ffmpeg, FfmpegProgress};
use crate::process::{self, Stream};

/// Warning shown by the UI before the first YouTube download (and kept in
/// the settings next to the switch that disables the feature).
pub const YOUTUBE_TOS_WARNING_FR: &str = "Télécharger une vidéo YouTube peut être contraire aux \
conditions d'utilisation de YouTube, sauf si vous détenez les droits sur ce contenu ou si son \
auteur l'autorise. Transcript Anything télécharge la vidéo uniquement à votre demande, sur cet \
ordinateur, pour la transcrire localement : rien n'est envoyé à un service tiers. Vous restez \
responsable de l'usage que vous faites de ce contenu. Cette fonction peut être désactivée dans \
les paramètres.";

/// Hosts accepted by [`validate_youtube_url`].
pub const YOUTUBE_HOSTS: &[&str] = &[
    "youtube.com",
    "www.youtube.com",
    "m.youtube.com",
    "music.youtube.com",
    "youtu.be",
    "youtube-nocookie.com",
    "www.youtube-nocookie.com",
];

const MAX_URL_LEN: usize = 2048;
const PROGRESS_TAG: &str = "[ta-progress] ";
const FILE_TAG: &str = "[ta-file] ";

/// Checks a user-provided YouTube URL and returns it normalised to HTTPS.
///
/// Refused: anything starting with `-` (would be read as an option), spaces
/// and control characters, schemes other than http(s), credentials
/// (`user@host`), unusual ports and hosts outside [`YOUTUBE_HOSTS`].
pub fn validate_youtube_url(input: &str) -> Result<String, MediaError> {
    let refuse = |why: &str| Err(MediaError::InvalidUrl(format!("{why} ({input:?})")));
    let url = input.trim();
    if url.is_empty() {
        return refuse("URL vide");
    }
    if url.len() > MAX_URL_LEN {
        return refuse("URL trop longue");
    }
    if url.starts_with('-') {
        return refuse("une URL ne peut pas commencer par « - »");
    }
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\' || c == '"')
    {
        return refuse("caractères interdits dans l'URL");
    }
    let lower = url.to_ascii_lowercase();
    let Some(rest_lower) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    else {
        return refuse("seules les adresses http(s) sont acceptées");
    };
    let rest = &url[url.len() - rest_lower.len()..];
    let end = rest_lower.find(['/', '?', '#']).unwrap_or(rest_lower.len());
    let authority = &rest_lower[..end];
    if authority.contains('@') {
        return refuse("identifiants interdits dans l'URL");
    }
    let host = authority
        .strip_suffix(":443")
        .or_else(|| authority.strip_suffix(":80"))
        .unwrap_or(authority);
    if host.contains(':') {
        return refuse("port non autorisé");
    }
    if !YOUTUBE_HOSTS.contains(&host) {
        return refuse("seules les adresses YouTube sont acceptées");
    }
    let tail = &rest[end..];
    if tail.trim_start_matches('/').is_empty() {
        return refuse("adresse de vidéo incomplète");
    }
    Ok(format!("https://{host}{tail}"))
}

/// A chapter of the video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoChapter {
    pub start_s: f64,
    pub end_s: f64,
    pub title: String,
}

/// What `yt-dlp -J` tells about a video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoInfo {
    pub id: String,
    pub title: String,
    pub duration_s: Option<f64>,
    pub uploader: Option<String>,
    pub webpage_url: Option<String>,
    pub language: Option<String>,
    pub is_live: bool,
    pub chapters: Vec<VideoChapter>,
    /// Languages with subtitles uploaded by the author (sorted).
    pub subtitle_langs: Vec<String>,
    /// Languages with automatic captions (sorted; translations included).
    pub automatic_caption_langs: Vec<String>,
}

/// Parses the JSON printed by `yt-dlp -J`.
pub fn parse_info_json(text: &str) -> Result<VideoInfo, MediaError> {
    #[derive(Deserialize)]
    struct RawChapter {
        start_time: Option<f64>,
        end_time: Option<f64>,
        title: Option<String>,
    }
    #[derive(Deserialize)]
    struct Raw {
        #[serde(rename = "_type")]
        kind: Option<String>,
        id: Option<String>,
        title: Option<String>,
        duration: Option<f64>,
        uploader: Option<String>,
        channel: Option<String>,
        webpage_url: Option<String>,
        language: Option<String>,
        is_live: Option<bool>,
        chapters: Option<Vec<RawChapter>>,
        subtitles: Option<serde_json::Map<String, serde_json::Value>>,
        automatic_captions: Option<serde_json::Map<String, serde_json::Value>>,
    }
    let raw: Raw =
        serde_json::from_str(text).map_err(|e| MediaError::Parse(format!("yt-dlp -J: {e}")))?;
    if raw.kind.as_deref().is_some_and(|k| k != "video") {
        return Err(MediaError::InvalidUrl(
            "cette adresse désigne une playlist ou une chaîne, pas une vidéo".into(),
        ));
    }
    let id = raw
        .id
        .filter(|i| !i.is_empty())
        .ok_or_else(|| MediaError::Parse("yt-dlp -J: missing id".into()))?;
    let langs = |map: Option<serde_json::Map<String, serde_json::Value>>| {
        let mut v: Vec<String> = map
            .unwrap_or_default()
            .into_iter()
            .filter(|(k, tracks)| {
                k != "live_chat" && tracks.as_array().is_some_and(|a| !a.is_empty())
            })
            .map(|(k, _)| k)
            .collect();
        v.sort();
        v
    };
    let duration = raw.duration.filter(|d| d.is_finite() && *d > 0.0);
    let chapters = raw
        .chapters
        .unwrap_or_default()
        .into_iter()
        .filter_map(|c| {
            let start = c.start_time?;
            Some(VideoChapter {
                start_s: start,
                end_s: c.end_time.or(duration).unwrap_or(start),
                title: c.title.unwrap_or_default(),
            })
        })
        .collect();
    Ok(VideoInfo {
        title: raw.title.unwrap_or_else(|| id.clone()),
        id,
        duration_s: duration,
        uploader: raw.uploader.or(raw.channel),
        webpage_url: raw.webpage_url,
        language: raw.language,
        is_live: raw.is_live.unwrap_or(false),
        chapters,
        subtitle_langs: langs(raw.subtitles),
        automatic_caption_langs: langs(raw.automatic_captions),
    })
}

/// Sidecar locations passed to yt-dlp.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct YtDlpOptions {
    /// `ffmpeg` executable (or its directory) for `--ffmpeg-location`.
    pub ffmpeg: Option<PathBuf>,
    /// Deno executable: its directory is put first in yt-dlp's `PATH` (Deno
    /// is yt-dlp's default JS runtime, found through `PATH`).
    pub deno: Option<PathBuf>,
    /// yt-dlp cache (player JS...), kept inside the app's data directory.
    pub cache_dir: Option<PathBuf>,
}

/// Which subtitles to fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleRequest {
    /// Language codes (`fr`, `en`, `fr-FR`...).
    pub langs: Vec<String>,
    /// Also accept YouTube's automatic captions.
    pub include_automatic: bool,
}

impl Default for SubtitleRequest {
    fn default() -> Self {
        Self {
            langs: vec!["fr".into(), "en".into()],
            include_automatic: false,
        }
    }
}

/// Arguments common to every yt-dlp call.
pub fn base_args(opts: &YtDlpOptions) -> Vec<OsString> {
    // --ignore-config: a user config (%APPDATA%\yt-dlp\config) must not
    // change our command lines.
    let mut args = process::args(["--ignore-config", "--no-playlist", "--encoding", "utf-8"]);
    if let Some(ffmpeg) = &opts.ffmpeg {
        args.push("--ffmpeg-location".into());
        args.push(ffmpeg.clone().into_os_string());
    }
    match &opts.cache_dir {
        Some(dir) => {
            args.push("--cache-dir".into());
            args.push(dir.clone().into_os_string());
        }
        None => args.push("--no-cache-dir".into()),
    }
    args
}

fn with_url(mut args: Vec<OsString>, url: &str) -> Result<Vec<OsString>, MediaError> {
    let url = validate_youtube_url(url)?;
    // `--` ends the options: the URL can never be read as one.
    args.push("--".into());
    args.push(url.into());
    Ok(args)
}

/// `yt-dlp -J` (metadata only, nothing downloaded).
pub fn metadata_args(opts: &YtDlpOptions, url: &str) -> Result<Vec<OsString>, MediaError> {
    let mut args = base_args(opts);
    args.extend(process::args(["--dump-single-json", "--skip-download"]));
    with_url(args, url)
}

/// Existing subtitles only, into `out_dir`.
pub fn subtitles_args(
    opts: &YtDlpOptions,
    url: &str,
    out_dir: &Path,
    request: &SubtitleRequest,
) -> Result<Vec<OsString>, MediaError> {
    let langs = request
        .langs
        .iter()
        .map(|l| {
            let ok = !l.is_empty()
                && l.len() <= 20
                && l.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if ok {
                Ok(l.as_str())
            } else {
                Err(MediaError::InvalidUrl(format!(
                    "code de langue invalide : {l:?}"
                )))
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if langs.is_empty() {
        return Err(MediaError::InvalidUrl("aucune langue demandée".into()));
    }
    let mut args = base_args(opts);
    args.extend(process::args(["--skip-download", "--write-subs"]));
    if request.include_automatic {
        args.push("--write-auto-subs".into());
    }
    args.extend(process::args([
        "--sub-langs",
        &langs.join(","),
        "--sub-format",
        "vtt/srt/best",
        "--no-mtime",
        "-P",
    ]));
    args.push(out_dir.as_os_str().to_owned());
    args.extend(process::args(["-o", "%(id)s.%(ext)s"]));
    with_url(args, url)
}

/// Best audio-only stream into `out_dir`, with machine-readable progress and
/// final path lines.
pub fn audio_args(
    opts: &YtDlpOptions,
    url: &str,
    out_dir: &Path,
) -> Result<Vec<OsString>, MediaError> {
    let mut args = base_args(opts);
    args.extend(process::args([
        "-f",
        "bestaudio/best",
        "--no-mtime",
        "--newline",
        // --print implies --quiet: --progress keeps the progress lines.
        "--progress",
        "--progress-template",
        "download:[ta-progress] %(progress.downloaded_bytes)s/%(progress.total_bytes)s/%(progress.total_bytes_estimate)s/%(progress.speed)s",
        "--print",
        "after_move:[ta-file] %(filepath)s",
        "-P",
    ]));
    args.push(out_dir.as_os_str().to_owned());
    args.extend(process::args(["-o", "%(id)s.%(ext)s"]));
    with_url(args, url)
}

/// Download progress reported by yt-dlp.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DownloadProgress {
    pub downloaded: u64,
    /// Exact or estimated size.
    pub total: Option<u64>,
    /// Bytes per second.
    pub speed: Option<f64>,
}

impl DownloadProgress {
    pub fn fraction(&self) -> Option<f64> {
        let total = self.total.filter(|t| *t > 0)?;
        Some((self.downloaded as f64 / total as f64).min(1.0))
    }
}

/// Parses a line produced by the `--progress-template` of [`audio_args`].
pub fn parse_progress_line(line: &str) -> Option<DownloadProgress> {
    let rest = line.trim().strip_prefix(PROGRESS_TAG.trim_end())?.trim();
    let mut parts = rest.split('/');
    let num = |s: Option<&str>| -> Option<f64> {
        s.and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
    };
    let downloaded = num(parts.next())? as u64;
    let total = num(parts.next());
    let estimate = num(parts.next());
    let speed = num(parts.next());
    Some(DownloadProgress {
        downloaded,
        total: total.or(estimate).map(|t| t as u64),
        speed,
    })
}

/// Parses the `--print after_move:` line of [`audio_args`].
pub fn parse_file_line(line: &str) -> Option<PathBuf> {
    let path = line.trim_end_matches(['\r', '\n']).strip_prefix(FILE_TAG)?;
    (!path.trim().is_empty()).then(|| PathBuf::from(path))
}

/// A subtitle file written by yt-dlp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubtitleFile {
    pub lang: String,
    /// `vtt`, `srt`...
    pub format: String,
    pub path: PathBuf,
}

const SUBTITLE_EXTS: &[&str] = &["vtt", "srt", "ttml", "srv3", "json3", "ass", "lrc"];

/// `<id>.<lang>.<ext>` → `(lang, ext)` for subtitle extensions.
pub fn parse_subtitle_filename(name: &str) -> Option<(String, String)> {
    let mut parts = name.rsplitn(3, '.');
    let ext = parts.next()?.to_ascii_lowercase();
    let lang = parts.next()?;
    parts.next()?;
    if !SUBTITLE_EXTS.contains(&ext.as_str()) || lang.is_empty() {
        return None;
    }
    Some((lang.to_owned(), ext))
}

/// Progress of [`fetch_audio_16k`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum MediaProgress {
    Downloading(DownloadProgress),
    Converting(FfmpegProgress),
}

/// The yt-dlp sidecar.
#[derive(Debug, Clone)]
pub struct YtDlp {
    path: PathBuf,
    opts: YtDlpOptions,
}

impl YtDlp {
    pub fn new(path: impl Into<PathBuf>, opts: YtDlpOptions) -> Self {
        Self {
            path: path.into(),
            opts,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn options(&self) -> &YtDlpOptions {
        &self.opts
    }

    fn envs(&self) -> Vec<(OsString, OsString)> {
        let mut envs = vec![
            // PyInstaller build: UTF-8 I/O whatever the console code page.
            ("PYTHONUTF8".into(), "1".into()),
            ("PYTHONIOENCODING".into(), "utf-8".into()),
        ];
        if let Some(dir) = self.opts.deno.as_ref().and_then(|d| d.parent()) {
            let mut paths = vec![dir.to_path_buf()];
            if let Some(existing) = std::env::var_os("PATH") {
                paths.extend(std::env::split_paths(&existing));
            }
            if let Ok(joined) = std::env::join_paths(paths) {
                envs.push(("PATH".into(), joined));
            }
        }
        envs
    }

    pub(crate) fn run(
        &self,
        args: &[OsString],
        cancel: &CancelToken,
        on_line: &mut dyn FnMut(Stream, &str),
    ) -> Result<(), MediaError> {
        process::run(&self.path, args, &self.envs(), cancel, on_line)?.check(&self.path)?;
        Ok(())
    }

    /// `yt-dlp --version`.
    pub fn version(&self) -> Result<String, MediaError> {
        crate::ffmpeg::first_line(&process::capture(&self.path, &["--version"])?)
    }

    /// Metadata of a video (nothing is downloaded).
    pub fn metadata(&self, url: &str, cancel: &CancelToken) -> Result<VideoInfo, MediaError> {
        let args = metadata_args(&self.opts, url)?;
        let mut json = String::new();
        self.run(&args, cancel, &mut |s, line| {
            if s == Stream::Stdout {
                json.push_str(line);
                json.push('\n');
            }
        })?;
        parse_info_json(&json)
    }

    /// Downloads the existing subtitles into `out_dir` (empty list if none).
    pub fn subtitles(
        &self,
        url: &str,
        out_dir: &Path,
        request: &SubtitleRequest,
        cancel: &CancelToken,
    ) -> Result<Vec<SubtitleFile>, MediaError> {
        fs::create_dir_all(out_dir).map_err(MediaError::io(out_dir))?;
        let args = subtitles_args(&self.opts, url, out_dir, request)?;
        self.run(&args, cancel, &mut |_, _| {})?;
        let mut found = Vec::new();
        for entry in fs::read_dir(out_dir)
            .map_err(MediaError::io(out_dir))?
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some((lang, format)) = parse_subtitle_filename(&name) {
                found.push(SubtitleFile {
                    lang,
                    format,
                    path: entry.path(),
                });
            }
        }
        found.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(found)
    }

    /// Downloads the best audio-only stream into `out_dir`; returns its path.
    pub fn download_audio(
        &self,
        url: &str,
        out_dir: &Path,
        on_progress: &mut dyn FnMut(&DownloadProgress),
        cancel: &CancelToken,
    ) -> Result<PathBuf, MediaError> {
        fs::create_dir_all(out_dir).map_err(MediaError::io(out_dir))?;
        let args = audio_args(&self.opts, url, out_dir)?;
        let mut file = None;
        self.run(&args, cancel, &mut |s, line| {
            if s != Stream::Stdout {
                return;
            }
            if let Some(p) = parse_progress_line(line) {
                on_progress(&p);
            } else if let Some(path) = parse_file_line(line) {
                file = Some(path);
            }
        })?;
        let file =
            file.ok_or_else(|| MediaError::Parse("yt-dlp did not report the file".into()))?;
        // The path comes from yt-dlp: it must be the file we asked for.
        let in_dir = file
            .parent()
            .zip(std::path::absolute(out_dir).ok())
            .is_some_and(|(p, d)| std::path::absolute(p).is_ok_and(|p| p == d));
        if !in_dir || !file.is_file() {
            return Err(MediaError::Parse(format!(
                "unexpected file reported by yt-dlp: {}",
                file.display()
            )));
        }
        Ok(file)
    }

    /// `yt-dlp -U`: self-update to the latest stable release (contacts
    /// github.com; only on the user's request).
    pub fn self_update(&self, cancel: &CancelToken) -> Result<String, MediaError> {
        let args = process::args(["--ignore-config", "-U"]);
        let mut out = String::new();
        self.run(&args, cancel, &mut |_, line| {
            out.push_str(line);
            out.push('\n');
        })?;
        Ok(out)
    }
}

/// Result of [`fetch_audio_16k`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct YoutubeAudio {
    pub info: VideoInfo,
    pub audio: ExtractedAudio,
}

/// Input of [`fetch_audio_16k`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioRequest {
    pub url: String,
    /// Where yt-dlp writes the downloaded stream.
    pub work_dir: PathBuf,
    /// The 16 kHz mono WAV to produce.
    pub wav_out: PathBuf,
    /// Keep the downloaded stream (deleted by default).
    pub keep_source: bool,
}

/// URL → metadata → audio download → 16 kHz mono WAV.
pub fn fetch_audio_16k(
    ytdlp: &YtDlp,
    ffmpeg: &Ffmpeg,
    request: &AudioRequest,
    on_progress: &mut dyn FnMut(&MediaProgress),
    cancel: &CancelToken,
) -> Result<YoutubeAudio, MediaError> {
    let info = ytdlp.metadata(&request.url, cancel)?;
    if info.is_live {
        return Err(MediaError::InvalidUrl(
            "les directs en cours ne sont pas pris en charge".into(),
        ));
    }
    let source = ytdlp.download_audio(
        &request.url,
        &request.work_dir,
        &mut |p| on_progress(&MediaProgress::Downloading(p.clone())),
        cancel,
    )?;
    let audio = ffmpeg.extract_wav16k(
        &source,
        &request.wav_out,
        info.duration_s,
        &mut |p| on_progress(&MediaProgress::Converting(p.clone())),
        cancel,
    );
    if !request.keep_source {
        let _ = fs::remove_file(&source);
    }
    Ok(YoutubeAudio {
        info,
        audio: audio?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = include_str!("../tests/fixtures/ytdlp_info.json");

    #[test]
    fn accepts_youtube_urls() {
        for (input, out) in [
            (
                "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
                "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            ),
            (
                "  http://youtu.be/dQw4w9WgXcQ?t=10 ",
                "https://youtu.be/dQw4w9WgXcQ?t=10",
            ),
            (
                "HTTPS://M.YOUTUBE.COM/watch?v=abc",
                "https://m.youtube.com/watch?v=abc",
            ),
            (
                "https://music.youtube.com:443/watch?v=x",
                "https://music.youtube.com/watch?v=x",
            ),
            (
                "https://www.youtube.com/shorts/abc123",
                "https://www.youtube.com/shorts/abc123",
            ),
        ] {
            assert_eq!(validate_youtube_url(input).unwrap(), out, "{input}");
        }
    }

    #[test]
    fn refuses_dangerous_or_foreign_urls() {
        for bad in [
            "",
            "--exec=calc.exe",
            "-o/tmp/x https://youtu.be/x",
            "https://youtu.be/x --exec calc",
            "https://youtu.be/x\n--exec",
            "file:///etc/passwd",
            "ftp://youtube.com/x",
            "https://evil.com/watch?v=x",
            "https://youtube.com.evil.com/watch?v=x",
            "https://user@youtube.com/watch?v=x",
            "https://youtube.com:8080/watch?v=x",
            "https://youtu.be/",
            "https://www.youtube.com",
            "youtube.com/watch?v=x",
            "https://www.youtube.com/watch?v=\"x\"",
        ] {
            assert!(validate_youtube_url(bad).is_err(), "{bad:?}");
        }
        let long = format!("https://youtu.be/{}", "a".repeat(3000));
        assert!(validate_youtube_url(&long).is_err());
    }

    #[test]
    fn parses_info_fixture() {
        let info = parse_info_json(INFO).unwrap();
        assert_eq!(info.id, "dQw4w9WgXcQ");
        assert_eq!(info.title, "Réunion d'équipe — bilan T4");
        assert_eq!(info.duration_s, Some(212.0));
        assert_eq!(info.uploader.as_deref(), Some("Demo Channel"));
        assert_eq!(info.chapters.len(), 3);
        assert_eq!(info.chapters[1].title, "Budget 2027");
        assert_eq!(info.chapters[1].start_s, 61.5);
        assert_eq!(
            info.subtitle_langs,
            vec!["en", "fr"],
            "live_chat is not a subtitle"
        );
        assert_eq!(info.automatic_caption_langs, vec!["de-fr", "fr"]);
        assert!(!info.is_live);
    }

    #[test]
    fn info_edge_cases() {
        let min = parse_info_json(r#"{"id":"x","duration":null}"#).unwrap();
        assert_eq!(min.title, "x");
        assert_eq!(min.duration_s, None);
        assert!(min.chapters.is_empty() && min.subtitle_langs.is_empty());
        assert!(matches!(
            parse_info_json(r#"{"_type":"playlist","id":"PL1","entries":[]}"#),
            Err(MediaError::InvalidUrl(_))
        ));
        assert!(matches!(
            parse_info_json("not json"),
            Err(MediaError::Parse(_))
        ));
        assert!(parse_info_json(r#"{"title":"no id"}"#).is_err());
    }

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn command_lines_end_with_separator_and_url() {
        let opts = YtDlpOptions {
            ffmpeg: Some(PathBuf::from("/s/ffmpeg/ffmpeg")),
            deno: Some(PathBuf::from("/s/deno/deno")),
            cache_dir: Some(PathBuf::from("/s/cache")),
        };
        let url = "https://youtu.be/dQw4w9WgXcQ";
        let dir = Path::new("/tmp/out");
        let all = [
            metadata_args(&opts, url).unwrap(),
            subtitles_args(&opts, url, dir, &SubtitleRequest::default()).unwrap(),
            audio_args(&opts, url, dir).unwrap(),
        ];
        for args in &all {
            let a = strings(args);
            assert_eq!(&a[a.len() - 2..], ["--", url]);
            assert_eq!(a[0], "--ignore-config");
            assert!(a.contains(&"--no-playlist".to_string()));
            assert!(
                a.windows(2)
                    .any(|w| w == ["--ffmpeg-location", "/s/ffmpeg/ffmpeg"])
            );
            assert!(a.windows(2).any(|w| w == ["--cache-dir", "/s/cache"]));
            assert_eq!(a.iter().filter(|x| *x == "--").count(), 1);
        }
        let meta = strings(&all[0]);
        assert!(meta.contains(&"--dump-single-json".to_string()));
        let subs = strings(&all[1]);
        assert!(subs.windows(2).any(|w| w == ["--sub-langs", "fr,en"]));
        assert!(subs.contains(&"--skip-download".to_string()));
        assert!(!subs.contains(&"--write-auto-subs".to_string()));
        let audio = strings(&all[2]);
        assert!(audio.windows(2).any(|w| w == ["-f", "bestaudio/best"]));
        assert!(audio.windows(2).any(|w| w == ["-P", "/tmp/out"]));

        assert!(metadata_args(&opts, "--exec x").is_err());
        let bad_lang = SubtitleRequest {
            langs: vec!["fr,.*".into()],
            include_automatic: true,
        };
        assert!(subtitles_args(&opts, url, dir, &bad_lang).is_err());
        let no_cache = base_args(&YtDlpOptions::default());
        assert!(strings(&no_cache).contains(&"--no-cache-dir".to_string()));
    }

    #[test]
    fn progress_and_file_lines() {
        let p = parse_progress_line("[ta-progress] 1048576/4194304/NA/524288.5").unwrap();
        assert_eq!(p.downloaded, 1_048_576);
        assert_eq!(p.total, Some(4_194_304));
        assert_eq!(p.fraction(), Some(0.25));
        let est = parse_progress_line("[ta-progress] 10/NA/40.0/NA").unwrap();
        assert_eq!(est.total, Some(40));
        assert_eq!(est.speed, None);
        assert!(parse_progress_line("[download]  12.0% of 3.28MiB").is_none());
        assert!(parse_progress_line("[ta-progress] NA/NA/NA/NA").is_none());
        assert_eq!(
            parse_file_line("[ta-file] C:\\Users\\a b\\x.webm"),
            Some(PathBuf::from("C:\\Users\\a b\\x.webm"))
        );
        assert_eq!(parse_file_line("[ta-file] "), None);
        assert_eq!(parse_file_line("other"), None);
    }

    #[test]
    fn subtitle_filenames() {
        assert_eq!(
            parse_subtitle_filename("dQw4w9WgXcQ.fr.vtt"),
            Some(("fr".into(), "vtt".into()))
        );
        assert_eq!(
            parse_subtitle_filename("abc.en-US.SRT"),
            Some(("en-US".into(), "srt".into()))
        );
        assert_eq!(parse_subtitle_filename("abc.webm"), None);
        assert_eq!(parse_subtitle_filename("abc.fr.webm"), None);
    }

    #[test]
    fn tos_warning_is_french_and_mentions_local_processing() {
        assert!(YOUTUBE_TOS_WARNING_FR.contains("conditions d'utilisation"));
        assert!(YOUTUBE_TOS_WARNING_FR.contains("localement"));
    }
}
