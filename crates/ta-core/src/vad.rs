//! Voice activity detection: cuts the audio stream into utterances
//! (doc 06, §2.2). Real implementation: Silero VAD (`ta-asr`).

use serde::{Deserialize, Serialize};

use crate::Result;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum VadEvent {
    /// Speech started at `t` seconds (stream time).
    SpeechStart { t: f64 },
    /// Speech ended at `t` after at least the configured silence.
    SpeechEnd { t: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VadConfig {
    /// Speech probability threshold in `[0, 1]`.
    pub threshold: f32,
    /// Silence that ends an utterance (from `LiveParams::end_silence_ms`).
    pub end_silence_ms: u32,
    /// Shorter speech bursts are ignored.
    pub min_speech_ms: u32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            threshold: 0.5,
            end_silence_ms: 550,
            min_speech_ms: 250,
        }
    }
}

/// Streaming VAD over mono 16 kHz samples. Time starts at 0 on creation or
/// [`Vad::reset`] and advances with the samples pushed.
pub trait Vad: Send {
    fn push(&mut self, samples: &[f32]) -> Result<Vec<VadEvent>>;
    /// Closes an open utterance at the end of the stream.
    fn flush(&mut self) -> Vec<VadEvent>;
    fn reset(&mut self);
}
