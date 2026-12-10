//! The Notion page of a project course sheet: « En 30 secondes » as a
//! callout, the concept map as a nested list, one heading per chapter with
//! its level, « À retenir » as a callout, « À éviter / À faire » as two
//! callouts, « Détails » as a toggle, the checklist as to-do items, source
//! chips as links (YouTube at the right second) and the video frames as
//! uploaded images.

use std::path::Path;

use ta_core::project::{Course, Level, ProjectPrefs};

use crate::blocks::{Block, Document, ImageSource, MAX_ARRAY, Span, spans_of};
use crate::report::{ReportSource, citation};

/// Fixed texts of the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourseLabels {
    /// `{count}` and `{date}` are replaced.
    pub generated: &'static str,
    pub tldr: &'static str,
    pub map: &'static str,
    pub takeaway_all: &'static str,
    pub principle: &'static str,
    pub example: &'static str,
    pub avoid: &'static str,
    pub prefer: &'static str,
    pub apply: &'static str,
    pub details: &'static str,
    pub sources_of: &'static str,
    pub figure: &'static str,
    pub together: &'static str,
    pub checklist: &'static str,
    pub sources: &'static str,
    pub levels: [&'static str; 3],
    pub minutes: &'static str,
}

impl CourseLabels {
    pub fn french() -> Self {
        Self {
            generated: "Fiche de {count} source(s), rédigée le {date} sur cet ordinateur par Transcript Anything (IA locale).",
            tldr: "En 30 secondes",
            map: "Carte des notions",
            takeaway_all: "Dit par les {count} sources",
            principle: "Le principe. ",
            example: "L'exemple. ",
            avoid: "À éviter : ",
            prefer: "À faire : ",
            apply: "À appliquer",
            details: "Détails",
            sources_of: "Sources : ",
            figure: "Capture de « {title} » à {at}",
            together: "Ce que les sources disent ensemble",
            checklist: "Checklist pour passer à l'action",
            sources: "Sources",
            levels: ["Essentiel", "Important", "Bon à savoir"],
            minutes: "min",
        }
    }

    pub fn english() -> Self {
        Self {
            generated: "Sheet of {count} source(s), written on {date} on this computer by Transcript Anything (local AI).",
            tldr: "In 30 seconds",
            map: "Concept map",
            takeaway_all: "Said by the {count} sources",
            principle: "The principle. ",
            example: "Example. ",
            avoid: "Avoid: ",
            prefer: "Do: ",
            apply: "Apply it",
            details: "Details",
            sources_of: "Sources: ",
            figure: "Frame of “{title}” at {at}",
            together: "What the sources say together",
            checklist: "Checklist to take action",
            sources: "Sources",
            levels: ["Essential", "Important", "Good to know"],
            minutes: "min",
        }
    }

    pub fn for_language(language: &str) -> Self {
        if language.starts_with("en") {
            Self::english()
        } else {
            Self::french()
        }
    }

    fn level(&self, level: Level) -> String {
        match level {
            Level::Essential => format!("⭐ {}", self.levels[0]),
            Level::Important => format!("🔷 {}", self.levels[1]),
            Level::Bonus => format!("💬 {}", self.levels[2]),
        }
    }
}

fn bold_label(label: &str, text: &str) -> Vec<Span> {
    let mut spans = vec![Span::bold(label)];
    spans.extend(spans_of(text.trim()));
    spans
}

fn time_label(t: f64) -> String {
    ta_core::project::Anchor::Time { t }.label()
}

