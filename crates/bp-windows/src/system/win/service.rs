//! The "Print Spooler" service: is it running, and restart it even when it hangs.
use super::{error, internal, Handle, Wide};
use bp_types::{AppError, ErrorCode, Result};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_NOT_ACTIVE, HANDLE, LUID};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_DEBUG_NAME, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
};
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, TerminateProcess, PROCESS_TERMINATE};

const SPOOLER: &str = "Spooler";

struct Service(SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

impl Service {
    fn open(name: &str, access: u32) -> Result<Self> {
        let manager = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) };
        let manager = Service(manager.map_err(|e| error("OpenSCManager", &e))?);
        let wide = Wide::new(name);
        let service = unsafe { OpenServiceW(manager.0, wide.ptr(), access) };
        service.map(Service).map_err(|e| error(&format!("OpenService {name}"), &e))
    }

    fn status(&self) -> Result<SERVICE_STATUS_PROCESS> {
        let mut status = SERVICE_STATUS_PROCESS::default();
        // Safety: a plain structure of integers, written as bytes.
        let bytes =
            unsafe { std::slice::from_raw_parts_mut((&raw mut status).cast::<u8>(), size_of::<SERVICE_STATUS_PROCESS>()) };
        let mut needed = 0;
        unsafe { QueryServiceStatusEx(self.0, SC_STATUS_PROCESS_INFO, Some(bytes), &mut needed) }
            .map_err(|e| error("QueryServiceStatus", &e))?;
        Ok(status)
    }

    /// Waits for a state. The service manager has no blocking wait that also works on Windows
    /// 10's stop of a hanging service, so this looks ten times a second for a few seconds.
    fn wait_for(&self, state: SERVICE_STATUS_CURRENT_STATE, limit: Duration) -> Result<bool> {
        let start = Instant::now();
        loop {
            if self.status()?.dwCurrentState == state {
                return Ok(true);
            }
            if start.elapsed() > limit {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn start(&self, limit: Duration) -> Result<bool> {
        match unsafe { StartServiceW(self.0, None) } {
            Err(e) if e.code() != ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => Err(error("StartService", &e)),
            _ => self.wait_for(SERVICE_RUNNING, limit),
        }
    }

    fn request_stop(&self) -> Result<()> {
        let mut status = SERVICE_STATUS::default();
        match unsafe { ControlService(self.0, SERVICE_CONTROL_STOP, &mut status) } {
            Err(e) if e.code() != ERROR_SERVICE_NOT_ACTIVE.to_hresult() => Err(error("ControlService", &e)),
            _ => Ok(()),
        }
    }
}

/// Needs no rights and never talks to the spooler itself.
pub fn is_running() -> Result<bool> {
    Ok(Service::open(SPOOLER, SERVICE_QUERY_STATUS)?.status()?.dwCurrentState == SERVICE_RUNNING)
}

/// Starts the spooler if it is stopped, also when somebody disabled it.
pub fn ensure_running() -> Result<()> {
    let spooler = Service::open(SPOOLER, SERVICE_QUERY_STATUS | SERVICE_START | SERVICE_CHANGE_CONFIG)?;
    if spooler.status()?.dwCurrentState == SERVICE_RUNNING {
        return Ok(());
    }
    let start = SERVICE_AUTO_START;
    let same = ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE);
    let none = PCWSTR::null();
    unsafe {
        ChangeServiceConfigW(spooler.0, same, start, SERVICE_ERROR(SERVICE_NO_CHANGE), none, none, None, none, none, none, none)
    }
    .map_err(|e| error("ChangeServiceConfig", &e))?;
    if spooler.start(Duration::from_secs(15))? {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::Timeout, "the print spooler did not start within 15 s"))
    }
}

