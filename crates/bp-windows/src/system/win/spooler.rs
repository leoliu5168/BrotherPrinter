//! Queues, jobs, drivers and Standard TCP/IP ports, as the spooler knows them. Everything blocks.
use super::super::inf::Arch;
use super::super::model::{Job, Link, Queue, RAW_PORT};
use super::{error, internal, read, registry_number, registry_text, until_zero, Wide};
use bp_types::Result;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::{Error, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_DATATYPE, ERROR_MORE_DATA, ERROR_UNKNOWN_PRINTPROCESSOR,
    FILETIME, HANDLE, SYSTEMTIME, WIN32_ERROR,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Printing::*;
use windows::Win32::System::Time::SystemTimeToFileTime;

const TCP_PORTS: &str = "SYSTEM\\CurrentControlSet\\Control\\Print\\Monitors\\Standard TCP/IP Port\\Ports";

/// The spooler's name for a processor.
pub fn environment(arch: Arch) -> &'static str {
    match arch {
        Arch::X86 => "Windows NT x86",
        Arch::X64 => "Windows x64",
        Arch::Arm64 => "Windows ARM64",
    }
}

// ---------------------------------------------------------------- handles ----

pub struct Spool(PRINTER_HANDLE);

impl Drop for Spool {
    fn drop(&mut self) {
        let _ = unsafe { ClosePrinter(self.0) };
    }
}

/// Changing settings starts with reading them, which the right to manage does not include.
const READ_AND_MANAGE: PRINTER_ACCESS_RIGHTS = PRINTER_ACCESS_RIGHTS(PRINTER_READ.0 | PRINTER_ACCESS_ADMINISTER.0);

impl Spool {
    /// `name` None is the print server, i.e. this PC.
    pub fn open(name: Option<&str>, access: PRINTER_ACCESS_RIGHTS) -> Result<Self> {
        let wide = name.map(Wide::new);
        let defaults = PRINTER_DEFAULTSW { DesiredAccess: access, ..Default::default() };
        let mut handle = PRINTER_HANDLE::default();
        unsafe { OpenPrinterW(wide.as_ref().map_or(PCWSTR::null(), Wide::ptr), &mut handle, Some(&defaults)) }
            .map_err(|e| error(&format!("OpenPrinter {}", name.unwrap_or("server")), &e))?;
        Ok(Self(handle))
    }

    fn control(&self, command: u32) -> windows::core::Result<()> {
        unsafe { SetPrinterW(self.0, 0, None, command) }
    }

    /// Reads the queue's settings, lets `change` replace some, writes them back. The handle needs
    /// `READ_AND_MANAGE`.
    fn update(&self, change: impl FnOnce(&mut PRINTER_INFO_2W)) -> Result<()> {
        let (mut buffer, _) = query(|buf, needed, count| {
            *count = 1;
            unsafe { GetPrinterW(self.0, 2, buf, needed) }
        })
        .map_err(|e| error("GetPrinter", &e))?;
        // Safety: the spooler filled the buffer with one PRINTER_INFO_2W; it is aligned to 8.
        let info = unsafe { &mut *buffer.as_mut_ptr().cast::<PRINTER_INFO_2W>() };
        // Rights and the driver's own settings stay what they are.
        info.pSecurityDescriptor = Default::default();
        info.pDevMode = std::ptr::null_mut();
        change(info);
        unsafe { SetPrinterW(self.0, 2, Some(buffer.as_ptr().cast()), 0) }.map_err(|e| error("SetPrinter", &e))
    }
}

/// The spooler's "ask for the size, then ask again". The buffer is made of u64 so that structures in
/// it are aligned; the second value is the number of structures.
fn query(
    mut call: impl FnMut(Option<&mut [u8]>, &mut u32, &mut u32) -> windows::core::Result<()>,
) -> windows::core::Result<(Vec<u64>, usize)> {
    let mut buffer: Vec<u64> = Vec::new();
    // The list may grow between two calls.
    for _ in 0..5 {
        let (mut needed, mut count) = (0u32, 0u32);
        let len = buffer.len() * 8;
        // Safety: u64s may be written as bytes.
        let bytes = unsafe { std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast::<u8>(), len) };
        match call((len > 0).then_some(bytes), &mut needed, &mut count) {
            Ok(()) => return Ok((buffer, count as usize)),
            Err(e) if is(&e, ERROR_INSUFFICIENT_BUFFER) || is(&e, ERROR_MORE_DATA) => {
                buffer = vec![0; needed as usize / 8 + 64];
            }
            Err(e) => return Err(e),
        }
    }
    Err(Error::from_hresult(ERROR_INSUFFICIENT_BUFFER.to_hresult()))
}

