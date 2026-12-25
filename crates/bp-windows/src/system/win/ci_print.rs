//! Prints like Word does, into a socket instead of a printer, on a CI machine. Same rules and same
//! protection as in `ci`: ignored, refused outside CI, everything is removed again.
//!
//! - `SWIFTPRINT_CAPTURE_DIR`: where the bytes a driver sent are kept, for a look by hand.
use super::super::fetch::{Cabinet, Downloads, Problem};
use super::super::job_reader::{self, listen};
use super::super::task::Setup;
use super::ci::{get, model, printer, tcp, text_driver, Cleanup, NEW, OLD, PORT};
use super::*;
use bp_types::CancellationToken;
use std::time::Instant;
use windows::core::w;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{EndDoc, EndPage, StartDocW, StartPage, DOCINFOW};

const A4: i16 = DMPAPER_A4 as i16;

/// What goes on the test page.
#[derive(Clone, Copy, PartialEq)]
enum Content {
    /// For a driver that knows only characters.
    Words,
    /// A small document: Latin and Chinese text, a black box, a picture from black to white.
    Document,
}

/// One page through GDI with the queue's default settings.
fn print_a_page(queue: &str, content: Content) {
    let name = Wide::new(queue);
    unsafe {
        let dc = CreateDCW(w!("WINSPOOL"), name.ptr(), PCWSTR::null(), None);
        assert!(!dc.is_invalid(), "CreateDC: {}", windows::core::Error::from_thread());
        let caps = |index| GetDeviceCaps(Some(dc), index);
        let dpi = caps(LOGPIXELSY);
        let height_mm = caps(PHYSICALHEIGHT) * 254 / dpi / 10;
        println!("{queue}: {} x {dpi} dpi, page height {height_mm} mm", caps(LOGPIXELSX));
        println!(
            "{queue}: paper {} x {} dots, printable {} x {} from ({}, {})",
            caps(PHYSICALWIDTH),
            caps(PHYSICALHEIGHT),
            caps(HORZRES),
            caps(VERTRES),
            caps(PHYSICALOFFSETX),
            caps(PHYSICALOFFSETY)
        );
        assert!((290..=300).contains(&height_mm), "programs see a page of {height_mm} mm, A4 has 297");
        let document = DOCINFOW { cbSize: size_of::<DOCINFOW>() as i32, lpszDocName: w!("SwiftPrint CI"), ..Default::default() };
        assert!(StartDocW(dc, &document) > 0, "StartDoc: {}", windows::core::Error::from_thread());
        assert!(StartPage(dc) > 0);
        let write = |line: i32, text: &str| {
            let text: Vec<u16> = text.encode_utf16().collect();
            assert!(TextOutW(dc, dpi, dpi * line / 2, &text).as_bool());
        };
        if content == Content::Words {
            write(2, "SwiftPrint");
        } else {
            draw_a_document(dc, dpi, &write);
        }
        assert!(EndPage(dc) > 0 && EndDoc(dc) > 0);
        let _ = DeleteDC(dc);
    }
}

/// # Safety
/// `dc` is a printer with an open page.
unsafe fn draw_a_document(dc: HDC, dpi: i32, write: &dyn Fn(i32, &str)) {
    unsafe {
        // 16 points, in the font of the Taiwanese Windows; GDI takes another one if it is missing.
        let (weight, no) = (FW_NORMAL.0 as i32, 0);
        let font = CreateFontW(
            -dpi * 16 / 72,
            0,
            0,
            0,
            weight,
            no,
            no,
            no,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            DEFAULT_QUALITY,
            0,
            w!("Microsoft JhengHei"),
        );
        let before = SelectObject(dc, font.into());
        let mut face = [0u16; 64];
        GetTextFaceW(dc, Some(&mut face));
        println!("font: {}", String::from_utf16_lossy(until_zero(&face)));
        write(2, "SwiftPrint prints 0123456789 through GDI.");
        write(3, "列印測試：繁體中文，印表機、掃描、影印。");
        SelectObject(dc, before);
        let _ = DeleteObject(font.into());
        let _ = PatBlt(dc, dpi, dpi * 2, dpi * 2, dpi / 2, BLACKNESS);

        // 256 shades side by side, 4 x 1 inch.
        #[repr(C)]
        struct Shades {
            header: BITMAPINFOHEADER,
            colors: [RGBQUAD; 256],
        }
        let shades = Shades {
            header: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 256,
                biHeight: 1,
                biPlanes: 1,
                biBitCount: 8,
                ..Default::default()
            },
            colors: std::array::from_fn(|i| RGBQUAD { rgbBlue: i as u8, rgbGreen: i as u8, rgbRed: i as u8, rgbReserved: 0 }),
        };
        let row: [u8; 256] = std::array::from_fn(|i| i as u8);
        let (bits, info) = (Some(row.as_ptr().cast()), (&raw const shades).cast());
        let drawn = StretchDIBits(dc, dpi, dpi * 3, dpi * 4, dpi, 0, 0, 256, 1, bits, info, DIB_RGB_COLORS, SRCCOPY);
        assert!(drawn > 0, "StretchDIBits: {}", windows::core::Error::from_thread());
    }
}

