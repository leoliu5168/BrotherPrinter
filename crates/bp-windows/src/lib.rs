//! Windows-only pieces: spooler, driver, ports, WIA, host Wi-Fi.
//! On other systems every function returns `NotSupportedHere` / no checks so callers need no cfg.
use bp_types::*;
use std::net::IpAddr;
use std::path::Path;
use tokio::sync::mpsc;

pub const SUPPORTED: bool = cfg!(windows);

pub async fn host_wifi() -> WifiLink {
    WifiLink::default()
}

/// Spooler, driver, queue, port address, scanner driver. Same `Running` then outcome rule.
pub async fn system_checks(_printer: Option<Printer>, _out: mpsc::Sender<CheckResult>, _cancel: CancellationToken) {}

pub async fn apply_fix(_fix: FixId, _printer: Option<&Printer>) -> Result<()> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}

/// One-click install of the system printer and scanner. Asks for admin once.
pub async fn run_setup(_req: &SetupRequest, _out: mpsc::Sender<SetupStep>, _ctx: &JobCtx) -> Result<()> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}

/// Fallback scan through WIA when the direct protocol is not usable.
pub async fn wia_scan(_ip: IpAddr, _req: &ScanRequest, _out_dir: &Path, _ctx: &JobCtx) -> Result<Vec<ScannedPage>> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}

/// Whether Microsoft Office can export this kind of document. Fast: registry only.
pub fn office_available(_kind: DocumentKind) -> bool {
    false
}

/// Export through the installed Office. Never touches documents the user has open.
pub async fn office_to_pdf(_src: &Path, _kind: DocumentKind, _out_pdf: &Path, _cancel: CancellationToken) -> Result<()> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}
