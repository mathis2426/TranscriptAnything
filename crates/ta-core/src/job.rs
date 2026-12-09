use serde::{Deserialize, Serialize};

use crate::lang::LanguageProfile;
use crate::latency::LatencyPreset;
use crate::transcript::{Segment, Summary};

/// Why a running job degraded its behaviour (shown as a discreet notice).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobWarning {
    /// The LLM cleaning queue is saturated: rules now, LLM at the end.
    CleaningDeferred { queue_len: usize, threshold: usize },
    /// The LLM cleaning queue is saturated: rules only.
    CleaningDisabled { queue_len: usize, threshold: usize },
    /// The queue went back under half the threshold: live LLM again.
    CleaningResumed { queue_len: usize },
    /// An engine failed; the job fell back (pass-1 words, verbatim…).
    EngineError { pass: u8, error: String },
    /// Audio at an unexpected sample rate was dropped.
    UnsupportedAudio { sample_rate: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobKind {
    TranscribeFile { path: String },
    TranscribeUrl { url: String },
    Meeting,
    Dictation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobRequest {
    pub kind: JobKind,
    pub profile: LanguageProfile,
    pub latency: LatencyPreset,
    pub diarize: bool,
    pub summarize: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Downloading,
    Decoding,
    Transcribing,
    Diarizing,
    Cleaning,
    Summarizing,
    Saving,
}

/// Events streamed from the pipeline to the UI (as Tauri events) and to
/// other consumers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum JobEvent {
    Progress {
        job_id: String,
        stage: Stage,
        fraction: f32,
    },
    /// A live segment was created or revised (check `segment.rev`).
    SegmentUpdated {
        job_id: String,
        segment: Segment,
    },
    SummaryReady {
        job_id: String,
        summary: Summary,
    },
    Completed {
        job_id: String,
        transcript_id: String,
    },
    Failed {
        job_id: String,
        error: String,
    },
    /// Non-fatal degradation; `t_ms` is milliseconds since the job start.
    Warning {
        job_id: String,
        t_ms: f64,
        warning: JobWarning,
    },
    /// Dictation: the segment is a voice command ("efface ça", "scratch
    /// that") aimed at the previous injection, which the injector removes.
    ErasePreviousInjection {
        job_id: String,
        segment_id: u64,
    },
}

impl JobEvent {
    /// The segment carried by a `SegmentUpdated` event.
    pub fn segment(&self) -> Option<&Segment> {
        match self {
            JobEvent::SegmentUpdated { segment, .. } => Some(segment),
            _ => None,
        }
    }

    /// The warning carried by a `Warning` event.
    pub fn warning(&self) -> Option<&JobWarning> {
        match self {
            JobEvent::Warning { warning, .. } => Some(warning),
            _ => None,
        }
    }
}
