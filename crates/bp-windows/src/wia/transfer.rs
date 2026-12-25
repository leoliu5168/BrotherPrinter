//! WIA 2.0: finding the scanner, its settings, and the transfer.
use super::{bitmap, choose, error_code, extent, resolution, Range, Scanner};
use crate::com::{on_thread, Apartment};
use bp_types::*;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use windows::core::{implement, Interface, BSTR, GUID, HSTRING};
use windows::Win32::Devices::ImageAcquisition::*;
use windows::Win32::Foundation::S_FALSE;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_TEMPORARY;
use windows::Win32::System::Com::StructuredStorage::{
    InitPropVariantFromCLSID, PROPSPEC, PROPSPEC_0, PROPVARIANT, PRSPEC_PROPID,
};
use windows::Win32::System::Com::{
    CoCreateInstance, IStream, CLSCTX_LOCAL_SERVER, STGC_DEFAULT, STGM_CREATE, STGM_READWRITE, STGM_SHARE_DENY_WRITE,
};
use windows::Win32::System::Variant::{VT_BSTR, VT_I4, VT_UI4, VT_VECTOR};
use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;

/// Without any sign of life for this long the driver is considered stuck. Long enough for a machine
/// that wakes up, warms its lamp, and scans a strip at 600 dpi.
const SILENCE: Duration = Duration::from_secs(60);
/// How long a busy machine is asked again. It may still be finishing a direct connection.
const BUSY: Duration = Duration::from_secs(15);

pub async fn run(ip: IpAddr, req: &ScanRequest, out_dir: &Path, ctx: &JobCtx) -> Result<Vec<ScannedPage>> {
    if ctx.cancel.is_cancelled() {
        return Err(AppError::cancelled());
    }
    ctx.report(JobPhase::Connecting, None, None, None);
    let link = Arc::new(Link { ctx: ctx.clone(), gone: AtomicBool::new(false), heard: Mutex::new(Instant::now()) });
    let _gone = Gone(link.clone());
    let (working, req, dir) = (link.clone(), req.clone(), out_dir.to_path_buf());
    let mut result = on_thread("wia", move || scan(&req, &dir, &working, |pages| acquire(ip, &req, &working, pages)))?;
    loop {
        let quiet = link.heard().elapsed();
        let Some(left) = SILENCE.checked_sub(quiet) else {
            return Err(AppError::new(ErrorCode::Timeout, format!("the scanner driver was silent for {} s", quiet.as_secs())));
        };
        tokio::select! {
            r = &mut result => return r.unwrap_or_else(|_| Err(AppError::new(ErrorCode::Internal, "the scan thread died"))),
            _ = ctx.cancel.cancelled() => return Err(AppError::cancelled()),
            _ = tokio::time::sleep(left) => {}
        }
    }
}

/// Between the caller and the thread that is inside the driver, which outlives a cancellation until
/// the driver lets go.
struct Link {
    ctx: JobCtx,
    gone: AtomicBool,
    heard: Mutex<Instant>,
}

/// The caller is gone, by return or because its future was dropped.
struct Gone(Arc<Link>);

impl Drop for Gone {
    fn drop(&mut self) {
        self.0.gone.store(true, Ordering::Relaxed);
    }
}

impl Link {
    fn heard(&self) -> MutexGuard<'_, Instant> {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_gone(&self) -> bool {
        self.gone.load(Ordering::Relaxed) || self.ctx.cancel.is_cancelled()
    }

    fn check(&self) -> Result<()> {
        *self.heard() = Instant::now();
        if self.is_gone() {
            Err(AppError::cancelled())
        } else {
            Ok(())
        }
    }

    fn report(&self, phase: JobPhase, progress: Option<f32>) {
        *self.heard() = Instant::now();
        if !self.is_gone() {
            self.ctx.report(phase, progress, Some(1), None);
        }
    }
}

