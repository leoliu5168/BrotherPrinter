//! One UAC question, one elevated copy of this exe, one operation, then it is gone.
//!
//! ```text
//! app (normal rights)                         elevated copy
//! ---------------------------------------     ------------------------------------------
//! creates \\.\pipe\SwiftPrint-<128 random bits>
//! ShellExecuteEx "runas" itself + arguments ->  decodes the arguments strictly (`task`)
//!                                               opens the pipe for writing only
//! is the client the process I started?          is the server my caller, running my exe?
//! reads reports  <----------------------------  works, reports steps and the result
//! ```
//!
//! - The operation travels only on the command line. It cannot be swapped after the user agreed.
//! - The pipe goes one way. The elevated copy reads nothing from it, so there is nothing to attack
//!   it with, and it connects anonymously, so the pipe's owner cannot borrow its rights.
//! - The pipe admits this user, administrators and SYSTEM, no other computer, and one connection.
//!
//! What this cannot do: SwiftPrint is installed per user, so a program running as the same user
//! could replace the exe itself before Windows asks. That is true of every such installation.
use super::super::task::{self, Caller, Report, Task, FLAG};
use super::repair::{perform, Tell};
use super::{error, internal, random_id, start, system_dir, trust, Handle, Wide};
use bp_types::{AppError, CancellationToken, ErrorCode, Result};
use std::ffi::OsString;
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows::core::{w, PWSTR};
use windows::Win32::Foundation::{LocalFree, ERROR_CANCELLED, HANDLE, HLOCAL, HWND, WAIT_OBJECT_0};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::SECURITY_ANONYMOUS;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
use windows::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessId, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW,
    WaitForSingleObject, INFINITE, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId, SW_HIDE, SW_SHOWNORMAL};

const EXIT_DONE: i32 = 0;
const EXIT_FAILED: i32 = 1;
const EXIT_MALFORMED: i32 = 160;
const EXIT_NOT_ELEVATED: i32 = 161;
const EXIT_NO_CALLER: i32 = 162;

/// Longest report line, see `task::Report`.
const MAX_LINE: u64 = 4096;

fn pipe_path(id: &str) -> String {
    format!(r"\\.\pipe\SwiftPrint-{id}")
}

// ------------------------------------------------------- the elevated side ---

/// Call first thing in `main`, with the arguments after the program name. Some(code) = exit now.
pub fn maybe_run_elevated_task(args: impl IntoIterator<Item = OsString>) -> Option<i32> {
    let mut args = args.into_iter();
    if args.next()? != FLAG {
        return None;
    }
    // From here on libraries come from System32 only, never from the exe's folder or the current one.
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
    let _ = std::env::set_current_dir(system_dir());
    let args: Option<Vec<String>> = args.map(|a| a.into_string().ok()).collect();
    let Some((caller, task)) = args.and_then(|a| task::decode(&a)) else {
        return Some(EXIT_MALFORMED);
    };
    if !trust::is_elevated() {
        return Some(EXIT_NOT_ELEVATED);
    }
    let Ok(mut pipe) = call_back(&caller) else {
        return Some(EXIT_NO_CALLER);
    };
    let mut send = |report: Report| -> Result<()> {
        let last = !matches!(report, Report::Step(..));
        // The app hangs up when the user cancels.
        writeln!(pipe, "{}", report.to_line()).map_err(|_| AppError::cancelled())?;
        if last {
            // Leaving before the app has read the result, or even noticed the connection, would
            // lose it. This waits for the reader and ends at once if the app is gone.
            let _ = pipe.sync_all();
        }
        Ok(())
    };
    // A bug in here must still reach the app as an error.
    let work = std::panic::AssertUnwindSafe(|| perform(&task, &mut send));
    let result = std::panic::catch_unwind(work).unwrap_or_else(|_| Err(internal("the elevated task crashed")));
    Some(match result {
        Ok(()) if send(Report::Done).is_ok() => EXIT_DONE,
        Ok(()) => EXIT_FAILED,
        Err(e) => {
            let _ = send(Report::Failed(e.code, e.detail));
            EXIT_FAILED
        }
    })
}

