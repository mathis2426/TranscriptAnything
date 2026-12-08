//! Text normalisation applied right before injection: whitespace, sentence
//! capitalisation and optional French typography.
//!
//! The functions are pure and deliberately conservative: they never touch
//! numbers (`10:30`, `3,5`), URLs (`https://…`) or tokens such as `.NET`.

use serde::{Deserialize, Serialize};

/// No-break space (U+00A0).
pub const NBSP: char = '\u{a0}';
/// Narrow no-break space (U+202F), the French "espace fine insécable".
pub const NNBSP: char = '\u{202f}';

/// French spacing before high punctuation (`? ! ; :`) and inside `« »`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrenchSpacing {
    /// Leave the spacing produced by the recogniser untouched (default: the
    /// text may be English or mixed).
    #[default]
    Off,
    /// U+00A0 before `? ! ; :` and inside `« »`: renders everywhere.
    NoBreakSpace,
    /// Imprimerie nationale: U+202F before `? ! ;` and inside `« »`, U+00A0
    /// before `:`. Some old fonts do not have U+202F.
    Typographic,
}

/// Options of [`normalize`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NormalizeOptions {
    /// Upper-case the first letter of every sentence.
    pub capitalize_sentences: bool,
    pub french_spacing: FrenchSpacing,
}

impl Default for NormalizeOptions {
    fn default() -> Self {
        Self {
            capitalize_sentences: true,
            french_spacing: FrenchSpacing::Off,
        }
    }
}

/// Normalises `text` for injection.
///
/// * runs of whitespace become one space (line breaks are kept), leading and
///   trailing spaces are removed;
/// * the space before `,` `.` `…` `)` `]` is removed when that punctuation
///   ends a word (`bonjour , Paul` → `bonjour, Paul`, but `use .NET` is kept);
/// * the first letter of each sentence is upper-cased when
///   `options.capitalize_sentences` is set; `starts_sentence` tells whether
///   the text begins a sentence (it may continue a previous injection);
/// * French spacing per `options.french_spacing`.
pub fn normalize(text: &str, options: &NormalizeOptions, starts_sentence: bool) -> String {
    let collapsed = collapse_whitespace(text);
    let tightened = remove_space_before_closing(&collapsed);
    let spaced = match options.french_spacing {
        FrenchSpacing::Off => tightened,
        mode => french_spacing(&tightened, mode),
    };
    if options.capitalize_sentences {
        capitalize_sentences(&spaced, starts_sentence)
    } else {
        spaced
    }
}

/// Whether text that ends with `text` leaves the cursor at the start of a new
/// sentence (used to capitalise the next injection).
pub fn ends_sentence(text: &str) -> bool {
    let trimmed = text.trim_end_matches(is_inline_space);
    if trimmed.ends_with('\n') {
        return true;
    }
    let trimmed = trimmed.trim_end_matches(|c: char| is_closing_quote(c) || c.is_whitespace());
    matches!(trimmed.chars().last(), Some('.' | '!' | '?' | '…'))
}

fn is_inline_space(c: char) -> bool {
    c.is_whitespace() && c != '\n'
}

fn is_closing_quote(c: char) -> bool {
    matches!(c, '"' | '»' | '”' | '’' | ')' | NBSP | NNBSP)
}

/// Collapses whitespace runs to one space, keeps line breaks (`\r\n` → `\n`,
/// spaces around a line break are dropped) and trims the ends.
fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for c in text.chars() {
        if c == '\r' {
            continue;
        }
        if c == '\n' {
            // Drop the spaces before the line break.
            pending_space = false;
            out.push('\n');
            continue;
        }
        if c.is_whitespace() && c != NBSP && c != NNBSP {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() && !out.ends_with('\n') {
            out.push(' ');
        }
        pending_space = false;
        out.push(c);
    }
    out.trim_matches(|c: char| c == ' ' || c == '\n')
        .to_string()
}

fn is_word_end(next: Option<char>) -> bool {
    match next {
        None => true,
        Some(c) => c.is_whitespace() || is_punctuation(c),
    }
}

fn is_punctuation(c: char) -> bool {
    matches!(
        c,
        ',' | '.' | '…' | ')' | ']' | '?' | '!' | ';' | ':' | '»' | '"'
    )
}

fn remove_space_before_closing(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        if c == ' '
            && let Some(&next) = chars.get(i + 1)
            && matches!(next, ',' | '.' | '…' | ')' | ']')
            && is_word_end(chars.get(i + 2).copied())
        {
            continue;
        }
        out.push(c);
    }
    out
}

fn french_spacing(text: &str, mode: FrenchSpacing) -> String {
    let space_for = |p: char| match (mode, p) {
        (FrenchSpacing::Typographic, ':') => NBSP,
        (FrenchSpacing::Typographic, _) => NNBSP,
        _ => NBSP,
    };
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 8);
    for (i, &c) in chars.iter().enumerate() {
        let prev = out.chars().last();
        match c {
            '?' | '!' | ';' | ':' | '»' => {
                let next = chars.get(i + 1).copied();
                // `10:30`, `https://`, `a?b`: glued on both sides, not prose.
                let glued_before = prev.is_some_and(|p| !p.is_whitespace());
                let glued_after = next.is_some_and(|n| !n.is_whitespace() && !is_punctuation(n));
                // Only the first sign of a run (`?!`) gets the space.
                let follows_punct = prev.is_some_and(|p| matches!(p, '?' | '!' | ';' | ':'));
                let first_char = out.is_empty();
                if !(glued_before && glued_after) && !follows_punct && !first_char {
                    if prev.is_some_and(|p| p == ' ' || p == NBSP || p == NNBSP) {
                        out.pop();
                    }
                    out.push(space_for(c));
                }
                out.push(c);
            }
            ' ' if prev == Some('«') => out.push(space_for('«')),
            _ => {
                out.push(c);
                if c == '«' && chars.get(i + 1).is_some_and(|n| !n.is_whitespace()) {
                    out.push(space_for('«'));
                }
            }
        }
    }
    out
}