/// `acquire` leaves bitmaps in `Pages` and returns their resolution.
fn scan(
    req: &ScanRequest,
    dir: &Path,
    link: &Arc<Link>,
    acquire: impl FnOnce(&Arc<Pages>) -> Result<u16>,
) -> Result<Vec<ScannedPage>> {
    static NTH: AtomicU32 = AtomicU32::new(0);
    std::fs::create_dir_all(dir).map_err(|e| AppError::new(ErrorCode::FileAccess, format!("scan folder: {e}")))?;
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let id = format!("wia-{stamp}-{}", NTH.fetch_add(1, Ordering::Relaxed));

    let pages = Arc::new(Pages { base: dir.join(&id), files: Mutex::default() });
    let dpi = acquire(&pages)?;
    link.report(JobPhase::Processing, None);

    let mut scanned = Vec::new();
    for (i, file) in pages.files().iter().enumerate() {
        let id = if i == 0 { id.clone() } else { format!("{id}-{i}") };
        let path = dir.join(format!("{id}.jpg"));
        let (width, height) = bitmap::to_jpeg(file, &path, req.color, dpi)?;
        let bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
        scanned.push(ScannedPage { id, path, width, height, dpi, bytes });
    }
    if let Err(e) = link.check() {
        scanned.iter().for_each(|p| _ = std::fs::remove_file(&p.path));
        return Err(e);
    }
    if scanned.is_empty() {
        return Err(AppError::new(ErrorCode::Protocol, "the driver delivered no page"));
    }
    Ok(scanned)
}

/// Everything that involves COM. Returns the resolution that was used.
fn acquire(ip: IpAddr, req: &ScanRequest, link: &Arc<Link>, pages: &Arc<Pages>) -> Result<u16> {
    // First in, last out: all interfaces below are released before COM ends on this thread.
    let _com = Apartment::enter()?;
    // SAFETY: COM is initialised on this thread.
    let manager: IWiaDevMgr2 = unsafe { CoCreateInstance(&WiaDevMgr2, None, CLSCTX_LOCAL_SERVER) }
        .map_err(|e| AppError::new(ErrorCode::DriverMissing, format!("no scanner service: {e}")))?;
    let scanner = find(&manager, ip)?;
    tracing::info!("scanning with {} ({})", scanner.name, scanner.id);
    link.check()?;

    // SAFETY: a plain COM call; the string outlives it.
    let root = patiently(link, || unsafe { manager.CreateDevice(0, &BSTR::from(scanner.id.as_str())) })?;
    transfer(&root, req, link, pages)
}

fn transfer(root: &IWiaItem2, req: &ScanRequest, link: &Arc<Link>, pages: &Arc<Pages>) -> Result<u16> {
    let item = flatbed(root)?;
    let dpi = configure(root, &item, req)?;
    link.check()?;

    let transfer: IWiaTransfer = item.cast().map_err(|e| failed("the driver cannot transfer", &e))?;
    let callback: IWiaTransferCallback = Callback { link: link.clone(), pages: pages.clone() }.into();
    link.report(JobPhase::Scanning, Some(0.0));
    let result = patiently(link, || {
        pages.clear();
        // SAFETY: the calls back arrive on this thread while Download waits.
        unsafe { transfer.Download(0, &callback) }
    });
    // The streams belong to this apartment too.
    let written = pages.close();
    link.check()?;
    result?;
    written.map_err(|e| AppError::new(ErrorCode::FileAccess, format!("scanned page: {e}")))?;
    Ok(dpi)
}

/// Asks a busy machine again for a while.
fn patiently<T>(link: &Link, mut step: impl FnMut() -> windows::core::Result<T>) -> Result<T> {
    let begun = Instant::now();
    loop {
        match step() {
            Err(e) if error_code(e.code().0) == ErrorCode::Busy && begun.elapsed() < BUSY => {
                std::thread::sleep(Duration::from_millis(500));
                link.check()?;
            }
            other => return other.map_err(|e| failed("scanner", &e)),
        }
    }
}

fn failed(what: &str, e: &windows::core::Error) -> AppError {
    AppError::new(error_code(e.code().0), format!("{what}: {:#010x} {}", e.code().0, e.message().trim()))
}