/// Stops the spooler, runs `between`, starts it again whatever `between` said, then starts the
/// services that had to stop with it (Fax and the like).
pub fn restart(between: impl FnOnce() -> Result<()>) -> Result<()> {
    let access = SERVICE_QUERY_STATUS | SERVICE_STOP | SERVICE_ENUMERATE_DEPENDENTS;
    let spooler = Service::open(SPOOLER, access)?;
    let dependents = running_dependents(&spooler)?;
    for name in &dependents {
        let service = Service::open(name, SERVICE_QUERY_STATUS | SERVICE_STOP)?;
        service.request_stop()?;
        service.wait_for(SERVICE_STOPPED, Duration::from_secs(10))?;
    }
    let before = spooler.status()?;
    // A hanging spooler does not even take the request; then only ending its process helps.
    let asked = spooler.request_stop();
    let stopped = match &asked {
        Ok(()) => spooler.wait_for(SERVICE_STOPPED, Duration::from_secs(8))?,
        Err(e) => {
            tracing::warn!("the spooler refuses to stop: {e}");
            false
        }
    };
    if !stopped {
        end_process(&before)?;
        if !spooler.wait_for(SERVICE_STOPPED, Duration::from_secs(8))? {
            // The service manager may have restarted it already, which is just as good.
            let now = spooler.status()?;
            if now.dwCurrentState != SERVICE_RUNNING || now.dwProcessId == before.dwProcessId {
                return Err(internal("the print spooler could not be stopped"));
            }
        }
    }
    let result = between();
    ensure_running()?;
    for name in &dependents {
        // Not worth failing for: printing works again.
        if let Err(e) = Service::open(name, SERVICE_QUERY_STATUS | SERVICE_START).and_then(|s| s.start(Duration::from_secs(5))) {
            tracing::warn!("could not restart {name}: {e}");
        }
    }
    result
}

/// "Windows Image Acquisition", which lets programs scan. Starts it if it was not running.
pub fn restart_scanning() -> Result<()> {
    let service = Service::open("StiSvc", SERVICE_QUERY_STATUS | SERVICE_STOP | SERVICE_START)?;
    service.request_stop()?;
    if !service.wait_for(SERVICE_STOPPED, Duration::from_secs(20))? {
        return Err(internal("the scanner service does not stop"));
    }
    if service.start(Duration::from_secs(15))? {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::Timeout, "the scanner service did not start within 15 s"))
    }
}

fn running_dependents(spooler: &Service) -> Result<Vec<String>> {
    let (mut needed, mut count) = (0u32, 0u32);
    let ask = |buffer: Option<*mut ENUM_SERVICE_STATUSW>, size, needed: &mut u32, count: &mut u32| unsafe {
        EnumDependentServicesW(spooler.0, SERVICE_ACTIVE, buffer, size, needed, count)
    };
    if ask(None, 0, &mut needed, &mut count).is_ok() {
        return Ok(Vec::new());
    }
    // u64 for the alignment the structures need.
    let mut buffer = vec![0u64; needed as usize / 8 + 1];
    ask(Some(buffer.as_mut_ptr().cast()), needed, &mut needed, &mut count).map_err(|e| error("EnumDependentServices", &e))?;
    // Safety: Windows wrote `count` entries.
    let found = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<ENUM_SERVICE_STATUSW>(), count as usize) };
    Ok(found.iter().map(|s| unsafe { super::read(s.lpServiceName) }).collect())
}

/// Ends spoolsv.exe. Only when the process belongs to that service alone.
fn end_process(status: &SERVICE_STATUS_PROCESS) -> Result<()> {
    if status.dwProcessId == 0 {
        return Ok(());
    }
    if !status.dwServiceType.contains(SERVICE_WIN32_OWN_PROCESS) {
        return Err(internal("the print spooler shares its process with other services"));
    }
    allow_debug();
    let process = unsafe { OpenProcess(PROCESS_TERMINATE, false, status.dwProcessId) };
    let process = Handle(process.map_err(|e| error("OpenProcess spoolsv", &e))?);
    unsafe { TerminateProcess(process.0, 1) }.map_err(|e| error("TerminateProcess spoolsv", &e))
}

/// Administrators have this privilege but it is switched off; ending a system process needs it.
/// If it cannot be had, OpenProcess says so.
fn allow_debug() {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token).is_err() {
            return;
        }
        let token = Handle(token);
        let mut id = LUID::default();
        if LookupPrivilegeValueW(PCWSTR::null(), SE_DEBUG_NAME, &mut id).is_ok() {
            let wanted = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: id, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            let _ = AdjustTokenPrivileges(token.0, false, Some(&wanted), 0, None, None);
        }
    }
}
