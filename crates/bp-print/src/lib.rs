//! Driverless printing: PDF/image -> 1-bit raster -> Brother XL2HB -> TCP 9100.
mod document;
mod fonts;
mod halftone;
mod hbp;
mod job;
pub use job::ending;

use bp_types::*;
use document::{strips, Document, Layout, Picture, Placement};
use halftone::Levels;
use job::Plan;
use std::net::SocketAddr;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

/// An 8-bit grayscale page (0 = black), used by copy to go scan -> print without a file.
#[derive(Debug, Clone)]
pub struct GrayPage {
    pub width: u32,
    pub height: u32,
    pub dpi: u16,
    pub pixels: Vec<u8>,
}

/// Untrusted files must never take the app down.
async fn contained<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("document".into())
        .stack_size(16 << 20)
        .spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(work));
            let _ = tx
                .send(result.unwrap_or_else(|_| Err(AppError::new(ErrorCode::CorruptFile, "the renderer crashed on this file"))));
        })
        .map_err(|e| AppError::new(ErrorCode::Internal, e.to_string()))?;
    rx.await.unwrap_or_else(|_| Err(AppError::new(ErrorCode::Internal, "worker vanished")))
}

/// `password` opens a protected PDF; without the right one the error is `PasswordProtected`.
pub async fn document_info(path: &Path, password: Option<&str>) -> Result<DocumentInfo> {
    let (path, password) = (path.to_path_buf(), password.map(str::to_owned));
    contained(move || {
        let document = Document::open(&path, password.as_deref())?;
        Ok(DocumentInfo {
            title: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            source_path: path.clone(),
            path,
            pages: document.page_count(),
            kind: document.kind(),
            fidelity: Fidelity::Exact,
        })
    })
    .await
}

/// The new file is put together in memory; above this a phone would not manage.
const LARGEST_EXPORT: u64 = 400 << 20;

/// Writes these pages, counted from 1, as a PDF of their own. What was left out is not in it, and
/// neither is a password. The document itself is only read.
pub async fn export_pages(path: &Path, password: Option<&str>, pages: &[u32], dest: &Path) -> Result<()> {
    let (path, password, dest) = (path.to_path_buf(), password.map(str::to_owned), dest.to_path_buf());
    let wanted: Vec<usize> = pages.iter().map(|p| p.wrapping_sub(1) as usize).collect();
    contained(move || {
        let file = |e: std::io::Error| AppError::new(ErrorCode::FileAccess, e.to_string());
        if std::fs::metadata(&path).map_err(file)?.len() > LARGEST_EXPORT {
            return Err(AppError::new(ErrorCode::UnsupportedFile, "too large to write a new file from"));
        }
        let Document::Pdf(pdf) = Document::open(&path, password.as_deref())? else {
            return Err(AppError::new(ErrorCode::UnsupportedFile, "a picture has no pages to take out"));
        };
        if wanted.is_empty() || wanted.iter().any(|p| *p >= pdf.pages().len()) {
            return Err(AppError::new(ErrorCode::Internal, "no such page"));
        }
        let data = hayro_write::extract_pages_to_pdf(&pdf, &wanted);
        // Never half a file under the final name.
        let mut part = dest.file_name().unwrap_or_default().to_os_string();
        part.push(".part");
        let part = dest.with_file_name(part);
        std::fs::write(&part, data).and_then(|()| std::fs::rename(&part, &dest)).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            file(e)
        })
    })
    .await
}

/// Gray PNG no larger than `max_px` on its long side. `page` is 1-based.
pub async fn render_preview(path: &Path, password: Option<&str>, page: u32, max_px: u32) -> Result<Vec<u8>> {
    let (path, password) = (path.to_path_buf(), password.map(str::to_owned));
    contained(move || {
        let mut document = Document::open(&path, password.as_deref())?;
        let (layout, width, height) = Layout::preview(&document, page, max_px.clamp(16, 4096))?;
        let mut gray = vec![255; width * height];
        let mut source = strips(&mut document, page, layout, width, false);
        let lines = source.preferred_lines().max(1);
        for (i, strip) in gray.chunks_mut(width * lines).enumerate() {
            source.render(i * lines, strip);
        }
        let mut out = Vec::with_capacity(gray.len() / 8);
        let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_compression(png::Compression::Fast);
        let internal = |e: png::EncodingError| AppError::new(ErrorCode::Internal, e.to_string());
        let mut writer = encoder.write_header().map_err(internal)?;
        writer.write_image_data(&gray).map_err(internal)?;
        writer.finish().map_err(internal)?;
        Ok(out)
    })
    .await
}

/// Returns once every byte is accepted by the printer. Copies of a multi-page document come out
/// sorted (1 2 3, 1 2 3).
pub async fn print_document(target: SocketAddr, req: &PrintRequest, password: Option<&str>, ctx: &JobCtx) -> Result<()> {
    let password = password.map(str::to_owned);
    let PrintRequest { path, title, options } = req.clone();
    let open = {
        move || {
            let document = Document::open(&path, password.as_deref())?;
            let count = document.page_count();
            let mut pages = options.pages;
            pages.retain(|p| *p <= count);
            if pages.iter().all(|p| *p == 0) {
                pages = (1..=count).collect();
            }
            let placement = match options.fit {
                FitMode::Fit => Placement::Fit,
                FitMode::Actual => Placement::Actual,
            };
            let plan = Plan {
                paper: options.paper,
                quality: options.quality,
                copies: options.copies,
                pages,
                turned: options.turned,
                placement,
                darkness: options.darkness,
                levels: Levels::DOCUMENT,
            };
            Ok((document, plan))
        }
    };
    job::run(target, open, title, ctx).await
}

/// Print a page that has been laid out for this paper, in the tones that it has.
pub async fn print_laid_out(target: SocketAddr, page: GrayPage, title: &str, options: &PrintOptions, ctx: &JobCtx) -> Result<()> {
    print_placed(target, page, title, options, 1.0, Levels::DOCUMENT, ctx).await
}

/// Print a scanned page in place: its corner goes to the paper's corner, as on a copier.
pub async fn print_gray(
    target: SocketAddr,
    page: GrayPage,
    title: &str,
    options: &PrintOptions,
    zoom_percent: u16,
    ctx: &JobCtx,
) -> Result<()> {
    print_placed(target, page, title, options, f64::from(zoom_percent.clamp(25, 400)) / 100.0, Levels::COPY, ctx).await
}

async fn print_placed(
    target: SocketAddr,
    page: GrayPage,
    title: &str,
    options: &PrintOptions,
    zoom: f64,
    levels: Levels,
    ctx: &JobCtx,
) -> Result<()> {
    let plan = Plan {
        paper: options.paper,
        quality: options.quality,
        copies: options.copies,
        pages: vec![1],
        turned: options.turned,
        placement: Placement::Corner { zoom },
        darkness: options.darkness,
        levels,
    };
    job::run(target, move || Ok((Document::Image(Picture::from_gray(page)?), plan)), title.to_string(), ctx).await
}

#[cfg(test)]
mod tests;