/// The names of all scanners that programs can use now. Blocks; needs no apartment.
pub fn names() -> Result<Vec<String>> {
    let _com = Apartment::enter()?;
    // SAFETY: a plain COM call.
    let manager: IWiaDevMgr2 =
        unsafe { CoCreateInstance(&WiaDevMgr2, None, CLSCTX_LOCAL_SERVER) }.map_err(|e| failed("the scanner service", &e))?;
    let found = list(&manager, WIA_DEVINFO_ENUM_LOCAL as i32).map_err(|e| failed("listing scanners", &e))?;
    Ok(found.into_iter().map(|s| s.name).collect())
}

fn find(manager: &IWiaDevMgr2, ip: IpAddr) -> Result<Scanner> {
    let mut all = Vec::new();
    // Those that are switched on come first. The full list has the others too, and then opening it
    // gives the better error.
    for kind in [WIA_DEVINFO_ENUM_LOCAL, WIA_DEVINFO_ENUM_ALL] {
        let found = list(manager, kind as i32).unwrap_or_else(|e| {
            tracing::debug!("no list of scanners: {e}");
            Vec::new()
        });
        if let Some(scanner) = choose(&found, ip) {
            return Ok(scanner.clone());
        }
        all.extend(found.into_iter().map(|s| s.name));
    }
    all.dedup();
    Err(AppError::new(ErrorCode::DriverMissing, format!("no Brother scanner in Windows, only {all:?}")))
}

fn list(manager: &IWiaDevMgr2, kind: i32) -> windows::core::Result<Vec<Scanner>> {
    // SAFETY: plain COM calls; `next` and `count` receive one element.
    unsafe {
        let devices = manager.EnumDeviceInfo(kind)?;
        let mut found = Vec::new();
        loop {
            let (mut next, mut count) = (None, 0);
            devices.Next(1, &mut next, &mut count)?;
            let Some(device) = next.map(Properties) else { return Ok(found) };
            // The high word is the type: 2 and 3 are cameras.
            if matches!(device.number(WIA_DIP_DEV_TYPE).unwrap_or(0) >> 16, 2 | 3) {
                continue;
            }
            let text = |id| device.text(id).unwrap_or_default();
            found.push(Scanner {
                id: text(WIA_DIP_DEV_ID),
                vendor: text(WIA_DIP_VEND_DESC),
                name: text(WIA_DIP_DEV_NAME),
                description: text(WIA_DIP_DEV_DESC),
                port: text(WIA_DIP_PORT_NAME),
            });
        }
    }
}

/// The glass. Drivers written for the older WIA do not say which item that is, but then it is the
/// only one that can transfer something.
fn flatbed(root: &IWiaItem2) -> Result<IWiaItem2> {
    let mut fallback = None;
    // SAFETY: plain COM calls; `next` and `count` receive one element.
    unsafe {
        let items = root.EnumChildItems(None).map_err(|e| failed("listing the scanner's parts", &e))?;
        loop {
            let (mut next, mut count) = (None, 0);
            items.Next(1, &mut next, &mut count).map_err(|e| failed("listing the scanner's parts", &e))?;
            let Some(item) = next else { break };
            let category = item.GetItemCategory().ok();
            if category == Some(WIA_CATEGORY_FLATBED) {
                return Ok(item);
            }
            let kind = item.GetItemType().unwrap_or(0) as u32;
            if category != Some(WIA_CATEGORY_FEEDER) && kind & WiaItemTypeTransfer != 0 {
                fallback.get_or_insert(item);
            }
        }
    }
    fallback.ok_or_else(|| AppError::new(ErrorCode::Protocol, "the driver offers no flatbed"))
}

