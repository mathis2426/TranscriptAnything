//! Pass 3: cleaning by edits (ADR-014). The pipeline talks to a [`Cleaner`];
//! [`LlmCleaner`] adapts [`ta_llm::clean_segment_report`] (rules, then LLM
//! span deletions).

use std::sync::Arc;

use ta_core::edit::{Edit, EditOp, WordSpan, validate_edits};
use ta_core::llm::LlmClient;
use ta_core::transcript::Word;
use ta_llm::{CleanMode, CleanOptions, LlmOutcome, clean_segment_report};

/// One cleaning request.
#[derive(Debug, Clone, Copy)]
pub struct CleanInput<'a> {
    /// Verbatim words of the segment to clean.
    pub words: &'a [Word],
    /// Preceding words shown to the LLM as context (two-sentence window);
    /// edits are only kept inside `words`.
    pub context: &'a [Word],
    /// `false`: deterministic rules only (pass 3a, < 5 ms).
    pub use_llm: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CleanOutput {
    /// Edits over `words`, sorted and valid.
    pub edits: Vec<Edit>,
    pub llm_called: bool,
    /// The LLM answer was invalid twice (rules kept).
    pub llm_error: Option<String>,
    /// The segment starts with an erase command aimed at the previous
    /// injection (dictation, doc 06 §2.5).
    pub erase_previous: bool,
}

/// Cleaning pass used by the live pipeline. Must not fail: on any problem
/// it returns fewer edits (verbatim fallback).
pub trait Cleaner: Send + Sync {
    fn clean(&self, input: &CleanInput<'_>) -> CleanOutput;
}

/// Adapter over `ta_llm::clean_segment_report`.
pub struct LlmCleaner {
    llm: Option<Arc<dyn LlmClient>>,
    glossary: Vec<String>,
    options: CleanOptions,
}

impl LlmCleaner {
    /// `llm = None`: rules only, whatever `use_llm` says.
    pub fn new(llm: Option<Arc<dyn LlmClient>>, mode: CleanMode) -> Self {
        Self {
            llm,
            glossary: Vec::new(),
            options: CleanOptions::new(mode),
        }
    }

    pub fn with_glossary(mut self, glossary: Vec<String>) -> Self {
        self.glossary = glossary;
        self
    }

    pub fn with_options(mut self, options: CleanOptions) -> Self {
        self.options = options;
        self
    }
}

/// Maps an edit over `context ++ words` onto `words` alone. Deletions that
/// start in the context are clipped to the segment; replacements are dropped.
fn shift_into(e: Edit, offset: usize) -> Option<Edit> {
    if e.span.end <= offset {
        return None;
    }
    if e.span.start < offset && matches!(e.op, EditOp::Replace { .. }) {
        return None;
    }
    let start = e.span.start.max(offset) - offset;
    Some(Edit {
        span: WordSpan::new(start, e.span.end - offset),
        ..e
    })
}

impl Cleaner for LlmCleaner {
    fn clean(&self, input: &CleanInput<'_>) -> CleanOutput {
        let llm = if input.use_llm {
            self.llm.as_deref()
        } else {
            None
        };
        let offset = input.context.len();
        let window: Vec<Word>;
        let all: &[Word] = if offset == 0 {
            input.words
        } else {
            window = input.context.iter().chain(input.words).cloned().collect();
            &window
        };
        let report = clean_segment_report(llm, all, &self.glossary, &self.options);
        let mut edits: Vec<Edit> = report
            .edits
            .into_iter()
            .filter_map(|e| shift_into(e, offset))
            .collect();
        edits.sort_by_key(|e| e.span.start);
        if validate_edits(input.words, &edits, &self.glossary).is_err() {
            edits.clear();
        }
        let erase_previous = if offset == 0 {
            report.erase_previous
        } else {
            ta_llm::clean::rule_pass(input.words).erase_previous
        };
        let (llm_called, llm_error) = match report.llm {
            LlmOutcome::NotCalled => (false, None),
            LlmOutcome::Applied { .. } => (true, None),
            LlmOutcome::Fallback { error, .. } => (true, Some(error)),
        };
        CleanOutput {
            edits,
            llm_called,
            llm_error,
            erase_previous,
        }
    }
}

#[cfg(test)]
mod tests {
    use ta_core::edit::{EditReason, apply_edits};
    use ta_core::testing::FakeLlm;

    use super::*;

    fn words(text: &str) -> Vec<Word> {
        text.split(' ')
            .enumerate()
            .map(|(i, t)| Word::new(t, i as f64 * 0.4, i as f64 * 0.4 + 0.3))
            .collect()
    }

    #[test]
    fn rules_only_without_llm() {
        let w = words("euh on doit push la feature");
        let c = LlmCleaner::new(None, CleanMode::Dictation);
        let out = c.clean(&CleanInput {
            words: &w,
            context: &[],
            use_llm: true,
        });
        assert!(!out.llm_called);
        assert_eq!(
            apply_edits(&w, &out.edits, &[]).unwrap(),
            "on doit push la feature"
        );
    }

    #[test]
    fn context_window_edits_are_mapped_back() {
        let ctx = words("on se voit");
        let w = words("lundi non pardon mardi");
        // The LLM sees 7 words; it deletes "lundi non pardon" = [3, 6).
        let llm = Arc::new(FakeLlm::with_answers([
            r#"{"edits":[{"op":"delete","span":{"start":3,"end":6},"reason":"self_repair"}]}"#,
        ]));
        let c = LlmCleaner::new(Some(llm.clone()), CleanMode::Dictation);
        let out = c.clean(&CleanInput {
            words: &w,
            context: &ctx,
            use_llm: true,
        });
        assert!(out.llm_called);
        assert_eq!(out.edits, vec![Edit::delete(0, 3, EditReason::SelfRepair)]);
        assert_eq!(apply_edits(&w, &out.edits, &[]).unwrap(), "mardi");
        assert!(
            llm.requests.lock().unwrap()[0].messages[1]
                .content
                .contains("[0]on [1]se [2]voit [3]lundi")
        );
    }

    #[test]
    fn edits_inside_context_are_dropped() {
        let e = Edit::delete(0, 2, EditReason::Filler);
        assert_eq!(shift_into(e, 2), None);
        let e = Edit::delete(1, 4, EditReason::SelfRepair);
        assert_eq!(shift_into(e, 2).unwrap().span, WordSpan::new(0, 2));
    }
}
