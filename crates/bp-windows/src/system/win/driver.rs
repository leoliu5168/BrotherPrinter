//! Finding a driver for the machine without admin rights: in Windows, in a folder or file the user
//! chose, in the download folder.
//!
//! How a Brother .exe is opened, honestly:
//! 1. The file is locked against changes and must carry a valid signature of Brother Industries.
//! 2. It is searched for a ZIP, CAB or 7-Zip archive, which is unpacked with our ZIP reader, with
//!    Windows' SetupAPI, or with Windows 11's own tar.exe. Nothing from the package runs for that.
//!    Full packages may keep the driver inside an .msi; `msiexec /a` copies its files out without
//!    installing anything.
//! 3. If none of that works and the user chose the file, Brother's installer is opened visibly, as
//!    if double-clicked, and we wait until the driver has arrived.
//!
//! Which of these applies to the current DCP-1610W package has not been seen on a real PC.
use super::super::model::Model;
use super::super::package::{
    self, has_extension, looks_like_package, search, unpack_driver, Archive, Found, Kind, Slice, Wanted, Zip,
};
use super::super::task::{is_local_inf, Source};
use super::{arch, capped, elevate, error, file_error, spooler, system_dir, trust, windows_build, windows_dir, TempDir, Wide};
use bp_types::{AppError, CancellationToken, ErrorCode, Result};
use std::fs::File;
use std::io::{self, Seek, SeekFrom};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use windows::core::PWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::{WaitForSingleObject, CREATE_NO_WINDOW};
use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

/// A driver that `task::Setup` can install.
pub struct Driver {
    pub name: String,
    pub source: Source,
    /// The unpacked package; deleted when setup is over.
    _unpacked: Option<TempDir>,
}

impl Driver {
    fn new(name: String, source: Source) -> Self {
        Self { name, source, _unpacked: None }
    }
}

fn missing(model: &Model) -> AppError {
    AppError::new(ErrorCode::DriverMissing, format!("no driver for {} on {:?} Windows", model.as_str(), arch()))
}

fn wanted(model: &Model) -> Wanted<'_> {
    Wanted { model, arch: arch(), build: windows_build() }
}

/// What the user should read while this takes long.
pub type Say<'a> = &'a (dyn Fn(&str) + Sync);

pub async fn find(model: &Model, chosen: Option<&Path>, cancel: &CancellationToken, say: Say<'_>) -> Result<Driver> {
    if let Some(driver) = in_windows(model).await {
        return Ok(driver);
    }
    let (m, path) = (model.clone(), chosen.map(Path::to_path_buf));
    let searched = capped(Duration::from_secs(10 * 60), move || match &path {
        // What the user pointed at is taken seriously: its problems are reported.
        Some(path) => open_chosen(path, &m),
        None => Ok(in_downloads(&m)),
    });
    let found = tokio::select! {
        found = searched => found?,
        _ = cancel.cancelled() => return Err(AppError::cancelled()),
    };
    match (found, chosen) {
        (Some(driver), _) => Ok(driver),
        (None, Some(path)) if has_extension(path, "exe") => {
            say("已開啟 Brother 安裝程式，請依畫面完成");
            with_brothers_installer(model, path, cancel).await
        }
        _ => Err(missing(model)),
    }
}

async fn in_windows(model: &Model) -> Option<Driver> {
    let m = model.clone();
    let installed = capped(Duration::from_secs(5), move || installed(&m)).await;
    // A stopped spooler is not the end: the driver store can be read without it.
    if let Ok(Some(name)) = installed {
        return Some(Driver::new(name, Source::Installed));
    }
    let m = model.clone();
    capped(Duration::from_secs(10), move || Ok(in_store(&m))).await.ok().flatten()
}

/// The best fitting driver the spooler has.
pub fn installed(model: &Model) -> Result<Option<String>> {
    let names: Vec<String> = spooler::drivers(arch())?.into_iter().map(|d| d.name).collect();
    Ok(model.best(&names).map(|(_, name)| name.clone()))
}

