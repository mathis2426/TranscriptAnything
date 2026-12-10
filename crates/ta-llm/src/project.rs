//! Projects: hierarchical synthesis of several sources for a small local
//! model (8 k context), see [`ta_core::project`].
//!
//! 1. [`digest_of_summary`] (videos: no LLM call, from the transcript
//!    summary) or [`digest_document`] (documents: one call per block of
//!    chunks) gives each source a [`SourceDigest`] of anchored notes.
//! 2. [`source_themes`] groups the notes of one source into themes whose
//!    points cite the notes (hence their timestamps or pages).
//! 3. [`synthesize`] merges the themes of every source: the LLM only sees
//!    theme titles and a few sample points, and answers which themes go
//!    together; the points themselves are moved by code, so no citation
//!    can be invented or lost. Too many themes for one call: they are
//!    merged by groups first (hierarchical reduce).
//!
//! Every answer is validated and retried once; an answer still invalid
//! falls back to a deterministic result ([`ProjectSynthesis::fallback`]).
//! Cancellation is checked before and after each call.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ta_core::cancel::CancelToken;
use ta_core::llm::{LlmClient, LlmRequest, Message};
use ta_core::project::{
    Anchor, DigestNote, KeyPoint, OutlineItem, ProjectSynthesis, SourceDigest, SourceRef, Theme,
};
use ta_core::transcript::Summary;
use ta_core::{Error, Result};

use crate::client::extract_json;
use crate::summary::{CallError, call_validated, clean_list, clean_text, language_instruction};

#[derive(Debug, Clone)]
pub struct ProjectOptions {
    /// Largest text sent in one digest or theme call (characters).
    pub block_max_chars: usize,
    /// Largest theme list sent in one merge call (characters).
    pub reduce_max_chars: usize,
    /// Output language code ("fr", "en"); `None` = the sources' language.
    pub language: Option<String>,
    pub map_max_tokens: u32,
    pub reduce_max_tokens: u32,
    pub retries: u32,
}

impl Default for ProjectOptions {
    /// Sizes for an 8 k context (≈ 3 characters per token of French).
    fn default() -> Self {
        Self {
            block_max_chars: 9_000,
            reduce_max_chars: 12_000,
            language: Some("fr".into()),
            map_max_tokens: 1_200,
            reduce_max_tokens: 1_800,
            retries: 1,
        }
    }
}

/// Where a running step is, reported before each LLM call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum ProjectProgress {
    /// Reading block `index` (from 0) of `count` of a document.
    DocumentBlock { index: usize, count: usize },
    /// Grouping batch `index` of `count` of a source's notes by theme.
    Themes { index: usize, count: usize },
    /// Merging `count` themes (one call; several for many themes).
    Merge { count: usize },
    /// Course sheet, pass (a): ideas of batch `index` of `count` of a source.
    Extract { index: usize, count: usize },
    /// Pass (b): grouping `count` topics into chapters.
    Cluster { count: usize },
    /// Pass (c): writing chapter `index` of `count`.
    Chapter { index: usize, count: usize },
    /// Pass (d): final call `index` of `count` (summary, map, checklist).
    Finish { index: usize, count: usize },
}

pub(crate) fn cancelled(e: CallError) -> Option<Error> {
    matches!(e, CallError::Cancelled).then_some(Error::Cancelled)
}

pub(crate) fn system(prompt: &str, opts: &ProjectOptions) -> Message {
    Message::system(format!(
        "{prompt}\n{}",
        language_instruction(opts.language.as_deref())
    ))
}

pub(crate) fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars()
            .take(max)
            .collect::<String>()
            .trim_end()
            .to_string()
            + "…"
    }
}

