//! Conversion in a short-lived child process.
//!
//! The layout engine keeps every font it has touched for as long as the process lives (100 MB
//! and more with Chinese fonts). In a child all of that is gone when the document is done, a
//! cancel really stops the work, and a hostile file can only take the child down.
use bp_types::*;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;

const FLAG: &str = "--convert-document";
static PROGRAM: OnceLock<PathBuf> = OnceLock::new();

/// Use this executable, whose `main` must start with `run_if_asked`.
pub fn use_program(path: PathBuf) {
    let _ = PROGRAM.set(path);
}

pub fn program() -> Option<&'static PathBuf> {
    PROGRAM.get()
}

fn kind_name(kind: DocumentKind) -> &'static str {
    match kind {
        DocumentKind::Word => "word",
        DocumentKind::PowerPoint => "powerpoint",
        DocumentKind::Excel => "excel",
        _ => "text",
    }
}

/// Call first thing in `main`, with the arguments after the program name. Some(code) = exit now.
pub fn run_if_asked(args: impl IntoIterator<Item = std::ffi::OsString>) -> Option<i32> {
    let args: Vec<_> = args.into_iter().collect();
    let [flag, kind, src, out] = args.as_slice() else { return None };
    if flag != FLAG {
        return None;
    }
    let kind = match kind.to_str() {
        Some("word") => DocumentKind::Word,
        Some("powerpoint") => DocumentKind::PowerPoint,
        Some("excel") => DocumentKind::Excel,
        _ => DocumentKind::Text,
    };
    match crate::convert_to_file(Path::new(src), kind, Path::new(out)) {
        Ok(()) => Some(0),
        Err(e) => {
            println!("{}", serde_json::to_string(&e).unwrap_or_default());
            Some(2)
        }
    }
}

pub async fn convert(program: &Path, src: &Path, kind: DocumentKind, out: &Path) -> Result<()> {
    let mut command = tokio::process::Command::new(program);
    command.arg(FLAG).arg(kind_name(kind)).arg(src).arg(out);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000 | 0x0000_4000); // no console window, below normal priority
    let output = command.output().await.map_err(|e| AppError::new(ErrorCode::Internal, format!("converter: {e}")))?;
    if output.status.success() {
        return Ok(());
    }
    Err(serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| AppError::new(ErrorCode::CorruptFile, "the converter crashed on this file")))
}
