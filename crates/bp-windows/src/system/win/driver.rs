//! Finding a driver for the machine without admin rights: in Windows, in a folder or file the user
//! chose, in the download folder, and last the class driver from Windows or Microsoft.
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
use super::super::fetch::{Cabinet, Downloads, Problem};
use super::super::model::{Model, CLASS_DRIVER};
use super::super::package::{
    self, has_extension, looks_like_package, search, unpack_driver, Archive, Found, Kind, Part, Slice, Wanted, Zip,
};
use super::super::task::{is_local_inf, is_published_inf, Source};
use super::{
    arch, capped, elevate, error, file_error, microsoft, spooler, system_dir, this_windows, trust, windows_dir, TempDir, Wide,
};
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
use windows::Win32::System::Threading::{WaitForSingleObject, CREATE_NO_WINDOW};
use windows::Win32::UI::Shell::FOLDERID_Downloads;

/// A driver that `task::Setup` can install.
pub struct Driver {
    pub name: String,
    pub source: Source,
    /// See `Model::rank`.
    rank: u8,
    /// The unpacked package; deleted when setup is over.
    _unpacked: Option<TempDir>,
}

impl Driver {
    pub fn new(rank: u8, name: String, source: Source) -> Self {
        Self { name, source, rank, _unpacked: None }
    }

    /// Windows' own driver for the class of machines, not one made for the model.
    pub fn is_class_driver(&self) -> bool {
        self.rank == CLASS_DRIVER
    }
}

fn missing(model: &Model) -> AppError {
    AppError::new(ErrorCode::DriverMissing, format!("no driver for {} on {:?} Windows", model.as_str(), arch()))
}

/// What is looked for, in a form that can move to another thread.
#[derive(Clone)]
pub struct Need {
    pub part: Part,
    pub model: Model,
}

impl Need {
    pub fn printer(model: &Model) -> Self {
        Self { part: Part::Printer, model: model.clone() }
    }
}

fn wanted(need: &Need) -> Wanted<'_> {
    Wanted { part: need.part, model: &need.model, windows: this_windows() }
}

/// What the user should read while this takes long.
pub type Say<'a> = &'a (dyn Fn(&str) + Sync);

/// No driver anywhere, and why Microsoft's could not be had either.
pub struct NotFound {
    pub error: AppError,
    pub download: Option<Problem>,
}

impl From<AppError> for NotFound {
    fn from(error: AppError) -> Self {
        Self { error, download: None }
    }
}

/// Looks in Windows, in what the user chose, in the download folder and at Microsoft (`downloads`),
/// and takes the first driver made for the model. If there is none to be had, the class driver for
/// these machines is good enough: from this Windows if it is there (kept by an upgrade, or
/// installed for another Brother machine), else from Microsoft too.
pub async fn find(
    model: &Model,
    chosen: Option<&Path>,
    downloads: Downloads,
    cancel: &CancellationToken,
    say: Say<'_>,
) -> Result<Driver, NotFound> {
    let mut spare = match in_windows(model).await {
        Some(driver) if !driver.is_class_driver() => return Ok(driver),
        other => other,
    };
    if let Some(path) = chosen {
        let (need, file) = (Need::printer(model), path.to_path_buf());
        // What the user pointed at is taken seriously: its problems are reported.
        match search_for(cancel, move || open_chosen(&file, &need)).await? {
            Some(driver) if !driver.is_class_driver() => return Ok(driver),
            Some(driver) => spare = spare.or(Some(driver)),
            None if has_extension(path, "exe") => {
                say("已開啟 Brother 安裝程式，請依畫面完成");
                match with_brothers_installer(model, path, cancel).await {
                    Err(e) if e.code == ErrorCode::DriverMissing => {}
                    other => return Ok(other?),
                }
            }
            None => {}
        }
    }
    let need = Need::printer(model);
    match search_for(cancel, move || Ok(in_downloads(&need))).await? {
        Some(driver) if !driver.is_class_driver() => return Ok(driver),
        other => spare = spare.or(other),
    }
    let mut failure = NotFound::from(missing(model));
    if let Some(file) = downloads.exact {
        match from_microsoft(Need::printer(model), file, cancel, say).await {
            Err(e) if e.error.code == ErrorCode::DriverMissing => failure = e,
            other => return other,
        }
    }
    let offline = matches!(failure.download, Some(Problem::Offline(_)));
    match (spare, downloads.class) {
        (Some(driver), _) => Ok(driver),
        (None, Some(file)) if !offline => from_microsoft(Need::printer(model), file, cancel, say).await,
        _ => Err(failure),
    }
}

