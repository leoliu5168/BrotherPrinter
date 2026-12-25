//! Whose digital signature a file carries.
use super::{Handle, Wide};
use bp_types::{AppError, ErrorCode, Result};
use std::fs::File;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Security::Cryptography::{szOID_ORGANIZATION_NAME, CertGetNameStringW, CERT_NAME_ATTR_TYPE};
use windows::Win32::Security::WinTrust::*;
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;

/// Opens a file so that nobody can change, replace or delete it while the handle lives: what was
/// checked stays what is used.
pub fn lock(path: &Path) -> Result<File> {
    let file = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0).open(path);
    file.map_err(|e| super::file_error(path, &e))
}

/// The organisation in the signer's certificate, if Windows trusts the signature and the file is
/// unchanged since it was signed. `file` should come from `lock`.
pub fn signer(path: &Path, file: &File) -> Result<String> {
    let wide = Wide::path(path);
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide.ptr(),
        hFile: HANDLE(file.as_raw_handle()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        // Asking for revoked certificates needs the internet and can take a minute.
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // No window: never ask anything.
    let nobody = HWND(-1isize as *mut _);
    let verdict = unsafe { WinVerifyTrust(nobody, &mut action, (&raw mut data).cast()) };
    let name = if verdict == 0 { unsafe { organisation(data.hWVTStateData) } } else { None };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe { WinVerifyTrust(nobody, &mut action, (&raw mut data).cast()) };
    name.ok_or_else(|| AppError::new(ErrorCode::CorruptFile, format!("no trusted signature (0x{verdict:08X})")))
}

/// # Safety
/// `state` comes from a successful WTD_STATEACTION_VERIFY that was not closed yet.
unsafe fn organisation(state: HANDLE) -> Option<String> {
    unsafe {
        let data = WTHelperProvDataFromStateData(state).as_mut()?;
        let signer = WTHelperGetProvSignerFromChain(data, 0, false, 0).as_mut()?;
        let certificate = WTHelperGetProvCertFromChain(signer, 0).as_ref()?.pCert;
        let mut text = [0u16; 256];
        let what = Some(szOID_ORGANIZATION_NAME.0.cast());
        let len = CertGetNameStringW(certificate, CERT_NAME_ATTR_TYPE, 0, what, Some(&mut text));
        // The length counts the final zero.
        (len > 1).then(|| String::from_utf16_lossy(&text[..len as usize - 1]))
    }
}

/// `Brother Industries, Ltd.` in every spelling seen; the certificate authority vouches for the name.
fn is_brother(organisation: &str) -> bool {
    organisation.to_ascii_lowercase().starts_with("brother industries")
}

/// A program from Brother, unchanged.
pub fn require_brother(path: &Path, file: &File) -> Result<()> {
    let name = signer(path, file)?;
    if is_brother(&name) {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::CorruptFile, format!("signed by {name}, not by Brother")))
    }
}

/// A driver catalog: signed by Brother, or by Microsoft after testing the driver. Windows checks
/// the files against it later; this keeps out catalogs for which it would only ask the user.
pub fn require_driver_catalog(path: &Path) -> Result<()> {
    let name = signer(path, &lock(path)?)?;
    if is_brother(&name) || name == "Microsoft Corporation" {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::CorruptFile, format!("driver catalog signed by {name}")))
    }
}

/// Is this process running with admin rights right now (not: could it)?
pub fn is_elevated() -> bool {
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token = HANDLE::default();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let token = Handle(token);
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    let target = Some((&raw mut elevation).cast());
    let read = unsafe { GetTokenInformation(token.0, TokenElevation, target, size_of::<TOKEN_ELEVATION>() as u32, &mut size) };
    read.is_ok() && elevation.TokenIsElevated != 0
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_brother_is_brother() {
        assert!(super::is_brother("Brother Industries, Ltd.") && super::is_brother("BROTHER INDUSTRIES, LTD"));
        assert!(!super::is_brother("Big Brother Industries") && !super::is_brother("Brother") && !super::is_brother(""));
    }
}
