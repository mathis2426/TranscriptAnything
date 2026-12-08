//! Conversion of engine outputs (sub-word tokens, timestamps, log-probs) to
//! timed [`Word`]s. Pure functions, shared by every runtime.

use ta_core::lang::Lang;
use ta_core::transcript::Word;

/// A sub-word token as returned by an engine.
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub text: String,
    /// Start time in seconds, relative to the decoded audio.
    pub t0: Option<f64>,
    /// Duration in seconds, when the engine reports it (TDT models).
    pub duration: Option<f64>,
    /// Natural log of the token probability.
    pub log_prob: Option<f32>,
}

/// SentencePiece word-boundary marker.
const SP_SPACE: char = '\u{2581}';
/// GPT-2 byte-level BPE space marker.
const BPE_SPACE: char = '\u{0120}';

/// Whether `token` starts a new word, and its text without the marker.
fn split_marker(token: &str) -> (bool, &str) {
    for marker in [SP_SPACE, BPE_SPACE, ' '] {
        if let Some(rest) = token.strip_prefix(marker) {
            return (true, rest);
        }
    }
    (false, token)
}

/// Tokens that carry no text (special tokens such as `<unk>`, `<|endoftext|>`,
/// language tags `<fr-FR>`), except byte tokens which are handled separately.
fn is_special(token: &str) -> bool {
    token.len() > 2 && token.starts_with('<') && token.ends_with('>') && !is_byte_token(token)
}

fn is_byte_token(token: &str) -> bool {
    token.len() == 6 && token.starts_with("<0x") && token.ends_with('>')
}

/// Mean token probability (`exp(log_prob)`) of the tokens that have one.
pub fn mean_prob(tokens: &[Token]) -> Option<f32> {
    let probs: Vec<f32> = tokens
        .iter()
        .filter_map(|t| t.log_prob)
        .map(f32::exp)
        .collect();
    (!probs.is_empty()).then(|| probs.iter().sum::<f32>() / probs.len() as f32)
}

/// Groups tokens into words. A token opens a new word when it starts with a
/// space marker (`▁`, `Ġ` or a plain space). Word timing comes from the token
/// times: `t1` is the end of the last token (start + duration), else the start
/// of the next word, else `end`. Word confidence is the geometric mean of its
/// token probabilities. All times are shifted by `offset`.
pub fn tokens_to_words(tokens: &[Token], end: f64, offset: f64) -> Vec<Word> {
    struct Acc {
        text: Vec<u8>,
        t0: Option<f64>,
        t_last_end: Option<f64>,
        log_probs: Vec<f32>,
    }
    let mut groups: Vec<Acc> = Vec::new();
    for tok in tokens {
        if is_special(&tok.text) {
            continue;
        }
        let (starts_word, body) = split_marker(&tok.text);
        if starts_word || groups.is_empty() {
            groups.push(Acc {
                text: Vec::new(),
                t0: tok.t0,
                t_last_end: None,
                log_probs: Vec::new(),
            });
        }
        let acc = groups.last_mut().expect("pushed above");
        if is_byte_token(body) {
            if let Ok(b) = u8::from_str_radix(&body[3..5], 16) {
                acc.text.push(b);
            }
        } else {
            acc.text.extend_from_slice(body.as_bytes());
        }
        if acc.t0.is_none() {
            acc.t0 = tok.t0;
        }
        if let (Some(t), Some(d)) = (tok.t0, tok.duration) {
            acc.t_last_end = Some(t + d);
        } else if tok.t0.is_some() {
            acc.t_last_end = None;
        }
        if let Some(lp) = tok.log_prob {
            acc.log_probs.push(lp);
        }
    }
    groups.retain(|g| !String::from_utf8_lossy(&g.text).trim().is_empty());
    let starts: Vec<Option<f64>> = groups.iter().map(|g| g.t0).collect();
    groups
        .into_iter()
        .enumerate()
        .map(|(i, g)| {
            let t0 = g.t0.unwrap_or(0.0);
            let next = starts.get(i + 1).copied().flatten();
            let t1 = g.t_last_end.or(next).unwrap_or(end).max(t0);
            let confidence = (!g.log_probs.is_empty())
                .then(|| (g.log_probs.iter().sum::<f32>() / g.log_probs.len() as f32).exp());
            Word {
                text: String::from_utf8_lossy(&g.text).trim().to_string(),
                t0: t0 + offset,
                t1: t1 + offset,
                confidence,
                lang: None,
            }
        })
        .collect()
}

