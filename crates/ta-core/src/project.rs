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
//! Added later (additive, serde defaults): the « fiche de cours » —
//! [`SourceExtract`] (ideas of a source with emphasis signals, cached like
//! the themes) and [`Course`] (prioritised chapters, concept map,
//! checklist) stored in [`ProjectSynthesis::course`]; [`ProjectPrefs`] keeps
//! the user's choices (model, chapter levels, checked items, images) apart
//! from the generated text so that they survive a new generation.
//!
//! [`Summary`]: crate::transcript::Summary

use std::collections::BTreeMap;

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
    /// The prioritised course sheet (absent in older syntheses).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub course: Option<Course>,
}

// --- Course sheet ------------------------------------------------------------

/// How much a chapter matters: « Essentiel », « Important », « Bon à savoir ».
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Essential,
    #[default]
    Important,
    /// « Bon à savoir ».
    Bonus,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Essential, Level::Important, Level::Bonus];

    /// French label.
    pub fn label(self) -> &'static str {
        match self {
            Level::Essential => "Essentiel",
            Level::Important => "Important",
            Level::Bonus => "Bon à savoir",
        }
    }
}

/// A technical term and its short definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Term {
    pub term: String,
    pub definition: String,
}

/// One idea of a source, labelled by the LLM.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Idea {
    pub text: String,
    /// Subject in a few words, used to group ideas across sources.
    pub topic: String,
    /// Author emphasis: 1 = mentioned, 2 = developed, 3 = stated as
    /// central, repeated or long.
    #[serde(default = "one")]
    pub emphasis: u8,
    /// Other ideas depend on it (as opposed to an illustration).
    #[serde(default)]
    pub core: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub example: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terms: Vec<Term>,
    /// Places of the source where it is said (first = main one).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub anchors: Vec<Anchor>,
}

fn one() -> u8 {
    1
}

/// What one source teaches, as labelled ideas (cached per source).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceExtract {
    pub overview: String,
    pub ideas: Vec<Idea>,
}

/// « À éviter / À faire ».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Compare {
    pub avoid: String,
    pub prefer: String,
}

/// A frame of a video, saved with the project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Figure {
    pub source_id: String,
    /// Seconds.
    pub t: f64,
    /// File name inside the project's frame folder.
    pub file: String,
}

/// One chapter of the course sheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chapter {
    /// Stable key (from the grouped topics): level overrides and images.
    pub id: String,
    pub title: String,
    pub level: Level,
    /// Importance computed from the sources (0 to 1, see `ta-llm`).
    #[serde(default)]
    pub score: f32,
    /// « À retenir », one sentence (empty for « Bon à savoir »).
    #[serde(default)]
    pub takeaway: String,
    /// Sources that say it.
    #[serde(default)]
    pub source_ids: Vec<String>,
    /// « Le principe »: short prose, keywords in `**bold**`.
    pub principle: String,
    /// « L'exemple ».
    #[serde(default)]
    pub example: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare: Option<Compare>,
    /// « À appliquer ».
    #[serde(default)]
    pub actions: Vec<String>,
    /// « Détails »: minor facts, numbers.
    #[serde(default)]
    pub details: Vec<String>,
    /// Source chips.
    #[serde(default)]
    pub refs: Vec<SourceRef>,
    /// Moments of videos it cites, candidates for an image.
    #[serde(default)]
    pub moments: Vec<SourceRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub figure: Option<Figure>,
}

/// A notion of the concept map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notion {
    pub label: String,
    /// The chapter it stands for (its level gives the ★).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter: Option<String>,
    #[serde(default)]
    pub essential: bool,
    /// Secondary notions.
    #[serde(default)]
    pub children: Vec<String>,
}

/// « Carte des notions »: a central idea and its notions.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConceptMap {
    pub center: String,
    pub notions: Vec<Notion>,
}

/// One item of « Checklist pour passer à l'action ».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChecklistItem {
    /// Stable key for the checked state.
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter: Option<String>,
    #[serde(default)]
    pub essential: bool,
}

/// One line of « Sources ».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceLine {
    pub source_id: String,
    pub title: String,
    /// What it brings, in one short sentence.
    #[serde(default)]
    pub gist: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_s: Option<f64>,
}

