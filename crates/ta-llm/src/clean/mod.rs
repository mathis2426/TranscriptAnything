//! Cleaning by edits (ADR-014, doc 06 §2.2 pass 3).
//!
//! 1. Pass 3a, [`rules::rule_pass`]: deterministic deletions (fillers,
//!    stutters, isolated erase commands).
//! 2. Pass 3b: the LLM sees the words left by the rules, renumbered, and may
//!    only return span deletions (or glossary replacements). The answer is
//!    validated with [`ta_core::edit::validate_edits`]; an invalid answer is
//!    retried once, then dropped (verbatim kept for that pass).
//!
//! The LLM is only called in dictation mode, or in meeting mode when a
//! self-repair marker is present.

pub mod prompt;
pub mod rules;

use std::time::{Duration, Instant};

use serde::Deserialize;
use ta_core::edit::{Edit, EditOp, EditReason, WordSpan, validate_edits};
use ta_core::llm::{LlmClient, LlmRequest, Message, Role};
use ta_core::transcript::Word;

use crate::client::extract_json;
pub use rules::{RulePass, has_self_repair_marker, rule_pass};

/// Where the utterance comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanMode {
    /// Dictation: the cleaned text is injected, the LLM always runs.
    Dictation,
    /// Meeting: the verbatim stays available, the LLM only runs when a
    /// self-repair marker is detected.
    Meeting,
}

#[derive(Debug, Clone)]
pub struct CleanOptions {
    pub mode: CleanMode,
    /// Extra attempts after an invalid answer (ADR-014: one).
    pub retries: u32,
    pub max_tokens: u32,
    /// Below this many words left by the rules, the LLM is skipped.
    pub min_words_for_llm: usize,
}

impl CleanOptions {
    pub fn new(mode: CleanMode) -> Self {
        Self {
            mode,
            retries: 1,
            max_tokens: 256,
            min_words_for_llm: 3,
        }
    }
}

