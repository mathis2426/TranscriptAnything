//! Markdown and plain-text exports.

use std::fmt::Write;

use ta_core::transcript::{Provenance, SourceKind, Transcript};

use crate::{ExportLang, ExportOptions, clock, duration_label, segment_text, speaker_name};

struct Labels {
    date: &'static str,
    duration: &'static str,
    source: &'static str,
    speakers: &'static str,
    summary: &'static str,
    key_points: &'static str,
    decisions: &'static str,
    actions: &'static str,
    open_questions: &'static str,
    outline: &'static str,
    chapters: &'static str,
    transcript: &'static str,
    meeting: &'static str,
    dictation: &'static str,
    file: &'static str,
    url: &'static str,
    text_source: &'static str,
    author_subtitles: &'static str,
    auto_subtitles: &'static str,
    local_asr: &'static str,
    /// Separator between a label and its value (French puts a space first).
    colon: &'static str,
    months: [&'static str; 12],
}

const FR: Labels = Labels {
    date: "Date",
    duration: "Durée",
    source: "Source",
    speakers: "Intervenants",
    summary: "Résumé",
    key_points: "Points clés",
    decisions: "Décisions",
    actions: "Actions",
    open_questions: "Questions ouvertes",
    outline: "Déroulé",
    chapters: "Chapitres",
    transcript: "Transcription",
    meeting: "Réunion",
    dictation: "Dictée",
    file: "Fichier",
    url: "Lien",
    text_source: "Texte",
    author_subtitles: "sous-titres de l'auteur (YouTube)",
    auto_subtitles: "sous-titres automatiques de YouTube",
    local_asr: "transcription locale",
    colon: " :",
    months: [
        "janvier",
        "février",
        "mars",
        "avril",
        "mai",
        "juin",
        "juillet",
        "août",
        "septembre",
        "octobre",
        "novembre",
        "décembre",
    ],
};

const EN: Labels = Labels {
    date: "Date",
    duration: "Duration",
    source: "Source",
    speakers: "Speakers",
    summary: "Summary",
    key_points: "Key points",
    decisions: "Decisions",
    actions: "Action items",
    open_questions: "Open questions",
    outline: "Outline",
    chapters: "Chapters",
    transcript: "Transcript",
    meeting: "Meeting",
    dictation: "Dictation",
    file: "File",
    url: "Link",
    text_source: "Text",
    author_subtitles: "author's subtitles (YouTube)",
    auto_subtitles: "YouTube automatic captions",
    local_asr: "local transcription",
    colon: ":",
    months: [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ],
};

fn labels(lang: ExportLang) -> &'static Labels {
    match lang {
        ExportLang::Fr => &FR,
        ExportLang::En => &EN,
    }
}

/// `2026-12-08T10:00:00Z` → `8 décembre 2026, 10:00` (the date and time as
/// written in the string, no time-zone conversion). Unparsable values are
/// returned unchanged.
fn date_label(created_at: &str, l: &Labels, lang: ExportLang) -> String {
    let parse = || -> Option<String> {
        let (y, mo, d) = (
            created_at.get(..4)?,
            created_at.get(5..7)?.parse::<usize>().ok()?,
            created_at.get(8..10)?.parse::<u32>().ok()?,
        );
        let month = l.months.get(mo.checked_sub(1)?)?;
        let time = created_at
            .get(11..16)
            .filter(|t| t.as_bytes().get(2) == Some(&b':'));
        let date = match lang {
            ExportLang::Fr => format!("{d} {month} {y}"),
            ExportLang::En => format!("{month} {d}, {y}"),
        };
        Some(match time {
            Some(t) => format!("{date}, {t}"),
            None => date,
        })
    };
    parse().unwrap_or_else(|| created_at.to_string())
}

fn source_label(source: &SourceKind, l: &Labels, markdown: bool) -> String {
    match source {
        SourceKind::Meeting => l.meeting.into(),
        SourceKind::Dictation => l.dictation.into(),
        SourceKind::File { path } => {
            // Only the file name: the full path may reveal private folders.
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            if markdown {
                format!("{} `{}`", l.file, name.replace('`', "'"))
            } else {
                format!("{} {name}", l.file)
            }
        }
        SourceKind::Url { url } => {
            if markdown {
                format!("{} <{url}>", l.url)
            } else {
                format!("{} {url}", l.url)
            }
        }
    }
}

/// How the text was produced, for the details list.
fn provenance_label(p: &Provenance, l: &Labels) -> String {
    match p {
        Provenance::Asr { .. } => l.local_asr.into(),
        Provenance::Subtitles {
            automatic, lang, ..
        } => {
            let what = if *automatic {
                l.auto_subtitles
            } else {
                l.author_subtitles
            };
            format!("{what}, {lang}")
        }
    }
}

