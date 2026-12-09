//! SRT and WebVTT. Long segments are split into readable cues (at most
//! [`MAX_CUE_CHARS`] characters, speaker name included, and [`MAX_CUE_SECS`]
//! seconds), using the word
//! timings, preferably after a sentence end.

use std::fmt::Write;

use ta_core::edit::{EditOp, validate_edits};
use ta_core::transcript::{Segment, Transcript, Word, join_words};

use crate::{ExportLang, ExportOptions, TextLayer, speaker_name};

pub const MAX_CUE_CHARS: usize = 84;
pub const MAX_CUE_SECS: f64 = 7.0;
/// Shortest cue duration written (a zero-length cue is not shown).
const MIN_CUE_SECS: f64 = 0.5;
/// Lines of a cue are wrapped at this width.
const LINE_CHARS: usize = 42;

/// One subtitle cue.
#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub t0: f64,
    pub t1: f64,
    pub speaker: Option<String>,
    pub text: String,
}

struct Token<'a> {
    text: &'a str,
    t0: f64,
    t1: f64,
}

/// Words of a segment in the chosen layer, with their timings. A replacement
/// takes the span of the words it replaces. `None` when the edits are
/// invalid (the cleaned text is then the verbatim, see `Segment::clean`).
fn tokens(segment: &Segment, layer: TextLayer) -> Option<Vec<Token<'_>>> {
    let words = &segment.words;
    fn token(w: &Word) -> Token<'_> {
        Token {
            text: w.text.as_str(),
            t0: w.t0,
            t1: w.t1,
        }
    }
    if layer == TextLayer::Verbatim || segment.edits.is_empty() {
        return Some(words.iter().map(token).collect());
    }
    validate_edits(words, &segment.edits, &[]).ok()?;
    let mut edits: Vec<_> = segment.edits.iter().collect();
    edits.sort_by_key(|e| e.span.start);
    let mut out = Vec::with_capacity(words.len());
    let mut i = 0;
    for e in edits {
        out.extend(words[i..e.span.start].iter().map(token));
        if let EditOp::Replace { with } = &e.op {
            let (t0, t1) = (words[e.span.start].t0, words[e.span.end - 1].t1);
            out.extend(with.iter().map(|w| Token {
                text: w.as_str(),
                t0,
                t1,
            }));
        }
        i = e.span.end;
    }
    out.extend(words[i..].iter().map(token));
    Some(out)
}

fn ends_sentence(word: &str) -> bool {
    word.ends_with(['.', '!', '?', '…'])
}

/// Cues of a transcript, in order.
pub fn cues(t: &Transcript, layer: TextLayer) -> Vec<Cue> {
    let mut out = Vec::new();
    for seg in &t.segments {
        let speaker = seg
            .speaker
            .and_then(|id| speaker_name(t, id))
            .map(String::from);
        let Some(tokens) = tokens(seg, layer) else {
            // Invalid edits: one cue with the (verbatim) cleaned text.
            if let (Some(t0), Some(t1)) = (seg.t0(), seg.t1()) {
                out.push(Cue {
                    t0,
                    t1,
                    speaker,
                    text: seg.clean(),
                });
            }
            continue;
        };
        // The speaker name is written in the cue too (SRT prefix, VTT voice).
        let budget = MAX_CUE_CHARS
            - speaker
                .as_ref()
                .map_or(0, |n| (n.chars().count() + 3).min(MAX_CUE_CHARS / 3));
        let mut start = 0;
        while start < tokens.len() {
            // Greedy: extend while the cue fits; remember the last sentence
            // and clause ends to cut there rather than mid-phrase.
            let mut end = start + 1;
            let mut sentence_end = None;
            let mut clause_end = None;
            while end < tokens.len() {
                let candidate = join_words(tokens[start..=end].iter().map(|w| w.text));
                if candidate.chars().count() > budget
                    || tokens[end].t1 - tokens[start].t0 > MAX_CUE_SECS
                {
                    break;
                }
                if ends_sentence(tokens[end - 1].text) {
                    sentence_end = Some(end);
                } else if tokens[end - 1].text.ends_with([',', ';', ':']) {
                    clause_end = Some(end);
                }
                end += 1;
            }
            if end < tokens.len()
                && let Some(cut) = sentence_end.or(clause_end).filter(|&c| c - start >= 3)
            {
                end = cut;
            }
            let text = join_words(tokens[start..end].iter().map(|w| w.text));
            if !text.trim().is_empty() {
                out.push(Cue {
                    t0: tokens[start].t0,
                    t1: tokens[end - 1].t1,
                    speaker: speaker.clone(),
                    text,
                });
            }
            start = end;
        }
    }
    // Readable durations, without overlapping the next cue.
    for i in 0..out.len() {
        let next = out.get(i + 1).map(|c| c.t0);
        let cue = &mut out[i];
        if cue.t1 - cue.t0 < MIN_CUE_SECS {
            cue.t1 = cue.t0 + MIN_CUE_SECS;
            if let Some(next) = next
                && next > cue.t0
            {
                cue.t1 = cue.t1.min(next);
            }
        }
    }
    out
}

