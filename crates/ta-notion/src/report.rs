//! The Notion page of a project report: overview, themes with their key
//! points (each citing its sources, YouTube links at the right second),
//! outline and the list of sources.

use ta_core::project::{Anchor, ProjectSynthesis, SourceRef};

use crate::blocks::{Block, Document, Span};

/// What the report needs to know about a source of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportSource {
    pub id: String,
    pub title: String,
    /// Page of the source on the web (YouTube video, article), if any.
    pub url: Option<String>,
}

/// Fixed texts of the page, in the language of the interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Labels {
    pub overview: &'static str,
    pub themes: &'static str,
    pub outline: &'static str,
    pub sources: &'static str,
    /// `{count}` and `{date}` are replaced.
    pub generated: &'static str,
    pub fallback: &'static str,
}

impl Labels {
    pub fn french() -> Self {
        Self {
            overview: "Vue d'ensemble",
            themes: "Thèmes",
            outline: "Trame",
            sources: "Sources",
            generated: "Synthèse de {count} source(s), rédigée le {date} sur cet ordinateur par Transcript Anything (IA locale).",
            fallback: "Synthèse simplifiée : l'IA locale n'a pas pu regrouper les points par thème.",
        }
    }

    pub fn english() -> Self {
        Self {
            overview: "Overview",
            themes: "Themes",
            outline: "Outline",
            sources: "Sources",
            generated: "Synthesis of {count} source(s), written on {date} on this computer by Transcript Anything (local AI).",
            fallback: "Simplified synthesis: the local AI could not group the points by theme.",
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

/// A YouTube link that starts at `t` seconds (`t=` replaced if present).
pub fn youtube_at(url: &str, t: f64) -> String {
    let (base, fragment) = match url.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (url, None),
    };
    let (path, query) = match base.split_once('?') {
        Some((p, q)) => (p, q),
        None => (base, ""),
    };
    let mut params: Vec<&str> = query
        .split('&')
        .filter(|p| !p.is_empty() && !p.starts_with("t="))
        .collect();
    let at = format!("t={}s", t.max(0.0).floor() as u64);
    params.push(&at);
    let mut out = format!("{path}?{}", params.join("&"));
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    out
}

fn is_youtube(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or("");
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.strip_prefix("www.").unwrap_or(host);
    let host = host.strip_prefix("m.").unwrap_or(host);
    matches!(host, "youtube.com" | "youtu.be" | "music.youtube.com")
}

/// The chip of a citation: `Title · 12:34`, linked to the source (YouTube
/// at that second, web page) when it has a URL.
pub fn citation(reference: &SourceRef, sources: &[ReportSource]) -> Span {
    let source = sources.iter().find(|s| s.id == reference.source_id);
    let title = source.map(|s| s.title.as_str()).unwrap_or("?");
    let text = match &reference.anchor {
        Some(a) => format!("{title} · {}", a.label()),
        None => title.to_owned(),
    };
    let url = source
        .and_then(|s| s.url.as_deref())
        .map(|u| match reference.anchor {
            Some(Anchor::Time { t }) if is_youtube(u) => youtube_at(u, t),
            _ => u.to_owned(),
        });
    match url {
        Some(u) => Span::link(text, u),
        None => Span::italic(text),
    }
}

/// The page of a project report. `date` is already formatted.
pub fn project_report(
    title: &str,
    synthesis: &ProjectSynthesis,
    sources: &[ReportSource],
    date: &str,
    labels: &Labels,
) -> Document {
    let mut blocks = Vec::new();
    let cited: Vec<&ReportSource> = sources
        .iter()
        .filter(|s| synthesis.source_ids.contains(&s.id))
        .collect();
    blocks.push(Block::Paragraph(vec![Span::italic(
        labels
            .generated
            .replace("{count}", &cited.len().to_string())
            .replace("{date}", date),
    )]));
    if synthesis.fallback {
        blocks.push(Block::Paragraph(vec![Span::italic(labels.fallback)]));
    }
    if !synthesis.overview.trim().is_empty() {
        blocks.push(Block::Heading2(vec![Span::plain(labels.overview)]));
        blocks.push(Block::Paragraph(vec![Span::plain(
            synthesis.overview.trim(),
        )]));
    }
    if !synthesis.themes.is_empty() {
        blocks.push(Block::Heading2(vec![Span::plain(labels.themes)]));
    }
    for theme in &synthesis.themes {
        blocks.push(Block::Heading3(vec![Span::plain(theme.title.trim())]));
        if !theme.summary.trim().is_empty() {
            blocks.push(Block::Paragraph(vec![Span::plain(theme.summary.trim())]));
        }
        for point in &theme.points {
            let mut spans = vec![Span::plain(point.text.trim())];
            for (i, r) in point.refs.iter().enumerate() {
                spans.push(Span::plain(if i == 0 { " — " } else { ", " }));
                spans.push(citation(r, sources));
            }
            blocks.push(Block::bullet(spans));
        }
    }
    if !synthesis.outline.is_empty() {
        blocks.push(Block::Heading2(vec![Span::plain(labels.outline)]));
        for item in &synthesis.outline {
            blocks.push(Block::Numbered {
                spans: vec![Span::bold(item.title.trim())],
                children: item
                    .points
                    .iter()
                    .map(|p| Block::bullet(vec![Span::plain(p.trim())]))
                    .collect(),
            });
        }
    }
    if !cited.is_empty() {
        blocks.push(Block::Heading2(vec![Span::plain(labels.sources)]));
        for s in cited {
            blocks.push(Block::bullet(vec![match &s.url {
                Some(u) => Span::link(s.title.clone(), u.clone()),
                None => Span::plain(s.title.clone()),
            }]));
        }
    }
    Document {
        title: title.trim().to_owned(),
        blocks,
    }
}
