//! The flatbed behind TCP 54921.
use crate::{lock, ScanFault, ScanRecords, Shared};
use jpeg_encoder::{Encoder, ImageBuffer, JpegColorType};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub async fn serve(mut socket: TcpStream, shared: Arc<Shared>) -> std::io::Result<()> {
    let nth = shared.scan_connections.fetch_add(1, Ordering::Relaxed);
    let o = shared.get();
    match o.scan_fault {
        ScanFault::Refuse(n) if nth < n => return Ok(()),
        ScanFault::Busy => return socket.write_all(b"-NG 401\r\n").await,
        ScanFault::Silent => std::future::pending().await,
        _ => {}
    }
    socket.write_all(b"+OK 200\r\n").await?;
    loop {
        let Some(command) = read_command(&mut socket).await? else { return Ok(()) };
        lock(&shared.scan_commands).push(command.clone());
        let field = |key: &str| command.lines().find_map(|l| l.strip_prefix(key).map(str::to_owned));
        let numbers = |s: String| s.split(',').filter_map(|v| v.parse::<u32>().ok()).collect::<Vec<_>>();
        let dpi = field("R=").map(numbers).and_then(|r| r.first().copied()).unwrap_or(100);
        let grey = field("M=").is_some_and(|m| m != "CGRAY");
        match command.chars().next() {
            Some('S') => socket.write_all(&[0x80]).await?,
            Some('I') => {
                let (x, y) = match shared.get().optical {
                    (0, 0) if dpi > 600 => return Ok(()),
                    (0, 0) => (dpi, dpi),
                    (x, y) => (dpi.min(x), dpi.min(y)),
                };
                // Byte for byte what a DCP-1610W (firmware Y2302031002) answers.
                let text = format!("{x},{y},2,209,{},291,{},\0", 4960 * x / 600, 6874 * y / 600);
                let status: &[u8] = if shared.get().info_status { &[0] } else { &[] };
                let len = (text.len() as u16).to_le_bytes();
                socket.write_all(&[status, &len, text.as_bytes()].concat()).await?;
            }
            Some('X') => {
                let Some(&[x0, y0, x1, y1]) = field("A=").map(numbers).as_deref() else {
                    return socket.write_all(&[0xE3]).await;
                };
                let page =
                    Page { width: (x1 - x0) as u16, height: (y1 - y0) as u16, dpi: dpi as f32, grey, glass: shared.get().glass };
                return send_page(&mut socket, &shared, page).await;
            }
            _ => return Ok(()),
        }
    }
}

/// `ESC <text> 0x80`, returned as text.
async fn read_command(socket: &mut TcpStream) -> std::io::Result<Option<String>> {
    let mut out = Vec::new();
    loop {
        match socket.read_u8().await {
            Err(_) => return Ok(None),
            Ok(0x80) => return Ok(Some(String::from_utf8_lossy(&out).into_owned())),
            Ok(b'R') if out.is_empty() => return Ok(None), // ESC R: cancel, has no terminator
            Ok(0x1B) => out.clear(),
            Ok(b) => out.push(b),
        }
    }
}

/// A letter-like test page with an asymmetric mark, computed on the fly.
#[derive(Clone, Copy)]
struct Page {
    width: u16,
    height: u16,
    dpi: f32,
    grey: bool,
    glass: u8,
}

impl Page {
    fn pixel(&self, x: u16, y: u16) -> [u8; 3] {
        let (mx, my) = (f32::from(x) / self.dpi * 25.4, f32::from(y) / self.dpi * 25.4);
        let down = 30.0 * f32::from(self.glass);
        if (15.0..45.0).contains(&mx) && (15.0 + down..25.0 + down).contains(&my) {
            return [200, 40, 30]; // red bar, top left
        }
        let row = (my / 6.0) as u32;
        let in_line = my % 6.0 < 3.0 && (6..40).contains(&row) && (20.0..190.0).contains(&mx);
        let word = (mx * 3.1 + row as f32 * 17.0) % 11.0 < 8.5;
        if in_line && word && (mx * 9.0).sin() * (my * 7.0).cos() > -0.2 {
            [35, 35, 38]
        } else {
            [236, 234, 228]
        }
    }
    fn row(&self, y: u16) -> Vec<[u8; 3]> {
        (0..self.width).map(|x| self.pixel(x, y)).collect()
    }
}