fn is(e: &Error, code: WIN32_ERROR) -> bool {
    e.code() == code.to_hresult()
}

/// # Safety
/// `buffer` holds `count` structures of type `T` written by Windows.
unsafe fn rows<T>(buffer: &[u64], count: usize) -> &[T] {
    if count == 0 {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast(), count) }
}

// ----------------------------------------------------------------- queues ----

/// Every printer installed on this PC (no network connections: looking those up can hang).
pub fn queues() -> Result<Vec<Queue>> {
    let (buffer, count) =
        query(|buf, needed, count| unsafe { EnumPrintersW(PRINTER_ENUM_LOCAL, PCWSTR::null(), 2, buf, needed, count) })
            .map_err(|e| error("EnumPrinters", &e))?;
    let queues = unsafe { rows::<PRINTER_INFO_2W>(&buffer, count) }.iter().map(|p| {
        let port = unsafe { read(p.pPortName) };
        Queue {
            name: unsafe { read(p.pPrinterName) },
            driver: unsafe { read(p.pDriverName) },
            link: link(&port),
            port,
            work_offline: p.Attributes & PRINTER_ATTRIBUTE_WORK_OFFLINE != 0,
            status: p.Status,
        }
    });
    Ok(queues.collect())
}

pub fn queue(name: &str) -> Result<Option<Queue>> {
    Ok(queues()?.into_iter().find(|q| q.name == name))
}

pub fn jobs(queue: &str) -> Result<Vec<Job>> {
    let printer = Spool::open(Some(queue), PRINTER_ACCESS_USE)?;
    let (buffer, count) = query(|buf, needed, count| unsafe { EnumJobsW(printer.0, 0, 1000, 1, buf, needed, count) })
        .map_err(|e| error("EnumJobs", &e))?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let jobs = unsafe { rows::<JOB_INFO_1W>(&buffer, count) }.iter().map(|j| Job {
        id: j.JobId,
        status: j.Status,
        age_secs: now.saturating_sub(unix_seconds(&j.Submitted).unwrap_or(now)),
    });
    Ok(jobs.collect())
}

fn unix_seconds(time: &SYSTEMTIME) -> Option<u64> {
    let mut file = FILETIME::default();
    unsafe { SystemTimeToFileTime(time, &mut file) }.ok()?;
    let ticks = u64::from(file.dwHighDateTime) << 32 | u64::from(file.dwLowDateTime);
    // 100 ns steps since 1601.
    (ticks / 10_000_000).checked_sub(11_644_473_600)
}

/// Without admin rights this works for the user's own jobs. Err on the first refusal.
pub fn delete_jobs(queue: &str, jobs: &[Job]) -> Result<()> {
    let printer = Spool::open(Some(queue), PRINTER_ACCESS_USE)?;
    for job in jobs {
        unsafe { SetJobW(printer.0, job.id, 0, None, JOB_CONTROL_DELETE) }.ok().map_err(|e| error("SetJob", &e))?;
    }
    Ok(())
}

/// Deletes every job of this queue. Needs the right to manage it.
pub fn purge(queue: &str) -> Result<()> {
    Spool::open(Some(queue), PRINTER_ACCESS_ADMINISTER)?.control(PRINTER_CONTROL_PURGE).map_err(|e| error("purge", &e))
}

#[cfg(test)]
pub fn pause(queue: &str) -> Result<()> {
    Spool::open(Some(queue), PRINTER_ACCESS_ADMINISTER)?.control(PRINTER_CONTROL_PAUSE).map_err(|e| error("pause", &e))
}

/// Unticks "Use printer offline" and "Pause printing".
pub fn resume(queue: &Queue) -> Result<()> {
    let printer = Spool::open(Some(&queue.name), READ_AND_MANAGE)?;
    if queue.work_offline {
        printer.update(|p| p.Attributes &= !PRINTER_ATTRIBUTE_WORK_OFFLINE)?;
    }
    if queue.paused() {
        printer.control(PRINTER_CONTROL_RESUME).map_err(|e| error("resume", &e))?;
    }
    Ok(())
}