/// Splits `text` on whitespace and spreads the words evenly over
/// `[t0, t1]` (engines without timestamps, e.g. Qwen3-ASR). Timings are
/// placeholders, to be replaced by a forced aligner later.
pub fn text_to_words(text: &str, t0: f64, t1: f64) -> Vec<Word> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.is_empty() {
        return Vec::new();
    }
    let step = (t1 - t0).max(0.0) / parts.len() as f64;
    parts
        .iter()
        .enumerate()
        .map(|(i, w)| Word::new(*w, t0 + step * i as f64, t0 + step * (i + 1) as f64))
        .collect()
}

/// Whether the words rebuilt from tokens spell the engine text (ignoring
/// spacing). When not, callers fall back to [`text_to_words`].
pub fn words_match_text(words: &[Word], text: &str) -> bool {
    let a: String = words.iter().flat_map(|w| w.text.chars()).collect();
    let b: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    a == b
}

/// Tags every word with `lang` (engines locked to one language).
pub fn tag_lang(words: &mut [Word], lang: &Lang) {
    for w in words {
        w.lang = Some(lang.clone());
    }
}

/// Mean of the word confidences, when at least one word has one.
pub fn mean_word_confidence(words: &[Word]) -> Option<f32> {
    let c: Vec<f32> = words.iter().filter_map(|w| w.confidence).collect();
    (!c.is_empty()).then(|| c.iter().sum::<f32>() / c.len() as f32)
}

/// Number of leading words two hypotheses agree on (LocalAgreement).
pub fn common_prefix(a: &[Word], b: &[Word]) -> usize {
    a.iter()
        .zip(b)
        .take_while(|(x, y)| x.text == y.text)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(text: &str, t0: f64, lp: f32) -> Token {
        Token {
            text: text.into(),
            t0: Some(t0),
            duration: None,
            log_prob: Some(lp),
        }
    }

    #[test]
    fn groups_sentencepiece_tokens() {
        let tokens = vec![
            tok("▁on", 0.0, 0.0),
            tok("▁doit", 0.3, -0.1),
            tok("▁pu", 0.6, -0.2),
            tok("sh", 0.7, -0.4),
            tok("<fr-FR>", 0.8, 0.0),
            tok("▁la", 0.9, 0.0),
        ];
        let words = tokens_to_words(&tokens, 1.2, 10.0);
        let text: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(text, ["on", "doit", "push", "la"]);
        assert_eq!(words[2].t0, 10.6);
        assert_eq!(words[2].t1, 10.9, "ends where the next word starts");
        assert_eq!(words[3].t1, 11.2, "last word ends at `end`");
        let c = words[2].confidence.unwrap();
        assert!(
            (c - (-0.3f32).exp()).abs() < 1e-6,
            "geometric mean, got {c}"
        );
    }

    #[test]
    fn uses_tdt_durations_and_bytes() {
        let tokens = vec![
            Token {
                text: "▁caf".into(),
                t0: Some(1.0),
                duration: Some(0.2),
                log_prob: None,
            },
            Token {
                text: "<0xC3>".into(),
                t0: Some(1.2),
                duration: Some(0.04),
                log_prob: None,
            },
            Token {
                text: "<0xA9>".into(),
                t0: Some(1.24),
                duration: Some(0.08),
                log_prob: None,
            },
            Token {
                text: "Ġok".into(),
                t0: Some(2.0),
                duration: Some(0.3),
                log_prob: None,
            },
        ];
        let words = tokens_to_words(&tokens, 5.0, 0.0);
        assert_eq!(words[0].text, "café");
        assert!((words[0].t1 - 1.32).abs() < 1e-9);
        assert_eq!(words[1].text, "ok");
        assert!((words[1].t1 - 2.3).abs() < 1e-9);
        assert_eq!(words[0].confidence, None);
    }

    #[test]
    fn text_fallback_spreads_words() {
        let words = text_to_words("  bonjour  à tous ", 2.0, 3.5);
        assert_eq!(words.len(), 3);
        assert_eq!(words[1].text, "à");
        assert_eq!((words[1].t0, words[1].t1), (2.5, 3.0));
        assert!(words_match_text(&words, "bonjour à tous"));
        assert!(!words_match_text(&words, "bonjour a tous"));
    }

    #[test]
    fn confidence_helpers() {
        assert_eq!(mean_prob(&[]), None);
        let p = mean_prob(&[tok("a", 0.0, 0.0), tok("b", 0.0, (0.5f32).ln())]).unwrap();
        assert!((p - 0.75).abs() < 1e-6);
        let mut words = text_to_words("a b", 0.0, 1.0);
        assert_eq!(mean_word_confidence(&words), None);
        words[0].confidence = Some(0.5);
        words[1].confidence = Some(1.0);
        assert_eq!(mean_word_confidence(&words), Some(0.75));
        tag_lang(&mut words, &Lang::Fr);
        assert_eq!(words[1].lang, Some(Lang::Fr));
        let other = text_to_words("a c", 0.0, 1.0);
        assert_eq!(common_prefix(&words, &other), 1);
    }
}
