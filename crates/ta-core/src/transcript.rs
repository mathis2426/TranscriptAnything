use serde::{Deserialize, Serialize};

use crate::audio::Track;
use crate::edit::Edit;
use crate::lang::{Lang, LanguageProfile};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SpeakerId(pub u32);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Speaker {
    pub id: SpeakerId,
    /// Automatic label, e.g. "Speaker 2".
    pub label: String,
    /// Name given by the user or by voice enrolment (V2).
    pub name: Option<String>,
    pub track: Option<Track>,
}

/// A recognised word with its timing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    /// Seconds since the recording started.
    pub t0: f64,
    pub t1: f64,
    pub confidence: Option<f32>,
    /// Language of this word, when the engine reports it (code-switching).
    pub lang: Option<Lang>,
}

impl Word {
    pub fn new(text: impl Into<String>, t0: f64, t1: f64) -> Self {
        Self {
            text: text.into(),
            t0,
            t1,
            confidence: None,
            lang: None,
        }
    }
}

/// Life cycle of a live segment (doc 06, §2.2–2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentState {
    /// Pass 1: streaming hypothesis, may still change.
    Provisional,
    /// Pass 2: final verbatim of the utterance.
    Final,
    /// Pass 3: rules and LLM edits applied.
    Cleaned,
    /// No more visual revisions.
    Sealed,
}

/// One utterance. `words` is the verbatim and is the source of truth; `edits`
/// describe the cleaned layer (ADR-014).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub id: u64,
    /// Incremented on every revision so the UI can ignore stale events.
    pub rev: u32,
    pub state: SegmentState,
    pub track: Track,
    pub speaker: Option<SpeakerId>,
    pub words: Vec<Word>,
    /// Number of leading words that will not change any more (pass 1 stability).
    pub stable_len: usize,
    pub edits: Vec<Edit>,
}

impl Segment {
    pub fn t0(&self) -> Option<f64> {
        self.words.first().map(|w| w.t0)
    }

    pub fn t1(&self) -> Option<f64> {
        self.words.last().map(|w| w.t1)
    }

    /// The verbatim text, words joined by spaces.
    pub fn verbatim(&self) -> String {
        join_words(self.words.iter().map(|w| w.text.as_str()))
    }

    /// The cleaned text: verbatim with `edits` applied. Invalid edits are
    /// ignored and the verbatim is returned (fail-safe).
    pub fn clean(&self) -> String {
        crate::edit::apply_edits(&self.words, &self.edits, &[]).unwrap_or_else(|_| self.verbatim())
    }
}

/// Joins tokens with spaces, without a space before `,` `.` `)` `]` `…`.
/// French typography keeps the space before `? ! ; :`, so those are untouched.
pub fn join_words<'a>(words: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for w in words {
        let no_space = w.starts_with([',', '.', ')', ']', '…']);
        if !out.is_empty() && !no_space {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

/// Where a transcript came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceKind {
    Meeting,
    Dictation,
    File {
        path: String,
    },
    /// Legacy: YouTube imports made before that feature was removed. Kept
    /// so existing libraries still load; never produced any more.
    Url {
        url: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chapter {
    pub title: String,
    pub t0: f64,
    pub t1: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionItem {
    pub what: String,
    pub owner: Option<String>,
    pub due: Option<String>,
    /// Timestamp of the utterance the action comes from.
    pub t: Option<f64>,
}

/// One timed part of a summary (« Déroulé »): what is said between `t0`
/// and `t1`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SummarySection {
    pub t0: f64,
    pub t1: f64,
    /// A few words (topics of the part), may be empty.
    pub title: String,
    /// What the part says, in 1 to 4 sentences.
    pub text: String,
}

/// Structured summary produced by the LLM (map-reduce, doc 02 §3.3).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub overview: String,
    pub key_points: Vec<String>,
    pub decisions: Vec<String>,
    pub actions: Vec<ActionItem>,
    pub open_questions: Vec<String>,
    /// Timed outline, in order (added after the first contract: absent in
    /// older JSON).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<SummarySection>,
}

/// How the text of a transcript was produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Provenance {
    /// Speech recognition on this computer.
    Asr {
        /// Catalog id of the transcription model.
        model: String,
    },
    /// Legacy: YouTube subtitles, from before that feature was removed.
    /// Kept so existing libraries still load; never produced any more.
    Subtitles {
        engine: String,
        #[serde(default)]
        automatic: bool,
        #[serde(default)]
        lang: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub id: String,
    pub title: String,
    pub source: SourceKind,
    /// RFC 3339 creation time.
    pub created_at: String,
    pub duration: f64,
    pub profile: LanguageProfile,
    pub speakers: Vec<Speaker>,
    pub segments: Vec<Segment>,
    pub chapters: Vec<Chapter>,
    pub summary: Option<Summary>,
    /// How the text was produced (added after the first contract: absent
    /// in older JSON).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<Provenance>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_json_without_provenance_or_sections_still_reads() {
        let json = r#"{"id":"t","title":"x","source":{"kind":"dictation"},
            "created_at":"2026-12-09T10:00:00Z","duration":1.0,
            "profile":{"kind":"french"},"speakers":[],"segments":[],"chapters":[],
            "summary":{"overview":"o","key_points":[],"decisions":[],"actions":[],
            "open_questions":[]}}"#;
        let t: Transcript = serde_json::from_str(json).unwrap();
        assert_eq!(t.provenance, None);
        assert!(t.summary.as_ref().unwrap().sections.is_empty());
        // Written back without the new fields while they are empty.
        let back = serde_json::to_value(&t).unwrap();
        assert!(back.get("provenance").is_none());
        assert!(back["summary"].get("sections").is_none());
    }

    #[test]
    fn provenance_json_shape() {
        let asr = Provenance::Asr {
            model: "parakeet-tdt-0.6b-v3".into(),
        };
        assert_eq!(serde_json::to_value(&asr).unwrap()["kind"], "asr");
    }
}

#[cfg(test)]
mod legacy_tests {
    use super::*;

    #[test]
    fn transcripts_from_removed_youtube_import_still_load() {
        let src: SourceKind =
            serde_json::from_str(r#"{"kind":"url","url":"https://example.com/v"}"#).unwrap();
        assert_eq!(
            src,
            SourceKind::Url {
                url: "https://example.com/v".into()
            }
        );
        let p: Provenance = serde_json::from_str(
            r#"{"kind":"subtitles","engine":"youtube-subtitles","automatic":true,"lang":"fr"}"#,
        )
        .unwrap();
        assert!(matches!(
            p,
            Provenance::Subtitles {
                automatic: true,
                ..
            }
        ));
    }
}
