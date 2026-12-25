//! A scanner made of paper: keeps settings within limits like a driver, and delivers a bitmap.
use bp_types::CancellationToken;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::*;
use windows::Win32::Devices::ImageAcquisition::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::{CoTaskMemAlloc, IStream};
use windows::Win32::System::Variant::*;

const RESOLUTIONS: [i32; 4] = [100, 200, 300, 600];

pub struct Device {
    numbers: Mutex<BTreeMap<u32, i32>>,
    format: Mutex<GUID>,
    failures: Mutex<VecDeque<HRESULT>>,
    cancel: Mutex<CancellationToken>,
    cancel_at: AtomicI32,
    reached: AtomicI32,
}

impl Device {
    pub fn new() -> Arc<Self> {
        let numbers = [(WIA_IPS_XRES, 100), (WIA_IPS_YRES, 100), (WIA_IPS_XEXTENT, 10), (WIA_IPS_YEXTENT, 10)];
        Arc::new(Self {
            numbers: Mutex::new(numbers.into()),
            format: Mutex::default(),
            failures: Mutex::default(),
            cancel: Mutex::default(),
            cancel_at: AtomicI32::new(i32::MAX),
            reached: AtomicI32::new(0),
        })
    }
    pub fn root(self: &Arc<Self>) -> IWiaItem2 {
        Item { device: self.clone(), root: true }.into()
    }
    pub fn number(&self, id: u32) -> i32 {
        self.numbers.lock().unwrap()[&id]
    }
    pub fn format(&self) -> GUID {
        *self.format.lock().unwrap()
    }
    pub fn fail_with(&self, codes: &[HRESULT]) {
        self.failures.lock().unwrap().extend(codes);
    }
    pub fn cancel_with(&self, token: CancellationToken) {
        *self.cancel.lock().unwrap() = token;
    }
    pub fn cancel_at(&self, percent: i32) {
        self.cancel_at.store(percent, Ordering::Relaxed);
    }
    pub fn reached(&self) -> i32 {
        self.reached.load(Ordering::Relaxed)
    }

    /// Minimum, nominal, maximum, step.
    fn range(&self, id: u32) -> Option<[i32; 4]> {
        match id {
            // The glass: 8.5 x 11.69 inches.
            WIA_IPS_XEXTENT => Some([1, 1, self.number(WIA_IPS_XRES) * 85 / 10, 1]),
            WIA_IPS_YEXTENT => Some([1, 1, self.number(WIA_IPS_YRES) * 1169 / 100, 1]),
            WIA_IPS_BRIGHTNESS | WIA_IPS_CONTRAST => Some([-1000, 0, 1000, 1]),
            _ => None,
        }
    }

    fn set(&self, id: u32, value: i32) -> Result<()> {
        let accepted = match (id, self.range(id)) {
            (_, Some([min, _, max, _])) => (min..=max).contains(&value),
            (WIA_IPS_XRES | WIA_IPS_YRES, _) => RESOLUTIONS.contains(&value),
            (WIA_IPS_CUR_INTENT, _) => matches!(value, 1 | 2 | 4),
            (WIA_IPS_XPOS | WIA_IPS_YPOS, _) => true,
            _ => false,
        };
        if !accepted {
            return Err(E_INVALIDARG.into());
        }
        self.numbers.lock().unwrap().insert(id, value);
        Ok(())
    }