/// The page of a course sheet. `frames_dir` holds the chapter images
/// (uploaded by [`crate::Client::export`]); `date` is already formatted.
pub fn course_report(
    title: &str,
    course: &Course,
    prefs: &ProjectPrefs,
    sources: &[ReportSource],
    frames_dir: Option<&Path>,
    date: &str,
    labels: &CourseLabels,
) -> Document {
    let mut blocks = Vec::new();
    blocks.push(Block::Paragraph(vec![Span::italic(
        labels
            .generated
            .replace("{count}", &course.sources.len().to_string())
            .replace("{date}", date),
    )]));

    // « En 30 secondes ».
    if !course.tldr.is_empty() {
        let mut spans = vec![Span::bold(format!("{}\n", labels.tldr))];
        for (i, s) in course.tldr.iter().enumerate() {
            spans.push(Span::plain(format!("{}. ", i + 1)));
            spans.extend(spans_of(s));
            if i + 1 < course.tldr.len() {
                spans.push(Span::plain("\n"));
            }
        }
        blocks.push(Block::Callout {
            spans,
            emoji: "💡".into(),
            color: "blue_background".into(),
        });
    }

    // Concept map: the central idea, its notions and their own.
    if !course.map.notions.is_empty() {
        blocks.push(Block::Heading2(vec![Span::plain(labels.map)]));
        let essential = |n: &ta_core::project::Notion| match &n.chapter {
            Some(id) => course
                .chapters
                .iter()
                .find(|c| &c.id == id)
                .map(|c| course.level_of(c, prefs) == Level::Essential)
                .unwrap_or(n.essential),
            None => n.essential,
        };
        blocks.push(Block::Bullet {
            spans: vec![Span::bold(course.map.center.clone())],
            children: course
                .map
                .notions
                .iter()
                .map(|n| {
                    let mut spans = vec![Span::bold(if essential(n) {
                        format!("{} ★", n.label)
                    } else {
                        n.label.clone()
                    })];
                    if !n.children.is_empty() {
                        spans.push(Span::plain(format!(" — {}", n.children.join(", "))));
                    }
                    Block::bullet(spans)
                })
                .collect(),
        });
    }

    // Chapters, by level (the user's choice first).
    for (n, (level, c)) in course.ordered(prefs).into_iter().enumerate() {
        blocks.push(Block::Heading2(vec![
            Span::plain(format!("{}. {}", n + 1, c.title.trim())),
            Span::italic(format!("  ·  {}", labels.level(level))),
        ]));
        let chips: Vec<Span> = {
            let mut spans = vec![Span::italic(labels.sources_of)];
            for (i, r) in c.refs.iter().enumerate() {
                if i > 0 {
                    spans.push(Span::plain(" · "));
                }
                let mut chip = citation(r, sources);
                if r.anchor.is_some() && chip.link.is_some() {
                    chip.text = format!("▶ {}", chip.text);
                }
                spans.push(chip);
            }
            spans
        };
        if level == Level::Bonus {
            blocks.push(Block::Paragraph(spans_of(&c.principle)));
            if c.refs.is_empty() {
                continue;
            }
            blocks.push(Block::Paragraph(chips));
            continue;
        }
        if !c.takeaway.trim().is_empty() {
            let who = if c.source_ids.len() >= 2 {
                labels
                    .takeaway_all
                    .replace("{count}", &c.source_ids.len().to_string())
            } else {
                c.refs
                    .first()
                    .map(|r| citation(r, sources).text)
                    .unwrap_or_default()
            };
            let mut spans = vec![Span::bold(c.takeaway.trim().replace("**", ""))];
            if !who.is_empty() {
                spans.push(Span::italic(format!("\n{who}")));
            }
            blocks.push(Block::Callout {
                spans,
                emoji: "📌".into(),
                color: if level == Level::Essential {
                    "yellow_background".into()
                } else {
                    "blue_background".into()
                },
            });
        }
        blocks.push(Block::Paragraph(bold_label(labels.principle, &c.principle)));
        if !c.example.trim().is_empty() {
            blocks.push(Block::Paragraph(bold_label(labels.example, &c.example)));
        }
        if let (Some(f), Some(dir)) = (course.figure_of(c, prefs), frames_dir) {
            let source = sources
                .iter()
                .find(|s| s.id == f.source_id)
                .map(|s| s.title.as_str())
                .unwrap_or("?");
            blocks.push(Block::Image {
                source: ImageSource::File(dir.join(&f.file)),
                caption: vec![Span::plain(
                    labels
                        .figure
                        .replace("{title}", source)
                        .replace("{at}", &time_label(f.t)),
                )],
            });
        }
        if let Some(cmp) = &c.compare {
            blocks.push(Block::Callout {
                spans: bold_label(labels.avoid, &cmp.avoid),
                emoji: "⛔".into(),
                color: "red_background".into(),
            });
            blocks.push(Block::Callout {
                spans: bold_label(labels.prefer, &cmp.prefer),
                emoji: "✅".into(),
                color: "green_background".into(),
            });
        }
        if !c.actions.is_empty() {
            blocks.push(Block::Paragraph(vec![Span::bold(labels.apply)]));
            for a in &c.actions {
                blocks.push(Block::Numbered {
                    spans: spans_of(a),
                    children: Vec::new(),
                });
            }
        }
        if !c.details.is_empty() {
            blocks.push(Block::Toggle {
                spans: vec![Span::bold(labels.details)],
                children: c
                    .details
                    .iter()
                    .take(MAX_ARRAY)
                    .map(|d| Block::bullet(spans_of(d)))
                    .collect(),
            });
        }
        if !c.refs.is_empty() {
            blocks.push(Block::Paragraph(chips));
        }
    }

    if !course.together.trim().is_empty() {
        blocks.push(Block::Heading2(vec![Span::plain(labels.together)]));
        blocks.push(Block::Paragraph(spans_of(&course.together)));
    }

    if !course.checklist.is_empty() {
        blocks.push(Block::Heading2(vec![Span::plain(labels.checklist)]));
        for item in &course.checklist {
            let essential = match &item.chapter {
                Some(id) => course
                    .chapters
                    .iter()
                    .find(|c| &c.id == id)
                    .map(|c| course.level_of(c, prefs) == Level::Essential)
                    .unwrap_or(item.essential),
                None => item.essential,
            };
            let mut spans = Vec::new();
            if essential {
                spans.push(Span::bold("★ "));
            }
            spans.extend(spans_of(&item.text));
            blocks.push(Block::ToDo {
                spans,
                checked: prefs.checked.contains(&item.id),
            });
        }
    }

    if !course.sources.is_empty() {
        blocks.push(Block::Heading2(vec![Span::plain(labels.sources)]));
        for line in &course.sources {
            let url = sources
                .iter()
                .find(|s| s.id == line.source_id)
                .and_then(|s| s.url.clone());
            let mut spans = vec![match url {
                Some(u) => Span {
                    bold: true,
                    ..Span::link(line.title.clone(), u)
                },
                None => Span::bold(line.title.clone()),
            }];
            if !line.gist.trim().is_empty() {
                spans.push(Span::plain(format!(" — {}", line.gist.trim())));
            }
            if let Some(d) = line.duration_s.filter(|d| *d >= 60.0) {
                spans.push(Span::plain(format!(
                    " {} {}",
                    (d / 60.0).round() as u64,
                    labels.minutes
                )));
            }
            blocks.push(Block::bullet(spans));
        }
    }

    Document {
        title: title.trim().to_owned(),
        blocks,
    }
}
