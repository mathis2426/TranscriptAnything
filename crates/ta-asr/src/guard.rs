//! Anti-drift guard (doc 06 §2.1).
//!
//! Some engines (Parakeet v3, Whisper in auto mode) silently drift to English
//! (they *translate*) on spontaneous French mixed with English. The guard
//! looks at one engine output and decides whether the segment must be
//! decoded again with a locked or bilingual engine:
//! - average confidence below a threshold (≈ 0.93);
//! - language detected by the engine not expected by the profile;
//! - most of the words in a language the profile does not expect, using the
//!   per-word `lang` of the engine, or a small lexical heuristic
//!   ([`guess_word_lang`]) when the engine reports none.
//!
//! Isolated English jargon in a French sentence ("on doit push la feature")
//! is normal and must not trigger: only a *majority* of unexpected words does.

use serde::{Deserialize, Serialize};
use ta_core::asr::AsrOutput;
use ta_core::lang::{Lang, LanguageProfile};
use ta_core::transcript::Word;

use crate::words::mean_word_confidence;

/// Thresholds of the guard. Defaults from doc 06 §2.1, to be tuned on the
/// S1 corpus (`dev` split).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DriftGuardConfig {
    /// Below this average confidence the segment is re-decoded.
    pub min_avg_confidence: f32,
    /// Share of classified words in an unexpected language that means drift.
    pub max_unexpected_share: f32,
    /// Minimum number of classified words before the share is trusted.
    pub min_classified_words: usize,
}

impl Default for DriftGuardConfig {
    fn default() -> Self {
        Self {
            min_avg_confidence: 0.93,
            max_unexpected_share: 0.5,
            min_classified_words: 3,
        }
    }
}

/// Why a segment is suspicious.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DriftReason {
    LowConfidence {
        avg: f32,
        threshold: f32,
    },
    /// The engine-level language detection is not expected by the profile.
    UnexpectedLanguage {
        detected: Lang,
    },
    /// Most words are in a language the profile does not expect.
    UnexpectedWords {
        lang: Lang,
        share: f32,
        classified: usize,
        /// Whether the word languages come from the engine (`false`: lexical
        /// heuristic of this module).
        from_engine: bool,
    },
}

/// Decision of the guard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum GuardDecision {
    Accept,
    Redecode {
        reasons: Vec<DriftReason>,
        /// Language to lock the second engine to, when the profile has one.
        lock: Option<Lang>,
    },
}

impl GuardDecision {
    pub fn needs_redecode(&self) -> bool {
        matches!(self, GuardDecision::Redecode { .. })
    }
}

/// The language a monolingual profile expects (lock of the re-decode).
pub fn profile_lock(profile: &LanguageProfile) -> Option<Lang> {
    match profile {
        LanguageProfile::French => Some(Lang::Fr),
        LanguageProfile::English => Some(Lang::En),
        LanguageProfile::Other { lang: Some(code) } => Some(lang_from_code(code)),
        LanguageProfile::FrEnMixed | LanguageProfile::Other { lang: None } => None,
    }
}

/// Parses an ISO 639-1 code (case-insensitive, region suffix ignored:
/// `fr-FR` → `fr`).
pub fn lang_from_code(code: &str) -> Lang {
    let base = code
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match base.as_str() {
        "fr" | "french" => Lang::Fr,
        "en" | "english" => Lang::En,
        _ => Lang::Other(base),
    }
}

/// Applies the guard to one engine output.
pub fn check(
    output: &AsrOutput,
    profile: &LanguageProfile,
    cfg: &DriftGuardConfig,
) -> GuardDecision {
    let mut reasons = Vec::new();

    if let Some(avg) = output
        .avg_confidence
        .or_else(|| mean_word_confidence(&output.words))
        && avg < cfg.min_avg_confidence
    {
        reasons.push(DriftReason::LowConfidence {
            avg,
            threshold: cfg.min_avg_confidence,
        });
    }

    if let Some(detected) = &output.detected_lang
        && !profile.expects(detected)
    {
        reasons.push(DriftReason::UnexpectedLanguage {
            detected: detected.clone(),
        });
    }

    if let Some(r) = unexpected_words(&output.words, profile, cfg) {
        reasons.push(r);
    }

    if reasons.is_empty() {
        GuardDecision::Accept
    } else {
        GuardDecision::Redecode {
            reasons,
            lock: profile_lock(profile),
        }
    }
}

fn unexpected_words(
    words: &[Word],
    profile: &LanguageProfile,
    cfg: &DriftGuardConfig,
) -> Option<DriftReason> {
    let from_engine = words.iter().any(|w| w.lang.is_some());
    let langs: Vec<Lang> = if from_engine {
        words.iter().filter_map(|w| w.lang.clone()).collect()
    } else {
        words
            .iter()
            .filter_map(|w| guess_word_lang(&w.text))
            .collect()
    };
    if langs.len() < cfg.min_classified_words {
        return None;
    }
    // Most frequent unexpected language.
    let mut counts: Vec<(Lang, usize)> = Vec::new();
    for l in langs.iter().filter(|l| !profile.expects(l)) {
        match counts.iter_mut().find(|(x, _)| x == l) {
            Some((_, n)) => *n += 1,
            None => counts.push((l.clone(), 1)),
        }
    }
    let (lang, n) = counts.into_iter().max_by_key(|(_, n)| *n)?;
    let share = n as f32 / langs.len() as f32;
    (share > cfg.max_unexpected_share || (share >= cfg.max_unexpected_share && n == langs.len()))
        .then_some(DriftReason::UnexpectedWords {
            lang,
            share,
            classified: langs.len(),
            from_engine,
        })
}