/// The scanner's driver, once the printer's has been found: in the same package, in Windows, or at
/// Microsoft. Ok(None): there is none for this Windows.
pub async fn for_scanner(
    model: &Model,
    printer: &Driver,
    downloads: Downloads,
    cancel: &CancellationToken,
    say: Say<'_>,
) -> Result<Option<Driver>, NotFound> {
    let need = Need { part: Part::Scanner, model: model.clone() };
    let (wish, beside) = (need.clone(), printer.source.clone());
    let near = move || {
        if let Source::Package(inf) = &beside {
            let folder = Path::new(inf).parent();
            if let Some(found) = folder.and_then(|f| search(f, 3, wanted(&wish), true)) {
                return from_found(found, None).map(Some);
            }
        }
        Ok(in_store(&wish))
    };
    if let Some(driver) = search_for(cancel, near).await? {
        return Ok(Some(driver));
    }
    // Only the exact package has it. If the printer had to do with less, that one was not to be had.
    match downloads.exact.filter(|_| !printer.is_class_driver()) {
        Some(file) => from_microsoft(need, file, cancel, say).await.map(Some),
        None => Ok(None),
    }
}

async fn search_for(
    cancel: &CancellationToken,
    work: impl FnOnce() -> Result<Option<Driver>> + Send + 'static,
) -> Result<Option<Driver>> {
    tokio::select! {
        found = capped(Duration::from_secs(10 * 60), work) => found,
        _ = cancel.cancelled() => Err(AppError::cancelled()),
    }
}

/// Downloads one of Microsoft's files and unpacks it.
async fn from_microsoft(
    need: Need,
    file: &'static Cabinet,
    cancel: &CancellationToken,
    say: Say<'_>,
) -> Result<Driver, NotFound> {
    let size = file.size_text();
    say(&format!("正在從 Microsoft 下載驅動程式（{size}）"));
    let progress = |percent: u32| say(&format!("正在從 Microsoft 下載驅動程式（{size}）{percent}%"));
    let failed = |problem: Problem| {
        tracing::warn!("no driver from Microsoft: {problem:?}");
        let mut error = missing(&need.model);
        error.detail = format!("{}; {} gave {problem:?}", error.detail, file.url);
        NotFound { error, download: Some(problem) }
    };
    let fetched = match microsoft::fetch(file, cancel, &progress).await {
        Ok(fetched) => fetched,
        Err(Some(problem)) => return Err(failed(problem)),
        Err(None) => return Err(AppError::cancelled().into()),
    };
    let wanted = need.clone();
    // The download is deleted when this closure ends; what is needed has been unpacked by then.
    match search_for(cancel, move || unpack(&fetched.path, &wanted)).await? {
        Some(driver) => Ok(driver),
        None => Err(failed(Problem::Other("the file could not be unpacked".into()))),
    }
}

/// The best driver the spooler or the driver store has. A tie goes to the spooler.
async fn in_windows(model: &Model) -> Option<Driver> {
    // A stopped spooler is not the end: the driver store can be read without it.
    let installed = in_spooler(model).await;
    if installed.as_ref().is_some_and(|d| !d.is_class_driver()) {
        return installed;
    }
    let need = Need::printer(model);
    let stored = capped(Duration::from_secs(20), move || Ok(in_store(&need))).await.ok().flatten();
    installed.into_iter().chain(stored).min_by_key(|driver| driver.rank)
}

async fn in_spooler(model: &Model) -> Option<Driver> {
    let m = model.clone();
    let found = capped(Duration::from_secs(5), move || installed(&m)).await.ok().flatten();
    found.map(|(rank, name)| Driver::new(rank, name, Source::Installed))
}

/// The best fitting driver the spooler has, with its rank.
pub fn installed(model: &Model) -> Result<Option<(u8, String)>> {
    let names: Vec<String> = spooler::drivers(arch())?.into_iter().map(|d| d.name).collect();
    Ok(model.best(&names).map(|(rank, name)| (rank, name.clone())))
}

/// Windows lists every package in its driver store in its INF folder: its own under their names,
/// added ones as `oem<number>.inf`. The names say nothing reliable, so the files are read; most
/// are out after one look for the maker's name.
pub fn in_store(need: &Need) -> Option<Driver> {
    let folder = windows_dir().join("INF");
    let names = std::fs::read_dir(&folder).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok());
    let published = names.map(|n| n.to_ascii_lowercase()).filter(|n| is_published_inf(n));
    let found = published.filter_map(|name| {
        let path = folder.join(&name);
        package::mentions(&std::fs::read(&path).ok()?, "Brother").then_some(())?;
        let found = package::read_inf(&path, wanted(need), false)?;
        Some((found.rank, found.driver, name))
    });
    let (rank, driver, inf) = found.min()?;
    Some(Driver::new(rank, driver, Source::Store(inf)))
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
    Ok(Driver { name: found.driver, source: Source::Package(path), rank: found.rank, _unpacked: unpacked })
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
pub fn open_chosen(path: &Path, need: &Need) -> Result<Option<Driver>> {
    let info = std::fs::metadata(path).map_err(|e| file_error(path, &e))?;
    if info.is_dir() {
        return match search(path, 8, wanted(need), true) {
            Some(found) => from_found(found, None).map(Some),
            // The folder may hold the download itself.
            None => Ok(packages_in(path, &need.model).into_iter().find_map(|p| unpack(&p, need).ok().flatten())),
        };
    }
    if has_extension(path, "inf") {
        let found = package::read_inf(path, wanted(need), true);
        // The right file in the wrong place: Brother puts one INF per device kind side by side.
        let found = found.or_else(|| search(path.parent()?, 2, wanted(need), true));
        return found.map(|f| from_found(f, None)).transpose();
    }
    unpack(path, need)
}