pub(crate) fn normalized(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// --- 1. Digests ------------------------------------------------------------

/// The notes of a transcript summary: its timed sections (« Déroulé »)
/// first, then key points, decisions and timed actions.
pub fn digest_of_summary(summary: &Summary) -> SourceDigest {
    let mut notes = Vec::new();
    for s in &summary.sections {
        let text = if s.title.trim().is_empty() {
            s.text.trim().to_string()
        } else {
            format!("{} — {}", s.title.trim(), s.text.trim())
        };
        if !text.is_empty() {
            notes.push(DigestNote {
                text,
                anchor: Some(Anchor::Time { t: s.t0 }),
            });
        }
    }
    for k in &summary.key_points {
        notes.push(DigestNote {
            text: k.clone(),
            anchor: None,
        });
    }
    for d in &summary.decisions {
        notes.push(DigestNote {
            text: format!("Décision : {d}"),
            anchor: None,
        });
    }
    for a in &summary.actions {
        notes.push(DigestNote {
            text: format!("À faire : {}", a.what),
            anchor: a.t.map(|t| Anchor::Time { t }),
        });
    }
    SourceDigest {
        overview: summary.overview.clone(),
        notes,
    }
}

pub const DOCUMENT_SYSTEM_PROMPT: &str = "Tu lis un extrait d'un document (article, cours, rapport, page web…). Il est découpé en passages ; chaque passage commence par une étiquette [P1], [P2]… suivie de sa position (page ou section).
N'extrais que ce que dit le texte : n'invente rien.
Champs :
- summary : ce que dit l'extrait, en 2 à 4 phrases ;
- notes : les idées importantes, une phrase autonome chacune (3 à 10). passage = l'étiquette du passage d'où vient l'idée (par ex. \"P2\").
Réponds uniquement en JSON.";

pub fn document_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "summary": { "type": "string" },
            "notes": {
                "type": "array",
                "maxItems": 12,
                "items": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string" },
                        "passage": { "type": "string" }
                    },
                    "required": ["text", "passage"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["summary", "notes"],
        "additionalProperties": false
    })
}

#[derive(Debug, Deserialize)]
struct DocumentAnswer {
    summary: String,
    notes: Vec<DocumentNoteAnswer>,
}

#[derive(Debug, Deserialize)]
struct DocumentNoteAnswer {
    text: String,
    #[serde(default)]
    passage: String,
}

/// Number in a label such as `P3`, `[P3]`, `n12`, `T4`, `3`.
pub(crate) fn label_number(label: &str) -> Option<usize> {
    let digits: String = label
        .trim()
        .trim_matches(['[', ']'])
        .chars()
        .skip_while(|c| c.is_alphabetic())
        .collect();
    digits.parse().ok()
}

/// Consecutive items grouped so that each group's text stays under `max`
/// characters (an item longer than `max` is a group of its own).
pub(crate) fn groups(lengths: &[usize], max: usize) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut len = 0;
    for (i, &l) in lengths.iter().enumerate() {
        if i > start && len + l > max {
            out.push(start..i);
            start = i;
            len = 0;
        }
        len += l;
    }
    if start < lengths.len() {
        out.push(start..lengths.len());
    }
    out
}

/// A document's chunk: its position and its text.
pub type DocumentPassage = (Option<Anchor>, String);

