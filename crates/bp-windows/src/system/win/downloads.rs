//! Waits for the driver package to arrive in the user's download folder.
use super::super::model::{Model, DEFAULT_MODEL};
use super::super::package::{has_extension, looks_like_package};
use super::{driver, error, trust, Handle, Wide};
use bp_types::{CancellationToken, Result};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::mpsc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

/// Yields a Brother driver package for this machine as soon as its download is complete. Costs
/// nothing while nothing happens: Windows reports changes of the folder. Needs a tokio runtime.
pub fn watch_downloads(cancel: CancellationToken) -> mpsc::Receiver<PathBuf> {
    let (tx, rx) = mpsc::channel(4);
    let (Ok(runtime), Ok(stop)) = (tokio::runtime::Handle::try_current(), event()) else { return rx };
    let stop = std::sync::Arc::new(stop);
    let (stopper, closed) = (stop.clone(), tx.clone());
    runtime.spawn(async move {
        tokio::select! {
            _ = cancel.cancelled() => {}
            _ = closed.closed() => {}
        }
        let _ = unsafe { SetEvent(stopper.0) };
    });
    let _ = std::thread::Builder::new().name("downloads".into()).spawn(move || {
        if let Some(folder) = driver::downloads_folder() {
            if let Err(e) = watch(&folder, &stop, &tx) {
                tracing::warn!("cannot watch {}: {e}", folder.display());
            }
        }
    });
    rx
}

pub fn event() -> Result<Handle> {
    unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map(Handle).map_err(|e| error("CreateEvent", &e))
}

/// A file that looks right but may still be growing.
struct Candidate {
    path: PathBuf,
    size: u64,
    since: Instant,
}

/// How long a file must stay the same before it counts as finished.
const QUIET: Duration = Duration::from_millis(800);

/// Blocks until `stop` is set.
pub fn watch(folder: &Path, stop: &Handle, found: &mpsc::Sender<PathBuf>) -> Result<()> {
    let model = Model::of_printer(DEFAULT_MODEL);
    let wide = Wide::path(folder);
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED;
    let directory = unsafe { CreateFileW(wide.ptr(), FILE_LIST_DIRECTORY.0, share, None, OPEN_EXISTING, flags, None) };
    let directory = Handle(directory.map_err(|e| error("open the download folder", &e))?);
    let changed = event()?;
    // u32 for the alignment of FILE_NOTIFY_INFORMATION.
    let mut buffer = vec![0u32; 16 * 1024];
    let mut request = OVERLAPPED { hEvent: changed.0, ..Default::default() };
    // Before the first look around, so that nothing slips through in between.
    listen(&directory, &mut buffer, &mut request)?;
    let mut candidates: Vec<Candidate> = Vec::new();
    // A download that finished while the user was still reading the instructions.
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let fresh = entry.metadata().ok().and_then(|m| SystemTime::now().duration_since(m.modified().ok()?).ok());
        if fresh.is_some_and(|age| age < Duration::from_secs(10)) {
            consider(entry.path(), &mut candidates, &model);
        }
    }
    let result = loop {
        // Only a file that is about to be finished needs a clock.
        let patience = if candidates.is_empty() { INFINITE } else { QUIET.as_millis() as u32 / 2 };
        let happened = unsafe { WaitForMultipleObjects(&[stop.0, changed.0], false, patience) };
        if happened == WAIT_OBJECT_0 {
            break Ok(());
        } else if happened.0 == WAIT_OBJECT_0.0 + 1 {
            let mut length = 0;
            if let Err(e) = unsafe { GetOverlappedResult(directory.0, &request, &mut length, false) } {
                return Err(error("ReadDirectoryChanges", &e));
            }
            // Zero bytes: too much happened to list it. The next change tells again.
            for name in names(&buffer, length as usize) {
                consider(folder.join(name), &mut candidates, &model);
            }
            listen(&directory, &mut buffer, &mut request)?;
        } else if happened != WAIT_TIMEOUT {
            break Err(super::internal("waiting for downloads failed"));
        }
        let mut finished = Vec::new();
        candidates.retain_mut(|candidate| match candidate.state() {
            State::Growing => true,
            State::Gone => false,
            State::Finished => {
                finished.push(candidate.path.clone());
                false
            }
        });
        for path in finished.into_iter().filter(|path| is_from_brother(path)) {
            tracing::info!("driver package arrived: {}", path.display());
            if found.blocking_send(path).is_err() {
                break;
            }
        }
    };
    // Windows writes into `buffer` and `request` until the request has ended.
    unsafe {
        let _ = CancelIoEx(directory.0, Some(&request));
        let _ = GetOverlappedResult(directory.0, &request, &mut 0, true);
    }
    result
}

