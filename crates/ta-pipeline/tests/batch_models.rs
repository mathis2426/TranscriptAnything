//! Batch job on the real engines (`#[ignore]`: needs the models).
//!
//! ```text
//! TA_MODELS_DIR=<root> TA_BATCH_WAV=<PCM WAV with speech> \
//!   cargo test -p ta-pipeline --features real-engines --test batch_models -- --ignored --nocapture
//! ```
//! `<root>/<catalog id>/` holds `silero-vad-v6`, `parakeet-tdt-0.6b-v3` and
//! `qwen3-asr-0.6b`.
#![cfg(feature = "real-engines")]

use std::path::PathBuf;
use std::sync::Arc;

use ta_asr::registry::{EngineOptions, EngineRegistry, EngineRequest};
use ta_core::cancel::CancelToken;
use ta_core::lang::LanguageProfile;
use ta_core::transcript::SourceKind;
use ta_pipeline::batch::transcript_text;
use ta_pipeline::{BatchConfig, BatchEngines, BatchJob, TranscriptMeta, WavAudio};

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("set {name}")))
}

#[test]
#[ignore = "needs TA_MODELS_DIR and TA_BATCH_WAV"]
fn french_file_with_parakeet_and_the_guard() {
    let root = env_path("TA_MODELS_DIR");
    let wav = env_path("TA_BATCH_WAV");
    let profile = LanguageProfile::French;
    let req = |id: &str| EngineRequest {
        options: EngineOptions::for_profile(&profile),
        ..EngineRequest::new(id, root.join(id))
    };
    let config = BatchConfig::new("real", profile.clone());
    let reg = EngineRegistry;
    let engines = BatchEngines {
        vad: reg.create_vad(&req("silero-vad-v6"), config.vad).unwrap(),
        asr: Arc::from(reg.create_batch(&req("parakeet-tdt-0.6b-v3")).unwrap()),
        fallback: Some(Arc::from(reg.create_batch(&req("qwen3-asr-0.6b")).unwrap())),
    };
    let out = BatchJob::new(config, engines, |_| {})
        .run(
            &mut WavAudio::open(&wav).unwrap(),
            TranscriptMeta {
                id: "real".into(),
                title: "real".into(),
                source: SourceKind::File {
                    path: wav.display().to_string(),
                },
                created_at: String::new(),
                chapters: Vec::new(),
            },
            &CancelToken::new(),
        )
        .unwrap();
    println!("{}", transcript_text(&out.transcript));
    println!("{:?}", out.report);
    assert!(!out.transcript.segments.is_empty());
    assert_eq!(out.report.failed, 0);
    // Parakeet gives word timestamps: words are ordered in time.
    let words: Vec<_> = out
        .transcript
        .segments
        .iter()
        .flat_map(|s| &s.words)
        .collect();
    assert!(words.windows(2).all(|w| w[0].t0 <= w[1].t0 + 1e-6));
    assert!(out.report.rtf < 2.0, "{}", out.report.rtf);
}
