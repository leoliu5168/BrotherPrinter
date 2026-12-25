//! Everything that changes Windows for all users. Runs in the elevated copy of the app (or in the
//! app itself when that already has admin rights) and trusts nothing it is told: a queue is only
//! touched if it is our printer's, a driver only installed if its INF names our machine.
use super::super::model::{free_name, names_other_address, pick_reusable, Link, Model, Queue};
use super::super::package::{read_inf, Found, Part, Wanted};
use super::super::task::{Note, Report, Setup, Source, Task};
use super::elevate::Security;
use super::spooler::DriverInfo;
use super::{
    arch, error, file_error, internal, random_id, scanner, service, spooler, this_windows, trust, windows_dir, within, Wide,
};
use bp_types::{AppError, CheckOutcome, ErrorCode, Result, SetupStepId};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::SetupGetInfDriverStoreLocationW;
use windows::Win32::Storage::FileSystem::CreateDirectoryW;

const CALL: Duration = Duration::from_secs(8);

/// Passes a report on. Err means nobody is listening any more: stop at the next safe point.
pub type Tell<'a> = &'a mut dyn FnMut(Report) -> Result<()>;

pub fn perform(task: &Task, tell: Tell) -> Result<()> {
    match task {
        Task::RestartSpooler => {
            service::restart(|| Ok(()))?;
            within(Duration::from_secs(15), spooler::ping)
        }
        Task::ClearQueue { queue, model, ip } => {
            service::ensure_running()?;
            clear_jobs(&own_queue(queue, model, *ip)?.name)
        }
        Task::Reconnect { queue, model, ip, port } => {
            service::ensure_running()?;
            reconnect(&own_queue(queue, model, *ip)?, model, *ip, port)?;
            // The scanner of the same machine has moved with it.
            scanner::follow(&scanner::Target { model: model.clone(), ip: *ip })
        }
        Task::Setup(setup) => set_up(setup, tell),
    }
}

/// Asks the spooler; one that does not answer is restarted once and asked again.
fn insist<T: Send + 'static>(limit: Duration, work: impl Fn() -> Result<T> + Clone + Send + 'static) -> Result<T> {
    match within(limit, work.clone()) {
        Err(e) if e.code == ErrorCode::Timeout => {
            tracing::warn!("restarting the spooler: it does not answer");
            service::restart(|| Ok(()))?;
            within(limit, work)
        }
        other => other,
    }
}

/// The elevated copy never works on a queue just because it was told its name.
fn own_queue(name: &str, model: &Model, ip: Ipv4Addr) -> Result<Queue> {
    let wanted = name.to_string();
    let queue = insist(CALL, move || spooler::queue(&wanted))?;
    let queue = queue.ok_or_else(|| internal(format!("no printer called {name}")))?;
    if queue.belongs_to(model, Some(ip)) {
        Ok(queue)
    } else {
        Err(internal(format!("{name} is not a queue of the {}", model.as_str())))
    }
}

// ------------------------------------------------------------------- jobs ----

/// Deletes all jobs of one queue. Jobs that hang in "Deleting" survive that: their files are then
/// removed while the spooler is stopped. Other printers' jobs have other numbers and stay.
pub fn clear_jobs(queue: &str) -> Result<()> {
    let name = queue.to_string();
    insist(CALL, move || spooler::purge(&name))?;
    if wait_until_empty(queue)? {
        return Ok(());
    }
    let name = queue.to_string();
    let (left, folder) = within(CALL, move || Ok((spooler::jobs(&name)?, spooler::spool_folder()?)))?;
    service::restart(|| {
        for file in left.iter().flat_map(|job| job_files(job.id)).map(|name| folder.join(name)) {
            match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(file_error(&file, &e)),
                _ => {}
            }
        }
        Ok(())
    })?;
    if wait_until_empty(queue)? {
        Ok(())
    } else {
        Err(internal(format!("jobs of {queue} survived a spooler restart")))
    }
}

