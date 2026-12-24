//! Render on one thread, send from another, with a small bounded queue in between: the first
//! strip is on its way to the printer a few milliseconds after the job starts, and memory does
//! not depend on the number of pages.
use crate::document::{strips, Document, Layout, Placement, Sheet};
use crate::halftone::{Levels, Screen};
use crate::hbp;
use bp_types::*;
use std::net::SocketAddr;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// How long a cancelled job may take to end the page properly.
const CANCEL_BUDGET: Duration = Duration::from_millis(200);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(3);
const QUEUED_CHUNKS: usize = 4;

pub struct Plan {
    pub paper: PaperSize,
    pub quality: PrintQuality,
    pub copies: u16,
    /// 1-based, in print order.
    pub pages: Vec<u32>,
    pub placement: Placement,
    pub darkness: i8,
    pub levels: Levels,
}

struct Chunk {
    bytes: Vec<u8>,
    page: u32,
    pages: u32,
    done: f32,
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
    ctx.report(JobPhase::Connecting, None, None, None);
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
    let mut socket = tokio::select! {
        socket = connect(target) => socket?,
        _ = ctx.cancel.cancelled() => return Err(AppError::cancelled()),
    };

    send(&mut socket, &hbp::job_start(&title), ctx).await?;
    let mut next = Some(Ok(first));
    while let Some(chunk) = next {
        let result = match chunk {
            Ok(chunk) => {
                ctx.report(JobPhase::Sending, Some(chunk.done), Some(chunk.page), Some(chunk.pages));
                send(&mut socket, &chunk.bytes, ctx).await
            }
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            drop(rx);
            if e.code != ErrorCode::ConnectionLost {
                end_early(&mut socket, &title).await;
            }
            return Err(e);
        }
        next = tokio::select! {
            chunk = rx.recv() => chunk,
            _ = ctx.cancel.cancelled() => Some(Err(AppError::cancelled())),
        };
    }
    send(&mut socket, &hbp::job_end(&title), ctx).await?;
    close(socket).await;
    ctx.report(JobPhase::Sending, Some(1.0), None, None);
    Ok(())
}

async fn connect(target: SocketAddr) -> Result<TcpStream> {
    let socket = match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(target)).await {
        Err(_) => return Err(AppError::new(ErrorCode::Timeout, format!("{target} did not accept the connection"))),
        Ok(Err(e)) => return Err(AppError::new(ErrorCode::Unreachable, format!("{target}: {e}"))),
        Ok(Ok(socket)) => socket,
    };
    let _ = socket.set_nodelay(true);
    // Out of paper, the printer stops reading for as long as it takes someone to refill it. That
    // is fine; a printer that is gone is not. Keep-alive tells the two apart.
    let alive = socket2::TcpKeepalive::new().with_time(Duration::from_secs(15)).with_interval(Duration::from_secs(5));
    let _ = socket2::SockRef::from(&socket).set_tcp_keepalive(&alive);
    Ok(socket)
}

fn lost(e: std::io::Error) -> AppError {
    AppError::new(ErrorCode::ConnectionLost, e.to_string())
}

/// All or an error. After a cancel the current chunk is still completed if that is quick, so
/// that the printer is not left in the middle of an escape sequence.
async fn send(socket: &mut TcpStream, bytes: &[u8], ctx: &JobCtx) -> Result<()> {
    let mut sent = 0;
    while sent < bytes.len() {
        tokio::select! {
            n = socket.write(&bytes[sent..]) => match n.map_err(lost)? {
                0 => return Err(AppError::new(ErrorCode::ConnectionLost, "the printer closed the connection")),
                n => sent += n,
            },
            _ = ctx.cancel.cancelled() => {
                let rest = socket.write_all(&bytes[sent..]);
                return Err(match tokio::time::timeout(CANCEL_BUDGET / 2, rest).await {
                    Ok(Ok(())) => AppError::cancelled(),
                    // Cannot be ended cleanly; closing the socket is all that is left.
                    _ => AppError::new(ErrorCode::Cancelled, "cut"),
                });
            }
        }
    }
    Ok(())
}

/// Chunks end on band boundaries, so the page can be closed right here.
async fn end_early(socket: &mut TcpStream, title: &str) {
    let mut tail = hbp::PAGE_END.to_vec();
    tail.extend_from_slice(b"\x1bE");
    tail.extend_from_slice(&hbp::job_end(title));
    let _ = tokio::time::timeout(CANCEL_BUDGET / 2, async {
        let _ = socket.write_all(&tail).await;
        let _ = socket.shutdown().await;
    })
    .await;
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
    // One page: let the printer repeat it. Several: send the whole set again, so that copies
    // come out sorted; rendering is far faster than printing.
    let (repeat, sets) = if plan.pages.len() == 1 { (copies, 1) } else { (1, copies) };
    let total = plan.pages.len() as u32 * u32::from(sets);

    let mut bytes = hbp::page_setup(plan.paper, plan.quality, repeat);
    let mut scratch = Vec::new();
    let mut gray = Vec::new();
    let mut bits = vec![0u8; sheet.stride * hbp::LINES_PER_BAND];
    for nth in 0..total {
        let page = plan.pages[nth as usize % plan.pages.len()];
        let layout = Layout::new(&document, page, &sheet, plan.placement)?;
        let mut source = strips(&mut document, page, layout, sheet.width, true);
        bytes.extend_from_slice(hbp::PAGE_START);
        let mut top = 0;
        while top < sheet.height {
            let lines = source.preferred_lines().min(sheet.height - top);
            debug_assert!(source.preferred_lines().is_multiple_of(hbp::LINES_PER_BAND));
            gray.resize(lines * sheet.width, 255);
            source.render(top, &mut gray);
            for (b, band) in gray.chunks(sheet.width * hbp::LINES_PER_BAND).enumerate() {
                let rows = band.len() / sheet.width;
                let y = top + b * hbp::LINES_PER_BAND;
                for (i, (line, out)) in band.chunks_exact(sheet.width).zip(bits.chunks_exact_mut(sheet.stride)).enumerate() {
                    screen.line(line, y + i, out);
                }
                hbp::encode_band(&bits[..rows * sheet.stride], sheet.stride, &mut bytes, &mut scratch);
            }
            top += lines;
            if top >= sheet.height {
                bytes.extend_from_slice(hbp::PAGE_END);
            }
            let done = (nth as f32 + top as f32 / sheet.height as f32) / total as f32;
            let chunk = Chunk { bytes: std::mem::take(&mut bytes), page: nth + 1, pages: total, done };
            if tx.blocking_send(Ok(chunk)).is_err() {
                // Cancelled or connection lost; the sender knows why.
                return Ok(());
            }
        }
    }
    Ok(())
}
