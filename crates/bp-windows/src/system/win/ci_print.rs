//! Prints like Word does, into a socket instead of a printer, on a CI machine. Same rules and same
//! protection as in `ci`: ignored, refused outside CI, everything is removed again.
//!
//! - `SWIFTPRINT_CAPTURE_DIR`: where the bytes a driver sent are kept, for a look by hand.
use super::super::fetch::{cabinet, Cabinet, Problem};
use super::super::model::CLASS_DRIVER;
use super::super::task::{Setup, Source};
use super::ci::{get, model, text_driver, Cleanup, NEW, PORT};
use super::*;
use bp_types::CancellationToken;
use std::io::Read;
use std::net::{SocketAddr, TcpListener};
use std::time::Instant;
use windows::core::w;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{EndDoc, EndPage, StartDocW, StartPage, DOCINFOW};

const A4: i16 = DMPAPER_A4 as i16;

/// A printer that only listens. Gives the first job it receives.
fn listen() -> (std::net::SocketAddrV4, mpsc::Receiver<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let SocketAddr::V4(address) = listener.local_addr().unwrap() else { unreachable!("bound to IPv4") };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for connection in listener.incoming().flatten() {
            let mut job = Vec::new();
            let _ = connection.set_read_timeout(Some(Duration::from_secs(60)));
            let _ = (&connection).read_to_end(&mut job);
            // Windows may knock before it prints.
            if !job.is_empty() {
                let _ = tx.send(job);
                return;
            }
        }
    });
    (address, rx)
}

/// One page through GDI with the queue's default settings: a line of text and a black box.
fn print_a_page(queue: &str) {
    let name = Wide::new(queue);
    unsafe {
        let dc = CreateDCW(w!("WINSPOOL"), name.ptr(), PCWSTR::null(), None);
        assert!(!dc.is_invalid(), "CreateDC: {}", windows::core::Error::from_thread());
        let dpi = GetDeviceCaps(Some(dc), LOGPIXELSY);
        let height_mm = GetDeviceCaps(Some(dc), PHYSICALHEIGHT) * 254 / dpi / 10;
        println!("{queue}: {dpi} dpi, page height {height_mm} mm");
        assert!((290..=300).contains(&height_mm), "programs see a page of {height_mm} mm, A4 has 297");
        let document = DOCINFOW { cbSize: size_of::<DOCINFOW>() as i32, lpszDocName: w!("SwiftPrint CI"), ..Default::default() };
        assert!(StartDocW(dc, &document) > 0, "StartDoc: {}", windows::core::Error::from_thread());
        assert!(StartPage(dc) > 0);
        let text: Vec<u16> = "SwiftPrint".encode_utf16().collect();
        assert!(TextOutW(dc, dpi, dpi, &text).as_bool());
        // The text driver has no use for it and may say so.
        let _ = PatBlt(dc, dpi, dpi * 2, dpi * 2, dpi / 2, BLACKNESS);
        assert!(EndPage(dc) > 0 && EndDoc(dc) > 0);
        let _ = DeleteDC(dc);
    }
}

/// Queue on a listening port, one page, the bytes that arrived.
fn capture(queue: &'static str, driver: &spooler::DriverInfo) -> Vec<u8> {
    let (address, job) = listen();
    spooler::set_tcp_target(PORT, address).unwrap();
    spooler::add_queue(queue, PORT, driver).unwrap();
    println!("{queue}: paper {} before", spooler::paper(queue).unwrap());
    spooler::prefer_a4(queue).unwrap();
    assert_eq!(spooler::paper(queue).unwrap(), A4);
    let start = Instant::now();
    print_a_page(queue);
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
    let job = capture(QUEUE, &text_driver());
    let text = String::from_utf8_lossy(&job);
    assert!(text.contains("SwiftPrint"), "{text:?}");
}

/// Removes the class driver again if this test brought it.
struct Brought(Option<(String, Option<PathBuf>)>);

