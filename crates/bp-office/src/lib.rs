//! Built-in Office/text -> PDF conversion, for machines without Microsoft Office (Android, bare PCs).
mod fonts;
mod sheets;
mod text;
mod worker;

pub use worker::{run_if_asked, use_program};

use bp_types::*;
use office2pdf::config::{ConvertOptions, Format, XlsxUiScript};
use office2pdf::error::ConvertError;
use std::fs::File;
use std::io::Read;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Unpacked size at which a document is refused: far above real files, far below harm.
const MAX_UNPACKED: u64 = 1 << 30;
const OLE: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const TIME_LIMIT: Duration = Duration::from_secs(180);

fn unsupported(detail: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::UnsupportedFile, detail)
}

fn corrupt(detail: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::CorruptFile, detail.to_string())
}

fn access(path: &Path, e: std::io::Error) -> AppError {
    AppError::new(ErrorCode::FileAccess, format!("{}: {e}", path.file_name().unwrap_or_default().to_string_lossy()))
}

/// Decided from content (zip/OLE signature and parts), not only the extension.
pub fn detect(path: &Path) -> Result<DocumentKind> {
    let mut file = File::open(path).map_err(|e| access(path, e))?;
    let mut head = Vec::new();
    Read::take(&mut file, 4096).read_to_end(&mut head).map_err(|e| access(path, e))?;
    if head[..head.len().min(1024)].windows(5).any(|w| w == b"%PDF-") {
        return Ok(DocumentKind::Pdf);
    }
    if head.starts_with(b"PK\x03\x04") {
        return open_xml(file).map(|(kind, _)| kind);
    }
    if head.starts_with(&OLE) {
        return Err(old_office(path)?);
    }
    let images: [&[u8]; 5] = [b"\xFF\xD8\xFF", b"\x89PNG", b"BM", b"RIFF", b"GIF8"];
    let is_text = path.extension().is_some_and(|e| ["txt", "log", "csv", "md"].iter().any(|t| e.eq_ignore_ascii_case(t)));
    if !is_text && images.iter().any(|m| head.starts_with(m)) {
        return Ok(DocumentKind::Image);
    }
    if !is_text && text::looks_like_markup(&head) {
        return Err(unsupported("a web page, XML or RTF under another name"));
    }
    if text::looks_like_text(&head) {
        return Ok(DocumentKind::Text);
    }
    if head.is_empty() {
        return Err(corrupt("the file is empty"));
    }
    Err(unsupported("unknown file type"))
}

fn open_xml(file: File) -> Result<(DocumentKind, u64)> {
    let mut zip = zip::ZipArchive::new(file).map_err(corrupt)?;
    let mut unpacked = 0u64;
    for i in 0..zip.len() {
        unpacked = unpacked.saturating_add(zip.by_index_raw(i).map_err(corrupt)?.size());
    }
    let has = |name: &str| zip.index_for_name(name).is_some();
    let kind = if has("word/document.xml") {
        DocumentKind::Word
    } else if has("ppt/presentation.xml") {
        DocumentKind::PowerPoint
    } else if has("xl/workbook.xml") {
        DocumentKind::Excel
    } else {
        return Err(unsupported("a zip file, but not a Word, PowerPoint or Excel document"));
    };
    if unpacked > MAX_UNPACKED {
        return Err(unsupported(format!("unpacks to {} MB", unpacked >> 20)));
    }
    Ok((kind, unpacked))
}

/// Streams that only occur in one kind of pre-2007 document, as named in the OLE directory.
const OLD_STREAMS: [(&str, DocumentKind); 4] = [
    ("WordDocument", DocumentKind::Word),
    ("PowerPoint Document", DocumentKind::PowerPoint),
    ("Workbook", DocumentKind::Excel),
    ("Book", DocumentKind::Excel),
];

/// Directory entries are 128 bytes and start with their name in UTF-16.
fn has_stream(data: &[u8], name: &str) -> bool {
    let name: Vec<u8> = name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    data.chunks_exact(128).any(|entry| entry.starts_with(&name))
}

fn ole_head(path: &Path) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let file = File::open(path).map_err(|e| access(path, e))?;
    file.take(64 << 20).read_to_end(&mut data).map_err(|e| access(path, e))?;
    Ok(data)
}

/// The kind of a file that we cannot read but an installed Microsoft Office can: doc, ppt and xls,
/// and web pages, XML or RTF that call themselves so.
pub fn detect_old(path: &Path) -> Option<DocumentKind> {
    let mut head = Vec::new();
    File::open(path).ok()?.take(4096).read_to_end(&mut head).ok()?;
    if head.starts_with(&OLE) {
        let data = ole_head(path).ok()?;
        return OLD_STREAMS.iter().find(|(name, _)| has_stream(&data, name)).map(|(_, kind)| *kind);
    }
    if !text::looks_like_markup(&head) {
        return None;
    }
    let says = |text: &str| head.windows(text.len()).any(|w| w == text.as_bytes());
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    match extension.as_str() {
        _ if says("{\\rtf") || says("progid=\"Word.Document\"") => Some(DocumentKind::Word),
        _ if says("progid=\"Excel.Sheet\"") => Some(DocumentKind::Excel),
        "doc" | "docx" | "dot" => Some(DocumentKind::Word),
        "xls" | "xlsx" | "xlt" => Some(DocumentKind::Excel),
        _ => None,
    }
}

