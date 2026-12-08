//! Parsing of the JSON results of the sherpa-onnx C API
//! (`SherpaOnnxGet{Offline,Online}StreamResultAsJson`). Pure: compiled and
//! tested without the `sherpa` feature.
//!
//! The JSON is used instead of the typed results of the `sherpa-onnx` crate
//! because only it carries the per-token log-probabilities (`ys_log_probs`
//! offline, `ys_probs` online — both natural logs), which feed the word
//! confidences and the anti-drift guard.

use serde::Deserialize;
use ta_core::Result;
use ta_core::lang::Lang;
use ta_core::transcript::Word;

use crate::guard::lang_from_code;
use crate::words::{Token, mean_prob, text_to_words, tokens_to_words, words_match_text};

/// Fields shared by offline and online results (unknown fields ignored).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SherpaResult {
    pub text: String,
    pub tokens: Vec<String>,
    pub timestamps: Vec<f32>,
    /// TDT durations (offline Parakeet).
    pub durations: Vec<f32>,
    /// Offline token log-probabilities.
    pub ys_log_probs: Vec<f32>,
    /// Online token log-probabilities (named `ys_probs` but natural logs).
    pub ys_probs: Vec<f32>,
    /// Language reported by some offline models (empty when unknown).
    pub lang: String,
}

impl SherpaResult {
    pub fn parse(json: &str) -> Result<Self> {
        Ok(serde_json::from_str(json)?)
    }

    fn log_probs(&self) -> &[f32] {
        if self.ys_log_probs.is_empty() {
            &self.ys_probs
        } else {
            &self.ys_log_probs
        }
    }

    /// Tokens with their timing and log-prob, aligned by index.
    pub fn tokens(&self) -> Vec<Token> {
        let lp = self.log_probs();
        self.tokens
            .iter()
            .enumerate()
            .map(|(i, t)| Token {
                text: t.clone(),
                t0: self.timestamps.get(i).map(|&x| f64::from(x)),
                duration: self.durations.get(i).map(|&x| f64::from(x)),
                log_prob: lp.get(i).copied(),
            })
            .collect()
    }

    /// Mean token probability.
    pub fn avg_confidence(&self) -> Option<f32> {
        mean_prob(&self.tokens())
    }

    /// Language reported by the engine, if any.
    pub fn detected_lang(&self) -> Option<Lang> {
        let l = self
            .lang
            .trim()
            .trim_start_matches("<|")
            .trim_end_matches("|>");
        (!l.is_empty()).then(|| lang_from_code(l))
    }

    /// Timed words. Uses the tokens when they have timestamps and spell the
    /// text; otherwise spreads the text words over `[0, duration]`. Times are
    /// shifted by `offset`.
    pub fn words(&self, duration: f64, offset: f64) -> Vec<Word> {
        let has_times = !self.tokens.is_empty() && self.timestamps.len() >= self.tokens.len();
        if has_times {
            let words = tokens_to_words(&self.tokens(), duration, offset);
            if words_match_text(&words, &self.text) || self.text.trim().is_empty() {
                return words;
            }
        }
        text_to_words(&self.text, offset, offset + duration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Shape copied from sherpa-onnx `OfflineRecognitionResult::AsJsonString`.
    const OFFLINE: &str = r#"{"lang": "", "lang_probs": [], "emotion": "", "event": "", "text": " Bonjour à tous", "timestamps": [0.32, 0.48, 0.96, 1.20], "durations": [0.16, 0.08, 0.24, 0.32], "tokens":["▁Bon", "jour", "▁à", "▁tous"], "ys_log_probs": [-0.010000, -0.020000, -0.300000, -0.050000], "words": []}"#;

    // Shape copied from `OnlineRecognizerResult::AsJsonString`.
    const ONLINE: &str = r#"{ "text": "on doit push", "tokens": ["▁on", "▁doit", "▁pu", "sh"], "timestamps": [0.08, 0.40, 0.88, 0.96], "ys_probs": [-0.1, -0.2, -0.3, -0.4], "lm_probs": [], "context_scores": [], "segment": 0, "words": [], "num_trailing_blanks": 3, "start_time": 0.00, "is_final": false, "is_eof": false}"#;

    #[test]
    fn offline_parakeet_result() {
        let r = SherpaResult::parse(OFFLINE).unwrap();
        let words = r.words(2.0, 5.0);
        let text: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(text, ["Bonjour", "à", "tous"]);
        assert!((words[0].t0 - 5.32).abs() < 1e-6);
        assert!((words[0].t1 - 5.56).abs() < 1e-6, "end from TDT duration");
        assert!((words[2].t1 - 6.52).abs() < 1e-6);
        let c = r.avg_confidence().unwrap();
        let expected =
            ((-0.01f32).exp() + (-0.02f32).exp() + (-0.3f32).exp() + (-0.05f32).exp()) / 4.0;
        assert!((c - expected).abs() < 1e-6);
        assert_eq!(r.detected_lang(), None);
    }

    #[test]
    fn online_result_uses_ys_probs() {
        let r = SherpaResult::parse(ONLINE).unwrap();
        let words = r.words(1.2, 0.0);
        assert_eq!(words.len(), 3);
        assert_eq!(words[2].text, "push");
        let c = words[2].confidence.unwrap();
        assert!((c - (-0.35f32).exp()).abs() < 1e-6);
    }

    #[test]
    fn qwen3_result_without_timestamps() {
        let json = r#"{"lang": "", "text": "On a mergé la PR.", "timestamps": [], "durations": [], "tokens": ["On", " a", " merg", "é", " la", " PR", "."], "ys_log_probs": [], "words": []}"#;
        let r = SherpaResult::parse(json).unwrap();
        let words = r.words(2.0, 1.0);
        assert_eq!(words.len(), 5);
        assert_eq!(words[2].text, "mergé");
        assert_eq!((words[0].t0, words[4].t1), (1.0, 3.0));
        assert_eq!(r.avg_confidence(), None);
    }

    #[test]
    fn language_codes() {
        let r = SherpaResult {
            lang: "<|fr|>".into(),
            ..Default::default()
        };
        assert_eq!(r.detected_lang(), Some(Lang::Fr));
        assert!(SherpaResult::parse("not json").is_err());
    }
}
