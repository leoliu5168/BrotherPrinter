//! Render on one thread, send from another, with a small bounded queue in between: the first
//! strip is on its way to the printer a few milliseconds after the job starts, and memory does
//! not depend on the number of pages.
use crate::document::{strips, Blank, Document, Layout, Placement, Sheet, Strips};
use crate::halftone::{Levels, Screen};
use crate::hbp;
use bp_types::*;
use std::net::SocketAddr;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const REFUSED_PAUSE: Duration = Duration::from_millis(300);
/// How long a job that was given up may go on in the background to end the page properly.
const CLEANUP_LIMIT: Duration = Duration::from_secs(30);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(3);
const QUEUED_CHUNKS: usize = 4;
/// The printer has room for dozens of pages and prints whatever it has, also after a cancel, after
/// the app is gone, and before anything that comes later. Three keep it going without a pause.
const PAGES_AHEAD: u32 = 3;
/// Cancelled jobs that are still being ended properly.
static ENDING: AtomicUsize = AtomicUsize::new(0);
/// Enough for full speed over Wi-Fi at 20 ms.
const SEND_BUFFER: usize = 256 << 10;

pub struct Plan {
    pub paper: PaperSize,
    pub quality: PrintQuality,
    pub copies: u16,
    /// 1-based, in print order; 0 is an empty side.
    pub pages: Vec<u32>,
    /// All of them upside down.
    pub turned: bool,
    pub placement: Placement,
    pub darkness: i8,
    pub levels: Levels,
}

struct Chunk {
    bytes: Vec<u8>,
    page: u32,
    pages: u32,
    done: f32,
    /// The page goes on in the next chunk.
    page_open: bool,
}

pub fn dpi(quality: PrintQuality) -> u32 {
    if quality == PrintQuality::Fine {
        1200
    } else {
        600
    }
}

pub async fn run(
    target: SocketAddr,
    open: impl FnOnce() -> Result<(Document, Plan)> + Send + 'static,
    title: String,
    ctx: &JobCtx,
) -> Result<()> {
    // The first strip is awaited before the printer is bothered, and a heavy page takes a while.
    ctx.report(JobPhase::Rendering, None, None, None);
    let (tx, mut rx) = mpsc::channel(QUEUED_CHUNKS);
    // Start rendering while the connection is being made. Page content can nest deeply, and the
    // default stack of a worker thread is small on some systems.
    std::thread::Builder::new()
        .name("render".into())
        .stack_size(16 << 20)
        .spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| open().and_then(|(doc, plan)| render(doc, &plan, &tx))))
                .unwrap_or_else(|_| Err(AppError::new(ErrorCode::CorruptFile, "the renderer crashed on this file")));
            if let Err(e) = result {
                let _ = tx.blocking_send(Err(e));
            }
        })
        .map_err(|e| AppError::new(ErrorCode::Internal, e.to_string()))?;

    // A file that cannot be printed should not make the printer do anything.
    let first = tokio::select! {
        chunk = rx.recv() => chunk.ok_or_else(|| AppError::new(ErrorCode::Internal, "nothing to print"))??,
        _ = ctx.cancel.cancelled() => return Err(AppError::cancelled()),
    };
    ctx.report(JobPhase::Connecting, None, None, None);
    let mut socket = tokio::select! {
        socket = connect(target) => socket?,
        _ = ctx.cancel.cancelled() => return Err(AppError::cancelled()),
    };

    let mut paper = ctx.paper.clone();
    let (mut page, mut pages) = (0, 0);
    let mut page_open = false;
    let mut next = Some(Ok(first));
    let mut start = hbp::job_start(&title);
    while let Some(chunk) = next {
        let (error, unsent) = match chunk {
            Ok(chunk) if chunk.page != page && !has_room(&paper, chunk.page) => {
                // Between two pages nothing is open, so this is a good place to wait and to stop.
                match wait_for_room(&mut paper, &chunk, Some(&socket), ctx).await {
                    Ok(()) => {
                        next = Some(Ok(chunk));
                        continue;
                    }
                    Err(e) => (e, Vec::new()),
                }
            }
            Ok(chunk) => {
                (page, pages) = (chunk.page, chunk.pages);
                tell(ctx, &paper, chunk.done, page, pages);
                let mut bytes = std::mem::take(&mut start);
                bytes.extend_from_slice(&chunk.bytes);
                page_open = chunk.page_open;
                match send(&mut socket, &bytes, ctx).await {
                    Ok(()) => {
                        next = tokio::select! {
                            chunk = rx.recv() => chunk,
                            _ = ctx.cancel.cancelled() => Some(Err(AppError::cancelled())),
                        };
                        continue;
                    }
                    Err((e, sent)) => (e, bytes.split_off(sent)),
                }
            }
            Err(e) => (e, Vec::new()),
        };
        drop(rx);
        if error.code != ErrorCode::ConnectionLost {
            end_early(socket, unsent, page_open, &title);
        }
        return Err(error);
    }
    let end = hbp::job_end(&title);
    if let Err((e, sent)) = send(&mut socket, &end, ctx).await {
        if e.code != ErrorCode::ConnectionLost {
            finish_in_background(socket, end[sent..].to_vec());
        }
        return Err(e);
    }
    close(socket).await;
    // Done is when the paper is there, not when the data is gone.
    let last = Chunk { bytes: Vec::new(), page: pages + PAGES_AHEAD, pages, done: 1.0, page_open: false };
    wait_for_room(&mut paper, &last, None, ctx).await?;
    ctx.report(JobPhase::Sending, Some(1.0), None, None);
    Ok(())
}

