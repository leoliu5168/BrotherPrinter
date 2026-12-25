//! Windows-only pieces: spooler, driver, ports, WIA, Office, host Wi-Fi.
//! On other systems every function returns `NotSupportedHere` / no checks so callers need no cfg.
//!
//! Each module has the same shape: pure logic that is tested everywhere, and Win32 calls behind
//! `cfg(windows)` with a stub next to them.
#[cfg(windows)]
mod com;
mod office;
mod system;
mod wia;
mod wifi;

pub use office::{office_available, office_to_pdf};
pub use system::{apply_fix, maybe_run_elevated_task, run_setup, system_checks, watch_downloads};
pub use wia::wia_scan;
pub use wifi::{host_wifi, HostWifi};

pub const SUPPORTED: bool = cfg!(windows);
