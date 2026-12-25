//! Flatbed scanning over TCP 54921. Format notes: docs/ARCHITECTURE.md.
//!
//! Data goes to disk as it arrives; a 600 dpi colour page never sits in memory.
use crate::Ports;
use bp_types::*;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const CONNECT: Duration = Duration::from_secs(4);
const ANSWER: Duration = Duration::from_secs(10);
/// The lamp warms up before the first line; afterwards data flows steadily.
const FIRST_DATA: Duration = Duration::from_secs(45);
const NEXT_DATA: Duration = Duration::from_secs(30);
/// The end-of-job byte follows the end of the page at once, if it comes at all.
const AFTER_PAGE: Duration = Duration::from_secs(4);

fn protocol(what: &str, bytes: &[u8]) -> AppError {
    let hex: Vec<String> = bytes.iter().take(256).map(|b| format!("{b:02x}")).collect();
    AppError::new(ErrorCode::Protocol, format!("{what}: {}", hex.join(" ")))
}

fn lost(e: std::io::Error) -> AppError {
    AppError::new(ErrorCode::ConnectionLost, e.to_string())
}

fn disk(e: std::io::Error) -> AppError {
    AppError::new(ErrorCode::FileAccess, e.to_string())
}

pub async fn scan(ip: IpAddr, ports: Ports, req: &ScanRequest, out_dir: &Path, ctx: &JobCtx) -> Result<Vec<ScannedPage>> {
    let wanted = if req.color == ScanColor::BlackWhite { req.dpi.min(PLAIN_DPI) } else { req.dpi };
    let mode = if req.color == ScanColor::Color { "CGRAY" } else { "GRAY64" };
    let mut tries = vec![(mode, wanted)];
    // A machine that cannot do more may decline instead of answering with less.
    if wanted > PLAIN_DPI {
        tries.push((mode, PLAIN_DPI));
    }
    // If this model's grey format turns out to be unreadable, colour is known to be JPEG.
    if mode != "CGRAY" {
        tries.push(("CGRAY", wanted.min(PLAIN_DPI)));
    }
    let mut first = None;
    for (mode, dpi) in tries {
        let too_much = supported(dpi) > PLAIN_DPI;
        match attempt(ip, ports, req, dpi, mode, out_dir, ctx).await {
            Ok(page) => return Ok(vec![page]),
            Err((e, scanning)) => {
                let declined = too_much && !scanning && matches!(e.code, ErrorCode::ConnectionLost | ErrorCode::Timeout);
                if e.code != ErrorCode::Protocol && !declined {
                    return Err(e);
                }
                tracing::warn!("scan mode {mode} at {dpi} dpi failed: {e}");
                first.get_or_insert(e);
            }
        }
    }
    Err(first.unwrap_or_else(|| AppError::new(ErrorCode::Internal, "no scan mode")))
}

/// The error says whether the scanner had already begun with the page.
async fn attempt(
    ip: IpAddr,
    ports: Ports,
    req: &ScanRequest,
    dpi: u16,
    mode: &str,
    out_dir: &Path,
    ctx: &JobCtx,
) -> Result<ScannedPage, (AppError, bool)> {
    let mut scanning = false;
    page(ip, ports, req, dpi, mode, out_dir, ctx, &mut scanning).await.map_err(|e| (e, scanning))
}

