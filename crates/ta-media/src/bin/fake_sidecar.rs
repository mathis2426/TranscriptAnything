//! Fake ffmpeg for the lifecycle tests: behaves like the sidecar named by its
//! own file name (`ffmpeg[.exe]`), never touches the network.
//!
//! - ffmpeg: checks the extraction arguments, prints a `Duration:` line and
//!   `-progress` blocks, writes a 2 s silent 16 kHz mono WAV. An input whose
//!   name contains `hang` makes it run until killed (cancellation tests).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let stem = Path::new(&args[0])
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let rest = &args[1..];
    match stem.as_str() {
        "ffmpeg" => ffmpeg(rest),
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
