//! Replays a scripted live session through the 3-pass pipeline and prints
//! every revision (unstable tail in grey, stable words in the default
//! colour, deletions of the cleaned layer struck through), then the metrics.
//!
//! ```text
//! cargo run -p ta-pipeline --example live_sim -- [--preset instant|balanced|accurate]
//!     [--mode meeting|dictation] [--jsonl partials.jsonl] [--ref ref.jsonl] [--no-color]
//! python -m tabench live --partials partials.jsonl --ref ref.jsonl --preset balanced
//! ```
//!
//! Everything is simulated (scripted engines, energy VAD, simulated clock):
//! the numbers show the pipeline mechanics, not real model latencies.

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use ta_core::audio::Track;
use ta_core::edit::EditOp;
use ta_core::latency::LatencyPreset;
use ta_core::testing::EnergyVad;
use ta_core::transcript::{Segment, SegmentState};
use ta_pipeline::sim::{Scenario, SimCost, SimSelfRepairLlm, drive};
use ta_pipeline::{
    LiveConfig, LiveEngines, LiveEvent, LivePipeline, Scheduling, SessionMode, SimClock,
    parse_preset,
};

struct Args {
    preset: LatencyPreset,
    mode: SessionMode,
    jsonl: Option<String>,
    reference: Option<String>,
    color: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        preset: LatencyPreset::Balanced,
        mode: SessionMode::Meeting,
        jsonl: None,
        reference: None,
        color: true,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--preset" => {
                let v = value()?;
                args.preset = parse_preset(&v).ok_or(format!("unknown preset {v}"))?;
            }
            "--mode" => {
                args.mode = match value()?.as_str() {
                    "meeting" | "reunion" => SessionMode::Meeting,
                    "dictation" | "dictee" => SessionMode::Dictation,
                    v => return Err(format!("unknown mode {v}")),
                }
            }
            "--jsonl" => args.jsonl = Some(value()?),
            "--ref" => args.reference = Some(value()?),
            "--no-color" => args.color = false,
            "-h" | "--help" => {
                return Err(
                    "usage: live_sim [--preset instant|balanced|accurate] [--mode meeting|dictation] \
                     [--jsonl FILE] [--ref FILE] [--no-color]"
                        .into(),
                );
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(args)
}

/// Simulated inference costs (pass 1 per block, pass 2, LLM) per preset.
fn costs(preset: LatencyPreset) -> (u64, u64, u64) {
    match preset {
        LatencyPreset::Instant => (20, 150, 300),
        LatencyPreset::Balanced => (50, 400, 600),
        LatencyPreset::Accurate => (90, 900, 1200),
    }
}

struct Painter {
    color: bool,
}

