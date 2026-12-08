use serde::{Deserialize, Serialize};

use crate::Result;

/// Sample rate every engine consumes. Sources resample to this rate.
pub const ENGINE_SAMPLE_RATE: u32 = 16_000;

/// Which recording track a chunk belongs to. Meetings record the microphone
/// ("me") and system audio ("others") separately (ADR-005).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Track {
    Mic,
    System,
    File,
}

/// A block of mono `f32` samples in `[-1.0, 1.0]`.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioChunk {
    pub track: Track,
    pub sample_rate: u32,
    /// Start of the chunk, in seconds since the source was started. Consumers
    /// that combine several sources (e.g. the dual-track recorder) add the
    /// offset between the source start and the recording start.
    pub t0: f64,
    pub samples: Vec<f32>,
}

impl AudioChunk {
    pub fn duration(&self) -> f64 {
        self.samples.len() as f64 / f64::from(self.sample_rate)
    }
}

/// Description of a capture device or file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceInfo {
    pub id: String,
    pub name: String,
    pub track: Track,
}

/// Receives chunks as they are captured. Called from the capture thread:
/// implementations must return quickly (push into a ring buffer or channel).
pub type ChunkSink = Box<dyn FnMut(AudioChunk) + Send>;

/// A live or file audio source (microphone, system loopback, decoded file).
pub trait AudioSource: Send {
    fn info(&self) -> SourceInfo;
    /// Starts delivering chunks to `sink` until [`AudioSource::stop`] is called
    /// or the source ends.
    fn start(&mut self, sink: ChunkSink) -> Result<()>;
    fn stop(&mut self) -> Result<()>;
}