/// Digest of a document: one call per block of consecutive chunks.
/// Fails only if no block could be read; an empty document gives an
/// empty digest.
pub fn digest_document(
    llm: &dyn LlmClient,
    title: &str,
    passages: &[DocumentPassage],
    opts: &ProjectOptions,
    on_progress: &mut dyn FnMut(ProjectProgress),
    cancel: &CancelToken,
) -> Result<SourceDigest> {
    let lengths: Vec<usize> = passages
        .iter()
        .map(|(_, t)| t.chars().count() + 30)
        .collect();
    let blocks = groups(&lengths, opts.block_max_chars);
    let mut digest = SourceDigest::default();
    let mut summaries = Vec::new();
    let mut last_error = String::new();
    for (index, block) in blocks.iter().enumerate() {
        let items = &passages[block.clone()];
        let mut text = String::new();
        for (i, (anchor, body)) in items.iter().enumerate() {
            let at = anchor.as_ref().map(Anchor::label).unwrap_or_default();
            text.push_str(&format!("[P{}] {at}\n{body}\n\n", i + 1));
        }
        let req = LlmRequest {
            messages: vec![
                system(DOCUMENT_SYSTEM_PROMPT, opts),
                Message::user(format!(
                    "Document « {title} », extrait {}/{} :\n\n{text}",
                    index + 1,
                    blocks.len()
                )),
            ],
            json_schema: Some(document_schema()),
            temperature: 0.1,
            max_tokens: opts.map_max_tokens,
        };
        on_progress(ProjectProgress::DocumentBlock {
            index,
            count: blocks.len(),
        });
        let validate = |answer: &str| -> std::result::Result<(String, Vec<DigestNote>), String> {
            let value = extract_json(answer).map_err(|e| e.to_string())?;
            let raw: DocumentAnswer =
                serde_json::from_value(value).map_err(|e| format!("unexpected JSON shape: {e}"))?;
            let mut seen = HashSet::new();
            let notes: Vec<DigestNote> = raw
                .notes
                .into_iter()
                .filter_map(|n| {
                    let text = clean_text(&n.text);
                    if text.is_empty() || !seen.insert(normalized(&text)) {
                        return None;
                    }
                    let anchor = label_number(&n.passage)
                        .and_then(|k| items.get(k.wrapping_sub(1)))
                        .or_else(|| items.first())
                        .and_then(|(a, _)| a.clone());
                    Some(DigestNote { text, anchor })
                })
                .take(12)
                .collect();
            let summary = clean_text(&raw.summary);
            if notes.is_empty() && summary.is_empty() {
                return Err("summary and notes are both empty".into());
            }
            Ok((summary, notes))
        };
        match call_validated(llm, req, opts.retries, cancel, validate) {
            Ok(((summary, notes), _)) => {
                if !summary.is_empty() {
                    summaries.push(summary);
                }
                digest.notes.extend(notes);
            }
            Err(e) => {
                if let Some(e) = cancelled(e) {
                    return Err(e);
                }
                last_error = "invalid answer".into();
            }
        }
    }
    if !blocks.is_empty() && summaries.is_empty() && digest.notes.is_empty() {
        return Err(Error::Inference(format!(
            "document digest failed: no block could be read ({last_error})"
        )));
    }
    digest.overview = truncate(&summaries.join(" "), 1_200);
    Ok(digest)
}

// --- 2. Themes of a source -------------------------------------------------

pub const THEMES_SYSTEM_PROMPT: &str = "Tu reçois les notes numérotées ([n1], [n2]…) prises sur une source (vidéo, document, page web). Regroupe-les par thèmes.
- themes : 2 à 6 thèmes. title = le sujet en 2 à 6 mots ; points = les points clés du thème, une phrase autonome chacun ; notes = les numéros des notes d'où vient le point (par ex. [\"n1\", \"n4\"]).
Chaque note doit servir au moins une fois. N'ajoute aucune information absente des notes. Réponds uniquement en JSON.";

pub fn themes_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "themes": {
                "type": "array",
                "minItems": 1,
                "maxItems": 8,
                "items": {
                    "type": "object",
                    "properties": {
                        "title": { "type": "string" },
                        "points": {
                            "type": "array",
                            "maxItems": 10,
                            "items": {
                                "type": "object",
                                "properties": {
                                    "text": { "type": "string" },
                                    "notes": { "type": "array", "items": { "type": "string" }, "maxItems": 6 }
                                },
                                "required": ["text", "notes"],
                                "additionalProperties": false
                            }
                        }
                    },
                    "required": ["title", "points"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["themes"],
        "additionalProperties": false
    })
}

#[derive(Debug, Deserialize)]
struct ThemesAnswer {
    themes: Vec<ThemeAnswer>,
}

#[derive(Debug, Deserialize)]
struct ThemeAnswer {
    title: String,
    points: Vec<PointAnswer>,
}

#[derive(Debug, Deserialize)]
struct PointAnswer {
    text: String,
    #[serde(default)]
    notes: Vec<Value>,
}

fn refs_of(source_id: &str, anchors: Vec<Option<Anchor>>) -> Vec<SourceRef> {
    let mut refs: Vec<SourceRef> = Vec::new();
    for anchor in anchors {
        if !refs.iter().any(|r| r.anchor == anchor) {
            refs.push(SourceRef {
                source_id: source_id.to_string(),
                anchor,
            });
        }
    }
    // A point with a precise place does not need the bare source too.
    if refs.len() > 1 {
        refs.retain(|r| r.anchor.is_some());
    }
    if refs.is_empty() {
        refs.push(SourceRef {
            source_id: source_id.to_string(),
            anchor: None,
        });
    }
    refs.truncate(4);
    refs
}

