//! Job orchestration, VAD, chunking and the 3-pass live pipeline.
//!
//! Live (spike S7, doc 06 §2.2): [`LivePipeline`] turns 16 kHz mono
//! [`ta_core::audio::AudioChunk`]s into `JobEvent::SegmentUpdated` revisions
//! (`Provisional` → `Final` → `Cleaned` → `Sealed`, increasing `rev`):
//!
//! 1. pass 1: [`ta_core::asr::StreamingAsr`] on `chunk_ms` blocks,
//!    LocalAgreement-2 stabilisation ([`stabilize`]);
//! 2. end of utterance: [`ta_core::vad::Vad`] silence or forced cut;
//! 3. pass 2: [`ta_core::asr::AsrEngine`] on the utterance plus context,
//!    aligned by timestamps;
//! 4. pass 3: a [`Cleaner`] ([`LlmCleaner`] adapts `ta_llm`), by edits;
//! 5. sealing `seal_after` after pass 2.
//!
//! Time comes from an injectable [`Clock`]; [`Scheduling::Manual`] plus
//! [`SimClock`] make every behaviour testable without threads or sleeps.
//! [`sim`] provides scripted engines for tests and the `live_sim` example.
//!
//! Files (lots 2.2 / 2.3): [`BatchJob`] transcribes a whole file — VAD,
//! segments, profile engine with the anti-drift guard — into a
//! [`ta_core::transcript::Transcript`] (see [`batch`]).

pub mod batch;
pub mod clean;
pub mod clock;
pub mod config;
pub mod events;
pub mod live;
pub mod metrics;
pub mod sim;
pub mod stabilize;
pub mod view;

pub use batch::{
    BatchAudio, BatchConfig, BatchEngines, BatchJob, BatchOutput, BatchReport, MemoryAudio,
    TranscriptMeta, WavAudio,
};
pub use clean::{CleanInput, CleanOutput, Cleaner, LlmCleaner};
pub use clock::{Clock, SimClock, SystemClock};
pub use config::{LiveConfig, SaturationPolicy, SessionMode, StabilityPolicy, parse_preset};
pub use events::{EventStream, LiveEvent, LiveWarning};
pub use live::{AudioSink, LiveEngines, LivePipeline, LiveReport, Scheduling};
pub use metrics::{LiveMetrics, Stats, UtteranceMetrics};
pub use view::TranscriptView;
