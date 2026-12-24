//! Driverless printing: PDF/image -> 1-bit raster -> Brother XL2HB -> TCP 9100.
use bp_types::*;
use std::net::SocketAddr;
use std::path::Path;

/// An 8-bit grayscale page (0 = black), used by copy to go scan -> print without a file.
#[derive(Debug, Clone)]
pub struct GrayPage {
    pub width: u32,
    pub height: u32,
    pub dpi: u16,
    pub pixels: Vec<u8>,
}

pub async fn document_info(_path: &Path) -> Result<DocumentInfo> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}

/// PNG no larger than `max_px` on its long side. `page` is 1-based.
pub async fn render_preview(_path: &Path, _page: u32, _max_px: u32) -> Result<Vec<u8>> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}

/// Returns once every byte is accepted by the printer.
pub async fn print_document(_target: SocketAddr, _req: &PrintRequest, _ctx: &JobCtx) -> Result<()> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}

pub async fn print_gray(_target: SocketAddr, _page: GrayPage, _title: &str, _options: &PrintOptions, _zoom_percent: u16, _ctx: &JobCtx) -> Result<()> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}
