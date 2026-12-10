//! Pure parts of the Whisper engine (whisper.cpp, feature `whisper`):
//! language policy, initial prompt, hallucination filter and conversion of
//! byte-level BPE tokens to timed [`Word`]s. Compiled and tested without the
//! runtime.

use ta_core::lang::Lang;
use ta_core::transcript::Word;

/// How Whisper chooses the decoding language of an utterance.
///
/// Whisper writes a single language per decoding window: in automatic mode
/// it may pick an unrelated language on noisy narrow-band audio, and it
/// translates (or drops) speech in another language than the one decoded
/// (doc 06 §1.1 and §2.1, measured on the Bluetooth simulations).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanguagePolicy {
    /// Always this language (monolingual profiles).
    Fixed(&'static str),
    /// Language detection restricted to these languages, most probable
    /// first on ties (mixed French/English profile: `["fr", "en"]`).
    Among(&'static [&'static str]),
    /// Whisper's own detection over its 99 languages.
    Auto,
}

/// Languages of the mixed profile, in tie-break order.
pub const FR_EN: &[&str] = &["fr", "en"];

impl LanguagePolicy {
    /// Policy for an engine locked to `language`, or hinted with `hint`
    /// (`EngineOptions`): a lock wins; a French or English hint means the
    /// mixed French/English profile, whose utterances are decoded in French
    /// or in English only, never in a third language.
    pub fn from_options(language: Option<&Lang>, hint: Option<&Lang>) -> Self {
        match language {
            Some(Lang::Fr) => LanguagePolicy::Fixed("fr"),
            Some(Lang::En) => LanguagePolicy::Fixed("en"),
            Some(Lang::Other(code)) => match whisper_code(code) {
                Some(c) => LanguagePolicy::Fixed(c),
                None => LanguagePolicy::Auto,
            },
            None => match hint {
                Some(Lang::Fr | Lang::En) => LanguagePolicy::Among(FR_EN),
                _ => LanguagePolicy::Auto,
            },
        }
    }
}

/// Whisper codes of a few other languages (the multilingual profile passes
/// ISO 639-1 codes).
fn whisper_code(code: &str) -> Option<&'static str> {
    const CODES: &[&str] = &[
        "de", "es", "it", "pt", "nl", "pl", "ru", "uk", "ja", "zh", "ko", "ar", "tr", "sv", "da",
        "fi", "no", "cs", "ro", "hu", "el", "ca",
    ];
    CODES.iter().copied().find(|c| *c == code)
}