/// Frequent French words that are not English words.
const FR_WORDS: &[&str] = &[
    "le",
    "la",
    "les",
    "un",
    "une",
    "des",
    "du",
    "de",
    "et",
    "est",
    "sont",
    "pas",
    "ne",
    "je",
    "tu",
    "il",
    "elle",
    "nous",
    "vous",
    "ils",
    "elles",
    "que",
    "qui",
    "quoi",
    "pour",
    "avec",
    "dans",
    "sur",
    "mais",
    "ou",
    "donc",
    "ce",
    "cette",
    "ces",
    "mon",
    "ma",
    "mes",
    "ta",
    "tes",
    "sa",
    "ses",
    "notre",
    "nos",
    "votre",
    "vos",
    "leur",
    "leurs",
    "au",
    "aux",
    "y",
    "en",
    "très",
    "aussi",
    "alors",
    "bien",
    "faire",
    "fait",
    "être",
    "avoir",
    "été",
    "avait",
    "était",
    "suis",
    "sommes",
    "êtes",
    "ai",
    "avons",
    "avez",
    "ont",
    "va",
    "vais",
    "allons",
    "allez",
    "vont",
    "peut",
    "peux",
    "doit",
    "dois",
    "faut",
    "comme",
    "quand",
    "parce",
    "oui",
    "non",
    "merci",
    "bonjour",
    "ça",
    "cela",
    "ici",
    "là",
    "tout",
    "tous",
    "toute",
    "toutes",
    "rien",
    "chose",
    "après",
    "avant",
    "depuis",
    "encore",
    "toujours",
    "jamais",
    "moi",
    "toi",
    "lui",
    "eux",
    "puis",
    "enfin",
    "voilà",
    "aujourd'hui",
    "demain",
    "hier",
    "semaine",
    "réunion",
    "projet",
    "équipe",
    "est-ce",
    "c'est",
    "j'ai",
    "qu'il",
    "n'est",
    "d'accord",
    "l'équipe",
    "euh",
    "ben",
    "bah",
    "beaucoup",
    "peu",
    "trop",
    "plutôt",
    "vraiment",
    "maintenant",
];

/// Frequent English words that are not French words.
const EN_WORDS: &[&str] = &[
    "the",
    "and",
    "is",
    "are",
    "was",
    "were",
    "be",
    "been",
    "not",
    "i",
    "you",
    "he",
    "she",
    "we",
    "they",
    "it",
    "that",
    "this",
    "these",
    "those",
    "what",
    "who",
    "which",
    "for",
    "with",
    "in",
    "at",
    "of",
    "to",
    "from",
    "but",
    "or",
    "so",
    "because",
    "my",
    "your",
    "his",
    "her",
    "our",
    "their",
    "its",
    "have",
    "has",
    "had",
    "do",
    "does",
    "did",
    "will",
    "would",
    "should",
    "could",
    "can",
    "must",
    "very",
    "also",
    "then",
    "well",
    "make",
    "made",
    "going",
    "go",
    "get",
    "got",
    "when",
    "yes",
    "no",
    "thanks",
    "thank",
    "hello",
    "here",
    "there",
    "all",
    "nothing",
    "thing",
    "after",
    "before",
    "since",
    "again",
    "always",
    "never",
    "him",
    "them",
    "us",
    "now",
    "today",
    "tomorrow",
    "yesterday",
    "week",
    "meeting",
    "team",
    "it's",
    "i'm",
    "don't",
    "doesn't",
    "can't",
    "we're",
    "they're",
    "that's",
    "let's",
    "about",
    "just",
    "like",
    "really",
    "think",
    "know",
    "want",
    "need",
    "um",
    "uh",
    "much",
    "many",
    "too",
];