/// Returns the resolution the driver settled on.
fn configure(root: &IWiaItem2, item: &IWiaItem2, req: &ScanRequest) -> Result<u16> {
    let (device, page) = (properties(root)?, properties(item)?);
    let optional = |what: &str, result: windows::core::Result<()>| {
        if let Err(e) = result {
            tracing::debug!("the driver keeps its own {what}: {e}");
        }
    };
    optional("paper source", device.set(WIA_DPS_DOCUMENT_HANDLING_SELECT, FLATBED as i32));

    // The intent first: it resets the settings that follow.
    let (intent, data) = match req.color {
        ScanColor::Color => (WIA_INTENT_IMAGE_TYPE_COLOR, WIA_DATA_COLOR),
        ScanColor::Gray => (WIA_INTENT_IMAGE_TYPE_GRAYSCALE, WIA_DATA_GRAYSCALE),
        // Our own threshold keeps thin strokes that a 1-bit scan loses.
        ScanColor::BlackWhite => (WIA_INTENT_IMAGE_TYPE_GRAYSCALE, WIA_DATA_GRAYSCALE),
    };
    if page.set(WIA_IPS_CUR_INTENT, intent as i32).is_err() {
        optional("colours", page.set(WIA_IPA_DATATYPE, data as i32));
    }

    let wanted = i32::from(req.dpi);
    for axis in [WIA_IPS_XRES, WIA_IPS_YRES] {
        if page.set(axis, wanted).is_err() {
            let supported = match page.range(axis) {
                Some(range) => vec![range.fit(wanted)],
                None => page.list(axis),
            };
            if let Some(nearest) = resolution(wanted, &supported) {
                optional("resolution", page.set(axis, nearest));
            }
        }
    }
    let dpi = page.number(WIA_IPS_XRES).filter(|d| *d > 0).unwrap_or(wanted) as u32;
    let dpi_y = page.number(WIA_IPS_YRES).filter(|d| *d > 0).unwrap_or(wanted) as u32;

    let (width, height) = req.paper.size_tenth_mm();
    optional("left edge", page.set(WIA_IPS_XPOS, 0));
    optional("top edge", page.set(WIA_IPS_YPOS, 0));
    for (axis, size) in [(WIA_IPS_XEXTENT, extent(width, dpi)), (WIA_IPS_YEXTENT, extent(height, dpi_y))] {
        let size = page.range(axis).map_or(size, |range| range.fit(size));
        // Some drivers insist on whole bytes without saying so.
        let result = page.set(axis, size).or_else(|_| page.set(axis, size / 8 * 8));
        optional("page size", result);
    }
    for (setting, percent) in [(WIA_IPS_BRIGHTNESS, req.brightness), (WIA_IPS_CONTRAST, req.contrast)] {
        let range = page.range(setting).unwrap_or(Range { min: -1000, nominal: 0, max: 1000, step: 1 });
        optional("brightness", page.set(setting, range.level(percent)));
    }
    page.set_id(WIA_IPA_FORMAT, &WiaImgFmt_BMP).map_err(|e| failed("the driver delivers no bitmaps", &e))?;
    optional("compression", page.set(WIA_IPA_COMPRESSION, WIA_COMPRESSION_NONE as i32));
    u16::try_from(dpi).map_err(|_| AppError::new(ErrorCode::Protocol, format!("resolution {dpi}")))
}

// -------------------------------------------------------------- properties ---

struct Properties(IWiaPropertyStorage);

fn properties(item: &IWiaItem2) -> Result<Properties> {
    item.cast().map(Properties).map_err(|e| failed("reading the scanner's settings", &e))
}

fn spec(id: u32) -> PROPSPEC {
    PROPSPEC { ulKind: PRSPEC_PROPID, Anonymous: PROPSPEC_0 { propid: id } }
}

impl Properties {
    /// None when the device does not have this one.
    fn read(&self, id: u32) -> Option<PROPVARIANT> {
        let mut value = PROPVARIANT::default();
        // SAFETY: one id, one value, which PROPVARIANT frees when dropped.
        unsafe { self.0.ReadMultiple(1, &spec(id), &mut value) }.ok()?;
        (!value.is_empty()).then_some(value)
    }

    fn number(&self, id: u32) -> Option<i32> {
        let value = self.read(id)?;
        // SAFETY: the type says which member of the union is valid. UI4 is as large as I4.
        unsafe {
            let inner = &value.Anonymous.Anonymous;
            (inner.vt == VT_I4 || inner.vt == VT_UI4).then(|| inner.Anonymous.lVal)
        }
    }

    fn text(&self, id: u32) -> Option<String> {
        let value = self.read(id)?;
        // SAFETY: the type says which member of the union is valid.
        unsafe {
            let inner = &value.Anonymous.Anonymous;
            (inner.vt == VT_BSTR).then(|| inner.Anonymous.bstrVal.to_string())
        }
    }