/// Picks the most probable of `allowed` languages. `prob` returns Whisper's
/// probability of a language code (`None`: unknown code). Ties keep the
/// order of `allowed`.
pub fn pick_language(
    allowed: &[&'static str],
    prob: impl Fn(&str) -> Option<f32>,
) -> Option<&'static str> {
    let mut best: Option<(&'static str, f32)> = None;
    for &code in allowed {
        let Some(p) = prob(code) else { continue };
        if best.is_none_or(|(_, bp)| p > bp) {
            best = Some((code, p));
        }
    }
    best.map(|(c, _)| c)
}

/// Longest initial prompt kept, in characters (Whisper's prompt is limited
/// to 224 tokens; long prompts also raise the risk of repetitions).
pub const MAX_PROMPT_CHARS: usize = 600;
/// Previous text kept in the prompt, in characters (its end).
pub const MAX_CONTEXT_CHARS: usize = 300;

/// Initial prompt: the user glossary (names, jargon: Whisper copies their
/// spelling), then the end of the previous text (`context`). `None` when
/// both are empty.
pub fn initial_prompt(glossary: &[String], context: Option<&str>) -> Option<String> {
    let mut terms: Vec<&str> = Vec::new();
    for g in glossary {
        let g = g.trim();
        if !g.is_empty() && !g.contains(['\n', '\r', '\0']) && !terms.contains(&g) {
            terms.push(g);
        }
    }
    let mut prompt = String::new();
    if !terms.is_empty() {
        prompt.push_str(&terms.join(", "));
        prompt.push('.');
    }
    if let Some(ctx) = context.map(|c| c.replace(['\n', '\r', '\0'], " ")) {
        let ctx = ctx.trim();
        if !ctx.is_empty() {
            let tail = tail_chars(ctx, MAX_CONTEXT_CHARS);
            if !prompt.is_empty() {
                prompt.push(' ');
            }
            prompt.push_str(tail.trim_start());
        }
    }
    if prompt.is_empty() {
        return None;
    }
    // Keep the end: the most recent text matters most.
    Some(tail_chars(&prompt, MAX_PROMPT_CHARS).trim().to_owned())
}

/// The last `n` characters of `s`.
fn tail_chars(s: &str, n: usize) -> &str {
    let count = s.chars().count();
    if count <= n {
        return s;
    }
    let skip = count - n;
    let (i, _) = s.char_indices().nth(skip).expect("skip < count");
    &s[i..]
}

/// Phrases Whisper invents on silence or noise (subtitle credits of its
/// training data). A segment containing one is dropped.
const HALLUCINATIONS: &[&str] = &[
    "amara.org",
    "sous-titres réalisés",
    "sous-titrage st'",
    "sous-titrage société radio-canada",
    "sous-titrage fr",
    "sous-titres fait par",
    "transcription by castingwords",
    "subtitles by the amara",
];

/// Phrases only dropped when Whisper itself doubts there is speech.
const WEAK_HALLUCINATIONS: &[&str] = &[
    "merci d'avoir regardé",
    "merci de votre attention",
    "thank you for watching",
    "thanks for watching",
    "abonnez-vous",
];

/// No-speech probability above which [`WEAK_HALLUCINATIONS`] are dropped.
pub const WEAK_NO_SPEECH: f32 = 0.3;

/// Whether a decoded segment is a known hallucination.
pub fn is_hallucination(text: &str, no_speech_prob: f32) -> bool {
    let t = text.to_lowercase().replace('’', "'");
    HALLUCINATIONS.iter().any(|h| t.contains(h))
        || (no_speech_prob > WEAK_NO_SPEECH && WEAK_HALLUCINATIONS.iter().any(|h| t.contains(h)))
}

/// A Whisper text token: raw bytes (one UTF-8 character can be split over
/// two tokens), start and end in seconds relative to the decoded audio,
/// probability.
#[derive(Debug, Clone, PartialEq)]
pub struct ByteToken {
    pub bytes: Vec<u8>,
    pub t0: f64,
    pub t1: f64,
    pub p: f32,
}

/// Groups byte tokens into words: a token starting with a space opens a
/// word. Word times span its tokens (made monotonic), its confidence is the
/// geometric mean of the token probabilities. Times are shifted by `offset`.
pub fn byte_tokens_to_words(tokens: &[ByteToken], offset: f64) -> Vec<Word> {
    struct Acc {
        bytes: Vec<u8>,
        t0: f64,
        t1: f64,
        log_p: f32,
        n: u32,
    }
    let mut groups: Vec<Acc> = Vec::new();
    for tok in tokens {
        let starts = tok.bytes.first().is_some_and(|b| b.is_ascii_whitespace());
        if starts || groups.is_empty() {
            groups.push(Acc {
                bytes: Vec::new(),
                t0: tok.t0,
                t1: tok.t1,
                log_p: 0.0,
                n: 0,
            });
        }
        let acc = groups.last_mut().expect("pushed above");
        acc.bytes.extend_from_slice(&tok.bytes);
        acc.t1 = acc.t1.max(tok.t1);
        acc.log_p += tok.p.clamp(1e-6, 1.0).ln();
        acc.n += 1;
    }
    let mut words: Vec<Word> = Vec::new();
    let mut last_end = 0.0_f64;
    for g in groups {
        let text = String::from_utf8_lossy(&g.bytes).trim().to_owned();
        if text.is_empty() {
            continue;
        }
        let t0 = g.t0.max(last_end);
        let t1 = g.t1.max(t0);
        last_end = t1;
        words.push(Word {
            text,
            t0: t0 + offset,
            t1: t1 + offset,
            confidence: (g.n > 0).then(|| (g.log_p / g.n as f32).exp()),
            lang: None,
        });
    }
    words
}

/// Shortest audio given to Whisper, in samples at 16 kHz: whisper.cpp
/// refuses less than one second, so shorter utterances are padded with
/// silence.
pub const MIN_SAMPLES: usize = 16_000 + 1_600;

/// `samples`, padded with trailing silence up to [`MIN_SAMPLES`].
pub fn padded(samples: &[f32]) -> std::borrow::Cow<'_, [f32]> {
    if samples.len() >= MIN_SAMPLES {
        std::borrow::Cow::Borrowed(samples)
    } else {
        let mut v = samples.to_vec();
        v.resize(MIN_SAMPLES, 0.0);
        std::borrow::Cow::Owned(v)
    }
}

