//! The project course sheet (« fiche de cours »): short, prioritised,
//! pedagogical, written by a small local model (8 k context) in several
//! small passes, each with a JSON schema and a deterministic fallback.
//!
//! - (a) [`extract_source`]: the ideas of one source, labelled by the LLM
//!   (topic, author emphasis, structural role, example, actions, terms,
//!   cited notes → timestamps / pages). Cached per source: adding a source
//!   re-runs only from (b).
//! - (b) [`build_course`] groups the topics of every source into chapters
//!   (one LLM call answers *which* topics go together; the ideas are moved
//!   by code) and scores each chapter in code ([`score_clusters`]):
//!   number of sources that mention it, author emphasis, structural role,
//!   amount of material. The scores give the order and the three levels
//!   (« Essentiel », « Important », « Bon à savoir », [`levels_of`]).
//! - (c) one call per chapter writes its prose with lengths that depend on
//!   its level (≈ 60 % of the sheet for the essentials).
//! - (d) three short calls: « En 30 secondes » + central idea + « ce que
//!   les sources disent ensemble », the concept map, the checklist.
//!
//! Every answer is validated and retried once; a call that still fails
//! falls back to text taken from the ideas ([`ProjectSynthesis::fallback`]).

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{Value, json};
use ta_core::cancel::CancelToken;
use ta_core::llm::{LlmClient, LlmRequest, Message};
use ta_core::project::{
    Anchor, Chapter, ChecklistItem, Compare, ConceptMap, Course, DigestNote, Idea, KeyPoint, Level,
    Notion, ProjectSynthesis, SourceDigest, SourceExtract, SourceLine, SourceRef, Term, Theme,
};
use ta_core::{Error, Result};

use crate::client::extract_json;
use crate::project::{
    ProjectOptions, ProjectProgress, cancelled, groups, label_number, normalized, system, truncate,
};
use crate::summary::{call_validated, clean_list, clean_text};

/// Most chapters of a sheet (the rest is merged into the last one).
pub const MAX_CHAPTERS: usize = 4;

// --- (a) Ideas of a source ------------------------------------------------

