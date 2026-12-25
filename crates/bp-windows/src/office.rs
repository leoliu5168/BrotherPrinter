//! PDF export through an installed Microsoft Office: exactly the layout the user knows.
use bp_types::*;
use std::path::Path;

/// Whether Microsoft Office can export this kind of document. Fast: registry only.
pub fn office_available(_kind: DocumentKind) -> bool {
    false
}

/// Export through the installed Office. Never touches documents the user has open.
pub async fn office_to_pdf(_src: &Path, _kind: DocumentKind, _out_pdf: &Path, _cancel: CancellationToken) -> Result<()> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "Windows only"))
}
