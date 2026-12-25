//! What Office, WIA and Wi-Fi share: threads that may be abandoned, COM apartments, the registry.
use bp_types::{AppError, ErrorCode};
use std::marker::PhantomData;
use tokio::sync::oneshot;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
use windows::Win32::System::Registry::{RegGetValueW, HKEY, REG_ROUTINE_FLAGS, RRF_RT_REG_SZ};

/// Runs blocking `work` on a thread of its own. Dropping the receiver abandons it, and unlike a
/// pool thread an abandoned one holds up neither the runtime nor anybody else's work.
pub fn on_thread<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<oneshot::Receiver<T>, AppError> {
    let (tx, rx) = oneshot::channel();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _ = tx.send(work());
        })
        .map_err(|e| AppError::new(ErrorCode::Internal, format!("cannot start a thread: {e}")))?;
    Ok(rx)
}

/// A single-threaded COM apartment: exists on this thread while this lives. Declare it before the
/// first interface pointer, so that it is dropped after the last one.
pub struct Apartment(PhantomData<*const ()>);

impl Apartment {
    pub fn enter() -> Result<Self, AppError> {
        // SAFETY: paired with CoUninitialize in Drop, on the same thread because Self is not Send.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
            .ok()
            .map_err(|e| AppError::new(ErrorCode::Internal, format!("COM did not start: {e}")))?;
        Ok(Self(PhantomData))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: only exists after a successful CoInitializeEx on this thread.
        unsafe { CoUninitialize() }
    }
}

/// A text value, or the unnamed one of the key. `view` picks the 32- or 64-bit registry.
pub fn registry_text(root: HKEY, key: &str, value: Option<&str>, view: REG_ROUTINE_FLAGS) -> Option<String> {
    let (key, value) = (HSTRING::from(key), value.map(HSTRING::from));
    let value = value.as_ref().map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr()));
    let mut text = [0u16; 1024];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: `bytes` is the size of `text`; the result is always null-terminated.
    let status =
        unsafe { RegGetValueW(root, &key, value, RRF_RT_REG_SZ | view, None, Some(text.as_mut_ptr().cast()), Some(&mut bytes)) };
    let length = text.iter().position(|c| *c == 0)?;
    (status == ERROR_SUCCESS && length > 0).then(|| String::from_utf16_lossy(&text[..length]))
}
