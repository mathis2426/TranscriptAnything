//! One still image of a video at a given second, for the project course
//! sheet: a local file is read directly by ffmpeg; for a YouTube video
//! (added by the user, so a user-requested download) only a few seconds
//! around the moment are downloaded, at low resolution, then one frame is
//! extracted. Nothing is kept but the JPEG.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use ta_models::download::{CancelToken, part_path};

use crate::error::MediaError;
use crate::ffmpeg::Ffmpeg;
use crate::process::{self, Stream};
use crate::youtube::{YtDlp, YtDlpOptions, base_args, parse_file_line, validate_youtube_url};

/// Seconds downloaded after the moment.
pub const CLIP_SECONDS: f64 = 3.0;
/// Height of the saved frame (pixels).
pub const FRAME_HEIGHT: u32 = 360;
/// Lowest video stream of at most 480 p (240 p or more when there is one).
pub const CLIP_FORMAT: &str = "worstvideo[height>=240][height<=480]/worst[height>=240][height<=480]/worstvideo[height<=480]/worst[height<=480]/worst";

fn seconds(t: f64) -> String {
    format!("{:.2}", t.max(0.0))
}

/// `yt-dlp`: the video only, from `t` to `t + 3 s`, at low resolution.
pub fn clip_args(
    opts: &YtDlpOptions,
    url: &str,
    t: f64,
    out_dir: &Path,
) -> Result<Vec<OsString>, MediaError> {
    let url = validate_youtube_url(url)?;
    let mut args = base_args(opts);
    let section = format!("*{}-{}", seconds(t), seconds(t + CLIP_SECONDS));
    args.extend(process::args([
        "-f",
        CLIP_FORMAT,
        "--download-sections",
        &section,
        "--no-mtime",
        "--print",
        "after_move:[ta-file] %(filepath)s",
        "-P",
    ]));
    args.push(out_dir.as_os_str().to_owned());
    args.extend(process::args(["-o", "%(id)s-clip.%(ext)s", "--"]));
    args.push(url.into());
    Ok(args)
}

/// `ffmpeg`: one frame of `input` at `seek` seconds, 360 p JPEG.
pub fn frame_args(input: &Path, seek: f64, output: &Path) -> Result<Vec<OsString>, MediaError> {
    let input = std::path::absolute(input).map_err(MediaError::io(input))?;
    let output = std::path::absolute(output).map_err(MediaError::io(output))?;
    // -ss before -i: fast seek to the nearest key frame, then decode.
    let mut args = process::args(["-hide_banner", "-nostdin", "-nostats", "-y", "-ss"]);
    args.push(seconds(seek).into());
    args.push("-i".into());
    args.push(input.into_os_string());
    args.extend(process::args([
        "-map",
        "0:v:0",
        "-frames:v",
        "1",
        "-vf",
        &format!("scale=-2:{FRAME_HEIGHT}"),
        "-q:v",
        "4",
        "-f",
        "image2",
    ]));
    args.push(output.into_os_string());
    Ok(args)
}

impl Ffmpeg {
    /// Saves the frame of `input` at `seek` seconds as a JPEG at `output`
    /// (written to `output.part` then renamed).
    pub fn extract_frame(
        &self,
        input: &Path,
        seek: f64,
        output: &Path,
        cancel: &CancelToken,
    ) -> Result<PathBuf, MediaError> {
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
        let args = frame_args(input, seek, &tmp)?;
        let result = process::run(self.path(), &args, &[], cancel, &mut |_, _| {})
            .and_then(|f| f.check(self.path()));
        if let Err(e) = result {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        // Past the end of the video, ffmpeg succeeds without writing.
        if !tmp.is_file() {
            return Err(MediaError::Parse("no frame at this moment".into()));
        }
        fs::rename(&tmp, output).map_err(MediaError::io(output))?;
        Ok(output.to_path_buf())
    }
}

impl YtDlp {
    /// Downloads 3 seconds of the video from `t` into `out_dir`; returns
    /// the file.
    pub fn download_clip(
        &self,
        url: &str,
        t: f64,
        out_dir: &Path,
        cancel: &CancelToken,
    ) -> Result<PathBuf, MediaError> {
        fs::create_dir_all(out_dir).map_err(MediaError::io(out_dir))?;
        let args = clip_args(self.options(), url, t, out_dir)?;
        let mut file = None;
        self.run(&args, cancel, &mut |s, line| {
            if s == Stream::Stdout
                && let Some(path) = parse_file_line(line)
            {
                file = Some(path);
            }
        })?;
        let file =
            file.ok_or_else(|| MediaError::Parse("yt-dlp did not report the file".into()))?;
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
}

/// Frame of a YouTube video at `t`: a short clip is downloaded into
/// `work_dir` (removed afterwards), then its first second is read.
pub fn capture_youtube_frame(
    ytdlp: &YtDlp,
    ffmpeg: &Ffmpeg,
    url: &str,
    t: f64,
    work_dir: &Path,
    output: &Path,
    cancel: &CancelToken,
) -> Result<PathBuf, MediaError> {
    let result = ytdlp
        .download_clip(url, t, work_dir, cancel)
        .and_then(|clip| ffmpeg.extract_frame(&clip, 0.5, output, cancel));
    let _ = fs::remove_dir_all(work_dir);
    result
}

/// Frame of a local video file at `t`.
pub fn capture_file_frame(
    ffmpeg: &Ffmpeg,
    path: &Path,
    t: f64,
    output: &Path,
    cancel: &CancelToken,
) -> Result<PathBuf, MediaError> {
    ffmpeg.extract_frame(path, t, output, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn clip_downloads_three_low_resolution_seconds() {
        let args = strings(
            &clip_args(
                &YtDlpOptions::default(),
                "https://youtu.be/dQw4w9WgXcQ",
                388.2,
                Path::new("/tmp/clip"),
            )
            .unwrap(),
        );
        assert_eq!(args[0], "--ignore-config");
        let i = args
            .iter()
            .position(|a| a == "--download-sections")
            .unwrap();
        assert_eq!(args[i + 1], "*388.20-391.20");
        let f = args.iter().position(|a| a == "-f").unwrap();
        assert!(args[f + 1].starts_with("worstvideo[height>=240][height<=480]"));
        assert_eq!(args[args.len() - 2], "--");
        assert!(args.last().unwrap().contains("dQw4w9WgXcQ"));
        assert!(
            clip_args(
                &YtDlpOptions::default(),
                "https://evil.example",
                1.0,
                Path::new("/t")
            )
            .is_err()
        );
    }

    #[test]
    fn frame_is_one_small_jpeg() {
        let args = strings(&frame_args(Path::new("in.mp4"), -2.0, Path::new("out.jpg")).unwrap());
        let ss = args.iter().position(|a| a == "-ss").unwrap();
        assert_eq!(args[ss + 1], "0.00");
        assert!(args.windows(2).any(|w| w == ["-frames:v", "1"]));
        assert!(args.windows(2).any(|w| w == ["-vf", "scale=-2:360"]));
        assert!(
            Path::new(&args[ss + 3]).is_absolute(),
            "input made absolute"
        );
        assert!(args.last().unwrap().ends_with("out.jpg"));
    }
}