pub const EXTRACT_SYSTEM_PROMPT: &str = "Tu reçois les notes numérotées ([n1], [n2]…) prises sur une source (vidéo, document, page web), avec leur moment ou leur page. Relève les idées à retenir pour quelqu'un qui veut comprendre le sujet et l'appliquer.
Pour chaque idée :
- text : l'idée, en une phrase courte et autonome ;
- topic : son sujet en 2 à 4 mots (le même pour les idées d'un même sujet) ;
- emphasis : 3 si l'auteur la présente comme centrale, y revient plusieurs fois ou y passe longtemps ; 2 si elle est développée ; 1 si elle est seulement mentionnée ;
- role : \"core\" si d'autres idées en dépendent, \"support\" si elle en complète une autre, \"illustration\" si c'est un exemple ou une anecdote ;
- example : un exemple concret donné par la source, ou \"\" ;
- actions : 0 à 2 choses à faire concrètement, à l'infinitif ;
- terms : les termes techniques employés, chacun défini en une demi-phrase ;
- notes : les numéros des notes d'où vient l'idée (par ex. [\"n2\", \"n5\"]).
4 à 10 idées, sans doublon. N'invente rien. Réponds uniquement en JSON.";

pub fn extract_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "ideas": {
                "type": "array",
                "minItems": 1,
                "maxItems": 12,
                "items": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string" },
                        "topic": { "type": "string" },
                        "emphasis": { "type": "integer", "enum": [1, 2, 3] },
                        "role": { "type": "string", "enum": ["core", "support", "illustration"] },
                        "example": { "type": "string" },
                        "actions": { "type": "array", "items": { "type": "string" }, "maxItems": 2 },
                        "terms": {
                            "type": "array",
                            "maxItems": 3,
                            "items": {
                                "type": "object",
                                "properties": {
                                    "term": { "type": "string" },
                                    "definition": { "type": "string" }
                                },
                                "required": ["term", "definition"],
                                "additionalProperties": false
                            }
                        },
                        "notes": { "type": "array", "items": { "type": "string" }, "maxItems": 6 }
                    },
                    "required": ["text", "topic", "emphasis", "role", "example", "actions", "terms", "notes"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["ideas"],
        "additionalProperties": false
    })
}

#[derive(Debug, Deserialize)]
struct ExtractAnswer {
    ideas: Vec<IdeaAnswer>,
}

#[derive(Debug, Deserialize)]
struct IdeaAnswer {
    text: String,
    #[serde(default)]
    topic: String,
    #[serde(default)]
    emphasis: Value,
    #[serde(default)]
    role: String,
    #[serde(default)]
    example: String,
    #[serde(default)]
    actions: Vec<String>,
    #[serde(default)]
    terms: Vec<TermAnswer>,
    #[serde(default)]
    notes: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct TermAnswer {
    term: String,
    #[serde(default)]
    definition: String,
}

fn label_of(v: &Value) -> Option<usize> {
    match v {
        Value::String(s) => label_number(s),
        Value::Number(n) => n.as_u64().map(|n| n as usize),
        _ => None,
    }
}

/// The section title of a note made from a summary section (`Title — text`).
fn note_topic(text: &str) -> Option<&str> {
    text.split_once(" — ")
        .map(|(t, _)| t.trim())
        .filter(|t| !t.is_empty() && t.chars().count() <= 60)
}

/// Ideas taken from the notes themselves, when the LLM answer cannot be
/// used: section titles as topics, « À faire » notes as actions.
pub fn fallback_ideas(notes: &[DigestNote]) -> Vec<Idea> {
    let mut ideas: Vec<Idea> = Vec::new();
    for n in notes {
        let text = n.text.trim();
        if let Some(action) = text.strip_prefix("À faire : ")
            && let Some(last) = ideas.last_mut()
        {
            last.actions.push(action.to_string());
            continue;
        }
        if text.is_empty() {
            continue;
        }
        let topic = note_topic(text).unwrap_or("Points clés").to_string();
        let body = text
            .split_once(" — ")
            .map(|(_, b)| b.trim())
            .filter(|b| !b.is_empty())
            .unwrap_or(text);
        ideas.push(Idea {
            text: truncate(body, 400),
            topic,
            emphasis: 1,
            core: false,
            example: String::new(),
            actions: Vec::new(),
            terms: Vec::new(),
            anchors: n.anchor.iter().cloned().collect(),
        });
    }
    ideas
}

/// Extracts the labelled ideas of one source (one call per batch of notes
/// that fits the context). A batch whose answer stays invalid gives
/// [`fallback_ideas`].
pub fn extract_source(
    llm: &dyn LlmClient,
    title: &str,
    digest: &SourceDigest,
    opts: &ProjectOptions,
    on_progress: &mut dyn FnMut(ProjectProgress),
    cancel: &CancelToken,
) -> Result<SourceExtract> {
    let mut extract = SourceExtract {
        overview: digest.overview.trim().to_string(),
        ideas: Vec::new(),
    };
    let notes = &digest.notes;
    if notes.is_empty() {
        if !extract.overview.is_empty() {
            extract.ideas = fallback_ideas(&[DigestNote {
                text: extract.overview.clone(),
                anchor: None,
            }]);
        }
        return Ok(extract);
    }
    let lengths: Vec<usize> = notes.iter().map(|n| n.text.chars().count() + 24).collect();
    let batches = groups(&lengths, opts.block_max_chars);
    for (index, batch) in batches.iter().enumerate() {
        let items = &notes[batch.clone()];
        let mut text = String::new();
        if index == 0 && !digest.overview.trim().is_empty() {
            text.push_str(&format!("Résumé : {}\n\n", digest.overview.trim()));
        }
        for (i, n) in items.iter().enumerate() {
            let at = n
                .anchor
                .as_ref()
                .map(|a| format!(" ({})", a.label()))
                .unwrap_or_default();
            text.push_str(&format!("[n{}]{at} {}\n", i + 1, n.text));
        }
        let req = LlmRequest {
            messages: vec![
                system(EXTRACT_SYSTEM_PROMPT, opts),
                Message::user(format!("Source « {title} » :\n\n{text}")),
            ],
            json_schema: Some(extract_schema()),
            temperature: 0.1,
            max_tokens: opts.reduce_max_tokens,
        };
        on_progress(ProjectProgress::Extract {
            index,
            count: batches.len(),
        });
        let validate = |answer: &str| -> std::result::Result<Vec<Idea>, String> {
            let value = extract_json(answer).map_err(|e| e.to_string())?;
            let raw: ExtractAnswer =
                serde_json::from_value(value).map_err(|e| format!("unexpected JSON shape: {e}"))?;
            let mut seen = HashSet::new();
            let ideas: Vec<Idea> = raw
                .ideas
                .into_iter()
                .filter_map(|i| idea_of(i, items, &mut seen))
                .take(12)
                .collect();
            if ideas.is_empty() {
                return Err("no idea".into());
            }
            Ok(ideas)
        };
        match call_validated(llm, req, opts.retries, cancel, validate) {
            Ok((ideas, _)) => extract.ideas.extend(ideas),
            Err(e) => {
                if let Some(e) = cancelled(e) {
                    return Err(e);
                }
                extract.ideas.extend(fallback_ideas(items));
            }
        }
    }
    Ok(extract)
}

fn idea_of(i: IdeaAnswer, notes: &[DigestNote], seen: &mut HashSet<String>) -> Option<Idea> {
    let text = clean_text(&i.text);
    if text.is_empty() || !seen.insert(normalized(&text)) {
        return None;
    }
    let mut anchors: Vec<Anchor> = Vec::new();
    let mut cited = 0;
    for k in i.notes.iter().filter_map(label_of) {
        if let Some(n) = notes.get(k.wrapping_sub(1)) {
            cited += 1;
            if let Some(a) = &n.anchor
                && !anchors.contains(a)
            {
                anchors.push(a.clone());
            }
        }
    }
    let mut emphasis = match &i.emphasis {
        Value::Number(n) => n.as_u64().unwrap_or(1).clamp(1, 3) as u8,
        Value::String(s) => s.trim().parse::<u8>().unwrap_or(1).clamp(1, 3),
        _ => 1,
    };
    // Repetition seen in the notes: said in three places or more.
    if cited >= 3 {
        emphasis = (emphasis + 1).min(3);
    }
    let topic = clean_text(&i.topic);
    Some(Idea {
        text,
        topic: if topic.is_empty() {
            "Points clés".into()
        } else {
            truncate(&topic, 60)
        },
        emphasis,
        core: i.role.trim() == "core",
        example: clean_text(&i.example),
        actions: clean_list(i.actions, 2),
        terms: i
            .terms
            .into_iter()
            .filter_map(|t| {
                let term = clean_text(&t.term);
                let definition = clean_text(&t.definition);
                (!term.is_empty() && !definition.is_empty()).then(|| Term {
                    term: truncate(&term, 60),
                    definition: truncate(&definition, 200),
                })
            })
            .take(3)
            .collect(),
        anchors,
    })
}

/// Ideas of a source read by an older version (themes only): each point
/// becomes an idea of its theme; the first point of a theme is its core.
pub fn extract_of_themes(overview: &str, themes: &[Theme]) -> SourceExtract {
    let mut ideas = Vec::new();
    for theme in themes {
        for (i, p) in theme.points.iter().enumerate() {
            let anchors: Vec<Anchor> = p.refs.iter().filter_map(|r| r.anchor.clone()).collect();
            ideas.push(Idea {
                text: p.text.clone(),
                topic: theme.title.clone(),
                emphasis: (1 + anchors.len().saturating_sub(1)).min(3) as u8,
                core: i == 0,
                example: String::new(),
                actions: Vec::new(),
                terms: Vec::new(),
                anchors,
            });
        }
    }
    SourceExtract {
        overview: overview.to_string(),
        ideas,
    }
}

/// The ideas of a source grouped by topic (« Par source » tab, and the
/// cached themes of older versions).
pub fn themes_of_extract(source_id: &str, extract: &SourceExtract) -> Vec<Theme> {
    let mut out: Vec<Theme> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for idea in &extract.ideas {
        let key = normalized(&idea.topic);
        let i = *index.entry(key).or_insert_with(|| {
            out.push(Theme {
                title: idea.topic.clone(),
                summary: String::new(),
                points: Vec::new(),
            });
            out.len() - 1
        });
        let mut refs: Vec<SourceRef> = idea
            .anchors
            .iter()
            .take(3)
            .map(|a| SourceRef {
                source_id: source_id.to_string(),
                anchor: Some(a.clone()),
            })
            .collect();
        if refs.is_empty() {
            refs.push(SourceRef {
                source_id: source_id.to_string(),
                anchor: None,
            });
        }
        out[i].points.push(KeyPoint {
            text: idea.text.clone(),
            refs,
        });
    }
    out
}

// --- (b) Clusters and scores ---------------------------------------------

/// A ready source of the project.
#[derive(Debug, Clone, PartialEq)]
pub struct CourseSource {
    pub source_id: String,
    pub title: String,
    pub extract: SourceExtract,
    /// A video: its timed citations can give an image.
    pub video: bool,
    pub duration_s: Option<f64>,
}

/// An idea of the project: `(source index, idea index)`.
pub type IdeaRef = (usize, usize);

/// Ideas that go together (a future chapter).
#[derive(Debug, Clone, PartialEq)]
pub struct Cluster {
    pub title: String,
    /// Normalised topics it is made of (the first gives the chapter id).
    pub topics: Vec<String>,
    pub ideas: Vec<IdeaRef>,
}

/// Why a cluster comes first: every part is between 0 and 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Score {
    /// Share of the project's sources that mention it.
    pub sources: f32,
    /// Author emphasis (mean of its three most emphasised ideas).
    pub emphasis: f32,
    /// Share of its ideas that others depend on.
    pub core: f32,
    /// Amount of material, relative to the largest cluster.
    pub mass: f32,
    pub total: f32,
}

/// Weights of [`Score::total`].
pub const WEIGHTS: [f32; 4] = [0.35, 0.30, 0.20, 0.15];

fn idea(sources: &[CourseSource], r: IdeaRef) -> &Idea {
    &sources[r.0].extract.ideas[r.1]
}

/// Scores of the clusters (same order).
pub fn score_clusters(clusters: &[Cluster], sources: &[CourseSource]) -> Vec<Score> {
    let total_sources = sources.len().max(1) as f32;
    let max_mass = clusters
        .iter()
        .map(|c| c.ideas.len())
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    clusters
        .iter()
        .map(|c| {
            let n_sources = c.ideas.iter().map(|r| r.0).collect::<HashSet<_>>().len() as f32;
            let mut emph: Vec<u8> = c.ideas.iter().map(|&r| idea(sources, r).emphasis).collect();
            emph.sort_unstable_by(|a, b| b.cmp(a));
            emph.truncate(3);
            let emphasis = if emph.is_empty() {
                0.0
            } else {
                let mean = emph.iter().map(|&e| e as f32).sum::<f32>() / emph.len() as f32;
                ((mean - 1.0) / 2.0).clamp(0.0, 1.0)
            };
            let core = if c.ideas.is_empty() {
                0.0
            } else {
                c.ideas.iter().filter(|&&r| idea(sources, r).core).count() as f32
                    / c.ideas.len() as f32
            };
            let s = Score {
                sources: n_sources / total_sources,
                emphasis,
                core,
                mass: c.ideas.len() as f32 / max_mass,
                total: 0.0,
            };
            Score {
                total: WEIGHTS[0] * s.sources
                    + WEIGHTS[1] * s.emphasis
                    + WEIGHTS[2] * s.core
                    + WEIGHTS[3] * s.mass,
                ..s
            }
        })
        .collect()
}

/// Levels of chapters sorted by decreasing score, from their score relative
/// to the first one: the first is « Essentiel », the second too when close
/// (≥ 85 %) and there are three chapters or more; then « Important » down
/// to 45 %, « Bon à savoir » below. `merged_tail`: the last chapter holds
/// the leftovers and is « Bon à savoir ».
pub fn levels_of(totals: &[f32], merged_tail: bool) -> Vec<Level> {
    let top = totals.first().copied().unwrap_or(0.0).max(f32::EPSILON);
    let n = totals.len();
    totals
        .iter()
        .enumerate()
        .map(|(rank, &t)| {
            let r = t / top;
            if merged_tail && rank + 1 == n && rank > 0 {
                Level::Bonus
            } else if rank == 0 || (rank == 1 && n >= 3 && r >= 0.85) {
                Level::Essential
            } else if r >= 0.45 {
                Level::Important
            } else {
                Level::Bonus
            }
        })
        .collect()
}

const STOP_WORDS: &[&str] = &[
    "le", "la", "les", "un", "une", "des", "de", "du", "d", "l", "et", "ou", "en", "à", "a", "au",
    "aux", "pour", "par", "sur", "dans", "avec", "son", "sa", "ses", "the", "of", "and", "to",
    "in", "for", "on", "with", "an", "is",
];

fn content_words(s: &str) -> HashSet<String> {
    normalized(s)
        .split_whitespace()
        .filter(|w| !STOP_WORDS.contains(w))
        .map(|w| w.trim_end_matches('s').to_string())
        .filter(|w| w.chars().count() > 2)
        .collect()
}

/// Topics of the same subject, by shared words (deterministic fallback).
fn similar(a: &str, b: &str) -> bool {
    let (a, b) = (content_words(a), content_words(b));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let common = a.intersection(&b).count() as f32;
    common / a.len().min(b.len()) as f32 >= 0.5
}

/// The topics of the project: ideas grouped by normalised topic, in the
/// order of the sources.
fn topic_groups(sources: &[CourseSource]) -> Vec<Cluster> {
    let mut out: Vec<Cluster> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for (s, source) in sources.iter().enumerate() {
        for (i, idea) in source.extract.ideas.iter().enumerate() {
            let key = normalized(&idea.topic);
            let k = *index.entry(key.clone()).or_insert_with(|| {
                out.push(Cluster {
                    title: idea.topic.clone(),
                    topics: vec![key],
                    ideas: Vec::new(),
                });
                out.len() - 1
            });
            out[k].ideas.push((s, i));
        }
    }
    out
}

/// Merges topics that share their main words (no LLM).
pub fn fallback_clusters(topics: Vec<Cluster>) -> Vec<Cluster> {
    let mut out: Vec<Cluster> = Vec::new();
    for t in topics {
        match out.iter_mut().find(|c| similar(&c.title, &t.title)) {
            Some(c) => {
                c.topics.extend(t.topics);
                c.ideas.extend(t.ideas);
            }
            None => out.push(t),
        }
    }
    out
}

pub const CLUSTER_SYSTEM_PROMPT: &str = "Tu reçois les sujets ([T1], [T2]…) relevés dans les sources d'un même projet, chacun avec quelques idées d'exemple. Regroupe les sujets qui parlent de la même chose : chaque groupe deviendra un chapitre d'une fiche de cours.
- chapters : 2 à 6 chapitres. title = le sujet du chapitre en 2 à 6 mots ; members = les étiquettes des sujets regroupés (par ex. [\"T1\", \"T4\"]).
Chaque sujet va dans exactement un chapitre. Réponds uniquement en JSON.";

pub fn cluster_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "chapters": {
                "type": "array",
                "minItems": 1,
                "maxItems": 8,
                "items": {
                    "type": "object",
                    "properties": {
                        "title": { "type": "string" },
                        "members": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["title", "members"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["chapters"],
        "additionalProperties": false
    })
}

#[derive(Debug, Deserialize)]
struct ClusterAnswer {
    chapters: Vec<ClusterItem>,
}

#[derive(Debug, Deserialize)]
struct ClusterItem {
    title: String,
    #[serde(default)]
    members: Vec<Value>,
}

fn render_topics(topics: &[Cluster], sources: &[CourseSource], samples: usize) -> String {
    let mut out = String::new();
    for (i, t) in topics.iter().enumerate() {
        let mut titles: Vec<&str> = Vec::new();
        for r in &t.ideas {
            let title = sources[r.0].title.as_str();
            if !titles.contains(&title) {
                titles.push(title);
            }
        }
        out.push_str(&format!(
            "[T{}] {} (sources : {})\n",
            i + 1,
            t.title,
            truncate(&titles.join(", "), 100)
        ));
        for &r in t.ideas.iter().take(samples) {
            out.push_str(&format!("  - {}\n", truncate(&idea(sources, r).text, 120)));
        }
    }
    out
}

/// Groups the topics into clusters: one LLM call says which topics go
/// together, the ideas are moved by code (nothing invented or lost).
fn cluster(
    llm: &dyn LlmClient,
    sources: &[CourseSource],
    opts: &ProjectOptions,
    on_progress: &mut dyn FnMut(ProjectProgress),
    cancel: &CancelToken,
    fallback: &mut bool,
) -> Result<Vec<Cluster>> {
    let mut topics = topic_groups(sources);
    if topics.len() <= 2 {
        return Ok(topics);
    }
    // The largest topics first: when the list is too long, the smallest
    // ones are grouped without the LLM.
    topics.sort_by_key(|t| std::cmp::Reverse(t.ideas.len()));
    let mut shown = topics.len();
    let text = loop {
        let part = &topics[..shown];
        if let Some(text) = [2, 1, 0]
            .into_iter()
            .map(|s| render_topics(part, sources, s))
            .find(|t| t.chars().count() <= opts.reduce_max_chars)
        {
            break text;
        }
        shown -= 1;
        if shown <= 1 {
            *fallback = true;
            return Ok(fallback_clusters(topics));
        }
    };
    let rest = topics.split_off(shown);
    on_progress(ProjectProgress::Cluster {
        count: topics.len(),
    });
    let req = LlmRequest {
        messages: vec![system(CLUSTER_SYSTEM_PROMPT, opts), Message::user(text)],
        json_schema: Some(cluster_schema()),
        temperature: 0.1,
        max_tokens: opts.map_max_tokens,
    };
    let n = topics.len();
    let validate = |answer: &str| -> std::result::Result<ClusterAnswer, String> {
        let value = extract_json(answer).map_err(|e| e.to_string())?;
        let raw: ClusterAnswer =
            serde_json::from_value(value).map_err(|e| format!("unexpected JSON shape: {e}"))?;
        let assigned = raw
            .chapters
            .iter()
            .flat_map(|c| c.members.iter().filter_map(label_of))
            .filter(|&k| (1..=n).contains(&k))
            .count();
        if assigned == 0 {
            return Err("no topic is assigned".into());
        }
        Ok(raw)
    };
    let mut out = match call_validated(llm, req, opts.retries, cancel, validate) {
        Ok((answer, _)) => {
            let mut used = vec![false; n];
            let mut out: Vec<Cluster> = Vec::new();
            for c in answer.chapters {
                let title = clean_text(&c.title);
                let mut cluster = Cluster {
                    title: truncate(&title, 80),
                    topics: Vec::new(),
                    ideas: Vec::new(),
                };
                for k in c.members.iter().filter_map(label_of) {
                    let Some(k) = k.checked_sub(1).filter(|&k| k < n) else {
                        continue;
                    };
                    if std::mem::replace(&mut used[k], true) {
                        continue;
                    }
                    cluster.topics.extend(topics[k].topics.iter().cloned());
                    cluster.ideas.extend(topics[k].ideas.iter().copied());
                    if cluster.title.is_empty() {
                        cluster.title = topics[k].title.clone();
                    }
                }
                if !cluster.ideas.is_empty() {
                    out.push(cluster);
                }
            }
            for (k, t) in topics.into_iter().enumerate() {
                if !used[k] {
                    out.push(t);
                }
            }
            out
        }
        Err(e) => {
            if let Some(e) = cancelled(e) {
                return Err(e);
            }
            *fallback = true;
            fallback_clusters(topics)
        }
    };
    out.extend(fallback_clusters(rest));
    Ok(out)
}

/// A key made of the first topic: `gestion-des-erreurs`.
fn slug(s: &str) -> String {
    let words: Vec<&str> = s.split_whitespace().collect();
    let mut out = words.join("-");
    if out.chars().count() > 48 {
        out = out.chars().take(48).collect();
    }
    if out.is_empty() { "c".into() } else { out }
}

fn unique(id: String, taken: &mut HashSet<String>) -> String {
    let mut candidate = id.clone();
    let mut n = 2;
    while !taken.insert(candidate.clone()) {
        candidate = format!("{id}-{n}");
        n += 1;
    }
    candidate
}

/// A cluster chosen as a chapter, with its order and level.
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    pub id: String,
    pub cluster: Cluster,
    pub score: Score,
    pub level: Level,
}

/// Orders the clusters by score, keeps [`MAX_CHAPTERS`] (the leftovers
/// are merged into the last one) and gives their levels.
pub fn plan_chapters(clusters: Vec<Cluster>, sources: &[CourseSource]) -> Vec<Planned> {
    let scores = score_clusters(&clusters, sources);
    let mut scored: Vec<(Cluster, Score)> = clusters.into_iter().zip(scores).collect();
    // Stable: equal scores keep the order of the sources.
    scored.sort_by(|a, b| b.1.total.total_cmp(&a.1.total));
    let merged_tail = scored.len() > MAX_CHAPTERS;
    if merged_tail {
        let rest = scored.split_off(MAX_CHAPTERS - 1);
        let mut tail = rest[0].clone();
        for (c, _) in rest.into_iter().skip(1) {
            tail.0.topics.extend(c.topics);
            tail.0.ideas.extend(c.ideas);
        }
        scored.push(tail);
    }
    let totals: Vec<f32> = scored.iter().map(|(_, s)| s.total).collect();
    let levels = levels_of(&totals, merged_tail);
    let mut taken = HashSet::new();
    scored
        .into_iter()
        .zip(levels)
        .map(|((cluster, score), level)| Planned {
            id: unique(
                slug(cluster.topics.first().map(String::as_str).unwrap_or("")),
                &mut taken,
            ),
            cluster,
            score,
            level,
        })
        .collect()
}

// --- (c) Chapters ---------------------------------------------------------

pub const CHAPTER_SYSTEM_PROMPT: &str = "Tu écris un chapitre d'une fiche de cours claire et neutre, à partir d'idées relevées dans une ou plusieurs sources.
Règles : une idée par paragraphe, phrases courtes, aucune répétition ; fusionne les sources (n'écris jamais « la vidéo 1 dit… ») et ne cite aucune source ; définis chaque terme technique en une demi-phrase à sa première apparition et mets le mot-clé en gras avec **…** ; n'invente rien.
Champs :
- title : titre du chapitre, 3 à 8 mots, qui dit l'idée ;
- takeaway : « À retenir », une seule phrase ;
- principle : « Le principe », {principle} ;
- example : « L'exemple », un exemple concret tiré des idées, 1 ou 2 phrases, ou \"\" ;
- avoid / prefer : une erreur courante et la bonne pratique qui lui répond, une phrase chacune, ou \"\" si les idées n'en parlent pas ;
- actions : « À appliquer », {actions} concrètes, à l'infinitif ;
- details : faits secondaires et chiffres, {details}.
Réponds uniquement en JSON.";

/// Sizes of a chapter by level: the essentials take most of the sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub ideas: usize,
    pub principle: &'static str,
    pub actions: usize,
    pub details: usize,
    pub max_tokens: u32,
}

pub fn budget(level: Level) -> Budget {
    match level {
        Level::Essential => Budget {
            ideas: 14,
            principle: "2 à 4 phrases",
            actions: 3,
            details: 3,
            max_tokens: 900,
        },
        Level::Important => Budget {
            ideas: 9,
            principle: "2 ou 3 phrases",
            actions: 2,
            details: 2,
            max_tokens: 650,
        },
        Level::Bonus => Budget {
            ideas: 6,
            principle: "2 ou 3 phrases qui résument tout le chapitre",
            actions: 1,
            details: 0,
            max_tokens: 400,
        },
    }
}

pub fn chapter_schema() -> Value {
    let s = json!({ "type": "string" });
    json!({
        "type": "object",
        "properties": {
            "title": s, "takeaway": s, "principle": s, "example": s,
            "avoid": s, "prefer": s,
            "actions": { "type": "array", "items": { "type": "string" }, "maxItems": 3 },
            "details": { "type": "array", "items": { "type": "string" }, "maxItems": 3 }
        },
        "required": ["title", "takeaway", "principle", "example", "avoid", "prefer", "actions", "details"],
        "additionalProperties": false
    })
}

#[derive(Debug, Deserialize)]
struct ChapterAnswer {
    title: String,
    #[serde(default)]
    takeaway: String,
    principle: String,
    #[serde(default)]
    example: String,
    #[serde(default)]
    avoid: String,
    #[serde(default)]
    prefer: String,
    #[serde(default)]
    actions: Vec<String>,
    #[serde(default)]
    details: Vec<String>,
}

/// The ideas of a chapter, most emphasised (then core) first.
fn ranked(planned: &Planned, sources: &[CourseSource]) -> Vec<IdeaRef> {
    let mut ideas = planned.cluster.ideas.clone();
    ideas.sort_by_key(|&r| {
        let i = idea(sources, r);
        (std::cmp::Reverse(i.emphasis), !i.core)
    });
    ideas
}

fn chapter_prompt(planned: &Planned, sources: &[CourseSource], ideas: &[IdeaRef]) -> String {
    let n_sources = planned
        .cluster
        .ideas
        .iter()
        .map(|r| r.0)
        .collect::<HashSet<_>>()
        .len();
    let mut text = format!(
        "Niveau : {} (dit par {n_sources} source(s) sur {}).\nSujet proposé : {}\n\nIdées (★ = mise en avant par l'auteur) :\n",
        planned.level.label(),
        sources.len(),
        planned.cluster.title
    );
    let mut terms: Vec<&Term> = Vec::new();
    let mut actions: Vec<&str> = Vec::new();
    for &r in ideas {
        let i = idea(sources, r);
        let star = if i.emphasis >= 3 { "★ " } else { "" };
        text.push_str(&format!("- {star}{}", i.text));
        if !i.example.is_empty() {
            text.push_str(&format!(" (exemple : {})", i.example));
        }
        text.push('\n');
        for t in &i.terms {
            if !terms
                .iter()
                .any(|x| normalized(&x.term) == normalized(&t.term))
            {
                terms.push(t);
            }
        }
        for a in &i.actions {
            if !actions.contains(&a.as_str()) {
                actions.push(a);
            }
        }
    }
    if !terms.is_empty() {
        text.push_str("\nTermes :\n");
        for t in terms.iter().take(6) {
            text.push_str(&format!("- {} : {}\n", t.term, t.definition));
        }
    }
    if !actions.is_empty() {
        text.push_str("\nActions proposées :\n");
        for a in actions.iter().take(6) {
            text.push_str(&format!("- {a}\n"));
        }
    }
    text
}

/// The chapter written from the ideas alone.
fn fallback_chapter(planned: &Planned, sources: &[CourseSource], ideas: &[IdeaRef]) -> Chapter {
    let b = budget(planned.level);
    let texts: Vec<&str> = ideas
        .iter()
        .map(|&r| idea(sources, r).text.as_str())
        .collect();
    let (takeaway, principle) = if planned.level == Level::Bonus {
        (
            String::new(),
            texts.iter().take(3).copied().collect::<Vec<_>>().join(" "),
        )
    } else {
        (
            texts.first().map(|s| s.to_string()).unwrap_or_default(),
            texts
                .iter()
                .skip(1)
                .take(3)
                .copied()
                .collect::<Vec<_>>()
                .join(" "),
        )
    };
    let mut actions: Vec<String> = Vec::new();
    for &r in ideas {
        for a in &idea(sources, r).actions {
            if !actions.iter().any(|x| normalized(x) == normalized(a)) {
                actions.push(a.clone());
            }
        }
    }
    actions.truncate(b.actions);
    let skip = if planned.level == Level::Bonus { 3 } else { 4 };
    Chapter {
        id: planned.id.clone(),
        title: planned.cluster.title.clone(),
        level: planned.level,
        score: planned.score.total,
        takeaway,
        source_ids: Vec::new(),
        principle: if principle.is_empty() {
            texts.first().map(|s| s.to_string()).unwrap_or_default()
        } else {
            principle
        },
        example: ideas
            .iter()
            .map(|&r| idea(sources, r).example.as_str())
            .find(|e| !e.is_empty())
            .unwrap_or_default()
            .to_string(),
        compare: None,
        actions,
        details: texts
            .iter()
            .skip(skip)
            .take(b.details)
            .map(|s| s.to_string())
            .collect(),
        refs: Vec::new(),
        moments: Vec::new(),
        figure: None,
    }
}

/// Citations of a chapter: the main place of its most emphasised ideas
/// (at most 4 chips, by source then time), and its video moments.
fn citations(
    planned: &Planned,
    sources: &[CourseSource],
    ideas: &[IdeaRef],
) -> (Vec<String>, Vec<SourceRef>, Vec<SourceRef>) {
    let mut source_ids: Vec<usize> = planned.cluster.ideas.iter().map(|r| r.0).collect();
    source_ids.sort_unstable();
    source_ids.dedup();
    let mut refs: Vec<(usize, SourceRef)> = Vec::new();
    let mut moments: Vec<SourceRef> = Vec::new();
    for &r in ideas {
        let source = &sources[r.0];
        for (k, a) in idea(sources, r).anchors.iter().enumerate() {
            let sref = SourceRef {
                source_id: source.source_id.clone(),
                anchor: Some(a.clone()),
            };
            if k == 0 && refs.len() < 4 && !refs.iter().any(|(_, x)| x == &sref) {
                refs.push((r.0, sref.clone()));
            }
            if source.video
                && matches!(a, Anchor::Time { .. })
                && moments.len() < 8
                && !moments.contains(&sref)
            {
                moments.push(sref);
            }
        }
    }
    // Every source of the chapter has a chip.
    for &s in &source_ids {
        if !refs.iter().any(|(i, _)| *i == s) {
            refs.push((
                s,
                SourceRef {
                    source_id: sources[s].source_id.clone(),
                    anchor: None,
                },
            ));
        }
    }
    let time = |r: &SourceRef| match &r.anchor {
        Some(Anchor::Time { t }) => *t,
        Some(Anchor::Page { page }) => *page as f64,
        _ => f64::MAX,
    };
    refs.sort_by(|a, b| a.0.cmp(&b.0).then(time(&a.1).total_cmp(&time(&b.1))));
    (
        source_ids
            .into_iter()
            .map(|s| sources[s].source_id.clone())
            .collect(),
        refs.into_iter().map(|(_, r)| r).collect(),
        moments,
    )
}

fn write_chapter(
    llm: &dyn LlmClient,
    planned: &Planned,
    sources: &[CourseSource],
    opts: &ProjectOptions,
    cancel: &CancelToken,
    fallback: &mut bool,
) -> Result<Chapter> {
    let b = budget(planned.level);
    let mut ideas = ranked(planned, sources);
    ideas.truncate(b.ideas);
    // Fits the context: fewer ideas when they are long.
    while ideas.len() > 1
        && chapter_prompt(planned, sources, &ideas).chars().count() > opts.block_max_chars
    {
        ideas.pop();
    }
    let prompt = CHAPTER_SYSTEM_PROMPT
        .replace("{principle}", b.principle)
        .replace(
            "{actions}",
            &match b.actions {
                1 => "0 ou 1 action".to_string(),
                n => format!("1 à {n} actions"),
            },
        )
        .replace(
            "{details}",
            &match b.details {
                0 => "aucun (liste vide)".to_string(),
                n => format!("0 à {n}"),
            },
        );
    let req = LlmRequest {
        messages: vec![
            system(&prompt, opts),
            Message::user(chapter_prompt(planned, sources, &ideas)),
        ],
        json_schema: Some(chapter_schema()),
        temperature: 0.3,
        max_tokens: b.max_tokens,
    };
    let level = planned.level;
    let validate = |answer: &str| -> std::result::Result<ChapterAnswer, String> {
        let value = extract_json(answer).map_err(|e| e.to_string())?;
        let raw: ChapterAnswer =
            serde_json::from_value(value).map_err(|e| format!("unexpected JSON shape: {e}"))?;
        if raw.title.trim().is_empty() || raw.principle.trim().is_empty() {
            return Err("title or principle is empty".into());
        }
        if level != Level::Bonus && raw.takeaway.trim().is_empty() {
            return Err("takeaway is empty".into());
        }
        Ok(raw)
    };
    let mut chapter = match call_validated(llm, req, opts.retries, cancel, validate) {
        Ok((a, _)) => {
            let avoid = clean_text(&a.avoid);
            let prefer = clean_text(&a.prefer);
            Chapter {
                id: planned.id.clone(),
                title: truncate(&clean_text(&a.title), 90),
                level,
                score: planned.score.total,
                takeaway: if level == Level::Bonus {
                    String::new()
                } else {
                    truncate(a.takeaway.trim(), 300)
                },
                source_ids: Vec::new(),
                principle: truncate(a.principle.trim(), 1_200),
                example: truncate(a.example.trim(), 500),
                compare: (level != Level::Bonus && !avoid.is_empty() && !prefer.is_empty())
                    .then_some(Compare { avoid, prefer }),
                actions: clean_list(a.actions, b.actions),
                details: clean_list(a.details, b.details),
                refs: Vec::new(),
                moments: Vec::new(),
                figure: None,
            }
        }
        Err(e) => {
            if let Some(e) = cancelled(e) {
                return Err(e);
            }
            *fallback = true;
            fallback_chapter(planned, sources, &ideas)
        }
    };
    let all = ranked(planned, sources);
    let (source_ids, refs, moments) = citations(planned, sources, &all);
    chapter.source_ids = source_ids;
    chapter.refs = refs;
    chapter.moments = moments;
    Ok(chapter)
}

// --- (d) Summary, concept map, checklist ------------------------------------

pub const OVERVIEW_SYSTEM_PROMPT: &str = "Tu reçois les chapitres d'une fiche de cours ([C1], [C2]…, du plus important au moins important) et la liste de ses sources. Écris, sur un ton neutre :
- tldr : « En 30 secondes », exactement 3 phrases courtes qui donnent les idées essentielles, la plus importante d'abord ; mets le mot-clé de chaque phrase en gras avec **…** ;
- center : l'idée centrale du projet, en 2 à 4 mots ;
- together : {together}
Ne cite aucune source dans tldr. Réponds uniquement en JSON.";

pub fn overview_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "tldr": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 3 },
            "center": { "type": "string" },
            "together": { "type": "string" }
        },
        "required": ["tldr", "center", "together"],
        "additionalProperties": false
    })
}

