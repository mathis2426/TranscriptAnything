//! Live latency presets (doc 06, §2.4). The UI slider maps to a value in
//! `[0, 1]`: 0 = Instant, 0.5 = Balanced, 1 = Accurate.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LatencyPreset {
    Instant,
    #[default]
    Balanced,
    Accurate,
}

impl LatencyPreset {
    pub fn slider_value(self) -> f32 {
        match self {
            LatencyPreset::Instant => 0.0,
            LatencyPreset::Balanced => 0.5,
            LatencyPreset::Accurate => 1.0,
        }
    }

    pub fn params(self) -> LiveParams {
        LiveParams::from_slider(self.slider_value())
    }
}

/// How the cleaning pass runs live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleaningMode {
    /// Rules live, LLM once at the end of the dictation.
    RulesLiveLlmAtEnd,
    /// Rules + small LLM on every sentence.
    LlmPerSentence,
    /// Rules + larger LLM on a two-sentence window.
    LlmTwoSentences,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LiveParams {
    /// Streaming chunk of pass 1, in ms.
    pub chunk_ms: u32,
    /// VAD silence that ends an utterance, in ms.
    pub end_silence_ms: u32,
    /// Forced cut of an utterance, in seconds.
    pub max_utterance_s: f32,
    /// Show the unstable tail of the hypothesis (greyed out).
    pub show_unstable_tail: bool,
    pub cleaning: CleaningMode,
    /// Targets, used by metrics and the "advanced" view.
    pub target_ttft_ms: u32,
    pub target_finalization_ms: u32,
}

const INSTANT: LiveParams = LiveParams {
    chunk_ms: 160,
    end_silence_ms: 300,
    max_utterance_s: 8.0,
    show_unstable_tail: true,
    cleaning: CleaningMode::RulesLiveLlmAtEnd,
    target_ttft_ms: 300,
    target_finalization_ms: 600,
};
const BALANCED: LiveParams = LiveParams {
    chunk_ms: 560,
    end_silence_ms: 550,
    max_utterance_s: 15.0,
    show_unstable_tail: true,
    cleaning: CleaningMode::LlmPerSentence,
    target_ttft_ms: 800,
    target_finalization_ms: 1500,
};
const ACCURATE: LiveParams = LiveParams {
    chunk_ms: 1120,
    end_silence_ms: 900,
    max_utterance_s: 25.0,
    show_unstable_tail: false,
    cleaning: CleaningMode::LlmTwoSentences,
    target_ttft_ms: 1500,
    target_finalization_ms: 3500,
};

/// Streaming chunk sizes supported by the streaming engines (multiples of 80 ms).
const CHUNK_STEP_MS: u32 = 80;

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_u32(a: u32, b: u32, t: f32) -> u32 {
    lerp(a as f32, b as f32, t).round() as u32
}

impl LiveParams {
    /// Interpolates between the three presets. `value` is clamped to `[0, 1]`.
    pub fn from_slider(value: f32) -> Self {
        let v = if value.is_nan() {
            0.5
        } else {
            value.clamp(0.0, 1.0)
        };
        let (a, b, t) = if v <= 0.5 {
            (INSTANT, BALANCED, v * 2.0)
        } else {
            (BALANCED, ACCURATE, (v - 0.5) * 2.0)
        };
        let chunk = lerp_u32(a.chunk_ms, b.chunk_ms, t);
        let chunk = ((chunk + CHUNK_STEP_MS / 2) / CHUNK_STEP_MS).max(1) * CHUNK_STEP_MS;
        // Discrete settings switch at the midpoint of each half.
        let first_half = t < 0.5;
        Self {
            chunk_ms: chunk,
            end_silence_ms: lerp_u32(a.end_silence_ms, b.end_silence_ms, t),
            max_utterance_s: lerp(a.max_utterance_s, b.max_utterance_s, t),
            show_unstable_tail: if first_half {
                a.show_unstable_tail
            } else {
                b.show_unstable_tail
            },
            cleaning: if first_half { a.cleaning } else { b.cleaning },
            target_ttft_ms: lerp_u32(a.target_ttft_ms, b.target_ttft_ms, t),
            target_finalization_ms: lerp_u32(a.target_finalization_ms, b.target_finalization_ms, t),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_match_spec() {
        assert_eq!(LatencyPreset::Instant.params(), INSTANT);
        assert_eq!(LatencyPreset::Balanced.params(), BALANCED);
        assert_eq!(LatencyPreset::Accurate.params(), ACCURATE);
    }

    #[test]
    fn slider_is_monotonic_and_chunk_aligned() {
        let mut prev = LiveParams::from_slider(0.0);
        for i in 1..=20 {
            let p = LiveParams::from_slider(i as f32 / 20.0);
            assert_eq!(p.chunk_ms % CHUNK_STEP_MS, 0);
            assert!(p.chunk_ms >= prev.chunk_ms);
            assert!(p.end_silence_ms >= prev.end_silence_ms);
            assert!(p.target_finalization_ms >= prev.target_finalization_ms);
            prev = p;
        }
    }

    #[test]
    fn slider_is_clamped() {
        assert_eq!(LiveParams::from_slider(-3.0), INSTANT);
        assert_eq!(LiveParams::from_slider(7.0), ACCURATE);
        assert_eq!(LiveParams::from_slider(f32::NAN), BALANCED);
    }
}
