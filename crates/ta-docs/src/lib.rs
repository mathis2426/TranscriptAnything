//! Local text extraction of the documents added to a project: PDF (text
//! layer, page by page), DOCX (paragraphs and headings), plain text and
//! Markdown (headings), and web pages (readable text, see [`html`]).
//!
//! The text is cut into chunks of at most [`CHUNK_CHARS`] characters, each
//! with an [`Anchor`] (page, heading) so that a summary point can cite
//! where it comes from. Nothing here touches the network.

mod docx;
pub mod html;
mod pdf;

use std::path::Path;

use ta_core::project::Anchor;

pub use html::extract_html;

/// Largest chunk, in characters (≈ 1 000 tokens): several fit in the 8 k
/// context of the local summary model.
pub const CHUNK_CHARS: usize = 3_000;

/// Largest file read (a bigger one is refused rather than read in memory).
pub const MAX_FILE_BYTES: u64 = 200 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocKind {
    Pdf,
    Docx,
    Text,
    Markdown,
    Html,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub anchor: Option<Anchor>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtractedDocument {
    /// Title found in the document (metadata, first heading), if any.
    pub title: Option<String>,
    pub kind: DocKind,
    pub page_count: Option<u32>,
    pub chunks: Vec<Chunk>,
}

impl ExtractedDocument {
    pub fn char_count(&self) -> usize {
        self.chunks.iter().map(|c| c.text.chars().count()).sum()
    }
}

/// Why a document could not be read; the messages are shown to the user
/// (French).
#[derive(Debug, thiserror::Error)]
pub enum DocError {
    #[error("ce type de fichier n'est pas pris en charge ({0}) : PDF, DOCX, TXT ou Markdown")]
    Unsupported(String),
    #[error("fichier illisible : {0}")]
    Io(#[from] std::io::Error),
    #[error("fichier trop volumineux (plus de {} Mo)", MAX_FILE_BYTES / 1024 / 1024)]
    TooLarge,
    #[error("PDF illisible : {0}")]
    Pdf(String),
    #[error("ce PDF est protégé par un mot de passe")]
    Encrypted,
    #[error("document Word illisible : {0}")]
    Docx(String),
    #[error(
        "aucun texte trouvé dans ce document (un PDF scanné n'a pas de texte : il faudrait une reconnaissance de caractères)"
    )]
    Empty,
}

pub type Result<T> = std::result::Result<T, DocError>;

/// Document kind from the file extension.
pub fn kind_of(path: &Path) -> Option<DocKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => Some(DocKind::Pdf),
        "docx" => Some(DocKind::Docx),
        "txt" | "text" => Some(DocKind::Text),
        "md" | "markdown" => Some(DocKind::Markdown),
        "html" | "htm" => Some(DocKind::Html),
        _ => None,
    }
}

/// Extensions offered by the file dialog of a project.
pub const DOCUMENT_EXTENSIONS: &[&str] = &["pdf", "docx", "txt", "md", "markdown"];

/// Reads and splits a document file.
pub fn extract_file(path: &Path) -> Result<ExtractedDocument> {
    let kind = kind_of(path).ok_or_else(|| {
        DocError::Unsupported(
            path.extension()
                .map(|e| format!(".{}", e.to_string_lossy()))
                .unwrap_or_else(|| "sans extension".into()),
        )
    })?;
    if std::fs::metadata(path)?.len() > MAX_FILE_BYTES {
        return Err(DocError::TooLarge);
    }
    let bytes = std::fs::read(path)?;
    let mut doc = extract_bytes(kind, &bytes)?;
    if doc.title.is_none() {
        doc.title = path
            .file_stem()
            .map(|s| s.to_string_lossy().trim().to_string())
            .filter(|s| !s.is_empty());
    }
    Ok(doc)
}

/// Splits a document held in memory.
pub fn extract_bytes(kind: DocKind, bytes: &[u8]) -> Result<ExtractedDocument> {
    let doc = match kind {
        // lopdf can panic on malformed files: report it as an unreadable PDF.
        DocKind::Pdf => std::panic::catch_unwind(|| pdf::extract(bytes))
            .map_err(|_| DocError::Pdf("structure du fichier invalide".into()))??,
        DocKind::Docx => docx::extract(bytes)?,
        DocKind::Text | DocKind::Markdown => {
            extract_text(&String::from_utf8_lossy(bytes), kind == DocKind::Markdown)
        }
        DocKind::Html => extract_html(&String::from_utf8_lossy(bytes)),
    };
    if doc.chunks.is_empty() {
        return Err(DocError::Empty);
    }
    Ok(doc)
}