/// Third-party packages in the driver store are listed as `oem<number>.inf` in Windows' INF folder.
fn in_store(model: &Model) -> Option<Driver> {
    let entries = std::fs::read_dir(windows_dir().join("INF")).ok()?;
    let names = entries.flatten().filter_map(|e| e.file_name().into_string().ok());
    let published = names.map(|n| n.to_ascii_lowercase()).filter(|n| super::super::task::is_published_inf(n));
    let found = published.filter_map(|name| {
        let found = package::read_inf(&windows_dir().join("INF").join(&name), wanted(model), false)?;
        Some((found.rank, found.driver, name))
    });
    let (_, driver, inf) = found.min()?;
    Some(Driver::new(driver, Source::Store(inf)))
}

// ------------------------------------------------------ folders and files ----

fn from_found(found: Found, mut unpacked: Option<TempDir>) -> Result<Driver> {
    let mut inf = found.inf;
    // The elevated copy may not see network drives and only accepts plain local paths.
    if !inf.to_str().is_some_and(is_local_inf) || !is_on_local_disk(&inf) {
        let temp = TempDir::new()?;
        let (Some(from), Some(name)) = (inf.parent(), inf.file_name()) else { return Err(internal_path(&inf)) };
        copy_folder(from, &temp.0, 6).map_err(|e| file_error(from, &e))?;
        inf = temp.0.join(name);
        unpacked = Some(temp);
    }
    let path = inf.to_str().ok_or_else(|| internal_path(&inf))?.to_string();
    Ok(Driver { name: found.driver, source: Source::Package(path), _unpacked: unpacked })
}

fn internal_path(path: &Path) -> AppError {
    AppError::new(ErrorCode::FileAccess, format!("unusable path {}", path.display()))
}

fn is_on_local_disk(path: &Path) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::Win32::System::WindowsProgramming::DRIVE_REMOTE;
    let root: PathBuf = path.components().take(2).collect();
    let wide = Wide::path(&root);
    unsafe { GetDriveTypeW(wide.ptr()) != DRIVE_REMOTE }
}

fn copy_folder(from: &Path, to: &Path, depth: usize) -> io::Result<()> {
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            if depth > 0 {
                std::fs::create_dir(&target)?;
                copy_folder(&entry.path(), &target, depth - 1)?;
            }
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Ok(None): readable, but no driver for this machine in it.
fn open_chosen(path: &Path, model: &Model) -> Result<Option<Driver>> {
    let info = std::fs::metadata(path).map_err(|e| file_error(path, &e))?;
    if info.is_dir() {
        return match search(path, 8, wanted(model), true) {
            Some(found) => from_found(found, None).map(Some),
            // The folder may hold the download itself.
            None => Ok(packages_in(path, model).into_iter().find_map(|p| unpack(&p, model).ok().flatten())),
        };
    }
    if has_extension(path, "inf") {
        let found = package::read_inf(path, wanted(model), true);
        // The right file in the wrong place: Brother puts one INF per device kind side by side.
        let found = found.or_else(|| search(path.parent()?, 2, wanted(model), true));
        return found.map(|f| from_found(f, None)).transpose();
    }
    unpack(path, model)
}

fn in_downloads(model: &Model) -> Option<Driver> {
    let folder = downloads_folder()?;
    // Unpacked by the user already, or still packed.
    search(&folder, 5, wanted(model), true)
        .and_then(|found| from_found(found, None).ok())
        .or_else(|| packages_in(&folder, model).into_iter().find_map(|path| unpack(&path, model).ok().flatten()))
}

pub fn downloads_folder() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let path = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) }.ok()?;
    let folder = std::ffi::OsString::from_wide(unsafe { path.as_wide() }).into();
    unsafe { CoTaskMemFree(Some(path.0.cast())) };
    Some(folder)
}

/// Files that look like Brother's package, newest first.
fn packages_in(folder: &Path, model: &Model) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let info = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
            looks_like_package(entry.file_name().to_str()?, info.len(), model).then_some(())?;
            Some((info.modified().ok(), entry.path()))
        })
        .collect();
    found.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    found.into_iter().map(|(_, path)| path).take(5).collect()
}