#[cfg(test)]
pub fn set_work_offline(queue: &str) -> Result<()> {
    let printer = Spool::open(Some(queue), READ_AND_MANAGE)?;
    printer.update(|p| p.Attributes |= PRINTER_ATTRIBUTE_WORK_OFFLINE)
}

/// Points an existing queue at another port and, if given, another driver; its name and settings
/// stay.
pub fn rewire(queue: &str, port: &str, driver: Option<&DriverInfo>) -> Result<()> {
    let port = Wide::new(port);
    let driver = driver.map(|d| (Wide::new(&d.name), Wide::new(&d.processor)));
    let printer = Spool::open(Some(queue), READ_AND_MANAGE)?;
    printer.update(|p| {
        p.pPortName = port.as_pwstr();
        if let Some((name, processor)) = &driver {
            p.pDriverName = name.as_pwstr();
            p.pPrintProcessor = processor.as_pwstr();
        }
    })
}

pub fn add_queue(name: &str, port: &str, driver: &DriverInfo) -> Result<()> {
    match try_add_queue(name, port, &driver.name, &driver.processor) {
        // Named by the driver but not installed with it: Windows' own processor prints as well.
        Err(e) if is(&e, ERROR_UNKNOWN_PRINTPROCESSOR) || is(&e, ERROR_INVALID_DATATYPE) => {
            try_add_queue(name, port, &driver.name, WINDOWS_PROCESSOR)
        }
        other => other,
    }
    .map_err(|e| error("AddPrinter", &e))
}

fn try_add_queue(name: &str, port: &str, driver: &str, processor: &str) -> windows::core::Result<()> {
    // RAW is only what a program gets that names no format; Word and the like bring their own.
    let [name, port, driver, processor, datatype] = [name, port, driver, processor, "RAW"].map(Wide::new);
    let info = PRINTER_INFO_2W {
        pPrinterName: name.as_pwstr(),
        pPortName: port.as_pwstr(),
        pDriverName: driver.as_pwstr(),
        pPrintProcessor: processor.as_pwstr(),
        pDatatype: datatype.as_pwstr(),
        Attributes: PRINTER_ATTRIBUTE_LOCAL,
        ..Default::default()
    };
    let handle = unsafe { AddPrinterW(PCWSTR::null(), 2, (&raw const info).cast()) }?;
    drop(Spool(PRINTER_HANDLE { Value: handle.0 }));
    Ok(())
}

/// The settings a program starts with when it prints to this queue, in the driver's own format.
/// Aligned like the structure at their start.
fn settings(printer: &Spool, name: &Wide, change: Option<&[u64]>) -> Result<Vec<u64>> {
    let ask = |out: Option<*mut DEVMODEW>, input: Option<*const DEVMODEW>, mode: u32| unsafe {
        DocumentPropertiesW(None, printer.0, name.ptr(), out, input, mode)
    };
    let failed = || error("DocumentProperties", &Error::from_thread());
    let size = usize::try_from(ask(None, None, 0)).ok().filter(|size| *size >= size_of::<DEVMODEW>()).ok_or_else(failed)?;
    let mut buffer = vec![0u64; size.div_ceil(8)];
    let input = change.map(|c| c.as_ptr().cast());
    let mode = DM_OUT_BUFFER | if change.is_some() { DM_IN_BUFFER } else { DEVMODE_FIELD_FLAGS(0) };
    // 1 is IDOK: there is no dialog to cancel, anything else is an error.
    if ask(Some(buffer.as_mut_ptr().cast()), input, mode.0) == 1 {
        Ok(buffer)
    } else {
        Err(failed())
    }
}

/// Safety of the cast: `settings` returns at least one whole DEVMODEW.
fn paper_of(settings: &[u64]) -> i16 {
    unsafe { (*settings.as_ptr().cast::<DEVMODEW>()).Anonymous1.Anonymous1.dmPaperSize }
}

/// The paper programs start with, as a DMPAPER_* number.
#[cfg(test)]
pub fn paper(queue: &str) -> Result<i16> {
    Ok(paper_of(&settings(&Spool::open(Some(queue), PRINTER_ACCESS_USE)?, &Wide::new(queue), None)?))
}

