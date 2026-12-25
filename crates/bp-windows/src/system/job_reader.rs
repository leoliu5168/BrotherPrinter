//! Tests only: takes a print job apart, no matter which program made it, and says how two differ.
//! Reads what we send and what Brother's class driver sends, so that ours can be judged by theirs.
use bp_types::*;
use std::fmt::Write;
use std::io::Read;
use std::net::{SocketAddr, SocketAddrV4, TcpListener};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

/// PCL's name for Brother's raster compression.
const XL2HB: usize = 1030;

/// A printer that only listens. Gives the first job it receives.
pub fn listen() -> (SocketAddrV4, mpsc::Receiver<Vec<u8>>) {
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

#[derive(Debug, Default)]
pub struct Page {
    /// Bitmap bytes, 1 = black; as long as the job says, which may be less than the paper is wide.
    pub lines: Vec<Vec<u8>>,
    /// Bytes and lines of each raster block.
    pub blocks: Vec<(usize, usize)>,
}

#[derive(Debug)]
pub enum Item {
    /// A PJL line, a PCL command, padding.
    Text(String),
    Page(Page),
}

#[derive(Debug, Default)]
pub struct Job {
    pub size: usize,
    pub items: Vec<Item>,
}

/// PCL joins commands that start alike: `ESC*b1030m20w...` is the same as `ESC*b1030M ESC*b20W...`.
/// We send the short form, Brother's driver the long one.
pub fn read(job: &[u8]) -> Job {
    let (mut items, mut page, mut mode, mut at) = (Vec::new(), None::<usize>, 0, 0);
    while at < job.len() {
        let rest = &job[at..];
        let text = |s: String| Item::Text(s);
        if rest.starts_with(b"\x1b%-12345X") {
            items.push(text("ESC%-12345X".into()));
            at += 9;
        } else if rest.starts_with(b"@PJL") {
            let end = rest.iter().position(|b| *b == b'\n').map_or(rest.len(), |n| n + 1);
            items.push(text(rest[..end].escape_ascii().to_string()));
            at += end;
        } else if matches!(rest, [0x1b, b'!'..=b'/', b'`'..=b'~', ..]) {
            // `ESC`, a sign, a group letter, then numbers with a letter each; a capital ends it.
            let group = rest[1..3].escape_ascii().to_string();
            at += 3;
            loop {
                let digits = job[at..].iter().take_while(|b| matches!(b, b'0'..=b'9' | b'+' | b'-' | b'.')).count();
                let number = std::str::from_utf8(&job[at..at + digits]).unwrap().to_string();
                let Some(letter) = job.get(at + digits).copied() else { break };
                at += digits + 1;
                let value: usize = number.parse().unwrap_or(0);
                let is_data = letter.eq_ignore_ascii_case(&b'w');
                if group == "*b" && letter.eq_ignore_ascii_case(&b'm') {
                    mode = value;
                }
                if is_data && group == "*b" && mode == XL2HB {
                    let index = *page.get_or_insert_with(|| {
                        items.push(Item::Page(Page::default()));
                        items.len() - 1
                    });
                    let Item::Page(page) = &mut items[index] else { unreachable!("just made one") };
                    let before = page.lines.len();
                    block(&job[at..at + value], &mut page.lines);
                    page.blocks.push((value, page.lines.len() - before));
                } else {
                    let data = if is_data { job[at..at + value].escape_ascii().to_string() } else { String::new() };
                    items.push(text(format!("ESC{group}{number}{}{data}", char::from(letter))));
                }
                at += if is_data { value } else { 0 };
                if !letter.is_ascii_lowercase() {
                    break;
                }
            }
        } else if rest[0] == 0x1b && rest.len() > 1 {
            items.push(text(format!("ESC{}", char::from(rest[1]))));
            at += 2;
        } else if rest[0] == 0x0c {
            items.push(text("FF".into()));
            page = None;
            at += 1;
        } else {
            // Padding and line ends.
            let same = rest.iter().take_while(|b| **b == rest[0]).count();
            items.push(text(format!("{same} x {}", rest[..1].escape_ascii())));
            at += same;
        }
    }
    Job { size: job.len(), items }
}

/// Two bytes of line count, then for each line a list of changes to the line before. The line before
/// the first is the last one of the previous block: Brother's driver counts on that. Ours writes the
/// first line of a block in full, so it does not matter there. The other direction, with the
/// reasons, is in bp-print's `hbp.rs`.
fn block(mut data: &[u8], page: &mut Vec<Vec<u8>>) {
    let mut take = |n: usize| {
        let (head, tail) = data.split_at(n);
        data = tail;
        head
    };
    let count = usize::from(take(1)[0]) << 8 | usize::from(take(1)[0]);
    let mut line = page.last().cloned().unwrap_or_default();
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

// ----------------------------------------------------------------- report ----

impl Page {
    pub fn bytes_per_line(&self) -> usize {
        self.lines.iter().map(Vec::len).max().unwrap_or(0)
    }

    pub fn black_dots(&self) -> u32 {
        self.lines.iter().flatten().map(|b| b.count_ones()).sum()
    }

    /// Dots from the raster's edges to the first black one: left, top, right, bottom.
    fn blank_edges(&self) -> Option<[usize; 4]> {
        let inked = |line: &Vec<u8>| line.iter().any(|b| *b != 0);
        let (top, last) = (self.lines.iter().position(inked)?, self.lines.iter().rposition(inked)?);
        let lines = self.lines.iter().filter(|l| inked(l));
        let left = lines.clone().filter_map(|l| {
            let at = l.iter().position(|b| *b != 0)?;
            Some(at * 8 + l[at].leading_zeros() as usize)
        });
        let right = lines.filter_map(|l| {
            let at = l.iter().rposition(|b| *b != 0)?;
            Some(at * 8 + 8 - l[at].trailing_zeros() as usize)
        });
        let width = self.bytes_per_line() * 8;
        Some([left.min()?, top, width - right.max()?, self.lines.len() - 1 - last])
    }

    /// 1-bit PNG, black on white.
    pub fn save_png(&self, path: &Path, dpi: u32) {
        let stride = self.bytes_per_line();
        let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut encoder = png::Encoder::new(file, stride as u32 * 8, self.lines.len() as u32);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::One);
        let per_metre = (f64::from(dpi) / 0.0254).round() as u32;
        let unit = png::Unit::Meter;
        encoder.set_pixel_dims(Some(png::PixelDimensions { xppu: per_metre, yppu: per_metre, unit }));
        let white = |line: &Vec<u8>| (0..stride).map(|i| !line.get(i).copied().unwrap_or(0)).collect::<Vec<_>>();
        let data: Vec<u8> = self.lines.iter().flat_map(white).collect();
        encoder.write_header().unwrap().write_image_data(&data).unwrap();
    }
}

impl Job {
    pub fn pages(&self) -> Vec<&Page> {
        self.items.iter().filter_map(|i| if let Item::Page(p) = i { Some(p) } else { None }).collect()
    }

    /// Everything but the raster, one command per line, with pages marked.
    pub fn outline(&self) -> Vec<String> {
        let line = |item: &Item| match item {
            Item::Text(text) => text.clone(),
            Item::Page(page) => format!("[raster, {} lines]", page.lines.len()),
        };
        self.items.iter().map(line).collect()
    }
}

/// How two jobs for a similar page are put together.
pub fn compare(names: [&str; 2], jobs: [&Job; 2]) -> String {
    let mut out = String::new();
    for (name, job) in names.iter().zip(jobs) {
        let _ = writeln!(out, "== {name}: {} bytes, {} page(s)", job.size, job.pages().len());
        for line in job.outline() {
            let _ = writeln!(out, "   {line}");
        }
    }
    let _ = writeln!(out, "== {:<34}{:>24}{:>24}", "raster of page 1", names[0], names[1]);
    let mut row = |what: &str, value: &dyn Fn(&Page) -> String| {
        let [a, b] = jobs.map(|j| j.pages().first().map(|p| value(p)).unwrap_or_default());
        let _ = writeln!(out, "   {what:<34}{a:>24}{b:>24}{}", if a == b { "" } else { "  <" });
    };
    row("lines", &|p| p.lines.len().to_string());
    row("bytes per line", &|p| p.bytes_per_line().to_string());
    row("black dots", &|p| p.black_dots().to_string());
    row("blank left, top, right, bottom", &|p| p.blank_edges().map(|e| format!("{e:?}")).unwrap_or_default());
    row("blocks", &|p| p.blocks.len().to_string());
    let spread = |mut values: Vec<usize>| {
        values.sort_unstable();
        let at = |part: usize| values.get((values.len().max(1) - 1) * part / 100).copied().unwrap_or(0);
        format!("{} / {} / {}", at(0), at(50), at(100))
    };
    row("lines per block, min/median/max", &|p| spread(p.blocks.iter().map(|b| b.1).collect()));
    row("bytes per block, min/median/max", &|p| spread(p.blocks.iter().map(|b| b.0).collect()));
    row("raster bytes in all", &|p| p.blocks.iter().map(|b| b.0).sum::<usize>().to_string());
    out
}

/// Our raster for A4 at 600 dpi: bytes per line and lines, from bp-print's `Sheet::new`, which
/// leaves (8, 16, 8, 8) points of the paper blank.
pub fn our_a4() -> (usize, usize) {
    let (w, h) = PaperSize::A4.size_tenth_mm();
    let dots = |tenth_mm: u32, margins: f64| ((f64::from(tenth_mm) / 254.0 * 72.0 - margins) * 600.0 / 72.0) as usize;
    (dots(w, 16.0).div_ceil(8), dots(h, 24.0))
}

/// The job bp-print makes of a picture.
pub fn our_job(picture: &Path) -> Vec<u8> {
    let (address, job) = listen();
    let options = PrintOptions {
        paper: PaperSize::A4,
        quality: PrintQuality::Normal,
        copies: 1,
        fit: FitMode::Fit,
        pages: Vec::new(),
        turned: false,
        darkness: 0,
    };
    let request = PrintRequest { path: picture.to_path_buf(), title: "SwiftPrint CI".into(), options };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let (ctx, _progress) = JobCtx::new();
    runtime.block_on(bp_print::print_document(address.into(), &request, None, &ctx)).unwrap();
    job.recv_timeout(Duration::from_secs(60)).unwrap()
}

#[test]
fn both_ways_to_write_the_raster_are_read() {
    // Two lines: 3 x 0xFF behind a gap of one, then the same with the first byte set.
    let data = [0, 2, 1, 0x80 | 1 << 5 | 1, 0xff, 1, 0x00, 0x81];
    let short =
        [b"\0\0\x1b%-12345X@PJL ENTER LANGUAGE=PCL\n\x1bE\x1b&l26A\x1b*b1030m8w".as_slice(), &data, b"1030M\x0c"].concat();
    let long = [b"@PJL\n\x1b&n8WdRegular\x1b*b1030M\x1b*b8W".as_slice(), &data, b"\x0c\x1b%-12345X"].concat();
    let (short, long) = (read(&short), read(&long));
    for job in [&short, &long] {
        let pages = job.pages();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].lines, [[0, 0xff, 0xff, 0xff], [0x81, 0xff, 0xff, 0xff]]);
        assert_eq!((pages[0].blocks.as_slice(), pages[0].blank_edges()), ([(8, 2)].as_slice(), Some([0, 0, 0, 0])));
    }
    let start = ["2 x \\x00", "ESC%-12345X", "@PJL ENTER LANGUAGE=PCL\\n", "ESCE", "ESC&l26A", "ESC*b1030m"];
    assert_eq!(short.outline()[..6], start);
    assert_eq!(long.outline()[1], "ESC&n8WdRegular");
    assert!(compare(["short", "long"], [&short, &long]).contains("lines per block"));
}