/// Lexical language guess of one word: `Some(Fr)`, `Some(En)` or `None`
/// (unknown or ambiguous). An indicator for the guard, not a LID model:
/// only frequent function words, elisions, contractions and French accents.
pub fn guess_word_lang(word: &str) -> Option<Lang> {
    let w: String = word
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’')
        .replace('’', "'")
        .to_lowercase();
    if w.is_empty() || !w.chars().any(char::is_alphabetic) {
        return None;
    }
    let fr = FR_WORDS.contains(&w.as_str());
    let en = EN_WORDS.contains(&w.as_str());
    match (fr, en) {
        (true, false) => return Some(Lang::Fr),
        (false, true) => return Some(Lang::En),
        (true, true) => return None,
        (false, false) => {}
    }
    const ELISIONS: &[&str] = &["l'", "d'", "j'", "qu'", "n'", "s'", "c'", "m'", "t'"];
    if ELISIONS.iter().any(|e| w.starts_with(e)) {
        return Some(Lang::Fr);
    }
    const CONTRACTIONS: &[&str] = &["'s", "n't", "'ll", "'re", "'ve", "'d", "'m"];
    if CONTRACTIONS.iter().any(|c| w.ends_with(c)) {
        return Some(Lang::En);
    }
    if w.chars().any(|c| "éèêëàâîïôûùüçœæ".contains(c)) {
        return Some(Lang::Fr);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::text_to_words;

    fn output(text: &str, conf: Option<f32>) -> AsrOutput {
        let mut words = text_to_words(text, 0.0, 3.0);
        for w in &mut words {
            w.confidence = conf;
        }
        AsrOutput {
            words,
            detected_lang: None,
            avg_confidence: None,
        }
    }

    #[test]
    fn french_with_jargon_is_accepted() {
        let out = output("on doit push la feature avant la deadline", Some(0.97));
        let d = check(&out, &LanguageProfile::French, &DriftGuardConfig::default());
        assert_eq!(d, GuardDecision::Accept);
    }

    #[test]
    fn translation_to_english_is_redecoded() {
        // Parakeet drift: "on doit pousser la fonctionnalité avant la date limite"
        // came out translated.
        let out = output(
            "we have to push the feature before the deadline",
            Some(0.98),
        );
        let d = check(&out, &LanguageProfile::French, &DriftGuardConfig::default());
        match d {
            GuardDecision::Redecode { reasons, lock } => {
                assert_eq!(lock, Some(Lang::Fr));
                assert!(matches!(
                    &reasons[..],
                    [DriftReason::UnexpectedWords {
                        lang: Lang::En,
                        from_engine: false,
                        ..
                    }]
                ));
            }
            GuardDecision::Accept => panic!("drift not detected"),
        }
        // The same words are fine in the mixed profile.
        let d = check(
            &out,
            &LanguageProfile::FrEnMixed,
            &DriftGuardConfig::default(),
        );
        assert_eq!(d, GuardDecision::Accept);
    }

    #[test]
    fn low_confidence_is_redecoded() {
        let out = output("bonjour à tous", Some(0.80));
        let d = check(&out, &LanguageProfile::French, &DriftGuardConfig::default());
        assert!(matches!(
            d,
            GuardDecision::Redecode { ref reasons, .. }
                if matches!(reasons[0], DriftReason::LowConfidence { avg, .. } if (avg - 0.8).abs() < 1e-6)
        ));
        // The output-level confidence wins over the word confidences.
        let mut out = out;
        out.avg_confidence = Some(0.95);
        assert!(
            !check(&out, &LanguageProfile::French, &DriftGuardConfig::default()).needs_redecode()
        );
    }

    #[test]
    fn engine_language_is_used() {
        let mut out = output("ok", None);
        out.detected_lang = Some(Lang::En);
        let d = check(&out, &LanguageProfile::French, &DriftGuardConfig::default());
        assert!(matches!(
            d,
            GuardDecision::Redecode { ref reasons, .. }
                if reasons == &[DriftReason::UnexpectedLanguage { detected: Lang::En }]
        ));
        // Engine word tags take precedence over the heuristic.
        let mut out = output("le la les des", None);
        for w in &mut out.words {
            w.lang = Some(Lang::Other("de".into()));
        }
        let d = check(
            &out,
            &LanguageProfile::FrEnMixed,
            &DriftGuardConfig::default(),
        );
        assert!(matches!(
            d,
            GuardDecision::Redecode { ref reasons, lock: None }
                if matches!(&reasons[0], DriftReason::UnexpectedWords { from_engine: true, .. })
        ));
    }

    #[test]
    fn short_or_unknown_segments_are_accepted() {
        let out = output("the deadline", None);
        let d = check(&out, &LanguageProfile::French, &DriftGuardConfig::default());
        assert_eq!(d, GuardDecision::Accept, "too few classified words");
        assert_eq!(
            check(
                &AsrOutput::default(),
                &LanguageProfile::French,
                &DriftGuardConfig::default()
            ),
            GuardDecision::Accept
        );
    }

    #[test]
    fn lexical_guess() {
        assert_eq!(guess_word_lang("C'est"), Some(Lang::Fr));
        assert_eq!(guess_word_lang("l'équipe,"), Some(Lang::Fr));
        assert_eq!(guess_word_lang("don’t"), Some(Lang::En));
        assert_eq!(guess_word_lang("wouldn't"), Some(Lang::En));
        assert_eq!(guess_word_lang("réunions"), Some(Lang::Fr));
        assert_eq!(guess_word_lang("feature"), None);
        assert_eq!(guess_word_lang("42"), None);
        assert_eq!(lang_from_code("fr-FR"), Lang::Fr);
        assert_eq!(lang_from_code("DE"), Lang::Other("de".into()));
        assert_eq!(profile_lock(&LanguageProfile::FrEnMixed), None);
    }
}
