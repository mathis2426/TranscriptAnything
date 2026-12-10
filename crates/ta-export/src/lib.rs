//! Exports of a [`Transcript`]: Markdown, plain text, SRT, WebVTT and JSON.
//!
//! Pure functions, no I/O: the caller writes the returned text where the
//! user asked. Speaker names (or labels) and timestamps are written when the
//! transcript has them; Markdown also gets the summary and chapters.
//!
//! The text of a segment is its cleaned layer by default (verbatim when it
//! has no edits), like the app shows it; [`TextLayer::Verbatim`] exports the
//! raw words. DOCX is not implemented yet.

pub mod course;
mod subtitles;
mod text;

use serde::{Deserialize, Serialize};
use ta_core::transcript::{Segment, SpeakerId, Transcript};

pub use subtitles::{Cue, cues};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Markdown,
    Txt,
    Srt,
    Vtt,
    Json,
}

impl Format {
    pub const ALL: [Format; 5] = [
        Format::Markdown,
        Format::Txt,
        Format::Srt,
        Format::Vtt,
        Format::Json,
    ];

    pub fn extension(self) -> &'static str {
        match self {
            Format::Markdown => "md",
            Format::Txt => "txt",
            Format::Srt => "srt",
            Format::Vtt => "vtt",
            Format::Json => "json",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Format::Markdown => "text/markdown",
            Format::Txt => "text/plain",
            Format::Srt => "application/x-subrip",
            Format::Vtt => "text/vtt",
            Format::Json => "application/json",
        }
    }

    /// Name shown in a save dialog filter.
    pub fn label(self) -> &'static str {
        match self {
            Format::Markdown => "Markdown",
            Format::Txt => "Texte",
            Format::Srt => "SubRip (SRT)",
            Format::Vtt => "WebVTT",
            Format::Json => "JSON",
        }
    }
}

/// Which text of a segment is exported.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextLayer {
    /// Edits applied (fillers, self-repairs removed), as displayed.
    #[default]
    Clean,
    /// The recognised words, unchanged.
    Verbatim,
}

/// Language of the headings and labels written by the exporter (the
/// transcript text itself is never translated).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportLang {
    #[default]
    Fr,
    En,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportOptions {
    #[serde(default)]
    pub layer: TextLayer,
    #[serde(default)]
    pub lang: ExportLang,
}

/// Exports `transcript` in `format`.
pub fn export(transcript: &Transcript, format: Format, options: &ExportOptions) -> String {
    match format {
        Format::Markdown => text::markdown(transcript, options),
        Format::Txt => text::plain(transcript, options),
        Format::Srt => subtitles::srt(transcript, options),
        Format::Vtt => subtitles::vtt(transcript, options),
        Format::Json => json(transcript),
    }
}

/// The transcript itself (the `ta-core` JSON shape), pretty-printed: it can
/// be read back as a `Transcript`.
pub fn json(transcript: &Transcript) -> String {
    let mut out = serde_json::to_string_pretty(transcript)
        .expect("a Transcript always serialises (no maps with non-string keys)");
    out.push('\n');
    out
}

/// A file name for the export: the title without characters that file
/// systems refuse, then the extension (`Point hebdo : budget` →
/// `Point hebdo - budget.md`).
pub fn file_name(transcript: &Transcript, format: Format) -> String {
    let mut name = String::new();
    for c in transcript.title.chars() {
        let c = match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_control() => ' ',
            c => c,
        };
        let last_space = name.ends_with(' ') || name.is_empty();
        if !(c == ' ' && last_space) {
            name.push(c);
        }
    }
    let name: String = name.chars().take(80).collect();
    // Windows refuses names ending with a dot or a space.
    let mut name = name
        .trim_matches(|c: char| c == ' ' || c == '.')
        .to_string();
    if !name.chars().any(char::is_alphanumeric) {
        name = "transcription".into();
    }
    format!("{name}.{}", format.extension())
}

/// Text of a segment in the chosen layer.
pub fn segment_text(segment: &Segment, layer: TextLayer) -> String {
    match layer {
        TextLayer::Clean => segment.clean(),
        TextLayer::Verbatim => segment.verbatim(),
    }
}

/// Display name of a speaker: the given name, else the automatic label.
pub fn speaker_name(transcript: &Transcript, id: SpeakerId) -> Option<&str> {
    transcript
        .speakers
        .iter()
        .find(|s| s.id == id)
        .map(|s| s.name.as_deref().unwrap_or(&s.label))
        .filter(|n| !n.trim().is_empty())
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

/// `2820.0` → `47 min`, `3900.0` → `1 h 05 min`, `42.0` → `42 s`.
pub fn duration_label(secs: f64) -> String {
    let total = if secs.is_finite() && secs > 0.0 {
        secs.round() as u64
    } else {
        0
    };
    if total < 60 {
        return format!("{total} s");
    }
    let minutes = (total + 30) / 60;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m:02} min"),
    }
}
