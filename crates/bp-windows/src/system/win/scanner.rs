//! Scanning for other programs: Brother's WIA and TWAIN driver on a device for the machine in the
//! network, with our own library in place of the one that Microsoft's package lacks.
//!
//! The driver opens `DeviceData` below its device's registry key and loads the library named in
//! STIFILE. That library, `bp-sti`, is part of this program. It carries the bytes to the address it
//! finds in the same place each time, so a printer that moves only needs that one value changed.
//!
//! The library runs inside the Windows Image Acquisition service. It is written from the elevated
//! copy's own image to a folder under Program Files that only administrators can change, never
//! copied from a file that somebody else could have prepared.
use super::super::model::Model;
use super::{error, internal, microsoft, registry_text_in, service, until_zero, within, Wide};
use bp_types::{AppError, ErrorCode, Result};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, KEY_READ, KEY_SET_VALUE, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
    REG_VALUE_TYPE,
};

/// The names `bp-sti` knows, and the one the driver knows.
const LIBRARY_VALUE: &str = "STIFILE";
const ADDRESS_VALUE: &str = "SwiftPrintAddress";
/// What Brother's INF writes: the library that comes only with Brother's own installer.
const BROTHERS_LIBRARY: &str = "BrNetSti.dll";
const LIBRARY_PREFIX: &str = "swiftprint_sti-";

/// Built by `build.rs`. Brother has no driver for other processors, so neither have we a library.
#[cfg(scanner_library)]
const LIBRARY: Option<&[u8]> = Some(include_bytes!(env!("BP_STI_LIBRARY")));
#[cfg(not(scanner_library))]
const LIBRARY: Option<&[u8]> = None;

/// Why this Windows cannot have the scanner at all, None when it can.
pub fn obstacle(model: &Model) -> Option<&'static str> {
    let windows = super::this_windows();
    if LIBRARY.is_none() || windows.arch != super::super::inf::Arch::X64 {
        Some("這種處理器沒有掃描驅動程式")
    } else if windows.server {
        // Brother's INF leaves them out.
        Some("Windows Server 沒有掃描驅動程式")
    } else if model.network_scanner_id().is_none() {
        Some("這個機型沒有掃描驅動程式")
    } else {
        None
    }
}

// ---------------------------------------------------------------- devices ----

struct DeviceSet(HDEVINFO);

impl Drop for DeviceSet {
    fn drop(&mut self) {
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

fn no_device() -> SP_DEVINFO_DATA {
    SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() }
}

impl DeviceSet {
    /// Imaging devices the device manager knows; `present` leaves out what is unplugged.
    fn all(present: bool) -> Result<Self> {
        let flags = if present { DIGCF_PRESENT } else { SETUP_DI_GET_CLASS_DEVS_FLAGS(0) };
        let set = unsafe { SetupDiGetClassDevsW(Some(&GUID_DEVCLASS_IMAGE), PCWSTR::null(), None, flags) };
        set.map(Self).map_err(|e| error("SetupDiGetClassDevs", &e))
    }

    fn devices(&self) -> impl Iterator<Item = SP_DEVINFO_DATA> + '_ {
        (0..).map_while(|index| {
            let mut device = no_device();
            // Fails after the last one.
            unsafe { SetupDiEnumDeviceInfo(self.0, index, &mut device) }.is_ok().then_some(device)
        })
    }

    fn text(&self, device: &SP_DEVINFO_DATA, what: SETUP_DI_REGISTRY_PROPERTY) -> String {
        let mut text = [0u16; 512];
        // Safety: u16s may be written as bytes.
        let bytes = unsafe { std::slice::from_raw_parts_mut(text.as_mut_ptr().cast::<u8>(), size_of_val(&text)) };
        let read = unsafe { SetupDiGetDeviceRegistryPropertyW(self.0, device, what, None, Some(bytes), None) };
        // Of a list of texts, the first.
        read.map(|()| String::from_utf16_lossy(until_zero(&text))).unwrap_or_default()
    }

