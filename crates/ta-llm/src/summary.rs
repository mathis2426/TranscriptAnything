//! Map-reduce meeting summary (doc 02, §3.3).
//!
//! - Chunking: blocks of ~10-15 min aligned on segment boundaries.
//! - Map: one constrained-JSON call per block (topics, decisions, actions
//!   {owner, what, due}, open questions, partial summary).
//! - Reduce: merge and deduplicate into a [`Summary`]. A single block skips
//!   the reduce call.
//!
//! Every answer is validated; an invalid answer is retried once. A block
//! that still fails is skipped; a failed reduce falls back to a
//! deterministic merge of the map outputs.

use std::collections::HashSet;
use std::ops::Range;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ta_core::cancel::CancelToken;
use ta_core::llm::{LlmClient, LlmRequest, Message, Role};
use ta_core::transcript::{ActionItem, Segment, Speaker, Summary, SummarySection, Transcript};
use ta_core::{Error, Result};

use crate::client::extract_json;

#[derive(Debug, Clone)]
pub struct SummaryOptions {
    /// A block is closed once it reaches this duration (seconds).
    pub chunk_target_s: f64,
    /// A block never exceeds this duration unless one segment does.
    pub chunk_max_s: f64,
    /// A block never holds more characters of text than this unless one
    /// segment does (fast speech: the prompt must fit the context).
    pub chunk_max_chars: usize,
    /// Largest reduce input (the block analyses as JSON). Past it, a
    /// compact form is sent; still too long (many hours), the analyses are
    /// merged without the LLM ([`ReduceOutcome::Fallback`]).
    pub reduce_max_chars: usize,
    /// Output language code ("fr", "en"); `None` = majority language.
    pub language: Option<String>,
    pub map_max_tokens: u32,
    pub reduce_max_tokens: u32,
    /// Extra attempts after an invalid answer.
    pub retries: u32,
}

impl Default for SummaryOptions {
    fn default() -> Self {
        Self {
            chunk_target_s: 12.0 * 60.0,
            chunk_max_s: 15.0 * 60.0,
            chunk_max_chars: usize::MAX,
            reduce_max_chars: usize::MAX,
            language: Some("fr".into()),
            map_max_tokens: 1024,
            reduce_max_tokens: 1536,
            retries: 1,
        }
    }
}

/// A block of consecutive segments.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub segments: Range<usize>,
    pub t0: f64,
    pub t1: f64,
}

impl Chunk {
    pub fn duration(&self) -> f64 {
        self.t1 - self.t0
    }
}

/// Splits `segments` into blocks of about `target_s` seconds, never cutting
/// a segment. A short trailing block (< 1/4 of the target) is merged into
/// the previous one.
pub fn chunk_segments(segments: &[Segment], target_s: f64, max_s: f64) -> Vec<Chunk> {
    chunk_segments_capped(segments, target_s, max_s, usize::MAX)
}

/// Characters a segment adds to a rendered block (text + `[mm:ss] `).
fn rendered_chars(seg: &Segment) -> usize {
    seg.clean().chars().count() + 9
}

/// [`chunk_segments`], also closing a block before it would hold more than
/// `max_chars` characters of text.
pub fn chunk_segments_capped(
    segments: &[Segment],
    target_s: f64,
    max_s: f64,
    max_chars: usize,
) -> Vec<Chunk> {
    let mut chunks: Vec<(Chunk, usize)> = Vec::new();
    let mut cur: Option<(Chunk, usize)> = None;
    for (i, seg) in segments.iter().enumerate() {
        let chars = rendered_chars(seg);
        let (Some(t0), Some(t1)) = (seg.t0(), seg.t1()) else {
            if let Some((c, n)) = cur.as_mut() {
                c.segments.end = i + 1;
                *n += chars;
            }
            continue;
        };
        if let Some((c, n)) = cur.as_ref()
            && (t1 - c.t0 > max_s || n + chars > max_chars)
        {
            chunks.push(cur.take().expect("checked above"));
        }
        let (c, n) = cur.get_or_insert((
            Chunk {
                segments: i..i,
                t0,
                t1,
            },
            0,
        ));
        c.segments.end = i + 1;
        c.t1 = c.t1.max(t1);
        *n += chars;
        if c.duration() >= target_s {
            chunks.push(cur.take().expect("just inserted"));
        }
    }
    if let Some((c, n)) = cur {
        match chunks.last_mut() {
            Some((prev, prev_n)) if c.duration() < target_s / 4.0 && *prev_n + n <= max_chars => {
                prev.segments.end = c.segments.end;
                prev.t1 = c.t1;
                *prev_n += n;
            }
            _ => chunks.push((c, n)),
        }
    }
    chunks.into_iter().map(|(c, _)| c).collect()
}

