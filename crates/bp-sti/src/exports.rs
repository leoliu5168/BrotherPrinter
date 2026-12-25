//! The 18 functions that Brother's driver looks up by name. `true` and `S_OK` mean success; the
//! first argument is always the object from `BrSti_New`.
#![allow(non_snake_case)]
use crate::caps::{self, Caps, Events, Settings};
use crate::link::{Fault, Link};
use crate::{ADDRESS_VALUE, PORT_VALUE, SCAN_PORT};
use std::ffi::{c_char, c_void, CStr, CString};
use std::net::{Ipv4Addr, SocketAddr};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

type Hresult = i32;
type Bool = i32;
type Hkey = *mut c_void;

const S_OK: Hresult = 0;
const E_NOTIMPL: Hresult = 0x8000_4001_u32 as i32;
const E_POINTER: Hresult = 0x8000_4003_u32 as i32;
const E_FAIL: Hresult = 0x8000_4005_u32 as i32;
const INVALID_PARAMETER: Hresult = win32(87);

const fn win32(error: u32) -> Hresult {
    (0x8007_0000 | error) as i32
}

impl Fault {
    const fn result(self) -> Hresult {
        win32(match self {
            Fault::Closed => 21, // ERROR_NOT_READY
            Fault::Lost => 1236, // ERROR_CONNECTION_ABORTED
            Fault::Busy => 170,  // ERROR_BUSY
            Fault::Slow => 121,  // ERROR_SEM_TIMEOUT
        })
    }
}

fn result(done: Result<(), Fault>) -> Hresult {
    done.map_or_else(Fault::result, |()| S_OK)
}

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExA(key: Hkey, name: *const c_char, options: u32, access: u32, out: *mut Hkey) -> i32;
    fn RegQueryValueExA(
        key: Hkey,
        name: *const c_char,
        reserved: *const u32,
        kind: *mut u32,
        data: *mut u8,
        size: *mut u32,
    ) -> i32;
    fn RegCloseKey(key: Hkey) -> i32;
}

const KEY_READ: u32 = 0x20019;
const REG_SZ: u32 = 1;
const REG_DWORD: u32 = 4;

/// The device's `DeviceData` key.
struct Data(Hkey);

// Safety: registry handles belong to the process, not to a thread.
unsafe impl Send for Data {}

impl Data {
    fn open(device: Hkey) -> Option<Self> {
        let mut key = null_mut();
        // Safety: an invalid handle gives an error.
        let status = unsafe { RegOpenKeyExA(device, c"DeviceData".as_ptr(), 0, KEY_READ, &mut key) };
        (status == 0 && !key.is_null()).then_some(Self(key))
    }

    /// Returns the length that was written, with the closing zero if there is one.
    fn query(&self, name: &CStr, kind: u32, to: &mut [u8]) -> Option<usize> {
        let (mut found, mut size) = (0, u32::try_from(to.len()).ok()?);
        // Safety: at most `size` bytes are written.
        let status = unsafe { RegQueryValueExA(self.0, name.as_ptr(), null(), &mut found, to.as_mut_ptr(), &mut size) };
        (status == 0 && found == kind).then_some(size as usize)
    }

    fn address(&self) -> Option<SocketAddr> {
        let name = CString::new(ADDRESS_VALUE).ok()?;
        let mut text = [0; 32];
        let len = self.query(&name, REG_SZ, &mut text)?;
        let text = std::str::from_utf8(text.get(..len)?).ok()?;
        let ip: Ipv4Addr = text.trim_end_matches('\0').parse().ok()?;
        let port = self.number(PORT_VALUE).and_then(|p| u16::try_from(p).ok()).unwrap_or(SCAN_PORT);
        Some((ip, port).into())
    }
}

