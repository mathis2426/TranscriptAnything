//! Markdown of a project course sheet (« Exporter en Markdown »): the same
//! order and emphasis as the screen. Images are referenced next to the
//! `.md` file (`<folder>/<file>.jpg`, copied by the app) or replaced by a
//! short note when they are not exported.

use ta_core::project::{Anchor, Course, Level, ProjectPrefs, SourceRef};

/// What the sheet needs to know about a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetSource {
    pub id: String,
    pub title: String,
    /// Web page of the source (YouTube video, article), if any.
    pub url: Option<String>,
}

/// A YouTube link at `t` seconds (`t=` replaced).
fn youtube_at(url: &str, t: f64) -> String {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let mut params: Vec<String> = query
        .split('&')
        .filter(|p| !p.is_empty() && !p.starts_with("t="))
        .map(str::to_owned)
        .collect();
    params.push(format!("t={}s", t.max(0.0).floor() as u64));
    format!("{path}?{}", params.join("&"))
}

fn is_youtube(url: &str) -> bool {
    ["youtube.com/", "youtu.be/", "youtube.com?"]
        .iter()
        .any(|h| url.contains(h))
}

/// `[▶ Title · 6:28](https://…&t=388s)`.
fn chip(r: &SourceRef, sources: &[SheetSource]) -> String {
    let source = sources.iter().find(|s| s.id == r.source_id);
    let title = source.map(|s| s.title.as_str()).unwrap_or("?");
    let text = match &r.anchor {
        Some(a) => format!("{title} · {}", a.label()),
        None => title.to_owned(),
    };
    let url = source
        .and_then(|s| s.url.as_deref())
        .map(|u| match r.anchor {
            Some(Anchor::Time { t }) if is_youtube(u) => youtube_at(u, t),
            _ => u.to_owned(),
        });
    match url {
        Some(u) => format!(
            "[{}{}]({u})",
            if matches!(r.anchor, Some(Anchor::Time { .. })) {
                "▶ "
            } else {
                ""
            },
            escape(&text)
        ),
        None => format!("*{}*", escape(&text)),
    }
}

/// Escapes the Markdown link brackets of a title.
fn escape(s: &str) -> String {
    s.replace('[', "\\[").replace(']', "\\]")
}

fn level_label(level: Level) -> &'static str {
    match level {
        Level::Essential => "★ Essentiel",
        Level::Important => "Important",
        Level::Bonus => "Bon à savoir",
    }
}