    /// The driver's key of a device; `DeviceData` lies below it.
    fn key(&self, device: &SP_DEVINFO_DATA, access: u32) -> windows::core::Result<Key> {
        unsafe { SetupDiOpenDevRegKey(self.0, device, DICS_FLAG_GLOBAL.0, 0, DIREG_DRV, access) }.map(Key)
    }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn below(&self, name: &str) -> windows::core::Result<Key> {
        let (name, mut key) = (Wide::new(name), HKEY::default());
        let access = KEY_READ | KEY_SET_VALUE;
        unsafe {
            RegCreateKeyExW(self.0, name.ptr(), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, access, None, &mut key, None)
        }
        .ok()
        .map(|()| Key(key))
    }

    fn write(&self, name: &str, kind: REG_VALUE_TYPE, data: &[u8]) -> windows::core::Result<()> {
        let name = Wide::new(name);
        unsafe { RegSetValueExW(self.0, name.ptr(), None, kind, Some(data)) }.ok()
    }

    fn write_text(&self, name: &str, text: &str) -> windows::core::Result<()> {
        let bytes: Vec<u8> = Wide::new(text).0.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        self.write(name, REG_SZ, &bytes)
    }

    fn text(&self, below: &str, name: &str) -> Option<String> {
        registry_text_in(self.0, below, name)
    }
}

/// Any scanner device for the model, also one on USB: other programs can scan.
pub fn device(model: &Model) -> Result<Option<String>> {
    let set = DeviceSet::all(true)?;
    let names = set.devices().flat_map(|d| [SPDRP_FRIENDLYNAME, SPDRP_DEVICEDESC].map(|what| set.text(&d, what)));
    let names: Vec<String> = names.collect();
    Ok(model.best(&names).map(|(_, name)| name.clone()))
}

// ------------------------------------------------------------------ state ----

/// The device for the machine in the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Missing,
    /// Made by Brother's own installer, with all that belongs to it.
    Brothers,
    /// Made by us. `address` is where the driver looks for the machine now. Not `started`: its driver
    /// is missing. Without its `library`, or with one of an older version, it needs a new one.
    Ours {
        address: Option<Ipv4Addr>,
        started: bool,
        library: bool,
    },
}

impl State {
    pub fn is_right_for(&self, ip: Ipv4Addr) -> bool {
        match self {
            State::Missing => false,
            State::Brothers => true,
            State::Ours { address, started, library } => *started && *library && *address == Some(ip),
        }
    }

    /// The address to show as outdated.
    pub fn stale(&self, ip: Ipv4Addr) -> Option<Ipv4Addr> {
        match self {
            State::Ours { address, .. } => address.filter(|a| *a != ip),
            _ => None,
        }
    }
}

/// Everybody may ask; nothing is changed.
pub fn state(model: &Model) -> Result<State> {
    let set = DeviceSet::all(true)?;
    let Some(device) = find(&set, model) else { return Ok(State::Missing) };
    let started = is_started(&device);
    let Ok(key) = set.key(&device, KEY_READ.0) else {
        return Ok(State::Ours { address: None, started: false, library: false });
    };
    let library = key.text("DeviceData", LIBRARY_VALUE).unwrap_or_default();
    if library.eq_ignore_ascii_case(BROTHERS_LIBRARY) && super::system_dir().join(BROTHERS_LIBRARY).is_file() {
        return Ok(State::Brothers);
    }
    let address = key.text("DeviceData", ADDRESS_VALUE).and_then(|a| a.parse().ok());
    let library = library_path().is_ok_and(|p| p.is_file() && p.to_str() == Some(&library));
    Ok(State::Ours { address, started, library })
}

fn find(set: &DeviceSet, model: &Model) -> Option<SP_DEVINFO_DATA> {
    let id = model.network_scanner_id()?;
    set.devices().find(|d| set.text(d, SPDRP_HARDWAREID).eq_ignore_ascii_case(id))
}

fn is_started(device: &SP_DEVINFO_DATA) -> bool {
    let (mut status, mut problem) = (CM_DEVNODE_STATUS_FLAGS::default(), CM_PROB::default());
    let read = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, device.DevInst, 0) };
    read == CR_SUCCESS && status.contains(DN_STARTED) && !status.contains(DN_HAS_PROBLEM)
}

