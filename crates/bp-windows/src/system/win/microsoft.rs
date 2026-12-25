//! Fetches Microsoft's cabinets (see `fetch`) with WinHTTP: Windows' own proxy settings and
//! certificates, no cookies, no logins, no other address.
use super::super::fetch::{hex, trusted_address, Cabinet, Problem};
use super::{capped, TempDir, Wide};
use bp_types::{CancellationToken, ErrorCode};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{w, Error, HRESULT, PCWSTR};
use windows::Win32::Foundation::WIN32_ERROR;
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{
    BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData, BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE,
};

/// For each single step of it, in milliseconds.
const STEP: i32 = 15_000;

/// The verified file in a folder of its own, which disappears with it.
pub struct Fetched {
    pub path: PathBuf,
    _folder: TempDir,
}

/// Between the thread that loads and the one that waits.
#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    bytes: AtomicU32,
}

/// Tells the thread that nobody waits any more.
struct StopOnDrop(Arc<Shared>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

/// Err(None): the user cancelled. `progress` gets the percentage twice a second.
pub async fn fetch(
    file: &'static Cabinet,
    cancel: &CancellationToken,
    progress: &(dyn Fn(u32) + Sync),
) -> Result<Fetched, Option<Problem>> {
    let shared = Arc::new(Shared::default());
    let _stop = StopOnDrop(shared.clone());
    let thread = shared.clone();
    // The thread keeps to its own deadline; this one is for a call that never returns.
    let limit = file.patience() + Duration::from_secs(5);
    let mut work = std::pin::pin!(capped(limit, move || Ok(load(file, &thread))));
    loop {
        tokio::select! {
            result = &mut work => return match result {
                Ok(result) => result.map_err(Some),
                Err(e) if e.code == ErrorCode::Timeout => Err(Some(Problem::Slow)),
                Err(e) => Err(Some(Problem::Other(e.detail))),
            },
            _ = cancel.cancelled() => return Err(None),
            _ = tokio::time::sleep(Duration::from_millis(500)) => {
                let bytes = u64::from(shared.bytes.load(Ordering::Relaxed));
                progress((bytes * 100 / u64::from(file.size)).min(100) as u32);
            }
        }
    }
}

/// The whole file with the right fingerprint, or nothing: a wrong one is deleted with its folder.
fn load(file: &Cabinet, shared: &Shared) -> Result<Fetched, Problem> {
    let other = |e: &dyn std::fmt::Display| Problem::Other(e.to_string());
    let folder = TempDir::new().map_err(|e| other(&e))?;
    let path = folder.0.join("driver.cab");
    let mut out = std::fs::File::create(&path).map_err(|e| other(&e))?;
    let (mut hash, mut have) = (Sha256::new()?, 0u32);
    get(file.url, Instant::now() + file.patience(), &shared.stop, &mut |chunk| {
        have = have.saturating_add(chunk.len() as u32);
        if have > file.size {
            return Err(Problem::Changed(format!("more than {} bytes", file.size)));
        }
        shared.bytes.store(have, Ordering::Relaxed);
        hash.add(chunk)?;
        out.write_all(chunk).map_err(|e| other(&e))
    })?;
    let found = hex(&hash.finish()?);
    if found == file.sha256 {
        Ok(Fetched { path, _folder: folder })
    } else {
        Err(Problem::Changed(format!("{have} bytes with SHA-256 {found}")))
    }
}

pub fn sha256(bytes: &[u8]) -> Result<[u8; 32], Problem> {
    let mut hash = Sha256::new()?;
    hash.add(bytes)?;
    hash.finish()
}

/// Windows' own SHA-256.
struct Sha256(BCRYPT_HASH_HANDLE);

impl Sha256 {
    fn check(status: windows::Win32::Foundation::NTSTATUS) -> Result<(), Problem> {
        status.ok().map_err(|e| Problem::Other(format!("SHA-256: {e}")))
    }
    fn new() -> Result<Self, Problem> {
        let mut handle = BCRYPT_HASH_HANDLE::default();
        Self::check(unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut handle, None, None, 0) })?;
        Ok(Self(handle))
    }
    fn add(&mut self, bytes: &[u8]) -> Result<(), Problem> {
        Self::check(unsafe { BCryptHashData(self.0, bytes, 0) })
    }
    fn finish(self) -> Result<[u8; 32], Problem> {
        let mut hash = [0u8; 32];
        Self::check(unsafe { BCryptFinishHash(self.0, &mut hash, 0) })?;
        Ok(hash)
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        let _ = unsafe { BCryptDestroyHash(self.0) };
    }
}