/// The sheet in Markdown. `images`: folder (relative to the `.md`) where
/// the app copies the chapter images; `None` writes a note instead.
pub fn markdown(
    title: &str,
    course: &Course,
    prefs: &ProjectPrefs,
    sources: &[SheetSource],
    images: Option<&str>,
    date: &str,
) -> String {
    let mut out = format!("# {}\n\n", title.trim());
    out.push_str(&format!(
        "*Fiche de {} source(s), rédigée le {date} par Transcript Anything (IA locale).*\n\n",
        course.sources.len()
    ));
    out.push_str("Légende : ★ Essentiel · Important · Bon à savoir\n\n");
    if !course.tldr.is_empty() {
        out.push_str("> **En 30 secondes**\n>\n");
        for (i, s) in course.tldr.iter().enumerate() {
            out.push_str(&format!("> {}. {}\n", i + 1, s.trim()));
        }
        out.push('\n');
    }
    if !course.map.notions.is_empty() {
        out.push_str("## Carte des notions\n\n");
        out.push_str(&format!("- **{}**\n", course.map.center));
        for n in &course.map.notions {
            let essential = n
                .chapter
                .as_ref()
                .and_then(|id| course.chapters.iter().find(|c| &c.id == id))
                .map(|c| course.level_of(c, prefs) == Level::Essential)
                .unwrap_or(n.essential);
            out.push_str(&format!(
                "  - {}{}\n",
                n.label,
                if essential { " ★" } else { "" }
            ));
            for c in &n.children {
                out.push_str(&format!("    - {c}\n"));
            }
        }
        out.push('\n');
    }
    for (n, (level, c)) in course.ordered(prefs).into_iter().enumerate() {
        out.push_str(&format!(
            "## {}. {} — *{}*\n\n",
            n + 1,
            c.title.trim(),
            level_label(level)
        ));
        let chips = c
            .refs
            .iter()
            .map(|r| chip(r, sources))
            .collect::<Vec<_>>()
            .join(" · ");
        if level == Level::Bonus {
            out.push_str(&format!("{}\n\n", c.principle.trim()));
            if !chips.is_empty() {
                out.push_str(&format!("Sources : {chips}\n\n"));
            }
            continue;
        }
        if !c.takeaway.trim().is_empty() {
            let who = if c.source_ids.len() >= 2 {
                format!("Dit par les {} sources", c.source_ids.len())
            } else {
                c.refs.first().map(|r| chip(r, sources)).unwrap_or_default()
            };
            out.push_str(&format!("> **À retenir :** {}\n", c.takeaway.trim()));
            if !who.is_empty() {
                out.push_str(&format!("> *{who}*\n"));
            }
            out.push('\n');
        }
        out.push_str(&format!("**Le principe.** {}\n\n", c.principle.trim()));
        if !c.example.trim().is_empty() {
            out.push_str(&format!("**L'exemple.** {}\n\n", c.example.trim()));
        }
        if let Some(f) = course.figure_of(c, prefs) {
            let at = Anchor::Time { t: f.t }.label();
            let source = sources
                .iter()
                .find(|s| s.id == f.source_id)
                .map(|s| s.title.as_str())
                .unwrap_or("?");
            match images {
                Some(dir) => out.push_str(&format!(
                    "![Capture de « {} » à {at}]({dir}/{})\n\n",
                    escape(source),
                    f.file
                )),
                None => out.push_str(&format!(
                    "*(Capture de « {source} » à {at} : image non exportée.)*\n\n"
                )),
            }
        }
        if let Some(cmp) = &c.compare {
            out.push_str("| À éviter | À faire |\n|---|---|\n");
            out.push_str(&format!(
                "| {} | {} |\n\n",
                cmp.avoid.replace('|', "\\|"),
                cmp.prefer.replace('|', "\\|")
            ));
        }
        if !c.actions.is_empty() {
            out.push_str("**À appliquer**\n\n");
            for (i, a) in c.actions.iter().enumerate() {
                out.push_str(&format!("{}. {}\n", i + 1, a.trim()));
            }
            out.push('\n');
        }
        if !c.details.is_empty() {
            out.push_str("<details><summary>Détails</summary>\n\n");
            for d in &c.details {
                out.push_str(&format!("- {}\n", d.trim()));
            }
            out.push_str("\n</details>\n\n");
        }
        if !chips.is_empty() {
            out.push_str(&format!("Sources : {chips}\n\n"));
        }
    }
    if !course.together.trim().is_empty() {
        out.push_str(&format!(
            "## Ce que les sources disent ensemble\n\n{}\n\n",
            course.together.trim()
        ));
    }
    if !course.checklist.is_empty() {
        out.push_str("## Checklist pour passer à l'action\n\n");
        for item in &course.checklist {
            let essential = item
                .chapter
                .as_ref()
                .and_then(|id| course.chapters.iter().find(|c| &c.id == id))
                .map(|c| course.level_of(c, prefs) == Level::Essential)
                .unwrap_or(item.essential);
            out.push_str(&format!(
                "- [{}] {}{}\n",
                if prefs.checked.contains(&item.id) {
                    "x"
                } else {
                    " "
                },
                if essential { "★ " } else { "" },
                item.text.trim()
            ));
        }
        out.push('\n');
    }
    if !course.sources.is_empty() {
        out.push_str("## Sources\n\n");
        for line in &course.sources {
            let url = sources
                .iter()
                .find(|s| s.id == line.source_id)
                .and_then(|s| s.url.as_deref());
            let name = match url {
                Some(u) => format!("**[{}]({u})**", escape(&line.title)),
                None => format!("**{}**", line.title),
            };
            let mut l = format!("- {name}");
            if !line.gist.trim().is_empty() {
                l.push_str(&format!(" — {}", line.gist.trim()));
            }
            if let Some(d) = line.duration_s.filter(|d| *d >= 60.0) {
                l.push_str(&format!(" {} min", (d / 60.0).round() as u64));
            }
            out.push_str(&l);
            out.push('\n');
        }
    }
    out
}

/// File name of the sheet: the project title without characters that
/// file systems refuse.
pub fn file_name(title: &str) -> String {
    let clean: String = title
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(80)
        .collect();
    let clean = clean.trim_matches(['.', ' ']).to_string();
    if clean.is_empty() {
        "fiche.md".into()
    } else {
        format!("{clean}.md")
    }
}