/// `mm:ss` or `h:mm:ss`.
pub fn format_timestamp(t: f64) -> String {
    let s = t.max(0.0).round() as u64;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub(crate) fn parse_timestamp(s: &str) -> Option<f64> {
    let parts: Vec<f64> = s
        .trim()
        .trim_matches(['[', ']'])
        .split(':')
        .map(|p| p.parse::<f64>().ok())
        .collect::<Option<_>>()?;
    match parts.as_slice() {
        [m, s] => Some(m * 60.0 + s),
        [h, m, s] => Some(h * 3600.0 + m * 60.0 + s),
        _ => None,
    }
}

/// One line per segment: `[mm:ss] Speaker: cleaned text`.
pub fn render_chunk(segments: &[Segment], speakers: &[Speaker]) -> String {
    let mut out = String::new();
    for seg in segments {
        let Some(t0) = seg.t0() else { continue };
        let text = seg.clean();
        if text.trim().is_empty() {
            continue;
        }
        let who = seg
            .speaker
            .and_then(|id| speakers.iter().find(|s| s.id == id))
            .map(|s| s.name.clone().unwrap_or_else(|| s.label.clone()));
        match who {
            Some(who) => out.push_str(&format!("[{}] {who}: {text}\n", format_timestamp(t0))),
            None => out.push_str(&format!("[{}] {text}\n", format_timestamp(t0))),
        }
    }
    out
}

pub(crate) fn language_instruction(lang: Option<&str>) -> &'static str {
    match lang {
        Some("fr") => {
            "Rédige en français. Garde tels quels les termes anglais et les noms propres."
        }
        Some("en") => "Write in English. Keep French proper nouns as they are.",
        _ => {
            "Rédige dans la langue majoritaire de la transcription. Garde tels quels les termes de l'autre langue."
        }
    }
}

pub const MAP_SYSTEM_PROMPT: &str = "Tu analyses un extrait d'une transcription (réunion, vidéo, cours, entretien…). Le français et l'anglais peuvent y être mélangés. Chaque ligne commence par son horodatage [mm:ss].
N'extrais que ce qui est dit explicitement : n'invente rien, ne devine pas les noms.
Champs :
- topics : sujets abordés, quelques mots chacun ;
- decisions : décisions prises explicitement ;
- actions : tâches à faire. what = quoi ; owner = qui (\"\" si personne n'est nommé) ; due = échéance telle qu'elle est dite (\"\" si aucune) ; at = horodatage mm:ss de la ligne où l'action est dite ;
- open_questions : questions restées sans réponse dans l'extrait ;
- partial_summary : résumé de l'extrait en 2 à 4 phrases.
Listes vides si rien ne correspond. Réponds uniquement en JSON.";

pub const REDUCE_SYSTEM_PROMPT: &str = "Tu reçois, dans l'ordre chronologique, les analyses partielles (JSON) des blocs successifs d'un même enregistrement (réunion, vidéo, cours, entretien…). Fusionne-les en un compte rendu unique.
- overview : vue d'ensemble du contenu en 3 à 6 phrases ;
- key_points : points clés, sans doublon ;
- decisions : toutes les décisions, sans doublon ;
- actions : toutes les actions (what, owner, due), sans doublon ; garde owner et due tels quels (\"\" si inconnus) ;
- open_questions : questions toujours ouvertes ; retire celles auxquelles un bloc suivant répond.
N'ajoute aucune information absente des analyses. Réponds uniquement en JSON.";

pub(crate) fn string_list(max: usize) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "maxItems": max })
}

pub fn map_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "topics": string_list(8),
            "decisions": string_list(10),
            "actions": {
                "type": "array",
                "maxItems": 10,
                "items": {
                    "type": "object",
                    "properties": {
                        "what": { "type": "string" },
                        "owner": { "type": "string" },
                        "due": { "type": "string" },
                        "at": { "type": "string" }
                    },
                    "required": ["what", "owner", "due", "at"],
                    "additionalProperties": false
                }
            },
            "open_questions": string_list(8),
            "partial_summary": { "type": "string" }
        },
        "required": ["topics", "decisions", "actions", "open_questions", "partial_summary"],
        "additionalProperties": false
    })
}