/// Queue on a listening port, one page, the bytes that arrived.
fn capture(queue: &'static str, driver: &spooler::DriverInfo, content: Content) -> Vec<u8> {
    let (address, job) = listen();
    spooler::set_tcp_target(PORT, address).unwrap();
    spooler::add_queue(queue, PORT, driver).unwrap();
    println!("{queue}: paper {} before", spooler::paper(queue).unwrap());
    spooler::prefer_a4(queue).unwrap();
    assert_eq!(spooler::paper(queue).unwrap(), A4);
    let start = Instant::now();
    print_a_page(queue, content);
    let job = job.recv_timeout(Duration::from_secs(180)).unwrap_or_else(|_| {
        panic!("nothing arrived; queue {:?}, jobs {:?}", get(queue), spooler::jobs(queue));
    });
    println!("{queue}: {} bytes after {:?}", job.len(), start.elapsed());
    job
}

#[test]
#[ignore = "changes the printers of this PC; for CI only"]
fn system_gdi_prints_through_our_port() {
    const QUEUE: &str = "SwiftPrint CI Text";
    let _cleanup = Cleanup::start(QUEUE);
    let job = capture(QUEUE, &text_driver(), Content::Words);
    let text = String::from_utf8_lossy(&job);
    assert!(text.contains("SwiftPrint"), "{text:?}");
}

fn real_downloads() -> Downloads {
    Downloads::of(&model(), arch())
}

#[test]
#[ignore = "changes the printers of this PC; for CI only"]
fn system_class_driver_speaks_our_raster_language() {
    let only_class = Downloads { exact: None, ..real_downloads() };
    prints_a_document("SwiftPrint CI Class", only_class, "Brother Laser Type1 Class Driver", "class-driver");
}

#[test]
#[ignore = "changes the printers of this PC; for CI only"]
fn system_brothers_own_driver_speaks_our_raster_language() {
    prints_a_document("SwiftPrint CI Brother", real_downloads(), "Brother DCP-1610W series", "brother-driver");
}

/// Downloads and installs the driver like setup does, prints a page through it and takes the job
/// apart, next to ours for the same picture.
fn prints_a_document(queue: &'static str, downloads: Downloads, expected: &str, files: &str) {
    let _cleanup = Cleanup::start(queue);
    let model = model();
    // Exactly what setup does on a new PC: nothing in Windows, nothing in Downloads, so Microsoft.
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let (start, say) = (Instant::now(), |step: &str| println!("step: {step}"));
    let found = runtime.block_on(driver::find(&model, None, downloads, &CancellationToken::new(), &say));
    let found = found.unwrap_or_else(|missing| match missing.download {
        Some(problem) => panic!("DOWNLOAD FAILED, nothing is wrong with the driver: {} ({problem:?})", problem.text()),
        None => panic!("{}", missing.error),
    });
    println!("driver: {} from {:?} after {:?}", found.name, found.source, start.elapsed());
    assert_eq!(found.name, expected);
    let setup = Setup {
        model: model.clone(),
        ip: NEW,
        name: queue.into(),
        port: PORT.into(),
        driver: found.name.clone(),
        source: found.source.clone(),
        scanner: None,
    };
    let (info, _) = repair::install_driver(&setup, &mut None).unwrap();
    println!("installed after {:?}: {info:?}", start.elapsed());

    let bytes = capture(queue, &info, Content::Document);
    // Kept before anything is asked of it: if we cannot read it, it is worth all the more.
    keep(&format!("{files}.prn"), |path| std::fs::write(path, &bytes).unwrap());
    let theirs = job_reader::read(&bytes);
    let pages = theirs.pages();
    assert_eq!(pages.len(), 1, "{:?}", theirs.outline());
    let page = pages[0];
    keep(&format!("{files}.png"), |path| page.save_png(path, 600));

    // Our own job for the same picture, to learn from the differences.
    let folder = TempDir::new().unwrap();
    let picture = folder.0.join("page.png");
    page.save_png(&picture, 600);
    let ours_bytes = job_reader::our_job(&picture);
    let ours = job_reader::read(&ours_bytes);
    keep(&format!("{files}-ours.prn"), |path| std::fs::write(path, &ours_bytes).unwrap());
    keep(&format!("{files}-ours.png"), |path| ours.pages()[0].save_png(path, 600));
    let names = ["Brother", "SwiftPrint"];
    let report = job_reader::compare(names, [&theirs, &ours]);
    println!("{report}");
    keep(&format!("{files}-comparison.txt"), |path| std::fs::write(path, &report).unwrap());

    let (width, height) = job_reader::our_a4();
    let (their_width, their_height) = (page.bytes_per_line(), page.lines.len());
    println!("A4 raster at 600 dpi: Brother {their_width} bytes x {their_height} lines, ours {width} x {height}");
    // A few dots more or less are something to learn from; another paper or resolution is an error.
    assert!(their_width.abs_diff(width) < 30 && their_height.abs_diff(height) < 200, "not A4 at 600 dpi");
    let text = theirs.outline().join("\n");
    assert!(text.contains("@PJL ENTER LANGUAGE") && text.to_ascii_lowercase().contains("esc*b1030m"), "{text}");
    // The box is 2 x 0.5 inch, 360 000 dots at 600 dpi; text and picture add to it.
    assert!(page.black_dots() > 360_000, "only {} black dots", page.black_dots());
    drop(found);
}

