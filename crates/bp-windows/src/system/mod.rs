//! Printing system: spooler, drivers, queues, ports, elevation, one-click setup.
use bp_types::*;
use std::path::PathBuf;
use tokio::sync::mpsc;

/// Spooler, driver, queue, port address, scanner driver. `Running` first, then the outcome.
pub async fn system_checks(_printer: Option<Printer>, _out: mpsc::Sender<CheckResult>, _cancel: CancellationToken) {}

pub async fn apply_fix(_fix: FixId, _printer: Option<&Printer>) -> Result<()> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "Windows only"))
}

/// One-click install of the system printer and scanner. Asks for admin once.
pub async fn run_setup(_req: &SetupRequest, _out: mpsc::Sender<SetupStep>, _ctx: &JobCtx) -> Result<()> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "Windows only"))
}

/// Yields a Brother driver package for this machine as soon as its download is complete.
pub fn watch_downloads(_cancel: CancellationToken) -> mpsc::Receiver<PathBuf> {
    mpsc::channel(1).1
}

/// Call first thing in `main`, with the arguments after the program name. Some(code) = exit now.
pub fn maybe_run_elevated_task(_args: impl IntoIterator<Item = std::ffi::OsString>) -> Option<i32> {
    None
}
