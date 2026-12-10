//! Projects: several sources (videos, recordings, documents, web pages)
//! digested together into one report grouped by themes.
//!
//! Added after the first contract (additive only): nothing else in
//! `ta-core` depends on it. The pipeline is hierarchical so that a small
//! local LLM (8 k context) can follow it:
//!
//! 1. each source gets a [`SourceDigest`] (from the transcript [`Summary`]
//!    or from the document text), cached;
//! 2. each digest is grouped into source [`Theme`]s whose points cite
//!    [`Anchor`]s (timestamp, page, heading), cached;
//! 3. the project [`ProjectSynthesis`] merges the source themes (only this
//!    step re-runs when a source is added or removed).
//!
//! [`Summary`]: crate::transcript::Summary

use serde::{Deserialize, Serialize};

/// Where a point comes from inside its source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Anchor {
    /// Seconds since the start of a video or recording.
    Time { t: f64 },
    /// Page of a document, from 1.
    Page { page: u32 },
    /// Heading of the section of a document or web page.
    Heading { title: String },
}

impl Anchor {
    /// Short label: `12:34`, `p. 3`, the heading itself.
    pub fn label(&self) -> String {
        match self {
            Anchor::Time { t } => {
                let s = t.max(0.0).round() as u64;
                if s >= 3600 {
                    format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
                } else {
                    format!("{}:{:02}", s / 60, s % 60)
                }
            }
            Anchor::Page { page } => format!("p. {page}"),
            Anchor::Heading { title } => title.clone(),
        }
    }
}

/// One note of a source digest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DigestNote {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
}

/// What one source says, in short: the input of the theme grouping.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceDigest {
    pub overview: String,
    pub notes: Vec<DigestNote>,
}

/// A point cited in a theme: which source, where in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceRef {
    /// Id of the project source.
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyPoint {
    pub text: String,
    pub refs: Vec<SourceRef>,
}

/// Key points about one topic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    pub title: String,
    /// One or two sentences, may be empty.
    #[serde(default)]
    pub summary: String,
    pub points: Vec<KeyPoint>,
}

/// One part of the overall outline (« trame »).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutlineItem {
    pub title: String,
    #[serde(default)]
    pub points: Vec<String>,
}

/// The project report.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectSynthesis {
    pub overview: String,
    pub themes: Vec<Theme>,
    pub outline: Vec<OutlineItem>,
    /// RFC 3339.
    pub generated_at: String,
    /// The sources it was made from.
    pub source_ids: Vec<String>,
    /// Written without the LLM (its answer was invalid or too long).
    #[serde(default)]
    pub fallback: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_have_short_labels_and_tagged_json() {
        assert_eq!(Anchor::Time { t: 754.4 }.label(), "12:34");
        assert_eq!(Anchor::Time { t: 3725.0 }.label(), "1:02:05");
        assert_eq!(Anchor::Page { page: 3 }.label(), "p. 3");
        let json = serde_json::to_value(Anchor::Page { page: 2 }).unwrap();
        assert_eq!(json, serde_json::json!({"kind": "page", "page": 2}));
        let r: SourceRef = serde_json::from_str(r#"{"source_id":"s"}"#).unwrap();
        assert_eq!(r.anchor, None);
    }
}