/// Shortest pause (s) that may separate two sentences of an utterance.
pub const MIN_PAUSE_S: f32 = 0.26;
/// Shortest piece (s) worth decoding on its own: shorter ones are merged.
pub const MIN_PIECE_S: f32 = 1.0;

/// Splits an utterance at its inner pauses (energy below the utterance's
/// own floor-to-peak range for [`MIN_PAUSE_S`] or more), for the mixed
/// profile: Whisper decodes a 30 s window in one language, and drops or
/// translates a whole sentence in the other language (doc 06 §2.7).
/// Each piece then gets its own French/English detection. Returns sample
/// ranges covering `samples` end to end; one range when there is no pause.
pub fn split_at_pauses(samples: &[f32], sample_rate: u32) -> Vec<std::ops::Range<usize>> {
    let whole = 0..samples.len();
    let frame = (sample_rate / 50).max(1) as usize; // 20 ms
    let n = samples.len() / frame;
    if n < 3 {
        return vec![whole];
    }
    let db: Vec<f64> = samples
        .chunks_exact(frame)
        .map(|f| {
            let energy = f.iter().map(|&x| f64::from(x) * f64::from(x)).sum::<f64>() / frame as f64;
            10.0 * (energy + 1e-10).log10()
        })
        .collect();
    let mut sorted = db.clone();
    sorted.sort_by(f64::total_cmp);
    let pct = |p: f64| sorted[((p * (n - 1) as f64).round() as usize).min(n - 1)];
    let (floor, peak) = (pct(0.10), pct(0.95));
    let threshold = floor + 0.3 * (peak - floor);
    let speech: Vec<bool> = db.iter().map(|&d| d > threshold).collect();
    let (Some(first), Some(last)) = (
        speech.iter().position(|&s| s),
        speech.iter().rposition(|&s| s),
    ) else {
        return vec![whole];
    };
    let need = (MIN_PAUSE_S * 50.0).round() as usize;
    let mut cuts = Vec::new();
    let mut i = first;
    while i <= last {
        if speech[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i <= last && !speech[i] {
            i += 1;
        }
        if i - start >= need {
            cuts.push((start + i) / 2 * frame);
        }
    }
    let min_piece = (MIN_PIECE_S * sample_rate as f32) as usize;
    let mut pieces: Vec<std::ops::Range<usize>> = Vec::new();
    let bounds: Vec<usize> = std::iter::once(0)
        .chain(cuts)
        .chain(std::iter::once(samples.len()))
        .collect();
    for w in bounds.windows(2) {
        let (a, b) = (w[0], w[1]);
        match pieces.last_mut() {
            Some(prev) if b - a < min_piece || prev.len() < min_piece => prev.end = b,
            _ => pieces.push(a..b),
        }
    }
    pieces
}

/// Merges consecutive pieces of the same language (`None`: not detected)
/// into decoding segments.
pub fn language_runs<L: Copy + PartialEq>(
    pieces: &[std::ops::Range<usize>],
    languages: &[L],
) -> Vec<(std::ops::Range<usize>, L)> {
    let mut runs: Vec<(std::ops::Range<usize>, L)> = Vec::new();
    for (piece, &lang) in pieces.iter().zip(languages) {
        match runs.last_mut() {
            Some((range, last)) if *last == lang && range.end == piece.start => {
                range.end = piece.end;
            }
            _ => runs.push((piece.clone(), lang)),
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_of_one_language_are_decoded_together() {
        let pieces = [0..10, 10..20, 20..30, 30..40];
        assert_eq!(
            language_runs(&pieces, &[Some("fr"); 4]),
            vec![(0..40, Some("fr"))]
        );
        assert_eq!(
            language_runs(&pieces, &[Some("fr"), Some("fr"), Some("en"), Some("fr")]),
            vec![
                (0..20, Some("fr")),
                (20..30, Some("en")),
                (30..40, Some("fr"))
            ]
        );
        assert!(language_runs::<Option<&str>>(&[], &[]).is_empty());
    }

    /// 16 kHz tone bursts (`true`) and near silence (`false`), in seconds.
    fn bursts(parts: &[(bool, f32)]) -> Vec<f32> {
        let mut out = Vec::new();
        for &(loud, secs) in parts {
            let n = (secs * 16_000.0) as usize;
            for k in 0..n {
                let t = k as f32 / 16_000.0;
                let amp = if loud { 0.3 } else { 0.002 };
                out.push(amp * (2.0 * std::f32::consts::PI * 220.0 * t).sin());
            }
        }
        out
    }

    /// The single piece of an utterance that must not be split.
    fn whole(x: &[f32]) -> std::ops::Range<usize> {
        let pieces = split_at_pauses(x, 16_000);
        assert_eq!(pieces.len(), 1, "{pieces:?}");
        pieces[0].clone()
    }

    #[test]
    fn utterances_split_at_sentence_pauses_only() {
        // Two sentences with a 0.5 s pause: two pieces, cut inside the pause.
        let x = bursts(&[
            (false, 0.3),
            (true, 2.0),
            (false, 0.5),
            (true, 2.0),
            (false, 0.3),
        ]);
        let pieces = split_at_pauses(&x, 16_000);
        assert_eq!(pieces.len(), 2, "{pieces:?}");
        assert_eq!(pieces[0].start, 0);
        assert_eq!(pieces[1].end, x.len());
        assert_eq!(pieces[0].end, pieces[1].start);
        let cut = pieces[0].end as f32 / 16_000.0;
        assert!((2.3..=2.8).contains(&cut), "{cut}");
        // A short breath (0.1 s) does not split; edges never do.
        let x = bursts(&[
            (false, 1.0),
            (true, 2.0),
            (false, 0.1),
            (true, 2.0),
            (false, 1.0),
        ]);
        assert_eq!(whole(&x), 0..x.len());
        // A piece shorter than a second joins its neighbour.
        let x = bursts(&[
            (true, 3.0),
            (false, 0.4),
            (true, 0.4),
            (false, 0.4),
            (true, 3.0),
        ]);
        let pieces = split_at_pauses(&x, 16_000);
        assert_eq!(pieces.len(), 2, "{pieces:?}");
        // Silence and tiny inputs: one piece.
        assert_eq!(whole(&[0.0; 16_000]), 0..16_000);
        assert_eq!(whole(&[0.1; 10]), 0..10);
    }

    #[test]
    fn policy_follows_lock_then_hint() {
        assert_eq!(
            LanguagePolicy::from_options(Some(&Lang::Fr), None),
            LanguagePolicy::Fixed("fr")
        );
        assert_eq!(
            LanguagePolicy::from_options(Some(&Lang::En), Some(&Lang::Fr)),
            LanguagePolicy::Fixed("en")
        );
        assert_eq!(
            LanguagePolicy::from_options(None, Some(&Lang::Fr)),
            LanguagePolicy::Among(FR_EN)
        );
        assert_eq!(
            LanguagePolicy::from_options(None, None),
            LanguagePolicy::Auto
        );
        assert_eq!(
            LanguagePolicy::from_options(Some(&Lang::Other("de".into())), None),
            LanguagePolicy::Fixed("de")
        );
        assert_eq!(
            LanguagePolicy::from_options(Some(&Lang::Other("xx".into())), None),
            LanguagePolicy::Auto
        );
    }

    #[test]
    fn restricted_detection_ignores_other_languages() {
        // Whisper would pick Chinese; only French and English compete.
        let probs = |c: &str| match c {
            "zh" => Some(0.6),
            "fr" => Some(0.15),
            "en" => Some(0.25),
            _ => None,
        };
        assert_eq!(pick_language(FR_EN, probs), Some("en"));
        assert_eq!(
            pick_language(FR_EN, |c| (c == "fr" || c == "en").then_some(0.1)),
            Some("fr"),
            "ties keep French"
        );
        assert_eq!(pick_language(FR_EN, |_| None), None);
    }

    #[test]
    fn prompt_has_glossary_then_recent_context() {
        assert_eq!(initial_prompt(&[], None), None);
        assert_eq!(initial_prompt(&[" ".into()], Some("  ")), None);
        let g = vec!["Kubernetes".into(), " Anaïs ".into(), "Kubernetes".into()];
        assert_eq!(
            initial_prompt(&g, None).as_deref(),
            Some("Kubernetes, Anaïs.")
        );
        assert_eq!(
            initial_prompt(&g, Some("On a fini.\nEnsuite")).as_deref(),
            Some("Kubernetes, Anaïs. On a fini. Ensuite")
        );
        let long = "é".repeat(2000);
        let p = initial_prompt(&g, Some(&long)).unwrap();
        assert_eq!(
            p.chars().count(),
            "Kubernetes, Anaïs. ".chars().count() + MAX_CONTEXT_CHARS
        );
        let many: Vec<String> = (0..200).map(|i| format!("terme{i}")).collect();
        let p = initial_prompt(&many, Some("fin")).unwrap();
        assert!(
            p.chars().count() <= MAX_PROMPT_CHARS && p.ends_with("fin"),
            "{p}"
        );
    }

    #[test]
    fn subtitle_credits_are_dropped() {
        assert!(is_hallucination(
            " Sous-titres réalisés par la communauté d'Amara.org",
            0.0
        ));
        assert!(!is_hallucination(" Merci d'avoir regardé la démo.", 0.05));
        assert!(is_hallucination(" Merci d’avoir regardé !", 0.6));
        assert!(!is_hallucination(" Je t'envoie le lien.", 0.9));
    }

    fn tok(s: &[u8], t0: f64, t1: f64, p: f32) -> ByteToken {
        ByteToken {
            bytes: s.to_vec(),
            t0,
            t1,
            p,
        }
    }

    #[test]
    fn split_utf8_characters_are_rebuilt() {
        // « réunion » where « é » (C3 A9) is split over two tokens.
        let toks = [
            tok(b" r", 0.0, 0.1, 0.9),
            tok(&[0xC3], 0.1, 0.12, 0.9),
            tok(&[0xA9, b'u'], 0.12, 0.3, 0.9),
            tok(b"nion", 0.3, 0.5, 0.8),
            tok(b" call", 0.6, 0.9, 0.5),
            tok(b".", 0.9, 0.9, 0.99),
        ];
        let w = byte_tokens_to_words(&toks, 10.0);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].text, "réunion");
        assert_eq!((w[0].t0, w[0].t1), (10.0, 10.5));
        assert_eq!(w[1].text, "call.");
        assert!((w[1].t0 - 10.6).abs() < 1e-9 && (w[1].t1 - 10.9).abs() < 1e-9);
        let c = w[1].confidence.unwrap();
        assert!((c - (0.5f32 * 0.99).sqrt()).abs() < 1e-4, "{c}");
    }

    #[test]
    fn word_times_never_go_backwards() {
        let toks = [
            tok(b" a", 1.0, 1.2, 1.0),
            tok(b" b", 0.5, 0.6, 1.0),
            tok(b" ", 2.0, 2.0, 1.0),
        ];
        let w = byte_tokens_to_words(&toks, 0.0);
        assert_eq!(w.len(), 2);
        assert!(w[1].t0 >= w[0].t1 && w[1].t1 >= w[1].t0);
    }

    #[test]
    fn short_audio_is_padded() {
        assert_eq!(padded(&[0.1; 100]).len(), MIN_SAMPLES);
        assert_eq!(padded(&vec![0.1; 40_000]).len(), 40_000);
    }
}