fn listen(directory: &Handle, buffer: &mut [u32], request: &mut OVERLAPPED) -> Result<()> {
    let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE;
    let size = size_of_val(buffer) as u32;
    let data = buffer.as_mut_ptr().cast();
    unsafe { ReadDirectoryChangesW(directory.0, data, size, false, what, None, Some(request), None) }
        .map_err(|e| error("ReadDirectoryChanges", &e))
}

/// File names out of a chain of FILE_NOTIFY_INFORMATION.
fn names(buffer: &[u32], length: usize) -> Vec<std::ffi::OsString> {
    const HEAD: usize = std::mem::offset_of!(FILE_NOTIFY_INFORMATION, FileName);
    let mut names = Vec::new();
    let mut at = 0usize;
    while at + HEAD <= length.min(size_of_val(buffer)) {
        // Safety: inside the buffer and aligned to 4, as Windows promises for NextEntryOffset.
        let (next, bytes, name) = unsafe {
            let entry = buffer.as_ptr().cast::<u8>().add(at);
            let info = entry.cast::<FILE_NOTIFY_INFORMATION>();
            ((*info).NextEntryOffset as usize, (*info).FileNameLength as usize, entry.add(HEAD).cast::<u16>())
        };
        if at + HEAD + bytes <= size_of_val(buffer) {
            names.push(std::ffi::OsString::from_wide(unsafe { std::slice::from_raw_parts(name, bytes / 2) }));
        }
        if next == 0 {
            break;
        }
        at += next;
    }
    names
}

fn consider(path: PathBuf, candidates: &mut Vec<Candidate>, model: &Model) {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    // The name alone; the size is judged once the file is complete.
    if looks_like_package(name, 100 << 20, model) && !candidates.iter().any(|c| c.path == path) {
        candidates.push(Candidate { path, size: 0, since: Instant::now() });
    }
}

enum State {
    Growing,
    Finished,
    Gone,
}

impl Candidate {
    fn state(&mut self) -> State {
        let Ok(info) = std::fs::metadata(&self.path) else { return State::Gone };
        if info.len() != self.size {
            (self.size, self.since) = (info.len(), Instant::now());
            return State::Growing;
        }
        // Browsers put an empty file in place first and may leave it for long.
        if self.size == 0 {
            return if self.since.elapsed() > Duration::from_secs(60) { State::Gone } else { State::Growing };
        }
        // Whoever still writes keeps us from locking it.
        if self.since.elapsed() < QUIET || trust::lock(&self.path).is_err() {
            return State::Growing;
        }
        let name = self.path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if looks_like_package(name, self.size, &Model::of_printer(DEFAULT_MODEL)) {
            State::Finished
        } else {
            State::Gone
        }
    }
}

/// An .exe must be signed by Brother. A .zip has no signature; its driver is checked later.
fn is_from_brother(path: &Path) -> bool {
    let signed = || trust::lock(path).and_then(|file| trust::require_brother(path, &file));
    has_extension(path, "zip") || signed().inspect_err(|e| tracing::warn!("ignored a download: {e}")).is_ok()
}