/// Makes A4 the paper of a new queue, for every user of this PC. Drivers start with US Letter when
/// Windows itself was installed in English, whatever paper the user has.
pub fn prefer_a4(queue: &str) -> Result<()> {
    const A4: i16 = DMPAPER_A4 as i16;
    let (printer, name) = (Spool::open(Some(queue), PRINTER_ALL_ACCESS)?, Wide::new(queue));
    let mut wish = settings(&printer, &name, None)?;
    if paper_of(&wish) == A4 {
        return Ok(());
    }
    // Safety: see `paper_of`.
    let mode = unsafe { &mut *wish.as_mut_ptr().cast::<DEVMODEW>() };
    // A form name or a size in millimetres would win over the number.
    mode.dmFields &= !(DM_FORMNAME | DM_PAPERLENGTH | DM_PAPERWIDTH);
    mode.dmFields |= DM_PAPERSIZE;
    mode.Anonymous1.Anonymous1.dmPaperSize = A4;
    // The driver brings its private part in line.
    let mut merged = settings(&printer, &name, Some(&wish))?;
    if paper_of(&merged) != A4 {
        return Err(internal(format!("the driver of {queue} does not take A4")));
    }
    let info = PRINTER_INFO_8W { pDevMode: merged.as_mut_ptr().cast() };
    unsafe { SetPrinterW(printer.0, 8, Some((&raw const info).cast()), 0) }.map_err(|e| error("default paper", &e))
}

pub fn set_default(queue: &str) -> Result<()> {
    let name = Wide::new(queue);
    unsafe { SetDefaultPrinterW(name.ptr()) }.ok().map_err(|e| error("SetDefaultPrinter", &e))
}

// ---------------------------------------------------------------- drivers ----

/// The print processor that comes with Windows.
const WINDOWS_PROCESSOR: &str = "winprint";

#[derive(Debug, Clone)]
pub struct DriverInfo {
    pub name: String,
    pub processor: String,
}

pub fn drivers(arch: Arch) -> Result<Vec<DriverInfo>> {
    let env = Wide::new(environment(arch));
    let (buffer, count) =
        query(|buf, needed, count| unsafe { EnumPrinterDriversW(PCWSTR::null(), env.ptr(), 8, buf, needed, count) })
            .map_err(|e| error("EnumPrinterDrivers", &e))?;
    let drivers = unsafe { rows::<DRIVER_INFO_8W>(&buffer, count) }.iter().map(|d| {
        // Vendors may bring their own print processor; a queue without it prints garbage.
        let own = Some(unsafe { read(d.pszPrintProcessor) }).filter(|p| !p.is_empty());
        DriverInfo { name: unsafe { read(d.pName) }, processor: own.unwrap_or_else(|| WINDOWS_PROCESSOR.into()) }
    });
    Ok(drivers.collect())
}

/// Copies a package into Windows' driver store and returns its INF there. This is where Windows
/// checks every file against the signed catalog; it refuses or asks, and nothing here changes that.
pub fn upload_driver(inf: &std::path::Path, arch: Arch) -> Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let (path, env) = (Wide::path(inf), Wide::new(environment(arch)));
    let mut stored = [0u16; 520];
    let mut len = stored.len() as u32;
    let target = PWSTR(stored.as_mut_ptr());
    unsafe { UploadPrinterDriverPackageW(PCWSTR::null(), path.ptr(), env.ptr(), 0, Default::default(), target, &mut len) }
        .map_err(|e| error("UploadPrinterDriverPackage", &e))?;
    Ok(std::ffi::OsString::from_wide(until_zero(&stored)).into())
}

/// Installs a driver from the driver store. `inf` None: one that comes with Windows.
pub fn install_driver(inf: Option<&std::path::Path>, name: &str, arch: Arch) -> Result<()> {
    let (inf, name, env) = (inf.map(Wide::path), Wide::new(name), Wide::new(environment(arch)));
    let inf = inf.as_ref().map_or(PCWSTR::null(), Wide::ptr);
    unsafe { InstallPrinterDriverFromPackageW(PCWSTR::null(), inf, name.ptr(), env.ptr(), 0) }
        .map_err(|e| error("InstallPrinterDriverFromPackage", &e))
}

// ------------------------------------------------------------------ ports ----