/// Opens the caller's pipe for writing, if it is the caller's.
fn call_back(caller: &Caller) -> Result<std::fs::File> {
    let path = pipe_path(&caller.pipe);
    let pipe = std::fs::OpenOptions::new().write(true).security_qos_flags(SECURITY_ANONYMOUS.0).open(&path);
    let pipe = pipe.map_err(|e| internal(format!("pipe: {e}")))?;
    let mut server = 0;
    unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut server) }.map_err(|e| error("pipe server", &e))?;
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, server) };
    let process = Handle(process.map_err(|e| error("OpenProcess", &e))?);
    let (theirs, ours) = (image_of(process.0)?, image_of(unsafe { GetCurrentProcess() })?);
    if server == caller.pid && theirs.eq_ignore_ascii_case(&ours) {
        Ok(pipe)
    } else {
        Err(internal("the pipe belongs to another program"))
    }
}

fn image_of(process: HANDLE) -> Result<OsString> {
    use std::os::windows::ffi::OsStringExt;
    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut len) }
        .map_err(|e| error("QueryFullProcessImageName", &e))?;
    Ok(OsString::from_wide(&buffer[..len as usize]))
}

// ------------------------------------------------------------ the app side ---

/// Does the task with admin rights: here if we have them, else in an elevated copy, for which
/// Windows asks the user. Refusing gives `NeedsAdmin`.
pub async fn run(task: Task, cancel: &CancellationToken, mut on_report: impl FnMut(Report)) -> Result<()> {
    if trust::is_elevated() && !relaunch_forced() {
        let (tx, mut reports) = tokio::sync::mpsc::unbounded_channel();
        let (done, result) = tokio::sync::oneshot::channel();
        let work = move || {
            let tell: Tell = &mut |report| tx.send(report).map_err(|_| AppError::cancelled());
            perform(&task, tell)
        };
        start(work, move |result| drop(done.send(result)))?;
        let forward = async {
            while let Some(report) = reports.recv().await {
                on_report(report);
            }
            result.await.unwrap_or_else(|_| Err(internal("the task crashed")))
        };
        return tokio::select! {
            result = forward => result,
            _ = cancel.cancelled() => Err(AppError::cancelled()),
        };
    }
    tokio::select! {
        result = in_elevated_copy(task, on_report) => result,
        // Dropping the pipe tells the copy to stop before its next step.
        _ = cancel.cancelled() => Err(AppError::cancelled()),
    }
}

/// Lets a test on an already elevated CI machine take the long way. It gives nobody any rights:
/// without it the same work is done right here.
fn relaunch_forced() -> bool {
    std::env::var_os("SWIFTPRINT_FORCE_RELAUNCH").is_some()
}

async fn in_elevated_copy(task: Task, mut on_report: impl FnMut(Report)) -> Result<()> {
    let caller = Caller { pipe: random_id(), pid: std::process::id() };
    let arguments = task::encode(&caller, &task)
        .ok_or_else(|| AppError::new(ErrorCode::FileAccess, "the driver's folder path is too long"))?;
    let pipe = open_pipe(&caller.pipe)?;
    let exe = std::env::current_exe().map_err(|e| internal(format!("own path: {e}")))?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    // Takes as long as the user thinks about the question.
    start(move || shell_execute(&exe, Some(&arguments)), move |result| drop(tx.send(result)))?;
    let process = rx.await.unwrap_or_else(|_| Err(internal("ShellExecuteEx crashed")))?;
    let process = Arc::new(process.ok_or_else(|| internal("Windows gave no handle for the elevated copy"))?);
    let mut exit = std::pin::pin!(exit_code(process.clone()));

    tokio::select! {
        biased;
        connected = pipe.connect() => connected.map_err(|e| internal(format!("pipe: {e}")))?,
        code = &mut exit => return Err(internal(format!("the elevated copy ended early with code {}", code?))),
        _ = tokio::time::sleep(Duration::from_secs(60)) => return Err(internal("the elevated copy did not report")),
    }
    let (mut client, expected) = (0, unsafe { GetProcessId(process.0) });
    unsafe { GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle()), &mut client) }.map_err(|e| error("pipe client", &e))?;
    if client != expected || expected == 0 {
        return Err(internal("another program connected to the pipe"));
    }

    let mut lines = BufReader::new(pipe);
    let mut result = None;
    loop {
        let mut line = String::new();
        // The end of the pipe is an error on Windows; both mean that the copy is gone.
        match (&mut lines).take(MAX_LINE).read_line(&mut line).await {
            Ok(1..) if result.is_none() => {}
            _ => break,
        }
        match Report::from_line(line.trim_end_matches(['\r', '\n'])) {
            Some(Report::Done) => result = Some(Ok(())),
            Some(Report::Failed(code, detail)) => result = Some(Err(AppError::new(code, detail))),
            Some(report) => on_report(report),
            None => tracing::warn!("ignored a report that makes no sense"),
        }
    }
    let code = tokio::time::timeout(Duration::from_secs(10), exit).await.unwrap_or(Ok(EXIT_FAILED as u32))?;
    match result {
        Some(Ok(())) if code != EXIT_DONE as u32 => Err(internal(format!("the elevated copy ended with code {code}"))),
        Some(result) => result,
        None => Err(internal(format!("the elevated copy ended with code {code} and no result"))),
    }
}