/// The course sheet of a project, in reading order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Course {
    /// « En 30 secondes »: three sentences.
    pub tldr: Vec<String>,
    pub map: ConceptMap,
    /// Ordered by importance.
    pub chapters: Vec<Chapter>,
    /// « Ce que les sources disent ensemble ».
    #[serde(default)]
    pub together: String,
    pub checklist: Vec<ChecklistItem>,
    pub sources: Vec<SourceLine>,
}

/// Image of a chapter chosen by the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FigureChoice {
    /// « retirer ».
    Removed,
    /// « changer »: another moment.
    At(Figure),
}

/// The user's choices on a project, kept across generations.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectPrefs {
    /// Model tier: `fast`, `balanced`, `quality`; `None` = automatic.
    pub model: Option<String>,
    /// Chapter id → level chosen by the user.
    pub levels: BTreeMap<String, Level>,
    /// Ids of the checked checklist items.
    pub checked: Vec<String>,
    /// Chapter id → image chosen by the user.
    pub figures: BTreeMap<String, FigureChoice>,
}

impl Course {
    /// The level of a chapter once the user's choice is applied.
    pub fn level_of(&self, chapter: &Chapter, prefs: &ProjectPrefs) -> Level {
        prefs
            .levels
            .get(&chapter.id)
            .copied()
            .unwrap_or(chapter.level)
    }

    /// The image of a chapter once the user's choice is applied.
    pub fn figure_of<'a>(
        &self,
        chapter: &'a Chapter,
        prefs: &'a ProjectPrefs,
    ) -> Option<&'a Figure> {
        match prefs.figures.get(&chapter.id) {
            Some(FigureChoice::Removed) => None,
            Some(FigureChoice::At(f)) => Some(f),
            None => chapter.figure.as_ref(),
        }
    }

    /// The chapters with the user's levels, by level then generated order.
    pub fn ordered(&self, prefs: &ProjectPrefs) -> Vec<(Level, &Chapter)> {
        let mut out: Vec<(Level, &Chapter)> = self
            .chapters
            .iter()
            .map(|c| (self.level_of(c, prefs), c))
            .collect();
        out.sort_by_key(|(level, _)| *level);
        out
    }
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

    fn chapter(id: &str, level: Level) -> Chapter {
        Chapter {
            id: id.into(),
            title: id.into(),
            level,
            score: 0.0,
            takeaway: String::new(),
            source_ids: vec![],
            principle: String::new(),
            example: String::new(),
            compare: None,
            actions: vec![],
            details: vec![],
            refs: vec![],
            moments: vec![],
            figure: Some(Figure {
                source_id: "s".into(),
                t: 1.0,
                file: "f.jpg".into(),
            }),
        }
    }

    #[test]
    fn older_syntheses_read_without_course_and_prefs_apply() {
        let old = r#"{"overview":"o","themes":[],"outline":[],"generated_at":"",
            "source_ids":[]}"#;
        let s: ProjectSynthesis = serde_json::from_str(old).unwrap();
        assert!(s.course.is_none());
        let course = Course {
            chapters: vec![chapter("a", Level::Essential), chapter("b", Level::Bonus)],
            ..Course::default()
        };
        let mut prefs = ProjectPrefs::default();
        prefs.levels.insert("b".into(), Level::Essential);
        prefs.levels.insert("a".into(), Level::Important);
        prefs.figures.insert("a".into(), FigureChoice::Removed);
        let order: Vec<(Level, String)> = course
            .ordered(&prefs)
            .iter()
            .map(|(l, c)| (*l, c.id.clone()))
            .collect();
        assert_eq!(
            order,
            [
                (Level::Essential, "b".to_string()),
                (Level::Important, "a".to_string())
            ]
        );
        assert!(course.figure_of(&course.chapters[0], &prefs).is_none());
        assert!(course.figure_of(&course.chapters[1], &prefs).is_some());
        let json = serde_json::to_value(&prefs).unwrap();
        assert_eq!(json["levels"]["b"], "essential");
        assert_eq!(json["figures"]["a"]["kind"], "removed");
        let back: ProjectPrefs = serde_json::from_str("{}").unwrap();
        assert_eq!(back, ProjectPrefs::default());
    }
}
