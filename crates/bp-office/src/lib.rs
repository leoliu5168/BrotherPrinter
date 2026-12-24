//! Built-in Office/text -> PDF conversion, for machines without Microsoft Office (Android, bare PCs).
use bp_types::*;
use std::path::Path;

/// Decided from content (zip/OLE signature and parts), not only the extension.
pub fn detect(_path: &Path) -> Result<DocumentKind> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}

/// Writes a PDF to `out_pdf`. Cancellable; runs off the async threads.
pub async fn convert_to_pdf(_src: &Path, _kind: DocumentKind, _out_pdf: &Path, _cancel: CancellationToken) -> Result<()> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}