impl Drop for Brought {
    fn drop(&mut self) {
        if let Some((name, inf)) = self.0.take() {
            // The spooler lets go of a driver some time after its last queue.
            for _ in 0..20 {
                match spooler::delete_driver(&name, inf.as_deref(), arch()) {
                    Ok(()) => return,
                    Err(e) => println!("removing {name}: {e}"),
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
}

#[test]
#[ignore = "changes the printers of this PC; for CI only"]
fn system_class_driver_speaks_our_raster_language() {
    const QUEUE: &str = "SwiftPrint CI Brother";
    // Before the cleanup, so that it is dropped after it: first the queue goes, then the driver.
    let mut brought = Brought(None);
    let _cleanup = Cleanup::start(QUEUE);
    let model = model();
    let before = driver::installed(&model).unwrap();
    // Exactly what setup does on a new PC: nothing in Windows, nothing in Downloads, so Microsoft.
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let start = Instant::now();
    let found = runtime.block_on(driver::find(&model, None, &CancellationToken::new(), &|step| println!("step: {step}")));
    let found = found.unwrap_or_else(|missing| match missing.download {
        Some(problem) => panic!("DOWNLOAD FAILED, nothing is wrong with the driver: {} ({problem:?})", problem.text()),
        None => panic!("{}", missing.error),
    });
    println!("driver: {} from {:?} after {:?}", found.name, found.source, start.elapsed());
    let from_package = matches!(found.source, Source::Package(_));
    let setup = Setup {
        model: model.clone(),
        ip: NEW,
        name: QUEUE.into(),
        port: PORT.into(),
        driver: found.name.clone(),
        source: found.source.clone(),
    };
    let (info, _) = repair::install_driver(&setup).unwrap();
    if before.is_none() {
        let inf = spooler::driver_inf(&info.name, arch()).unwrap().filter(|_| from_package);
        brought.0 = Some((info.name.clone(), inf));
    }
    assert_eq!(model.rank(&info.name), Some(CLASS_DRIVER));

    let job = capture(QUEUE, &info);
    keep(&job);
    assert!(find(&job, b"@PJL").is_some(), "no PJL");
    let pages = raster_pages(&job);
    let black: u32 = pages.iter().flatten().flatten().map(|b| b.count_ones()).sum();
    let lines: Vec<usize> = pages.iter().map(Vec::len).collect();
    println!("pages: {}, lines: {lines:?}, black dots: {black}", pages.len());
    assert_eq!(pages.len(), 1);
    // The box alone is 2 x 0.5 inch: 720 000 dots at 1200 dpi x 600, 90 000 at 300 dpi.
    assert!(lines[0] > 1000 && black > 60_000, "the page is there but nearly empty");
    drop(found);
}

#[test]
#[ignore = "downloads from Microsoft; for CI only"]
fn system_takes_only_the_known_file() {
    let _gate = Cleanup::start("SwiftPrint CI Download");
    let real = cabinet(Arch::X64).unwrap();
    let other = |url: &'static str, size: u32, sha256: &'static str| -> &'static Cabinet {
        Box::leak(Box::new(Cabinet { url, size, sha256 }))
    };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let fetch = |file: &'static Cabinet| {
        let result = runtime.block_on(microsoft::fetch(file, &CancellationToken::new()));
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
    assert!(matches!(runtime.block_on(microsoft::fetch(real, &cancel)), Err(None)));
    assert!(start.elapsed() < Duration::from_millis(300));
    // And the real one arrives; its folder is gone as soon as nobody holds it.
    let path = fetch(real).unwrap_or_else(|p| panic!("DOWNLOAD FAILED: {} ({p:?})", p.text()));
    assert!(!path.exists());
}

/// Prints the job's text part and keeps the whole of it.
fn keep(job: &[u8]) {
    let head = find(job, b"\x1b*b").unwrap_or(job.len()).min(4096);
    println!("--- start of the job\n{}\n---", job[..head].escape_ascii());
    println!("--- end of the job\n{}\n---", job[job.len().saturating_sub(200)..].escape_ascii());
    if let Some(folder) = std::env::var_os("SWIFTPRINT_CAPTURE_DIR").map(PathBuf::from) {
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("brother-class-driver.prn"), job).unwrap();
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

// ------------------------------------------------- reading the raster back ---

/// Lines of bitmap bytes, 1 = black.
type Page = Vec<Vec<u8>>;

/// Walks the PCL commands of a job and decodes the raster of compression mode 1030, Brother's own.
/// PCL joins commands that start alike: `ESC*b1030m20w...` is the same as `ESC*b1030M ESC*b20W...`.
/// We send the short form, Brother's class driver the long one.
fn raster_pages(job: &[u8]) -> Vec<Page> {
    const XL2HB: usize = 1030;
    let (mut pages, mut page, mut mode, mut at) = (Vec::new(), Page::new(), 0, 0);
    while at < job.len() {
        if job[at] == b'\x0c' && !page.is_empty() {
            pages.push(std::mem::take(&mut page));
        }
        // `ESC`, a sign, a group letter, then numbers with a letter each; a capital ends it.
        let is_command = matches!(job[at..], [0x1b, b'!'..=b'/', b'`'..=b'~', ..]) && job[at + 1] != b'%';
        if !is_command {
            at += 1;
            continue;
        }
        let raster = &job[at + 1..at + 3] == b"*b";
        at += 3;
        loop {
            let digits = job[at..].iter().take_while(|b| matches!(b, b'0'..=b'9' | b'+' | b'-' | b'.')).count();
            let number = std::str::from_utf8(&job[at..at + digits]).unwrap().parse().unwrap_or(0usize);
            let Some(letter) = job.get(at + digits).copied() else { return pages };
            at += digits + 1;
            match letter {
                b'm' | b'M' if raster => mode = number,
                b'w' | b'W' => {
                    let data = &job[at..at + number];
                    at += number;
                    if raster && mode == XL2HB {
                        block(data, &mut page);
                    }
                }
                _ => {}
            }
            if !letter.is_ascii_lowercase() {
                break;
            }
        }
    }
    pages
}

/// Two bytes of line count, then for each line a list of changes to the line before. The other
/// direction, with the reasons, is in bp-print's `hbp.rs`.
fn block(mut data: &[u8], page: &mut Page) {
    let mut take = |n: usize| {
        let (head, tail) = data.split_at(n);
        data = tail;
        head
    };
    let count = usize::from(take(1)[0]) << 8 | usize::from(take(1)[0]);
    let mut line = Vec::new();
    for _ in 0..count {
        let edits = take(1)[0];
        let mut at = 0;
        if edits == 0xff {
            line.fill(0);
        }
        for _ in 0..if edits == 0xff { 0 } else { edits } {
            let command = usize::from(take(1)[0]);
            // A field that is all ones goes on in the next bytes.
            let mut field = |value: usize, max: usize| {
                let mut value = value;
                while value >= max {
                    let more = usize::from(take(1)[0]);
                    value += more;
                    if more != 255 {
                        break;
                    }
                }
                value
            };
            let (skip, bytes) = if command & 0x80 != 0 {
                let skip = field(command >> 5 & 3, 3);
                let n = field(command & 31, 31) + 2;
                (skip, vec![take(1)[0]; n])
            } else {
                let skip = field(command >> 3 & 15, 15);
                let n = field(command & 7, 7) + 1;
                (skip, take(n).to_vec())
            };
            at += skip;
            if line.len() < at + bytes.len() {
                line.resize(at + bytes.len(), 0);
            }
            line[at..at + bytes.len()].copy_from_slice(&bytes);
            at += bytes.len();
        }
        page.push(line.clone());
    }
    assert!(data.is_empty(), "{} stray bytes in a raster block", data.len());
}

#[test]
fn both_ways_to_write_the_raster_are_read() {
    // Two lines: 3 x 0xFF behind a gap of one, then the same with the first byte set.
    let data = [0, 2, 1, 0x80 | 1 << 5 | 1, 0xff, 1, 0x00, 0x81];
    let short = [b"\x1b%-12345X@PJL ENTER LANGUAGE=PCL\n\x1bE\x1b&l26A\x1b*b1030m8w".as_slice(), &data, b"1030M\x0c"].concat();
    let long = [b"@PJL\n\x1b&n8WdRegular\x1b*b1030M\x1b*b8W".as_slice(), &data, b"\x0c\x1b%-12345X"].concat();
    let expected = vec![vec![0, 0xff, 0xff, 0xff], vec![0x81, 0xff, 0xff, 0xff]];
    assert_eq!(raster_pages(&short), std::slice::from_ref(&expected));
    assert_eq!(raster_pages(&long), [expected]);
}