pub fn reduce_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "overview": { "type": "string" },
            "key_points": string_list(12),
            "decisions": string_list(20),
            "actions": {
                "type": "array",
                "maxItems": 30,
                "items": {
                    "type": "object",
                    "properties": {
                        "what": { "type": "string" },
                        "owner": { "type": "string" },
                        "due": { "type": "string" }
                    },
                    "required": ["what", "owner", "due"],
                    "additionalProperties": false
                }
            },
            "open_questions": string_list(12)
        },
        "required": ["overview", "key_points", "decisions", "actions", "open_questions"],
        "additionalProperties": false
    })
}

/// Validated output of a map call.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MapOutput {
    pub topics: Vec<String>,
    pub decisions: Vec<String>,
    pub actions: Vec<MapAction>,
    pub open_questions: Vec<String>,
    pub partial_summary: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MapAction {
    pub what: String,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub due: String,
    #[serde(default)]
    pub at: String,
}

#[derive(Deserialize)]
struct ReduceOutput {
    overview: String,
    key_points: Vec<String>,
    decisions: Vec<String>,
    actions: Vec<MapAction>,
    open_questions: Vec<String>,
}

const MAX_ITEM_CHARS: usize = 400;

pub(crate) fn clean_text(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() > MAX_ITEM_CHARS {
        s.chars().take(MAX_ITEM_CHARS).collect::<String>() + "…"
    } else {
        s.to_string()
    }
}

pub(crate) fn clean_list(items: Vec<String>, max: usize) -> Vec<String> {
    let mut seen = HashSet::new();
    items
        .iter()
        .map(|s| clean_text(s))
        .filter(|s| !s.is_empty() && seen.insert(s.to_lowercase()))
        .take(max)
        .collect()
}

fn none_if_unknown(s: &str) -> Option<String> {
    let s = s.trim();
    let unknown = s.is_empty()
        || ["null", "none", "inconnu", "unknown", "n/a", "-", "?"]
            .contains(&s.to_lowercase().as_str());
    (!unknown).then(|| clean_text(s))
}

fn validate_map(answer: &str) -> std::result::Result<MapOutput, String> {
    let value = extract_json(answer).map_err(|e| e.to_string())?;
    let raw: MapOutput =
        serde_json::from_value(value).map_err(|e| format!("unexpected JSON shape: {e}"))?;
    let mut seen = HashSet::new();
    let actions = raw
        .actions
        .into_iter()
        .filter_map(|a| {
            let what = clean_text(&a.what);
            (!what.is_empty() && seen.insert(what.to_lowercase())).then(|| MapAction {
                what,
                owner: a.owner.trim().to_string(),
                due: a.due.trim().to_string(),
                at: a.at.trim().to_string(),
            })
        })
        .take(10)
        .collect();
    let out = MapOutput {
        topics: clean_list(raw.topics, 8),
        decisions: clean_list(raw.decisions, 10),
        actions,
        open_questions: clean_list(raw.open_questions, 8),
        partial_summary: clean_text(&raw.partial_summary),
    };
    if out.partial_summary.is_empty() && out.topics.is_empty() {
        return Err("partial_summary and topics are both empty".into());
    }
    Ok(out)
}

fn validate_reduce(answer: &str) -> std::result::Result<Summary, String> {
    let value = extract_json(answer).map_err(|e| e.to_string())?;
    let raw: ReduceOutput =
        serde_json::from_value(value).map_err(|e| format!("unexpected JSON shape: {e}"))?;
    let overview = raw.overview.trim().to_string();
    if overview.is_empty() {
        return Err("overview is empty".into());
    }
    let mut seen = HashSet::new();
    let actions = raw
        .actions
        .into_iter()
        .filter_map(|a| {
            let what = clean_text(&a.what);
            (!what.is_empty() && seen.insert(what.to_lowercase())).then(|| ActionItem {
                what,
                owner: none_if_unknown(&a.owner),
                due: none_if_unknown(&a.due),
                t: None,
            })
        })
        .collect();
    Ok(Summary {
        overview,
        key_points: clean_list(raw.key_points, 12),
        decisions: clean_list(raw.decisions, 20),
        actions,
        open_questions: clean_list(raw.open_questions, 12),
        sections: Vec::new(),
    })
}