impl Settings for Data {
    fn number(&self, name: &str) -> Option<u32> {
        let mut value = [0; 4];
        let len = self.query(&CString::new(name).ok()?, REG_DWORD, &mut value)?;
        (len == 4).then(|| u32::from_le_bytes(value))
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        // Safety: opened by us and closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

#[derive(Default)]
pub struct Device {
    data: Mutex<Option<Data>>,
    link: Link,
    locked: AtomicBool,
}

impl Device {
    fn with<T>(&self, what: impl FnOnce(&Data) -> Option<T>) -> Option<T> {
        what(self.data.lock().unwrap_or_else(PoisonError::into_inner).as_ref()?)
    }

    fn open(&self) -> Result<(), Fault> {
        // Read each time: the machine may have moved to another address.
        self.link.open(self.with(Data::address).ok_or(Fault::Closed)?)
    }
}

/// # Safety
/// `out` is null or may be written.
#[no_mangle]
pub unsafe extern "system" fn BrSti_New(out: *mut *mut Device) -> Bool {
    if out.is_null() {
        return 0;
    }
    unsafe { out.write(Box::into_raw(Box::default())) };
    1
}

/// # Safety
/// `device` is null or came from [`BrSti_New`] and is not used again.
#[no_mangle]
pub unsafe extern "system" fn BrSti_Delete(device: *mut Device) -> Bool {
    if !device.is_null() {
        drop(unsafe { Box::from_raw(device) });
    }
    1
}

/// # Safety
/// `device` as above; `key` is the device's registry key.
#[no_mangle]
pub unsafe extern "system" fn BrSti_Initialize(device: *const Device, _control: *mut c_void, key: Hkey) -> Hresult {
    let Some(device) = (unsafe { device.as_ref() }) else { return E_POINTER };
    let data = Data::open(key);
    let done = data.is_some();
    *device.data.lock().unwrap_or_else(PoisonError::into_inner) = data;
    if done {
        S_OK
    } else {
        E_FAIL
    }
}

/// The scan key of a machine on the network does not reach the driver.
///
/// # Safety
/// `event` is null or a GUID.
#[no_mangle]
pub unsafe extern "system" fn BrSti_GetDeviceEvent(_device: *const Device, event: *mut [u32; 4]) -> Hresult {
    if event.is_null() {
        return INVALID_PARAMETER;
    }
    unsafe { event.write_unaligned([0; 4]) };
    S_OK
}

#[no_mangle]
pub extern "system" fn BrSti_SetNotificationHandle(_device: *const Device, _event: *mut c_void) -> Hresult {
    S_OK
}

#[no_mangle]
pub extern "system" fn BrSti_SetInterruptEventHandle(_device: *const Device, _event: *mut c_void) -> Bool {
    1
}

/// # Safety
/// `device` is null or came from [`BrSti_New`]; the same holds for all functions below.
#[no_mangle]
pub unsafe extern "system" fn BrSti_ResetDevice(device: *const Device) -> Hresult {
    let Some(device) = (unsafe { device.as_ref() }) else { return E_POINTER };
    device.link.close();
    S_OK
}

/// # Safety
/// See [`BrSti_ResetDevice`].
#[no_mangle]
pub unsafe extern "system" fn BrSti_DisableDevice(device: *const Device) -> Hresult {
    unsafe { BrSti_ResetDevice(device) }
}

#[no_mangle]
pub extern "system" fn BrSti_EnableDevice(_device: *const Device) -> Hresult {
    S_OK
}

/// Asked when Windows starts: a machine that sleeps or is off must stay in the list of scanners.
#[no_mangle]
pub extern "system" fn BrSti_DeviceOnline(_device: *const Device) -> Hresult {
    S_OK
}

/// # Safety
/// See [`BrSti_ResetDevice`].
#[no_mangle]
pub unsafe extern "system" fn BrSti_Diagnostic(device: *const Device) -> Hresult {
    let Some(device) = (unsafe { device.as_ref() }) else { return E_POINTER };
    if device.link.is_open() {
        return S_OK;
    }
    let tried = device.open();
    device.link.close();
    result(tried)
}

/// # Safety
/// `buffer` holds `*size` bytes; `size` tells afterwards how many were read, 0 for none yet.
#[no_mangle]
pub unsafe extern "system" fn BrSti_RawReadData(
    device: *const Device,
    buffer: *mut u8,
    size: *mut u32,
    _overlapped: *mut c_void,
) -> Hresult {
    let Some(device) = (unsafe { device.as_ref() }) else { return E_POINTER };
    if buffer.is_null() || size.is_null() {
        return INVALID_PARAMETER;
    }
    let len = unsafe { size.read() } as usize;
    let read = device.link.read(unsafe { std::slice::from_raw_parts_mut(buffer, len) });
    // Cannot be more than was asked for.
    unsafe { size.write(read.unwrap_or(0) as u32) };
    result(read.map(|_| ()))
}

/// # Safety
/// `buffer` holds `size` bytes.
#[no_mangle]
pub unsafe extern "system" fn BrSti_RawWriteData(
    device: *const Device,
    buffer: *const u8,
    size: u32,
    _overlapped: *mut c_void,
) -> Hresult {
    let Some(device) = (unsafe { device.as_ref() }) else { return E_POINTER };
    if buffer.is_null() {
        return INVALID_PARAMETER;
    }
    result(device.link.write(unsafe { std::slice::from_raw_parts(buffer, size as usize) }))
}

/// # Safety
/// See [`BrSti_RawReadData`].
#[no_mangle]
pub unsafe extern "system" fn BrSti_RawReadCommand(
    device: *const Device,
    buffer: *mut u8,
    size: *mut u32,
    overlapped: *mut c_void,
) -> Hresult {
    unsafe { BrSti_RawReadData(device, buffer, size, overlapped) }
}

/// # Safety
/// See [`BrSti_RawWriteData`].
#[no_mangle]
pub unsafe extern "system" fn BrSti_RawWriteCommand(
    device: *const Device,
    buffer: *const u8,
    size: u32,
    overlapped: *mut c_void,
) -> Hresult {
    unsafe { BrSti_RawWriteData(device, buffer, size, overlapped) }
}

/// # Safety
/// See [`BrSti_ResetDevice`].
#[no_mangle]
pub unsafe extern "system" fn BrSti_LockDevice(device: *const Device) -> Hresult {
    let Some(device) = (unsafe { device.as_ref() }) else { return E_POINTER };
    if device.locked.swap(true, Ordering::AcqRel) {
        return win32(33); // ERROR_LOCK_VIOLATION
    }
    S_OK
}

/// # Safety
/// See [`BrSti_ResetDevice`].
#[no_mangle]
pub unsafe extern "system" fn BrSti_UnLockDevice(device: *const Device) -> Hresult {
    let Some(device) = (unsafe { device.as_ref() }) else { return E_POINTER };
    if device.locked.swap(false, Ordering::AcqRel) {
        S_OK
    } else {
        win32(158) // ERROR_NOT_LOCKED
    }
}

const SET_QUEUE_SIZE: u32 = 0x1001;
const OPEN: u32 = 0x1002;
const CLOSE: u32 = 0x1003;
const GET_CAPABILITY: u32 = 0x1004;

/// # Safety
/// `input` and `output` are what the driver passes for each `function`, see [`Question`].
#[no_mangle]
pub unsafe extern "system" fn BrSti_Escape(
    device: *const Device,
    function: u32,
    input: *const c_void,
    _input_size: u32,
    output: *mut c_void,
    _output_size: u32,
    _written: *mut u32,
) -> Hresult {
    let Some(device) = (unsafe { device.as_ref() }) else { return E_POINTER };
    match function {
        SET_QUEUE_SIZE => S_OK,
        OPEN => {
            let open = device.open().is_ok();
            // The answer is in the output; the driver asks again until its own time limit.
            if !output.is_null() {
                unsafe { output.cast::<u32>().write(u32::from(open)) };
            }
            S_OK
        }
        CLOSE => {
            device.link.close();
            S_OK
        }
        GET_CAPABILITY if input.is_null() || output.is_null() => INVALID_PARAMETER,
        GET_CAPABILITY => {
            let question = unsafe { &*input.cast::<Question>() };
            match device.with(|data| unsafe { answer(data, question, output) }) {
                Some(()) => S_OK,
                None => E_NOTIMPL,
            }
        }
        _ => E_NOTIMPL,
    }
}

#[repr(C)]
struct Question {
    about: u32,
    /// The name of a value, or the number of a command.
    detail: Detail,
}

#[repr(C)]
union Detail {
    name: *const c_char,
    number: u32,
}

/// Where a text goes: memory and its size.
#[repr(C)]
struct Room {
    to: *mut u8,
    size: u32,
}

/// `None`: unknown, the driver then uses what it knows.
///
/// # Safety
/// `output` is a place for the kind of answer: a number for 1, 2, 3 and 7, the address of memory
/// for 4 to 6, a [`Room`] for 8.
unsafe fn answer(data: &Data, question: &Question, output: *mut c_void) -> Option<()> {
    let name = || {
        let name = unsafe { question.detail.name };
        // Safety: a zero-terminated constant in the driver.
        (!name.is_null()).then(|| unsafe { CStr::from_ptr(name) })
    };
    let number = output.cast::<u32>();
    let memory = || Some(unsafe { output.cast::<*mut c_void>().read() }).filter(|p| !p.is_null());
    unsafe {
        match question.about {
            // The resolution to scan with for a wanted one. The machine tells that itself.
            1 => {
                number.write(200);
                number.add(1).write(200);
                return None;
            }
            2 => number.write(u32::from(caps::knows(data, question.detail.number))),
            3 => number.write(data.number("TGcaribration").unwrap_or(0)),
            4 => memory()?.cast::<Caps>().write_unaligned(Caps::read(data)),
            5 => memory()?.cast::<Events>().write_unaligned(Events::read(data)),
            6 => memory()?.cast::<*const u32>().write_unaligned(caps::resolutions(data).as_ptr()),
            7 => {
                number.write(0);
                number.write(data.number(name()?.to_str().ok()?)?);
            }
            8 => {
                let room = &*output.cast::<Room>();
                if room.to.is_null() || room.size == 0 {
                    return None;
                }
                data.query(name()?, REG_SZ, std::slice::from_raw_parts_mut(room.to, room.size as usize))?;
            }
            _ => return None,
        }
    }
    Some(())
}
