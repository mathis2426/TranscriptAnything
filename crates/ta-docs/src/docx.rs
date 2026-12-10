//! Word documents (DOCX): the paragraphs of `word/document.xml` (zip,
//! quick-xml). Heading paragraphs (`Heading1`…, `Titre1`…, `Title`, or an
//! outline level) start the sections; the title comes from
//! `docProps/core.xml`.

use std::io::{Cursor, Read};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::{DocError, DocKind, ExtractedDocument, Result, Sections, collapse_spaces};

/// Largest XML part read (a zip bomb is refused).
const MAX_PART_BYTES: u64 = 64 * 1024 * 1024;

fn read_part(archive: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<Option<String>> {
    let file = match archive.by_name(name) {
        Ok(f) => f,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(DocError::Docx(e.to_string())),
    };
    let mut xml = String::new();
    file.take(MAX_PART_BYTES)
        .read_to_string(&mut xml)
        .map_err(|e| DocError::Docx(e.to_string()))?;
    Ok(Some(xml))
}

pub(crate) fn extract(bytes: &[u8]) -> Result<ExtractedDocument> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| DocError::Docx(e.to_string()))?;
    let body = read_part(&mut archive, "word/document.xml")?
        .ok_or_else(|| DocError::Docx("word/document.xml absent".into()))?;
    let title = read_part(&mut archive, "docProps/core.xml")?
        .and_then(|core| core_title(&core))
        .filter(|t| !t.is_empty());
    let mut sections = Sections::default();
    let mut first_heading = None;
    for (text, heading) in paragraphs(&body)? {
        if heading {
            first_heading.get_or_insert_with(|| text.clone());
            sections.heading(text);
        } else {
            sections.line(&text);
            // Paragraphs are separate in the chunks too.
            sections.line("");
        }
    }
    Ok(ExtractedDocument {
        title: title.or(first_heading),
        kind: DocKind::Docx,
        page_count: None,
        chunks: sections.finish(),
    })
}

fn attr(e: &BytesStart<'_>, name: &str) -> Option<String> {
    e.try_get_attribute(name).ok().flatten().and_then(|a| {
        a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .ok()
            .map(|v| v.into_owned())
    })
}

fn is_heading_style(style: &str) -> bool {
    let s = style.to_ascii_lowercase();
    s.starts_with("heading") || s.starts_with("titre") || s == "title" || s == "subtitle"
}

fn entity(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let code = match num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        return char::from_u32(code);
    }
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => None,
    }
}

/// `(text, is_heading)` of every non-empty paragraph, in order.
fn paragraphs(xml: &str) -> Result<Vec<(String, bool)>> {
    let mut reader = Reader::from_str(xml);
    let mut out = Vec::new();
    let mut text = String::new();
    let mut heading = false;
    let mut in_text = false;
    loop {
        let event = reader
            .read_event()
            .map_err(|e| DocError::Docx(e.to_string()))?;
        match event {
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                "p" => {
                    text.clear();
                    heading = false;
                }
                "pStyle" => {
                    heading |= attr(&e, "w:val").is_some_and(|s| is_heading_style(&s));
                }
                "outlineLvl" => heading = true,
                "t" => in_text = true,
                "tab" => text.push('\t'),
                "br" | "cr" => text.push('\n'),
                _ => {}
            },
            Event::Text(t) if in_text => text.push_str(&t.into_inner()),
            Event::GeneralRef(r) if in_text => {
                if let Some(c) = entity(&r.into_inner()) {
                    text.push(c);
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                "t" => in_text = false,
                "p" => {
                    let paragraph = if heading {
                        collapse_spaces(&text)
                    } else {
                        text.lines()
                            .map(collapse_spaces)
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    if !paragraph.trim().is_empty() {
                        out.push((paragraph.trim().to_string(), heading));
                    }
                    text.clear();
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

/// `dc:title` of `docProps/core.xml`.
fn core_title(xml: &str) -> Option<String> {
    let mut reader = Reader::from_str(xml);
    let mut inside = false;
    let mut title = String::new();
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) if e.local_name().as_ref() == "title" => inside = true,
            Event::End(e) if e.local_name().as_ref() == "title" => break,
            Event::Text(t) if inside => title.push_str(&t.into_inner()),
            Event::GeneralRef(r) if inside => title.extend(entity(&r.into_inner())),
            Event::Eof => break,
            _ => {}
        }
    }
    Some(collapse_spaces(&title))
}

#[cfg(test)]
pub(crate) mod testing {
    use std::io::Write;

    use zip::write::SimpleFileOptions;

    /// A minimal DOCX: `(style, text)` paragraphs (`""` for body text).
    pub fn docx_with(title: &str, paragraphs: &[(&str, &str)]) -> Vec<u8> {
        let mut body = String::from(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
        );
        for (style, text) in paragraphs {
            body.push_str("<w:p>");
            if !style.is_empty() {
                body.push_str(&format!(r#"<w:pPr><w:pStyle w:val="{style}"/></w:pPr>"#));
            }
            let escaped = text.replace('&', "&amp;").replace('<', "&lt;");
            body.push_str(&format!(
                r#"<w:r><w:t xml:space="preserve">{escaped}</w:t></w:r></w:p>"#
            ));
        }
        body.push_str("</w:body></w:document>");
        let core = format!(
            r#"<?xml version="1.0"?><cp:coreProperties xmlns:cp="x" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{title}</dc:title></cp:coreProperties>"#
        );
        let mut out = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut out);
            let options =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            zip.start_file("word/document.xml", options).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
            zip.start_file("docProps/core.xml", options).unwrap();
            zip.write_all(core.as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        out.into_inner()
    }
}