fn in_downloads(need: &Need) -> Option<Driver> {
    let folder = downloads_folder()?;
    // Unpacked by the user already, or still packed.
    search(&folder, 5, wanted(need), true)
        .and_then(|found| from_found(found, None).ok())
        .or_else(|| packages_in(&folder, &need.model).into_iter().find_map(|path| unpack(&path, need).ok().flatten()))
}

pub fn downloads_folder() -> Option<PathBuf> {
    super::known_folder(&FOLDERID_Downloads)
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

/// Opens Brother's .exe, a .zip or a .cab. Ok(None) when it holds no driver for us that we could get at.
fn unpack(path: &Path, need: &Need) -> Result<Option<Driver>> {
    let mut file = trust::lock(path)?;
    let temp = TempDir::new()?;
    let found = if has_extension(path, "zip") {
        // Not signed as a whole; Windows checks the driver's own signed catalog later.
        let mut zip = Zip::open(&file)
            .ok_or_else(|| AppError::new(ErrorCode::CorruptFile, format!("{} is not a complete ZIP file", path.display())))?;
        unpack_archive(&mut zip, &temp.0, need)
    } else if has_extension(path, "cab") {
        // How Microsoft's Update Catalog hands out drivers. The same goes for the signature.
        unpack_archive(&mut Cab(path), &temp.0, need)
    } else if has_extension(path, "exe") {
        trust::require_brother(path, &file)?;
        unpack_exe(&mut file, &temp.0, need)
    } else {
        return Err(AppError::new(ErrorCode::UnsupportedFile, "expected a folder, .inf, .zip, .cab or Brother's .exe"));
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

pub fn unpack_exe(file: &mut File, dest: &Path, need: &Need) -> io::Result<Option<Found>> {
    if let Some(range) = package::payload(file)? {
        if let Some(mut zip) = Zip::open(Slice::new(&*file, range)) {
            return unpack_archive(&mut zip, dest, need);
        }
    }
    let Some((kind, range)) = package::find_archive(file)? else { return Ok(None) };
    // The tools below want a file of their own.
    let packed = dest.join(if kind == Kind::Cab { "package.cab" } else { "package.7z" });
    file.seek(SeekFrom::Start(0))?;
    io::copy(&mut Slice::new(&*file, range), &mut File::create(&packed)?)?;
    let found = match kind {
        Kind::Cab => unpack_archive(&mut Cab(&packed), dest, need),
        Kind::SevenZip => {
            // Windows 11's tar reads 7-Zip; on Windows 10 it fails and Brother's installer is next.
            let all = dest.join("all");
            std::fs::create_dir(&all)?;
            run(Command::new(system_dir().join("tar.exe")).arg("-xf").arg(&packed).arg("-C").arg(&all))?;
            search(&all, 12, wanted(need), true).map_or_else(|| from_msi(&all, dest, need), |f| Ok(Some(f)))
        }
    };
    let _ = std::fs::remove_file(&packed);
    found
}

fn unpack_archive(archive: &mut dyn Archive, dest: &Path, need: &Need) -> io::Result<Option<Found>> {
    if let Some(found) = unpack_driver(archive, dest, wanted(need))? {
        return Ok(Some(found));
    }
    let all = dest.join("msi");
    archive.unpack(&|name| [".msi", ".cab"].iter().any(|e| name.to_ascii_lowercase().ends_with(e)), &all)?;
    from_msi(&all, dest, need)
}

/// Brother's full packages hold one .msi per printer family, `brprm...` for these machines.
fn from_msi(folder: &Path, dest: &Path, need: &Need) -> io::Result<Option<Found>> {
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
            if let Some(found) = search(&target, 12, wanted(need), true) {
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
    let (start, mut turn) = (Instant::now(), 0);
    while start.elapsed() < Duration::from_secs(30 * 60) {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            _ = cancel.cancelled() => return Err(AppError::cancelled()),
        }
        // Reading the driver store takes a moment, and most installers do not stop there.
        turn += 1;
        let arrived = if turn % 5 == 0 { in_windows(model).await } else { in_spooler(model).await };
        // The class driver may have been there all along; it is not what the installer brings.
        if let Some(driver) = arrived.filter(|d| !d.is_class_driver()) {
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