type Paper = Option<watch::Receiver<Option<u32>>>;

fn out(paper: &Paper) -> Option<u32> {
    paper.as_ref().and_then(|p| *p.borrow())
}

fn has_room(paper: &Paper, page: u32) -> bool {
    out(paper).is_none_or(|out| out + PAGES_AHEAD >= page)
}

/// Half of the way is the data, the other half the paper.
fn tell(ctx: &JobCtx, paper: &Paper, sent: f32, page: u32, pages: u32) {
    match out(paper) {
        Some(out) => {
            let out = out.min(pages);
            let done = (sent + out as f32 / pages.max(1) as f32) / 2.0;
            ctx.report(JobPhase::Sending, Some(done), Some((out + 1).min(pages)), Some(pages));
        }
        None => ctx.report(JobPhase::Sending, Some(sent), Some(page.min(pages)), Some(pages)),
    }
}

/// Until the machine has put out enough pages for this one, or nobody can tell any more.
async fn wait_for_room(paper: &mut Paper, chunk: &Chunk, socket: Option<&TcpStream>, ctx: &JobCtx) -> Result<()> {
    while !has_room(paper, chunk.page) {
        let sent = if chunk.bytes.is_empty() { 1.0 } else { (chunk.page - 1) as f32 / chunk.pages.max(1) as f32 };
        tell(ctx, paper, sent, chunk.page, chunk.pages);
        let Some(watching) = paper else { return Ok(()) };
        tokio::select! {
            changed = watching.changed() => if changed.is_err() {
                *paper = None;
            },
            _ = ctx.cancel.cancelled() => return Err(AppError::cancelled()),
            _ = tokio::time::sleep(Duration::from_secs(3)) => if socket.is_some_and(gone) {
                return Err(AppError::new(ErrorCode::ConnectionLost, "the printer stopped answering"));
            },
        }
    }
    Ok(())
}

/// Whether a cancelled job is still being ended. Leaving now could leave the printer in the middle
/// of a page, and it would take the next job for the rest of it.
pub fn ending() -> bool {
    ENDING.load(Ordering::Relaxed) > 0
}

