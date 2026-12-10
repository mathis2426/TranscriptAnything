//! The Notion page of one library item: its « Compte rendu » (overview, key
//! points, decisions, actions with owner and due date, open questions),
//! then, if asked, the transcript with speakers and timestamps.

use ta_core::transcript::{ActionItem, Segment, SpeakerId, Transcript};

use crate::blocks::{Block, Document, Span};

/// Fixed texts of the page, in the language of the interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Labels {
    pub overview: &'static str,
    pub key_points: &'static str,
    pub decisions: &'static str,
    pub actions: &'static str,
    pub open_questions: &'static str,
    pub transcript: &'static str,
    /// Prefix of the owner of an action.
    pub owner: &'static str,
    /// Prefix of the due date of an action.
    pub due: &'static str,
    /// `{date}` is replaced.
    pub generated: &'static str,
}

impl Labels {
    pub fn french() -> Self {
        Self {
            overview: "Vue d'ensemble",
            key_points: "Points clés",
            decisions: "Décisions",
            actions: "Actions",
            open_questions: "Questions ouvertes",
            transcript: "Transcription",
            owner: "responsable",
            due: "échéance",
            generated: "Compte rendu du {date}, rédigé sur cet ordinateur par Transcript Anything (IA locale).",
        }
    }

    pub fn english() -> Self {
        Self {
            overview: "Overview",
            key_points: "Key points",
            decisions: "Decisions",
            actions: "Action items",
            open_questions: "Open questions",
            transcript: "Transcript",
            owner: "owner",
            due: "due",
            generated: "Summary of {date}, written on this computer by Transcript Anything (local AI).",
        }
    }

    /// French unless the language is English.
    pub fn for_language(language: &str) -> Self {
        if language.starts_with("en") {
            Self::english()
        } else {
            Self::french()
        }
    }
}

/// `75.4` → `01:15`, `3725.0` → `1:02:05` (floor of the seconds).
pub fn clock(secs: f64) -> String {
    let total = if secs.is_finite() && secs > 0.0 {
        secs.floor() as u64
    } else {
        0
    };
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn plain_list(blocks: &mut Vec<Block>, heading: &str, items: &[String]) {
    let items: Vec<&str> = items
        .iter()
        .map(|i| i.trim())
        .filter(|i| !i.is_empty())
        .collect();
    if items.is_empty() {
        return;
    }
    blocks.push(Block::Heading2(vec![Span::plain(heading)]));
    blocks.extend(
        items
            .into_iter()
            .map(|i| Block::bullet(vec![Span::plain(i)])),
    );
}

fn action_block(action: &ActionItem, labels: &Labels) -> Block {
    let mut text = action.what.trim().to_owned();
    let mut details = Vec::new();
    if let Some(owner) = action.owner.as_deref().filter(|o| !o.trim().is_empty()) {
        details.push(format!("{} : {}", labels.owner, owner.trim()));
    }
    if let Some(due) = action.due.as_deref().filter(|d| !d.trim().is_empty()) {
        details.push(format!("{} : {}", labels.due, due.trim()));
    }
    if !details.is_empty() {
        text.push_str(&format!(" ({})", details.join(", ")));
    }
    Block::ToDo {
        spans: vec![Span::plain(text)],
        checked: false,
    }
}

fn speaker_name(transcript: &Transcript, id: SpeakerId) -> Option<&str> {
    transcript
        .speakers
        .iter()
        .find(|s| s.id == id)
        .map(|s| s.name.as_deref().unwrap_or(&s.label))
        .filter(|n| !n.trim().is_empty())
}

fn segment_block(transcript: &Transcript, segment: &Segment) -> Option<Block> {
    let text = segment.clean();
    if text.trim().is_empty() {
        return None;
    }
    let mut head = Vec::new();
    if let Some(t0) = segment.t0() {
        head.push(clock(t0));
    }
    if let Some(name) = segment.speaker.and_then(|id| speaker_name(transcript, id)) {
        head.push(name.to_owned());
    }
    let mut spans = Vec::new();
    if !head.is_empty() {
        spans.push(Span::bold(head.join(" · ")));
        spans.push(Span::plain(" "));
    }
    spans.push(Span::plain(text.trim()));
    Some(Block::Paragraph(spans))
}

/// The page of a library item. `date` is already formatted. The summary
/// part is absent when the item has no summary; `include_transcript` adds
/// the transcript after it.
pub fn transcript_report(
    transcript: &Transcript,
    date: &str,
    include_transcript: bool,
    labels: &Labels,
) -> Document {
    let mut blocks = vec![Block::Paragraph(vec![Span::italic(
        labels.generated.replace("{date}", date),
    )])];
    if let Some(summary) = &transcript.summary {
        if !summary.overview.trim().is_empty() {
            blocks.push(Block::Heading2(vec![Span::plain(labels.overview)]));
            blocks.push(Block::Paragraph(vec![Span::plain(summary.overview.trim())]));
        }
        plain_list(&mut blocks, labels.key_points, &summary.key_points);
        plain_list(&mut blocks, labels.decisions, &summary.decisions);
        if summary.actions.iter().any(|a| !a.what.trim().is_empty()) {
            blocks.push(Block::Heading2(vec![Span::plain(labels.actions)]));
            blocks.extend(
                summary
                    .actions
                    .iter()
                    .filter(|a| !a.what.trim().is_empty())
                    .map(|a| action_block(a, labels)),
            );
        }
        plain_list(&mut blocks, labels.open_questions, &summary.open_questions);
    }
    if include_transcript {
        let paragraphs: Vec<Block> = transcript
            .segments
            .iter()
            .filter_map(|s| segment_block(transcript, s))
            .collect();
        if !paragraphs.is_empty() {
            blocks.push(Block::Divider);
            blocks.push(Block::Heading2(vec![Span::plain(labels.transcript)]));
            blocks.extend(paragraphs);
        }
    }
    Document {
        title: transcript.title.trim().to_owned(),
        blocks,
    }
}