/// Escapes the characters Markdown would interpret inside a paragraph.
fn md_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(
            c,
            '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '#' | '|'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Speakers in their order of first appearance, then the silent ones.
fn speaker_list(t: &Transcript) -> Vec<&str> {
    let mut names: Vec<&str> = Vec::new();
    let ids = t
        .segments
        .iter()
        .filter_map(|s| s.speaker)
        .chain(t.speakers.iter().map(|s| s.id));
    for id in ids {
        if let Some(name) = speaker_name(t, id)
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    names
}

pub fn markdown(t: &Transcript, options: &ExportOptions) -> String {
    let l = labels(options.lang);
    let c = l.colon;
    let mut out = String::new();
    let _ = writeln!(out, "# {}\n", md_escape(t.title.trim()));
    let _ = writeln!(
        out,
        "- **{}{c}** {}",
        l.date,
        date_label(&t.created_at, l, options.lang)
    );
    if t.duration > 0.0 {
        let _ = writeln!(
            out,
            "- **{}{c}** {}",
            l.duration,
            duration_label(t.duration)
        );
    }
    let _ = writeln!(
        out,
        "- **{}{c}** {}",
        l.source,
        source_label(&t.source, l, true)
    );
    if let Some(provenance) = &t.provenance {
        let _ = writeln!(
            out,
            "- **{}{c}** {}",
            l.text_source,
            provenance_label(provenance, l)
        );
    }
    let speakers = speaker_list(t);
    if !speakers.is_empty() {
        let names: Vec<String> = speakers.iter().map(|s| md_escape(s)).collect();
        let _ = writeln!(out, "- **{}{c}** {}", l.speakers, names.join(", "));
    }

    if let Some(summary) = &t.summary {
        let _ = writeln!(out, "\n## {}\n", l.summary);
        if !summary.overview.trim().is_empty() {
            let _ = writeln!(out, "{}\n", md_escape(summary.overview.trim()));
        }
        let lists = [
            (l.key_points, &summary.key_points),
            (l.decisions, &summary.decisions),
        ];
        for (title, items) in lists {
            if !items.is_empty() {
                let _ = writeln!(out, "### {title}\n");
                for item in items {
                    let _ = writeln!(out, "- {}", md_escape(item));
                }
                out.push('\n');
            }
        }
        if !summary.actions.is_empty() {
            let _ = writeln!(out, "### {}\n", l.actions);
            for a in &summary.actions {
                let mut line = format!("- [ ] {}", md_escape(&a.what));
                let who: Vec<&str> = [a.owner.as_deref(), a.due.as_deref()]
                    .into_iter()
                    .flatten()
                    .filter(|s| !s.trim().is_empty())
                    .collect();
                if !who.is_empty() {
                    let _ = write!(line, " — {}", md_escape(&who.join(", ")));
                }
                if let Some(at) = a.t {
                    let _ = write!(line, " (`{}`)", clock(at));
                }
                let _ = writeln!(out, "{line}");
            }
            out.push('\n');
        }
        if !summary.open_questions.is_empty() {
            let _ = writeln!(out, "### {}\n", l.open_questions);
            for q in &summary.open_questions {
                let _ = writeln!(out, "- {}", md_escape(q));
            }
            out.push('\n');
        }
        if !summary.sections.is_empty() {
            let _ = writeln!(out, "### {}\n", l.outline);
            for s in &summary.sections {
                let mut line = format!("- `{}`", clock(s.t0));
                if !s.title.trim().is_empty() {
                    let _ = write!(line, " **{}**{c}", md_escape(s.title.trim()));
                }
                let _ = writeln!(out, "{line} {}", md_escape(s.text.trim()));
            }
            out.push('\n');
        }
        while out.ends_with("\n\n") {
            out.pop();
        }
    }

    if !t.chapters.is_empty() {
        let _ = writeln!(out, "\n## {}\n", l.chapters);
        for ch in &t.chapters {
            let _ = writeln!(out, "- `{}` {}", clock(ch.t0), md_escape(&ch.title));
        }
    }

    let _ = writeln!(out, "\n## {}", l.transcript);
    for seg in &t.segments {
        let text = segment_text(seg, options.layer);
        if text.trim().is_empty() {
            continue;
        }
        let time = seg.t0().map(|t0| format!("`{}`", clock(t0)));
        let speaker = seg.speaker.and_then(|id| speaker_name(t, id));
        out.push('\n');
        match (speaker, time) {
            (Some(name), Some(time)) => {
                let _ = writeln!(out, "**{}** · {time}  ", md_escape(name));
            }
            (Some(name), None) => {
                let _ = writeln!(out, "**{}**  ", md_escape(name));
            }
            (None, Some(time)) => {
                let _ = writeln!(out, "{time}  ");
            }
            (None, None) => {}
        }
        let _ = writeln!(out, "{}", md_escape(text.trim()));
    }
    out
}

pub fn plain(t: &Transcript, options: &ExportOptions) -> String {
    let l = labels(options.lang);
    let mut out = String::new();
    let _ = writeln!(out, "{}", t.title.trim());
    let mut meta = vec![date_label(&t.created_at, l, options.lang)];
    if t.duration > 0.0 {
        meta.push(duration_label(t.duration));
    }
    meta.push(source_label(&t.source, l, false));
    let _ = writeln!(out, "{}", meta.join(" · "));
    out.push('\n');
    for seg in &t.segments {
        let text = segment_text(seg, options.layer);
        if text.trim().is_empty() {
            continue;
        }
        let mut line = String::new();
        if let Some(t0) = seg.t0() {
            let _ = write!(line, "[{}] ", clock(t0));
        }
        if let Some(name) = seg.speaker.and_then(|id| speaker_name(t, id)) {
            let _ = write!(line, "{name}{} ", l.colon);
        }
        line.push_str(text.trim());
        let _ = writeln!(out, "{line}");
    }
    out
}
