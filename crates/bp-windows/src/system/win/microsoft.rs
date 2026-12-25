//! Fetches Microsoft's cabinet (see `fetch`) with WinHTTP: Windows' own proxy settings and
//! certificates, no cookies, no logins, no other address.
use super::super::fetch::{hex, trusted_address, Cabinet, Problem};
use super::{capped, TempDir, Wide};
use bp_types::{CancellationToken, ErrorCode};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{w, Error, HRESULT, PCWSTR};
use windows::Win32::Foundation::WIN32_ERROR;
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};

/// For everything: finding the proxy, connecting, loading.
const LIMIT: Duration = Duration::from_secs(60);
/// For each single step of it, in milliseconds.
const STEP: i32 = 15_000;

/// The verified file in a folder of its own, which disappears with it.
pub struct Fetched {
    pub path: PathBuf,
    _folder: TempDir,
}

/// Tells the thread that nobody waits any more.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Err(None): the user cancelled.
pub async fn fetch(file: &'static Cabinet, cancel: &CancellationToken) -> Result<Fetched, Option<Problem>> {
    let stop = Arc::new(AtomicBool::new(false));
    let _stop = StopOnDrop(stop.clone());
    let work = capped(LIMIT + Duration::from_secs(1), move || Ok(load(file, &stop).and_then(|bytes| store(&bytes))));
    tokio::select! {
        result = work => match result {
            Ok(result) => result.map_err(Some),
            Err(e) if e.code == ErrorCode::Timeout => Err(Some(Problem::Slow)),
            Err(e) => Err(Some(Problem::Other(e.detail))),
        },
        _ = cancel.cancelled() => Err(None),
    }
}

fn store(bytes: &[u8]) -> Result<Fetched, Problem> {
    let folder = TempDir::new().map_err(|e| Problem::Other(e.detail))?;
    let path = folder.0.join("driver.cab");
    std::fs::write(&path, bytes).map_err(|e| Problem::Other(e.to_string()))?;
    Ok(Fetched { path, _folder: folder })
}

/// The whole file, or nothing: it is small, and nothing unchecked ever reaches the disk.
fn load(file: &Cabinet, stop: &AtomicBool) -> Result<Vec<u8>, Problem> {
    let deadline = Instant::now() + LIMIT;
    let bytes = get(file, stop, deadline)?;
    let found = hex(&sha256(&bytes)?);
    if found == file.sha256 {
        Ok(bytes)
    } else {
        Err(Problem::Changed(format!("{} bytes with SHA-256 {found}", bytes.len())))
    }
}

fn sha256(bytes: &[u8]) -> Result<[u8; 32], Problem> {
    let mut hash = [0u8; 32];
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut hash) };
    status.ok().map(|()| hash).map_err(|e| Problem::Other(format!("SHA-256: {e}")))
}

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

fn get(file: &Cabinet, stop: &AtomicBool, deadline: Instant) -> Result<Vec<u8>, Problem> {
    let automatic = WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY;
    let session = Http::new(unsafe { WinHttpOpen(w!("SwiftPrint"), automatic, PCWSTR::null(), PCWSTR::null(), 0) })?;
    unsafe { WinHttpSetTimeouts(session.0, STEP, STEP, STEP, STEP) }.map_err(|e| problem(&e))?;
    let mut url = file.url.to_string();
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
            200 => return body(&request, file.size as usize, stop, deadline),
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

fn body(request: &Http, size: usize, stop: &AtomicBool, deadline: Instant) -> Result<Vec<u8>, Problem> {
    // One byte more than the file has, to notice when there is more.
    let mut bytes = vec![0u8; size + 1];
    let mut have = 0;
    while have <= size {
        let mut read = 0;
        let (target, room) = (bytes[have..].as_mut_ptr().cast(), (bytes.len() - have).min(64 << 10) as u32);
        unsafe { WinHttpReadData(request.0, target, room, &mut read) }.map_err(|e| problem(&e))?;
        if read == 0 {
            bytes.truncate(have);
            return Ok(bytes);
        }
        have += read as usize;
        if Instant::now() > deadline {
            return Err(Problem::Slow);
        }
        if stop.load(Ordering::Relaxed) {
            return Err(Problem::Other("cancelled".into()));
        }
    }
    Err(Problem::Changed(format!("more than {size} bytes")))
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
