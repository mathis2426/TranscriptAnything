//! PDF text layer, page by page (lopdf, MIT). A scanned PDF has no text
//! layer: [`crate::DocError::Empty`].

use lopdf::{Document, Object};
use ta_core::project::Anchor;

use crate::{DocError, DocKind, ExtractedDocument, Result, Sections};

pub(crate) fn extract(bytes: &[u8]) -> Result<ExtractedDocument> {
    let doc = Document::load_mem(bytes).map_err(|e| DocError::Pdf(e.to_string()))?;
    let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
    let mut sections = Sections::default();
    let mut readable = 0;
    let mut last_error = None;
    for &page in &pages {
        sections.anchor(Some(Anchor::Page { page }));
        match doc.extract_text(&[page]) {
            Ok(text) => {
                readable += 1;
                for line in text.lines() {
                    sections.line(line);
                }
            }
            Err(e) => last_error = Some(e.to_string()),
        }
    }
    let chunks = sections.finish();
    if chunks.is_empty() {
        if doc.is_encrypted() {
            return Err(DocError::Encrypted);
        }
        if readable == 0
            && let Some(e) = last_error
        {
            return Err(DocError::Pdf(e));
        }
    }
    Ok(ExtractedDocument {
        title: title_of(&doc),
        kind: DocKind::Pdf,
        page_count: Some(pages.len() as u32),
        chunks,
    })
}

/// `/Info /Title`, when set and not a file name.
fn title_of(doc: &Document) -> Option<String> {
    let info = doc.trailer.get_deref(b"Info", doc).ok()?.as_dict().ok()?;
    let raw = info.get_deref(b"Title", doc).ok()?;
    let Object::String(bytes, _) = raw else {
        return None;
    };
    let title = decode_text_string(bytes);
    let title = crate::collapse_spaces(&title);
    let looks_like_file = title.contains(".doc") || title.contains(".pdf") || title.contains('\\');
    (!title.is_empty() && !looks_like_file).then_some(title)
}

/// PDF text string: UTF-16BE with a byte order mark, else PDFDocEncoding
/// (read as Latin-1, which matches it for letters).
fn decode_text_string(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Ok(s) = std::str::from_utf8(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)) {
        return s.to_string();
    }
    bytes.iter().map(|&b| b as char).collect()
}

#[cfg(test)]
pub(crate) mod testing {
    //! A small PDF written with lopdf for the tests.

    use lopdf::content::{Content, Operation};
    use lopdf::{Document, Object, Stream, dictionary};

    /// One page per entry, each line of an entry drawn as a text line.
    pub fn pdf_with_pages(title: &str, pages: &[&[&str]]) -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding",
        });
        let resources_id = doc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font_id },
        });
        let mut kids = Vec::new();
        for lines in pages {
            let mut operations = vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 12.into()]),
                Operation::new("Td", vec![72.into(), 760.into()]),
                Operation::new("TL", vec![16.into()]),
            ];
            for line in *lines {
                operations.push(Operation::new("Tj", vec![Object::string_literal(*line)]));
                operations.push(Operation::new("T*", vec![]));
            }
            operations.push(Operation::new("ET", vec![]));
            let content = Content { operations };
            let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
            let page_id = doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "Contents" => content_id,
            });
            kids.push(page_id.into());
        }
        let count = kids.len() as i64;
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => kids,
                "Count" => count,
                "Resources" => resources_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            }),
        );
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        let info_id = doc.add_object(dictionary! {
            "Title" => Object::string_literal(title),
        });
        doc.trailer.set("Root", catalog_id);
        doc.trailer.set("Info", info_id);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }
}
