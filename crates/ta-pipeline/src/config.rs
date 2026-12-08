//! Configuration of a live session, derived from a latency preset
//! (doc 06, §2.4) and the session mode (doc 06, §2.5).

use std::time::Duration;

use serde::{Deserialize, Serialize};
use ta_core::audio::{ENGINE_SAMPLE_RATE, Track};
use ta_core::lang::LanguageProfile;
use ta_core::latency::{CleaningMode, LatencyPreset, LiveParams};
use ta_core::vad::VadConfig;

/// Dictation (text injected elsewhere) or meeting (everything stays
/// revisable in the app).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    Dictation,
    #[default]
    Meeting,
}

impl SessionMode {
    pub fn clean_mode(self) -> ta_llm::CleanMode {
        match self {
            SessionMode::Dictation => ta_llm::CleanMode::Dictation,
            SessionMode::Meeting => ta_llm::CleanMode::Meeting,
        }
    }
}

/// How the LocalAgreement-2 prefix and the engine `stable_len` combine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StabilityPolicy {
    /// A word is stable when the engine says so OR two successive
    /// hypotheses agree on it (faster, a few more revisions).
    Union,
    /// A word is stable only when the engine says so AND two successive
    /// hypotheses agree on it (slower, almost no revision).
    Intersection,
}

/// What to do when the cleaning queue is saturated (doc 06, §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaturationPolicy {
    /// Rules now, LLM at the end of the session.
    Defer,
    /// Rules only, no LLM for the overflowing segments.
    Disable,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveConfig {
    /// Id copied into every [`ta_core::job::JobEvent`].
    pub job_id: String,
    pub track: Track,
    pub params: LiveParams,
    /// `"instant" | "balanced" | "accurate"` when built from a preset; used
    /// in the bench JSONL meta lines.
    pub preset_label: Option<String>,
    pub mode: SessionMode,
    pub profile: LanguageProfile,
    pub stability: StabilityPolicy,
    /// Previous utterances given to pass 2 as decoding context.
    pub context_utterances: usize,
    /// Whether pass 2 receives the glossary.
    pub pass2_glossary: bool,
    pub glossary: Vec<String>,
    /// Audio kept before/after the VAD bounds for pass 2, in seconds.
    pub pad_s: f64,
    /// A segment is sealed this long after pass 2 (doc 06, §2.5).
    pub seal_after: Duration,
    /// Pending LLM cleanings above which cleaning is deferred/disabled.
    pub clean_queue_threshold: usize,
    pub saturation: SaturationPolicy,
    /// Speech shorter than this, with no pass-1 word, is ignored.
    pub min_utterance_s: f64,
}

impl LiveConfig {
    /// Derives the configuration from raw (possibly slider-interpolated)
    /// parameters.
    pub fn from_params(params: LiveParams, mode: SessionMode) -> Self {
        let (context_utterances, pass2_glossary) = match params.cleaning {
            CleaningMode::RulesLiveLlmAtEnd => (0, false),
            CleaningMode::LlmPerSentence => (1, false),
            CleaningMode::LlmTwoSentences => (2, true),
        };
        Self {
            job_id: "live".into(),
            track: Track::Mic,
            params,
            preset_label: None,
            mode,
            profile: LanguageProfile::default(),
            // Intersection needs two hypotheses: with 1120 ms blocks the
            // first stable word would come after ~2.2 s, above the 1.5 s
            // TTFT target of "Accurate". Committed words never change in
            // pass 1 anyway (see `stabilize`).
            stability: StabilityPolicy::Union,
            context_utterances,
            pass2_glossary,
            glossary: Vec::new(),
            pad_s: 0.2,
            seal_after: Duration::from_secs(5),
            clean_queue_threshold: 3,
            saturation: SaturationPolicy::Defer,
            min_utterance_s: 0.15,
        }
    }

    pub fn preset(preset: LatencyPreset, mode: SessionMode) -> Self {
        let mut cfg = Self::from_params(preset.params(), mode);
        cfg.preset_label = Some(preset_label(preset).into());
        cfg
    }

    /// VAD configuration matching `params.end_silence_ms`. The VAD is built
    /// by the caller (Silero in production) with this configuration.
    pub fn vad_config(&self) -> VadConfig {
        VadConfig {
            end_silence_ms: self.params.end_silence_ms,
            ..VadConfig::default()
        }
    }

    /// Size of a pass-1 block, in samples.
    pub fn chunk_samples(&self) -> usize {
        (ENGINE_SAMPLE_RATE as usize * self.params.chunk_ms.max(10) as usize) / 1000
    }

    pub fn uses_live_llm(&self) -> bool {
        self.params.cleaning != CleaningMode::RulesLiveLlmAtEnd
    }
}

pub fn preset_label(preset: LatencyPreset) -> &'static str {
    match preset {
        LatencyPreset::Instant => "instant",
        LatencyPreset::Balanced => "balanced",
        LatencyPreset::Accurate => "accurate",
    }
}

/// Parses `instant | balanced | accurate` (also `instantane`, `equilibre`,
/// `precis`).
pub fn parse_preset(s: &str) -> Option<LatencyPreset> {
    match s.to_lowercase().as_str() {
        "instant" | "instantane" | "instantané" => Some(LatencyPreset::Instant),
        "balanced" | "equilibre" | "équilibré" => Some(LatencyPreset::Balanced),
        "accurate" | "precis" | "précis" => Some(LatencyPreset::Accurate),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_derive_distinct_settings() {
        let i = LiveConfig::preset(LatencyPreset::Instant, SessionMode::Dictation);
        let a = LiveConfig::preset(LatencyPreset::Accurate, SessionMode::Dictation);
        assert_eq!(i.chunk_samples(), 2560);
        assert_eq!(a.chunk_samples(), 17920);
        assert_eq!(a.stability, StabilityPolicy::Union);
        assert!(i.params.show_unstable_tail && !a.params.show_unstable_tail);
        assert!(!i.uses_live_llm() && a.uses_live_llm());
        assert_eq!(i.vad_config().end_silence_ms, 300);
        assert_eq!(a.context_utterances, 2);
        assert_eq!(parse_preset("Précis"), Some(LatencyPreset::Accurate));
    }
}
