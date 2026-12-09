//! Batch lab: transcribes a WAV file with the real engines (Silero VAD +
//! Parakeet TDT v3 with the anti-drift guard → Qwen3-ASR, or Qwen3-ASR for
//! the mixed profile) and prints the transcript and its speed (RTF).
//!
//! ```text
//! cargo run --release -p ta-pipeline --features real-engines --example batch_lab -- \
//!   --models <root> --wav fichier.wav [--profile fr|en|mixed] [--no-guard] [--json out.json]
//! ```
//! `<root>/<catalog id>/` must hold the models (`silero-vad-v6`,
//! `parakeet-tdt-0.6b-v3`, `qwen3-asr-0.6b`).

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use ta_asr::registry::{EngineOptions, EngineRegistry, EngineRequest};
use ta_core::cancel::CancelToken;
use ta_core::job::JobEvent;
use ta_core::lang::LanguageProfile;
use ta_core::transcript::SourceKind;
use ta_pipeline::batch::{rfc3339_utc, transcript_text};
use ta_pipeline::{BatchConfig, BatchEngines, BatchJob, TranscriptMeta, WavAudio};

struct Args {
    models: PathBuf,
    wav: PathBuf,
    profile: LanguageProfile,
    guard: bool,
    json: Option<PathBuf>,
}

fn parse() -> Result<Args, String> {
    let mut models = None;
    let mut wav = None;
    let mut profile = LanguageProfile::French;
    let mut guard = true;
    let mut json = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--models" => models = Some(PathBuf::from(value()?)),
            "--wav" => wav = Some(PathBuf::from(value()?)),
            "--profile" => {
                profile = match value()?.as_str() {
                    "fr" => LanguageProfile::French,
                    "en" => LanguageProfile::English,
                    "mixed" => LanguageProfile::FrEnMixed,
                    other => return Err(format!("unknown profile {other}")),
                }
            }
            "--no-guard" => guard = false,
            "--json" => json = Some(PathBuf::from(value()?)),
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(Args {
        models: models.ok_or("--models is required")?,
        wav: wav.ok_or("--wav is required")?,
        profile,
        guard,
        json,
    })
}

fn run(a: &Args) -> Result<(), String> {
    let reg = EngineRegistry;
    let req = |id: &str| EngineRequest {
        options: EngineOptions::for_profile(&a.profile),
        ..EngineRequest::new(id, a.models.join(id))
    };
    let mixed = a.profile == LanguageProfile::FrEnMixed;
    let t = Instant::now();
    let config = BatchConfig::new("batch-lab", a.profile.clone());
    let vad = reg
        .create_vad(&req("silero-vad-v6"), config.vad)
        .map_err(|e| e.to_string())?;
    let main = if mixed {
        "qwen3-asr-0.6b"
    } else {
        "parakeet-tdt-0.6b-v3"
    };
    let asr = Arc::from(reg.create_batch(&req(main)).map_err(|e| e.to_string())?);
    let fallback = if !mixed && a.guard {
        Some(Arc::from(
            reg.create_batch(&req("qwen3-asr-0.6b"))
                .map_err(|e| e.to_string())?,
        ))
    } else {
        None
    };
    eprintln!("engines loaded in {:.1} s", t.elapsed().as_secs_f64());

    let job = BatchJob::new(
        config,
        BatchEngines { vad, asr, fallback },
        |e: JobEvent| match e {
            JobEvent::Progress { fraction, .. } => eprint!("\r  {:5.1} %", fraction * 100.0),
            JobEvent::Warning { warning, .. } => eprintln!("\nwarning: {warning:?}"),
            _ => {}
        },
    );
    let mut audio = WavAudio::open(&a.wav).map_err(|e| e.to_string())?;
    let out = job
        .run(
            &mut audio,
            TranscriptMeta {
                id: "batch-lab".into(),
                title: a.wav.display().to_string(),
                source: SourceKind::File {
                    path: a.wav.display().to_string(),
                },
                created_at: rfc3339_utc(SystemTime::now()),
                chapters: Vec::new(),
            },
            &CancelToken::new(),
        )
        .map_err(|e| e.to_string())?;
    eprintln!();
    println!("{}", transcript_text(&out.transcript));
    let r = &out.report;
    println!(
        "\naudio {:.1} s, transcribed in {:.1} s, RTF {:.3} ({:.0}x real time), {} segments, {} re-decoded, {} failed, engine {}{}",
        r.audio_s,
        r.elapsed_s,
        r.rtf,
        1.0 / r.rtf.max(1e-9),
        r.segments,
        r.redecoded,
        r.failed,
        r.engine,
        r.fallback
            .as_deref()
            .map(|f| format!(" (guard: {f})"))
            .unwrap_or_default()
    );
    if let Some(path) = &a.json {
        let json = serde_json::json!({ "report": r, "transcript": out.transcript });
        std::fs::write(
            path,
            serde_json::to_string_pretty(&json).unwrap_or_default(),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match parse().and_then(|a| run(&a)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("batch_lab: {e}");
            ExitCode::FAILURE
        }
    }
}
