//! Whole jobs against a TCP listener that stands in for the printer.
use super::*;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;

fn gray(width: u32, height: u32, f: impl Fn(u32, u32) -> u8) -> GrayPage {
    let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect();
    GrayPage { width, height, dpi: 300, pixels }
}

fn options() -> PrintOptions {
    PrintOptions {
        paper: PaperSize::A4,
        quality: PrintQuality::Normal,
        copies: 1,
        fit: FitMode::Fit,
        pages: vec![],
        turned: false,
        darkness: 0,
    }
}

async fn listener() -> (TcpListener, SocketAddr) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap();
    (l, at)
}

fn receive_all(l: TcpListener) -> tokio::task::JoinHandle<Vec<u8>> {
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut got = Vec::new();
        let _ = s.read_to_end(&mut got).await;
        got
    })
}

fn temp(name: &str, data: &[u8]) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("bp-print-{}-{name}", std::process::id()));
    std::fs::write(&path, data).unwrap();
    path
}

/// A PDF drawing one filled rectangle per page (PDF coordinates, points).
fn pdf(size: (u32, u32), rects: &[[u32; 4]]) -> Vec<u8> {
    let kids: String = (0..rects.len()).map(|i| format!("{} 0 R ", 3 + i * 2)).collect();
    let mut objects = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        format!("<</Type/Pages/Kids[{kids}]/Count {}/MediaBox[0 0 {} {}]>>", rects.len(), size.0, size.1),
    ];
    for (i, [x, y, w, h]) in rects.iter().enumerate() {
        let content = format!("0 g {x} {y} {w} {h} re f");
        objects.push(format!("<</Type/Page/Parent 2 0 R/Contents {} 0 R>>", 4 + i * 2));
        objects.push(format!("<</Length {}>>stream\n{content}\nendstream", content.len()));
    }
    let mut out = "%PDF-1.4\n".to_string();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out += &format!("{} 0 obj{o}endobj\n", i + 1);
    }
    let xref = out.len();
    out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    offsets.iter().for_each(|o| out += &format!("{o:010} 00000 n \n"));
    out += &format!("trailer<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF", objects.len() + 1);
    out.into_bytes()
}

/// First and last black pixel in x and y.
fn ink_box(page: &hbp::decode::Page) -> Option<(usize, usize, usize, usize)> {
    let mut found: Option<(usize, usize, usize, usize)> = None;
    for (y, line) in page.lines.iter().enumerate() {
        for (i, b) in line.iter().enumerate().filter(|(_, b)| **b != 0) {
            let (l, r) = (i * 8 + b.leading_zeros() as usize, i * 8 + 7 - b.trailing_zeros() as usize);
            let f = found.get_or_insert((l, y, r, y));
            *f = (f.0.min(l), f.1, f.2.max(r), y);
        }
    }
    found
}

fn close_to(got: usize, want: f64) -> bool {
    (got as f64 - want).abs() <= 2.0
}