    fn write(&self, id: u32, value: &PROPVARIANT) -> windows::core::Result<()> {
        // SAFETY: one id and one value, which WIA copies.
        unsafe { self.0.WriteMultiple(1, &spec(id), value, WIA_IPA_FIRST) }
    }

    fn set(&self, id: u32, value: i32) -> windows::core::Result<()> {
        self.write(id, &PROPVARIANT::from(value))
    }

    fn set_id(&self, id: u32, value: &GUID) -> windows::core::Result<()> {
        // SAFETY: allocates the copy that PROPVARIANT frees when dropped.
        self.write(id, &unsafe { InitPropVariantFromCLSID(value) }?)
    }

    /// The access flags, and the accepted values as a flat list.
    fn accepted(&self, id: u32) -> Option<(u32, Vec<i32>)> {
        let (mut flags, mut value) = (0, PROPVARIANT::default());
        // SAFETY: one id, one set of flags, one value, which PROPVARIANT frees when dropped.
        unsafe { self.0.GetPropertyAttributes(1, &spec(id), &mut flags, &mut value) }.ok()?;
        // SAFETY: the type says which member of the union is valid. Signed and unsigned vectors
        // have the same layout.
        let numbers = unsafe {
            let inner = &value.Anonymous.Anonymous;
            if inner.vt.0 != VT_VECTOR.0 | VT_I4.0 && inner.vt.0 != VT_VECTOR.0 | VT_UI4.0 {
                return None;
            }
            let vector = inner.Anonymous.cal;
            if vector.pElems.is_null() {
                return None;
            }
            std::slice::from_raw_parts(vector.pElems, vector.cElems as usize).to_vec()
        };
        Some((flags, numbers))
    }

    fn range(&self, id: u32) -> Option<Range> {
        match self.accepted(id)? {
            (flags, v) if flags & WIA_PROP_RANGE != 0 => match v[..] {
                [min, nominal, max, step, ..] if min <= nominal && nominal <= max => Some(Range { min, nominal, max, step }),
                _ => None,
            },
            _ => None,
        }
    }

    fn list(&self, id: u32) -> Vec<i32> {
        match self.accepted(id) {
            // Preceded by the count and the default.
            Some((flags, v)) if flags & WIA_PROP_LIST != 0 => v.into_iter().skip(WIA_LIST_VALUES as usize).collect(),
            _ => Vec::new(),
        }
    }
}

// ---------------------------------------------------------------- transfer ---

/// Bitmaps on their way through the disk. Removed when nobody needs them any more.
struct Pages {
    base: PathBuf,
    files: Mutex<Vec<(PathBuf, Option<IStream>)>>,
}

// SAFETY: the only part that is bound to a thread is IStream. `add` runs in the callback, which COM
// delivers to the apartment that called Download; `close` and `clear` run right before and after
// Download on the same thread. Afterwards there are only paths left.
unsafe impl Send for Pages {}
// SAFETY: as above, and the list is behind a mutex.
unsafe impl Sync for Pages {}

impl Pages {
    fn lock(&self) -> MutexGuard<'_, Vec<(PathBuf, Option<IStream>)>> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self) -> windows::core::Result<IStream> {
        let mut files = self.lock();
        let mut path = self.base.clone().into_os_string();
        path.push(format!("-{}.bmp", files.len()));
        let path = PathBuf::from(path);
        // Readers are allowed, so that a reference the driver keeps does not lock us out.
        let mode = STGM_CREATE | STGM_READWRITE | STGM_SHARE_DENY_WRITE;
        // SAFETY: plain call; the string outlives it.
        let stream =
            unsafe { SHCreateStreamOnFileEx(&HSTRING::from(path.as_path()), mode.0, FILE_ATTRIBUTE_TEMPORARY.0, true, None) }?;
        files.push((path, Some(stream.clone())));
        Ok(stream)
    }

    /// Writes out what is still buffered and lets go of the streams.
    fn close(&self) -> windows::core::Result<()> {
        let mut result = Ok(());
        for (_, stream) in self.lock().iter_mut() {
            if let Some(stream) = stream.take() {
                // SAFETY: plain COM call.
                result = result.and(unsafe { stream.Commit(STGC_DEFAULT) });
            }
        }
        result
    }

    /// Forgets an attempt that failed half way.
    fn clear(&self) {
        let _ = self.close();
        self.lock().drain(..).for_each(|(path, _)| _ = std::fs::remove_file(path));
    }

    fn files(&self) -> Vec<PathBuf> {
        self.lock().iter().map(|(path, _)| path.clone()).collect()
    }
}

