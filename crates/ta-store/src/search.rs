//! Full-text query building and snippet highlighting.

use serde::{Deserialize, Serialize};

/// Marks inserted by FTS5 `snippet()` / `highlight()` around a match. Control
/// characters never stored in the indexed text (see [`sanitize`]).
pub(crate) const OPEN: char = '\u{1}';
pub(crate) const CLOSE: char = '\u{2}';

/// A highlighted range of a snippet or title, in characters (Unicode scalar
/// values: what `Array.from(text)` indexes in JavaScript), end exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Highlight {
    pub start: usize,
    pub end: usize,
}

/// Turns what the user typed into a safe FTS5 query: every word becomes a
/// quoted prefix term (`"budg"*`), all terms are required. FTS5 operators
/// (`AND`, `NEAR`, `-`, `:`) typed by the user are taken literally. Returns
/// `None` when nothing searchable is left.
pub fn fts_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| format!("\"{}\"*", w.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

/// Removes the characters used as match marks (and other control characters
/// except tab and newline) from text before it is indexed.
pub(crate) fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// Strips the marks of a `snippet()` / `highlight()` result and returns the
/// plain text with the highlighted ranges.
pub(crate) fn parse_marked(marked: &str) -> (String, Vec<Highlight>) {
    let mut text = String::with_capacity(marked.len());
    let mut highlights = Vec::new();
    let mut chars = 0usize;
    let mut open: Option<usize> = None;
    for c in marked.chars() {
        match c {
            OPEN => open = Some(chars),
            CLOSE => {
                if let Some(start) = open.take()
                    && chars > start
                {
                    highlights.push(Highlight { start, end: chars });
                }
            }
            _ => {
                text.push(c);
                chars += 1;
            }
        }
    }
    (text, highlights)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_quotes_every_term() {
        assert_eq!(
            fts_query("réunion budget").unwrap(),
            r#""réunion"* "budget"*"#
        );
        assert_eq!(fts_query(r#"say "hi""#).unwrap(), r#""say"* """hi"""*"#);
        assert_eq!(
            fts_query("NEAR(a b) -x").unwrap(),
            r#""NEAR(a"* "b)"* "-x"*"#
        );
        assert_eq!(fts_query("  - ; "), None);
        assert_eq!(fts_query(""), None);
    }

    #[test]
    fn marks_become_char_ranges() {
        let (text, h) = parse_marked("…le \u{1}café\u{2} et l'\u{1}été\u{2}");
        assert_eq!(text, "…le café et l'été");
        let chars: Vec<char> = text.chars().collect();
        let first: String = chars[h[0].start..h[0].end].iter().collect();
        let second: String = chars[h[1].start..h[1].end].iter().collect();
        assert_eq!((first.as_str(), second.as_str()), ("café", "été"));
    }

    #[test]
    fn sanitize_drops_marks() {
        assert_eq!(sanitize("a\u{1}b\u{2}c\nd"), "abc\nd");
    }
}
