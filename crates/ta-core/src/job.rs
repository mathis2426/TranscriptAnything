use serde::{Deserialize, Serialize};

use crate::lang::LanguageProfile;
use crate::latency::LatencyPreset;
use crate::transcript::{Segment, Summary};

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
}