/// Read from the registry: it answers at once, also while the spooler hangs.
fn link(port: &str) -> Link {
    let key = format!("{TCP_PORTS}\\{port}");
    // A key name cannot contain a backslash, so neither can a TCP port.
    let host = |value| registry_text(&key, value).filter(|h| !h.is_empty());
    match host("HostName").or_else(|| host("IPAddress")).filter(|_| !port.contains('\\')) {
        Some(host) => Link::Tcp {
            host,
            port: registry_number(&key, "PortNumber").and_then(|p| p.try_into().ok()).unwrap_or(RAW_PORT),
            snmp: registry_number(&key, "SNMP Enabled").unwrap_or(0) != 0,
        },
        None if port.to_ascii_uppercase().starts_with("WSD") => Link::Wsd,
        None if super::registry_is_closed(&key) => ask_monitor(port).unwrap_or(Link::Other),
        None => Link::Other,
    }
}

/// The same facts from the port monitor. Everybody may ask it, but it goes through the spooler.
pub fn ask_monitor(port: &str) -> windows::core::Result<Link> {
    let question = CONFIG_INFO_DATA_1 { dwVersion: 1, ..Default::default() };
    let mut answer = PORT_DATA_1::default();
    // Safety: plain structures without references, sent and received as bytes.
    let (input, output) = unsafe {
        (
            std::slice::from_raw_parts((&raw const question).cast::<u8>(), size_of::<CONFIG_INFO_DATA_1>()),
            std::slice::from_raw_parts_mut((&raw mut answer).cast::<u8>(), size_of::<PORT_DATA_1>()),
        )
    };
    xcv(&format!(",XcvPort {port}"), SERVER_ACCESS_ENUMERATE, "GetConfigInfo", input, Some(output))?;
    let text = |units: &[u16]| String::from_utf16_lossy(until_zero(units));
    let host = Some(text(&answer.sztHostAddress)).filter(|h| !h.is_empty()).unwrap_or_else(|| text(&answer.sztIPAddress));
    let port = answer.dwPortNumber.try_into().unwrap_or(RAW_PORT);
    Ok(Link::Tcp { host, port, snmp: answer.dwSNMPEnabled != 0 })
}

/// Changes a port through the Standard TCP/IP port monitor.
fn monitor(command: &str, input: &[u8]) -> windows::core::Result<()> {
    xcv(",XcvMonitor Standard TCP/IP Port", SERVER_ACCESS_ADMINISTER, command, input, None)
}

/// Port monitors are spoken to through "printers" with special names.
fn xcv(
    target: &str,
    access: PRINTER_ACCESS_RIGHTS,
    command: &str,
    input: &[u8],
    output: Option<&mut [u8]>,
) -> windows::core::Result<()> {
    let (target, command) = (Wide::new(target), Wide::new(command));
    let defaults = PRINTER_DEFAULTSW { DesiredAccess: access, ..Default::default() };
    let mut handle = PRINTER_HANDLE::default();
    unsafe { OpenPrinterW(target.ptr(), &mut handle, Some(&defaults)) }?;
    let open = Spool(handle);
    let (mut needed, mut status) = (0u32, 0u32);
    unsafe { XcvDataW(HANDLE(open.0.Value), command.ptr(), Some(input), output, &mut needed, Some(&mut status)) }.ok()?;
    WIN32_ERROR(status).ok()
}

/// Creates the port, or changes an existing one, to RAW printing on `ip`:9100. Status queries over
/// SNMP are off: the machine sleeps through them and Windows then calls it offline.
pub fn set_tcp_port(name: &str, ip: Ipv4Addr) -> Result<()> {
    set_tcp_target(name, SocketAddrV4::new(ip, RAW_PORT))
}

pub fn set_tcp_target(name: &str, target: SocketAddrV4) -> Result<()> {
    const RAW: u32 = 1;
    let ip = target.ip();
    let mut data = PORT_DATA_1 {
        dwVersion: 1,
        dwProtocol: RAW,
        cbSize: size_of::<PORT_DATA_1>() as u32,
        dwPortNumber: u32::from(target.port()),
        dwSNMPEnabled: 0,
        dwSNMPDevIndex: 1,
        ..Default::default()
    };
    super::fill_fixed(&mut data.sztPortName, name);
    super::fill_fixed(&mut data.sztHostAddress, &ip.to_string());
    super::fill_fixed(&mut data.sztIPAddress, &ip.to_string());
    super::fill_fixed(&mut data.sztSNMPCommunity, "public");
    // Safety: a plain structure without references, sent as bytes.
    let bytes = unsafe { std::slice::from_raw_parts((&raw const data).cast::<u8>(), size_of::<PORT_DATA_1>()) };
    let result = match link(name) {
        Link::Tcp { .. } => monitor("ConfigPort", bytes),
        _ => match monitor("AddPort", bytes) {
            Err(e) if is(&e, ERROR_ALREADY_EXISTS) => monitor("ConfigPort", bytes),
            other => other,
        },
    };
    result.map_err(|e| error("Standard TCP/IP port", &e))?;
    match link(name) {
        Link::Tcp { host, port, snmp: false } if host == ip.to_string() && port == target.port() => Ok(()),
        other => Err(internal(format!("port {name} is {other:?} after setting it to {target}"))),
    }
}