    fn deliver(&self, callback: &IWiaTransferCallback) -> Result<()> {
        if let Some(code) = self.failures.lock().unwrap().pop_front() {
            return Err(code.into());
        }
        let color = self.number(WIA_IPS_CUR_INTENT) == 1;
        let (width, height) = (self.number(WIA_IPS_XEXTENT), self.number(WIA_IPS_YEXTENT));
        let (bits, colors) = if color { (24u16, 0) } else { (8, 256) };
        let offset = 54 + colors * 4;
        let mut head = b"BM\0\0\0\0\0\0\0\0".to_vec();
        for field in [offset, 40, width, height, 1 | i32::from(bits) << 16, 0, 0, 0, 0, 0, 0] {
            head.extend(field.to_le_bytes());
        }
        (0..colors).for_each(|v| head.extend([v as u8, v as u8, v as u8, 0]));
        let row = vec![180u8; ((width * i32::from(bits) + 31) / 32 * 4) as usize];

        let write = |stream: &IStream, data: &[u8]| {
            // SAFETY: pointer and length belong together.
            unsafe { stream.Write(data.as_ptr().cast(), data.len() as u32, None) }.ok()
        };
        // SAFETY: valid arguments, as from the WIA service.
        unsafe {
            let stream = callback.GetNextStream(0, &BSTR::from("Flatbed"), &BSTR::from(r"0000\Root\Flatbed"))?;
            write(&stream, &head)?;
            for y in 0..height {
                write(&stream, &row)?;
                if (y + 1) % (height / 10) != 0 {
                    continue;
                }
                let percent = (y + 1) * 100 / height;
                self.reached.store(percent, Ordering::Relaxed);
                let params = WiaTransferParams {
                    lMessage: WIA_TRANSFER_MSG_STATUS as i32,
                    lPercentComplete: percent,
                    ..Default::default()
                };
                // As the generated wrapper hides the difference between S_OK and S_FALSE.
                match (callback.vtable().TransferCallback)(callback.as_raw(), 0, &params) {
                    S_OK => {}
                    S_FALSE => return Err(S_FALSE.into()),
                    code => return code.ok(),
                }
                if percent >= self.cancel_at.load(Ordering::Relaxed) {
                    self.cancel.lock().unwrap().cancel();
                }
            }
        }
        Ok(())
    }
}

/// The scanner itself, or its glass.
#[implement(IWiaItem2, IWiaPropertyStorage, IWiaTransfer)]
struct Item {
    device: Arc<Device>,
    root: bool,
}

/// First a feeder that must not be used, then the glass.
#[implement(IEnumWiaItem2)]
struct Items {
    device: Arc<Device>,
    next: AtomicI32,
}

impl IEnumWiaItem2_Impl for Items_Impl {
    fn Next(&self, _count: u32, item: OutRef<IWiaItem2>, _fetched: *mut u32) -> Result<()> {
        let part = Item { device: self.device.clone(), root: false };
        match self.next.fetch_add(1, Ordering::Relaxed) {
            0 => item.write(Some(self.device.root())),
            1 => item.write(Some(part.into())),
            _ => Err(S_FALSE.into()),
        }
    }
    fn Skip(&self, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Reset(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Clone(&self) -> Result<IEnumWiaItem2> {
        Err(E_NOTIMPL.into())
    }
    fn GetCount(&self) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }
}

impl IWiaPropertyStorage_Impl for Item_Impl {
    fn ReadMultiple(&self, count: u32, ids: *const PROPSPEC, values: *mut PROPVARIANT) -> Result<()> {
        assert_eq!(count, 1);
        // SAFETY: one id and one value, as asserted.
        unsafe {
            let id = (*ids).Anonymous.propid;
            let value = match id {
                WIA_DIP_DEV_NAME => PROPVARIANT::from("DCP-1610W 掃描器"),
                WIA_DIP_DEV_TYPE => PROPVARIANT::from(0x1_0001),
                _ => match self.device.numbers.lock().unwrap().get(&id) {
                    Some(v) => PROPVARIANT::from(*v),
                    None => return Err(S_FALSE.into()),
                },
            };
            values.write(value);
        }
        Ok(())
    }

    fn WriteMultiple(&self, count: u32, ids: *const PROPSPEC, values: *const PROPVARIANT, first: u32) -> Result<()> {
        assert_eq!((count, first), (1, WIA_IPA_FIRST));
        // SAFETY: one id and one value, as asserted, of the type that is checked.
        unsafe {
            let (id, value) = ((*ids).Anonymous.propid, &(*values).Anonymous.Anonymous);
            assert_eq!((*ids).ulKind, PRSPEC_PROPID);
            if id == WIA_IPA_FORMAT {
                assert_eq!(value.vt, VT_CLSID);
                *self.device.format.lock().unwrap() = *value.Anonymous.puuid;
                return Ok(());
            }
            assert_eq!(value.vt, VT_I4);
            self.device.set(id, value.Anonymous.lVal)
        }
    }

