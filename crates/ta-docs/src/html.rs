//! Readable text of a web page, without any dependency: a lenient tag
//! scanner and a few « reader mode » heuristics.
//!
//! * Scripts, styles, navigation, headers, footers, side bars, forms and
//!   hidden templates are dropped with their content.
//! * When the page has an `<article>` (else a `<main>`), only its content is
//!   kept.
//! * Headings (`h1`–`h6`) start the sections (anchors); short loose lines
//!   (menus, buttons, « Partager ») are dropped, list items are kept.

use crate::{DocKind, ExtractedDocument, Sections, collapse_spaces};

/// Elements dropped with everything inside them.
const SKIPPED: &[&str] = &[
    "script", "style", "noscript", "template", "svg", "nav", "header", "footer", "aside", "form",
    "button", "select", "iframe", "canvas", "head", "figure",
];

/// Elements that end a line of text.
const BLOCKS: &[&str] = &[
    "p",
    "div",
    "section",
    "article",
    "main",
    "br",
    "li",
    "ul",
    "ol",
    "tr",
    "table",
    "blockquote",
    "pre",
    "dd",
    "dt",
    "hr",
    "td",
    "th",
];

/// A loose line shorter than this is navigation rather than content.
const MIN_LINE_CHARS: usize = 40;
/// A list item shorter than this is a menu entry.
const MIN_ITEM_CHARS: usize = 15;

#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Heading(String),
    Item(String),
    Line(String),
}

struct Tag<'a> {
    name: String,
    closing: bool,
    self_closing: bool,
    raw: &'a str,
}

/// Parses the tag starting at `html[start] == '<'`; returns it and the
/// index after `>`.
fn parse_tag(html: &str, start: usize) -> Option<(Tag<'_>, usize)> {
    let rest = &html[start + 1..];
    let end = rest.find('>')?;
    let raw = &rest[..end];
    let closing = raw.starts_with('/');
    let body = raw.trim_start_matches('/');
    let name: String = body
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    if name.is_empty() {
        return None;
    }
    Some((
        Tag {
            name,
            closing,
            self_closing: raw.ends_with('/'),
            raw,
        },
        start + 1 + end + 1,
    ))
}

/// Value of `attr="…"` in a raw tag.
fn attribute(raw: &str, attr: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(attr) {
        let at = from + i;
        from = at + attr.len();
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let after = lower[from..].trim_start();
        if !before_ok || !after.starts_with('=') {
            continue;
        }
        let value_start = raw.len() - after.len() + 1;
        let value = raw[value_start..].trim_start();
        let quote = value.chars().next()?;
        return if quote == '"' || quote == '\'' {
            value[1..].split(quote).next().map(decode_entities)
        } else {
            value.split_whitespace().next().map(decode_entities)
        };
    }
    None
}

/// Decodes the common named entities and every numeric one.
pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let end = after.find(';').filter(|&e| {
            e <= 10
                && after[..e]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '#')
        });
        let decoded = end.and_then(|e| {
            let name = &after[..e];
            let c = if let Some(num) = name.strip_prefix('#') {
                match num.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok().and_then(char::from_u32),
                    None => num.parse().ok().and_then(char::from_u32),
                }
            } else {
                Some(match name {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "quot" => '"',
                    "apos" => '\'',
                    "nbsp" => ' ',
                    "eacute" => 'é',
                    "egrave" => 'è',
                    "ecirc" => 'ê',
                    "agrave" => 'à',
                    "acirc" => 'â',
                    "ccedil" => 'ç',
                    "ocirc" => 'ô',
                    "ucirc" => 'û',
                    "ugrave" => 'ù',
                    "icirc" => 'î',
                    "iuml" => 'ï',
                    "euml" => 'ë',
                    "Eacute" => 'É',
                    "Agrave" => 'À',
                    "laquo" => '«',
                    "raquo" => '»',
                    "rsquo" => '’',
                    "lsquo" => '‘',
                    "ldquo" => '“',
                    "rdquo" => '”',
                    "hellip" => '…',
                    "mdash" => '—',
                    "ndash" => '–',
                    "oelig" => 'œ',
                    "euro" => '€',
                    "copy" => '©',
                    _ => return None,
                })
            };
            c.map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &after[e + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The part of the page to read: the first `<article>`, else `<main>`,
/// else the `<body>`, else everything.
fn main_region(html: &str) -> &str {
    let lower = html.to_ascii_lowercase();
    for tag in ["article", "main", "body"] {
        if let Some(open) = find_open_tag(&lower, tag) {
            let content_start = lower[open..]
                .find('>')
                .map(|i| open + i + 1)
                .unwrap_or(open);
            let close = lower
                .rfind(&format!("</{tag}"))
                .filter(|&c| c > content_start)
                .unwrap_or(lower.len());
            return &html[content_start..close];
        }
    }
    html
}

fn find_open_tag(lower: &str, tag: &str) -> Option<usize> {
    let needle = format!("<{tag}");
    let mut from = 0;
    while let Some(i) = lower[from..].find(&needle) {
        let at = from + i;
        let next = lower[at + needle.len()..].chars().next();
        if matches!(next, Some('>' | ' ' | '\n' | '\t' | '\r' | '/')) {
            return Some(at);
        }
        from = at + needle.len();
    }
    None
}

/// `<title>` or `og:title` of the page.
fn page_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<meta") {
        let at = from + i;
        if let Some((tag, next)) = parse_tag(html, at) {
            if attribute(tag.raw, "property").as_deref() == Some("og:title")
                && let Some(content) = attribute(tag.raw, "content")
            {
                let t = collapse_spaces(&content);
                if !t.is_empty() {
                    return Some(t);
                }
            }
            from = next;
        } else {
            from = at + 5;
        }
    }
    let open = find_open_tag(&lower, "title")?;
    let start = open + lower[open..].find('>')? + 1;
    let end = start + lower[start..].find("</title")?;
    let title = collapse_spaces(&decode_entities(&html[start..end]));
    (!title.is_empty()).then_some(title)
}