#[cfg(test)]
mod tests {
    use ta_core::project::{
        Chapter, ChecklistItem, Compare, ConceptMap, Figure, FigureChoice, Notion, SourceLine,
    };

    use super::*;

    fn chapter(id: &str, level: Level) -> Chapter {
        Chapter {
            id: id.into(),
            title: format!("Chapitre {id}"),
            level,
            score: 0.0,
            takeaway: "Retenir ceci.".into(),
            source_ids: vec!["v".into(), "d".into()],
            principle: "Un **signifiant** guide.".into(),
            example: "Le jeu.".into(),
            compare: Some(Compare {
                avoid: "Trois | boutons".into(),
                prefer: "Un bouton".into(),
            }),
            actions: vec!["Prévoir 4 états.".into()],
            details: vec!["2007.".into()],
            refs: vec![SourceRef {
                source_id: "v".into(),
                anchor: Some(Anchor::Time { t: 388.0 }),
            }],
            moments: vec![],
            figure: Some(Figure {
                source_id: "v".into(),
                t: 388.0,
                file: "v-388.jpg".into(),
            }),
        }
    }

    fn course() -> Course {
        Course {
            tldr: vec!["Un.".into(), "Deux.".into(), "Trois.".into()],
            map: ConceptMap {
                center: "Qualité".into(),
                notions: vec![Notion {
                    label: "Erreurs".into(),
                    chapter: Some("a".into()),
                    essential: true,
                    children: vec!["4 états".into()],
                }],
            },
            chapters: vec![chapter("a", Level::Essential), chapter("b", Level::Bonus)],
            together: "Elles se complètent.".into(),
            checklist: vec![ChecklistItem {
                id: "k".into(),
                text: "Faire.".into(),
                chapter: Some("a".into()),
                essential: true,
            }],
            sources: vec![SourceLine {
                source_id: "v".into(),
                title: "Premium [Apps]".into(),
                gist: "Pourquoi.".into(),
                duration_s: Some(600.0),
            }],
        }
    }

    fn sources() -> Vec<SheetSource> {
        vec![SheetSource {
            id: "v".into(),
            title: "Premium [Apps]".into(),
            url: Some("https://www.youtube.com/watch?v=abc&t=5s".into()),
        }]
    }

    #[test]
    fn the_sheet_follows_the_screen() {
        let mut prefs = ProjectPrefs::default();
        prefs.checked.push("k".into());
        let md = markdown(
            "UI",
            &course(),
            &prefs,
            &sources(),
            Some("UI_images"),
            "10/12/2026",
        );
        assert!(md.starts_with("# UI\n"));
        assert!(md.contains("> 1. Un.\n"));
        assert!(md.contains("  - Erreurs ★\n    - 4 états\n"));
        assert!(md.contains("## 1. Chapitre a — *★ Essentiel*"));
        assert!(md.contains("> *Dit par les 2 sources*"));
        assert!(md.contains("![Capture de « Premium \\[Apps\\] » à 6:28](UI_images/v-388.jpg)"));
        assert!(md.contains("| Trois \\| boutons | Un bouton |"));
        assert!(md.contains("<details><summary>Détails</summary>"));
        assert!(
            md.contains(
                "[▶ Premium \\[Apps\\] · 6:28](https://www.youtube.com/watch?v=abc&t=388s)"
            )
        );
        assert!(md.contains("- [x] ★ Faire."));
        assert!(md.contains(" — Pourquoi. 10 min"));
        // « Bon à savoir »: compact.
        let bonus = md.split("## 2. Chapitre b").nth(1).unwrap();
        assert!(
            !bonus
                .split("## Ce que")
                .next()
                .unwrap()
                .contains("À retenir")
        );
    }

    #[test]
    fn images_can_be_left_out_or_removed() {
        let md = markdown(
            "UI",
            &course(),
            &ProjectPrefs::default(),
            &sources(),
            None,
            "",
        );
        assert!(md.contains("image non exportée"));
        let mut prefs = ProjectPrefs::default();
        prefs.figures.insert("a".into(), FigureChoice::Removed);
        prefs.levels.insert("a".into(), Level::Important);
        let md = markdown("UI", &course(), &prefs, &sources(), Some("i"), "");
        assert!(!md.contains("Capture"));
        assert!(md.contains("— *Important*"));
        assert!(
            md.contains("- [ ] Faire."),
            "no star once the chapter is not essential"
        );
        assert_eq!(file_name("  a/b: c?  "), "a_b_ c_.md");
        assert_eq!(file_name("..."), "fiche.md");
    }
}