fn capitalize_sentences(text: &str, starts_sentence: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at_start = starts_sentence;
    // A sentence terminator was seen; the next letter after a space starts a
    // new sentence.
    let mut after_terminator = false;
    for c in text.chars() {
        if at_start && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            at_start = false;
            after_terminator = false;
            continue;
        }
        if c.is_alphanumeric() {
            at_start = false;
            after_terminator = false;
        } else if matches!(c, '.' | '!' | '?' | '…') {
            after_terminator = true;
        } else if c == '\n' || (c.is_whitespace() && after_terminator) {
            at_start = true;
        } else if !is_closing_quote(c) && !c.is_whitespace() {
            after_terminator = false;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(french: FrenchSpacing) -> NormalizeOptions {
        NormalizeOptions {
            capitalize_sentences: true,
            french_spacing: french,
        }
    }

    #[test]
    fn collapses_and_trims_whitespace() {
        let o = NormalizeOptions::default();
        assert_eq!(
            normalize("  bonjour   tout\t le monde  ", &o, true),
            "Bonjour tout le monde"
        );
        assert_eq!(
            normalize("ligne un \r\n  ligne deux", &o, true),
            "Ligne un\nLigne deux"
        );
        assert_eq!(normalize("   ", &o, true), "");
    }

    #[test]
    fn removes_space_before_closing_punctuation_only_at_word_end() {
        let o = NormalizeOptions::default();
        assert_eq!(normalize("bonjour , Paul .", &o, true), "Bonjour, Paul.");
        assert_eq!(normalize("we use .NET here", &o, true), "We use .NET here");
        assert_eq!(
            normalize("(voir ci-dessous )", &o, true),
            "(Voir ci-dessous)"
        );
        assert_eq!(normalize("3,5 kg et 1.5 m", &o, true), "3,5 kg et 1.5 m");
    }

    #[test]
    fn capitalizes_sentence_starts() {
        let o = NormalizeOptions::default();
        assert_eq!(
            normalize("ça marche. on y va ! ok? «oui»", &o, true),
            "Ça marche. On y va ! Ok? «Oui»"
        );
        assert_eq!(normalize("éric est là", &o, true), "Éric est là");
        // Continues a previous injection: no capital on the first word.
        assert_eq!(normalize("et puis voilà", &o, false), "et puis voilà");
        // Abbreviation-like dots inside a token do not start a sentence.
        assert_eq!(normalize("voir v1.2 demain", &o, true), "Voir v1.2 demain");
        assert_eq!(
            normalize("fin.\nnouvelle ligne", &o, true),
            "Fin.\nNouvelle ligne"
        );
    }

    #[test]
    fn capitalization_can_be_disabled() {
        let o = NormalizeOptions {
            capitalize_sentences: false,
            ..Default::default()
        };
        assert_eq!(
            normalize("ça marche. on y va", &o, true),
            "ça marche. on y va"
        );
    }

    #[test]
    fn french_spacing_is_off_by_default() {
        let o = NormalizeOptions::default();
        assert_eq!(normalize("deadline: ok?", &o, true), "Deadline: ok?");
        assert_eq!(normalize("ça marche : oui", &o, true), "Ça marche : oui");
    }

    #[test]
    fn french_no_break_space() {
        let o = opts(FrenchSpacing::NoBreakSpace);
        assert_eq!(
            normalize("ça marche: on y va ; déjà testé ?!", &o, true),
            "Ça marche\u{a0}: on y va\u{a0}; déjà testé\u{a0}?!"
        );
        assert_eq!(
            normalize("il a dit «oui»", &o, true),
            "Il a dit «\u{a0}oui\u{a0}»"
        );
        assert_eq!(
            normalize("il a dit « oui »", &o, true),
            "Il a dit «\u{a0}oui\u{a0}»"
        );
    }

    #[test]
    fn french_typographic_spacing() {
        let o = opts(FrenchSpacing::Typographic);
        assert_eq!(
            normalize("ça marche : vraiment ? oui !", &o, true),
            "Ça marche\u{a0}: vraiment\u{202f}? Oui\u{202f}!"
        );
    }

    #[test]
    fn french_spacing_leaves_times_and_urls_alone() {
        let o = opts(FrenchSpacing::NoBreakSpace);
        assert_eq!(normalize("rdv à 10:30", &o, true), "Rdv à 10:30");
        assert_eq!(
            normalize("voir https://x.org/a?b=1 demain", &o, true),
            "Voir https://x.org/a?b=1 demain"
        );
        // Idempotent.
        let once = normalize("ça marche : oui ?", &o, true);
        assert_eq!(normalize(&once, &o, true), once);
    }

    #[test]
    fn detects_sentence_end() {
        assert!(ends_sentence("Fini."));
        assert!(ends_sentence("Vraiment ? "));
        assert!(ends_sentence("Il a dit « oui. »"));
        assert!(ends_sentence("ligne\n"));
        assert!(!ends_sentence("bonjour Paul"));
        assert!(!ends_sentence("bonjour,"));
        assert!(!ends_sentence(""));
    }
}