impl Painter {
    fn paint(&self, code: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    fn segment(&self, s: &Segment) -> String {
        match s.state {
            SegmentState::Provisional => {
                let stable = s.stable_len.min(s.words.len());
                let mut out: Vec<String> =
                    s.words[..stable].iter().map(|w| w.text.clone()).collect();
                out.extend(s.words[stable..].iter().map(|w| {
                    if self.color {
                        self.paint("90", &w.text)
                    } else {
                        format!("({})", w.text)
                    }
                }));
                out.join(" ")
            }
            SegmentState::Final => self.paint("1", &s.verbatim()),
            SegmentState::Cleaned | SegmentState::Sealed => {
                let mut deleted = vec![false; s.words.len()];
                for e in &s.edits {
                    if matches!(e.op, EditOp::Delete) {
                        for d in &mut deleted[e.span.start..e.span.end.min(s.words.len())] {
                            *d = true;
                        }
                    }
                }
                let shown: Vec<String> = s
                    .words
                    .iter()
                    .zip(&deleted)
                    .map(|(w, &d)| {
                        if !d {
                            w.text.clone()
                        } else if self.color {
                            self.paint("9;90", &w.text)
                        } else {
                            format!("[-{}-]", w.text)
                        }
                    })
                    .collect();
                format!("{}  →  {}", shown.join(" "), self.paint("32", &s.clean()))
            }
        }
    }
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let clock = SimClock::new();
    let scenario = Scenario::demo();
    let cfg = LiveConfig::preset(args.preset, args.mode);
    let (c1, c2, c3) = costs(args.preset);
    let llm = Arc::new(SimCost::new(
        SimSelfRepairLlm::default(),
        clock.clone(),
        Duration::from_millis(c3),
    ));
    let engines = LiveEngines {
        streaming: Box::new(SimCost::new(
            scenario.streaming_asr(),
            clock.clone(),
            Duration::from_millis(c1),
        )),
        vad: Box::new(EnergyVad::new(cfg.vad_config())),
        asr: Arc::new(SimCost::new(
            scenario.batch_asr(),
            clock.clone(),
            Duration::from_millis(c2),
        )),
        cleaner: Arc::new(ta_pipeline::LlmCleaner::new(
            Some(llm),
            args.mode.clean_mode(),
        )),
    };
    println!(
        "preset {:?} | mode {:?} | chunk {} ms | end silence {} ms | max utterance {} s | tail shown: {} | cleaning {:?}",
        args.preset,
        args.mode,
        cfg.params.chunk_ms,
        cfg.params.end_silence_ms,
        cfg.params.max_utterance_s,
        cfg.params.show_unstable_tail,
        cfg.params.cleaning,
    );
    let painter = Painter { color: args.color };
    let mut pipeline = LivePipeline::new(cfg, engines, Arc::new(clock.clone()), Scheduling::Manual);
    let events = pipeline.events();
    let print = |ev: LiveEvent, clock: &SimClock| match &ev {
        LiveEvent::Job(_) => {
            if let Some(s) = ev.segment() {
                let state = format!("{:?}", s.state).to_lowercase();
                println!(
                    "{:>7.2}s  #{} r{:<2} {:<11} {}",
                    clock.secs(),
                    s.id,
                    s.rev,
                    state,
                    painter.segment(s)
                );
            }
        }
        LiveEvent::Notice(n) => println!(
            "{:>7.2}s  {}",
            clock.secs(),
            painter.paint("33", &serde_json::to_string(n).unwrap_or_default())
        ),
    };
    drive(
        &mut pipeline,
        &scenario.chunks(20, Track::Mic),
        &clock,
        |p| {
            // Pass by pass, so each revision is printed at its own time.
            loop {
                let a = p.run_pass1();
                events.drain().into_iter().for_each(|ev| print(ev, &clock));
                let b = p.run_pass2(1);
                events.drain().into_iter().for_each(|ev| print(ev, &clock));
                let c = p.run_pass3(1);
                events.drain().into_iter().for_each(|ev| print(ev, &clock));
                if !a && b == 0 && c == 0 {
                    break;
                }
            }
            p.tick();
            events.drain().into_iter().for_each(|ev| print(ev, &clock));
        },
    );
    let report = pipeline.finish();
    for ev in events.drain() {
        print(ev, &clock);
    }

    println!("\nTranscript (cleaned):");
    for s in report.segments.iter().filter(|s| !s.words.is_empty()) {
        println!("  #{}  {}", s.id, s.clean());
    }
    println!("\nMetrics (simulated clock):\n{}", report.metrics.summary());
    if let Some(path) = &args.jsonl {
        if let Err(e) = report.metrics.write_partials_jsonl(path) {
            eprintln!("cannot write {path}: {e}");
            return ExitCode::FAILURE;
        }
        println!("partials written to {path}");
    }
    if let Some(path) = &args.reference {
        if let Err(e) = std::fs::write(path, scenario.reference_jsonl()) {
            eprintln!("cannot write {path}: {e}");
            return ExitCode::FAILURE;
        }
        println!("reference written to {path}");
    }
    ExitCode::SUCCESS
}