/// The whole of "one click on a new PC", then what may happen to the printer later. Only the
/// machine itself is missing, so the last step cannot be more than Warn.
#[test]
#[ignore = "changes the printers of this PC; for CI only"]
fn system_one_click_on_a_new_pc() {
    use bp_types::*;
    const QUEUE: &str = "Brother DCP-1610W";
    let cleanup = Cleanup::start(QUEUE);
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let click = |ip, downloads| {
        // Nobody reads while setup runs here, so there must be room for every step.
        let (tx, mut rx) = tokio::sync::mpsc::channel(4096);
        let (ctx, _progress) = JobCtx::new();
        let request = SetupRequest { printer: printer(ip), set_default: true, driver_path: None };
        let start = Instant::now();
        let result = runtime.block_on(setup::set_up(&request, downloads, tx, &ctx));
        let mut last = std::collections::HashMap::new();
        while let Ok(step) = rx.try_recv() {
            println!("{:?}: {:?} {}", step.id, step.outcome, step.detail.as_deref().unwrap_or_default());
            last.insert(step.id, (step.outcome, step.detail));
        }
        println!("setup took {:?}: {result:?}", start.elapsed());
        (result, last)
    };
    // Microsoft's file is not what it should be: nothing is installed, and the step says why.
    let real = real_downloads();
    let class = real.class.unwrap();
    let sha256 = "0000000000000000000000000000000000000000000000000000000000000000";
    let wrong: &Cabinet = Box::leak(Box::new(Cabinet { url: class.url, size: class.size, sha256 }));
    let (result, steps) = click(OLD, Downloads { exact: Some(wrong), class: Some(wrong) });
    assert_eq!(result.unwrap_err().code, ErrorCode::DriverMissing);
    let (result, detail) = &steps[&SetupStepId::FindDriver];
    assert_eq!(*result, CheckOutcome::Warn);
    assert!(detail.as_deref().unwrap().contains("從 Microsoft 下載的檔案不正確"), "{detail:?}");
    assert!(steps.len() == 2 && spooler::queue(QUEUE).unwrap().is_none());

    // Now for real.
    let (result, steps) = click(OLD, real);
    result.unwrap_or_else(|e| panic!("{e}; {steps:?}"));
    let outcome = |steps: &std::collections::HashMap<SetupStepId, (CheckOutcome, Option<String>)>, id| steps[&id].0;
    use SetupStepId as Step;
    for id in [Step::FindPrinter, Step::FindDriver, Step::InstallDriver, Step::CreatePort, Step::AddPrinter, Step::SetDefault] {
        assert_eq!(outcome(&steps, id), CheckOutcome::Pass, "{id:?}");
    }
    for id in [Step::InstallScanner, Step::Verify] {
        assert_eq!(outcome(&steps, id), CheckOutcome::Warn, "{id:?}");
    }
    assert_eq!((get(QUEUE).link, spooler::paper(QUEUE).unwrap()), (tcp(OLD), A4));
    assert_eq!(get(QUEUE).driver, "Brother DCP-1610W series");

    // A second click finds everything in place and doubles nothing.
    let ours = || spooler::queues().unwrap().into_iter().filter(|q| q.name.contains("DCP-1610W")).count();
    let (result, steps) = click(OLD, Downloads::default());
    result.unwrap();
    assert_eq!((ours(), steps[&Step::AddPrinter].1.as_deref()), (1, Some("原本就有")));

    // The router gave the printer another address: the check-up sees it, one click repairs it.
    let check = |ip| {
        let (tx, mut rx) = tokio::sync::mpsc::channel(32);
        runtime.block_on(system_checks(Some(printer(ip)), tx, CancellationToken::new()));
        let mut results = std::collections::HashMap::new();
        while let Ok(result) = rx.try_recv() {
            results.insert(result.id, result);
        }
        results
    };
    let results = check(NEW);
    assert_eq!(results[&CheckId::PortAddress].fix, Some(FixId::RepairPort), "{results:?}");
    assert_eq!(results[&CheckId::PortAddress].detail, Some(format!("{OLD} → {NEW}")));
    runtime.block_on(apply_fix(FixId::RepairPort, Some(&printer(NEW)))).unwrap();
    assert_eq!((get(QUEUE).link, ours()), (tcp(NEW), 1));

    // Somebody ticked "use printer offline".
    spooler::set_work_offline(QUEUE).unwrap();
    assert_eq!(check(NEW)[&CheckId::Queue].fix, Some(FixId::SetPrinterOnline));
    runtime.block_on(apply_fix(FixId::SetPrinterOnline, Some(&printer(NEW)))).unwrap();

    let results = check(NEW);
    for id in [CheckId::Spooler, CheckId::Driver, CheckId::Queue, CheckId::PortAddress] {
        assert_eq!(results[&id].outcome, CheckOutcome::Pass, "{:?}", results[&id]);
    }

    // And everything goes again, for the next test.
    drop(cleanup);
    assert_eq!(driver::installed(&model()).unwrap(), None);
    assert!(spooler::queue(QUEUE).unwrap().is_none());
}