/// One theme per batch of notes, when the LLM answer cannot be used.
fn fallback_themes(source_id: &str, notes: &[DigestNote]) -> Vec<Theme> {
    if notes.is_empty() {
        return Vec::new();
    }
    vec![Theme {
        title: "Points clés".into(),
        summary: String::new(),
        points: notes
            .iter()
            .take(12)
            .map(|n| KeyPoint {
                text: n.text.clone(),
                refs: refs_of(source_id, vec![n.anchor.clone()]),
            })
            .collect(),
    }]
}

/// Merges themes with the same (normalised) title, keeping the order.
fn merge_same_titles(themes: Vec<Theme>) -> Vec<Theme> {
    let mut out: Vec<Theme> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for theme in themes {
        let key = normalized(&theme.title);
        match index.get(&key) {
            Some(&i) => {
                let target = &mut out[i];
                if target.summary.is_empty() {
                    target.summary = theme.summary;
                }
                add_points(&mut target.points, theme.points);
            }
            None => {
                index.insert(key, out.len());
                out.push(theme);
            }
        }
    }
    out
}

/// Appends points, merging the citations of a point already present.
fn add_points(target: &mut Vec<KeyPoint>, points: Vec<KeyPoint>) {
    for p in points {
        let key = normalized(&p.text);
        if let Some(existing) = target.iter_mut().find(|e| normalized(&e.text) == key) {
            for r in p.refs {
                if !existing.refs.contains(&r) {
                    existing.refs.push(r);
                }
            }
        } else {
            target.push(p);
        }
    }
}

/// Groups the notes of one source by theme (one call per batch of notes
/// that fits the context). An answer that stays invalid gives one « Points
/// clés » theme made of the notes themselves.
pub fn source_themes(
    llm: &dyn LlmClient,
    source_id: &str,
    title: &str,
    digest: &SourceDigest,
    opts: &ProjectOptions,
    on_progress: &mut dyn FnMut(ProjectProgress),
    cancel: &CancelToken,
) -> Result<Vec<Theme>> {
    let notes = &digest.notes;
    if notes.is_empty() {
        if digest.overview.trim().is_empty() {
            return Ok(Vec::new());
        }
        let single = [DigestNote {
            text: digest.overview.clone(),
            anchor: None,
        }];
        return Ok(fallback_themes(source_id, &single));
    }
    let lengths: Vec<usize> = notes.iter().map(|n| n.text.chars().count() + 20).collect();
    let batches = groups(&lengths, opts.block_max_chars);
    let mut themes = Vec::new();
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
                system(THEMES_SYSTEM_PROMPT, opts),
                Message::user(format!("Source « {title} » :\n\n{text}")),
            ],
            json_schema: Some(themes_schema()),
            temperature: 0.1,
            max_tokens: opts.map_max_tokens,
        };
        on_progress(ProjectProgress::Themes {
            index,
            count: batches.len(),
        });
        let validate = |answer: &str| -> std::result::Result<Vec<Theme>, String> {
            let value = extract_json(answer).map_err(|e| e.to_string())?;
            let raw: ThemesAnswer =
                serde_json::from_value(value).map_err(|e| format!("unexpected JSON shape: {e}"))?;
            let themes: Vec<Theme> = raw
                .themes
                .into_iter()
                .filter_map(|t| {
                    let title = clean_text(&t.title);
                    let mut points = Vec::new();
                    for p in t.points {
                        let text = clean_text(&p.text);
                        if text.is_empty() {
                            continue;
                        }
                        let anchors: Vec<Option<Anchor>> = p
                            .notes
                            .iter()
                            .filter_map(|v| match v {
                                Value::String(s) => label_number(s),
                                Value::Number(n) => n.as_u64().map(|n| n as usize),
                                _ => None,
                            })
                            .filter_map(|k| items.get(k.wrapping_sub(1)))
                            .map(|n| n.anchor.clone())
                            .collect();
                        add_points(
                            &mut points,
                            vec![KeyPoint {
                                text,
                                refs: refs_of(source_id, anchors),
                            }],
                        );
                    }
                    (!title.is_empty() && !points.is_empty()).then(|| Theme {
                        title: truncate(&title, 80),
                        summary: String::new(),
                        points,
                    })
                })
                .collect();
            if themes.is_empty() {
                return Err("no theme with points".into());
            }
            Ok(themes)
        };
        match call_validated(llm, req, opts.retries, cancel, validate) {
            Ok((t, _)) => themes.extend(t),
            Err(e) => {
                if let Some(e) = cancelled(e) {
                    return Err(e);
                }
                themes.extend(fallback_themes(source_id, items));
            }
        }
    }
    Ok(merge_same_titles(themes))
}

