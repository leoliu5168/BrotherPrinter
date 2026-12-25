//! Plain text files, wrapped into a minimal Word document so that one layout engine does it all.
use crate::corrupt;
use bp_types::*;
use encoding_rs::{BIG5, UTF_16BE, UTF_16LE, UTF_8};
use std::io::{Cursor, Write};

const MAX_LINES: usize = 40_000;

pub fn looks_like_text(head: &[u8]) -> bool {
    if head.is_empty() {
        return false;
    }
    if head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]) {
        return true;
    }
    // Control characters other than tab, line ends and form feed do not occur in text.
    !head.iter().any(|b| *b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0C))
}

/// Web sites offer HTML tables as ".xls", and old programs write RTF as ".doc". Office opens
/// those; here they would come out as pages of source code.
pub fn looks_like_markup(head: &[u8]) -> bool {
    let head = head.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(head).trim_ascii_start();
    let starts: [&[u8]; 9] =
        [b"{\\rtf", b"<?xml", b"<!doctype", b"<html", b"<head", b"<meta", b"<table", b"<style", b"mime-version:"];
    starts.iter().any(|s| head.get(..s.len()).is_some_and(|h| h.eq_ignore_ascii_case(s)))
}

/// Notepad on older Taiwanese Windows wrote Big5; everything recent is UTF-8 or UTF-16.
pub fn decode(data: &[u8]) -> String {
    let encoding = if data.starts_with(&[0xFF, 0xFE]) {
        UTF_16LE
    } else if data.starts_with(&[0xFE, 0xFF]) {
        UTF_16BE
    } else if std::str::from_utf8(data).is_ok() {
        UTF_8
    } else {
        BIG5
    };
    encoding.decode(data).0.into_owned()
}

pub fn to_docx(data: &[u8]) -> Result<Vec<u8>> {
    let text = decode(data);
    // Never print a part of it as if it were all.
    if text.lines().nth(MAX_LINES).is_some() {
        return Err(AppError::new(ErrorCode::UnsupportedFile, format!("the text has more than {MAX_LINES} lines")));
    }
    let mut body = String::with_capacity(text.len() * 2);
    for line in text.lines() {
        body.push_str("<w:p><w:r>");
        let mut open = false;
        for c in line.chars() {
            let special = match c {
                '\t' => "<w:tab/>",
                '\u{C}' => "<w:br w:type=\"page\"/>",
                _ => "",
            };
            if !special.is_empty() {
                if std::mem::take(&mut open) {
                    body.push_str("</w:t>");
                }
                body.push_str(special);
                continue;
            }
            // XML has no way to write other control characters.
            if c.is_control() || matches!(c, '\u{FFFE}' | '\u{FFFF}') {
                continue;
            }
            if !std::mem::replace(&mut open, true) {
                body.push_str("<w:t xml:space=\"preserve\">");
            }
            match c {
                '&' => body.push_str("&amp;"),
                '<' => body.push_str("&lt;"),
                '>' => body.push_str("&gt;"),
                c => body.push(c),
            }
        }
        if open {
            body.push_str("</w:t>");
        }
        body.push_str("</w:r></w:p>");
    }

    let ns = "http://schemas.openxmlformats.org";
    let parts = [
        (
            "[Content_Types].xml",
            format!(
                "<Types xmlns=\"{ns}/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/></Types>"
            ),
        ),
        (
            "_rels/.rels",
            format!(
                "<Relationships xmlns=\"{ns}/package/2006/relationships\"><Relationship Id=\"r1\" Type=\"{ns}/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/></Relationships>"
            ),
        ),
        (
            "word/_rels/document.xml.rels",
            format!(
                "<Relationships xmlns=\"{ns}/package/2006/relationships\"><Relationship Id=\"r1\" Type=\"{ns}/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/></Relationships>"
            ),
        ),
        (
            "word/styles.xml",
            format!(
                "<w:styles xmlns:w=\"{ns}/wordprocessingml/2006/main\"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:eastAsia=\"微軟正黑體\"/><w:sz w:val=\"21\"/><w:lang w:val=\"en-US\" w:eastAsia=\"zh-TW\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"300\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults></w:styles>"
            ),
        ),
        (
            "word/document.xml",
            format!(
                "<w:document xmlns:w=\"{ns}/wordprocessingml/2006/main\"><w:body>{body}<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1134\" w:right=\"1134\" w:bottom=\"1134\" w:left=\"1134\" w:header=\"0\" w:footer=\"0\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>"
            ),
        ),
    ];
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, xml) in parts {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).map_err(corrupt)?;
        zip.write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>").map_err(corrupt)?;
        zip.write_all(xml.as_bytes()).map_err(corrupt)?;
    }
    Ok(zip.finish().map_err(corrupt)?.into_inner())
}
