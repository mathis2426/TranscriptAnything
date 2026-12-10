//! A small document model (headings, paragraphs, lists) and its Notion
//! JSON, within the API size limits.

use serde_json::{Value, json};

/// Maximum characters of one rich text object (`text.content`).
pub const MAX_TEXT_CHARS: usize = 2000;
/// Maximum elements of any array (block children, rich text items).
pub const MAX_ARRAY: usize = 100;
/// Maximum characters of a URL.
pub const MAX_URL_CHARS: usize = 2000;

/// A run of text, optionally a link.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Span {
    pub text: String,
    pub link: Option<String>,
    pub bold: bool,
    pub italic: bool,
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn bold(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            bold: true,
            ..Self::default()
        }
    }

    pub fn italic(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            italic: true,
            ..Self::default()
        }
    }

    pub fn link(text: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            link: Some(url.into()),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading1(Vec<Span>),
    Heading2(Vec<Span>),
    Heading3(Vec<Span>),
    Paragraph(Vec<Span>),
    Bullet {
        spans: Vec<Span>,
        children: Vec<Block>,
    },
    Numbered {
        spans: Vec<Span>,
        children: Vec<Block>,
    },
    Divider,
    /// Highlighted text with an emoji (`color`: a Notion color such as
    /// `yellow_background`).
    Callout {
        spans: Vec<Span>,
        emoji: String,
        color: String,
    },
    /// Collapsed block whose children show on click.
    Toggle {
        spans: Vec<Span>,
        children: Vec<Block>,
    },
    /// Checkbox item.
    ToDo {
        spans: Vec<Span>,
        checked: bool,
    },
    /// An image: a local file to upload first ([`ImageSource::File`]),
    /// or a file already uploaded.
    Image {
        source: ImageSource,
        caption: Vec<Span>,
    },
}

/// Where the bytes of an image come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageSource {
    /// A local file, uploaded by [`crate::Client::export`].
    File(std::path::PathBuf),
    /// The id of a File Upload object.
    Uploaded(String),
}

impl Block {
    pub fn bullet(spans: Vec<Span>) -> Self {
        Block::Bullet {
            spans,
            children: Vec::new(),
        }
    }

    /// Notion JSON of the block. Children deeper than one level are
    /// dropped (the API accepts two levels of nesting per request, and
    /// the top level already counts as one).
    pub fn to_json(&self) -> Value {
        self.json_at(0)
    }

    fn json_at(&self, depth: usize) -> Value {
        let text = |kind: &str, spans: &[Span]| json!({ "object": "block", "type": kind, kind: { "rich_text": rich_text(spans) } });
        let list = |kind: &str, spans: &[Span], children: &[Block]| {
            let mut body = json!({ "rich_text": rich_text(spans) });
            if depth == 0 && !children.is_empty() {
                body["children"] = Value::Array(
                    children
                        .iter()
                        .take(MAX_ARRAY)
                        .map(|c| c.json_at(depth + 1))
                        .collect(),
                );
            }
            json!({ "object": "block", "type": kind, kind: body })
        };
        match self {
            Block::Heading1(s) => text("heading_1", s),
            Block::Heading2(s) => text("heading_2", s),
            Block::Heading3(s) => text("heading_3", s),
            Block::Paragraph(s) => text("paragraph", s),
            Block::Bullet { spans, children } => list("bulleted_list_item", spans, children),
            Block::Numbered { spans, children } => list("numbered_list_item", spans, children),
            Block::Divider => json!({ "object": "block", "type": "divider", "divider": {} }),
            Block::Callout {
                spans,
                emoji,
                color,
            } => json!({ "object": "block", "type": "callout", "callout": {
                "rich_text": rich_text(spans),
                "icon": { "type": "emoji", "emoji": emoji },
                "color": color,
            } }),
            Block::Toggle { spans, children } => list("toggle", spans, children),
            Block::ToDo { spans, checked } => {
                json!({ "object": "block", "type": "to_do", "to_do": {
                "rich_text": rich_text(spans),
                "checked": checked,
            } })
            }
            Block::Image { source, caption } => match source {
                ImageSource::Uploaded(id) => json!({ "object": "block", "type": "image", "image": {
                    "type": "file_upload",
                    "file_upload": { "id": id },
                    "caption": rich_text(caption),
                } }),
                // Not uploaded (no file, upload refused): its caption only.
                ImageSource::File(_) => {
                    let mut spans = caption.clone();
                    for s in &mut spans {
                        s.italic = true;
                    }
                    text("paragraph", &spans)
                }
            },
        }
    }
}

/// Spans of a text where `**word**` is bold (the course sheet's keywords).
pub fn spans_of(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    for (i, part) in text.split("**").enumerate() {
        if part.is_empty() {
            continue;
        }
        // An odd number of `**`: the last part stays plain.
        let bold = i % 2 == 1 && text.split("**").count() > i + 1;
        out.push(if bold {
            Span::bold(part)
        } else {
            Span::plain(part)
        });
    }
    out
}

/// A document to send: the page title and its blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub title: String,
    pub blocks: Vec<Block>,
}

/// Rich text items of spans: long texts are split into pieces of at most
/// [`MAX_TEXT_CHARS`], and the array is capped at [`MAX_ARRAY`] items (the
/// last one ends with `…` when something was cut).
pub fn rich_text(spans: &[Span]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut truncated = false;
    'spans: for span in spans {
        let link = span
            .link
            .as_deref()
            .filter(|u| u.chars().count() <= MAX_URL_CHARS && is_web_url(u));
        for piece in split_chars(&span.text, MAX_TEXT_CHARS) {
            if out.len() == MAX_ARRAY {
                truncated = true;
                break 'spans;
            }
            let mut text = json!({ "content": piece });
            if let Some(url) = link {
                text["link"] = json!({ "url": url });
            }
            let mut item = json!({ "type": "text", "text": text });
            if span.bold || span.italic {
                item["annotations"] = json!({ "bold": span.bold, "italic": span.italic });
            }
            out.push(item);
        }
    }
    if truncated && let Some(last) = out.last_mut() {
        let content = last["text"]["content"].as_str().unwrap_or_default();
        let mut kept: String = content.chars().take(MAX_TEXT_CHARS - 1).collect();
        kept.push('…');
        last["text"]["content"] = Value::String(kept);
    }
    out
}

fn is_web_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// Pieces of at most `max` characters (never splits a character).
pub fn split_chars(text: &str, max: usize) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = text.chars().collect();
    chars.chunks(max).map(|c| c.iter().collect()).collect()
}
