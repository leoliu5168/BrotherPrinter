//! Does Windows have a scanner device for our machine, so that other programs can scan?
use super::super::model::Model;
use super::{error, until_zero};
use bp_types::Result;
use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;

/// Asks the device manager for present imaging devices; the WIA service need not run for that.
pub fn device(model: &Model) -> Result<Option<String>> {
    let set = unsafe { SetupDiGetClassDevsW(Some(&GUID_DEVCLASS_IMAGE), PCWSTR::null(), None, DIGCF_PRESENT) };
    let set = set.map_err(|e| error("SetupDiGetClassDevs", &e))?;
    let mut found = None;
    for index in 0.. {
        let mut device = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        // Fails after the last one.
        if unsafe { SetupDiEnumDeviceInfo(set, index, &mut device) }.is_err() {
            break;
        }
        let names = [SPDRP_FRIENDLYNAME, SPDRP_DEVICEDESC].map(|what| {
            let mut text = [0u16; 256];
            // Safety: u16s may be written as bytes.
            let bytes = unsafe { std::slice::from_raw_parts_mut(text.as_mut_ptr().cast::<u8>(), size_of_val(&text)) };
            let read = unsafe { SetupDiGetDeviceRegistryPropertyW(set, &device, what, None, Some(bytes), None) };
            read.map(|()| String::from_utf16_lossy(until_zero(&text))).unwrap_or_default()
        });
        if let Some((_, name)) = model.best(&names) {
            found = Some(name.clone());
            break;
        }
    }
    let _ = unsafe { SetupDiDestroyDeviceInfoList(set) };
    Ok(found)
}