#[cfg(test)]
pub fn delete_port(name: &str) -> Result<()> {
    let mut data = DELETE_PORT_DATA_1 { dwVersion: 1, ..Default::default() };
    super::fill_fixed(&mut data.psztPortName, name);
    let bytes = unsafe { std::slice::from_raw_parts((&raw const data).cast::<u8>(), size_of::<DELETE_PORT_DATA_1>()) };
    monitor("DeletePort", bytes).map_err(|e| error("DeletePort", &e))
}

/// Removes the driver and, if it was added by a package, the package from the driver store.
#[cfg(test)]
pub fn delete_driver(name: &str, package: Option<&std::path::Path>, arch: Arch) -> Result<()> {
    use windows::Win32::Foundation::ERROR_UNKNOWN_PRINTER_DRIVER;
    let (name, env) = (Wide::new(name), Wide::new(environment(arch)));
    match unsafe { DeletePrinterDriverExW(PCWSTR::null(), env.ptr(), name.ptr(), DPD_DELETE_UNUSED_FILES, 0) }.ok() {
        // From an earlier try that got only half-way.
        Err(e) if is(&e, ERROR_UNKNOWN_PRINTER_DRIVER) => {}
        result => result.map_err(|e| error("DeletePrinterDriver", &e))?,
    }
    if let Some(inf) = package.map(Wide::path) {
        unsafe { DeletePrinterDriverPackageW(PCWSTR::null(), inf.ptr(), env.ptr()) }
            .map_err(|e| error("DeletePrinterDriverPackage", &e))?;
    }
    Ok(())
}

/// The INF in the driver store that a driver was installed from.
#[cfg(test)]
pub fn driver_inf(name: &str, arch: Arch) -> Result<Option<PathBuf>> {
    let env = Wide::new(environment(arch));
    let (buffer, count) =
        query(|buf, needed, count| unsafe { EnumPrinterDriversW(PCWSTR::null(), env.ptr(), 8, buf, needed, count) })
            .map_err(|e| error("EnumPrinterDrivers", &e))?;
    let all = unsafe { rows::<DRIVER_INFO_8W>(&buffer, count) };
    let inf = all.iter().find(|d| unsafe { read(d.pName) } == name).map(|d| unsafe { read(d.pszInfPath) });
    Ok(inf.filter(|p| !p.is_empty()).map(PathBuf::from))
}

#[cfg(test)]
pub fn delete_queue(name: &str) -> Result<()> {
    let printer = Spool::open(Some(name), PRINTER_ALL_ACCESS)?;
    unsafe { DeletePrinter(printer.0) }.map_err(|e| error("DeletePrinter", &e))
}

/// A cheap question that only a living spooler answers.
pub fn ping() -> Result<()> {
    spool_folder().map(drop)
}

/// Where job files lie, normally `C:\Windows\System32\spool\PRINTERS`.
pub fn spool_folder() -> Result<PathBuf> {
    let server = Spool::open(None, PRINTER_ACCESS_RIGHTS(0))?;
    let value = Wide::new("DefaultSpoolDirectory");
    let mut buffer = [0u16; 520];
    // Safety: u16s may be written as bytes.
    let bytes = unsafe { std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast::<u8>(), size_of_val(&buffer)) };
    let mut needed = 0;
    let result = unsafe { GetPrinterDataW(server.0, value.ptr(), None, Some(bytes), &mut needed) };
    WIN32_ERROR(result).ok().map_err(|e| error("spool folder", &e))?;
    Ok(String::from_utf16_lossy(until_zero(&buffer)).into())
}