/// What happened in the LLM pass.
#[derive(Debug, Clone, PartialEq)]
pub enum LlmOutcome {
    /// No marker (meeting mode), too few words, or no LLM available.
    NotCalled,
    /// A valid answer was applied.
    Applied { attempts: u32 },
    /// Every attempt was invalid: no LLM edit kept (verbatim fallback).
    Fallback { attempts: u32, error: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct CleanReport {
    /// Final edits over the verbatim, sorted and validated.
    pub edits: Vec<Edit>,
    /// Edits of the rule pass alone.
    pub rule_edits: Vec<Edit>,
    /// LLM edits, mapped back to verbatim indices.
    pub llm_edits: Vec<Edit>,
    pub llm: LlmOutcome,
    /// See [`RulePass::erase_previous`].
    pub erase_previous: bool,
    /// Wall-clock time spent in LLM calls.
    pub llm_time: Duration,
}

/// Cleans one utterance and returns the edits to apply to `words`. Never
/// fails: on any LLM problem only the rule edits are returned.
pub fn clean_segment(
    llm: &dyn LlmClient,
    words: &[Word],
    glossary: &[String],
    mode: CleanMode,
) -> Vec<Edit> {
    clean_segment_report(Some(llm), words, glossary, &CleanOptions::new(mode)).edits
}

/// [`clean_segment`] with options and a detailed report. `llm = None` runs
/// the rules only (e.g. "Instant" preset while the LLM is busy).
pub fn clean_segment_report(
    llm: Option<&dyn LlmClient>,
    words: &[Word],
    glossary: &[String],
    opts: &CleanOptions,
) -> CleanReport {
    let rules = rule_pass(words);
    let mut report = CleanReport {
        edits: rules.edits.clone(),
        rule_edits: rules.edits.clone(),
        llm_edits: Vec::new(),
        llm: LlmOutcome::NotCalled,
        erase_previous: rules.erase_previous,
        llm_time: Duration::ZERO,
    };
    let kept = rules.kept();
    let compact: Vec<Word> = kept.iter().map(|&i| words[i].clone()).collect();
    let texts: Vec<&str> = compact.iter().map(|w| w.text.as_str()).collect();
    let lexical = texts
        .iter()
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .count();
    let wanted = match opts.mode {
        CleanMode::Dictation => true,
        CleanMode::Meeting => has_self_repair_marker(&texts),
    };
    let Some(llm) = llm else {
        return report;
    };
    if !wanted || lexical < opts.min_words_for_llm {
        return report;
    }

    let started = Instant::now();
    let result = llm_edits(llm, &compact, glossary, opts);
    report.llm_time = started.elapsed();
    match result {
        Ok((edits, attempts)) => {
            let mapped: Vec<Edit> = edits.into_iter().map(|e| remap(e, &kept)).collect();
            let mut all: Vec<Edit> = rules
                .edits
                .iter()
                .filter(|r| !mapped.iter().any(|m| contains(m.span, r.span)))
                .cloned()
                .chain(mapped.iter().cloned())
                .collect();
            all.sort_by_key(|e| e.span.start);
            if validate_edits(words, &all, glossary).is_ok() {
                report.edits = all;
                report.llm_edits = mapped;
                report.llm = LlmOutcome::Applied { attempts };
            } else {
                report.llm = LlmOutcome::Fallback {
                    attempts,
                    error: "merged edits are inconsistent".into(),
                };
            }
        }
        Err((error, attempts)) => report.llm = LlmOutcome::Fallback { attempts, error },
    }
    report
}

fn contains(outer: WordSpan, inner: WordSpan) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// Maps a span over the compacted words back to verbatim indices.
fn remap(mut e: Edit, kept: &[usize]) -> Edit {
    e.span = WordSpan::new(kept[e.span.start], kept[e.span.end - 1] + 1);
    e
}

#[derive(Deserialize)]
struct EditsAnswer {
    edits: Vec<Edit>,
}

type Attempts = u32;

fn llm_edits(
    llm: &dyn LlmClient,
    words: &[Word],
    glossary: &[String],
    opts: &CleanOptions,
) -> std::result::Result<(Vec<Edit>, Attempts), (String, Attempts)> {
    let texts: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
    let mut req = LlmRequest {
        messages: vec![
            Message::system(prompt::CLEAN_SYSTEM_PROMPT),
            Message::user(prompt::clean_user_message(&texts, glossary)),
        ],
        json_schema: Some(prompt::clean_schema(words.len(), !glossary.is_empty())),
        temperature: 0.0,
        max_tokens: opts.max_tokens,
    };
    let mut last_error = String::new();
    let attempts = 1 + opts.retries;
    for attempt in 1..=attempts {
        let answer = llm.complete(&req);
        let result = answer
            .as_ref()
            .map_err(ToString::to_string)
            .and_then(|a| parse_edits(a, words, glossary));
        match result {
            Ok(edits) => return Ok((edits, attempt)),
            Err(e) => {
                last_error = e;
                if let Ok(bad) = answer {
                    req.messages.push(Message {
                        role: Role::Assistant,
                        content: bad,
                    });
                    req.messages.push(Message::user(prompt::retry_message(
                        &last_error,
                        words.len(),
                    )));
                }
            }
        }
    }
    Err((last_error, attempts))
}

/// Parses and validates an LLM answer against the (compacted) words.
pub fn parse_edits(
    answer: &str,
    words: &[Word],
    glossary: &[String],
) -> std::result::Result<Vec<Edit>, String> {
    let value = extract_json(answer).map_err(|e| e.to_string())?;
    let parsed: EditsAnswer =
        serde_json::from_value(value).map_err(|e| format!("unexpected JSON shape: {e}"))?;
    let edits = parsed.edits;
    for e in &edits {
        match &e.op {
            EditOp::Replace { with } => {
                if glossary.is_empty() {
                    return Err("replace is only allowed with glossary terms".into());
                }
                if with.is_empty() {
                    return Err("replace needs at least one word".into());
                }
            }
            EditOp::Delete if e.reason == EditReason::Glossary => {
                return Err("reason \"glossary\" is only valid for replace".into());
            }
            EditOp::Delete => {}
        }
    }
    validate_edits(words, &edits, glossary).map_err(|e| e.to_string())?;
    let lexical: Vec<usize> = (0..words.len())
        .filter(|&i| words[i].text.chars().any(char::is_alphanumeric))
        .collect();
    let deleted_all = !lexical.is_empty()
        && lexical.iter().all(|&i| {
            edits
                .iter()
                .any(|e| matches!(e.op, EditOp::Delete) && e.span.start <= i && i < e.span.end)
        });
    if deleted_all && !edits.iter().any(|e| e.reason == EditReason::VoiceCommand) {
        return Err("the edits would delete the whole utterance".into());
    }
    Ok(edits)
}

#[cfg(test)]
mod tests {
    use ta_core::edit::apply_edits;
    use ta_core::testing::FakeLlm;

    use super::*;

    fn words(text: &str) -> Vec<Word> {
        text.split(' ')
            .enumerate()
            .map(|(i, t)| Word::new(t, i as f64 * 0.35, i as f64 * 0.35 + 0.3))
            .collect()
    }

    fn cleaned(w: &[Word], edits: &[Edit], glossary: &[String]) -> String {
        apply_edits(w, edits, glossary).unwrap()
    }

    #[test]
    fn valid_self_repair_answer_is_applied() {
        let w = words("rendez-vous lundi , non pardon , mardi");
        let llm = FakeLlm::with_answers([
            r#"{"edits":[{"op":"delete","span":{"start":1,"end":6},"reason":"self_repair"}]}"#,
        ]);
        let edits = clean_segment(&llm, &w, &[], CleanMode::Meeting);
        assert_eq!(cleaned(&w, &edits, &[]), "rendez-vous mardi");
        let reqs = llm.requests.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].temperature, 0.0);
        assert!(reqs[0].json_schema.is_some());
        assert!(reqs[0].messages[1].content.contains("[6]mardi"));
    }

