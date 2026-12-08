//! Audio extraction with the ffmpeg sidecar: any local audio / video file →
//! WAV PCM 16-bit, 16 kHz, mono (the input format of every ASR engine).
//!
//! Progress comes from `-progress pipe:1` (key=value blocks on stdout) and
//! the total duration from the `Duration:` line ffmpeg prints on stderr (or
//! from a hint, e.g. the duration given by yt-dlp).

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use ta_models::download::{CancelToken, part_path};

use crate::error::MediaError;
use crate::process::{self, Stream};

/// Sample rate expected by the ASR engines.
pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Arguments to convert the first audio stream of `input` into a 16 kHz mono
/// PCM WAV at `output`. Paths are made absolute, so they can never be read
/// as options (`-...`).
pub fn extract_wav_args(input: &Path, output: &Path) -> Result<Vec<OsString>, MediaError> {
    let input = std::path::absolute(input).map_err(MediaError::io(input))?;
    let output = std::path::absolute(output).map_err(MediaError::io(output))?;
    let mut args = process::args(["-hide_banner", "-nostdin", "-nostats", "-y", "-i"]);
    args.push(input.into_os_string());
    args.extend(process::args([
        "-map",
        "0:a:0",
        "-vn",
        "-sn",
        "-dn",
        "-ac",
        "1",
        "-ar",
        "16000",
        "-c:a",
        "pcm_s16le",
        "-f",
        "wav",
        "-progress",
        "pipe:1",
    ]));
    args.push(output.into_os_string());
    Ok(args)
}

/// Conversion progress.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FfmpegProgress {
    /// Position reached in the input, in seconds.
    pub out_time_s: f64,
    /// Total duration of the input, when known.
    pub duration_s: Option<f64>,
    /// Processing speed relative to real time (`2.5` = 2.5x).
    pub speed: Option<f64>,
    /// Last block (`progress=end`).
    pub done: bool,
}

impl FfmpegProgress {
    /// Completed fraction in `[0, 1]`.
    pub fn fraction(&self) -> Option<f64> {
        if self.done {
            return Some(1.0);
        }
        let d = self.duration_s.filter(|d| *d > 0.0)?;
        Some((self.out_time_s / d).clamp(0.0, 1.0))
    }
}

/// Incremental parser of ffmpeg's `-progress` output and `Duration:` line.
#[derive(Debug, Clone, Default)]
pub struct ProgressParser {
    duration_s: Option<f64>,
    out_time_s: f64,
    speed: Option<f64>,
}

impl ProgressParser {
    pub fn new(duration_hint: Option<f64>) -> Self {
        Self {
            duration_s: duration_hint.filter(|d| *d > 0.0),
            ..Self::default()
        }
    }

    pub fn duration(&self) -> Option<f64> {
        self.duration_s
    }

    /// Feeds a stderr line (looks for the input duration).
    pub fn feed_stderr(&mut self, line: &str) {
        if self.duration_s.is_none()
            && let Some(d) = parse_duration_line(line)
        {
            self.duration_s = Some(d);
        }
    }

    /// Feeds a `-progress` line; returns an update at the end of each block.
    pub fn feed_progress(&mut self, line: &str) -> Option<FfmpegProgress> {
        let (key, value) = line.trim().split_once('=')?;
        let value = value.trim();
        match key.trim() {
            // `out_time_ms` is (despite its name) in microseconds, like `out_time_us`.
            "out_time_us" | "out_time_ms" => {
                if let Ok(us) = value.parse::<i64>()
                    && us >= 0
                {
                    self.out_time_s = us as f64 / 1e6;
                }
            }
            "out_time" => {
                if let Some(t) = parse_timestamp(value) {
                    self.out_time_s = t;
                }
            }
            "speed" => self.speed = value.trim_end_matches('x').trim().parse().ok(),
            "progress" => {
                let done = value == "end";
                if done && let Some(d) = self.duration_s {
                    self.out_time_s = self.out_time_s.max(d);
                }
                return Some(FfmpegProgress {
                    out_time_s: self.out_time_s,
                    duration_s: self.duration_s,
                    speed: self.speed,
                    done,
                });
            }
            _ => {}
        }
        None
    }
}

/// `  Duration: 00:01:02.03, start: ...` → seconds (`N/A` → `None`).
pub fn parse_duration_line(line: &str) -> Option<f64> {
    let rest = line.trim_start().strip_prefix("Duration:")?;
    let value = rest.split(',').next()?.trim();
    parse_timestamp(value)
}

/// `HH:MM:SS(.frac)` → seconds.
pub fn parse_timestamp(value: &str) -> Option<f64> {
    let mut parts = value.trim().split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || h < 0.0 || m < 0.0 || s < 0.0 {
        return None;
    }
    Some(h * 3600.0 + m * 60.0 + s)
}

/// Result of an extraction.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExtractedAudio {
    pub wav: PathBuf,
    /// Input duration reported by ffmpeg (or the hint).
    pub duration_s: Option<f64>,
}

/// The ffmpeg sidecar.
#[derive(Debug, Clone)]
pub struct Ffmpeg {
    path: PathBuf,
}