fn luma([r, g, b]: [u8; 3]) -> u8 {
    ((u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000) as u8
}

impl ImageBuffer for Page {
    fn get_jpeg_color_type(&self) -> JpegColorType {
        if self.grey {
            JpegColorType::Luma
        } else {
            JpegColorType::Ycbcr
        }
    }
    fn width(&self) -> u16 {
        self.width
    }
    fn height(&self) -> u16 {
        self.height
    }
    fn fill_buffers(&self, y: u16, buffers: &mut [Vec<u8>; 4]) {
        for px in self.row(y) {
            if self.grey {
                buffers[0].push(luma(px));
            } else {
                let (y, cb, cr) = jpeg_encoder::rgb_to_ycbcr(px[0], px[1], px[2]);
                buffers[0].push(y);
                buffers[1].push(cb);
                buffers[2].push(cr);
            }
        }
    }
}

async fn send_page(socket: &mut TcpStream, shared: &Shared, page: Page) -> std::io::Result<()> {
    let o = shared.get();
    if o.scan_fault == ScanFault::GreyUnreadable && page.grey {
        socket.write_all(&[0x31, 0x99, 0x99, 1, 2, 3]).await?;
        return Ok(());
    }
    // (type byte, payload) of every record
    let records: Vec<(u8, Vec<u8>)> = match o.records {
        ScanRecords::JpegLong | ScanRecords::JpegShort => {
            let encode = move || {
                let mut jpeg = Vec::new();
                Encoder::new(&mut jpeg, 75).encode_image(page).expect("encode");
                jpeg
            };
            let mut jpeg = tokio::task::spawn_blocking(encode).await.expect("encode");
            if o.scan_fault == ScanFault::NoEndMarker {
                jpeg.truncate(jpeg.len() - 2);
            }
            jpeg.chunks(8000).map(|c| (0x64, c.to_vec())).collect()
        }
        raw => {
            let pack = |line: Vec<u8>| if raw == ScanRecords::PackedLines { pack_bits(&line) } else { line };
            let flag = if raw == ScanRecords::PackedLines { 2 } else { 0 };
            (0..page.height)
                .flat_map(|y| {
                    let row = page.row(y);
                    if page.grey {
                        vec![(0x40 | flag, pack(row.iter().map(|p| luma(*p)).collect()))]
                    } else {
                        (0..3u8).map(|c| ((0x44 + c * 4) | flag, pack(row.iter().map(|p| p[usize::from(c)]).collect()))).collect()
                    }
                })
                .collect()
        }
    };
    let pause = o.scan_time / records.len().max(1) as u32;
    let (mut owed, half) = (std::time::Duration::ZERO, records.len() / 2);
    for (i, (kind, data)) in records.iter().enumerate() {
        if i == half {
            match o.scan_fault {
                ScanFault::DisconnectMidway => return Ok(()),
                ScanFault::GarbageRecord => return socket.write_all(&[0x07, 0x55, 0xAA, 1, 2, 3, 4, 5]).await,
                _ => {}
            }
        }
        let mut out = vec![*kind];
        if o.records == ScanRecords::JpegLong {
            out.extend([7, 0, 1, 0, 0x84, 0, 0, 0, 0]);
        }
        out.extend((data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        socket.write_all(&out).await?;
        owed += pause;
        if owed.as_millis() >= 10 {
            tokio::time::sleep(std::mem::take(&mut owed)).await;
        }
    }
    socket.write_all(&[0x82, 7, 0, 1, 0, 0x84, 0, 0, 0, 0]).await?;
    socket.write_all(&[0x80]).await?;
    // The machine leaves closing to the client.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), socket.read_u8()).await;
    Ok(())
}

fn pack_bits(line: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(&first) = rest.first() {
        let run = rest.iter().take(128).take_while(|b| **b == first).count();
        if run >= 2 {
            out.extend([(1 - run as i32) as i8 as u8, first]);
            rest = &rest[run..];
        } else {
            let n = rest.windows(2).take(127).take_while(|w| w[0] != w[1]).count().max(1);
            out.push(n as u8 - 1);
            out.extend_from_slice(&rest[..n]);
            rest = &rest[n..];
        }
    }
    out
}