    #[test]
    fn llm_spans_are_mapped_back_over_rule_deletions() {
        // Rules remove "euh" (0) and the first "je" (5); the LLM sees
        // [0]on [1]se [2]voit [3]lundi [4]je [5]veux [6]dire [7]mardi.
        let w = words("euh on se voit lundi je je veux dire mardi");
        let llm = FakeLlm::with_answers([
            r#"{"edits":[{"op":"delete","span":{"start":3,"end":7},"reason":"self_repair"}]}"#,
        ]);
        let report = clean_segment_report(
            Some(&llm),
            &w,
            &[],
            &CleanOptions::new(CleanMode::Dictation),
        );
        assert_eq!(report.llm, LlmOutcome::Applied { attempts: 1 });
        assert!(
            llm.requests.lock().unwrap()[0].messages[1]
                .content
                .contains("[0]on [1]se [2]voit [3]lundi [4]je [5]veux [6]dire [7]mardi")
        );
        assert_eq!(
            report.llm_edits,
            vec![Edit::delete(4, 9, EditReason::SelfRepair)]
        );
        // The repetition edit at 5 is inside the LLM span and is dropped.
        assert_eq!(
            report.edits,
            vec![
                Edit::delete(0, 1, EditReason::Filler),
                Edit::delete(4, 9, EditReason::SelfRepair)
            ]
        );
        assert_eq!(cleaned(&w, &report.edits, &[]), "on se voit mardi");
    }