impl Drop for Pages {
    fn drop(&mut self) {
        self.clear();
    }
}

#[implement(IWiaTransferCallback)]
struct Callback {
    link: Arc<Link>,
    pages: Arc<Pages>,
}

impl IWiaTransferCallback_Impl for Callback_Impl {
    fn TransferCallback(&self, _flags: i32, params: *const WiaTransferParams) -> windows::core::Result<()> {
        // SAFETY: null or valid during the call.
        if let Some(params) = unsafe { params.as_ref() } {
            match params.lMessage as u32 {
                WIA_TRANSFER_MSG_STATUS => {
                    let progress = params.lPercentComplete.clamp(0, 100) as f32 / 100.0;
                    self.link.report(JobPhase::Scanning, Some(progress));
                }
                WIA_TRANSFER_MSG_DEVICE_STATUS => {
                    tracing::debug!("scanner status {:#010x}", params.hrErrorStatus.0);
                    self.link.report(JobPhase::Scanning, None);
                }
                _ => *self.link.heard() = Instant::now(),
            }
        }
        if self.link.is_gone() {
            // Not a failure: this is how an application cancels.
            return Err(S_FALSE.into());
        }
        Ok(())
    }

    fn GetNextStream(&self, _flags: i32, _name: &BSTR, _full_name: &BSTR) -> windows::core::Result<IStream> {
        self.pages.add()
    }
}

#[cfg(test)]
#[path = "fake.rs"]
mod fake;

#[cfg(test)]
mod tests {
    use super::fake::Device;
    use super::*;