fn wait_until_empty(queue: &str) -> Result<bool> {
    let start = Instant::now();
    loop {
        let name = queue.to_string();
        if insist(CALL, move || spooler::jobs(&name))?.is_empty() {
            return Ok(true);
        }
        if start.elapsed() > Duration::from_secs(3) {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// How the spooler names a job's data and its description, with and without the printer pool prefix.
fn job_files(id: u32) -> [String; 4] {
    [format!("{id:05}.SPL"), format!("{id:05}.SHD"), format!("FP{id:05}.SPL"), format!("FP{id:05}.SHD")]
}

// ------------------------------------------------------------------- port ----

/// Makes the queue print to `ip` and accept jobs again. Its name and settings stay.
pub fn reconnect(queue: &Queue, model: &Model, ip: Ipv4Addr, new_port: &str) -> Result<()> {
    // A queue on USB has nothing to do with the network; it is only switched on.
    if queue.link != Link::Other && !queue.is_wired_to(ip) {
        let (port, all) = (queue.port.clone(), insist(CALL, spooler::queues)?);
        // Another machine's queue may share the port; it must keep its address.
        let shared = all.iter().any(|q| q.port == port && q.name != queue.name && !q.belongs_to(model, Some(ip)));
        let keep = matches!(queue.link, Link::Tcp { .. }) && !shared && !names_other_address(&port, ip);
        if keep {
            insist(CALL, move || spooler::set_tcp_port(&port, ip))?;
        } else {
            let (name, port) = (queue.name.clone(), new_port.to_string());
            insist(CALL, move || {
                spooler::set_tcp_port(&port, ip)?;
                spooler::rewire(&name, &port, None)
            })?;
        }
    }
    let on = queue.clone();
    insist(CALL, move || spooler::resume(&on))?;
    let look = || {
        let name = queue.name.clone();
        insist(CALL, move || spooler::queue(&name))?.ok_or_else(|| internal("the queue is gone"))
    };
    let mut now = look()?;
    if queue.reported_offline() {
        // The mark came from the old address or the old status query. If it does not go away with
        // its cause, a fresh spooler forgets it.
        let start = Instant::now();
        while now.reported_offline() && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(200));
            now = look()?;
        }
        if now.reported_offline() {
            service::restart(|| Ok(()))?;
            now = look()?;
        }
    }
    if now.work_offline || now.paused() || (now.link != Link::Other && !now.is_wired_to(ip)) {
        return Err(internal(format!("still not right after the repair: {now:?}")));
    }
    Ok(())
}

// ------------------------------------------------------------------ setup ----

/// Safe to repeat: whatever is there already is kept or repaired, never doubled.
fn set_up(setup: &Setup, tell: Tell) -> Result<()> {
    // Printer and scanner usually come in one package, which is copied once.
    let mut staging = None;
    let driver = step(SetupStepId::InstallDriver, tell, || {
        service::ensure_running()?;
        insist(Duration::from_secs(15), spooler::ping)?;
        install_driver(setup, &mut staging)
    })?;
    let (port, existing) = step(SetupStepId::CreatePort, tell, || {
        let queues = insist(CALL, spooler::queues)?;
        let existing = pick_reusable(&queues, &setup.model, setup.ip).cloned();
        match existing {
            Some(queue) if queue.is_wired_to(setup.ip) => Ok(((queue.port.clone(), Some(queue)), Note::AlreadyThere)),
            Some(queue) => {
                reconnect(&queue, &setup.model, setup.ip, &setup.port)?;
                let name = queue.name.clone();
                let queue = within(CALL, move || spooler::queue(&name))?;
                Ok(((queue.as_ref().map_or(String::new(), |q| q.port.clone()), queue), Note::Repaired))
            }
            None => {
                let (port, ip) = (setup.port.clone(), setup.ip);
                insist(CALL, move || spooler::set_tcp_port(&port, ip))?;
                Ok(((setup.port.clone(), None), Note::None))
            }
        }
    })?;
    step(SetupStepId::AddPrinter, tell, || match &existing {
        Some(queue) => {
            // From the class driver, or somebody else's driver on our address, to a better one.
            if queue.would_gain_from(&driver.name, &setup.model) {
                let (name, port, driver) = (queue.name.clone(), port.clone(), driver.clone());
                insist(LOADING, move || spooler::rewire(&name, &port, Some(&driver)))?;
                use_a4(&queue.name);
            }
            let queue = queue.clone();
            insist(CALL, move || spooler::resume(&queue))?;
            Ok(((), Note::AlreadyThere))
        }
        None => {
            let (wanted, port, driver) = (setup.name.clone(), port.clone(), driver.clone());
            let name = insist(LOADING, move || {
                let queues = spooler::queues()?;
                // From the first try, if the spooler was slow and has been asked twice.
                if let Some(queue) = queues.iter().find(|q| q.port == port && q.driver == driver.name) {
                    return Ok(queue.name.clone());
                }
                let name = free_name(&wanted, &queues);
                spooler::add_queue(&name, &port, &driver).map(|()| name)
            })?;
            use_a4(&name);
            Ok(((), Note::None))
        }
    })?;
    if let Some(source) = &setup.scanner {
        tell(Report::Step(SetupStepId::InstallScanner, CheckOutcome::Running, Note::None))?;
        // The printer is done and stays, whatever happens here.
        tell(match install_scanner(setup, source, &mut staging) {
            Ok(true) => Report::Step(SetupStepId::InstallScanner, CheckOutcome::Pass, Note::AlreadyThere),
            Ok(false) => Report::Step(SetupStepId::InstallScanner, CheckOutcome::Pass, Note::None),
            Err(e) => Report::NoScanner(e.code, e.detail),
        })?;
    }
    Ok(())
}

/// The first queue of a driver loads it, which takes its time on a slow disk.
const LOADING: Duration = Duration::from_secs(60);

/// Only for a new driver on a queue: a paper the user chose later stays. A driver that does not
/// want it is no reason to fail: every program lets the user choose the paper.
pub fn use_a4(queue: &str) {
    let name = queue.to_string();
    if let Err(e) = within(LOADING, move || spooler::prefer_a4(&name)) {
        tracing::warn!("the default paper stays as it is: {e}");
    }
}

fn step<T>(id: SetupStepId, tell: Tell, work: impl FnOnce() -> Result<(T, Note)>) -> Result<T> {
    tell(Report::Step(id, CheckOutcome::Running, Note::None))?;
    match work() {
        Ok((value, note)) => {
            tell(Report::Step(id, CheckOutcome::Pass, note))?;
            Ok(value)
        }
        Err(e) => {
            let _ = tell(Report::Step(id, CheckOutcome::Fail, Note::None));
            Err(e)
        }
    }
}

/// How long Windows may take, including its own question whether to trust the driver's publisher.
const DRIVER: Duration = Duration::from_secs(5 * 60);

pub fn install_driver(setup: &Setup, staging: &mut Option<Staging>) -> Result<(DriverInfo, Note)> {
    let installed = || -> Result<Option<DriverInfo>> {
        let drivers = insist(CALL, || spooler::drivers(arch()))?;
        Ok(drivers.into_iter().find(|d| d.name == setup.driver))
    };
    if let Some(driver) = installed()? {
        return Ok((driver, Note::AlreadyThere));
    }
    let name = setup.driver.clone();
    match &setup.source {
        Source::Installed => return Err(AppError::new(ErrorCode::DriverMissing, format!("{name} is not installed"))),
        Source::Store(published) => {
            let inf = windows_dir().join("INF").join(published);
            check_inf(&inf, setup, Part::Printer)?;
            let stored = driver_store_path(&inf);
            let added = published.starts_with("oem");
            within(DRIVER, move || match stored.and_then(|inf| spooler::install_driver(Some(&inf), &name, arch())) {
                // For what comes with Windows, Windows also finds the package by the driver's name.
                Err(e) if !added => spooler::install_driver(None, &name, arch()).map_err(|_| e),
                other => other,
            })?;
        }
        Source::Package(inf) => {
            let inf = checked_copy(Path::new(inf), setup, Part::Printer, staging)?;
            within(DRIVER, move || {
                let stored = spooler::upload_driver(&inf, arch())?;
                spooler::install_driver(Some(&stored), &name, arch())
            })?;
        }
    }
    let driver = installed()?.ok_or_else(|| internal(format!("Windows installed no {}", setup.driver)))?;
    Ok((driver, Note::None))
}

/// True: the device was there and has been brought up to date.
fn install_scanner(setup: &Setup, source: &Source, staging: &mut Option<Staging>) -> Result<bool> {
    let inf = match source {
        Source::Installed => None,
        Source::Store(published) => {
            let inf = windows_dir().join("INF").join(published);
            check_inf(&inf, setup, Part::Scanner)?;
            Some(inf)
        }
        Source::Package(inf) => Some(checked_copy(Path::new(inf), setup, Part::Scanner, staging)?),
    };
    let target = scanner::Target { model: setup.model.clone(), ip: setup.ip };
    within(DRIVER, move || scanner::install(&target, inf.as_deref()))
}

/// An INF in a copy of its package that only administrators can change: what is checked is what is
/// used. The package must carry a trusted catalog.
fn checked_copy(inf: &Path, setup: &Setup, part: Part, staging: &mut Option<Staging>) -> Result<PathBuf> {
    let (Some(folder), Some(name)) = (inf.parent(), inf.file_name()) else {
        return Err(AppError::new(ErrorCode::FileAccess, "not a file path"));
    };
    let staged = match staging.take().filter(|s| s.source == folder) {
        Some(same) => staging.insert(same),
        None => staging.insert(Staging::copy_of(folder)?),
    };
    let inf = staged.dir.join(name);
    let found = check_inf(&inf, setup, part)?;
    let catalog = found.catalog.ok_or_else(|| AppError::new(ErrorCode::CorruptFile, "no signed catalog"))?;
    trust::require_driver_catalog(&catalog)?;
    Ok(inf)
}

/// The INF must be a driver for this very model and this Windows, and a printer's the one announced.
fn check_inf(inf: &Path, setup: &Setup, part: Part) -> Result<Found> {
    let wanted = Wanted { part, model: &setup.model, windows: this_windows() };
    read_inf(inf, wanted, false).filter(|found| part == Part::Scanner || found.driver == setup.driver).ok_or_else(|| {
        let what = if part == Part::Scanner { "the scanner" } else { &setup.driver };
        AppError::new(ErrorCode::DriverMissing, format!("{} does not install {what} here", inf.display()))
    })
}

/// Where Windows keeps the package that it lists as this INF.
pub fn driver_store_path(inf: &Path) -> Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let wide = Wide::path(inf);
    let mut buffer = [0u16; 520];
    unsafe { SetupGetInfDriverStoreLocationW(wide.ptr(), None, PCWSTR::null(), &mut buffer, None) }
        .map_err(|e| error("SetupGetInfDriverStoreLocation", &e))?;
    Ok(std::ffi::OsString::from_wide(super::until_zero(&buffer)).into())
}