async fn connect(target: SocketAddr) -> Result<TcpStream> {
    let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
    let mut refused = None;
    let socket = loop {
        match tokio::time::timeout_at(deadline, TcpStream::connect(target)).await {
            Err(_) => {
                let timeout = || AppError::new(ErrorCode::Timeout, format!("{target} did not accept the connection"));
                return Err(refused.unwrap_or_else(timeout));
            }
            Ok(Err(e)) => {
                let error = AppError::new(ErrorCode::Unreachable, format!("{target}: {e}"));
                if e.kind() != std::io::ErrorKind::ConnectionRefused {
                    return Err(error);
                }
                // The machine is there, but not done with the connection before this one: the one
                // that woke it up, or the previous job.
                refused = Some(error);
                tokio::time::sleep(REFUSED_PAUSE).await;
            }
            Ok(Ok(socket)) => break socket,
        }
    };
    let _ = socket.set_nodelay(true);
    // Left alone the system queues megabytes, which is dozens of pages: they would still come out
    // after a cancel, and "sent" would be said long before it is true.
    let _ = socket2::SockRef::from(&socket).set_send_buffer_size(SEND_BUFFER);
    // Out of paper, the printer stops reading for as long as it takes someone to refill it. That
    // is fine; a printer that is gone is not. Keep-alive tells the two apart.
    let alive = socket2::TcpKeepalive::new().with_time(Duration::from_secs(15)).with_interval(Duration::from_secs(5));
    let _ = socket2::SockRef::from(&socket).set_tcp_keepalive(&alive);
    Ok(socket)
}

fn lost(e: std::io::Error) -> AppError {
    AppError::new(ErrorCode::ConnectionLost, e.to_string())
}

/// All, or an error and how many bytes were accepted before it.
async fn send(socket: &mut TcpStream, bytes: &[u8], ctx: &JobCtx) -> Result<(), (AppError, usize)> {
    let mut sent = 0;
    while sent < bytes.len() {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(3)) => {
                if gone(socket) {
                    return Err((AppError::new(ErrorCode::ConnectionLost, "the printer stopped answering"), sent));
                }
            }
            n = socket.write(&bytes[sent..]) => match n {
                Err(e) => return Err((lost(e), sent)),
                Ok(0) => return Err((AppError::new(ErrorCode::ConnectionLost, "the printer closed the connection"), sent)),
                Ok(n) => sent += n,
            },
            _ = ctx.cancel.cancelled() => return Err((AppError::cancelled(), sent)),
        }
    }
    Ok(())
}

/// Hanging up inside a raster block would leave the printer waiting for the rest of it, and it
/// would take the next job for that. Like the reference driver, complete the block and end the
/// page and the job; the user does not have to wait for that.
fn end_early(socket: TcpStream, unsent: Vec<u8>, page_open: bool, title: &str) {
    let mut tail = unsent;
    if page_open {
        tail.extend_from_slice(hbp::PAGE_END);
    }
    tail.extend_from_slice(b"\x1bE");
    tail.extend_from_slice(&hbp::job_end(title));
    finish_in_background(socket, tail);
}

fn finish_in_background(mut socket: TcpStream, tail: Vec<u8>) {
    ENDING.fetch_add(1, Ordering::Relaxed);
    tokio::spawn(async move {
        if let Ok(Ok(())) = tokio::time::timeout(CLEANUP_LIMIT, socket.write_all(&tail)).await {
            close(socket).await;
        }
        ENDING.fetch_sub(1, Ordering::Relaxed);
    });
}