// ---------------------------------------------------------------- packages ---

/// Opens Brother's .exe or a .zip. Ok(None) when it holds no driver for us that we could get at.
fn unpack(path: &Path, model: &Model) -> Result<Option<Driver>> {
    let mut file = trust::lock(path)?;
    let temp = TempDir::new()?;
    let found = if has_extension(path, "zip") {
        // Not signed as a whole; Windows checks the driver's own signed catalog later.
        let mut zip = Zip::open(&file)
            .ok_or_else(|| AppError::new(ErrorCode::CorruptFile, format!("{} is not a complete ZIP file", path.display())))?;
        unpack_archive(&mut zip, &temp.0, model)
    } else if has_extension(path, "exe") {
        trust::require_brother(path, &file)?;
        unpack_exe(&mut file, &temp.0, model)
    } else {
        return Err(AppError::new(ErrorCode::UnsupportedFile, "expected a folder, .inf, .zip or Brother's .exe"));
    };
    match found {
        Ok(Some(found)) => from_found(found, Some(temp)).map(Some),
        Ok(None) => Ok(None),
        Err(e) => {
            tracing::warn!("cannot unpack {}: {e}", path.display());
            Ok(None)
        }
    }
}

pub fn unpack_exe(file: &mut File, dest: &Path, model: &Model) -> io::Result<Option<Found>> {
    if let Some(range) = package::payload(file)? {
        if let Some(mut zip) = Zip::open(Slice::new(&*file, range)) {
            return unpack_archive(&mut zip, dest, model);
        }
    }
    let Some((kind, range)) = package::find_archive(file)? else { return Ok(None) };
    // The tools below want a file of their own.
    let packed = dest.join(if kind == Kind::Cab { "package.cab" } else { "package.7z" });
    file.seek(SeekFrom::Start(0))?;
    io::copy(&mut Slice::new(&*file, range), &mut File::create(&packed)?)?;
    let found = match kind {
        Kind::Cab => unpack_archive(&mut Cab(&packed), dest, model),
        Kind::SevenZip => {
            // Windows 11's tar reads 7-Zip; on Windows 10 it fails and Brother's installer is next.
            let all = dest.join("all");
            std::fs::create_dir(&all)?;
            run(Command::new(system_dir().join("tar.exe")).arg("-xf").arg(&packed).arg("-C").arg(&all))?;
            search(&all, 12, wanted(model), true).map_or_else(|| from_msi(&all, dest, model), |f| Ok(Some(f)))
        }
    };
    let _ = std::fs::remove_file(&packed);
    found
}

fn unpack_archive(archive: &mut dyn Archive, dest: &Path, model: &Model) -> io::Result<Option<Found>> {
    if let Some(found) = unpack_driver(archive, dest, wanted(model))? {
        return Ok(Some(found));
    }
    let all = dest.join("msi");
    archive.unpack(&|name| [".msi", ".cab"].iter().any(|e| name.to_ascii_lowercase().ends_with(e)), &all)?;
    from_msi(&all, dest, model)
}

/// Brother's full packages hold one .msi per printer family, `brprm...` for these machines.
fn from_msi(folder: &Path, dest: &Path, model: &Model) -> io::Result<Option<Found>> {
    let mut found = Vec::new();
    collect_msi(folder, 12, &mut found);
    found.sort_by_key(|path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
        ["brprm", "brohl"].iter().position(|prefix| name.starts_with(prefix)).unwrap_or(2)
    });
    for (i, msi) in found.iter().take(4).enumerate() {
        let target = dest.join(format!("msi-{i}"));
        std::fs::create_dir(&target)?;
        let mut property = std::ffi::OsString::from("TARGETDIR=");
        property.push(&target);
        // "/a" copies the files out and installs nothing.
        let copied = run(Command::new(system_dir().join("msiexec.exe")).arg("/a").arg(msi).arg("/qn").arg(property));
        if copied.is_ok() {
            if let Some(found) = search(&target, 12, wanted(model), true) {
                return Ok(Some(found));
            }
        }
    }
    Ok(None)
}