#[tokio::test]
async fn a_rectangle_lands_where_it_should() {
    // 72..172 pt from the left, 100..150 pt from the TOP of an A4 page.
    let path = temp("rect.pdf", &pdf((595, 842), &[[72, 842 - 150, 100, 50]]));
    let (l, at) = listener().await;
    let sink = receive_all(l);
    let request =
        PrintRequest { path: path.clone(), title: "t".into(), options: PrintOptions { fit: FitMode::Actual, ..options() } };
    let (ctx, _rx) = JobCtx::new();
    print_document(at, &request, None, &ctx).await.unwrap();
    let job = sink.await.unwrap();
    assert!(job.starts_with(&[0; 128]) && job.ends_with(b"\x1b%-12345X\n"));

    let pages = hbp::decode::pages(&job, 604);
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].lines.len(), 6815);
    let (l, t, r, b) = ink_box(&pages[0]).unwrap();
    // 600 dpi, minus the unprintable 8 pt on the left and 16 pt on top.
    let px = |pt: f64| pt * 600.0 / 72.0;
    assert!(close_to(l, px(72.0 - 8.0)) && close_to(r, px(172.0 - 8.0)), "x {l}..{r}");
    assert!(close_to(t, px(100.0 - 16.0)) && close_to(b, px(150.0 - 16.0)), "y {t}..{b}");
    // Solid black, not a pattern.
    assert!(pages[0].lines[(t + b) / 2][l / 8 + 1..r / 8].iter().all(|v| *v == 0xFF));
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn landscape_pages_are_turned_clockwise() {
    // A mark at the top left of a landscape page.
    let path = temp("land.pdf", &pdf((842, 595), &[[20, 595 - 60, 60, 20]]));
    let (l, at) = listener().await;
    let sink = receive_all(l);
    let (ctx, _rx) = JobCtx::new();
    print_document(at, &PrintRequest { path: path.clone(), title: "t".into(), options: options() }, None, &ctx).await.unwrap();
    let pages = hbp::decode::pages(&sink.await.unwrap(), 604);
    let (l, t, r, b) = ink_box(&pages[0]).unwrap();
    // Top left becomes top right, and wide becomes tall.
    assert!(l > 4827 / 2 && t < 6815 / 4, "{l} {t}");
    assert!(b - t > 2 * (r - l));
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn page_selection_order_and_sorted_copies() {
    // Page n has a bar of n * 50 pt.
    let rects: Vec<_> = (1..=4).map(|n| [50, 400, n * 50, 20]).collect();
    let path = temp("pages.pdf", &pdf((595, 842), &rects));
    let (l, at) = listener().await;
    let sink = receive_all(l);
    let opts = PrintOptions { pages: vec![3, 1, 99], copies: 2, fit: FitMode::Actual, ..options() };
    let (ctx, mut rx) = JobCtx::new();
    print_document(at, &PrintRequest { path: path.clone(), title: "t".into(), options: opts }, None, &ctx).await.unwrap();
    let job = sink.await.unwrap();
    let widths: Vec<_> = hbp::decode::pages(&job, 604)
        .iter()
        .map(|p| ink_box(p).map(|b| ((b.2 - b.0) as f64 / 600.0 * 72.0 / 50.0).round() as u32).unwrap())
        .collect();
    assert_eq!(widths, [3, 1, 3, 1]);
    let mut last = 0.0;
    while let Ok(p) = rx.try_recv() {
        if let Some(v) = p.progress {
            assert!(v >= last);
            last = v;
        }
    }
    assert_eq!(last, 1.0);

    let (l, at) = listener().await;
    let sink = receive_all(l);
    let opts = PrintOptions { pages: vec![2], copies: 7, ..options() };
    print_document(at, &PrintRequest { path: path.clone(), title: "t".into(), options: opts }, None, &ctx).await.unwrap();
    let job = sink.await.unwrap();
    // Seven pages, each sent: what the printer repeats by itself cannot be stopped.
    assert!(job.windows(5).any(|w| w == b"\x1b&l1X"));
    assert_eq!(hbp::decode::pages(&job, 604).len(), 7);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn a_slow_page_is_not_blamed_on_the_network() {
    let path = temp("phases.pdf", &pdf((595, 842), &[[50, 50, 400, 600]]));
    let (l, at) = listener().await;
    let sink = receive_all(l);
    let (ctx, mut rx) = JobCtx::new();
    print_document(at, &PrintRequest { path: path.clone(), title: "t".into(), options: options() }, None, &ctx).await.unwrap();
    sink.await.unwrap();
    let phases: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).map(|p| p.phase).collect();
    assert_eq!(phases[..3], [JobPhase::Rendering, JobPhase::Connecting, JobPhase::Sending]);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn copy_places_the_original_corner_to_corner() {
    // 300 dpi scan with a mark 300..600 px (1..2 inch) from both edges, on tinted paper.
    let page = gray(2480, 3508, |x, y| if (300..600).contains(&x) && (300..600).contains(&y) { 30 } else { 232 });
    let (ctx, _rx) = JobCtx::new();
    for (zoom, from, to) in [(100, 1.0, 2.0), (50, 0.5, 1.0), (200, 2.0, 4.0)] {
        let (l, at) = listener().await;
        let sink = receive_all(l);
        print_gray(at, page.clone(), "copy", &options(), zoom, &ctx).await.unwrap();
        let pages = hbp::decode::pages(&sink.await.unwrap(), 604);
        let (l, t, r, b) = ink_box(&pages[0]).expect("no ink");
        let (dx, dy) = (8.0 / 72.0, 16.0 / 72.0);
        assert!(close_to(l, (from - dx) * 600.0) && close_to(r, (to - dx) * 600.0), "{zoom}%: {l}..{r}");
        assert!(close_to(t, (from - dy) * 600.0) && close_to(b, (to - dy) * 600.0), "{zoom}%: {t}..{b}");
    }
}

#[tokio::test]
async fn thin_strokes_of_a_copied_page_stay_in_one_piece() {
    // Hairlines of 8 point Chinese text as a 300 dpi scan delivers them: about two pixels, soft.
    let soft = [236u8, 215, 130, 150, 215];
    let page = gray(2480, 3508, |x, y| {
        if !(300..1500).contains(&x) || !(300..3000).contains(&y) {
            return 236;
        }
        soft.get(y as usize % 40).copied().unwrap_or(236)
    });
    let (ctx, _rx) = JobCtx::new();
    let (l, at) = listener().await;
    let sink = receive_all(l);
    print_gray(at, page, "copy", &options(), 100, &ctx).await.unwrap();
    let pages = hbp::decode::pages(&sink.await.unwrap(), 604);
    // Look along the strokes: how much of each has ink somewhere across its width?
    let (mut inked, mut all) = (0, 0);
    let left = 2 * 400 / 8;
    for stroke in 10..70 {
        let top = 2 * (stroke * 40) - 133;
        for byte in left..left + 200 {
            let across = (top..top + 12).fold(0u8, |v, y| v | pages[0].lines[y][byte]);
            inked += across.count_ones();
            all += 8;
        }
    }
    assert!(inked as f32 / all as f32 > 0.97, "only {:.0} % of the strokes are there", 100.0 * inked as f32 / all as f32);
}

#[tokio::test]
async fn cancel_is_quick_and_ends_the_page() {
    let rects = vec![[50, 50, 400, 600]; 40];
    let path = temp("cancel.pdf", &pdf((595, 842), &rects));
    let (l, at) = listener().await;
    // Reads slowly, like a printer that prints.
    let sink = tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let (mut got, mut buf) = (Vec::new(), vec![0; 4096]);
        while let Ok(n) = s.read(&mut buf).await {
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        got
    });
    let (ctx, mut rx) = JobCtx::new();
    let cancel = ctx.cancel.clone();
    let request = PrintRequest { path: path.clone(), title: "t".into(), options: options() };
    let job = tokio::spawn(async move { print_document(at, &request, None, &ctx).await });
    while rx.recv().await.unwrap().progress.unwrap_or(0.0) < 0.1 {}
    let at = Instant::now();
    cancel.cancel();
    assert_eq!(job.await.unwrap().unwrap_err().code, ErrorCode::Cancelled);
    assert!(at.elapsed() < Duration::from_millis(300), "{:?}", at.elapsed());
    let got = sink.await.unwrap();
    assert!(got.ends_with(b"\x1b%-12345X\n"));
    hbp::decode::pages(&got, 604); // still well-formed
    std::fs::remove_file(path).unwrap();
}

/// What a strict reader of the stream sees: page data only inside a page, nothing cut off.
fn well_formed(job: &[u8]) -> Result<usize, String> {
    let mut pages = 0;
    let mut rest = job;
    loop {
        let text = rest.windows(hbp::PAGE_START.len()).position(|w| w == hbp::PAGE_START);
        let between = &rest[..text.unwrap_or(rest.len())];
        if between.windows(5).any(|w| w == b"1030M") {
            return Err(format!("page end without a page after page {pages}"));
        }
        let Some(at) = text else { break };
        rest = &rest[at + hbp::PAGE_START.len()..];
        while !rest.starts_with(hbp::PAGE_END) {
            let w = rest.iter().take(6).position(|b| *b == b'w').ok_or("no block length")?;
            let len: usize = std::str::from_utf8(&rest[..w]).ok().and_then(|t| t.parse().ok()).ok_or("bad block length")?;
            rest = rest.get(w + 1 + len..).ok_or(format!("page {} ends inside a block", pages + 1))?;
        }
        rest = &rest[hbp::PAGE_END.len()..];
        pages += 1;
    }
    if job.ends_with(b"\x1b%-12345X\n") {
        Ok(pages)
    } else {
        Err("the job is not ended".into())
    }
}

/// Reads `rate` bytes every 10 ms, like a printer whose memory is full.
fn read_slowly(l: TcpListener, rate: usize) -> tokio::task::JoinHandle<Vec<u8>> {
    let small = socket2::SockRef::from(&l).set_recv_buffer_size(8 << 10);
    small.unwrap();
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let (mut got, mut buf) = (Vec::new(), vec![0; rate]);
        while let Ok(n) = s.read(&mut buf).await {
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        got
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_never_leaves_the_printer_inside_a_raster_block() {
    let noise = gray(2480, 3508, |x, y| ((x * 7919) ^ (y * 104_729)).wrapping_mul(2_654_435_761).to_be_bytes()[0]);
    for wait in [150, 300, 450] {
        let (l, at) = listener().await;
        let sink = read_slowly(l, 64 << 10);
        let (ctx, _rx) = JobCtx::new();
        let cancel = ctx.cancel.clone();
        let (noise, opts) = (noise.clone(), PrintOptions { quality: PrintQuality::Fine, ..options() });
        let job = tokio::spawn(async move { print_gray(at, noise, "t", &opts, 100, &ctx).await });
        tokio::time::sleep(Duration::from_millis(wait)).await;
        let at = Instant::now();
        cancel.cancel();
        assert_eq!(job.await.unwrap().unwrap_err().code, ErrorCode::Cancelled);
        assert!(at.elapsed() < Duration::from_millis(300), "{:?}", at.elapsed());
        let got = tokio::time::timeout(Duration::from_secs(20), sink).await.unwrap().unwrap();
        assert_eq!(well_formed(&got), Ok(1), "cancelled after {wait} ms, {} bytes", got.len());
    }
}

#[tokio::test]
async fn a_cancel_between_two_pages_adds_no_stray_page_end() {
    // A6: seven strips per page. Cancelling at each of the first strips hits the page boundary.
    let path = temp("a6.pdf", &pdf((298, 420), &[[50, 50, 100, 100]; 3]));
    for strip in 1..=16 {
        let (l, at) = listener().await;
        let sink = receive_all(l);
        let (ctx, mut rx) = JobCtx::new();
        let cancel = ctx.cancel.clone();
        let request =
            PrintRequest { path: path.clone(), title: "t".into(), options: PrintOptions { paper: PaperSize::A6, ..options() } };
        let job = tokio::spawn(async move { print_document(at, &request, None, &ctx).await });
        let mut seen = 0;
        while seen < strip {
            seen += usize::from(rx.recv().await.unwrap().phase == JobPhase::Sending);
        }
        cancel.cancel();
        assert_eq!(job.await.unwrap().unwrap_err().code, ErrorCode::Cancelled);
        let got = sink.await.unwrap();
        if let Err(e) = well_formed(&got) {
            panic!("cancelled at strip {strip}: {e}");
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn a_printer_that_stops_reading_does_not_end_the_job_and_can_be_cancelled() {
    let path = temp("stall.pdf", &pdf((595, 842), &vec![[50, 50, 400, 600]; 30]));
    // Noise does not compress, so the socket buffers fill up.
    let noise = gray(2480, 3508, |x, y| ((x * 7919) ^ (y * 104_729)).wrapping_mul(2_654_435_761).to_be_bytes()[0]);
    let (l, at) = listener().await;
    let (ctx, _rx) = JobCtx::new();
    let cancel = ctx.cancel.clone();
    let opts = PrintOptions { quality: PrintQuality::Fine, ..options() };
    let mut job = tokio::spawn(async move { print_gray(at, noise, "t", &opts, 100, &ctx).await });
    let (_held, _) = l.accept().await.unwrap();
    assert!(tokio::time::timeout(Duration::from_secs(2), &mut job).await.is_err(), "job ended on its own");
    let at = Instant::now();
    cancel.cancel();
    assert_eq!(job.await.unwrap().unwrap_err().code, ErrorCode::Cancelled);
    assert!(at.elapsed() < Duration::from_millis(300), "{:?}", at.elapsed());
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn a_printer_that_refuses_for_a_moment_is_asked_again() {
    // Busy closing the wake-up connection, or finishing the job before.
    let (l, at) = listener().await;
    drop(l);
    let sink = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let (mut s, _) = TcpListener::bind(at).await.unwrap().accept().await.unwrap();
        let mut got = Vec::new();
        s.read_to_end(&mut got).await.unwrap();
        got
    });
    let (ctx, _rx) = JobCtx::new();
    print_gray(at, gray(100, 100, |_, _| 0), "t", &options(), 100, &ctx).await.unwrap();
    assert_eq!(hbp::decode::pages(&sink.await.unwrap(), 604).len(), 1);
}

#[tokio::test]
async fn failures_are_told_apart() {
    let (ctx, _rx) = JobCtx::new();
    let good = temp("ok.pdf", &pdf((595, 842), &vec![[50, 50, 400, 600]; 200]));
    let request = |path: &Path| PrintRequest { path: path.into(), title: "t".into(), options: options() };

    // Nobody listens.
    let (l, at) = listener().await;
    drop(l);
    assert_eq!(print_document(at, &request(&good), None, &ctx).await.unwrap_err().code, ErrorCode::Unreachable);

    // Drops the connection in the middle.
    let (l, at) = listener().await;
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut buf = [0; 2000];
        let _ = s.read(&mut buf).await;
    });
    assert_eq!(print_document(at, &request(&good), None, &ctx).await.unwrap_err().code, ErrorCode::ConnectionLost);

    // Bad files are noticed before the printer is bothered.
    let (l, at) = listener().await;
    let touched = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = touched.clone();
    tokio::spawn(async move {
        let _ = l.accept().await;
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    for (name, data, want) in [
        ("junk", &b"hello world, this is not a document"[..], ErrorCode::UnsupportedFile),
        ("cut.jpg", b"\xFF\xD8\xFF\xE0\x00\x10JFIF", ErrorCode::CorruptFile),
        ("cut.png", b"\x89PNG\r\n\x1a\n\0\0", ErrorCode::CorruptFile),
        ("cut.pdf", b"%PDF-1.7\n1 0 obj", ErrorCode::CorruptFile),
        ("empty", b"", ErrorCode::UnsupportedFile),
    ] {
        let path = temp(name, data);
        assert_eq!(print_document(at, &request(&path), None, &ctx).await.unwrap_err().code, want, "{name}");
        assert_eq!(document_info(&path, None).await.unwrap_err().code, want, "{name}");
        std::fs::remove_file(path).unwrap();
    }
    assert_eq!(document_info(Path::new("/nope/x.pdf"), None).await.unwrap_err().code, ErrorCode::FileAccess);
    assert!(!touched.load(std::sync::atomic::Ordering::SeqCst));
    std::fs::remove_file(good).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn little_is_printed_after_a_cancel() {
    // Eight pages of noise, some 3 MB each.
    let noise: Vec<u8> = (0..1240 * 1754u32).map(|i| i.wrapping_mul(2_654_435_761).to_be_bytes()[0]).collect();
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, 1240, 1754);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.write_header().unwrap().write_image_data(&noise).unwrap();
    let path = temp("noise.png", &file);
    let (l, at) = listener().await;
    // About 1 MB/s, as fast as this machine prints pictures.
    socket2::SockRef::from(&l).set_recv_buffer_size(8 << 10).unwrap();
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = count.clone();
    let sink = tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut buf = vec![0; 20 << 10];
        while let Ok(n) = s.read(&mut buf).await {
            if n == 0 {
                break;
            }
            seen.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    let (ctx, _rx) = JobCtx::new();
    let cancel = ctx.cancel.clone();
    let opts = PrintOptions { quality: PrintQuality::Fine, pages: vec![1; 8], ..options() };
    let request = PrintRequest { path: path.clone(), title: "t".into(), options: opts };
    let job = tokio::spawn(async move { print_document(at, &request, None, &ctx).await });
    tokio::time::sleep(Duration::from_millis(3500)).await;
    cancel.cancel();
    job.await.unwrap().unwrap_err();
    let before = count.load(std::sync::atomic::Ordering::Relaxed);
    sink.await.unwrap();
    let after = count.load(std::sync::atomic::Ordering::Relaxed) - before;
    println!("{before} bytes before, {after} after the cancel");
    assert!(after < 1_200_000, "{after} bytes still went to the printer");
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn photos_follow_their_exif_orientation() {
    // Dark on the left when stored; "rotate 90 clockwise to view" puts dark on top.
    let mut jpeg = Vec::new();
    let px: Vec<u8> = (0..200 * 100).map(|i| if i % 200 < 100 { 0 } else { 255 }).collect();
    jpeg_encoder::Encoder::new(&mut jpeg, 90).encode(&px, 200, 100, jpeg_encoder::ColorType::Luma).unwrap();
    let exif = b"\xFF\xE1\x00\x22Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
    let mut tagged = jpeg[..2].to_vec();
    tagged.extend_from_slice(exif);
    tagged.extend_from_slice(&jpeg[2..]);
    let path = temp("exif.jpg", &tagged);
    let image = image::load_from_memory(&render_preview(&path, None, 1, 100).await.unwrap()).unwrap().into_luma8();
    assert_eq!(image.dimensions(), (50, 100));
    assert!(image.get_pixel(25, 20).0[0] < 20 && image.get_pixel(25, 80).0[0] > 235);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn cmyk_photos_from_a_print_shop_can_be_opened() {
    // Adobe stores CMYK inverted: 255 = no ink. Left half paper, right half black ink.
    let px: Vec<u8> = (0..64 * 64).flat_map(|i| if i % 64 < 32 { [0, 0, 0, 0] } else { [0, 0, 0, 255] }).collect();
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 95).encode(&px, 64, 64, jpeg_encoder::ColorType::Cmyk).unwrap();
    for (name, data) in [("cmyk.jpg", jpeg)] {
        let path = temp(name, &data);
        let image = image::load_from_memory(&render_preview(&path, None, 1, 64).await.unwrap()).unwrap().into_luma8();
        assert!(image.get_pixel(10, 30).0[0] > 240 && image.get_pixel(50, 30).0[0] < 15, "{name}");
        std::fs::remove_file(path).unwrap();
    }
}

#[tokio::test]
async fn transparent_png_is_paper() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 0, 0])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let path = temp("clear.png", png.get_ref());
    let image = image::load_from_memory(&render_preview(&path, None, 1, 64).await.unwrap()).unwrap().into_luma8();
    assert!(image.pixels().all(|p| p.0[0] == 255));
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn a_scan_saved_as_png_prints_at_its_real_size() {
    // 600 x 600 dots at 600 dpi: one inch.
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, 600, 600);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_pixel_dims(Some(png::PixelDimensions { xppu: 23622, yppu: 23622, unit: png::Unit::Meter }));
    encoder.write_header().unwrap().write_image_data(&[0; 600 * 600]).unwrap();
    let path = temp("inch.png", &file);
    let (l, at) = listener().await;
    let sink = receive_all(l);
    let request =
        PrintRequest { path: path.clone(), title: "t".into(), options: PrintOptions { fit: FitMode::Actual, ..options() } };
    let (ctx, _rx) = JobCtx::new();
    print_document(at, &request, None, &ctx).await.unwrap();
    let pages = hbp::decode::pages(&sink.await.unwrap(), 604);
    let (l, t, r, b) = ink_box(&pages[0]).unwrap();
    assert!(close_to(r - l, 600.0) && close_to(b - t, 600.0), "{} x {}", r - l, b - t);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn protected_pdfs_open_with_their_password_only() {
    // Made with qpdf: user password "secret-123", AES-256 and, for old programs, RC4 128 bit.
    for name in ["locked-aes256.pdf", "locked-rc4.pdf"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name);
        for wrong in [None, Some(""), Some("Secret-123")] {
            assert_eq!(document_info(&path, wrong).await.unwrap_err().code, ErrorCode::PasswordProtected, "{name} {wrong:?}");
        }
        let right = Some("secret-123");
        assert_eq!(document_info(&path, right).await.unwrap().pages, 2, "{name}");
        let image = image::load_from_memory(&render_preview(&path, right, 1, 200).await.unwrap()).unwrap().into_luma8();
        assert!(image.pixels().any(|p| p.0[0] < 40), "{name}: empty page");

        let (l, at) = listener().await;
        let sink = receive_all(l);
        let (ctx, _rx) = JobCtx::new();
        let request = PrintRequest { path, title: "t".into(), options: options() };
        print_document(at, &request, right, &ctx).await.unwrap();
        assert_eq!(hbp::decode::pages(&sink.await.unwrap(), 604).len(), 2);
    }
}

/// Above LARGE a file is mapped instead of read; it must open, show and print all the same.
#[tokio::test]
async fn a_large_pdf_opens_without_being_read_as_a_whole() {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut at = Vec::new();
    let draw = "0 0 100 100 re f";
    let filler = vec![b' '; 17 << 20];
    let objects: [Vec<u8>; 5] = [
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Count 1/Kids[3 0 R]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 4 0 R>>".to_vec(),
        format!("<</Length {}>>stream\n{draw}\nendstream", draw.len()).into_bytes(),
        [format!("<</Length {}>>stream\n", filler.len()).as_bytes(), &filler, b"\nendstream"].concat(),
    ];
    for (i, object) in objects.iter().enumerate() {
        at.push(pdf.len());
        pdf.extend(format!("{} 0 obj\n", i + 1).bytes());
        pdf.extend(object);
        pdf.extend(b"\nendobj\n");
    }
    let xref = pdf.len();
    pdf.extend(b"xref\n0 6\n0000000000 65535 f \n");
    at.iter().for_each(|at| pdf.extend(format!("{at:010} 00000 n \n").bytes()));
    pdf.extend(format!("trailer\n<</Size 6/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").bytes());
    let path = std::env::temp_dir().join(format!("bp-print-large-{}.pdf", std::process::id()));
    std::fs::write(&path, pdf).unwrap();
    assert_eq!(document_info(&path, None).await.unwrap().pages, 1);
    let png = render_preview(&path, None, 1, 100).await.unwrap();
    let image = image::load_from_memory(&png).unwrap().to_luma8();
    // The square lies at the bottom left.
    assert!(image.get_pixel(20, 80).0[0] < 20 && image.get_pixel(80, 20).0[0] > 235);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn chosen_pages_become_a_file_of_their_own() {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/locked-aes256.pdf");
    let before = std::fs::read(&source).unwrap();
    let dest = std::env::temp_dir().join(format!("bp-print-pages-{}.pdf", std::process::id()));
    export_pages(&source, Some("secret-123"), &[2], &dest).await.unwrap();
    // Opens without the password, and shows just what page 2 of the original shows.
    assert_eq!(document_info(&dest, None).await.unwrap().pages, 1);
    let was = render_preview(&source, Some("secret-123"), 2, 300).await.unwrap();
    let is = render_preview(&dest, None, 1, 300).await.unwrap();
    let (was, is) = (image::load_from_memory(&was).unwrap().to_luma8(), image::load_from_memory(&is).unwrap().to_luma8());
    assert_eq!(was.dimensions(), is.dimensions());
    assert!(was.pixels().zip(is.pixels()).all(|(a, b)| a.0[0].abs_diff(b.0[0]) < 3));
    assert!(was.pixels().any(|p| p.0[0] < 50), "the page is not empty");
    // The other page is not hidden in it, and the original is as it was.
    export_pages(&source, Some("secret-123"), &[2, 1], &dest).await.unwrap();
    assert_eq!(document_info(&dest, None).await.unwrap().pages, 2);
    assert_eq!(std::fs::read(&source).unwrap(), before);
    for (pages, code) in [(vec![], ErrorCode::Internal), (vec![3], ErrorCode::Internal), (vec![0], ErrorCode::Internal)] {
        assert_eq!(export_pages(&source, Some("secret-123"), &pages, &dest).await.unwrap_err().code, code);
    }
    std::fs::remove_file(dest).unwrap();
}

/// Both sides by hand: first the backs, last one first and upside down, then the fronts. A mark at
/// the same place of both pages must be at the same place of the sheet when it is turned over
/// its long edge.
#[tokio::test]
async fn the_back_meets_the_front() {
    // Page 1, 2, 3: a mark 100 x 20 pt, 50 pt from the left and 60 pt from the top.
    let path = temp("sides.pdf", &pdf((595, 842), &[[50, 762, 100, 20], [50, 762, 100, 20], [50, 762, 100, 20]]));
    let print = |pages: Vec<u32>, turned: bool, fit: FitMode| {
        let path = path.clone();
        async move {
            let (l, at) = listener().await;
            let sink = receive_all(l);
            let options = PrintOptions { pages, turned, fit, ..options() };
            let (ctx, _rx) = JobCtx::new();
            print_document(at, &PrintRequest { path, title: "t".into(), options }, None, &ctx).await.unwrap();
            hbp::decode::pages(&sink.await.unwrap(), 604).iter().map(ink_box).collect::<Vec<_>>()
        }
    };
    let front = print(vec![1, 3], false, FitMode::Actual).await;
    let back = print(vec![0, 2], true, FitMode::Actual).await;
    assert_eq!((front.len(), back.len()), (2, 2));
    // The side without a page is empty but there, or the sheets would no longer match.
    assert_eq!(back[0], None);
    let (l, t, r, b) = front[0].unwrap();
    let (bl, bt, br, bb) = back[1].unwrap();
    // In pixels of the paper: the raster begins 8 pt from the left and 16 pt from the top.
    let (w, h) = (595.28 / 72.0 * 600.0, 841.89 / 72.0 * 600.0);
    let (x, y) = (8.0 / 72.0 * 600.0, 16.0 / 72.0 * 600.0);
    let near = |a: f64, b: f64| assert!((a - b).abs() < 12.0, "{a} {b}");
    near(w - (br as f64 + x), l as f64 + x);
    near(w - (bl as f64 + x), r as f64 + x);
    near(h - (bb as f64 + y), t as f64 + y);
    near(h - (bt as f64 + y), b as f64 + y);
    // Fitted to the paper nothing is cut off either.
    let fitted = print(vec![2], true, FitMode::Fit).await[0].unwrap();
    assert!(fitted.2 - fitted.0 > 780 && fitted.3 - fitted.1 > 150, "{fitted:?}");
    std::fs::remove_file(path).unwrap();
}