fn pieces(region: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut skip: Option<(String, usize)> = None;
    let mut heading = false;
    let mut item = false;
    let flush = |text: &mut String, heading: bool, item: bool, out: &mut Vec<Piece>| {
        let t = collapse_spaces(&decode_entities(text));
        text.clear();
        if t.is_empty() {
            return;
        }
        out.push(if heading {
            Piece::Heading(t)
        } else if item {
            Piece::Item(t)
        } else {
            Piece::Line(t)
        });
    };
    let mut i = 0;
    let bytes = region.as_bytes();
    while i < region.len() {
        if bytes[i] != b'<' {
            let next = region[i..].find('<').map(|n| i + n).unwrap_or(region.len());
            if skip.is_none() {
                text.push_str(&region[i..next]);
            }
            i = next;
            continue;
        }
        if region[i..].starts_with("<!--") {
            i = region[i..]
                .find("-->")
                .map(|e| i + e + 3)
                .unwrap_or(region.len());
            continue;
        }
        let Some((tag, next)) = parse_tag(region, i) else {
            if skip.is_none() {
                text.push('<');
            }
            i += 1;
            continue;
        };
        i = next;
        if let Some((name, depth)) = &mut skip {
            if tag.name == *name && !tag.self_closing {
                if tag.closing {
                    *depth -= 1;
                    if *depth == 0 {
                        skip = None;
                    }
                } else {
                    *depth += 1;
                }
            }
            continue;
        }
        let name = tag.name.as_str();
        let hidden = attribute(tag.raw, "hidden").is_some()
            || attribute(tag.raw, "aria-hidden").as_deref() == Some("true");
        if !tag.closing && !tag.self_closing && (SKIPPED.contains(&name) || hidden) {
            flush(&mut text, heading, item, &mut out);
            if name == "script" || name == "style" {
                // Raw text: skip straight to the closing tag.
                let lower = region[i..].to_ascii_lowercase();
                i = lower
                    .find(&format!("</{name}"))
                    .map(|e| i + e)
                    .unwrap_or(region.len());
            } else {
                skip = Some((name.to_string(), 1));
            }
            continue;
        }
        let is_heading = matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6");
        if is_heading || BLOCKS.contains(&name) {
            flush(&mut text, heading, item, &mut out);
            heading = is_heading && !tag.closing;
            item = name == "li" && !tag.closing;
        } else if !tag.closing && name == "img" {
            // Images are skipped; their alternative text is not content.
        } else {
            // Inline tags separate words when they come back to back.
            if name == "td" || name == "span" {
                text.push(' ');
            }
        }
    }
    flush(&mut text, heading, item, &mut out);
    out
}

/// Readable text of an HTML page, split under its headings.
pub fn extract_html(html: &str) -> ExtractedDocument {
    let title = page_title(html);
    let mut sections = Sections::default();
    for piece in pieces(main_region(html)) {
        match piece {
            Piece::Heading(h) => sections.heading(h),
            Piece::Item(t) if t.chars().count() >= MIN_ITEM_CHARS => {
                sections.line(&format!("- {t}"));
            }
            Piece::Line(t) if t.chars().count() >= MIN_LINE_CHARS => {
                sections.line(&t);
                sections.line("");
            }
            _ => {}
        }
    }
    let mut chunks = sections.finish();
    // A chunk made of a heading alone says nothing.
    chunks.retain(|c| match &c.anchor {
        Some(ta_core::project::Anchor::Heading { title }) => c.text.trim() != title.trim(),
        _ => true,
    });
    ExtractedDocument {
        title,
        kind: DocKind::Html,
        page_count: None,
        chunks,
    }
}