// --- 3. Project synthesis --------------------------------------------------

/// The themes of one ready source.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceThemes {
    pub source_id: String,
    pub title: String,
    pub themes: Vec<Theme>,
}

pub const MERGE_SYSTEM_PROMPT: &str = "Tu reçois les thèmes ([T1], [T2]…) relevés dans plusieurs sources d'un même projet (vidéos, documents, pages web), chacun avec quelques points d'exemple. Regroupe les thèmes qui parlent du même sujet.
- themes : 3 à 10 thèmes d'ensemble, du plus important au moins important. title = le sujet en 2 à 6 mots ; summary = ce que les sources en disent, en 1 ou 2 phrases ; members = les étiquettes des thèmes regroupés (par ex. [\"T1\", \"T5\"]).
Chaque thème reçu doit aller dans exactement un thème d'ensemble. N'ajoute aucune information absente. Réponds uniquement en JSON.";

pub const SYNTHESIS_SYSTEM_PROMPT: &str = "Tu reçois les thèmes ([T1], [T2]…) relevés dans plusieurs sources d'un même projet (vidéos, documents, pages web), chacun avec quelques points d'exemple. Écris la synthèse du projet.
- overview : ce que l'ensemble des sources apprend, en 3 à 6 phrases ;
- themes : 3 à 10 thèmes d'ensemble, du plus important au moins important. title = le sujet en 2 à 6 mots ; summary = ce que les sources en disent, en 1 ou 2 phrases ; members = les étiquettes des thèmes regroupés (par ex. [\"T1\", \"T5\"]) ;
- outline : la trame, c'est-à-dire un plan en 3 à 8 parties pour présenter le sujet dans un ordre logique. title = titre de la partie ; points = 1 à 4 idées à y développer.
Chaque thème reçu doit aller dans exactement un thème d'ensemble. N'ajoute aucune information absente. Réponds uniquement en JSON.";

fn merge_theme_schema() -> Value {
    json!({
        "type": "array",
        "minItems": 1,
        "maxItems": 12,
        "items": {
            "type": "object",
            "properties": {
                "title": { "type": "string" },
                "summary": { "type": "string" },
                "members": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["title", "summary", "members"],
            "additionalProperties": false
        }
    })
}

pub fn merge_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "themes": merge_theme_schema() },
        "required": ["themes"],
        "additionalProperties": false
    })
}

pub fn synthesis_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "overview": { "type": "string" },
            "themes": merge_theme_schema(),
            "outline": {
                "type": "array",
                "maxItems": 10,
                "items": {
                    "type": "object",
                    "properties": {
                        "title": { "type": "string" },
                        "points": string_list_schema(5)
                    },
                    "required": ["title", "points"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["overview", "themes", "outline"],
        "additionalProperties": false
    })
}

fn string_list_schema(max: usize) -> Value {
    crate::summary::string_list(max)
}

#[derive(Debug, Deserialize)]
struct MergeAnswer {
    #[serde(default)]
    overview: String,
    themes: Vec<MergedAnswer>,
    #[serde(default)]
    outline: Vec<OutlineAnswer>,
}

