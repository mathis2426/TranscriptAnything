//! Tests on real models, ignored by default. Layout:
//! `$TA_MODELS_DIR/<catalog id>/` = the extracted model package (the sherpa-onnx
//! archives ship `test_wavs/`). Run with, e.g.:
//!
//! ```text
//! TA_MODELS_DIR=/data/models cargo test -p ta-asr --features sherpa -- --ignored
//! TA_MODELS_DIR=C:\models cargo test -p ta-asr --release --features kyutai -- --ignored kyutai
//! TA_MODELS_DIR=/data/models cargo test -p ta-asr --release --features whisper -- --ignored whisper
//! ```

#![allow(dead_code, unused_imports)]

use std::path::{Path, PathBuf};

use ta_asr::guard::{self, DriftGuardConfig};
use ta_asr::registry::{EngineOptions, EngineRegistry, EngineRequest};
use ta_asr::resample::resample;
use ta_core::asr::AsrOptions;
use ta_core::audio::ENGINE_SAMPLE_RATE;
use ta_core::lang::{Lang, LanguageProfile};
use ta_core::placement::{LaunchPlacement, Placement};
use ta_core::transcript::join_words;
use ta_core::vad::{VadConfig, VadEvent};

fn model_dir(id: &str) -> PathBuf {
    let root = std::env::var_os("TA_MODELS_DIR").expect("set TA_MODELS_DIR to run model tests");
    PathBuf::from(root).join(id)
}

fn read_wav(path: &Path) -> Vec<f32> {
    let mut r = hound::WavReader::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let spec = r.spec();
    let ch = usize::from(spec.channels);
    let x: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().map(Result::unwrap).collect(),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>()
                .map(|s| s.unwrap() as f32 * scale)
                .collect()
        }
    };
    let mono: Vec<f32> = x
        .chunks(ch)
        .map(|f| f.iter().sum::<f32>() / f.len() as f32)
        .collect();
    resample(&mono, spec.sample_rate, ENGINE_SAMPLE_RATE)
}

/// French test sentence shipped with the Parakeet package.
fn french_wav() -> Vec<f32> {
    let p = std::env::var_os("TA_TEST_WAV_FR")
        .map(PathBuf::from)
        .unwrap_or_else(|| model_dir("parakeet-tdt-0.6b-v3").join("test_wavs/fr.wav"));
    read_wav(&p)
}

/// Live-like blocks of `n` samples (the size is a runtime parameter).
fn blocks(audio: &[f32], n: usize) -> std::slice::Chunks<'_, f32> {
    audio.chunks(n)
}

fn text_of(words: &[ta_core::transcript::Word]) -> String {
    join_words(words.iter().map(|w| w.text.as_str())).to_lowercase()
}

#[cfg(feature = "sherpa")]
#[test]
#[ignore = "needs TA_MODELS_DIR with silero-vad-v6 and parakeet-tdt-0.6b-v3"]
fn silero_vad_finds_the_sentence() {
    let speech = french_wav();
    let sr = ENGINE_SAMPLE_RATE as usize;
    let mut audio = vec![0.0; sr];
    audio.extend_from_slice(&speech);
    audio.extend(vec![0.0; 2 * sr]);
    let req = EngineRequest::new("silero-vad-v6", model_dir("silero-vad-v6"));
    let mut vad = EngineRegistry
        .create_vad(&req, VadConfig::default())
        .unwrap();
    let mut events = Vec::new();
    for block in blocks(&audio, 320) {
        events.extend(vad.push(block).unwrap());
    }
    events.extend(vad.flush());
    let starts: Vec<f64> = events
        .iter()
        .filter_map(|e| match e {
            VadEvent::SpeechStart { t } => Some(*t),
            _ => None,
        })
        .collect();
    let ends: Vec<f64> = events
        .iter()
        .filter_map(|e| match e {
            VadEvent::SpeechEnd { t } => Some(*t),
            _ => None,
        })
        .collect();
    assert!(
        !starts.is_empty() && starts.len() == ends.len(),
        "{events:?}"
    );
    assert!((0.8..1.8).contains(&starts[0]), "{events:?}");
    let speech_end = 1.0 + speech.len() as f64 / sr as f64;
    assert!(
        (ends.last().unwrap() - speech_end).abs() < 0.8,
        "{events:?}"
    );
}

#[cfg(feature = "sherpa")]
#[test]
#[ignore = "needs TA_MODELS_DIR with parakeet-tdt-0.6b-v3"]
fn parakeet_transcribes_french_with_confidence() {
    let req = EngineRequest::new("parakeet-tdt-0.6b-v3", model_dir("parakeet-tdt-0.6b-v3"));
    let engine = EngineRegistry.create_batch(&req).unwrap();
    let out = engine
        .transcribe(&french_wav(), 10.0, &AsrOptions::default())
        .unwrap();
    let text = text_of(&out.words);
    assert!(text.contains("demandez") && text.contains("pays"), "{text}");
    assert!(out.words[0].t0 >= 10.0, "offset applied");
    assert!(out.avg_confidence.unwrap() > 0.9);
    let d = guard::check(&out, &LanguageProfile::French, &DriftGuardConfig::default());
    assert!(!d.needs_redecode(), "{d:?}");
}