#[test]
#[ignore = "downloads from Microsoft; for CI only"]
fn system_takes_only_the_known_file() {
    let _gate = Cleanup::start("SwiftPrint CI Download");
    let real = real_downloads().class.unwrap();
    let other = |url: &'static str, size: u32, sha256: &'static str| -> &'static Cabinet {
        Box::leak(Box::new(Cabinet { url, size, sha256 }))
    };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let fetch = |file: &'static Cabinet| {
        let result = runtime.block_on(microsoft::fetch(file, &CancellationToken::new(), &|_| {}));
        result.map(|f| f.path.clone()).map_err(|p| p.expect("nobody cancelled"))
    };
    let zeros = "0000000000000000000000000000000000000000000000000000000000000000";
    // The right file under a wrong fingerprint, a file that is longer than announced, no file.
    assert!(matches!(fetch(other(real.url, real.size, zeros)), Err(Problem::Changed(_))));
    assert!(matches!(fetch(other(real.url, 1000, real.sha256)), Err(Problem::Changed(_))));
    let gone = "https://catalog.s.download.windowsupdate.com/d/msdownload/update/driver/drvs/2018/06/swiftprint-no-such-file.cab";
    let answer = fetch(other(gone, real.size, real.sha256));
    assert!(matches!(answer, Err(Problem::Gone(400..=599))), "{answer:?}");
    // Not even asked for: another host, an open connection.
    for url in ["https://example.com/a.cab", "http://catalog.s.download.windowsupdate.com/a.cab"] {
        assert!(matches!(fetch(other(url, real.size, real.sha256)), Err(Problem::Other(_))));
    }
    // A cancelled download ends at once.
    let cancel = CancellationToken::new();
    cancel.cancel();
    let start = Instant::now();
    assert!(matches!(runtime.block_on(microsoft::fetch(real, &cancel, &|_| {})), Err(None)));
    assert!(start.elapsed() < Duration::from_millis(300));
    // And the real one arrives; its folder is gone as soon as nobody holds it.
    let path = fetch(real).unwrap_or_else(|p| panic!("DOWNLOAD FAILED: {} ({p:?})", p.text()));
    assert!(!path.exists());
}

/// Files for a look by hand; the CI job keeps them.
fn keep(name: &str, write: impl FnOnce(&Path)) {
    if let Some(folder) = std::env::var_os("SWIFTPRINT_CAPTURE_DIR").map(PathBuf::from) {
        std::fs::create_dir_all(&folder).unwrap();
        write(&folder.join(name));
    }
}