    fn request() -> ScanRequest {
        ScanRequest {
            dpi: 300,
            color: ScanColor::Gray,
            paper: PaperSize::A4,
            brightness: 50,
            contrast: 50,
            route: ScanRoute::OsDriver,
        }
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bp-wia-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn without_a_scanner_the_driver_is_missing() {
        let dir = folder("none");
        let (ctx, _progress) = JobCtx::new();
        let begun = Instant::now();
        let error = runtime().block_on(run([192, 0, 2, 1].into(), &request(), &dir, &ctx)).unwrap_err();
        println!("{error} after {:?}", begun.elapsed());
        assert_eq!(error.code, ErrorCode::DriverMissing, "{error}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn cancelling_does_not_wait_for_the_driver() {
        let dir = folder("cancel");
        let (ctx, _progress) = JobCtx::new();
        let (cancel, target) = (ctx.cancel.clone(), dir.clone());
        let begun = runtime().block_on(async move {
            let job = tokio::spawn(async move { run([192, 0, 2, 1].into(), &request(), &target, &ctx).await });
            tokio::time::sleep(Duration::from_millis(5)).await;
            cancel.cancel();
            let begun = Instant::now();
            // Without a scanner the answer may win the race.
            assert!(matches!(job.await.unwrap().unwrap_err().code, ErrorCode::Cancelled | ErrorCode::DriverMissing));
            begun
        });
        assert!(begun.elapsed() < Duration::from_millis(300), "{:?}", begun.elapsed());
    }

    /// A scan with everything but the search for the scanner.
    fn scan_with(device: &Arc<Device>, name: &str, req: &ScanRequest) -> (Result<Vec<ScannedPage>>, Vec<Progress>, Vec<String>) {
        let dir = folder(name);
        let _com = Apartment::enter().unwrap();
        let (ctx, mut progress) = JobCtx::new();
        device.cancel_with(ctx.cancel.clone());
        let link = Arc::new(Link { ctx, gone: AtomicBool::new(false), heard: Mutex::new(Instant::now()) });
        let root = device.root();
        let result = scan(req, &dir, &link, |pages| transfer(&root, req, &link, pages));
        drop(link);
        let reported = std::iter::from_fn(|| progress.try_recv().ok()).collect();
        let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        if let Ok([page]) = result.as_deref() {
            // Decodable, and as large as it claims.
            let mut decoder = jpeg_decoder::Decoder::new(std::fs::File::open(&page.path).unwrap());
            let pixels = decoder.decode().unwrap();
            assert_eq!(pixels.len() % (page.width * page.height) as usize, 0);
            assert_eq!(left, [format!("{}.jpg", page.id)], "only the page itself stays");
        }
        std::fs::remove_dir_all(dir).unwrap();
        (result, reported, left)
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn scans_a_page_with_the_requested_settings() {
        let device = Device::new();
        let req = ScanRequest { dpi: 100, brightness: 75, contrast: 20, ..request() };
        let (result, progress, _) = scan_with(&device, "page", &req);
        let page = &result.unwrap()[0];
        assert_eq!((page.width, page.height, page.dpi), (827, 1169, 100));
        assert_eq!(device.number(WIA_IPS_CUR_INTENT), WIA_INTENT_IMAGE_TYPE_GRAYSCALE as i32);
        assert_eq!((device.number(WIA_IPS_BRIGHTNESS), device.number(WIA_IPS_CONTRAST)), (500, -600));
        assert_eq!(device.format(), WiaImgFmt_BMP);

        let shares: Vec<_> = progress.iter().filter(|p| p.phase == JobPhase::Scanning).filter_map(|p| p.progress).collect();
        assert!(shares.len() > 5 && shares.is_sorted(), "{shares:?}");
        assert_eq!(progress.last().unwrap().phase, JobPhase::Processing);
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn makes_do_with_what_the_driver_accepts() {
        let device = Device::new();
        // 150 dpi is not offered, and the glass ends before Legal paper does.
        let req = ScanRequest { dpi: 150, color: ScanColor::Color, paper: PaperSize::Legal, ..request() };
        let page = &scan_with(&device, "limits", &req).0.unwrap()[0];
        assert_eq!((page.width, page.height, page.dpi), (1700, 2338, 200));
        assert_eq!(device.number(WIA_IPS_CUR_INTENT), WIA_INTENT_IMAGE_TYPE_COLOR as i32);
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn asks_a_busy_scanner_again_and_explains_other_failures() {
        let device = Device::new();
        device.fail_with(&[WIA_ERROR_BUSY, WIA_ERROR_WARMING_UP]);
        let req = ScanRequest { dpi: 100, ..request() };
        assert!(scan_with(&device, "busy", &req).0.is_ok());

        device.fail_with(&[WIA_ERROR_COVER_OPEN]);
        let (result, _, left) = scan_with(&device, "cover", &req);
        assert_eq!(result.unwrap_err().code, ErrorCode::CoverOpen);
        assert_eq!(left, [""; 0]);
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn a_cancelled_transfer_stops_the_driver_and_leaves_no_files() {
        let device = Device::new();
        device.cancel_at(40);
        let (result, progress, left) = scan_with(&device, "stop", &ScanRequest { dpi: 100, ..request() });
        assert_eq!(result.unwrap_err().code, ErrorCode::Cancelled);
        assert_eq!(left, [""; 0]);
        // The driver was told at the next message and did not go on.
        assert!((40..60).contains(&device.reached()), "{}", device.reached());
        assert!(progress.iter().all(|p| p.progress.unwrap_or(0.0) < 0.5));
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn reads_what_windows_knows_about_a_device() {
        let device = Device::new();
        let known = Properties(device.root().cast().unwrap());
        assert_eq!(known.text(WIA_DIP_DEV_NAME).as_deref(), Some("DCP-1610W 掃描器"));
        assert_eq!(known.text(WIA_DIP_DEV_TYPE), None);
        assert_eq!(known.number(WIA_DIP_DEV_TYPE), Some(0x1_0001));
        assert_eq!(known.number(WIA_DIP_BAUDRATE), None);
    }
}