#[cfg(feature = "sherpa")]
#[test]
#[ignore = "needs TA_MODELS_DIR with nemotron-3.5-asr-streaming-0.6b (any chunk size)"]
fn nemotron_streams_french() {
    let mut req = EngineRequest::new(
        "nemotron-3.5-asr-streaming-0.6b",
        model_dir("nemotron-3.5-asr-streaming-0.6b"),
    );
    req.options = EngineOptions::for_profile(&LanguageProfile::French);
    let mut s = EngineRegistry.create_streaming(&req).unwrap();
    let audio = french_wav();
    let mut partials = 0;
    for block in blocks(&audio, 2_560) {
        if let Some(h) = s.push_audio(block).unwrap() {
            assert!(h.stable_len <= h.words.len());
            partials += 1;
        }
    }
    let h = s.finish_utterance().unwrap();
    assert!(partials > 0);
    assert_eq!(h.stable_len, h.words.len());
    let text = text_of(&h.words);
    assert!(text.contains("pays") && text.contains("lui"), "{text}");
    assert_eq!(
        h.words[0].lang,
        Some(Lang::Fr),
        "locked language tags the words"
    );
    // The next utterance starts again at t = 0.
    for block in blocks(&audio, 2_560) {
        s.push_audio(block).unwrap();
    }
    let h2 = s.finish_utterance().unwrap();
    assert!((h2.words[0].t0 - h.words[0].t0).abs() < 0.2);
}

#[cfg(feature = "sherpa")]
#[test]
#[ignore = "needs TA_MODELS_DIR with qwen3-asr-0.6b"]
fn qwen3_transcribes_french() {
    let dir = model_dir("qwen3-asr-0.6b");
    let req = EngineRequest::new("qwen3-asr-0.6b", &dir);
    let engine = EngineRegistry.create_batch(&req).unwrap();
    let audio = read_wav(&dir.join("test_wavs/fr1.wav"));
    let out = engine
        .transcribe(&audio, 0.0, &AsrOptions::default())
        .unwrap();
    let text = text_of(&out.words);
    assert!(text.contains("paris"), "{text}");
}

#[cfg(feature = "whisper")]
#[test]
#[ignore = "needs TA_MODELS_DIR with whisper-large-v3-turbo (+ parakeet test wav or TA_TEST_WAV_FR)"]
fn whisper_keeps_french_in_the_mixed_profile() {
    let mut req = EngineRequest::new(
        "whisper-large-v3-turbo",
        model_dir("whisper-large-v3-turbo"),
    );
    req.options = EngineOptions::for_profile(&LanguageProfile::FrEnMixed);
    if std::env::var_os("TA_TEST_GPU").is_some() {
        req.placement = LaunchPlacement {
            placement: Placement::Gpu,
            ..LaunchPlacement::default()
        };
    }
    let engine = EngineRegistry.create_batch(&req).unwrap();
    let audio = french_wav();
    let opts = AsrOptions {
        glossary: vec!["Kubernetes".into()],
        ..AsrOptions::default()
    };
    let out = engine.transcribe(&audio, 2.0, &opts).unwrap();
    let text = text_of(&out.words);
    assert!(text.contains("pays"), "{text}");
    assert_eq!(out.detected_lang, Some(Lang::Fr));
    assert!(out.words.iter().all(|w| w.t0 >= 2.0 && w.t1 >= w.t0));
    assert!(out.avg_confidence.is_some_and(|c| c > 0.5));
}

#[cfg(feature = "kyutai")]
#[test]
#[ignore = "needs TA_MODELS_DIR with kyutai-stt-1b-en_fr (+ parakeet test wav or TA_TEST_WAV_FR)"]
fn kyutai_streams_french() {
    let mut req = EngineRequest::new("kyutai-stt-1b-en_fr", model_dir("kyutai-stt-1b-en_fr"));
    if std::env::var_os("TA_TEST_GPU").is_some() {
        req.placement = LaunchPlacement {
            placement: Placement::Gpu,
            ..LaunchPlacement::default()
        };
    }
    let mut s = EngineRegistry.create_streaming(&req).unwrap();
    let audio = french_wav();
    for block in blocks(&audio, 2_560) {
        s.push_audio(block).unwrap();
    }
    let h = s.finish_utterance().unwrap();
    let text = text_of(&h.words);
    assert!(text.contains("pays"), "{text}");
    assert_eq!(h.stable_len, h.words.len());
    assert!(
        h.words
            .iter()
            .zip(h.words.iter().skip(1))
            .all(|(a, b)| a.t0 <= b.t0)
    );
}