// -------------------------------------------------------------- the library ---

fn library() -> Result<&'static [u8]> {
    LIBRARY.ok_or_else(|| AppError::new(ErrorCode::NotSupportedHere, "no scanner library for this processor"))
}

fn library_folder() -> Result<PathBuf> {
    Ok(super::program_files()?.join("SwiftPrint").join("Scanner"))
}

/// The name tells the content, so that a new version never has to replace a file that the service
/// has open.
fn library_path() -> Result<PathBuf> {
    let hash = microsoft::sha256(library()?).map_err(|p| internal(format!("{p:?}")))?;
    Ok(library_folder()?.join(format!("{LIBRARY_PREFIX}{}.dll", super::super::fetch::hex(&hash[..4]))))
}

fn write_library() -> Result<PathBuf> {
    let (bytes, path, folder) = (library()?, library_path()?, library_folder()?);
    // The driver passes the name on as ANSI text of at most 259 characters.
    if !path.to_str().is_some_and(|p| p.is_ascii() && p.len() < 260) {
        return Err(internal(format!("the driver cannot load a library from {}", path.display())));
    }
    std::fs::create_dir_all(&folder).map_err(|e| super::file_error(&folder, &e))?;
    if !std::fs::read(&path).is_ok_and(|there| there == bytes) {
        std::fs::write(&path, bytes).map_err(|e| super::file_error(&path, &e))?;
    }
    for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
        let old = entry.file_name().to_string_lossy().starts_with(LIBRARY_PREFIX) && entry.path() != path;
        if old {
            // The service may still use it; then it goes next time.
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(path)
}

// ----------------------------------------------------------- the elevated side ---

/// What a change needs to know about the machine.
#[derive(Clone)]
pub struct Target {
    pub model: Model,
    pub ip: Ipv4Addr,
}

/// The printer has moved: tell the driver, if there is one. It looks the address up for every scan.
pub fn follow(target: &Target) -> Result<()> {
    match state(&target.model)? {
        state if state.stale(target.ip).is_some() => {
            let set = DeviceSet::all(true)?;
            let device = find(&set, &target.model).ok_or_else(|| internal("the scanner device is gone"))?;
            let key = set.key(&device, KEY_READ.0 | KEY_WRITE.0).map_err(|e| error("scanner key", &e))?;
            let data = key.below("DeviceData").map_err(|e| error("DeviceData", &e))?;
            data.write_text(ADDRESS_VALUE, &target.ip.to_string()).map_err(|e| error("scanner address", &e))
        }
        _ => Ok(()),
    }
}

/// Makes or completes the device. `inf`: Brother's scanner driver, checked by the caller; None when
/// the device is there already. True: it was there. A device made here is removed again on failure.
pub fn install(target: &Target, inf: Option<&Path>) -> Result<bool> {
    let id = target.model.network_scanner_id();
    let id = id.ok_or_else(|| AppError::new(ErrorCode::NotSupportedHere, "no network scanner driver for this model"))?;
    let library = write_library()?;
    let existing = DeviceSet::all(false)?;
    let found = find(&existing, &target.model);
    let there = found.is_some();
    let (set, mut device) = match (found, inf) {
        (Some(device), _) => (existing, device),
        (None, Some(_)) => create(id)?,
        (None, None) => return Err(AppError::new(ErrorCode::DriverMissing, "the scanner device is not there")),
    };
    let result = (|| {
        if let Some(inf) = inf {
            let (inf, id) = (Wide::path(inf), Wide::new(id));
            let flags = INSTALLFLAG_FORCE | INSTALLFLAG_NONINTERACTIVE;
            // This is where Windows checks the signature and copies the files, as for any device.
            unsafe { UpdateDriverForPlugAndPlayDevicesW(None, id.ptr(), inf.ptr(), flags, None) }
                .map_err(|e| error("scanner driver", &e))?;
        }
        describe(&set, &mut device, target, &library)?;
        restart(&set, &device)?;
        let start = Instant::now();
        while !is_started(&device) {
            if start.elapsed() > Duration::from_secs(5) {
                return Err(internal("the scanner device does not start"));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        make_visible(&target.model)
    })();
    if result.is_err() && !there {
        let _ = unsafe { SetupDiCallClassInstaller(DIF_REMOVE, set.0, Some(&device)) };
    }
    result.map(|()| there)
}

/// A device that no bus reports, like every scanner in a network.
fn create(id: &str) -> Result<(DeviceSet, SP_DEVINFO_DATA)> {
    let set = unsafe { SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_IMAGE), None) };
    let set = DeviceSet(set.map_err(|e| error("SetupDiCreateDeviceInfoList", &e))?);
    let (name, mut device) = (Wide::new("Image"), no_device());
    unsafe {
        let (class, nothing) = (&GUID_DEVCLASS_IMAGE, PCWSTR::null());
        SetupDiCreateDeviceInfoW(set.0, name.ptr(), class, nothing, None, DICD_GENERATE_ID, Some(&mut device))
    }
    .map_err(|e| error("SetupDiCreateDeviceInfo", &e))?;
    // A list of texts ends with an empty one.
    let ids: Vec<u8> = id.encode_utf16().chain([0, 0]).flat_map(u16::to_le_bytes).collect();
    unsafe {
        SetupDiSetDeviceRegistryPropertyW(set.0, &mut device, SPDRP_HARDWAREID, Some(&ids))
            .and_then(|()| SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set.0, Some(&device)))
    }
    .map_err(|e| error("register the scanner device", &e))?;
    Ok((set, device))
}

