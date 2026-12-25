//! The Win32 side. Rules that hold for every file here:
//! - Spooler calls can hang for minutes when a driver or port misbehaves, so none of them runs on
//!   a thread anybody waits for without a limit (`capped`, `within`).
//! - Whatever changes the system for all users is in `repair` and runs in the elevated copy.
mod checks;
mod downloads;
mod driver;
mod elevate;
mod microsoft;
mod repair;
mod scanner;
mod service;
mod setup;
mod spooler;
mod trust;

#[cfg(test)]
mod ci;
#[cfg(test)]
mod ci_print;

pub use checks::system_checks;
pub use downloads::watch_downloads;
pub use elevate::maybe_run_elevated_task;
pub use setup::{apply_fix, run_setup};

use super::inf::{Arch, Windows};
use bp_types::{AppError, ErrorCode, Printer, Result};
use std::ffi::OsString;
use std::net::{IpAddr, Ipv4Addr};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, HANDLE};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS, RRF_RT_ANY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::System::SystemInformation::{
    GetSystemDirectoryW, GetSystemWindowsDirectoryW, IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64,
};
use windows::Win32::System::Threading::{GetCurrentProcess, IsWow64Process2};
use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

// ---------------------------------------------------------------- strings ----

/// A zero-terminated UTF-16 string that stays alive while Windows reads it.
struct Wide(Vec<u16>);

impl Wide {
    fn new(text: &str) -> Self {
        Self(text.encode_utf16().chain([0]).collect())
    }
    fn path(path: &Path) -> Self {
        Self(path.as_os_str().encode_wide().chain([0]).collect())
    }
    fn ptr(&self) -> PCWSTR {
        PCWSTR(self.0.as_ptr())
    }
    /// For structures that are declared mutable but only read.
    fn as_pwstr(&self) -> PWSTR {
        PWSTR(self.0.as_ptr().cast_mut())
    }
}

/// Empty for a null pointer.
///
/// # Safety
/// `text` is null or a zero-terminated string.
unsafe fn read(text: PWSTR) -> String {
    if text.is_null() {
        String::new()
    } else {
        String::from_utf16_lossy(unsafe { text.as_wide() })
    }
}

fn fill_fixed(target: &mut [u16], text: &str) {
    let room = target.len() - 1;
    target.fill(0);
    for (slot, unit) in target[..room].iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
}

fn until_zero(text: &[u16]) -> &[u16] {
    &text[..text.iter().position(|c| *c == 0).unwrap_or(text.len())]
}

// ----------------------------------------------------------------- errors ----

fn error(what: &str, e: &windows::core::Error) -> AppError {
    let code = if e.code() == ERROR_ACCESS_DENIED.to_hresult() { ErrorCode::NeedsAdmin } else { ErrorCode::Internal };
    AppError::new(code, format!("{what}: 0x{:08X} {}", e.code().0, e.message()))
}

fn internal(detail: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::Internal, detail)
}

fn file_error(path: &Path, e: &std::io::Error) -> AppError {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    AppError::new(ErrorCode::FileAccess, format!("{name}: {e}"))
}

// ---------------------------------------------------------------- threads ----

/// Threads whose caller gave up and that are still inside Windows.
static ABANDONED: AtomicUsize = AtomicUsize::new(0);
const MAX_ABANDONED: usize = 24;

struct Entered;
impl Entered {
    fn new() -> Self {
        ABANDONED.fetch_add(1, Ordering::Relaxed);
        Entered
    }
}
impl Drop for Entered {
    fn drop(&mut self) {
        ABANDONED.fetch_sub(1, Ordering::Relaxed);
    }
}

fn no_answer() -> AppError {
    AppError::new(ErrorCode::Timeout, "the Windows print spooler does not answer")
}

fn start<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
    done: impl FnOnce(Result<T>) + Send + 'static,
) -> Result<()> {
    // A spooler that hangs for good must not collect threads with every check.
    if ABANDONED.load(Ordering::Relaxed) >= MAX_ABANDONED {
        return Err(no_answer());
    }
    let running = Entered::new();
    let spawned = std::thread::Builder::new().name("windows-call".into()).spawn(move || {
        let _running = running;
        done(work());
    });
    spawned.map(drop).map_err(|e| internal(format!("cannot start a thread: {e}")))
}

/// Runs a blocking Windows call on its own thread and stops waiting after `limit`.
async fn capped<T: Send + 'static>(limit: Duration, work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    start(work, move |result| drop(tx.send(result)))?;
    match tokio::time::timeout(limit, rx).await {
        Ok(result) => result.unwrap_or_else(|_| Err(internal("a Windows call crashed"))),
        Err(_) => Err(no_answer()),
    }
}

