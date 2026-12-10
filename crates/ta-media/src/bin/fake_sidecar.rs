//! Fake ffmpeg / yt-dlp / Deno for the lifecycle tests: behaves like the
//! sidecar named by its own file name (`ffmpeg[.exe]`, `yt-dlp[.exe]`,
//! `deno[.exe]`), never touches the network.
//!
//! - ffmpeg: checks the extraction arguments, prints a `Duration:` line and
//!   `-progress` blocks, writes a 2 s silent 16 kHz mono WAV. An input whose
//!   name contains `hang` makes it run until killed (cancellation tests).
//! - yt-dlp: `-J` prints `tests/fixtures/ytdlp_info.json`; subtitles write a
//!   `.fr.vtt`; audio writes `<id>.webm` with progress and `[ta-file]` lines.
//!   Refuses command lines without `--ignore-config` first and `-- <url>` last.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

const INFO: &str = include_str!("../../tests/fixtures/ytdlp_info.json");
const VIDEO_ID: &str = "dQw4w9WgXcQ";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let stem = Path::new(&args[0])
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let rest = &args[1..];
    match stem.as_str() {
        "ffmpeg" => ffmpeg(rest),
        "yt-dlp" => ytdlp(rest),
        "deno" => {
            println!("deno 2.6.0 (stable, release, fake)");
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("fake sidecar: unknown role {other:?} (rename the binary)");
            ExitCode::from(64)
        }
    }
}

fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let i = args.iter().position(|a| a == flag)?;
    args.get(i + 1).map(String::as_str)
}

fn has(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn ffmpeg(args: &[String]) -> ExitCode {
    if has(args, "-version") {
        println!("ffmpeg version 9.1-fake-lgpl Copyright (c) 2000-2026 the FFmpeg developers");
        println!("configuration: --disable-gpl --disable-nonfree");
        return ExitCode::SUCCESS;
    }
    let Some(input) = value_after(args, "-i") else {
        eprintln!("missing -i");
        return ExitCode::from(2);
    };
    let output = PathBuf::from(args.last().expect("output"));
    if !Path::new(input).is_file() {
        eprintln!("{input}: No such file or directory");
        return ExitCode::from(1);
    }
    if has(args, "-frames:v") {
        // One frame: a tiny JPEG; an input named `short` has no frame at
        // that moment (ffmpeg then succeeds without writing).
        if !args.windows(2).any(|w| w == ["-frames:v", "1"]) || value_after(args, "-ss").is_none() {
            eprintln!("bad frame command line {args:?}");
            return ExitCode::from(3);
        }
        if input.contains("short") {
            return ExitCode::SUCCESS;
        }
        return match fs::write(&output, [0xFF, 0xD8, 0xFF, 0xE0, 0, 0, 0xFF, 0xD9]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{}: {e}", output.display());
                ExitCode::from(1)
            }
        };
    }
    for pair in [
        ["-ar", "16000"],
        ["-ac", "1"],
        ["-progress", "pipe:1"],
        ["-f", "wav"],
    ] {
        if !args.windows(2).any(|w| w == pair) {
            eprintln!("missing {pair:?}");
            return ExitCode::from(3);
        }
    }
    eprintln!("Input #0, matroska,webm, from '{input}':");
    eprintln!("  Duration: 00:00:02.00, start: 0.000000, bitrate: 256 kb/s");
    // Real ffmpeg probes the input before encoding: the Duration line comes
    // well before the first progress block (separate pipes, no ordering).
    thread::sleep(Duration::from_millis(30));
    if input.contains("hang") {
        let mut t = 0u64;
        loop {
            t += 50_000;
            println!("out_time_us={t}\nspeed=1x\nprogress=continue");
            thread::sleep(Duration::from_millis(50));
        }
    }
    for t in [500_000, 1_000_000, 1_500_000] {
        println!(
            "out_time_us={t}\nout_time=00:00:0{}\nspeed=10.5x\nprogress=continue",
            t / 1_000_000
        );
        thread::sleep(Duration::from_millis(10));
    }
    if let Err(e) = fs::write(&output, wav_silence(16_000, 2)) {
        eprintln!("{}: {e}", output.display());
        return ExitCode::from(1);
    }
    println!("out_time_us=2000000\nspeed=10.5x\nprogress=end");
    ExitCode::SUCCESS
}