/// The network or the printer went away while data was on its way.
///
/// Keep-alive is silent as long as something is unanswered, and Linux (Android) then goes on
/// trying for a quarter of an hour. A printer that is merely out of paper answers every probe.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn gone(socket: &TcpStream) -> bool {
    use std::os::fd::AsRawFd;
    // struct tcp_info: retransmits and probes are bytes 2 and 3, last_ack_recv (ms) is at 56.
    let mut info = [0u8; 104];
    let mut len = info.len() as libc::socklen_t;
    // SAFETY: the buffer is valid for `len` bytes, and the kernel writes no more than that.
    let code =
        unsafe { libc::getsockopt(socket.as_raw_fd(), libc::IPPROTO_TCP, libc::TCP_INFO, info.as_mut_ptr().cast(), &mut len) };
    let silent = u32::from_ne_bytes([info[56], info[57], info[58], info[59]]);
    code == 0 && len >= 60 && silent > 20_000 && (info[2] >= 6 || info[3] >= 4)
}

/// Windows gives up by itself after five retransmissions, about 20 seconds.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn gone(_socket: &TcpStream) -> bool {
    false
}

/// Half-close and wait for the printer to do the same: closing at once can discard data that is
/// still on its way.
async fn close(mut socket: TcpStream) {
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, async {
        let _ = socket.shutdown().await;
        let mut sink = [0u8; 256];
        while matches!(socket.read(&mut sink).await, Ok(n) if n > 0) {}
    })
    .await;
}

fn render(mut document: Document, plan: &Plan, tx: &mpsc::Sender<Result<Chunk>>) -> Result<()> {
    let sheet = Sheet::new(plan.paper, dpi(plan.quality));
    let screen = Screen::new(sheet.dpi, plan.darkness, plan.levels);
    let copies = plan.copies.max(1);
    // Send the whole set again, so that copies come out sorted; rendering is far faster than
    // printing. The printer could repeat a single page by itself, but then nothing would stop it.
    let total = plan.pages.len() as u32 * u32::from(copies);

    let mut bytes = hbp::page_setup(plan.paper, plan.quality, 1);
    let mut scratch = Vec::new();
    let mut gray = Vec::new();
    let mut bits = vec![0u8; sheet.stride * hbp::LINES_PER_BAND];
    for nth in 0..total {
        let page = plan.pages[nth as usize % plan.pages.len()];
        let mut source: Box<dyn Strips> = if page == 0 {
            Box::new(Blank)
        } else {
            let mut layout = Layout::new(&document, page, &sheet, plan.placement)?;
            if plan.turned && !matches!(plan.placement, Placement::Fit) {
                layout.meet_the_front(&sheet);
            }
            strips(&mut document, page, layout, sheet.width, true)
        };
        bytes.extend_from_slice(hbp::PAGE_START);
        let mut top = 0;
        while top < sheet.height {
            let lines = source.preferred_lines().min(sheet.height - top);
            debug_assert!(source.preferred_lines().is_multiple_of(hbp::LINES_PER_BAND));
            gray.resize(lines * sheet.width, 255);
            if plan.turned {
                // The last lines first, each from its end.
                source.render(sheet.height - top - lines, &mut gray);
                gray.reverse();
            } else {
                source.render(top, &mut gray);
            }
            for (b, band) in gray.chunks(sheet.width * hbp::LINES_PER_BAND).enumerate() {
                let rows = band.len() / sheet.width;
                let y = top + b * hbp::LINES_PER_BAND;
                for (i, (line, out)) in band.chunks_exact(sheet.width).zip(bits.chunks_exact_mut(sheet.stride)).enumerate() {
                    screen.line(line, y + i, out);
                }
                hbp::encode_band(&bits[..rows * sheet.stride], sheet.stride, &mut bytes, &mut scratch);
            }
            top += lines;
            let page_open = top < sheet.height;
            if !page_open {
                bytes.extend_from_slice(hbp::PAGE_END);
            }
            let done = (nth as f32 + top as f32 / sheet.height as f32) / total as f32;
            let chunk = Chunk { bytes: std::mem::take(&mut bytes), page: nth + 1, pages: total, done, page_open };
            if tx.blocking_send(Ok(chunk)).is_err() {
                // Cancelled or connection lost; the sender knows why.
                return Ok(());
            }
        }
    }
    Ok(())
}