/// Why [`call_validated`] gave up.
pub(crate) enum CallError {
    Cancelled,
    Invalid(String),
}

/// Calls the LLM, validating the answer, with `retries` corrective retries.
pub(crate) fn call_validated<T>(
    llm: &dyn LlmClient,
    mut req: LlmRequest,
    retries: u32,
    cancel: &CancelToken,
    validate: impl Fn(&str) -> std::result::Result<T, String>,
) -> std::result::Result<(T, u32), CallError> {
    let mut last = String::new();
    for attempt in 1..=1 + retries {
        if cancel.is_cancelled() {
            return Err(CallError::Cancelled);
        }
        let answer = llm.complete(&req);
        // An answer cut by the cancellation (server stopped) is not an error.
        if cancel.is_cancelled() {
            return Err(CallError::Cancelled);
        }
        let result = answer
            .as_ref()
            .map_err(ToString::to_string)
            .and_then(|a| validate(a));
        match result {
            Ok(v) => return Ok((v, attempt)),
            Err(e) => {
                last = e;
                if let Ok(bad) = answer {
                    req.messages.push(Message {
                        role: Role::Assistant,
                        content: bad,
                    });
                    req.messages.push(Message::user(format!(
                        "Réponse invalide : {last}. Réponds à nouveau, uniquement en JSON conforme au schéma."
                    )));
                }
            }
        }
    }
    Err(CallError::Invalid(last))
}

/// Where a running summary is, reported before each LLM call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum SummaryProgress {
    /// Analysing block `index` (from 0) of `count`.
    Chunk { index: usize, count: usize },
    /// Merging the `count` block analyses.
    Reduce { count: usize },
}