/// PCM 16-bit mono WAV of `seconds` of silence.
fn wav_silence(rate: u32, seconds: u32) -> Vec<u8> {
    let data_len = rate * seconds * 2;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // PCM
    v.extend_from_slice(&1u16.to_le_bytes()); // mono
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    v.resize(44 + data_len as usize, 0);
    v
}

fn ytdlp(args: &[String]) -> ExitCode {
    if has(args, "--version") {
        println!("2026.12.06");
        return ExitCode::SUCCESS;
    }
    if has(args, "-U") {
        println!("Latest version: stable@2026.12.06 from yt-dlp/yt-dlp");
        println!("yt-dlp is up to date (stable@2026.12.06 from yt-dlp/yt-dlp)");
        return ExitCode::SUCCESS;
    }
    let n = args.len();
    if args.first().map(String::as_str) != Some("--ignore-config")
        || n < 2
        || args[n - 2] != "--"
        || args[n - 1].starts_with('-')
    {
        eprintln!("ERROR: unsafe command line {args:?}");
        return ExitCode::from(2);
    }
    if has(args, "--dump-single-json") {
        println!("{INFO}");
        return ExitCode::SUCCESS;
    }
    let Some(dir) = value_after(args, "-P").map(PathBuf::from) else {
        eprintln!("ERROR: missing -P");
        return ExitCode::from(2);
    };
    if has(args, "--write-subs") {
        // The first requested language; automatic captions are rolling
        // (each line repeated by the next cue), like YouTube's.
        let lang = value_after(args, "--sub-langs")
            .and_then(|l| l.split(',').next().map(str::to_owned))
            .unwrap_or_else(|| "fr".into());
        let path = dir.join(format!("{VIDEO_ID}.{lang}.vtt"));
        let vtt = if has(args, "--write-auto-subs") {
            "WEBVTT\n\n00:00:00.000 --> 00:00:01.000\n \nbonjour<00:00:00.500><c> à</c><00:00:00.700><c> tous</c>\n\n\
             00:00:01.000 --> 00:00:01.010\nbonjour à tous\n \n\n\
             00:00:01.010 --> 00:00:02.000\nbonjour à tous\non<00:00:01.400><c> commence</c>\n"
        } else {
            "WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nBonjour à tous\n"
        };
        return match fs::write(&path, vtt) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("ERROR: {e}");
                ExitCode::from(1)
            }
        };
    }
    if let Some(section) = value_after(args, "--download-sections") {
        // A few seconds of low-resolution video only.
        let format = value_after(args, "-f").unwrap_or_default();
        if !section.starts_with('*') || !format.contains("height<=480") {
            eprintln!("ERROR: bad clip request {section} {format}");
            return ExitCode::from(2);
        }
        let path = dir.join(format!("{VIDEO_ID}-clip.mp4"));
        if let Err(e) = fs::write(&path, vec![9u8; 2000]) {
            eprintln!("ERROR: {e}");
            return ExitCode::from(1);
        }
        println!("[ta-file] {}", path.display());
        return ExitCode::SUCCESS;
    }
    let path = dir.join(format!("{VIDEO_ID}.webm"));
    println!("[ta-progress] 1000/4000/NA/2000.0");
    thread::sleep(Duration::from_millis(10));
    if let Err(e) = fs::write(&path, vec![7u8; 4000]) {
        eprintln!("ERROR: {e}");
        return ExitCode::from(1);
    }
    println!("[ta-progress] 4000/4000/NA/2000.0");
    println!("[ta-file] {}", path.display());
    ExitCode::SUCCESS
}