#[allow(clippy::too_many_arguments)]
async fn page(
    ip: IpAddr,
    ports: Ports,
    req: &ScanRequest,
    dpi: u16,
    mode: &str,
    out_dir: &Path,
    ctx: &JobCtx,
    scanning: &mut bool,
) -> Result<ScannedPage> {
    static NTH: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let id = format!("scan-{stamp}-{}", NTH.fetch_add(1, Ordering::Relaxed));
    let raw = Temp(out_dir.join(format!("{id}.part")));
    tokio::fs::create_dir_all(out_dir).await.map_err(disk)?;

    ctx.report(JobPhase::Connecting, None, None, None);
    let mut socket = tokio::select! {
        s = connect(ip, ports.scan) => s?,
        _ = ctx.cancel.cancelled() => return Err(AppError::cancelled()),
    };
    let session = async {
        let window = negotiate(&mut socket, req, dpi, mode).await?;
        *scanning = true;
        receive(&mut socket, req, mode, &window, &raw.0, ctx).await.map(|format| (window, format))
    };
    let (window, format) = tokio::select! {
        result = session => result?,
        _ = ctx.cancel.cancelled() => {
            // Tell the carriage to go home, then hang up.
            let _ = tokio::time::timeout(Duration::from_millis(150), socket.write_all(b"\x1bR")).await;
            return Err(AppError::cancelled());
        }
    };
    drop(socket);

    ctx.report(JobPhase::Processing, None, Some(1), None);
    let (color, part, path) = (req.color, raw.0.clone(), out_dir.join(format!("{id}.jpg")));
    let done = path.clone();
    let (width, height) = tokio::task::spawn_blocking(move || finish(&part, &done, format, color))
        .await
        .map_err(|e| AppError::new(ErrorCode::Internal, e.to_string()))??;
    if ctx.cancel.is_cancelled() {
        let _ = std::fs::remove_file(path);
        return Err(AppError::cancelled());
    }
    let bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
    Ok(ScannedPage { id, path, width, height, dpi: window.dpi, bytes })
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

// ----------------------------------------------------------------- session ---

/// After several quick connections the scanner refuses new ones for a few seconds.
async fn connect(ip: IpAddr, port: u16) -> Result<TcpStream> {
    let mut last = AppError::new(ErrorCode::Unreachable, "");
    for pause in [0, 400, 1200, 2500] {
        tokio::time::sleep(Duration::from_millis(pause)).await;
        let mut socket = match tokio::time::timeout(CONNECT, TcpStream::connect((ip, port))).await {
            Err(_) => {
                last = AppError::new(ErrorCode::Timeout, format!("{ip}:{port} did not accept the connection"));
                continue;
            }
            Ok(Err(e)) => {
                last = AppError::new(ErrorCode::Unreachable, format!("{ip}:{port}: {e}"));
                continue;
            }
            Ok(Ok(s)) => s,
        };
        let _ = socket.set_nodelay(true);
        match greeting(&mut socket).await {
            Ok(()) => return Ok(socket),
            Err(e) if e.code == ErrorCode::ConnectionLost => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

async fn greeting(socket: &mut TcpStream) -> Result<()> {
    let mut line = Vec::new();
    let read = async {
        while !line.ends_with(b"\n") && line.len() < 128 {
            line.push(socket.read_u8().await?);
        }
        Ok(())
    };
    match tokio::time::timeout(ANSWER, read).await {
        Err(_) => return Err(AppError::new(ErrorCode::Timeout, "the scanner accepted the connection but said nothing")),
        Ok(Err(e)) => return Err(lost(e)),
        Ok(Ok(())) => {}
    }
    if line.starts_with(b"+OK") {
        Ok(())
    } else if line.starts_with(b"-NG") || line.starts_with(b"-") {
        Err(AppError::new(ErrorCode::Busy, String::from_utf8_lossy(&line).trim().to_string()))
    } else {
        Err(protocol("unknown greeting", &line))
    }
}

struct Window {
    dpi: u16,
    width: u32,
    height: u32,
}

/// Above this only colour and grey as they come: everything else needs the whole page in memory.
pub(crate) const PLAIN_DPI: u16 = 600;

/// The steps Brother's own programs offer; the last is the limit of the carriage's motor.
fn supported(dpi: u16) -> u16 {
    match dpi {
        ..=125 => 100,
        126..=175 => 150,
        176..=250 => 200,
        251..=450 => 300,
        451..=900 => 600,
        _ => 1200,
    }
}

/// `ESC I`: tell the scanner what we want and hear what it can do. The sensor of this machine has
/// 600 dots per inch while its motor makes 1200 steps, so it may answer with two different numbers
/// or decline. Then the highest resolution that is the same both ways is used.
async fn negotiate(socket: &mut TcpStream, req: &ScanRequest, dpi: u16, mode: &str) -> Result<Window> {
    let mut dpi = supported(dpi);
    for _ in 0..2 {
        let command = format!("\x1bI\nR={dpi},{dpi}\nM={mode}\n");
        send(socket, command).await?;
        let text = read_info(socket).await?;
        let fields: Vec<u32> = String::from_utf8_lossy(&text)
            .trim_matches(|c: char| c == '\0' || c.is_whitespace())
            .split(',')
            .map_while(|v| v.trim().parse().ok())
            .collect();
        // x dpi, y dpi, ?, width mm, width px, height mm, height px
        let &[x_dpi, y_dpi, _, _, max_width, _, max_height, ..] = fields.as_slice() else {
            return Err(protocol("unexpected reply to ESC I", &text));
        };
        let lower = x_dpi.min(y_dpi);
        if !(50..=1200).contains(&lower) || max_width < 16 || max_height < 16 {
            return Err(protocol("implausible reply to ESC I", &text));
        }
        if x_dpi != y_dpi {
            tracing::info!("the scanner offers {x_dpi} x {y_dpi} dpi");
            dpi = supported(lower as u16);
            continue;
        }
        let (w, h) = req.paper.size_tenth_mm();
        let px = |tenth_mm: u32| tenth_mm * x_dpi / 254;
        // Whole JPEG blocks across, or the last column is garbage.
        return Ok(Window { dpi: x_dpi as u16, width: px(w).min(max_width) / 16 * 16, height: px(h).min(max_height) });
    }
    Err(AppError::new(ErrorCode::Protocol, "the scanner offers no resolution that is the same both ways"))
}

async fn send(socket: &mut TcpStream, text: String) -> Result<()> {
    let mut bytes = text.into_bytes();
    bytes.push(0x80);
    socket.write_all(&bytes).await.map_err(lost)
}

/// The reply to `ESC I`: a status byte, two bytes of length, then text. A DCP-1610W says
/// `00 1d 00 "300,300,2,209,2480,291,3437," 00`; older machines leave the status byte out. Anything
/// else goes into the error as a whole.
async fn read_info(socket: &mut TcpStream) -> Result<Vec<u8>> {
    let mut got = Vec::new();
    let mut buf = [0u8; 512];
    let mut patience = ANSWER;
    loop {
        let status = got.first().copied().unwrap_or(0);
        if status >= 0x80 {
            return Err(trouble(status).unwrap_or_else(|| protocol("the scanner declines", &got)));
        }
        // No text is this short or a multiple of 256 long, so a zero in front is the status.
        let reply = if status == 0 { got.get(1..).unwrap_or_default() } else { &got[..] };
        if let [a, b, text @ ..] = reply {
            let len = usize::from(u16::from_le_bytes([*a, *b]));
            if (5..=512).contains(&len) && text.len() >= len {
                return Ok(text[..len].to_vec());
            }
        }
        match tokio::time::timeout(patience, socket.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 && got.len() < 1024 => got.extend_from_slice(&buf[..n]),
            _ if !got.is_empty() => return Err(protocol("unexpected reply to ESC I", &got)),
            Ok(Err(e)) => return Err(lost(e)),
            Ok(Ok(_)) => return Err(AppError::new(ErrorCode::ConnectionLost, "the scanner hung up without an answer")),
            Err(_) => return Err(AppError::new(ErrorCode::Timeout, "the scanner stopped answering")),
        }
        patience = Duration::from_secs(3);
    }
}

/// What a status byte of the scanner means for the user, as far as it has a name of its own.
fn trouble(status: u8) -> Option<AppError> {
    let (code, what) = match status {
        0x83 | 0x86 => (ErrorCode::Cancelled, "stopped at the machine"),
        0xC4 | 0xC7 | 0xCA => (ErrorCode::CoverOpen, "cover open"),
        0xC5 => (ErrorCode::Busy, "scanner busy"),
        _ => return None,
    };
    Some(AppError::new(code, format!("{what} ({status:02x})")))
}

/// `ESC X`: start, then records until the end marker.
async fn receive(
    socket: &mut TcpStream,
    req: &ScanRequest,
    mode: &str,
    window: &Window,
    part: &Path,
    ctx: &JobCtx,
) -> Result<Format> {
    let Window { dpi, width, height } = window;
    let (brightness, contrast) = (req.brightness.min(100), req.contrast.min(100));
    let command =
        format!("\x1bX\nR={dpi},{dpi}\nM={mode}\nC=JPEG\nJ=MID\nB={brightness}\nN={contrast}\nU=OFF\nA=0,0,{width},{height}\n");
    send(socket, command).await?;
    ctx.report(JobPhase::Scanning, Some(0.0), Some(1), None);

    let mut out = tokio::io::BufWriter::with_capacity(64 << 10, tokio::fs::File::create(part).await.map_err(disk)?);
    let mut parser = Parser::default();
    let mut meter = Meter::new(*width, *height, mode == "CGRAY");
    let mut buf = vec![0u8; 32 << 10];
    let mut chunk = Vec::with_capacity(64 << 10);
    let mut patience = FIRST_DATA;
    loop {
        let end = match tokio::time::timeout(patience, socket.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => Ok(n),
            Err(_) => Err(AppError::new(ErrorCode::Timeout, "the scanner stopped sending")),
            Ok(Err(e)) => Err(lost(e)),
            Ok(Ok(_)) => Err(AppError::new(ErrorCode::ConnectionLost, "the scanner hung up in the middle of the page")),
        };
        let n = match end {
            Ok(n) => n,
            Err(e) => match parser.format() {
                // The page is here; only the goodbye is missing.
                Some(format) if parser.page_ended() => {
                    out.flush().await.map_err(disk)?;
                    return Ok(format);
                }
                _ => return Err(parser.explain(e)),
            },
        };
        patience = if parser.page_ended() { AFTER_PAGE } else { NEXT_DATA };
        chunk.clear();
        let done = parser.feed(&buf[..n], &mut chunk)?;
        out.write_all(&chunk).await.map_err(disk)?;
        if let Some(p) = meter.add(&parser, chunk.len()) {
            ctx.report(JobPhase::Scanning, Some(p), Some(1), None);
        }
        if done {
            out.flush().await.map_err(disk)?;
            return parser.format().ok_or_else(|| protocol("the scanner sent no image", &parser.head));
        }
    }
}

/// How far along the page is. Raw lines can be counted. JPEG hides that, so there the estimate
/// rises with the data and only approaches the end; it never claims to be finished early.
struct Meter {
    typical: f32,
    bytes: f32,
    height: f32,
    shown: f32,
}

impl Meter {
    fn new(width: u32, height: u32, color: bool) -> Self {
        let per_pixel = if color { 0.16 } else { 0.10 };
        Self { typical: width as f32 * height as f32 * per_pixel, bytes: 0.0, height: height as f32, shown: 0.0 }
    }
    fn add(&mut self, parser: &Parser, bytes: usize) -> Option<f32> {
        self.bytes += bytes as f32;
        let p = match parser.raw_lines() {
            Some(done) => done as f32 / self.height,
            None => 1.0 - (-1.6 * self.bytes / self.typical).exp(),
        }
        .min(0.98);
        (p - self.shown >= 0.01).then(|| {
            self.shown = p;
            p
        })
    }
}

// ----------------------------------------------------------------- records ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Jpeg,
    /// Lines of `width` gray or `width * 3` RGB samples.
    Raw {
        width: u32,
        channels: u8,
    },
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Type,
    /// The two bytes after the type: a data length, or the length of a longer header.
    Length,
    /// Skipping the rest of a long header.
    Header(u16),
    DataLength,
    Data(u16),
    /// A white line: a header of some length and no data.
    BlankLength,
    Blank(u16),
    /// End of page: a header, too.
    PageLength,
    PageEnd(u16),
}

/// Turns the byte stream into image data. Knows both header styles; which one a machine uses
/// shows in the first record: the long header is always 7 bytes, far too short for image data.
#[derive(Default)]
pub(crate) struct Parser {
    state: State,
    kind: u8,
    word: Vec<u8>,
    long: Option<bool>,
    /// Start of the stream, for error reports.
    pub head: Vec<u8>,
    seen: u64,
    pages: u32,
    /// White lines before the first one with data, whose width is not known yet.
    blank: u32,
    raw: Option<Raw>,
    jpeg: bool,
    /// Real image data was seen, so the records are understood.
    proven: bool,
}

#[derive(Default)]
struct Raw {
    line: Vec<u8>,
    planes: [Vec<u8>; 3],
    width: usize,
    channels: u8,
    lines: u32,
}

const JOB_END: u8 = 0x80;
const PAGE_END: u8 = 0x82;

impl Parser {
    pub fn raw_lines(&self) -> Option<u32> {
        self.raw.as_ref().map(|r| r.lines)
    }

    pub fn format(&self) -> Option<Format> {
        if self.jpeg {
            return Some(Format::Jpeg);
        }
        self.raw.as_ref().filter(|r| r.lines > 0).map(|r| Format::Raw { width: r.width as u32, channels: r.channels })
    }

    fn fail(&self, what: &str) -> AppError {
        protocol(&format!("{what} (record type {:02x} at byte {})", self.kind, self.seen), &self.head)
    }

    fn page_ended(&self) -> bool {
        self.pages > 0 || matches!(self.state, State::PageLength | State::PageEnd(_))
    }

    /// Records that are read wrongly mostly end in waiting for data that never comes. That is not
    /// a network problem: say so, and keep the bytes for the report.
    fn explain(&self, e: AppError) -> AppError {
        if self.head.is_empty() || (self.proven && self.format().is_some()) {
            return e;
        }
        self.fail(&e.detail)
    }

    /// Returns true at the end of the job.
    pub fn feed(&mut self, mut input: &[u8], out: &mut Vec<u8>) -> Result<bool> {
        let room = 256usize.saturating_sub(self.head.len());
        self.head.extend_from_slice(&input[..input.len().min(room)]);
        while let Some((&byte, rest)) = input.split_first() {
            if let State::Data(left) = self.state {
                let (data, rest) = input.split_at(input.len().min(usize::from(left)));
                self.data(data, out);
                self.seen += data.len() as u64;
                input = rest;
                let left = left - data.len() as u16;
                self.state = State::Data(left);
                if left == 0 {
                    self.record_done(out)?;
                    self.state = State::Type;
                }
                continue;
            }
            input = rest;
            self.seen += 1;
            self.state = match self.state {
                State::Type => {
                    self.kind = byte;
                    match byte {
                        JOB_END => return Ok(true),
                        PAGE_END => State::PageLength,
                        // Another page follows, order of the pages: nothing to do for one sheet.
                        0x81 | 0x84 | 0x85 => State::Type,
                        // C2 no document, C3 jam, C4 cover, C5 busy...
                        0x83.. => return Err(trouble(byte).unwrap_or_else(|| self.fail("the scanner reports an error"))),
                        0x40..=0x7F => State::Length,
                        0x00..=0x3F if self.long == Some(false) => {
                            self.white_line(out);
                            State::Type
                        }
                        0x00..=0x3F => State::BlankLength,
                    }
                }
                State::Length => match self.two(byte) {
                    None => State::Length,
                    Some(7) if self.long != Some(false) => {
                        self.long = Some(true);
                        State::Header(7)
                    }
                    Some(0) => State::Type,
                    Some(_) if self.long == Some(true) => return Err(self.fail("record header changed its length")),
                    Some(n) => {
                        self.long = Some(false);
                        State::Data(n)
                    }
                },
                State::Header(1) => State::DataLength,
                State::Header(n) => State::Header(n - 1),
                State::DataLength => match self.two(byte) {
                    None => State::DataLength,
                    Some(0) => State::Type,
                    Some(n) => State::Data(n),
                },
                State::BlankLength => match self.two(byte) {
                    None => State::BlankLength,
                    // Longer than any header: these are not the records we know.
                    Some(n) if n > 64 => return Err(self.fail("unknown record")),
                    Some(0) => {
                        self.white_line(out);
                        State::Type
                    }
                    Some(n) => State::Blank(n),
                },
                State::Blank(1) => {
                    self.white_line(out);
                    State::Type
                }
                State::Blank(n) => State::Blank(n - 1),
                // The short style ends a page with a bare 82, directly followed by 80.
                State::PageLength if self.word.is_empty() && byte == JOB_END => return Ok(true),
                State::PageLength => match self.two(byte) {
                    None => State::PageLength,
                    Some(n) if n > 64 => return Err(self.fail("unknown end of page")),
                    Some(0) => {
                        self.pages += 1;
                        State::Type
                    }
                    Some(n) => State::PageEnd(n),
                },
                State::PageEnd(1) => {
                    self.pages += 1;
                    State::Type
                }
                State::PageEnd(n) => State::PageEnd(n - 1),
                State::Data(_) => unreachable!("handled above"),
            };
        }
        Ok(false)
    }

    fn two(&mut self, byte: u8) -> Option<u16> {
        self.word.push(byte);
        let [a, b] = self.word[..] else { return None };
        self.word.clear();
        Some(u16::from_le_bytes([a, b]))
    }

    /// A JPEG stream holds its white lines itself.
    fn white_line(&mut self, out: &mut Vec<u8>) {
        match &mut self.raw {
            Some(raw) if raw.width > 0 => {
                out.resize(out.len() + raw.width * usize::from(raw.channels), 255);
                raw.lines += 1;
            }
            _ if !self.jpeg => self.blank += 1,
            _ => {}
        }
    }

    /// Whether this record's payload is part of a JPEG stream. The type byte says so on known
    /// machines; the start-of-image marker is proof on unknown ones.
    fn data(&mut self, data: &[u8], out: &mut Vec<u8>) {
        if self.raw.is_none() && !self.jpeg {
            if self.kind & 0x20 != 0 || data.starts_with(&[0xFF, 0xD8]) {
                self.jpeg = true;
                self.proven = data.starts_with(&[0xFF, 0xD8]);
            } else {
                self.raw = Some(Raw::default());
            }
        }
        match &mut self.raw {
            Some(raw) => raw.line.extend_from_slice(data),
            None => out.extend_from_slice(data),
        }
    }

    fn record_done(&mut self, out: &mut Vec<u8>) -> Result<()> {
        let Some(raw) = &mut self.raw else { return Ok(()) };
        let mut line = std::mem::take(&mut raw.line);
        if self.kind & 0x02 != 0 {
            line = match unpack_bits(&line) {
                Some(l) => l,
                None => return Err(self.fail("damaged PackBits line")),
            };
        }
        // 40 gray, 44 red, 48 green, 4C blue.
        let plane = usize::from(self.kind >> 2 & 3);
        if raw.width == 0 {
            raw.width = line.len();
            raw.channels = if plane == 0 { 1 } else { 3 };
            self.proven = true;
            let blank = std::mem::take(&mut self.blank);
            out.resize(out.len() + blank as usize * raw.width * usize::from(raw.channels), 255);
            raw.lines += blank;
        }
        if line.len() != raw.width || (raw.channels == 1) != (plane == 0) {
            return Err(self.fail("line lengths differ"));
        }
        if raw.channels == 1 {
            out.extend_from_slice(&line);
            raw.lines += 1;
            return Ok(());
        }
        raw.planes[plane - 1] = line;
        if raw.planes.iter().all(|p| p.len() == raw.width) {
            for x in 0..raw.width {
                out.extend(raw.planes.iter().map(|p| p[x]));
            }
            raw.planes.iter_mut().for_each(Vec::clear);
            raw.lines += 1;
        }
        Ok(())
    }
}

fn unpack_bits(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(b.len() * 2);
    while let Some((&n, rest)) = b.split_first() {
        let n = n as i8;
        if n >= 0 {
            let (literal, rest) = rest.split_at_checked(n as usize + 1)?;
            out.extend_from_slice(literal);
            b = rest;
        } else if n == -128 {
            b = rest;
        } else {
            let (&v, rest) = rest.split_first()?;
            out.resize(out.len() + (1 - i32::from(n)) as usize, v);
            b = rest;
        }
    }
    Some(out)
}

// --------------------------------------------------------------- finishing ---

/// From the received data to a proper JPEG file. Returns width and height.
fn finish(part: &Path, dest: &Path, format: Format, color: ScanColor) -> Result<(u32, u32)> {
    match format {
        Format::Raw { width, channels } => {
            let size = std::fs::metadata(part).map_err(disk)?.len();
            let height = (size / u64::from(width) / u64::from(channels)) as u32;
            let image = Lines {
                file: std::cell::RefCell::new(BufReader::with_capacity(256 << 10, File::open(part).map_err(disk)?)),
                width: u16::try_from(width).map_err(|_| protocol("page too wide", &[]))?,
                height: u16::try_from(height).map_err(|_| protocol("page too tall", &[]))?,
                channels,
            };
            if color == ScanColor::BlackWhite || (channels == 3 && color == ScanColor::Gray) {
                let mut gray = Vec::with_capacity(width as usize * height as usize);
                (0..image.height).for_each(|y| gray.extend(image.row(y).chunks_exact(channels.into()).map(luma)));
                return encode_gray(dest, gray, width, height, color);
            }
            let encoder = jpeg_encoder::Encoder::new(create(dest)?, 88);
            encoder.encode_image(image).map_err(|e| AppError::new(ErrorCode::FileAccess, e.to_string()))?;
            Ok((width, height))
        }
        Format::Jpeg => {
            let (width, height, components) = repair_jpeg(part)?;
            if color == ScanColor::Color || (color == ScanColor::Gray && components == 1) {
                std::fs::rename(part, dest).map_err(disk)?;
                return Ok((width, height));
            }
            let mut decoder = jpeg_decoder::Decoder::new(BufReader::new(File::open(part).map_err(disk)?));
            let mut pixels = decoder.decode().map_err(|e| protocol(&format!("unreadable JPEG ({e})"), &[]))?;
            if components == 3 {
                let n = pixels.len() / 3;
                (0..n).for_each(|i| pixels[i] = luma(&pixels[i * 3..i * 3 + 3]));
                pixels.truncate(n);
                pixels.shrink_to_fit();
            }
            encode_gray(dest, pixels, width, height, color)
        }
    }
}

fn create(path: &Path) -> Result<BufWriter<File>> {
    Ok(BufWriter::with_capacity(256 << 10, File::create(path).map_err(disk)?))
}

fn luma(p: &[u8]) -> u8 {
    match p {
        [r, g, b] => ((u32::from(*r) * 299 + u32::from(*g) * 587 + u32::from(*b) * 114 + 500) / 1000) as u8,
        _ => p.first().copied().unwrap_or(255),
    }
}

fn encode_gray(dest: &Path, mut gray: Vec<u8>, width: u32, height: u32, color: ScanColor) -> Result<(u32, u32)> {
    if color == ScanColor::BlackWhite {
        clean_text(&mut gray, width as usize);
    }
    let quality = if color == ScanColor::BlackWhite { 70 } else { 85 };
    jpeg_encoder::Encoder::new(create(dest)?, quality)
        .encode(&gray, width as u16, height as u16, jpeg_encoder::ColorType::Luma)
        .map_err(|e| AppError::new(ErrorCode::FileAccess, e.to_string()))?;
    Ok((width, height))
}

/// Paper to white and ink to black, relative to the surroundings: shadows near the book spine
/// and tinted paper disappear, glyph edges keep a soft step so that small text stays readable.
fn clean_text(gray: &mut [u8], width: usize) {
    const TILE: usize = 64;
    let height = gray.len() / width.max(1);
    if width == 0 || height == 0 {
        return;
    }
    let (columns, rows) = (width.div_ceil(TILE), height.div_ceil(TILE));
    // Paper brightness per tile: the level that a quarter of the tile exceeds.
    let mut paper = vec![0f32; columns * rows];
    for (i, p) in paper.iter_mut().enumerate() {
        let (cx, cy) = (i % columns, i / columns);
        let mut histogram = [0u32; 256];
        for y in (cy * TILE..((cy + 1) * TILE).min(height)).step_by(2) {
            gray[y * width + cx * TILE..y * width + ((cx + 1) * TILE).min(width)]
                .iter()
                .step_by(2)
                .for_each(|g| histogram[usize::from(*g)] += 1);
        }
        let quarter = histogram.iter().sum::<u32>() / 4;
        let mut above = 0;
        let level = (0..256).rev().find(|v| {
            above += histogram[*v];
            above > quarter
        });
        *p = level.unwrap_or(255) as f32;
    }
    // A dark cover that fills the glass, seen from what stands out: light letters. The ground is ink
    // then, and there is no paper in sight; on a brown envelope the letters are the darker part.
    let brightest = paper.iter().copied().fold(0.0, f32::max);
    if brightest < 150.0 {
        let count = |hit: &dyn Fn(f32) -> bool| gray.iter().step_by(3).filter(|g| hit(f32::from(**g))).count();
        if count(&|g| g > brightest * 1.3) > count(&|g| g < brightest * 0.7) {
            paper.fill(235.0);
        }
    }
    // Shadows darken gradually. A tile much darker than its neighbours is solid ink, whose paper
    // level is that of the surroundings; large areas are filled in from their edges.
    for _ in 0..columns.max(rows) {
        let before = paper.clone();
        for (i, p) in paper.iter_mut().enumerate() {
            let (cx, cy) = (i % columns, i / columns);
            let near = (cy.saturating_sub(1)..=(cy + 1).min(rows - 1))
                .flat_map(|y| (cx.saturating_sub(1)..=(cx + 1).min(columns - 1)).map(move |x| (x, y)))
                .map(|(x, y)| before[y * columns + x])
                .fold(0.0, f32::max);
            if *p < near * 0.75 {
                *p = near;
            }
        }
        if before == paper {
            break;
        }
    }
    paper.iter_mut().for_each(|p| *p = p.max(90.0));
    let at = |x: usize, y: usize| paper[y.min(rows - 1) * columns + x.min(columns - 1)];
    for y in 0..height {
        let fy = (y as f32 / TILE as f32 - 0.5).max(0.0);
        let (ty, wy) = (fy as usize, fy.fract());
        for x in 0..width {
            let fx = (x as f32 / TILE as f32 - 0.5).max(0.0);
            let (tx, wx) = (fx as usize, fx.fract());
            let top = at(tx, ty) * (1.0 - wx) + at(tx + 1, ty) * wx;
            let bottom = at(tx, ty + 1) * (1.0 - wx) + at(tx + 1, ty + 1) * wx;
            let ratio = f32::from(gray[y * width + x]) / (top * (1.0 - wy) + bottom * wy);
            // Pencil is only a little darker than paper, and has to stay at least as dark as it was.
            gray[y * width + x] = ((ratio - 0.55) / 0.39 * 255.0).clamp(0.0, 255.0) as u8;
        }
    }
}

struct Lines {
    file: std::cell::RefCell<BufReader<File>>,
    width: u16,
    height: u16,
    channels: u8,
}

impl Lines {
    fn row(&self, y: u16) -> Vec<u8> {
        let len = usize::from(self.width) * usize::from(self.channels);
        let mut row = vec![255; len];
        let mut file = self.file.borrow_mut();
        let want = u64::from(y) * len as u64;
        let at = file.stream_position().unwrap_or(u64::MAX);
        // Rows are asked for in order; seeking would throw the read buffer away.
        if at == want || file.seek(SeekFrom::Start(want)).is_ok() {
            let _ = file.read_exact(&mut row);
        }
        row
    }
}

impl jpeg_encoder::ImageBuffer for Lines {
    fn get_jpeg_color_type(&self) -> jpeg_encoder::JpegColorType {
        if self.channels == 1 {
            jpeg_encoder::JpegColorType::Luma
        } else {
            jpeg_encoder::JpegColorType::Ycbcr
        }
    }
    fn width(&self) -> u16 {
        self.width
    }
    fn height(&self) -> u16 {
        self.height
    }
    fn fill_buffers(&self, y: u16, buffers: &mut [Vec<u8>; 4]) {
        let row = self.row(y);
        if self.channels == 1 {
            buffers[0].extend_from_slice(&row);
            return;
        }
        for p in row.chunks_exact(3) {
            let (y, cb, cr) = jpeg_encoder::rgb_to_ycbcr(p[0], p[1], p[2]);
            buffers[0].push(y);
            buffers[1].push(cb);
            buffers[2].push(cr);
        }
    }
}

/// Checks the headers and adds a missing end marker. Returns width, height and components.
fn repair_jpeg(path: &Path) -> Result<(u32, u32, u8)> {
    let mut file = File::options().read(true).write(true).open(path).map_err(disk)?;
    let mut head = Vec::new();
    Read::take(&mut file, 64 << 10).read_to_end(&mut head).map_err(disk)?;
    let info = jpeg_frame(&head).ok_or_else(|| protocol("the scanner sent no readable JPEG", &head))?;
    let size = file.seek(SeekFrom::End(0)).map_err(disk)?;
    let tail_len = size.min(64);
    file.seek(SeekFrom::End(-(tail_len as i64))).map_err(disk)?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).map_err(disk)?;
    if !tail.windows(2).any(|w| w == [0xFF, 0xD9]) {
        file.seek(SeekFrom::End(0)).map_err(disk)?;
        file.write_all(&[0xFF, 0xD9]).map_err(disk)?;
    }
    Ok(info)
}

pub(crate) fn jpeg_frame(b: &[u8]) -> Option<(u32, u32, u8)> {
    if !b.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2;
    loop {
        while *b.get(at)? != 0xFF {
            at += 1;
        }
        while *b.get(at)? == 0xFF {
            at += 1;
        }
        let marker = b[at];
        let len = usize::from(u16::from_be_bytes([*b.get(at + 1)?, *b.get(at + 2)?]));
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let f = b.get(at + 4..at + 9)?;
            let (h, w) = (u32::from(u16::from_be_bytes([f[0], f[1]])), u32::from(u16::from_be_bytes([f[2], f[3]])));
            return (w > 0 && h > 0).then_some((w, h, f[4]));
        }
        at += 1 + len;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(long: bool, kind: u8, data: &[u8]) -> Vec<u8> {
        let mut out = vec![kind];
        if long {
            out.extend([7, 0, 1, 0, 0x84, 0, 0, 0, 0]);
        }
        out.extend((data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn run(stream: &[u8], cuts: &[usize]) -> Result<(Vec<u8>, bool, Option<Format>)> {
        let mut p = Parser::default();
        let mut out = Vec::new();
        let (mut at, mut done) = (0, false);
        for cut in cuts.iter().copied().chain([stream.len()]) {
            done |= p.feed(&stream[at..cut], &mut out)?;
            at = cut;
        }
        Ok((out, done, p.format()))
    }

    #[test]
    fn both_header_styles_split_anywhere() {
        for long in [true, false] {
            let mut stream = record(long, 0x64, b"\xFF\xD8 first part");
            stream.extend(record(long, 0x64, b"and the rest \x80\x82"));
            stream.extend(if long { &[0x82, 7, 0, 1, 0, 0x84, 0, 0, 0, 0][..] } else { &[0x82][..] });
            stream.push(0x80);
            let want = (b"\xFF\xD8 first partand the rest \x80\x82".to_vec(), true, Some(Format::Jpeg));
            for a in 0..=stream.len() {
                for b in (a..=stream.len()).step_by(3) {
                    assert_eq!(run(&stream, &[a, b]).unwrap(), want, "long {long} cut {a} {b}");
                }
            }
        }
    }

    #[test]
    fn raw_lines_become_pixels() {
        let line = |kind, v: [u8; 8]| record(false, kind, &v);
        let mut s = Vec::new();
        for (kind, v) in [(0x44, 1), (0x48, 2), (0x4C, 3)] {
            s.extend(line(kind, [v; 8]));
        }
        s.push(0x80);
        let (out, done, format) = run(&s, &[]).unwrap();
        assert!(done);
        assert_eq!(out, [1, 2, 3].repeat(8));
        assert_eq!(format, Some(Format::Raw { width: 8, channels: 3 }));
        // PackBits: 5 x AA, then 2 literals
        let s = [record(true, 0x42, &[0xFC, 0xAA, 1, 7, 8]), vec![0x80]].concat();
        assert_eq!(run(&s, &[]).unwrap().0, [0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 7, 8]);
    }

    #[test]
    fn nonsense_is_reported_with_its_bytes() {
        let e = run(&[0x13, 0x37, 0xAA], &[]).unwrap_err();
        assert_eq!(e.code, ErrorCode::Protocol);
        assert!(e.detail.contains("13 37 aa"), "{}", e.detail);
        assert_eq!(run(&[0xC4], &[]).unwrap_err().code, ErrorCode::CoverOpen);
        let mut seed = 7u32;
        for _ in 0..20_000 {
            let junk: Vec<u8> = (0..40)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                })
                .collect();
            let _ = run(&junk, &[11, 23]);
            let _ = unpack_bits(&junk);
            let _ = jpeg_frame(&[&[0xFF, 0xD8, 0xFF][..], &junk].concat());
        }
    }

    #[test]
    fn text_cleaning_survives_shadows() {
        // Paper falling from 240 to 140, strokes at 35 % of the local paper.
        let (w, h) = (640, 200);
        let paper = |x: usize| 240.0 - 100.0 * x as f32 / w as f32;
        let stroke = |x: usize, y: usize| x % 20 < 3 && y % 40 < 20;
        let mut g: Vec<u8> = (0..w * h).map(|i| (paper(i % w) * if stroke(i % w, i / w) { 0.35 } else { 1.0 }) as u8).collect();
        clean_text(&mut g, w);
        for (i, v) in g.iter().enumerate() {
            assert_eq!(*v, if stroke(i % w, i / w) { 0 } else { 255 }, "at {},{}", i % w, i / w);
        }
    }

    #[test]
    fn solid_areas_stay_solid() {
        let (w, h) = (900, 700);
        let ink = |x: usize, y: usize| (200..720).contains(&x) && (150..560).contains(&y);
        let mut g: Vec<u8> = (0..w * h).map(|i| if ink(i % w, i / w) { 84 } else { 234 }).collect();
        clean_text(&mut g, w);
        assert!(g.iter().enumerate().all(|(i, v)| *v == if ink(i % w, i / w) { 0 } else { 255 }));
    }

    #[test]
    fn pencil_does_not_fade_and_covers_do_not_vanish() {
        // Strokes of 2 pixels: a pencil line reflects about 85 % of what the paper does.
        let (w, h) = (640, 640);
        let stroke = |i: usize| i % w % 25 < 2 && i / w % 64 < 30;
        let mut g: Vec<u8> = (0..w * h).map(|i| if stroke(i) { 200 } else { 236 }).collect();
        clean_text(&mut g, w);
        assert!((0..w * h).all(|i| if stroke(i) { g[i] < 200 } else { g[i] == 255 }));

        // Small light letters on a cover without any white around it, then dark ones on brown paper.
        for (ground, letter) in [(110u8, 230u8), (145, 50)] {
            let mut g: Vec<u8> = (0..w * h).map(|i| if stroke(i) { letter } else { ground }).collect();
            clean_text(&mut g, w);
            for (i, v) in g.iter().enumerate() {
                let light = stroke(i) == (letter > ground);
                assert!(if light { *v > 220 } else { *v < 40 }, "{letter} on {ground}: {v} at {i}");
            }
        }
    }

    /// White lines come as a header without data; they must not shorten the page.
    #[test]
    fn white_lines_are_kept() {
        let head = |kind: u8| [kind, 7, 0, 1, 0, 0x84, 0, 0, 0, 0];
        let line = |v: u8| [&head(0x40)[..], &[4, 0], &[v; 4]].concat();
        let stream = [head(0x00).to_vec(), line(10), head(0x00).to_vec(), line(20), head(0x82).to_vec(), vec![0x80]].concat();
        // In one piece and byte by byte.
        for size in [stream.len(), 1] {
            let (mut parser, mut out) = (Parser::default(), Vec::new());
            let done = stream.chunks(size).map(|c| parser.feed(c, &mut out).unwrap()).last();
            assert_eq!(done, Some(true));
            assert_eq!(parser.format(), Some(Format::Raw { width: 4, channels: 1 }));
            assert_eq!(out, [[255; 4], [10; 4], [255; 4], [20; 4]].concat());
        }
    }
}