fn collect_msi(folder: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(t) if t.is_dir() && depth > 0 => collect_msi(&entry.path(), depth - 1, found),
            Ok(t) if t.is_file() && has_extension(&entry.path(), "msi") => found.push(entry.path()),
            _ => {}
        }
    }
}

/// One of Windows' own tools, without a console window, for five minutes at most.
fn run(command: &mut Command) -> io::Result<()> {
    let mut child = command.creation_flags(CREATE_NO_WINDOW.0).current_dir(system_dir()).spawn()?;
    let start = Instant::now();
    loop {
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => return Err(io::Error::other(format!("{status}"))),
            None if start.elapsed() > Duration::from_secs(300) => {
                let _ = child.kill();
                return Err(io::ErrorKind::TimedOut.into());
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// A Microsoft cabinet, read by Windows' SetupAPI.
struct Cab<'a>(&'a Path);

struct CabJob<'a> {
    want: &'a dyn Fn(&str) -> bool,
    dest: &'a Path,
}

impl Archive for Cab<'_> {
    fn unpack(&mut self, want: &dyn Fn(&str) -> bool, dest: &Path) -> io::Result<()> {
        let (cab, job) = (Wide::path(self.0), CabJob { want, dest });
        std::fs::create_dir_all(dest)?;
        // Safety: the callback gets `job` back while this call lasts.
        unsafe { SetupIterateCabinetW(cab.ptr(), None, Some(cab_entry), (&raw const job).cast()) }
            .map_err(|e| io::Error::other(error("SetupIterateCabinet", &e).detail))
    }
}

/// # Safety
/// Called by SetupIterateCabinet with the `CabJob` that was passed to it.
unsafe extern "system" fn cab_entry(context: *const core::ffi::c_void, what: u32, first: usize, _second: usize) -> u32 {
    let job = unsafe { &*context.cast::<CabJob>() };
    match what {
        SPFILENOTIFY_FILEINCABINET => {
            let info = unsafe { &mut *(first as *mut FILE_IN_CABINET_INFO_W) };
            let name = unsafe { super::read(PWSTR(info.NameInCabinet.0.cast_mut())) };
            let target = Some(&name).filter(|n| (job.want)(n)).and_then(|n| package::safe_relative(n)).map(|n| job.dest.join(n));
            let Some(target) = target else { return FILEOP_SKIP };
            // The structure has room for 259 characters.
            let fits = target.as_os_str().len() < info.FullTargetName.len() - 1;
            if !fits || target.parent().is_none_or(|p| std::fs::create_dir_all(p).is_err()) {
                return FILEOP_SKIP;
            }
            super::fill_fixed(&mut info.FullTargetName, &target.to_string_lossy());
            FILEOP_DOIT
        }
        // A package that needs a second disk is not complete.
        SPFILENOTIFY_NEEDNEWCABINET => ERROR_FILE_NOT_FOUND.0,
        _ => 0,
    }
}

// ---------------------------------------------------- Brother's installer ----

/// Opens the installer the user chose, on the desktop where it can be seen, and waits until Windows
/// has the driver. It asks for admin rights itself.
async fn with_brothers_installer(model: &Model, path: &Path, cancel: &CancellationToken) -> Result<Driver> {
    let exe = path.to_path_buf();
    let process = capped(Duration::from_secs(5 * 60), move || {
        // Checked again under a lock, so that exactly the signed file is started.
        let file = trust::lock(&exe)?;
        trust::require_brother(&exe, &file)?;
        elevate::shell_execute(&exe, None)
    })
    .await?;
    let mut closed: Option<Instant> = None;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30 * 60) {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            _ = cancel.cancelled() => return Err(AppError::cancelled()),
        }
        if let Some(driver) = in_windows(model).await {
            return Ok(driver);
        }
        let running = process.as_ref().is_some_and(|p| unsafe { WaitForSingleObject(p.0, 0) }.0 != 0);
        // Self-extractors start the real installer and end; give that one time to do its work.
        if !running && closed.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(10 * 60) {
            break;
        }
    }
    Err(missing(model))
}