    #[test]
    fn invalid_json_is_retried_once_then_applied() {
        let w = words("send it to John I mean Paul");
        let llm = FakeLlm::with_answers([
            "sure, here are the edits",
            r#"{"edits":[{"op":"delete","span":{"start":3,"end":6},"reason":"self_repair"}]}"#,
        ]);
        let report =
            clean_segment_report(Some(&llm), &w, &[], &CleanOptions::new(CleanMode::Meeting));
        assert_eq!(report.llm, LlmOutcome::Applied { attempts: 2 });
        assert_eq!(cleaned(&w, &report.edits, &[]), "send it to Paul");
        let reqs = llm.requests.lock().unwrap();
        // The retry carries the bad answer and a correction message.
        assert_eq!(reqs[1].messages.len(), 4);
        assert_eq!(reqs[1].messages[2].role, Role::Assistant);
        assert!(reqs[1].messages[3].content.contains("invalide"));
    }

    #[test]
    fn two_invalid_answers_fall_back_to_verbatim() {
        let w = words("send it to John I mean Paul");
        let llm = FakeLlm::with_answers(["not json", "{\"edits\": 3}"]);
        let report =
            clean_segment_report(Some(&llm), &w, &[], &CleanOptions::new(CleanMode::Meeting));
        assert!(matches!(
            report.llm,
            LlmOutcome::Fallback { attempts: 2, .. }
        ));
        assert!(report.edits.is_empty());
        assert_eq!(llm.requests.lock().unwrap().len(), 2);
    }

    #[test]
    fn out_of_range_span_is_rejected() {
        let w = words("we need three no wait four licenses");
        let bad =
            r#"{"edits":[{"op":"delete","span":{"start":2,"end":40},"reason":"self_repair"}]}"#;
        let llm = FakeLlm::with_answers([bad, bad]);
        let edits = clean_segment(&llm, &w, &[], CleanMode::Meeting);
        assert!(edits.is_empty());
    }

