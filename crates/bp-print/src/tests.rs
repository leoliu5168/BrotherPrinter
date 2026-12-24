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
    PrintOptions { paper: PaperSize::A4, quality: PrintQuality::Normal, copies: 1, fit: FitMode::Fit, pages: vec![], darkness: 0 }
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
    print_document(at, &request, &ctx).await.unwrap();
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
    print_document(at, &PrintRequest { path: path.clone(), title: "t".into(), options: options() }, &ctx).await.unwrap();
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
    print_document(at, &PrintRequest { path: path.clone(), title: "t".into(), options: opts }, &ctx).await.unwrap();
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

    // A single page is repeated by the printer instead of being sent again.
    let (l, at) = listener().await;
    let sink = receive_all(l);
    let opts = PrintOptions { pages: vec![2], copies: 7, ..options() };
    print_document(at, &PrintRequest { path: path.clone(), title: "t".into(), options: opts }, &ctx).await.unwrap();
    let job = sink.await.unwrap();
    assert!(job.windows(5).any(|w| w == b"\x1b&l7X"));
    assert_eq!(hbp::decode::pages(&job, 604).len(), 1);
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
    let job = tokio::spawn(async move { print_document(at, &request, &ctx).await });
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
async fn failures_are_told_apart() {
    let (ctx, _rx) = JobCtx::new();
    let good = temp("ok.pdf", &pdf((595, 842), &vec![[50, 50, 400, 600]; 200]));
    let request = |path: &Path| PrintRequest { path: path.into(), title: "t".into(), options: options() };

    // Nobody listens.
    let (l, at) = listener().await;
    drop(l);
    assert_eq!(print_document(at, &request(&good), &ctx).await.unwrap_err().code, ErrorCode::Unreachable);

    // Drops the connection in the middle.
    let (l, at) = listener().await;
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut buf = [0; 2000];
        let _ = s.read(&mut buf).await;
    });
    assert_eq!(print_document(at, &request(&good), &ctx).await.unwrap_err().code, ErrorCode::ConnectionLost);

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
        assert_eq!(print_document(at, &request(&path), &ctx).await.unwrap_err().code, want, "{name}");
        assert_eq!(document_info(&path).await.unwrap_err().code, want, "{name}");
        std::fs::remove_file(path).unwrap();
    }
    assert_eq!(document_info(Path::new("/nope/x.pdf")).await.unwrap_err().code, ErrorCode::FileAccess);
    assert!(!touched.load(std::sync::atomic::Ordering::SeqCst));
    std::fs::remove_file(good).unwrap();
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
    let image = image::load_from_memory(&render_preview(&path, 1, 100).await.unwrap()).unwrap().into_luma8();
    assert_eq!(image.dimensions(), (50, 100));
    assert!(image.get_pixel(25, 20).0[0] < 20 && image.get_pixel(25, 80).0[0] > 235);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn transparent_png_is_paper() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 0, 0])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let path = temp("clear.png", png.get_ref());
    let image = image::load_from_memory(&render_preview(&path, 1, 64).await.unwrap()).unwrap().into_luma8();
    assert!(image.pixels().all(|p| p.0[0] == 255));
    std::fs::remove_file(path).unwrap();
}
