//! Speech-to-text engines and voice activity detection, behind the
//! `ta-core` contracts [`AsrEngine`](ta_core::asr::AsrEngine),
//! [`StreamingAsr`](ta_core::asr::StreamingAsr) and [`Vad`](ta_core::vad::Vad).
//!
//! | Engine (catalog id) | Contract | Runtime | Cargo feature |
//! |---|---|---|---|
//! | `silero-vad-v6` | `Vad` | sherpa-onnx | `sherpa` |
//! | `kyutai-stt-1b-en_fr` | `StreamingAsr` + `AsrEngine` | moshi / candle | `kyutai` (+ `--cfg ta_cuda`) |
//! | `nemotron-3.5-asr-streaming-0.6b` | `StreamingAsr` | sherpa-onnx | `sherpa` |
//! | `parakeet-tdt-0.6b-v3` | `AsrEngine` | sherpa-onnx | `sherpa` |
//! | `qwen3-asr-0.6b` | `AsrEngine` | sherpa-onnx | `sherpa` |
//! | `whisper-large-v3-turbo` | `AsrEngine` | whisper.cpp | `whisper` (+ `--cfg ta_cuda`) |
//!
//! The default build has no runtime: [`EngineRegistry`] then reports
//! "not compiled in this build". The pure parts (anti-drift [`guard`],
//! resampler, token → word conversion, result parsing) are always built.
//! See `crates/ta-asr/README.md` (build, CUDA, model files).

pub mod guard;
pub mod kyutai_config;
pub mod registry;
pub mod resample;
pub mod sentencepiece;
pub mod sherpa_json;
pub mod vad_events;
pub mod whisper_text;
pub mod words;

#[cfg(feature = "kyutai")]
pub mod kyutai;
#[cfg(feature = "sherpa")]
pub mod sherpa;
#[cfg(feature = "whisper")]
pub mod whisper;

pub use guard::{DriftGuardConfig, DriftReason, GuardDecision};
pub use registry::{EngineOptions, EngineRegistry, EngineRequest, EngineSpec};
