//! Run with `--release`: the layout engine is very slow without optimisation.
use super::*;
use std::io::{Cursor, Write};

fn temp(name: &str, data: &[u8]) -> PathBuf {
    let path = std::env::temp_dir().join(format!("bp-office-{}-{name}", std::process::id()));
    std::fs::write(&path, data).unwrap();
    path
}

fn zip_of(parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap().into_inner()
}

fn kind_of(name: &str, data: &[u8]) -> Result<DocumentKind> {
    let path = temp(name, data);
    let result = detect(&path);
    std::fs::remove_file(path).unwrap();
    result
}

#[test]
fn kinds_come_from_the_content() {
    assert_eq!(kind_of("a.docx", b"%PDF-1.7 ...").unwrap(), DocumentKind::Pdf);
    assert_eq!(kind_of("b.pdf", b"\x89PNG\r\n\x1a\n").unwrap(), DocumentKind::Image);
    assert_eq!(kind_of("c", &zip_of(&[("word/document.xml", b"<x/>")])).unwrap(), DocumentKind::Word);
    assert_eq!(kind_of("d", &zip_of(&[("ppt/presentation.xml", b"<x/>")])).unwrap(), DocumentKind::PowerPoint);
    assert_eq!(kind_of("e", &zip_of(&[("xl/workbook.xml", b"<x/>")])).unwrap(), DocumentKind::Excel);
    assert_eq!(kind_of("f.txt", "繁體中文".as_bytes()).unwrap(), DocumentKind::Text);
    assert_eq!(kind_of("g.txt", b"BMW is a car").unwrap(), DocumentKind::Text);

    let code = |name: &str, data: &[u8]| kind_of(name, data).unwrap_err().code;
    assert_eq!(code("h.zip", &zip_of(&[("readme", b"hi")])), ErrorCode::UnsupportedFile);
    assert_eq!(code("i.docx", b"PK\x03\x04 cut off"), ErrorCode::CorruptFile);
    assert_eq!(code("j", b""), ErrorCode::CorruptFile);
    assert_eq!(code("k", &[0, 1, 2, 3]), ErrorCode::UnsupportedFile);
    let mut ole = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    ole.resize(1024, 0);
    assert_eq!(code("l.doc", &ole), ErrorCode::UnsupportedFile);
    let with = |name: &str| {
        let mut file = ole.clone();
        file.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        file.resize(2048, 0);
        file
    };
    assert_eq!(code("m.docx", &with("EncryptedPackage")), ErrorCode::PasswordProtected);
    for (stream, kind) in [
        ("WordDocument", Some(DocumentKind::Word)),
        ("PowerPoint Document", Some(DocumentKind::PowerPoint)),
        ("Workbook", Some(DocumentKind::Excel)),
        ("EncryptedPackage", None),
        ("Bookmarks", None),
    ] {
        let path = temp("old", &with(stream));
        assert!(detect(&path).is_err());
        assert_eq!(detect_old(&path), kind, "{stream}");
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn web_pages_and_rich_text_are_not_printed_as_source_code() {
    // Many web sites offer "Excel" downloads that are HTML, and old programs write RTF as .doc.
    let code = |name: &str, data: &[u8]| kind_of(name, data).map_err(|e| e.code);
    assert_eq!(code("a.doc", b"{\\rtf1\\ansi hello}"), Err(ErrorCode::UnsupportedFile));
    assert_eq!(
        code("b.xls", b"\xEF\xBB\xBF\r\n<html xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><table>"),
        Err(ErrorCode::UnsupportedFile)
    );
    assert_eq!(
        code("c.xls", b"<?xml version=\"1.0\"?><?mso-application progid=\"Excel.Sheet\"?><Workbook>"),
        Err(ErrorCode::UnsupportedFile)
    );
    assert_eq!(code("d.doc", b"MIME-Version: 1.0\r\nContent-Type: multipart/related;"), Err(ErrorCode::UnsupportedFile));
    // An installed Office opens them like the real thing.
    let old = |name: &str, data: &[u8]| {
        let path = temp(name, data);
        let kind = detect_old(&path);
        std::fs::remove_file(path).unwrap();
        kind
    };
    assert_eq!(old("a.doc", b"{\\rtf1\\ansi hello}"), Some(DocumentKind::Word));
    assert_eq!(old("a.rtf", b"{\\rtf1\\ansi hello}"), Some(DocumentKind::Word));
    assert_eq!(old("b.XLS", b"\xEF\xBB\xBF\r\n<html><table>"), Some(DocumentKind::Excel));
    assert_eq!(old("b.doc", b"<html><table>"), Some(DocumentKind::Word));
    let sheet = b"<?xml version=\"1.0\"?><?mso-application progid=\"Excel.Sheet\"?><Workbook>";
    assert_eq!(old("c.xml", sheet), Some(DocumentKind::Excel));
    assert_eq!(old("page.html", b"<html><p>"), None);
    assert_eq!(old("plain.doc", b"just text"), None);
    // Somebody who opens source code on purpose gets it.
    assert_eq!(code("e.txt", b"<html>"), Ok(DocumentKind::Text));
}

#[test]
fn text_encodings() {
    assert_eq!(text::decode("許功蓋".as_bytes()), "許功蓋");
    assert_eq!(text::decode(&[0xB3, 0x5C, 0xA5, 0x5C, 0xBB, 0x5C]), "許功蓋");
    assert_eq!(text::decode(b"\xFF\xFE\x2D\x4E\x87\x65"), "中文");
}

#[test]
fn font_names_become_installed_ones() {
    let f = fonts::Families { sans: "S", serif: "M", kai: "K", ming: "N" };
    let doc = zip_of(&[
        (
            "word/document.xml",
            r#"<w:rFonts w:eastAsia="標楷體" w:ascii="Arial"/><w:t>標楷體</w:t><w:rFonts w:eastAsia="細明體"/>"#.as_bytes(),
        ),
        ("word/theme/theme1.xml", r#"<a:ea typeface=""/>"#.as_bytes()),
        ("word/media/image1.png", &[0xFF, 0xFE, 0x00]),
    ]);
    let mut zip = zip::ZipArchive::new(Cursor::new(fonts::localize(doc, &f).unwrap())).unwrap();
    let mut read = |name: &str| {
        let mut b = Vec::new();
        zip.by_name(name).unwrap().read_to_end(&mut b).unwrap();
        b
    };
    let xml = String::from_utf8(read("word/document.xml")).unwrap();
    assert_eq!(xml, r#"<w:rFonts w:eastAsia="K" w:ascii="Arial"/><w:t>標楷體</w:t><w:rFonts w:eastAsia="N"/>"#);
    assert_eq!(read("word/theme/theme1.xml"), br#"<a:ea typeface="M"/>"#);
    assert_eq!(read("word/media/image1.png"), [0xFF, 0xFE, 0x00]);
}

#[test]
fn hidden_rows_and_columns_are_not_printed() {
    let xml = r#"<cols><col min="1" max="1" width="9"/><col hidden="1" width="13" customWidth="1" min="2" max="2"/></cols><sheetData><row r="1"><c r="A1"/></row><row r="2" ht="15" hidden="1" spans="1:2"><c r="A2"><v>7</v></c></row><row r="3" hidden="true"/><row r="4" hidden="0"><c r="A4"/></row></sheetData>"#;
    let want = r#"<cols><col min="1" max="1" width="9"/><col hidden="1" min="2" max="2" width="0" customWidth="1"/></cols><sheetData><row r="1"><c r="A1"/></row><row r="2" hidden="1" spans="1:2" ht="0.01" customHeight="1"/><row r="3" hidden="true" ht="0.01" customHeight="1"/><row r="4" hidden="0"><c r="A4"/></row></sheetData>"#;
    assert_eq!(sheets::without_hidden(xml), want);
    let f = fonts::Families { sans: "S", serif: "M", kai: "K", ming: "N" };
    let book = zip_of(&[("xl/worksheets/sheet1.xml", xml.as_bytes()), ("xl/other.xml", xml.as_bytes())]);
    let mut zip = zip::ZipArchive::new(Cursor::new(fonts::localize(book, &f).unwrap())).unwrap();
    for (part, text) in [("xl/worksheets/sheet1.xml", want), ("xl/other.xml", xml)] {
        let mut got = String::new();
        zip.by_name(part).unwrap().read_to_string(&mut got).unwrap();
        assert_eq!(got, text);
    }
}

#[tokio::test]
async fn text_file_to_pdf_and_damaged_files() {
    let src = temp("ok.txt", "第一行 <&> \"quotes\"\n\tTab\n\u{1}控制字元".as_bytes());
    let out = src.with_extension("pdf");
    convert_to_pdf(&src, DocumentKind::Text, &out, CancellationToken::new()).await.unwrap();
    assert!(std::fs::read(&out).unwrap().starts_with(b"%PDF-"));

    // Truncated, bit-flipped and nonsense documents end in an error or a PDF, never in a crash.
    let good = text::to_docx("內容".as_bytes()).unwrap();
    let mut seed = 3u32;
    for round in 0..60 {
        let mut bad = good.clone();
        if round % 3 == 0 {
            bad.truncate(good.len() * (round + 1) / 62);
        }
        for _ in 0..round {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let at = seed as usize % bad.len();
            bad[at] ^= (seed >> 24) as u8;
        }
        std::fs::write(&src, &bad).unwrap();
        let _ = convert_to_pdf(&src, DocumentKind::Word, &out, CancellationToken::new()).await;
    }
    let nonsense = zip_of(&[("word/document.xml", b"<w:document><w:body><w:p>"), ("[Content_Types].xml", b"\0\0")]);
    std::fs::write(&src, nonsense).unwrap();
    let _ = convert_to_pdf(&src, DocumentKind::Word, &out, CancellationToken::new()).await;
    let _ = std::fs::remove_file(src);
    let _ = std::fs::remove_file(out);
}

#[tokio::test]
async fn cancelling_returns_at_once() {
    let src = temp("long.txt", "很長的文件內容。\n".repeat(20_000).as_bytes());
    let out = src.with_extension("pdf");
    let cancel = CancellationToken::new();
    let job = {
        let (src, out, cancel) = (src.clone(), out.clone(), cancel.clone());
        tokio::spawn(async move { convert_to_pdf(&src, DocumentKind::Text, &out, cancel).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    let at = std::time::Instant::now();
    cancel.cancel();
    assert_eq!(job.await.unwrap().unwrap_err().code, ErrorCode::Cancelled);
    assert!(at.elapsed() < Duration::from_millis(300));
    let _ = std::fs::remove_file(src);
}