/// Plain text or Markdown: Markdown headings (`#` to `######`) start the
/// sections.
pub fn extract_text(text: &str, markdown: bool) -> ExtractedDocument {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut sections = Sections::default();
    let mut title = None;
    let mut in_code = false;
    for line in text.lines() {
        if markdown {
            if line.trim_start().starts_with("```") {
                in_code = !in_code;
            }
            if !in_code && let Some(heading) = markdown_heading(line) {
                if title.is_none() && line.starts_with("# ") {
                    title = Some(heading.clone());
                }
                sections.heading(heading);
                continue;
            }
        }
        sections.line(line);
    }
    ExtractedDocument {
        title,
        kind: if markdown {
            DocKind::Markdown
        } else {
            DocKind::Text
        },
        page_count: None,
        chunks: sections.finish(),
    }
}

fn markdown_heading(line: &str) -> Option<String> {
    let hashes = line.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    if !rest.starts_with(' ') {
        return None;
    }
    let title = rest.trim().trim_end_matches('#').trim();
    (!title.is_empty()).then(|| title.to_string())
}

/// Collects lines under headings and splits each section into chunks.
#[derive(Default)]
pub(crate) struct Sections {
    anchor: Option<Anchor>,
    text: String,
    chunks: Vec<Chunk>,
}

impl Sections {
    pub(crate) fn heading(&mut self, title: String) {
        self.flush();
        let title = collapse_spaces(&title);
        self.anchor = (!title.is_empty()).then(|| Anchor::Heading {
            title: title.chars().take(200).collect(),
        });
        // The heading also stays in the text: it gives context to the LLM.
        self.text.push_str(&title);
        self.text.push('\n');
    }

    pub(crate) fn line(&mut self, line: &str) {
        self.text.push_str(line.trim_end());
        self.text.push('\n');
    }

    /// Starts a new section with an explicit anchor (a PDF page).
    pub(crate) fn anchor(&mut self, anchor: Option<Anchor>) {
        self.flush();
        self.anchor = anchor;
    }

    fn flush(&mut self) {
        let text = std::mem::take(&mut self.text);
        for piece in split_text(&text, CHUNK_CHARS) {
            self.chunks.push(Chunk {
                anchor: self.anchor.clone(),
                text: piece,
            });
        }
    }

    pub(crate) fn finish(mut self) -> Vec<Chunk> {
        self.flush();
        self.chunks
    }
}

/// Collapses runs of whitespace into one space.
pub(crate) fn collapse_spaces(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Cleans `text` (blank lines collapsed, spaces trimmed) and splits it into
/// pieces of at most `max_chars` characters, at paragraph boundaries when
/// possible, else at sentence or word boundaries.
pub fn split_text(text: &str, max_chars: usize) -> Vec<String> {
    let max_chars = max_chars.max(100);
    let paragraphs: Vec<String> = text
        .split("\n\n")
        .map(|p| {
            p.lines()
                .map(collapse_spaces)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|p| !p.is_empty())
        .collect();
    let mut out = Vec::new();
    let mut current = String::new();
    let mut current_len = 0;
    for paragraph in paragraphs {
        for piece in split_long(&paragraph, max_chars) {
            let len = piece.chars().count();
            if current_len > 0 && current_len + 2 + len > max_chars {
                out.push(std::mem::take(&mut current));
                current_len = 0;
            }
            if current_len > 0 {
                current.push_str("\n\n");
                current_len += 2;
            }
            current.push_str(&piece);
            current_len += len;
        }
    }
    if current_len > 0 {
        out.push(current);
    }
    out
}

/// A paragraph longer than `max` cut after a sentence end or a space.
fn split_long(paragraph: &str, max: usize) -> Vec<String> {
    let chars: Vec<char> = paragraph.chars().collect();
    if chars.len() <= max {
        return vec![paragraph.to_string()];
    }
    let mut out = Vec::new();
    let mut start = 0;
    while chars.len() - start > max {
        let window = &chars[start..start + max];
        let cut = window
            .iter()
            .rposition(|&c| matches!(c, '.' | '!' | '?' | '\n'))
            .filter(|&i| i > max / 2)
            .or_else(|| window.iter().rposition(|c| c.is_whitespace()))
            .map(|i| i + 1)
            .unwrap_or(max);
        let piece: String = chars[start..start + cut].iter().collect();
        out.push(piece.trim().to_string());
        start += cut;
    }
    let rest: String = chars[start..].iter().collect();
    if !rest.trim().is_empty() {
        out.push(rest.trim().to_string());
    }
    out.retain(|p| !p.is_empty());
    out
}

#[cfg(test)]
mod tests;