/// OLE container: a pre-2007 file, or a new one inside an encryption wrapper.
fn old_office(path: &Path) -> Result<AppError> {
    Ok(if has_stream(&ole_head(path)?, "EncryptedPackage") {
        AppError::new(ErrorCode::PasswordProtected, "encrypted Office document")
    } else {
        unsupported("pre-2007 Office format (doc, xls, ppt)")
    })
}

/// Writes a PDF to `out_pdf`. Runs in a child process where `use_program` was called, else on a
/// thread of its own. A thread cannot be interrupted: after a cancel it finishes in the
/// background and its result is thrown away.
pub async fn convert_to_pdf(src: &Path, kind: DocumentKind, out_pdf: &Path, cancel: CancellationToken) -> Result<()> {
    let work = async {
        match worker::program() {
            Some(program) => worker::convert(program, src, kind, out_pdf).await,
            None => on_thread(src, kind, out_pdf, cancel.clone()).await,
        }
    };
    tokio::select! {
        result = work => result,
        _ = cancel.cancelled() => Err(AppError::cancelled()),
        _ = tokio::time::sleep(TIME_LIMIT) => {
            cancel.cancel();
            Err(AppError::new(ErrorCode::Timeout, "the document is too complex to convert"))
        }
    }
}

async fn on_thread(src: &Path, kind: DocumentKind, out_pdf: &Path, cancel: CancellationToken) -> Result<()> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (src, out) = (src.to_path_buf(), out_pdf.to_path_buf());
    big_stack(move || {
        let result = contained(&src, kind).and_then(|pdf| {
            if cancel.is_cancelled() {
                return Err(AppError::cancelled());
            }
            std::fs::write(&out, pdf).map_err(|e| access(&out, e))
        });
        let _ = tx.send(result);
    })?;
    rx.await.unwrap_or_else(|_| Err(AppError::new(ErrorCode::Internal, "converter vanished")))
}

pub(crate) fn convert_to_file(src: &Path, kind: DocumentKind, out: &Path) -> Result<()> {
    let (from, to) = (src.to_path_buf(), out.to_path_buf());
    let work = big_stack(move || contained(&from, kind).and_then(|pdf| std::fs::write(&to, pdf).map_err(|e| access(&to, e))))?;
    work.join().unwrap_or_else(|_| Err(corrupt("the converter crashed on this file")))
}

/// Deeply nested documents recurse deeply.
fn big_stack<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<std::thread::JoinHandle<T>> {
    let thread = std::thread::Builder::new().name("convert".into()).stack_size(32 << 20);
    thread.spawn(work).map_err(|e| AppError::new(ErrorCode::Internal, e.to_string()))
}

fn contained(src: &Path, kind: DocumentKind) -> Result<Vec<u8>> {
    catch_unwind(AssertUnwindSafe(|| convert(src, kind))).unwrap_or_else(|_| Err(corrupt("the converter crashed on this file")))
}

fn convert(src: &Path, kind: DocumentKind) -> Result<Vec<u8>> {
    let read = || std::fs::read(src).map_err(|e| access(src, e));
    let (data, format) = match kind {
        DocumentKind::Text => (text::to_docx(&read()?)?, Format::Docx),
        DocumentKind::Word | DocumentKind::PowerPoint | DocumentKind::Excel => {
            open_xml(File::open(src).map_err(|e| access(src, e))?)?;
            let format = match kind {
                DocumentKind::Word => Format::Docx,
                DocumentKind::PowerPoint => Format::Pptx,
                _ => Format::Xlsx,
            };
            (read()?, format)
        }
        DocumentKind::Pdf | DocumentKind::Image => return Err(unsupported("needs no conversion")),
    };
    let families = fonts::installed();
    let data = match &families {
        Some(f) => fonts::localize(data, f)?,
        None => data,
    };
    let options = ConvertOptions {
        xlsx_ui_script: XlsxUiScript::Latin,
        font_paths: extra_fonts(),
        // Covers every character, so that none ends up as an empty box.
        last_resort_font_family: families.map(|f| f.sans.to_string()),
        ..Default::default()
    };
    let result = office2pdf::convert_bytes(&data, format, &options);
    // The layout engine keeps results for the next run; documents are rarely converted twice.
    comemo::evict(0);
    let result = result.map_err(|e| match e {
        ConvertError::UnsupportedFormat(e) => unsupported(e),
        ConvertError::UnsupportedEncryption => AppError::new(ErrorCode::PasswordProtected, "encrypted Office document"),
        ConvertError::Io(e) => corrupt(e),
        ConvertError::Parse(e) | ConvertError::Render(e) => corrupt(e.chars().take(500).collect::<String>()),
    })?;
    for warning in result.warnings.iter().take(20) {
        tracing::debug!("conversion: {warning:?}");
    }
    Ok(result.pdf)
}

/// Android keeps its fonts where no desktop library looks.
fn extra_fonts() -> Vec<PathBuf> {
    ["/system/fonts", "/product/fonts"].iter().map(PathBuf::from).filter(|p| p.is_dir()).collect()
}

#[cfg(test)]
mod tests;