/// `capped` for the elevated copy, which has no async runtime.
fn within<T: Send + 'static>(limit: Duration, work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let (tx, rx) = mpsc::channel();
    start(work, move |result| drop(tx.send(result)))?;
    match rx.recv_timeout(limit) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => Err(no_answer()),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(internal("a Windows call crashed")),
    }
}

// ----------------------------------------------------------------- system ----

struct Handle(HANDLE);

// A kernel handle may be used from any thread, and by several at once.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// `C:\Windows\System32`, asked from Windows and not from an environment variable.
fn system_dir() -> PathBuf {
    let mut buffer = [0u16; 300];
    let len = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    OsString::from_wide(&buffer[..len.min(buffer.len())]).into()
}

fn windows_dir() -> PathBuf {
    let mut buffer = [0u16; 300];
    let len = unsafe { GetSystemWindowsDirectoryW(Some(&mut buffer)) } as usize;
    OsString::from_wide(&buffer[..len.min(buffer.len())]).into()
}

/// The processor Windows runs on. Drivers must match it even when this exe is emulated.
fn arch() -> Arch {
    let (mut own, mut native) = (IMAGE_FILE_MACHINE::default(), IMAGE_FILE_MACHINE::default());
    let known = unsafe { IsWow64Process2(GetCurrentProcess(), &mut own, Some(&mut native)) };
    match native {
        _ if known.is_err() => Arch::X64,
        IMAGE_FILE_MACHINE_ARM64 => Arch::Arm64,
        IMAGE_FILE_MACHINE_AMD64 => Arch::X64,
        _ => Arch::X86,
    }
}

/// Never zero: drivers for newer Windows than this are not offered.
fn windows_build() -> u32 {
    let text = registry_text("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion", "CurrentBuildNumber");
    text.and_then(|t| t.parse().ok()).unwrap_or(10240)
}

fn this_windows() -> Windows {
    let product = registry_text("SYSTEM\\CurrentControlSet\\Control\\ProductOptions", "ProductType");
    let server = product.is_some_and(|p| !p.eq_ignore_ascii_case("WinNT"));
    Windows { arch: arch(), build: windows_build(), server }
}

/// `C:\Program Files`, where only administrators can write.
fn program_files() -> Result<PathBuf> {
    known_folder(&FOLDERID_ProgramFiles).ok_or_else(|| internal("no Program Files folder"))
}

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    let path = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }.ok()?;
    let folder = OsString::from_wide(unsafe { path.as_wide() }).into();
    unsafe { CoTaskMemFree(Some(path.0.cast())) };
    Some(folder)
}

fn registry_text(key: &str, value: &str) -> Option<String> {
    registry_text_in(HKEY_LOCAL_MACHINE, key, value)
}

fn registry_text_in(root: HKEY, key: &str, value: &str) -> Option<String> {
    let mut buffer = [0u16; 1024];
    registry(root, key, value, RRF_RT_REG_SZ, buffer.as_mut_ptr().cast(), std::mem::size_of_val(&buffer))?;
    Some(String::from_utf16_lossy(until_zero(&buffer)))
}

fn registry_number(key: &str, value: &str) -> Option<u32> {
    let mut number = 0u32;
    registry(HKEY_LOCAL_MACHINE, key, value, RRF_RT_REG_DWORD, (&raw mut number).cast(), 4)?;
    Some(number)
}

/// Is there such a key that we are not allowed to read?
fn registry_is_closed(key: &str) -> bool {
    let key = Wide::new(key);
    let result = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.ptr(), PCWSTR::null(), RRF_RT_ANY, None, None, None) };
    result == ERROR_ACCESS_DENIED
}

fn registry(
    root: HKEY,
    key: &str,
    value: &str,
    kind: REG_ROUTINE_FLAGS,
    data: *mut core::ffi::c_void,
    size: usize,
) -> Option<()> {
    let (key, value) = (Wide::new(key), Wide::new(value));
    let mut size = size as u32;
    let result = unsafe { RegGetValueW(root, key.ptr(), value.ptr(), kind, None, Some(data), Some(&mut size)) };
    result.is_ok().then_some(())
}

/// Windows' printer ports are set up by IPv4 address; the machine has no other.
fn ipv4(printer: &Printer) -> Result<Ipv4Addr> {
    match printer.ip {
        IpAddr::V4(ip) if super::model::is_host_address(ip) => Ok(ip),
        other => Err(AppError::new(ErrorCode::Unreachable, format!("{other} is not a printer's IPv4 address"))),
    }
}

/// 128 random bits as hex, for names nobody can guess.
fn random_id() -> String {
    use windows::Win32::Security::Cryptography::ProcessPrng;
    let mut bytes = [0u8; 16];
    // Documented to always succeed.
    let _ = unsafe { ProcessPrng(&mut bytes) };
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A folder that disappears with this value.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("SwiftPrint-{}", &random_id()[..12]));
        std::fs::create_dir(&dir).map_err(|e| file_error(&dir, &e))?;
        Ok(Self(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