#[derive(Debug, Deserialize)]
struct MergedAnswer {
    title: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    members: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct OutlineAnswer {
    title: String,
    #[serde(default)]
    points: Vec<String>,
}

/// A theme being merged: its content, and the sources it comes from (for
/// the prompt).
#[derive(Debug, Clone)]
struct Item {
    theme: Theme,
    sources: Vec<String>,
}

/// The prompt lines of `items`, with at most `samples` points each.
fn render_items(items: &[Item], samples: usize) -> String {
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        out.push_str(&format!(
            "[T{}] {} (source : {})\n",
            i + 1,
            item.theme.title,
            truncate(&item.sources.join(", "), 120)
        ));
        for p in item.theme.points.iter().take(samples) {
            out.push_str(&format!("  - {}\n", truncate(&p.text, 140)));
        }
    }
    out
}

/// The richest rendering of `items` under `max` characters, if any.
fn fit(items: &[Item], max: usize) -> Option<String> {
    [3, 1, 0]
        .into_iter()
        .map(|samples| render_items(items, samples))
        .find(|text| text.chars().count() <= max)
}

/// Assembles the merged themes chosen by the LLM; unassigned items keep
/// their own theme.
fn assemble(items: &[Item], merged: Vec<MergedAnswer>) -> Option<Vec<Item>> {
    let mut used = vec![false; items.len()];
    let mut out = Vec::new();
    for m in merged {
        let title = clean_text(&m.title);
        if title.is_empty() {
            continue;
        }
        let mut theme = Theme {
            title: truncate(&title, 80),
            summary: clean_text(&m.summary),
            points: Vec::new(),
        };
        let mut sources: Vec<String> = Vec::new();
        for member in &m.members {
            let k = match member {
                Value::String(s) => label_number(s),
                Value::Number(n) => n.as_u64().map(|n| n as usize),
                _ => None,
            };
            let Some(k) = k
                .and_then(|k| k.checked_sub(1))
                .filter(|&k| k < items.len())
            else {
                continue;
            };
            if std::mem::replace(&mut used[k], true) {
                continue;
            }
            add_points(&mut theme.points, items[k].theme.points.clone());
            for s in &items[k].sources {
                if !sources.contains(s) {
                    sources.push(s.clone());
                }
            }
        }
        if !theme.points.is_empty() {
            out.push(Item { theme, sources });
        }
    }
    if out.is_empty() {
        return None;
    }
    // Nothing is lost: a theme the LLM forgot stays on its own.
    for (k, item) in items.iter().enumerate() {
        if !used[k] {
            out.push(item.clone());
        }
    }
    Some(out)
}

fn fallback_merge(items: Vec<Item>) -> Vec<Item> {
    let mut order: Vec<String> = Vec::new();
    let mut by_key: HashMap<String, Item> = HashMap::new();
    for item in items {
        let key = normalized(&item.theme.title);
        match by_key.get_mut(&key) {
            Some(existing) => {
                add_points(&mut existing.theme.points, item.theme.points);
                for s in item.sources {
                    if !existing.sources.contains(&s) {
                        existing.sources.push(s);
                    }
                }
            }
            None => {
                order.push(key.clone());
                by_key.insert(key, item);
            }
        }
    }
    order
        .into_iter()
        .filter_map(|k| by_key.remove(&k))
        .collect()
}

fn merge_answer_validator(
    final_call: bool,
) -> impl Fn(&str) -> std::result::Result<MergeAnswer, String> {
    move |answer: &str| {
        let value = extract_json(answer).map_err(|e| e.to_string())?;
        let raw: MergeAnswer =
            serde_json::from_value(value).map_err(|e| format!("unexpected JSON shape: {e}"))?;
        if raw.themes.iter().all(|t| t.members.is_empty()) {
            return Err("no theme has members".into());
        }
        if final_call && raw.overview.trim().is_empty() {
            return Err("overview is empty".into());
        }
        Ok(raw)
    }
}

