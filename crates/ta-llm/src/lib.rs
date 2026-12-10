//! Local LLM for Transcript Anything (ADR-006, ADR-014, spike S3).
//!
//! - [`OpenAiCompatClient`]: blocking [`ta_core::llm::LlmClient`] for an
//!   OpenAI-compatible endpoint, loopback only unless the user explicitly
//!   enables a LAN endpoint ([`EndpointPolicy`], ADR-012).
//! - [`LlamaServer`]: the llama-server sidecar, started from a placement plan
//!   (GPU / hybrid / CPU / mmap, MoE experts in RAM) on a random loopback
//!   port, killed with the app.
//! - [`runtime`]: the pinned official llama.cpp release the app downloads
//!   llama-server from, on demand.
//! - [`clean`]: cleaning by edits (deterministic rules, then LLM span
//!   deletions validated by [`ta_core::edit::validate_edits`]).
//! - [`summary`]: map-reduce summary (meeting, video...) into a
//!   [`ta_core::transcript::Summary`].
//! - [`course`]: the prioritised course sheet of a project (ideas of each
//!   source, scored chapters, concept map, checklist).
//! - [`project`]: digests of documents, themes of each source and the
//!   project synthesis ([`ta_core::project`]).
//!
//! No network call leaves the machine: requests only go to the validated
//! endpoint, without proxy or redirects.

pub mod clean;
pub mod client;
pub mod course;
pub mod endpoint;
pub mod project;
pub mod runtime;
pub mod server;
pub mod summary;

pub use clean::{
    CleanMode, CleanOptions, CleanReport, LlmOutcome, clean_segment, clean_segment_report,
};
pub use client::{ChatResponse, ClientConfig, Health, OpenAiCompatClient, Timings, Usage};
pub use endpoint::{EndpointPolicy, check_endpoint};
pub use server::{
    LlamaServer, LlamaServerConfig, LoadMode, MoeOffload, Placement, ServerCli, build_args,
};
pub use summary::{
    SummaryOptions, SummaryOutcome, SummaryProgress, summarize_segments, summarize_segments_with,
    summarize_transcript,
};
