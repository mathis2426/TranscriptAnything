//! Configuration of Kyutai STT models (`config.json` of
//! `kyutai/stt-1b-en_fr-candle`). Pure: parsed and tested without the
//! `kyutai` feature.
//!
//! Field names follow Kyutai's official Rust example
//! (`delayed-streams-modeling/stt-rs`); the built-in default reproduces the
//! values of `configs/config-stt-en_fr-hf.toml` used by `moshi-server`.

use serde::{Deserialize, Serialize};
use ta_core::Result;

/// Mimi codec: 24 kHz, one frame of 1920 samples = 80 ms (12.5 Hz).
pub const KYUTAI_SAMPLE_RATE: u32 = 24_000;
pub const KYUTAI_FRAME: usize = 1_920;
pub const KYUTAI_FRAME_RATE: f64 = 12.5;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SttConfig {
    /// Silence prepended to the audio before decoding.
    #[serde(default)]
    pub audio_silence_prefix_seconds: f64,
    /// Delay between the audio and the text stream (≈ 0.5 s for en_fr).
    pub audio_delay_seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KyutaiConfig {
    pub mimi_name: String,
    pub tokenizer_name: String,
    /// Audio codebook size.
    pub card: usize,
    /// Text vocabulary size.
    pub text_card: usize,
    pub dim: usize,
    /// Audio codebooks used.
    pub n_q: usize,
    pub context: usize,
    pub max_period: f64,
    pub num_heads: usize,
    pub num_layers: usize,
    pub causal: bool,
    pub stt_config: SttConfig,
}

impl KyutaiConfig {
    /// `kyutai/stt-1b-en_fr-candle`, used when `config.json` is absent.
    pub fn stt_1b_en_fr() -> Self {
        Self {
            mimi_name: "mimi-pytorch-e351c8d8@125.safetensors".into(),
            tokenizer_name: "tokenizer_en_fr_audio_8000.model".into(),
            card: 2048,
            text_card: 8000,
            dim: 2048,
            n_q: 32,
            context: 750,
            max_period: 100_000.0,
            num_heads: 16,
            num_layers: 16,
            causal: true,
            stt_config: SttConfig {
                audio_silence_prefix_seconds: 0.0,
                audio_delay_seconds: 0.5,
            },
        }
    }

    pub fn parse(json: &str) -> Result<Self> {
        Ok(serde_json::from_str(json)?)
    }

    /// Text delay in model steps (`asr_delay_in_tokens`).
    pub fn delay_steps(&self) -> usize {
        (self.stt_config.audio_delay_seconds * KYUTAI_FRAME_RATE) as usize
    }

    /// Silence prefix in 24 kHz samples.
    pub fn prefix_samples(&self) -> usize {
        (self.stt_config.audio_silence_prefix_seconds * f64::from(KYUTAI_SAMPLE_RATE)) as usize
    }

    /// Silence to push after the last word so the delayed text comes out:
    /// the delay plus one second, as in Kyutai's example.
    pub fn flush_samples(&self) -> usize {
        ((self.stt_config.audio_delay_seconds + 1.0) * f64::from(KYUTAI_SAMPLE_RATE)) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_official_config_shape() {
        // Keys of stt-rs `Config`; extra keys are ignored.
        let json = r#"{
            "mimi_name": "mimi-pytorch-e351c8d8@125.safetensors",
            "tokenizer_name": "tokenizer_en_fr_audio_8000.model",
            "card": 2048, "text_card": 8000, "dim": 2048, "n_q": 32,
            "context": 750, "max_period": 100000, "num_heads": 16,
            "num_layers": 16, "causal": true, "model_type": "stt",
            "stt_config": {"audio_silence_prefix_seconds": 0.0, "audio_delay_seconds": 0.5}
        }"#;
        let c = KyutaiConfig::parse(json).unwrap();
        assert_eq!(c, KyutaiConfig::stt_1b_en_fr());
        assert_eq!(c.delay_steps(), 6, "moshi-server asr_delay_in_tokens");
        assert_eq!(c.prefix_samples(), 0);
        assert_eq!(c.flush_samples(), 36_000);
        assert!(KyutaiConfig::parse("{}").is_err());
    }
}
