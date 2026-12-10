//! Shared domain types and engine contracts for Transcript Anything.
//!
//! Every other crate codes against the traits defined here. Changing a contract
//! is an orchestrator decision (see `docs/05-orchestration-agents.md`).
//!
//! Threading model: engine traits are synchronous and are expected to run on
//! dedicated worker threads (inference is CPU/GPU bound). Async orchestration
//! lives in `ta-pipeline`.

pub mod asr;
pub mod audio;
pub mod cancel;
pub mod diarize;
pub mod edit;
pub mod error;
pub mod job;
pub mod lang;
pub mod latency;
pub mod llm;
pub mod placement;
pub mod project;
pub mod transcript;
pub mod vad;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use error::{Error, Result};