    fn GetPropertyAttributes(&self, count: u32, ids: *const PROPSPEC, flags: *mut u32, values: *mut PROPVARIANT) -> Result<()> {
        assert_eq!(count, 1);
        // SAFETY: one id, one set of flags and one value, as asserted. The numbers are copied to
        // memory from the allocator that PROPVARIANT frees with.
        unsafe {
            let id = (*ids).Anonymous.propid;
            let (kind, numbers) = match (id, self.device.range(id)) {
                (_, Some(range)) => (WIA_PROP_RANGE, range.to_vec()),
                (WIA_IPS_XRES | WIA_IPS_YRES, _) => (WIA_PROP_LIST, [&[4, 300][..], &RESOLUTIONS].concat()),
                _ => return Err(E_INVALIDARG.into()),
            };
            flags.write(WIA_PROP_READ | WIA_PROP_WRITE | kind);
            let memory = CoTaskMemAlloc(numbers.len() * 4).cast::<i32>();
            memory.copy_from_nonoverlapping(numbers.as_ptr(), numbers.len());
            let mut value = PROPVARIANT::default();
            let inner = &mut *value.Anonymous.Anonymous;
            inner.vt = VARENUM(VT_VECTOR.0 | VT_I4.0);
            inner.Anonymous.cal = CAL { cElems: numbers.len() as u32, pElems: memory };
            values.write(value);
        }
        Ok(())
    }

    fn DeleteMultiple(&self, _: u32, _: *const PROPSPEC) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ReadPropertyNames(&self, _: u32, _: *const u32, _: *mut PWSTR) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn WritePropertyNames(&self, _: u32, _: *const u32, _: *const PCWSTR) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn DeletePropertyNames(&self, _: u32, _: *const u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Commit(&self, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Revert(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Enum(&self) -> Result<IEnumSTATPROPSTG> {
        Err(E_NOTIMPL.into())
    }
    fn SetTimes(&self, _: *const FILETIME, _: *const FILETIME, _: *const FILETIME) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetClass(&self, _: *const GUID) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Stat(&self, _: *mut STATPROPSETSTG) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetCount(&self) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }
    fn GetPropertyStream(&self, _: *mut GUID, _: OutRef<IStream>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetPropertyStream(&self, _: *mut GUID, _: Ref<IStream>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IWiaTransfer_Impl for Item_Impl {
    fn Download(&self, _flags: i32, callback: Ref<IWiaTransferCallback>) -> Result<()> {
        assert!(!self.root, "transfers from the glass");
        self.device.deliver(callback.ok()?)
    }
    fn Upload(&self, _: i32, _: Ref<IStream>, _: Ref<IWiaTransferCallback>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Cancel(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn EnumWIA_FORMAT_INFO(&self) -> Result<IEnumWIA_FORMAT_INFO> {
        Err(E_NOTIMPL.into())
    }
}

impl IWiaItem2_Impl for Item_Impl {
    fn EnumChildItems(&self, _category: *const GUID) -> Result<IEnumWiaItem2> {
        Ok(Items { device: self.device.clone(), next: AtomicI32::new(0) }.into())
    }
    fn GetItemCategory(&self) -> Result<GUID> {
        Ok(if self.root { WIA_CATEGORY_FEEDER } else { WIA_CATEGORY_FLATBED })
    }
    fn GetItemType(&self) -> Result<i32> {
        Ok((WiaItemTypeTransfer | WiaItemTypeImage) as i32)
    }
    fn CreateChildItem(&self, _: i32, _: i32, _: &BSTR) -> Result<IWiaItem2> {
        Err(E_NOTIMPL.into())
    }
    fn DeleteItem(&self, _: i32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn FindItemByName(&self, _: i32, _: &BSTR) -> Result<IWiaItem2> {
        Err(E_NOTIMPL.into())
    }
    fn DeviceDlg(&self, _: i32, _: HWND, _: &BSTR, _: &BSTR, _: *mut i32, _: *mut *mut BSTR, _: OutRef<IWiaItem2>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn DeviceCommand(&self, _: i32, _: *const GUID, _: OutRef<IWiaItem2>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn EnumDeviceCapabilities(&self, _: i32) -> Result<IEnumWIA_DEV_CAPS> {
        Err(E_NOTIMPL.into())
    }
    fn CheckExtension(&self, _: i32, _: &BSTR, _: *const GUID, _: *mut BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetExtension(&self, _: i32, _: &BSTR, _: *const GUID, _: *mut *mut core::ffi::c_void) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetParentItem(&self) -> Result<IWiaItem2> {
        Err(E_NOTIMPL.into())
    }
    fn GetRootItem(&self) -> Result<IWiaItem2> {
        Ok(self.device.root())
    }
    fn GetPreviewComponent(&self, _: i32) -> Result<IWiaPreview> {
        Err(E_NOTIMPL.into())
    }
    fn EnumRegisterEventInfo(&self, _: i32, _: *const GUID) -> Result<IEnumWIA_DEV_CAPS> {
        Err(E_NOTIMPL.into())
    }
    fn Diagnostic(&self, _: u32, _: *const u8) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}
