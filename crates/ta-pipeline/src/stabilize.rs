//! Pass-1 stabilisation: LocalAgreement-2 (common prefix of two successive
//! hypotheses) combined with the `stable_len` reported by the engine.
//!
//! The last word of the current hypothesis is held back from LA-2: an engine
//! may return the same words twice while that word is still being decoded
//! (only its `stable_len` changed), which would otherwise commit it.
//!
//! Once a word is announced stable it is *committed*: later hypotheses that
//! contradict it are spliced after the committed prefix (by timestamp), so
//! the displayed stable prefix never changes during pass 1. Pass 2 has the
//! final say.

use ta_core::asr::Hypothesis;
use ta_core::transcript::Word;

use crate::config::StabilityPolicy;

/// Output of one update: the words to display and how many are stable.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stabilized {
    pub words: Vec<Word>,
    pub stable_len: usize,
}

#[derive(Debug, Clone)]
pub struct Stabilizer {
    policy: StabilityPolicy,
    prev: Option<Vec<String>>,
    committed: Vec<Word>,
}

/// Lowercase, punctuation trimmed: "Lundi," and "lundi" agree.
pub fn norm(text: &str) -> String {
    text.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

/// Length of the common prefix of two normalised sequences.
pub fn lcp(a: &[String], b: &[String]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

impl Stabilizer {
    pub fn new(policy: StabilityPolicy) -> Self {
        Self {
            policy,
            prev: None,
            committed: Vec::new(),
        }
    }

    pub fn committed(&self) -> &[Word] {
        &self.committed
    }

    pub fn reset(&mut self) {
        self.prev = None;
        self.committed.clear();
    }

    pub fn update(&mut self, hyp: &Hypothesis) -> Stabilized {
        let h = &hyp.words;
        let agrees = h.len() >= self.committed.len()
            && self
                .committed
                .iter()
                .zip(h)
                .all(|(c, w)| norm(&c.text) == norm(&w.text));
        let (displayed, engine_stable) = if agrees {
            (h.clone(), hyp.stable_len.min(h.len()))
        } else {
            // The engine revised a committed word: keep the committed prefix
            // and append the hypothesis words that come after it in time.
            let end = self.committed.last().map_or(f64::MIN, |w| w.t1);
            let mut d = self.committed.clone();
            d.extend(
                h.iter()
                    .filter(|w| (w.t0 + w.t1) / 2.0 >= end - 1e-9)
                    .cloned(),
            );
            (d, self.committed.len())
        };
        let normed: Vec<String> = displayed.iter().map(|w| norm(&w.text)).collect();
        let la2 = self
            .prev
            .as_ref()
            .map_or(0, |p| lcp(p, &normed).min(normed.len().saturating_sub(1)));
        let candidate = match self.policy {
            StabilityPolicy::Union => la2.max(engine_stable),
            StabilityPolicy::Intersection => la2.min(engine_stable),
        };
        let stable_len = candidate.max(self.committed.len()).min(displayed.len());
        self.committed = displayed[..stable_len].to_vec();
        self.prev = Some(normed);
        Stabilized {
            words: displayed,
            stable_len,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hyp(words: &[&str], stable_len: usize) -> Hypothesis {
        Hypothesis {
            words: words
                .iter()
                .enumerate()
                .map(|(i, w)| Word::new(*w, i as f64 * 0.4, i as f64 * 0.4 + 0.35))
                .collect(),
            stable_len,
        }
    }

    fn texts(s: &Stabilized) -> Vec<&str> {
        s.words.iter().map(|w| w.text.as_str()).collect()
    }

    #[test]
    fn local_agreement_needs_two_hypotheses() {
        let mut s = Stabilizer::new(StabilityPolicy::Union);
        assert_eq!(s.update(&hyp(&["on", "doit"], 0)).stable_len, 0);
        // "on doit" agreed twice → stable, even if the engine says 0.
        let r = s.update(&hyp(&["on", "doit", "pousser"], 0));
        assert_eq!(r.stable_len, 2);
    }

    #[test]
    fn last_word_is_held_back() {
        let mut s = Stabilizer::new(StabilityPolicy::Union);
        s.update(&hyp(&["on", "doit", "pousser"], 0));
        // Same words again: "pousser" is still the tail, not committed.
        assert_eq!(s.update(&hyp(&["on", "doit", "pousser"], 1)).stable_len, 2);
        let r = s.update(&hyp(&["on", "doit", "push", "la"], 2));
        assert_eq!(texts(&r), ["on", "doit", "push", "la"]);
    }

    #[test]
    fn union_trusts_engine_stability() {
        let mut s = Stabilizer::new(StabilityPolicy::Union);
        assert_eq!(s.update(&hyp(&["on", "doit", "push"], 2)).stable_len, 2);
    }

    #[test]
    fn intersection_needs_both() {
        let mut s = Stabilizer::new(StabilityPolicy::Intersection);
        assert_eq!(s.update(&hyp(&["on", "doit", "push"], 2)).stable_len, 0);
        let r = s.update(&hyp(&["on", "doit", "push", "la"], 1));
        assert_eq!(r.stable_len, 1);
        let r = s.update(&hyp(&["on", "doit", "push", "la", "feature"], 4));
        assert_eq!(r.stable_len, 4);
    }

    #[test]
    fn committed_words_never_change() {
        let mut s = Stabilizer::new(StabilityPolicy::Union);
        s.update(&hyp(&["rendez-vous", "lundi"], 2));
        // The engine now rewrites "lundi": the committed prefix wins.
        let r = s.update(&hyp(&["rendez-vous", "mardi", "non"], 0));
        assert_eq!(texts(&r), ["rendez-vous", "lundi", "non"]);
        assert!(r.stable_len >= 2);
    }
}
