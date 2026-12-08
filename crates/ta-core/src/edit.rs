//! Cleaning edits (ADR-014): the cleaning pass never rewrites text freely. It
//! returns span deletions and constrained replacements over the verbatim words,
//! so it cannot hallucinate or translate, and the verbatim is always kept.

use serde::{Deserialize, Serialize};

use crate::transcript::{Word, join_words};
use crate::{Error, Result};

/// Half-open word range `[start, end)` in the verbatim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordSpan {
    pub start: usize,
    pub end: usize,
}

impl WordSpan {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditReason {
    /// "lundi, non pardon, mardi" → "mardi".
    SelfRepair,
    /// "euh", "um".
    Filler,
    /// "je je pense".
    Repetition,
    /// "efface ça" / "scratch that".
    VoiceCommand,
    /// Spelling fixed from the user glossary.
    Glossary,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditOp {
    Delete,
    /// Replace the span with these words. Each word must appear in the source
    /// words of the segment or in the glossary.
    Replace {
        with: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    #[serde(flatten)]
    pub op: EditOp,
    pub span: WordSpan,
    pub reason: EditReason,
}

impl Edit {
    pub fn delete(start: usize, end: usize, reason: EditReason) -> Self {
        Self {
            op: EditOp::Delete,
            span: WordSpan::new(start, end),
            reason,
        }
    }
}

fn normalize(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

/// Checks that `edits` are in range, do not overlap, and only replace with
/// words already present in `words` or in `glossary`.
pub fn validate_edits(words: &[Word], edits: &[Edit], glossary: &[String]) -> Result<()> {
    let mut spans: Vec<WordSpan> = edits.iter().map(|e| e.span).collect();
    spans.sort_by_key(|s| s.start);
    for s in &spans {
        if s.start >= s.end || s.end > words.len() {
            return Err(Error::InvalidEdit(format!(
                "span {}..{} out of range for {} words",
                s.start,
                s.end,
                words.len()
            )));
        }
    }
    for pair in spans.windows(2) {
        if pair[1].start < pair[0].end {
            return Err(Error::InvalidEdit(format!(
                "overlapping spans {}..{} and {}..{}",
                pair[0].start, pair[0].end, pair[1].start, pair[1].end
            )));
        }
    }
    let allowed: std::collections::HashSet<String> = words
        .iter()
        .map(|w| normalize(&w.text))
        .chain(glossary.iter().map(|g| normalize(g)))
        .collect();
    for e in edits {
        if let EditOp::Replace { with } = &e.op
            && let Some(w) = with.iter().find(|w| !allowed.contains(&normalize(w)))
        {
            return Err(Error::InvalidEdit(format!(
                "replacement word {w:?} is neither in the segment nor in the glossary"
            )));
        }
    }
    Ok(())
}

/// Applies validated `edits` to `words` and returns the cleaned text.
pub fn apply_edits(words: &[Word], edits: &[Edit], glossary: &[String]) -> Result<String> {
    validate_edits(words, edits, glossary)?;
    let mut sorted: Vec<&Edit> = edits.iter().collect();
    sorted.sort_by_key(|e| e.span.start);
    let mut out: Vec<&str> = Vec::with_capacity(words.len());
    let mut i = 0;
    for e in sorted {
        out.extend(words[i..e.span.start].iter().map(|w| w.text.as_str()));
        if let EditOp::Replace { with } = &e.op {
            out.extend(with.iter().map(String::as_str));
        }
        i = e.span.end;
    }
    out.extend(words[i..].iter().map(|w| w.text.as_str()));
    Ok(join_words(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<Word> {
        text.split(' ')
            .enumerate()
            .map(|(i, t)| Word::new(t, i as f64, i as f64 + 0.5))
            .collect()
    }

    #[test]
    fn self_repair_deletion() {
        let w = words("rendez-vous lundi , non pardon , mardi");
        let edits = [Edit::delete(1, 6, EditReason::SelfRepair)];
        assert_eq!(apply_edits(&w, &edits, &[]).unwrap(), "rendez-vous mardi");
    }

    #[test]
    fn code_switching_words_are_kept() {
        let w = words("euh on doit push la feature avant la deadline");
        let edits = [Edit::delete(0, 1, EditReason::Filler)];
        assert_eq!(
            apply_edits(&w, &edits, &[]).unwrap(),
            "on doit push la feature avant la deadline"
        );
    }

    #[test]
    fn replacement_cannot_introduce_new_words() {
        let w = words("on doit push la feature");
        let translate = Edit {
            op: EditOp::Replace {
                with: vec!["pousser".into()],
            },
            span: WordSpan::new(2, 3),
            reason: EditReason::Other,
        };
        assert!(apply_edits(&w, std::slice::from_ref(&translate), &[]).is_err());
        // Allowed when the word comes from the user glossary.
        assert_eq!(
            apply_edits(&w, &[translate], &["pousser".into()]).unwrap(),
            "on doit pousser la feature"
        );
    }

    #[test]
    fn rejects_overlap_and_out_of_range() {
        let w = words("a b c d");
        let overlap = [
            Edit::delete(0, 2, EditReason::Filler),
            Edit::delete(1, 3, EditReason::Filler),
        ];
        assert!(validate_edits(&w, &overlap, &[]).is_err());
        assert!(validate_edits(&w, &[Edit::delete(2, 9, EditReason::Filler)], &[]).is_err());
        assert!(validate_edits(&w, &[Edit::delete(2, 2, EditReason::Filler)], &[]).is_err());
    }

    #[test]
    fn edits_round_trip_as_json() {
        let e = Edit::delete(2, 5, EditReason::SelfRepair);
        let json = serde_json::to_string(&e).unwrap();
        assert_eq!(
            json,
            r#"{"op":"delete","span":{"start":2,"end":5},"reason":"self_repair"}"#
        );
        assert_eq!(serde_json::from_str::<Edit>(&json).unwrap(), e);
    }
}