#[derive(Debug, Deserialize)]
struct OverviewAnswer {
    tldr: Vec<String>,
    #[serde(default)]
    center: String,
    #[serde(default)]
    together: String,
}

pub const MAP_SYSTEM_PROMPT: &str = "Tu reçois les chapitres d'une fiche de cours ([C1], [C2]…) avec leurs sujets et leurs termes. Construis la carte des notions : pour chaque chapitre, une notion principale et ses notions secondaires.
- notions : chapter = l'étiquette du chapitre (par ex. \"C1\") ; label = la notion en 1 à 3 mots ; children = 0 à 3 notions secondaires, 1 à 3 mots chacune.
Réponds uniquement en JSON.";

pub fn map_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "notions": {
                "type": "array",
                "minItems": 1,
                "maxItems": 6,
                "items": {
                    "type": "object",
                    "properties": {
                        "chapter": { "type": "string" },
                        "label": { "type": "string" },
                        "children": { "type": "array", "items": { "type": "string" }, "maxItems": 3 }
                    },
                    "required": ["chapter", "label", "children"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["notions"],
        "additionalProperties": false
    })
}

#[derive(Debug, Deserialize)]
struct MapAnswer {
    notions: Vec<NotionAnswer>,
}

#[derive(Debug, Deserialize)]
struct NotionAnswer {
    #[serde(default)]
    chapter: Value,
    label: String,
    #[serde(default)]
    children: Vec<String>,
}