/// Wraps `text` on spaces into lines of at most [`LINE_CHARS`] characters.
fn wrap(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= LINE_CHARS => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    // Two balanced lines read better than a full line and a short one.
    if lines.len() == 2 && text.chars().count() <= LINE_CHARS * 2 {
        let words: Vec<&str> = text.split_whitespace().collect();
        let total = text.chars().count();
        let mut best = (usize::MAX, 1);
        for cut in 1..words.len() {
            let first = words[..cut].join(" ").chars().count();
            let second = total - first - 1;
            if first <= LINE_CHARS && second <= LINE_CHARS {
                best = best.min((first.abs_diff(second), cut));
            }
        }
        if best.0 != usize::MAX {
            return format!(
                "{}\n{}",
                words[..best.1].join(" "),
                words[best.1..].join(" ")
            );
        }
    }
    lines.join("\n")
}

/// `HH:MM:SS` + `sep` + milliseconds.
fn timestamp(secs: f64, sep: char) -> String {
    let ms = if secs.is_finite() && secs > 0.0 {
        (secs * 1000.0).round() as u64
    } else {
        0
    };
    format!(
        "{:02}:{:02}:{:02}{sep}{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

pub fn srt(t: &Transcript, options: &ExportOptions) -> String {
    let colon = match options.lang {
        ExportLang::Fr => " :",
        ExportLang::En => ":",
    };
    let mut out = String::new();
    for (i, cue) in cues(t, options.layer).iter().enumerate() {
        let text = match &cue.speaker {
            Some(name) => format!("{name}{colon} {}", cue.text),
            None => cue.text.clone(),
        };
        let _ = write!(
            out,
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            timestamp(cue.t0, ','),
            timestamp(cue.t1, ','),
            wrap(&text)
        );
    }
    out
}

fn vtt_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn vtt(t: &Transcript, options: &ExportOptions) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for cue in cues(t, options.layer) {
        let text = vtt_escape(&wrap(&cue.text));
        let text = match &cue.speaker {
            // The voice tag ends at `>`: the name cannot hold one.
            Some(name) => format!("<v {}>{text}", vtt_escape(name).replace('\n', " ")),
            None => text,
        };
        let _ = write!(
            out,
            "{} --> {}\n{}\n\n",
            timestamp(cue.t0, '.'),
            timestamp(cue.t1, '.'),
            text
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps() {
        assert_eq!(timestamp(0.0, ','), "00:00:00,000");
        assert_eq!(timestamp(3725.4567, '.'), "01:02:05.457");
        assert_eq!(timestamp(-1.0, ','), "00:00:00,000");
    }

    #[test]
    fn wrap_balances_two_lines() {
        let text = "Bon côté roadmap on doit push la feature d'export avant la deadline du 15";
        let wrapped = wrap(text);
        let lines: Vec<&str> = wrapped.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|l| l.chars().count() <= LINE_CHARS));
        assert_eq!(lines.join(" "), text);
        assert_eq!(wrap("court"), "court");
    }
}