impl Ffmpeg {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// First line of `ffmpeg -version`.
    pub fn version(&self) -> Result<String, MediaError> {
        let out = process::capture(&self.path, &["-hide_banner", "-version"])?;
        first_line(&out)
    }

    /// Converts `input` into a 16 kHz mono WAV at `output`, written to
    /// `output.part` then renamed (no half-written WAV on failure or cancel).
    pub fn extract_wav16k(
        &self,
        input: &Path,
        output: &Path,
        duration_hint: Option<f64>,
        on_progress: &mut dyn FnMut(&FfmpegProgress),
        cancel: &CancelToken,
    ) -> Result<ExtractedAudio, MediaError> {
        if !input.is_file() {
            return Err(MediaError::Io {
                path: input.to_path_buf(),
                source: std::io::Error::new(std::io::ErrorKind::NotFound, "input file not found"),
            });
        }
        if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(MediaError::io(parent))?;
        }
        let tmp = part_path(output);
        let args = extract_wav_args(input, &tmp)?;
        let mut parser = ProgressParser::new(duration_hint);
        let result = process::run(
            &self.path,
            &args,
            &[],
            cancel,
            &mut |stream, line| match stream {
                Stream::Stderr => parser.feed_stderr(line),
                Stream::Stdout => {
                    if let Some(p) = parser.feed_progress(line) {
                        on_progress(&p);
                    }
                }
            },
        )
        .and_then(|f| f.check(&self.path));
        if let Err(e) = result {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if !tmp.is_file() {
            return Err(MediaError::ProcessFailed {
                program: process::program_name(&self.path),
                code: Some(0),
                stderr_tail: "no output file".into(),
            });
        }
        fs::rename(&tmp, output).map_err(MediaError::io(output))?;
        Ok(ExtractedAudio {
            wav: output.to_path_buf(),
            duration_s: parser.duration(),
        })
    }
}

pub(crate) fn first_line(out: &str) -> Result<String, MediaError> {
    out.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| MediaError::Parse("empty version output".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRESS: &str = include_str!("../tests/fixtures/ffmpeg_progress.txt");
    const STDERR: &str = include_str!("../tests/fixtures/ffmpeg_stderr.txt");

    #[test]
    fn parses_duration_and_progress_fixtures() {
        let mut p = ProgressParser::new(None);
        for line in STDERR.lines() {
            p.feed_stderr(line);
        }
        assert_eq!(p.duration(), Some(62.03));
        let updates: Vec<FfmpegProgress> = PROGRESS
            .lines()
            .filter_map(|l| p.feed_progress(l))
            .collect();
        assert_eq!(updates.len(), 3);
        assert!((updates[0].out_time_s - 20.0).abs() < 1e-6);
        assert_eq!(updates[0].speed, Some(41.2));
        assert!((updates[0].fraction().unwrap() - 20.0 / 62.03).abs() < 1e-6);
        assert!(updates[1].fraction().unwrap() > updates[0].fraction().unwrap());
        assert!(updates[2].done);
        assert_eq!(updates[2].fraction(), Some(1.0));
    }

    #[test]
    fn duration_hint_and_unknown_duration() {
        let mut p = ProgressParser::new(Some(10.0));
        p.feed_stderr("  Duration: 00:00:20.00, start: 0.0");
        assert_eq!(p.duration(), Some(10.0), "the hint wins");
        let mut p = ProgressParser::new(None);
        p.feed_stderr("  Duration: N/A, bitrate: N/A");
        assert_eq!(p.duration(), None);
        p.feed_progress("out_time_us=5000000");
        let u = p.feed_progress("progress=continue").unwrap();
        assert_eq!(u.fraction(), None);
        assert!(p.feed_progress("out_time_us=N/A").is_none());
    }

    #[test]
    fn timestamps() {
        assert_eq!(parse_timestamp("01:02:03.5"), Some(3723.5));
        assert_eq!(parse_timestamp("00:00:00.000000"), Some(0.0));
        assert_eq!(parse_timestamp("N/A"), None);
        assert_eq!(parse_timestamp("1:2"), None);
        assert_eq!(
            parse_duration_line("Duration: 00:00:01.00, start"),
            Some(1.0)
        );
        assert_eq!(parse_duration_line("Stream #0:0: Audio"), None);
    }

    #[test]
    fn extraction_command_line() {
        let args = extract_wav_args(Path::new("-evil.mp4"), Path::new("out.wav")).unwrap();
        let args: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let i = args.iter().position(|a| a == "-i").unwrap();
        assert!(
            Path::new(&args[i + 1]).is_absolute(),
            "input must not look like an option"
        );
        assert!(!args[i + 1].starts_with('-'));
        for pair in [
            ["-ar", "16000"],
            ["-ac", "1"],
            ["-c:a", "pcm_s16le"],
            ["-progress", "pipe:1"],
        ] {
            assert!(args.windows(2).any(|w| w == pair), "{pair:?}");
        }
        assert!(Path::new(args.last().unwrap()).is_absolute());
        assert!(args.last().unwrap().ends_with("out.wav"));
    }
}