pub const CHECKLIST_SYSTEM_PROMPT: &str = "Tu reçois les chapitres d'une fiche de cours ([C1], [C2]…, du plus important au moins important) avec leurs actions. Écris la checklist pour passer à l'action.
- items : 5 à 8 actions concrètes et vérifiables, une phrase courte chacune, de la plus importante à la moins importante, sans doublon ; chapter = l'étiquette du chapitre d'où vient l'action.
Réponds uniquement en JSON.";

pub fn checklist_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "items": {
                "type": "array",
                "minItems": 1,
                "maxItems": 8,
                "items": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string" },
                        "chapter": { "type": "string" }
                    },
                    "required": ["text", "chapter"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["items"],
        "additionalProperties": false
    })
}

#[derive(Debug, Deserialize)]
struct ChecklistAnswer {
    items: Vec<ItemAnswer>,
}

#[derive(Debug, Deserialize)]
struct ItemAnswer {
    text: String,
    #[serde(default)]
    chapter: Value,
}

fn chapters_text(chapters: &[Chapter], with: impl Fn(&Chapter) -> String) -> String {
    chapters
        .iter()
        .enumerate()
        .map(|(i, c)| {
            format!(
                "[C{}] {} — {}\n{}",
                i + 1,
                c.title,
                c.level.label(),
                with(c)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// First sentence of a text, at most `max` characters.
fn first_sentence(s: &str, max: usize) -> String {
    let s = s.trim();
    let end = s
        .char_indices()
        .find(|&(i, c)| matches!(c, '.' | '!' | '?') && s[i + c.len_utf8()..].starts_with(' '))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(s.len());
    truncate(&s[..end], max)
}

fn fallback_together(chapters: &[Chapter], sources: &[CourseSource]) -> String {
    if sources.len() < 2 {
        return String::new();
    }
    let shared: Vec<String> = chapters
        .iter()
        .filter(|c| c.source_ids.len() >= 2)
        .map(|c| format!("« {} »", c.title))
        .collect();
    let mut out = if shared.is_empty() {
        format!(
            "Les {} sources traitent de sujets différents et se complètent.",
            sources.len()
        )
    } else {
        format!(
            "Les {} sources se rejoignent sur {}.",
            sources.len(),
            shared.join(", ")
        )
    };
    if let Some(c) = chapters.iter().find(|c| c.source_ids.len() == 1)
        && let Some(s) = sources.iter().find(|s| s.source_id == c.source_ids[0])
    {
        out.push_str(&format!(
            " « {} » n'est traité que par « {} ».",
            c.title, s.title
        ));
    }
    out
}

fn short_label(s: &str) -> String {
    let words: Vec<&str> = s.split_whitespace().take(4).collect();
    truncate(&words.join(" "), 40)
}

fn fallback_notion(c: &Chapter, planned: Option<&Planned>, sources: &[CourseSource]) -> Notion {
    let label = short_label(&c.title);
    let mut children: Vec<String> = Vec::new();
    if let Some(p) = planned {
        for &r in &p.cluster.ideas {
            let i = idea(sources, r);
            for candidate in
                std::iter::once(i.topic.as_str()).chain(i.terms.iter().map(|t| t.term.as_str()))
            {
                let c = short_label(candidate);
                if children.len() < 3
                    && normalized(&c) != normalized(&label)
                    && !children.iter().any(|x| normalized(x) == normalized(&c))
                {
                    children.push(c);
                }
            }
        }
    }
    Notion {
        label,
        chapter: Some(c.id.clone()),
        essential: c.level == Level::Essential,
        children,
    }
}

fn chapter_index(v: &Value, n: usize) -> Option<usize> {
    label_of(v)
        .and_then(|k| k.checked_sub(1))
        .filter(|&k| k < n)
}

/// A key of the checklist item made of its words.
fn item_id(text: &str, taken: &mut HashSet<String>) -> String {
    unique(
        format!("k-{}", slug(&truncate(&normalized(text), 40))),
        taken,
    )
}

#[allow(clippy::too_many_arguments)]
fn finish(
    llm: &dyn LlmClient,
    project_title: &str,
    chapters: &[Chapter],
    planned: &[Planned],
    sources: &[CourseSource],
    opts: &ProjectOptions,
    on_progress: &mut dyn FnMut(ProjectProgress),
    cancel: &CancelToken,
    fallback: &mut bool,
) -> Result<(Vec<String>, ConceptMap, String, Vec<ChecklistItem>)> {
    let count = 3;
    // 1. « En 30 secondes », central idea, « ensemble ».
    on_progress(ProjectProgress::Finish { index: 0, count });
    let together_rule = if sources.len() >= 2 {
        "ce que les sources disent ensemble, en 2 ou 3 phrases : en quoi elles se complètent, se recoupent ou se contredisent (sans « la vidéo 1 dit… »)."
    } else {
        "\"\" (une seule source)."
    };
    let mut text = chapters_text(chapters, |c| {
        format!(
            "  À retenir : {}\n",
            if c.takeaway.is_empty() {
                first_sentence(&c.principle, 200)
            } else {
                c.takeaway.clone()
            }
        )
    });
    text.push_str("\nSources :\n");
    for s in sources {
        text.push_str(&format!(
            "- {} : {}\n",
            s.title,
            first_sentence(&s.extract.overview, 200)
        ));
    }
    let req = LlmRequest {
        messages: vec![
            system(
                &OVERVIEW_SYSTEM_PROMPT.replace("{together}", together_rule),
                opts,
            ),
            Message::user(format!("Projet « {project_title} »\n\n{text}")),
        ],
        json_schema: Some(overview_schema()),
        temperature: 0.2,
        max_tokens: 600,
    };
    let validate = |answer: &str| -> std::result::Result<OverviewAnswer, String> {
        let value = extract_json(answer).map_err(|e| e.to_string())?;
        let raw: OverviewAnswer =
            serde_json::from_value(value).map_err(|e| format!("unexpected JSON shape: {e}"))?;
        if raw.tldr.iter().filter(|s| !s.trim().is_empty()).count() < 2 {
            return Err("tldr needs 3 sentences".into());
        }
        Ok(raw)
    };
    let (tldr, center, together) = match call_validated(llm, req, opts.retries, cancel, validate) {
        Ok((a, _)) => {
            let together = if sources.len() >= 2 {
                truncate(a.together.trim(), 600)
            } else {
                String::new()
            };
            let center = short_label(&clean_text(&a.center));
            (
                a.tldr
                    .iter()
                    .map(|s| truncate(s.trim(), 300))
                    .filter(|s| !s.is_empty())
                    .take(3)
                    .collect(),
                if center.is_empty() {
                    short_label(project_title)
                } else {
                    center
                },
                if together.is_empty() {
                    fallback_together(chapters, sources)
                } else {
                    together
                },
            )
        }
        Err(e) => {
            if let Some(e) = cancelled(e) {
                return Err(e);
            }
            *fallback = true;
            (
                chapters
                    .iter()
                    .take(3)
                    .map(|c| {
                        if c.takeaway.is_empty() {
                            first_sentence(&c.principle, 300)
                        } else {
                            c.takeaway.clone()
                        }
                    })
                    .collect(),
                short_label(project_title),
                fallback_together(chapters, sources),
            )
        }
    };

    // 2. Concept map.
    on_progress(ProjectProgress::Finish { index: 1, count });
    let text = chapters_text(chapters, |c| {
        let p = planned.iter().find(|p| p.id == c.id);
        let mut topics: Vec<String> = Vec::new();
        let mut terms: Vec<String> = Vec::new();
        if let Some(p) = p {
            for &r in &p.cluster.ideas {
                let i = idea(sources, r);
                if !topics.contains(&i.topic) {
                    topics.push(i.topic.clone());
                }
                for t in &i.terms {
                    if !terms.contains(&t.term) {
                        terms.push(t.term.clone());
                    }
                }
            }
        }
        format!(
            "  Sujets : {}\n  Termes : {}\n",
            truncate(&topics.join(", "), 200),
            truncate(&terms.join(", "), 200)
        )
    });
    let req = LlmRequest {
        messages: vec![system(MAP_SYSTEM_PROMPT, opts), Message::user(text)],
        json_schema: Some(map_schema()),
        temperature: 0.1,
        max_tokens: 500,
    };
    let n = chapters.len();
    let validate = |answer: &str| -> std::result::Result<MapAnswer, String> {
        let value = extract_json(answer).map_err(|e| e.to_string())?;
        let raw: MapAnswer =
            serde_json::from_value(value).map_err(|e| format!("unexpected JSON shape: {e}"))?;
        if !raw
            .notions
            .iter()
            .any(|x| chapter_index(&x.chapter, n).is_some() && !x.label.trim().is_empty())
        {
            return Err("no notion names a chapter".into());
        }
        Ok(raw)
    };
    let answered: Vec<Option<Notion>> =
        match call_validated(llm, req, opts.retries, cancel, validate) {
            Ok((a, _)) => {
                let mut by_chapter: Vec<Option<Notion>> = vec![None; n];
                for x in a.notions {
                    let Some(k) = chapter_index(&x.chapter, n) else {
                        continue;
                    };
                    let label = short_label(&clean_text(&x.label));
                    if label.is_empty() || by_chapter[k].is_some() {
                        continue;
                    }
                    let mut children: Vec<String> = Vec::new();
                    for c in x.children {
                        let c = short_label(&clean_text(&c));
                        if !c.is_empty()
                            && normalized(&c) != normalized(&label)
                            && !children.iter().any(|y| normalized(y) == normalized(&c))
                        {
                            children.push(c);
                        }
                    }
                    children.truncate(3);
                    by_chapter[k] = Some(Notion {
                        label,
                        chapter: Some(chapters[k].id.clone()),
                        essential: chapters[k].level == Level::Essential,
                        children,
                    });
                }
                by_chapter
            }
            Err(e) => {
                if let Some(e) = cancelled(e) {
                    return Err(e);
                }
                *fallback = true;
                vec![None; n]
            }
        };
    let notions = chapters
        .iter()
        .zip(answered)
        .map(|(c, a)| {
            a.unwrap_or_else(|| fallback_notion(c, planned.iter().find(|p| p.id == c.id), sources))
        })
        .collect();
    let map = ConceptMap { center, notions };

    // 3. Checklist.
    on_progress(ProjectProgress::Finish { index: 2, count });
    let text = chapters_text(chapters, |c| {
        c.actions
            .iter()
            .map(|a| format!("  - {a}\n"))
            .collect::<String>()
    });
    let req = LlmRequest {
        messages: vec![system(CHECKLIST_SYSTEM_PROMPT, opts), Message::user(text)],
        json_schema: Some(checklist_schema()),
        temperature: 0.2,
        max_tokens: 500,
    };
    let validate = |answer: &str| -> std::result::Result<ChecklistAnswer, String> {
        let value = extract_json(answer).map_err(|e| e.to_string())?;
        let raw: ChecklistAnswer =
            serde_json::from_value(value).map_err(|e| format!("unexpected JSON shape: {e}"))?;
        if raw
            .items
            .iter()
            .filter(|i| !i.text.trim().is_empty())
            .count()
            < 3
        {
            return Err("fewer than 3 items".into());
        }
        Ok(raw)
    };
    let mut items: Vec<(usize, String)> =
        match call_validated(llm, req, opts.retries, cancel, validate) {
            Ok((a, _)) => a
                .items
                .into_iter()
                .filter_map(|i| {
                    let text = clean_text(&i.text);
                    (!text.is_empty()).then(|| (chapter_index(&i.chapter, n).unwrap_or(n), text))
                })
                .collect(),
            Err(e) => {
                if let Some(e) = cancelled(e) {
                    return Err(e);
                }
                *fallback = true;
                chapters
                    .iter()
                    .enumerate()
                    .flat_map(|(k, c)| c.actions.iter().map(move |a| (k, a.clone())))
                    .collect()
            }
        };
    // By priority: the chapter order (stable within a chapter).
    items.sort_by_key(|(k, _)| *k);
    let mut seen = HashSet::new();
    items.retain(|(_, t)| seen.insert(normalized(t)));
    items.truncate(8);
    let mut taken = HashSet::new();
    let checklist = items
        .into_iter()
        .map(|(k, text)| ChecklistItem {
            id: item_id(&text, &mut taken),
            chapter: chapters.get(k).map(|c| c.id.clone()),
            essential: chapters.get(k).is_some_and(|c| c.level == Level::Essential),
            text,
        })
        .collect();
    Ok((tldr, map, together, checklist))
}

// --- The whole sheet --------------------------------------------------------

/// Writes the course sheet of a project from the ideas of its ready
/// sources (passes b, c, d). The legacy fields of [`ProjectSynthesis`]
/// (`overview`, `themes`) are filled from it for older readers.
pub fn build_course(
    llm: &dyn LlmClient,
    project_title: &str,
    sources: &[CourseSource],
    opts: &ProjectOptions,
    on_progress: &mut dyn FnMut(ProjectProgress),
    cancel: &CancelToken,
) -> Result<ProjectSynthesis> {
    let mut synthesis = ProjectSynthesis {
        source_ids: sources.iter().map(|s| s.source_id.clone()).collect(),
        ..ProjectSynthesis::default()
    };
    if sources.iter().all(|s| s.extract.ideas.is_empty()) {
        return Ok(synthesis);
    }
    let mut fallback = false;
    let clusters = cluster(llm, sources, opts, on_progress, cancel, &mut fallback)?;
    let planned = plan_chapters(clusters, sources);
    let mut chapters = Vec::new();
    for (index, p) in planned.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        on_progress(ProjectProgress::Chapter {
            index,
            count: planned.len(),
        });
        chapters.push(write_chapter(llm, p, sources, opts, cancel, &mut fallback)?);
    }
    let (tldr, map, together, checklist) = finish(
        llm,
        project_title,
        &chapters,
        &planned,
        sources,
        opts,
        on_progress,
        cancel,
        &mut fallback,
    )?;
    let lines = sources
        .iter()
        .map(|s| SourceLine {
            source_id: s.source_id.clone(),
            title: s.title.clone(),
            gist: first_sentence(&s.extract.overview, 180),
            duration_s: s.duration_s,
        })
        .collect();
    synthesis.overview = tldr.join(" ").replace("**", "");
    synthesis.themes = chapters
        .iter()
        .zip(&planned)
        .map(|(c, p)| Theme {
            title: c.title.clone(),
            summary: c.takeaway.replace("**", ""),
            points: p
                .cluster
                .ideas
                .iter()
                .map(|&r| KeyPoint {
                    text: idea(sources, r).text.clone(),
                    refs: idea(sources, r)
                        .anchors
                        .iter()
                        .take(2)
                        .map(|a| SourceRef {
                            source_id: sources[r.0].source_id.clone(),
                            anchor: Some(a.clone()),
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect();
    synthesis.fallback = fallback;
    synthesis.course = Some(Course {
        tldr,
        map,
        chapters,
        together,
        checklist,
        sources: lines,
    });
    Ok(synthesis)
}

#[cfg(test)]
mod tests;
