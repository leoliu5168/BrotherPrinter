//! The Office process that COM started for us, so that a hung one can be ended by its id.
use super::{started_by_com, Process};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible};

/// Everything running in this user's session, and the service hosts that start COM servers.
pub fn list() -> Vec<Process> {
    let session = |id| {
        let mut session = 0;
        // SAFETY: writes one u32.
        unsafe { ProcessIdToSessionId(id, &mut session) }.ok().map(|()| session)
    };
    // SAFETY: no preconditions.
    let ours = session(unsafe { GetCurrentProcessId() });
    let mut found = Vec::new();
    // SAFETY: the snapshot is a fresh handle, closed by `snapshot`; `entry` carries its own size.
    unsafe {
        let Ok(raw) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let snapshot = OwnedHandle::from_raw_handle(raw.0);
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(handle(&snapshot), &mut entry);
        while more.is_ok() {
            let length = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            let exe = String::from_utf16_lossy(&entry.szExeFile[..length]).to_lowercase();
            if exe == "svchost.exe" || session(entry.th32ProcessID) == ours {
                found.push(Process { id: entry.th32ProcessID, parent: entry.th32ParentProcessID, exe });
            }
            more = Process32NextW(handle(&snapshot), &mut entry);
        }
    }
    found
}

/// The process that owns a window.
pub fn of_window(window: i32) -> Option<u32> {
    let mut id = 0;
    // SAFETY: any value is allowed as window; an invalid one leaves `id` at 0.
    unsafe { GetWindowThreadProcessId(HWND(window as isize as *mut _), Some(&mut id)) };
    (id != 0).then_some(id)
}

/// What to end should Office hang.
pub enum Suspect {
    /// COM is still starting it; this is what ran before.
    Starting(Vec<Process>),
    Started(Started),
}

impl Suspect {
    /// Ends the process unless the user is working in it by now.
    pub fn end(self, exe: &str) {
        let started = match self {
            Self::Started(started) => Some(started),
            Self::Starting(before) => started_by_com(&before, &list(), exe).and_then(|id| Started::open(id, exe)),
        };
        match started {
            Some(started) if started.has_visible_window() => started.release(),
            Some(started) => {
                tracing::warn!("{exe} (process {}) does not respond, ending it", started.id);
                started.terminate();
            }
            None => tracing::warn!("{exe} does not respond and is not certain to be ours, leaving it"),
        }
    }
}

pub struct Started {
    id: u32,
    process: OwnedHandle,
    /// Ends the process should this program exit first; otherwise a hidden Office would stay
    /// behind until the user logs off.
    job: Option<OwnedHandle>,
}

impl Started {
    /// Holds on to the process, so that its id cannot be given to another one.
    pub fn open(id: u32, exe: &str) -> Option<Self> {
        let access = PROCESS_TERMINATE | PROCESS_SET_QUOTA | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        // SAFETY: a fresh handle, closed by OwnedHandle.
        let process = unsafe { OwnedHandle::from_raw_handle(OpenProcess(access, false, id).ok()?.0) };
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        // SAFETY: `length` is the size of `path` and becomes the length of the text.
        unsafe { QueryFullProcessImageNameW(handle(&process), PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length) }
            .ok()?;
        let path = String::from_utf16_lossy(&path[..length as usize]).to_lowercase();
        if path.rsplit('\\').next() != Some(exe) {
            return None;
        }
        let job = end_with_us(&process).inspect_err(|e| tracing::debug!("no job for {exe}: {e}")).ok();
        Some(Self { id, process, job })
    }

    /// A second handle for waiting without holding a lock.
    pub fn waiter(&self) -> Option<Waiter> {
        self.process.try_clone().ok().map(Waiter)
    }

    fn terminate(&self) {
        // SAFETY: the handle was opened for this.
        if let Err(e) = unsafe { TerminateProcess(handle(&self.process), 1) } {
            tracing::warn!("cannot end process {}: {e}", self.id);
        }
    }

    /// Lets the process outlive this program: the user has taken it over.
    pub fn release(self) {
        if let Some(job) = &self.job {
            if let Err(e) = set_limits(job, JOB_OBJECT_LIMIT::default()) {
                // Closing the last handle would end the user's Office now. Leaking it postpones
                // that until this program exits.
                tracing::warn!("cannot release process {}: {e}", self.id);
                std::mem::forget(self);
            }
        }
    }