/// A private copy of a driver package.
pub struct Staging {
    source: PathBuf,
    dir: PathBuf,
}

impl Staging {
    fn copy_of(source: &Path) -> Result<Self> {
        let dir = windows_dir().join("Temp").join(format!("SwiftPrint-{}", random_id()));
        // Full control for Windows and administrators, nothing for anybody else, not even through
        // being the owner. CreateDirectory fails if the name exists, so nobody can prepare it.
        let security = Security::from_sddl("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;RC;;;OW)")?;
        let wide = Wide::path(&dir);
        unsafe { CreateDirectoryW(wide.ptr(), Some(&security.attributes())) }.map_err(|e| error("CreateDirectory", &e))?;
        let staged = Self { source: source.to_path_buf(), dir };
        let mut room = Room { files: 5_000, bytes: 1 << 30 };
        copy_tree(source, &staged.dir, 6, &mut room).map_err(|e| file_error(source, &e))?;
        Ok(staged)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Room {
    files: u32,
    bytes: u64,
}

/// Copies plain files and folders. Links are skipped: they could lead anywhere.
fn copy_tree(from: &Path, to: &Path, depth: u32, room: &mut Room) -> std::io::Result<()> {
    let full = || std::io::Error::other("too big for a driver package");
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (kind, target) = (entry.file_type()?, to.join(entry.file_name()));
        if kind.is_dir() && depth > 0 {
            std::fs::create_dir(&target)?;
            copy_tree(&entry.path(), &target, depth - 1, room)?;
        } else if kind.is_file() {
            room.files = room.files.checked_sub(1).ok_or_else(full)?;
            room.bytes = room.bytes.checked_sub(entry.metadata()?.len()).ok_or_else(full)?;
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Is there anything for `set_up` to do? Used without admin rights, to avoid a pointless question.
pub fn is_set_up(model: &Model, ip: Ipv4Addr, driver: &str) -> Result<bool> {
    let queues = spooler::queues()?;
    let queue = pick_reusable(&queues, model, ip);
    Ok(queue.is_some_and(|q| q.is_wired_to(ip) && q.accepts_jobs() && !q.would_gain_from(driver, model)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn job_file_names() {
        assert_eq!(super::job_files(42)[0], "00042.SPL");
        assert_eq!(super::job_files(123456)[3], "FP123456.SHD");
    }
}