#[test]
fn our_own_job_is_read_back() {
    // A black bar on the left of a sheet as large as our raster.
    let (stride, height) = our_a4();
    let line = [vec![0xff; 100], vec![0; stride - 100]].concat();
    let page = Page { lines: vec![line; height], blocks: Vec::new() };
    let path = std::env::temp_dir().join(format!("bp-job-reader-{}.png", std::process::id()));
    page.save_png(&path, 600);
    let job = read(&our_job(&path));
    std::fs::remove_file(&path).unwrap();
    let pages = job.pages();
    assert_eq!((pages.len(), pages[0].bytes_per_line(), pages[0].lines.len()), (1, stride, height));
    let (got, sent) = (f64::from(pages[0].black_dots()), f64::from(page.black_dots()));
    assert!((got / sent - 1.0).abs() < 0.02, "{got} black dots of {sent}");
    println!("{}", compare(["SwiftPrint", "SwiftPrint"], [&job, &job]));
}

/// A page Windows Server 2025 printed through GDI with "Brother Laser Type1 Class Driver" on
/// 2026-12-25: one word and a black box. Brother's own view of what these machines want to hear.
#[test]
fn the_class_drivers_job_is_read() {
    let theirs = read(include_bytes!("testdata/class-driver.prn"));
    let page = theirs.pages()[0];
    let (stride, height) = our_a4();
    assert!(page.bytes_per_line() <= stride && page.lines.len().abs_diff(height) <= 1);
    // The box is 2 x 0.5 inch at 600 dpi, and the word adds a little.
    assert!((360_000..375_000).contains(&page.black_dots()), "{}", page.black_dots());

    let path = std::env::temp_dir().join(format!("bp-class-driver-{}.png", std::process::id()));
    page.save_png(&path, 600);
    let ours = read(&our_job(&path));
    std::fs::remove_file(&path).unwrap();
    println!("{}", compare(["Brother", "SwiftPrint"], [&theirs, &ours]));
}