    #[test]
    fn overlapping_spans_are_rejected() {
        let w = words("we need three no wait four licenses");
        let bad = r#"{"edits":[{"op":"delete","span":{"start":2,"end":4},"reason":"self_repair"},
                              {"op":"delete","span":{"start":3,"end":5},"reason":"self_repair"}]}"#;
        assert!(
            parse_edits(bad, &w, &[])
                .unwrap_err()
                .contains("overlapping")
        );
    }

    #[test]
    fn translation_attempt_is_rejected() {
        let w = words("on doit push la feature avant la deadline");
        let translate = r#"{"edits":[{"op":"replace","span":{"start":2,"end":3},"with":["pousser"],"reason":"glossary"}]}"#;
        // Without a glossary, replace is refused outright.
        assert!(parse_edits(translate, &w, &[]).is_err());
        // With a glossary, validate_edits refuses a word absent from it.
        let glossary = vec!["Kubernetes".to_string()];
        let err = parse_edits(translate, &w, &glossary).unwrap_err();
        assert!(
            err.contains("neither in the segment nor in the glossary"),
            "{err}"
        );
        // End to end: two translation attempts → verbatim.
        let llm = FakeLlm::with_answers([translate, translate]);
        let edits = clean_segment(&llm, &w, &glossary, CleanMode::Dictation);
        assert!(edits.is_empty());
    }

    #[test]
    fn glossary_replacement_is_accepted() {
        let w = words("on déploie sur cube ernetes demain");
        let answer = r#"{"edits":[{"op":"replace","span":{"start":3,"end":5},"with":["Kubernetes"],"reason":"glossary"}]}"#;
        let llm = FakeLlm::with_answers([answer]);
        let glossary = vec!["Kubernetes".to_string()];
        let edits = clean_segment(&llm, &w, &glossary, CleanMode::Dictation);
        assert_eq!(
            cleaned(&w, &edits, &glossary),
            "on déploie sur Kubernetes demain"
        );
        let req = &llm.requests.lock().unwrap()[0];
        assert!(req.messages[1].content.contains("Kubernetes"));
        let ops = &req.json_schema.as_ref().unwrap()["properties"]["edits"]["items"]["properties"]
            ["op"]["enum"];
        assert_eq!(ops, &serde_json::json!(["delete", "replace"]));
    }

    #[test]
    fn deleting_the_whole_utterance_is_rejected() {
        let w = words("je ne veux pas de réunion");
        let bad =
            r#"{"edits":[{"op":"delete","span":{"start":0,"end":6},"reason":"self_repair"}]}"#;
        assert!(parse_edits(bad, &w, &[]).is_err());
    }

    #[test]
    fn meeting_mode_without_marker_does_not_call_the_llm() {
        let w = words("euh on doit push la feature avant la deadline");
        let llm = FakeLlm::default();
        let edits = clean_segment(&llm, &w, &[], CleanMode::Meeting);
        assert!(llm.requests.lock().unwrap().is_empty());
        assert_eq!(
            cleaned(&w, &edits, &[]),
            "on doit push la feature avant la deadline"
        );
    }

    #[test]
    fn counter_examples_survive_an_empty_llm_answer() {
        for text in ["je ne veux pas de réunion lundi", "I actually enjoyed it"] {
            let w = words(text);
            let llm = FakeLlm::with_answers([r#"{"edits":[]}"#]);
            let report = clean_segment_report(
                Some(&llm),
                &w,
                &[],
                &CleanOptions::new(CleanMode::Dictation),
            );
            assert!(report.rule_edits.is_empty(), "{text}");
            assert!(report.edits.is_empty(), "{text}");
            assert_eq!(report.llm, LlmOutcome::Applied { attempts: 1 });
        }
    }

    #[test]
    fn dictation_always_calls_the_llm_but_meeting_needs_a_marker() {
        let w = words("I actually enjoyed it");
        let llm = FakeLlm::with_answers([r#"{"edits":[]}"#]);
        clean_segment(&llm, &w, &[], CleanMode::Meeting);
        // "actually" is a marker: the LLM decides (here: nothing to delete).
        assert_eq!(llm.requests.lock().unwrap().len(), 1);

        let w = words("on se voit demain");
        let llm = FakeLlm::with_answers([r#"{"edits":[]}"#]);
        clean_segment(&llm, &w, &[], CleanMode::Dictation);
        assert_eq!(llm.requests.lock().unwrap().len(), 1);
    }

    #[test]
    fn isolated_erase_command_skips_the_llm() {
        let w = words("efface ça");
        let llm = FakeLlm::default();
        let report = clean_segment_report(
            Some(&llm),
            &w,
            &[],
            &CleanOptions::new(CleanMode::Dictation),
        );
        assert!(report.erase_previous);
        assert_eq!(report.llm, LlmOutcome::NotCalled);
        assert_eq!(cleaned(&w, &report.edits, &[]), "");
    }

    #[test]
    fn rules_only_without_llm() {
        let w = words("euh je je pense");
        let report = clean_segment_report(None, &w, &[], &CleanOptions::new(CleanMode::Dictation));
        assert_eq!(report.llm, LlmOutcome::NotCalled);
        assert_eq!(cleaned(&w, &report.edits, &[]), "je pense");
    }

    struct FailingLlm;
    impl LlmClient for FailingLlm {
        fn model_id(&self) -> String {
            "down".into()
        }
        fn complete(&self, _: &LlmRequest) -> ta_core::Result<String> {
            Err(ta_core::Error::Inference("connection refused".into()))
        }
    }

    #[test]
    fn llm_errors_keep_the_rule_edits() {
        let w = words("euh rendez-vous lundi non pardon mardi");
        let report = clean_segment_report(
            Some(&FailingLlm),
            &w,
            &[],
            &CleanOptions::new(CleanMode::Meeting),
        );
        assert!(
            matches!(report.llm, LlmOutcome::Fallback { attempts: 2, ref error } if error.contains("refused"))
        );
        assert_eq!(
            cleaned(&w, &report.edits, &[]),
            "rendez-vous lundi non pardon mardi"
        );
    }
}