/// Name, library and address.
fn describe(set: &DeviceSet, device: &mut SP_DEVINFO_DATA, target: &Target, library: &Path) -> Result<()> {
    let key = set.key(device, KEY_READ.0 | KEY_WRITE.0).map_err(|e| error("scanner key", &e))?;
    let name = format!("Brother {}", target.model.as_str());
    let written = (|| {
        let data = key.below("DeviceData")?;
        data.write_text(LIBRARY_VALUE, &library.to_string_lossy())?;
        data.write_text(ADDRESS_VALUE, &target.ip.to_string())?;
        // The name in scanning programs; the device manager has its own.
        key.write_text("FriendlyName", &name)?;
        let bytes: Vec<u8> = Wide::new(&name).0.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        unsafe { SetupDiSetDeviceRegistryPropertyW(set.0, device, SPDRP_FRIENDLYNAME, Some(&bytes)) }
    })();
    written.map_err(|e| error("scanner settings", &e))
}

/// Stops and starts the device, so that what was written above is read.
fn restart(set: &DeviceSet, device: &SP_DEVINFO_DATA) -> Result<()> {
    let change = SP_PROPCHANGE_PARAMS {
        ClassInstallHeader: SP_CLASSINSTALL_HEADER {
            cbSize: size_of::<SP_CLASSINSTALL_HEADER>() as u32,
            InstallFunction: DIF_PROPERTYCHANGE,
        },
        StateChange: DICS_PROPCHANGE,
        Scope: DICS_FLAG_GLOBAL,
        HwProfile: 0,
    };
    let size = size_of::<SP_PROPCHANGE_PARAMS>() as u32;
    unsafe {
        SetupDiSetClassInstallParamsW(set.0, Some(device), Some(&change.ClassInstallHeader), size)
            .and_then(|()| SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, set.0, Some(device)))
    }
    .map_err(|e| error("restart the scanner device", &e))
}

/// The scanner service hears of new devices by itself. Only if it does not, it is restarted.
fn make_visible(model: &Model) -> Result<()> {
    if is_visible(model, Duration::from_secs(8)) {
        return Ok(());
    }
    tracing::warn!("restarting the scanner service: it does not list the new device");
    service::restart_scanning()?;
    if is_visible(model, Duration::from_secs(15)) {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::Timeout, "Windows does not list the scanner for programs"))
    }
}

fn is_visible(model: &Model, limit: Duration) -> bool {
    let start = Instant::now();
    loop {
        match within(Duration::from_secs(10), crate::wia::scanner_names) {
            Ok(names) if model.best(&names).is_some() => return true,
            Ok(names) => tracing::debug!("scanners: {names:?}"),
            Err(e) => tracing::warn!("listing scanners: {e}"),
        }
        if start.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}
