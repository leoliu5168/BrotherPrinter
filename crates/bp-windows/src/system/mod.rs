//! Printing system: spooler, drivers, queues, ports, elevation, one-click setup.
//!
//! The app itself prints and scans without any of this. It is for the other programs on the PC:
//! Word and browsers print through a Windows queue, and that queue is what gets installed, checked
//! and repaired here.
//!
//! - `fetch`, `inf`, `model`, `package`, `task`: decisions and formats, tested on every system
//! - `win`: the Win32 side
// Elsewhere only the tests use these two, and not all of them.
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod fetch;
#[cfg(any(windows, test))]
mod inf;
#[cfg(test)]
#[cfg_attr(not(windows), allow(dead_code))]
mod job_reader;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod model;
#[cfg(any(windows, test))]
mod package;
#[cfg(any(windows, test))]
mod task;
#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use win::{apply_fix, maybe_run_elevated_task, run_setup, system_checks, watch_downloads};

#[cfg(not(windows))]
pub use elsewhere::*;

/// Android and Linux: nothing to check, nothing to install.
#[cfg(not(windows))]
mod elsewhere {
    use bp_types::*;
    use std::path::PathBuf;
    use tokio::sync::mpsc;

    fn unsupported() -> AppError {
        AppError::new(ErrorCode::NotSupportedHere, "Windows only")
    }

    /// Spooler, driver, queue, port address, scanner driver. `Running` first, then the outcome.
    pub async fn system_checks(_printer: Option<Printer>, _out: mpsc::Sender<CheckResult>, _cancel: CancellationToken) {}

    pub async fn apply_fix(_fix: FixId, _printer: Option<&Printer>) -> Result<()> {
        Err(unsupported())
    }

    /// One-click install of the system printer and scanner. Asks for admin once.
    pub async fn run_setup(_req: &SetupRequest, _out: mpsc::Sender<SetupStep>, _ctx: &JobCtx) -> Result<()> {
        Err(unsupported())
    }

    /// Yields a Brother driver package for this machine as soon as its download is complete.
    pub fn watch_downloads(_cancel: CancellationToken) -> mpsc::Receiver<PathBuf> {
        mpsc::channel(1).1
    }

    /// Call first thing in `main`, with the arguments after the program name. Some(code) = exit now.
    pub fn maybe_run_elevated_task(_args: impl IntoIterator<Item = std::ffi::OsString>) -> Option<i32> {
        None
    }
}
