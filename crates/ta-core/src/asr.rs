use serde::{Deserialize, Serialize};

use crate::Result;
use crate::lang::{Lang, LanguageProfile};
use crate::transcript::Word;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    /// Catalog id of the model, e.g. `"kyutai-stt-1b-en_fr"`.
    pub model_id: String,
    pub languages: Vec<Lang>,
    /// Whether the engine handles FR/EN code-switching inside a sentence.
    pub code_switching: bool,
    pub streaming: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AsrOptions {
    pub profile: LanguageProfile,
    /// Text of the previous utterances, used as decoding context.
    pub context: Option<String>,
    /// User glossary (names, jargon), used for biasing when supported.
    pub glossary: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AsrOutput {
    pub words: Vec<Word>,
    /// Main language detected, when the engine reports it.
    pub detected_lang: Option<Lang>,
    pub avg_confidence: Option<f32>,
}

/// Batch engine: transcribes a whole utterance or file (pass 2, file mode).
pub trait AsrEngine: Send + Sync {
    fn info(&self) -> EngineInfo;
    /// `samples` are mono at [`crate::audio::ENGINE_SAMPLE_RATE`]. `t0` is the
    /// offset of the first sample; returned word timings include it.
    fn transcribe(&self, samples: &[f32], t0: f64, opts: &AsrOptions) -> Result<AsrOutput>;
}

/// A streaming hypothesis (pass 1).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Hypothesis {
    pub words: Vec<Word>,
    /// Number of leading words that will not change any more.
    pub stable_len: usize,
}

/// Streaming engine: one instance per live stream (pass 1).
///
/// **Timing rule**: word times in a [`Hypothesis`] are in seconds relative
/// to the first sample pushed since the engine was created or last
/// [`StreamingAsr::reset`] (i.e. relative to the current utterance). The
/// caller, which knows where that sample sits in the stream, adds the offset
/// to get stream time. Batch engines ([`AsrEngine`]) instead receive `t0`
/// and return stream time directly.
pub trait StreamingAsr: Send {
    fn info(&self) -> EngineInfo;
    /// Feeds audio. Returns the updated hypothesis of the current utterance
    /// when it changed.
    fn push_audio(&mut self, samples: &[f32]) -> Result<Option<Hypothesis>>;
    /// Ends the current utterance and returns its last hypothesis.
    fn finish_utterance(&mut self) -> Result<Hypothesis>;
    fn reset(&mut self);
}