/// Takes the next part of the file, or says why it does not want more.
type Take<'a> = &'a mut dyn FnMut(&[u8]) -> Result<(), Problem>;

/// A WinHTTP handle of any kind.
struct Http(*mut core::ffi::c_void);

impl Http {
    fn new(handle: *mut core::ffi::c_void) -> Result<Self, Problem> {
        if handle.is_null() {
            Err(problem(&Error::from_thread()))
        } else {
            Ok(Self(handle))
        }
    }
}

impl Drop for Http {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn get(url: &str, deadline: Instant, stop: &AtomicBool, take: Take) -> Result<(), Problem> {
    let automatic = WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY;
    let session = Http::new(unsafe { WinHttpOpen(w!("SwiftPrint"), automatic, PCWSTR::null(), PCWSTR::null(), 0) })?;
    unsafe { WinHttpSetTimeouts(session.0, STEP, STEP, STEP, STEP) }.map_err(|e| problem(&e))?;
    let mut url = url.to_string();
    // The catalog answers directly today; its content network may point elsewhere tomorrow.
    for _ in 0..4 {
        let (host, path) = trusted_address(&url).ok_or_else(|| Problem::Other(format!("will not follow {url}")))?;
        let (host, path) = (Wide::new(host), Wide::new(path));
        let connection = Http::new(unsafe { WinHttpConnect(session.0, host.ptr(), 443, 0) })?;
        let request = Http::new(unsafe {
            let (none, any) = (PCWSTR::null(), std::ptr::null());
            WinHttpOpenRequest(connection.0, w!("GET"), path.ptr(), none, none, any, WINHTTP_FLAG_SECURE)
        })?;
        let off = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_AUTHENTICATION;
        unsafe {
            WinHttpSetOption(Some(request.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&off.to_ne_bytes()))
                .and_then(|()| WinHttpSendRequest(request.0, None, None, 0, 0, 0))
                .and_then(|()| WinHttpReceiveResponse(request.0, std::ptr::null_mut()))
        }
        .map_err(|e| problem(&e))?;
        match status(&request)? {
            200 => return body(&request, deadline, stop, take),
            301 | 302 | 303 | 307 | 308 => url = location(&request)?,
            other => return Err(Problem::Gone(other)),
        }
        if Instant::now() > deadline {
            return Err(Problem::Slow);
        }
    }
    Err(Problem::Other("too many redirects".into()))
}

fn status(request: &Http) -> Result<u32, Problem> {
    let (mut code, mut size) = (0u32, 4u32);
    let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
    let target = Some((&raw mut code).cast());
    unsafe { WinHttpQueryHeaders(request.0, what, PCWSTR::null(), target, &mut size, std::ptr::null_mut()) }
        .map_err(|e| problem(&e))?;
    Ok(code)
}

fn location(request: &Http) -> Result<String, Problem> {
    let mut text = [0u16; 2048];
    let mut size = size_of_val(&text) as u32;
    let target = Some(text.as_mut_ptr().cast());
    unsafe { WinHttpQueryHeaders(request.0, WINHTTP_QUERY_LOCATION, PCWSTR::null(), target, &mut size, std::ptr::null_mut()) }
        .map_err(|e| problem(&e))?;
    Ok(String::from_utf16_lossy(super::until_zero(&text)))
}

fn body(request: &Http, deadline: Instant, stop: &AtomicBool, take: Take) -> Result<(), Problem> {
    let mut buffer = vec![0u8; 64 << 10];
    loop {
        let mut read = 0;
        unsafe { WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut read) }
            .map_err(|e| problem(&e))?;
        if read == 0 {
            return Ok(());
        }
        take(&buffer[..read as usize])?;
        if Instant::now() > deadline {
            return Err(Problem::Slow);
        }
        if stop.load(Ordering::Relaxed) {
            return Err(Problem::Other("cancelled".into()));
        }
    }
}

fn problem(e: &Error) -> Problem {
    let detail = format!("0x{:08X} {}", e.code().0, e.message());
    let is = |codes: &[u32]| codes.iter().any(|c| e.code() == HRESULT::from_win32(WIN32_ERROR(*c).0));
    if is(&[ERROR_WINHTTP_TIMEOUT]) {
        Problem::Slow
    } else if is(&[ERROR_WINHTTP_NAME_NOT_RESOLVED, ERROR_WINHTTP_CANNOT_CONNECT, ERROR_WINHTTP_CONNECTION_ERROR]) {
        Problem::Offline(detail)
    } else {
        Problem::Other(detail)
    }
}