/// Writes the project synthesis from the themes of its ready sources.
pub fn synthesize(
    llm: &dyn LlmClient,
    sources: &[SourceThemes],
    opts: &ProjectOptions,
    on_progress: &mut dyn FnMut(ProjectProgress),
    cancel: &CancelToken,
) -> Result<ProjectSynthesis> {
    let mut items: Vec<Item> = sources
        .iter()
        .flat_map(|s| {
            s.themes.iter().map(|t| Item {
                theme: t.clone(),
                sources: vec![s.title.clone()],
            })
        })
        .filter(|i| !i.theme.points.is_empty())
        .collect();
    let mut synthesis = ProjectSynthesis {
        source_ids: sources.iter().map(|s| s.source_id.clone()).collect(),
        ..ProjectSynthesis::default()
    };
    if items.is_empty() {
        return Ok(synthesis);
    }
    // Hierarchical reduce: groups of themes are merged until the list fits
    // one call.
    let mut rounds = 0;
    while fit(&items, opts.reduce_max_chars).is_none() {
        rounds += 1;
        let lengths: Vec<usize> = items
            .iter()
            .map(|i| render_items(std::slice::from_ref(i), 1).chars().count())
            .collect();
        let parts = groups(&lengths, opts.reduce_max_chars);
        let before = items.len();
        let mut next = Vec::new();
        for part in parts {
            let group = &items[part];
            on_progress(ProjectProgress::Merge { count: group.len() });
            let text = fit(group, opts.reduce_max_chars).unwrap_or_else(|| render_items(group, 0));
            let req = LlmRequest {
                messages: vec![system(MERGE_SYSTEM_PROMPT, opts), Message::user(text)],
                json_schema: Some(merge_schema()),
                temperature: 0.1,
                max_tokens: opts.reduce_max_tokens,
            };
            match call_validated(
                llm,
                req,
                opts.retries,
                cancel,
                merge_answer_validator(false),
            ) {
                Ok((answer, _)) => match assemble(group, answer.themes) {
                    Some(merged) => next.extend(merged),
                    None => next.extend(fallback_merge(group.to_vec())),
                },
                Err(e) => {
                    if let Some(e) = cancelled(e) {
                        return Err(e);
                    }
                    synthesis.fallback = true;
                    next.extend(fallback_merge(group.to_vec()));
                }
            }
        }
        items = next;
        if items.len() >= before || rounds >= 4 {
            // No progress: merge identical titles and keep the largest
            // themes that fit.
            synthesis.fallback = true;
            items = fallback_merge(items);
            items.sort_by_key(|i| std::cmp::Reverse(i.theme.points.len()));
            while items.len() > 1 && fit(&items, opts.reduce_max_chars).is_none() {
                items.pop();
            }
            break;
        }
    }

    on_progress(ProjectProgress::Merge { count: items.len() });
    let text = fit(&items, opts.reduce_max_chars).unwrap_or_else(|| render_items(&items, 0));
    let req = LlmRequest {
        messages: vec![
            system(SYNTHESIS_SYSTEM_PROMPT, opts),
            Message::user(format!("Projet de {} source(s) :\n\n{text}", sources.len())),
        ],
        json_schema: Some(synthesis_schema()),
        temperature: 0.2,
        max_tokens: opts.reduce_max_tokens,
    };
    match call_validated(llm, req, opts.retries, cancel, merge_answer_validator(true)) {
        Ok((answer, _)) => {
            synthesis.overview = clean_text(&answer.overview);
            synthesis.outline = answer
                .outline
                .into_iter()
                .filter_map(|o| {
                    let title = clean_text(&o.title);
                    (!title.is_empty()).then(|| OutlineItem {
                        title,
                        points: clean_list(o.points, 5),
                    })
                })
                .collect();
            items = assemble(&items, answer.themes).unwrap_or_else(|| {
                synthesis.fallback = true;
                fallback_merge(items.clone())
            });
        }
        Err(e) => {
            if let Some(e) = cancelled(e) {
                return Err(e);
            }
            synthesis.fallback = true;
            items = fallback_merge(items);
        }
    }
    synthesis.themes = items.into_iter().map(|i| i.theme).collect();
    if synthesis.outline.is_empty() {
        synthesis.outline = synthesis
            .themes
            .iter()
            .map(|t| OutlineItem {
                title: t.title.clone(),
                points: t.points.iter().take(3).map(|p| p.text.clone()).collect(),
            })
            .collect();
    }
    Ok(synthesis)
}

#[cfg(test)]
mod tests;
