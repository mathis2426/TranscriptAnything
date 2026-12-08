use serde::{Deserialize, Serialize};

use crate::Result;
use crate::transcript::SpeakerId;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DiarizeOptions {
    /// Known number of speakers, if the user gave it.
    pub num_speakers: Option<u32>,
    pub min_speakers: Option<u32>,
    pub max_speakers: Option<u32>,
}

/// "Who spoke when".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeakerTurn {
    pub t0: f64,
    pub t1: f64,
    pub speaker: SpeakerId,
}

pub trait Diarizer: Send + Sync {
    /// `samples` are mono at [`crate::audio::ENGINE_SAMPLE_RATE`].
    fn diarize(&self, samples: &[f32], opts: &DiarizeOptions) -> Result<Vec<SpeakerTurn>>;
}

/// A voice embedding, for voice enrolment (V2).
pub trait SpeakerEmbedder: Send + Sync {
    fn embed(&self, samples: &[f32]) -> Result<Vec<f32>>;
}