/// How the reduce step ended.
#[derive(Debug, Clone, PartialEq)]
pub enum ReduceOutcome {
    /// One block: the map output was converted directly.
    SingleChunk,
    Llm,
    /// The reduce answer was invalid twice: deterministic merge.
    Fallback {
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SummaryOutcome {
    pub summary: Summary,
    pub chunks: Vec<Chunk>,
    pub maps: Vec<Option<MapOutput>>,
    /// Indices of the blocks whose map failed (skipped).
    pub failed_chunks: Vec<usize>,
    pub reduce: ReduceOutcome,
    pub llm_calls: u32,
}

/// Summarises a transcript.
pub fn summarize_transcript(
    llm: &dyn LlmClient,
    transcript: &Transcript,
    opts: &SummaryOptions,
) -> Result<SummaryOutcome> {
    summarize_segments(llm, &transcript.segments, &transcript.speakers, opts)
}

/// Map-reduce summary of `segments`. Fails only if no block could be
/// analysed; an empty input gives an empty summary.
pub fn summarize_segments(
    llm: &dyn LlmClient,
    segments: &[Segment],
    speakers: &[Speaker],
    opts: &SummaryOptions,
) -> Result<SummaryOutcome> {
    summarize_segments_with(
        llm,
        segments,
        speakers,
        opts,
        &mut |_| {},
        &CancelToken::new(),
    )
}

/// [`summarize_segments`] with progress (before each LLM call) and
/// cancellation (checked before and after each call):
/// `Err(Error::Cancelled)` once `cancel` is set.
pub fn summarize_segments_with(
    llm: &dyn LlmClient,
    segments: &[Segment],
    speakers: &[Speaker],
    opts: &SummaryOptions,
    on_progress: &mut dyn FnMut(SummaryProgress),
    cancel: &CancelToken,
) -> Result<SummaryOutcome> {
    let chunks = chunk_segments_capped(
        segments,
        opts.chunk_target_s,
        opts.chunk_max_s,
        opts.chunk_max_chars,
    );
    let mut outcome = SummaryOutcome {
        summary: Summary::default(),
        chunks: chunks.clone(),
        maps: Vec::new(),
        failed_chunks: Vec::new(),
        reduce: ReduceOutcome::SingleChunk,
        llm_calls: 0,
    };
    if chunks.is_empty() {
        return Ok(outcome);
    }
    let lang = language_instruction(opts.language.as_deref());
    let mut last_error = String::new();
    for (i, chunk) in chunks.iter().enumerate() {
        let text = render_chunk(&segments[chunk.segments.clone()], speakers);
        let req = LlmRequest {
            messages: vec![
                Message::system(format!("{MAP_SYSTEM_PROMPT}\n{lang}")),
                Message::user(format!(
                    "Bloc {}/{} ({} → {}) :\n{text}",
                    i + 1,
                    chunks.len(),
                    format_timestamp(chunk.t0),
                    format_timestamp(chunk.t1)
                )),
            ],
            json_schema: Some(map_schema()),
            temperature: 0.1,
            max_tokens: opts.map_max_tokens,
        };
        on_progress(SummaryProgress::Chunk {
            index: i,
            count: chunks.len(),
        });
        match call_validated(llm, req, opts.retries, cancel, validate_map) {
            Ok((map, attempts)) => {
                outcome.llm_calls += attempts;
                outcome.maps.push(Some(map));
            }
            Err(CallError::Cancelled) => return Err(Error::Cancelled),
            Err(CallError::Invalid(e)) => {
                outcome.llm_calls += 1 + opts.retries;
                outcome.failed_chunks.push(i);
                outcome.maps.push(None);
                last_error = e;
            }
        }
    }
    let maps: Vec<(&Chunk, &MapOutput)> = chunks
        .iter()
        .zip(&outcome.maps)
        .filter_map(|(c, m)| m.as_ref().map(|m| (c, m)))
        .collect();
    if maps.is_empty() {
        return Err(Error::Inference(format!(
            "summary failed: no block could be analysed ({last_error})"
        )));
    }

    let mut summary = if maps.len() == 1 {
        outcome.reduce = ReduceOutcome::SingleChunk;
        merge_maps(&maps)
    } else {
        let partials: Vec<Value> = maps
            .iter()
            .map(|(c, m)| {
                json!({
                    "block": format!("{} → {}", format_timestamp(c.t0), format_timestamp(c.t1)),
                    "analysis": m,
                })
            })
            .collect();
        let mut input = serde_json::to_string_pretty(&partials)?;
        if input.chars().count() > opts.reduce_max_chars {
            input = serde_json::to_string(&partials)?;
        }
        on_progress(SummaryProgress::Reduce { count: maps.len() });
        if input.chars().count() > opts.reduce_max_chars {
            // Too long for the model context: merge without the LLM.
            outcome.reduce = ReduceOutcome::Fallback {
                error: format!(
                    "reduce input too long ({} chars > {})",
                    input.chars().count(),
                    opts.reduce_max_chars
                ),
            };
            merge_maps(&maps)
        } else {
            let req = LlmRequest {
                messages: vec![
                    Message::system(format!("{REDUCE_SYSTEM_PROMPT}\n{lang}")),
                    Message::user(input),
                ],
                json_schema: Some(reduce_schema()),
                temperature: 0.1,
                max_tokens: opts.reduce_max_tokens,
            };
            match call_validated(llm, req, opts.retries, cancel, validate_reduce) {
                Ok((summary, attempts)) => {
                    outcome.llm_calls += attempts;
                    outcome.reduce = ReduceOutcome::Llm;
                    summary
                }
                Err(CallError::Cancelled) => return Err(Error::Cancelled),
                Err(CallError::Invalid(error)) => {
                    outcome.llm_calls += 1 + opts.retries;
                    outcome.reduce = ReduceOutcome::Fallback { error };
                    merge_maps(&maps)
                }
            }
        }
    };
    attach_action_times(&mut summary, &maps);
    summary.sections = sections_of(&maps);
    outcome.summary = summary;
    Ok(outcome)
}

/// Topics shown as the title of a section.
const SECTION_TOPICS: usize = 3;

/// The timed outline: one section per analysed block, when there are
/// several (a single block is the overview itself).
fn sections_of(maps: &[(&Chunk, &MapOutput)]) -> Vec<SummarySection> {
    if maps.len() < 2 {
        return Vec::new();
    }
    maps.iter()
        .filter(|(_, m)| !m.partial_summary.is_empty())
        .map(|(c, m)| SummarySection {
            t0: c.t0,
            t1: c.t1,
            title: m
                .topics
                .iter()
                .take(SECTION_TOPICS)
                .cloned()
                .collect::<Vec<_>>()
                .join(" · "),
            text: m.partial_summary.clone(),
        })
        .collect()
}

/// Deterministic merge of map outputs (single block or reduce fallback).
fn merge_maps(maps: &[(&Chunk, &MapOutput)]) -> Summary {
    let overview = maps
        .iter()
        .map(|(_, m)| m.partial_summary.as_str())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let collect = |f: fn(&MapOutput) -> &Vec<String>, max| {
        clean_list(maps.iter().flat_map(|(_, m)| f(m).clone()).collect(), max)
    };
    let mut seen = HashSet::new();
    let actions = maps
        .iter()
        .flat_map(|(_, m)| m.actions.iter())
        .filter(|a| seen.insert(a.what.to_lowercase()))
        .map(|a| ActionItem {
            what: a.what.clone(),
            owner: none_if_unknown(&a.owner),
            due: none_if_unknown(&a.due),
            t: None,
        })
        .collect();
    Summary {
        overview,
        key_points: collect(|m| &m.topics, 12),
        decisions: collect(|m| &m.decisions, 20),
        actions,
        open_questions: collect(|m| &m.open_questions, 12),
        sections: Vec::new(),
    }
}

/// Recovers the timestamp of each action from the map outputs (same `what`,
/// timestamp inside its block).
fn attach_action_times(summary: &mut Summary, maps: &[(&Chunk, &MapOutput)]) {
    for action in &mut summary.actions {
        let key = action.what.to_lowercase();
        action.t = maps.iter().find_map(|(chunk, m)| {
            m.actions
                .iter()
                .find(|a| a.what.to_lowercase() == key)
                .and_then(|a| parse_timestamp(&a.at))
                .filter(|t| *t >= chunk.t0 - 1.0 && *t <= chunk.t1 + 1.0)
        });
    }
}

#[cfg(test)]
mod tests {
    use ta_core::audio::Track;
    use ta_core::testing::FakeLlm;
    use ta_core::transcript::{SegmentState, SpeakerId, Word};

    use super::*;

    /// One segment per minute, each 50 s long.
    fn meeting(minutes: usize) -> Vec<Segment> {
        (0..minutes)
            .map(|m| {
                let t0 = m as f64 * 60.0;
                Segment {
                    id: m as u64,
                    rev: 0,
                    state: SegmentState::Final,
                    track: Track::System,
                    speaker: Some(SpeakerId((m % 2) as u32)),
                    words: vec![
                        Word::new(format!("phrase{m}"), t0, t0 + 25.0),
                        Word::new("fin", t0 + 25.0, t0 + 50.0),
                    ],
                    stable_len: 2,
                    edits: vec![],
                }
            })
            .collect()
    }

    fn speakers() -> Vec<Speaker> {
        vec![
            Speaker {
                id: SpeakerId(0),
                label: "Speaker 1".into(),
                name: Some("Alice".into()),
                track: None,
            },
            Speaker {
                id: SpeakerId(1),
                label: "Speaker 2".into(),
                name: None,
                track: None,
            },
        ]
    }

    const MAP_A: &str = r#"{"topics":["Budget Q3"],"decisions":["On garde le fournisseur actuel"],
        "actions":[{"what":"Envoyer le devis","owner":"Alice","due":"vendredi","at":"03:00"}],
        "open_questions":["Qui valide le budget ?"],"partial_summary":"Discussion du budget."}"#;
    const MAP_B: &str = r#"{"topics":["Recrutement","budget q3"],"decisions":[],
        "actions":[{"what":"Publier l'offre","owner":"","due":"","at":"14:10"}],
        "open_questions":[],"partial_summary":"Point recrutement."}"#;
    const REDUCE: &str = r#"{"overview":"Réunion budget et recrutement.","key_points":["Budget Q3","Recrutement"],
        "decisions":["On garde le fournisseur actuel"],
        "actions":[{"what":"Envoyer le devis","owner":"Alice","due":"vendredi"},{"what":"Publier l'offre","owner":"","due":""}],
        "open_questions":["Qui valide le budget ?"]}"#;

    #[test]
    fn chunks_follow_segment_boundaries() {
        let segs = meeting(26);
        let chunks = chunk_segments(&segs, 12.0 * 60.0, 15.0 * 60.0);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].segments, 0..13);
        assert_eq!(chunks[1].segments, 13..26);
        assert_eq!(chunks[0].t0, 0.0);
        assert_eq!(chunks[1].t0, 13.0 * 60.0);
        // Every segment is in exactly one chunk.
        assert_eq!(chunks.last().unwrap().segments.end, segs.len());
    }

    #[test]
    fn short_tail_is_merged_and_long_segment_is_not_cut() {
        let segs = meeting(14);
        let chunks = chunk_segments(&segs, 12.0 * 60.0, 15.0 * 60.0);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].segments, 0..14);
        let mut long = meeting(1);
        long[0].words[1].t1 = 3600.0;
        let chunks = chunk_segments(&long, 600.0, 900.0);
        assert_eq!(chunks.len(), 1);
        assert!(chunk_segments(&[], 600.0, 900.0).is_empty());
    }

    #[test]
    fn rendering_uses_names_and_timestamps() {
        let text = render_chunk(&meeting(2), &speakers());
        assert_eq!(
            text,
            "[00:00] Alice: phrase0 fin\n[01:00] Speaker 2: phrase1 fin\n"
        );
        assert_eq!(format_timestamp(3725.0), "1:02:05");
        assert_eq!(parse_timestamp("[14:10]"), Some(850.0));
        assert_eq!(parse_timestamp("1:00:00"), Some(3600.0));
        assert_eq!(parse_timestamp("demain"), None);
    }

    #[test]
    fn map_reduce_produces_a_summary() {
        let llm = FakeLlm::with_answers([MAP_A, MAP_B, REDUCE]);
        let out = summarize_segments(&llm, &meeting(26), &speakers(), &SummaryOptions::default())
            .unwrap();
        assert_eq!(out.reduce, ReduceOutcome::Llm);
        assert_eq!(out.llm_calls, 3);
        assert!(out.failed_chunks.is_empty());
        let s = &out.summary;
        assert_eq!(s.overview, "Réunion budget et recrutement.");
        assert_eq!(s.actions.len(), 2);
        assert_eq!(s.actions[0].owner.as_deref(), Some("Alice"));
        assert_eq!(s.actions[0].due.as_deref(), Some("vendredi"));
        assert_eq!(s.actions[0].t, Some(180.0));
        assert_eq!(s.actions[1].owner, None);
        assert_eq!(s.actions[1].t, Some(850.0));
        let reqs = llm.requests.lock().unwrap();
        assert!(
            reqs[0].messages[1]
                .content
                .contains("[00:00] Alice: phrase0 fin")
        );
        assert!(reqs[0].messages[0].content.contains("Rédige en français"));
        assert!(
            reqs[0].json_schema.as_ref().unwrap()["required"]
                .as_array()
                .unwrap()
                .contains(&json!("partial_summary"))
        );
        assert!(
            reqs[2].messages[1]
                .content
                .contains("Discussion du budget.")
        );
    }

    #[test]
    fn invalid_map_is_retried_then_skipped() {
        // Block 1: invalid then valid. Block 2: invalid twice → skipped.
        let llm = FakeLlm::with_answers(["oops", MAP_A, "{}", "[]"]);
        let out = summarize_segments(&llm, &meeting(26), &[], &SummaryOptions::default()).unwrap();
        assert_eq!(out.failed_chunks, vec![1]);
        assert_eq!(out.llm_calls, 4);
        // Only one valid block: no reduce call, direct conversion.
        assert_eq!(out.reduce, ReduceOutcome::SingleChunk);
        assert_eq!(out.summary.overview, "Discussion du budget.");
        assert_eq!(out.summary.key_points, vec!["Budget Q3"]);
        assert_eq!(out.summary.actions[0].t, Some(180.0));
    }

    #[test]
    fn invalid_reduce_falls_back_to_a_deterministic_merge() {
        let llm = FakeLlm::with_answers([MAP_A, MAP_B, r#"{"overview":""}"#, "nope"]);
        let out = summarize_segments(&llm, &meeting(26), &[], &SummaryOptions::default()).unwrap();
        assert!(matches!(out.reduce, ReduceOutcome::Fallback { .. }));
        let s = &out.summary;
        assert_eq!(s.overview, "Discussion du budget. Point recrutement.");
        // "budget q3" is a case-insensitive duplicate of "Budget Q3".
        assert_eq!(s.key_points, vec!["Budget Q3", "Recrutement"]);
        assert_eq!(s.decisions.len(), 1);
        assert_eq!(s.actions.len(), 2);
        assert_eq!(s.open_questions, vec!["Qui valide le budget ?"]);
    }

    #[test]
    fn all_maps_failing_is_an_error() {
        let llm = FakeLlm::with_answers(["x", "y"]);
        let err =
            summarize_segments(&llm, &meeting(5), &[], &SummaryOptions::default()).unwrap_err();
        assert!(err.to_string().contains("no block"));
    }

    #[test]
    fn empty_transcript_gives_an_empty_summary() {
        let llm = FakeLlm::default();
        let out = summarize_segments(&llm, &[], &[], &SummaryOptions::default()).unwrap();
        assert_eq!(out.summary, Summary::default());
        assert!(llm.requests.lock().unwrap().is_empty());
    }

    #[test]
    fn progress_sections_and_cancellation() {
        let llm = FakeLlm::with_answers([MAP_A, MAP_B, REDUCE]);
        let mut seen = Vec::new();
        let out = summarize_segments_with(
            &llm,
            &meeting(26),
            &[],
            &SummaryOptions::default(),
            &mut |p| seen.push(p),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(
            seen,
            [
                SummaryProgress::Chunk { index: 0, count: 2 },
                SummaryProgress::Chunk { index: 1, count: 2 },
                SummaryProgress::Reduce { count: 2 },
            ]
        );
        // One timed section per block, titled by its topics.
        let sections = &out.summary.sections;
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].title, "Budget Q3");
        assert_eq!(sections[0].text, "Discussion du budget.");
        assert_eq!(
            (sections[1].t0, sections[1].title.as_str()),
            (780.0, "Recrutement · budget q3")
        );

        // Cancelled during the first block: no further call.
        let llm = FakeLlm::with_answers([MAP_A, MAP_B, REDUCE]);
        let cancel = CancelToken::new();
        let err = summarize_segments_with(
            &llm,
            &meeting(26),
            &[],
            &SummaryOptions::default(),
            &mut |p| {
                if p == (SummaryProgress::Chunk { index: 1, count: 2 }) {
                    cancel.cancel();
                }
            },
            &cancel,
        )
        .unwrap_err();
        assert!(matches!(err, Error::Cancelled), "{err}");
        assert_eq!(llm.requests.lock().unwrap().len(), 1);
    }

    #[test]
    fn an_oversized_reduce_is_merged_without_the_llm() {
        let llm = FakeLlm::with_answers([MAP_A, MAP_B]);
        let opts = SummaryOptions {
            reduce_max_chars: 50,
            ..SummaryOptions::default()
        };
        let out = summarize_segments(&llm, &meeting(26), &[], &opts).unwrap();
        assert!(
            matches!(&out.reduce, ReduceOutcome::Fallback { error } if error.contains("too long")),
            "{:?}",
            out.reduce
        );
        assert_eq!(llm.requests.lock().unwrap().len(), 2);
        assert!(out.summary.overview.contains("budget"));
        assert_eq!(out.summary.sections.len(), 2);
    }

    #[test]
    fn blocks_are_capped_in_characters() {
        // 26 one-minute segments of ~20 rendered characters each: at most 5
        // per block with a 100-character cap.
        let segs = meeting(26);
        let chunks = chunk_segments_capped(&segs, 12.0 * 60.0, 15.0 * 60.0, 100);
        assert!(chunks.len() >= 6, "{}", chunks.len());
        for c in &chunks {
            let chars: usize = segs[c.segments.clone()].iter().map(rendered_chars).sum();
            assert!(chars <= 100, "{chars}");
        }
        assert_eq!(chunks.last().unwrap().segments.end, segs.len());
        // Uncapped: the time rule alone, as before.
        assert_eq!(
            chunk_segments_capped(&segs, 720.0, 900.0, usize::MAX).len(),
            2
        );
    }

    #[test]
    fn single_chunk_skips_reduce() {
        let llm = FakeLlm::with_answers([MAP_B]);
        let out = summarize_segments(&llm, &meeting(5), &[], &SummaryOptions::default()).unwrap();
        assert_eq!(out.llm_calls, 1);
        assert_eq!(out.summary.overview, "Point recrutement.");
        assert_eq!(out.summary.actions[0].owner, None);
    }
}