async fn exit_code(process: Arc<Handle>) -> Result<u32> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let wait = move || {
        let mut code = 0;
        if unsafe { WaitForSingleObject(process.0, INFINITE) } != WAIT_OBJECT_0 {
            return Err(internal("cannot wait for the elevated copy"));
        }
        unsafe { GetExitCodeProcess(process.0, &mut code) }.map_err(|e| error("GetExitCodeProcess", &e))?;
        Ok(code)
    };
    start(wait, move |code| drop(tx.send(code)))?;
    rx.await.unwrap_or_else(|_| Err(internal("waiting for the elevated copy crashed")))
}

fn open_pipe(id: &str) -> Result<NamedPipeServer> {
    let security = Security::from_sddl(&format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{})", user_sid()?))?;
    let mut options = ServerOptions::new();
    options.first_pipe_instance(true).max_instances(1).reject_remote_clients(true);
    options.access_inbound(true).access_outbound(false);
    let mut attributes = security.attributes();
    // Safety: the attributes and the descriptor they point to outlive the call.
    unsafe { options.create_with_security_attributes_raw(pipe_path(id), (&raw mut attributes).cast()) }
        .map_err(|e| internal(format!("cannot create the pipe: {e}")))
}

fn user_sid() -> Result<String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.map_err(|e| error("OpenProcessToken", &e))?;
    let token = Handle(token);
    // TOKEN_USER and the SID behind it; a SID has at most 68 bytes.
    let mut buffer = [0u64; 32];
    let mut size = 0;
    let target = Some(buffer.as_mut_ptr().cast());
    unsafe { GetTokenInformation(token.0, TokenUser, target, size_of_val(&buffer) as u32, &mut size) }
        .map_err(|e| error("GetTokenInformation", &e))?;
    // Safety: Windows filled the buffer with a TOKEN_USER.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    let mut text = PWSTR::null();
    unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) }.map_err(|e| error("ConvertSidToStringSid", &e))?;
    let sid = unsafe { super::read(text) };
    unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
    Ok(sid)
}

/// Access rights for something new, written in Windows' own notation.
pub struct Security(PSECURITY_DESCRIPTOR);

impl Security {
    pub fn from_sddl(text: &str) -> Result<Self> {
        let (wide, mut descriptor) = (Wide::new(text), PSECURITY_DESCRIPTOR::default());
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(wide.ptr(), SDDL_REVISION_1, &mut descriptor, None) }
            .map_err(|e| error("security descriptor", &e))?;
        Ok(Self(descriptor))
    }

    /// Valid as long as `self`.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0 .0,
            bInheritHandle: false.into(),
        }
    }
}

impl Drop for Security {
    fn drop(&mut self) {
        unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
    }
}

/// With `elevated` arguments: starts `file` hidden, with admin rights. Without: opens it like a
/// double click would. The process is None when the shell handed the job to a running program.
pub fn shell_execute(file: &std::path::Path, elevated: Option<&str>) -> Result<Option<Handle>> {
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let (path, folder) = (Wide::path(file), Wide::path(&system_dir()));
    let arguments = Wide::new(elevated.unwrap_or_default());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: own_window(),
        lpVerb: if elevated.is_some() { w!("runas") } else { w!("open") },
        lpFile: path.ptr(),
        lpParameters: arguments.ptr(),
        lpDirectory: folder.ptr(),
        nShow: if elevated.is_some() { SW_HIDE.0 } else { SW_SHOWNORMAL.0 },
        ..Default::default()
    };
    let started = unsafe { ShellExecuteExW(&mut info) };
    unsafe { CoUninitialize() };
    started.map_err(|e| {
        if e.code() == ERROR_CANCELLED.to_hresult() {
            AppError::new(ErrorCode::NeedsAdmin, "the user refused")
        } else {
            error("ShellExecuteEx", &e)
        }
    })?;
    Ok((!info.hProcess.is_invalid()).then(|| Handle(info.hProcess)))
}

/// Windows shows its question in front only if it belongs to the active window.
fn own_window() -> HWND {
    let window = unsafe { GetForegroundWindow() };
    let mut owner = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut owner)) };
    if owner == std::process::id() {
        window
    } else {
        HWND::default()
    }
}