    /// Office starts hidden and we never show it, so a visible main window means that the user
    /// opened a document of their own and Windows handed it to this instance.
    fn has_visible_window(&self) -> bool {
        let mut search = (self.id, false);
        // SAFETY: `search` outlives the enumeration, which happens on this thread.
        let _ = unsafe { EnumWindows(Some(is_main_window), LPARAM(&raw mut search as isize)) };
        search.1
    }
}

pub struct Waiter(OwnedHandle);

impl Waiter {
    pub fn wait(&self, limit: Duration) -> bool {
        // SAFETY: the handle allows waiting (PROCESS_SYNCHRONIZE).
        unsafe { WaitForSingleObject(handle(&self.0), limit.as_millis() as u32) == WAIT_OBJECT_0 }
    }
}

unsafe extern "system" fn is_main_window(window: HWND, search: LPARAM) -> BOOL {
    // SAFETY: `search` is the tuple in `has_visible_window`, used by nobody else meanwhile.
    let (id, found) = unsafe { &mut *(search.0 as *mut (u32, bool)) };
    let (mut owner, mut class) = (0, [0u16; 32]);
    // SAFETY: plain queries about a window; a vanished one yields zeros.
    let length = unsafe {
        GetWindowThreadProcessId(window, Some(&mut owner));
        if owner != *id || !IsWindowVisible(window).as_bool() {
            return true.into();
        }
        GetClassNameW(window, &mut class)
    };
    let class = String::from_utf16_lossy(&class[..length.max(0) as usize]);
    // Word, Excel, PowerPoint ("PPTFrameClass", "PP12FrameClass"...). Dialogs do not count.
    *found = class == "OpusApp" || class == "XLMAIN" || (class.starts_with("PP") && class.ends_with("FrameClass"));
    (!*found).into()
}

fn end_with_us(process: &OwnedHandle) -> windows::core::Result<OwnedHandle> {
    // SAFETY: a fresh handle, closed by OwnedHandle. It is not inheritable, so it is closed for
    // good when this program ends.
    let job = unsafe { OwnedHandle::from_raw_handle(CreateJobObjectW(None, None)?.0) };
    // Programs that Office starts stay out of it: the 64-bit print helper serves other programs too.
    set_limits(&job, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK)?;
    // SAFETY: both handles are open.
    unsafe { AssignProcessToJobObject(handle(&job), handle(process)) }?;
    Ok(job)
}

fn set_limits(job: &OwnedHandle, flags: JOB_OBJECT_LIMIT) -> windows::core::Result<()> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = flags;
    // SAFETY: pointer and size describe `limits`, the structure that belongs to this class.
    unsafe {
        SetInformationJobObject(
            handle(job),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )
    }
}

fn handle(owned: &OwnedHandle) -> HANDLE {
    HANDLE(owned.as_raw_handle())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    /// Stands in for Office: does nothing for a minute.
    fn child() -> Child {
        Command::new("ping").args(["-n", "60", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap()
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn lists_processes_with_their_parents() {
        let mut ping = child();
        let found = list().into_iter().find(|p| p.id == ping.id()).unwrap();
        assert_eq!((found.parent, found.exe.as_str()), (std::process::id(), "ping.exe"));
        // Not started by a service host, so it would never be taken for ours.
        assert_eq!(started_by_com(&[], &list(), "ping.exe"), None);
        ping.kill().unwrap();
        ping.wait().unwrap();
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn ends_only_the_process_it_was_given() {
        let (mut ours, mut other) = (child(), child());
        assert!(Started::open(ours.id(), "winword.exe").is_none());
        let started = Started::open(ours.id(), "ping.exe").unwrap();
        let waiter = started.waiter().unwrap();
        assert!(!started.has_visible_window());
        assert!(!waiter.wait(Duration::from_millis(50)));
        Suspect::Started(started).end("ping.exe");
        assert!(waiter.wait(Duration::from_secs(10)));
        assert_eq!(ours.wait().unwrap().code(), Some(1));
        assert!(other.try_wait().unwrap().is_none());
        other.kill().unwrap();
        other.wait().unwrap();
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn a_forgotten_process_ends_with_us_and_a_released_one_does_not() {
        let mut forgotten = child();
        let started = Started::open(forgotten.id(), "ping.exe").unwrap();
        assert!(started.job.is_some());
        let waiter = started.waiter().unwrap();
        drop(started);
        assert!(waiter.wait(Duration::from_secs(10)));
        forgotten.wait().unwrap();

        let mut released = child();
        Started::open(released.id(), "ping.exe").unwrap().release();
        std::thread::sleep(Duration::from_millis(300));
        assert!(released.try_wait().unwrap().is_none());
        released.kill().unwrap();
        released.wait().unwrap();
    }
}
