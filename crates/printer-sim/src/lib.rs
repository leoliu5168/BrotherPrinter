//! A fake DCP-1610W on real sockets: SNMP agent, raw print port, 54921 scanner and web page,
//! with switchable machine states and network faults.
//!
//! ```no_run
//! # async fn f() {
//! let sim = printer_sim::Sim::start(printer_sim::Options::default()).await;
//! sim.set(|o| o.condition = printer_sim::Condition::NoPaper);
//! println!("print to {}:{}", sim.ip, sim.raw);
//! # }
//! ```
mod scanner;
mod snmp;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::task::JoinHandle;
use tokio_util::sync::{CancellationToken, DropGuard};

pub const SERIAL: &str = "E73999A1N000042";
pub const MAC: [u8; 6] = [0x30, 0x05, 0x5C, 0x12, 0x34, 0x56];
pub const SSID: &str = "Home-2.4G";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    Ready,
    /// Answers slowly until something connects to a TCP port, then takes `wake_time`.
    DeepSleep,
    Printing,
    NoPaper,
    PaperJam,
    CoverOpen,
    LowToner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanRecords {
    /// `64 07 00 <7 bytes> <len16> data`
    JpegLong,
    /// `64 <len16> data`
    JpegShort,
    /// One uncompressed line per record, `40/44/48/4C <len16> data`
    RawLines,
    /// The same, PackBits: type | 2
    PackedLines,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanFault {
    None,
    Busy,
    /// Refuses this many connections first.
    Refuse(u32),
    GarbageRecord,
    DisconnectMidway,
    /// Grey modes answer with something unreadable, colour works.
    GreyUnreadable,
    /// The JPEG stops without an end marker.
    NoEndMarker,
    Silent,
}

#[derive(Debug, Clone)]
pub struct Options {
    pub ip: IpAddr,
    /// 0 picks a free port.
    pub ports: [u16; 4],
    pub condition: Condition,
    pub serial: String,
    pub wake_time: Duration,
    /// Every n-th SNMP request gets no answer; 0 = none.
    pub snmp_drop_every: u32,
    pub snmp_delay: Duration,
    pub snmp_v1_only: bool,
    pub snmp_off: bool,
    pub reports_percent: bool,
    pub records: ScanRecords,
    pub scan_fault: ScanFault,
    /// Highest resolution across and down; (0, 0) hangs up when asked for more than 600.
    pub optical: (u32, u32),
    /// The reply to `ESC I` begins with a status byte, as on the real machine. Older ones have none.
    pub info_status: bool,
    /// Time for a whole page.
    pub scan_time: Duration,
    /// Accept print data and then stop reading.
    pub stall_print: bool,
    /// Which original lies on the glass; each number is another one.
    pub glass: u8,
    /// Time for a page to come out. Zero: at once. Data is taken in as fast as it comes, as by
    /// the real machine, which has memory for dozens of pages.
    pub page_time: Duration,
    /// The page counter only moves when this is set, as nobody promises that it does.
    pub counts: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            ip: Ipv4Addr::LOCALHOST.into(),
            ports: [0; 4],
            condition: Condition::Ready,
            serial: SERIAL.into(),
            wake_time: Duration::from_millis(300),
            snmp_drop_every: 0,
            snmp_delay: Duration::ZERO,
            snmp_v1_only: false,
            snmp_off: false,
            reports_percent: true,
            records: ScanRecords::JpegLong,
            scan_fault: ScanFault::None,
            optical: (600, 600),
            info_status: true,
            scan_time: Duration::from_millis(100),
            stall_print: false,
            glass: 0,
            page_time: Duration::ZERO,
            counts: true,
        }
    }
}

pub(crate) struct Shared {
    pub options: Mutex<Options>,
    pub started: Instant,
    pub jobs: Mutex<Vec<Vec<u8>>>,
    /// Text of every scanner command, in order.
    pub scan_commands: Mutex<Vec<String>>,
    pub snmp_requests: AtomicU32,
    pub scan_connections: AtomicU32,
    pub raw_connections: AtomicU32,
    /// Pages that came out, pages in memory, and the most there ever were.
    pub printed: AtomicU32,
    pub held: AtomicU32,
    pub most_held: AtomicU32,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    pub fn get(&self) -> Options {
        lock(&self.options).clone()
    }

    /// Any TCP connection wakes the machine.
    async fn touch(&self) {
        let o = self.get();
        if o.condition == Condition::DeepSleep {
            tokio::time::sleep(o.wake_time).await;
            lock(&self.options).condition = Condition::Ready;
        }
    }
}

/// Stops when dropped.
pub struct Sim {
    pub ip: IpAddr,
    pub snmp: u16,
    pub raw: u16,
    pub scan: u16,
    pub http: u16,
    shared: Arc<Shared>,
    /// They own the listening sockets.
    servers: Vec<JoinHandle<()>>,
    stop: DropGuard,
}

impl Sim {
    pub async fn start(options: Options) -> Self {
        let ip = options.ip;
        let [snmp, raw, scan, http] = options.ports;
        let udp = UdpSocket::bind((ip, snmp)).await.expect("bind snmp");
        let raw = TcpListener::bind((ip, raw)).await.expect("bind raw");
        let scan = TcpListener::bind((ip, scan)).await.expect("bind scan");
        let http = TcpListener::bind((ip, http)).await.expect("bind http");
        let shared = Arc::new(Shared {
            options: Mutex::new(options),
            started: Instant::now(),
            jobs: Mutex::default(),
            scan_commands: Mutex::default(),
            snmp_requests: AtomicU32::new(0),
            scan_connections: AtomicU32::new(0),
            raw_connections: AtomicU32::new(0),
            printed: AtomicU32::new(0),
            held: AtomicU32::new(0),
            most_held: AtomicU32::new(0),
        });
        let stop = CancellationToken::new();
        let port = |a: std::io::Result<SocketAddr>| a.expect("local address").port();
        let mut sim = Self {
            ip,
            snmp: port(udp.local_addr()),
            raw: port(raw.local_addr()),
            scan: port(scan.local_addr()),
            http: port(http.local_addr()),
            shared: shared.clone(),
            servers: Vec::new(),
            stop: stop.clone().drop_guard(),
        };
        let snmp = stop.clone().run_until_cancelled_owned(snmp::serve(udp, shared.clone()));
        sim.servers = vec![
            tokio::spawn(async move {
                snmp.await;
            }),
            serve(raw, &stop, &shared, |s, shared| async move { print(s, shared).await }),
            serve(scan, &stop, &shared, |s, shared| async move {
                shared.touch().await;
                scanner::serve(s, shared).await
            }),
            serve(http, &stop, &shared, |s, _| async move { web(s).await }),
            tokio::spawn({
                let work = stop.clone().run_until_cancelled_owned(paper(shared.clone()));
                async move {
                    work.await;
                }
            }),
        ];
        sim
    }

    /// Switch the machine off and wait until its ports are closed. After a mere drop the system
    /// goes on accepting connections until the servers have had their turn.
    pub async fn stop(self) {
        drop(self.stop);
        for server in self.servers {
            let _ = server.await;
        }
    }

    /// Change the machine while it runs.
    pub fn set(&self, change: impl FnOnce(&mut Options)) {
        change(&mut lock(&self.shared.options));
    }
    pub fn condition(&self) -> Condition {
        self.shared.get().condition
    }
    /// Bytes of each finished connection to the print port; empty connections are not listed.
    pub fn jobs(&self) -> Vec<Vec<u8>> {
        lock(&self.shared.jobs).clone()
    }
    pub fn scan_commands(&self) -> Vec<String> {
        lock(&self.shared.scan_commands).clone()
    }
    pub fn snmp_requests(&self) -> u32 {
        self.shared.snmp_requests.load(Ordering::Relaxed)
    }
    /// Pages that came out of the machine.
    pub fn printed(&self) -> u32 {
        self.shared.printed.load(Ordering::Relaxed)
    }
    /// Pages that waited in its memory at the worst moment.
    pub fn most_held(&self) -> u32 {
        self.shared.most_held.load(Ordering::Relaxed)
    }
    pub fn raw_connections(&self) -> u32 {
        self.shared.raw_connections.load(Ordering::Relaxed)
    }
}

fn serve<F, Fut>(listener: TcpListener, stop: &CancellationToken, shared: &Arc<Shared>, handle: F) -> JoinHandle<()>
where
    F: Fn(TcpStream, Arc<Shared>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = std::io::Result<()>> + Send + 'static,
{
    let (stop, shared) = (stop.clone(), shared.clone());
    tokio::spawn(async move {
        loop {
            let socket = tokio::select! {
                accepted = listener.accept() => match accepted { Ok((s, _)) => s, Err(_) => continue },
                _ = stop.cancelled() => return,
            };
            let work = handle(socket, shared.clone());
            tokio::spawn(stop.clone().run_until_cancelled_owned(async move {
                let _ = work.await;
            }));
        }
    })
}

const PAGE_END: &[u8] = b"1030M\x0c";

/// Puts out what is in memory, page by page.
async fn paper(shared: Arc<Shared>) {
    loop {
        let o = shared.get();
        let stuck = matches!(o.condition, Condition::NoPaper | Condition::PaperJam | Condition::CoverOpen);
        if stuck || shared.held.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
            continue;
        }
        tokio::time::sleep(o.page_time).await;
        shared.printed.fetch_add(1, Ordering::Relaxed);
        shared.held.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn print(mut socket: TcpStream, shared: Arc<Shared>) -> std::io::Result<()> {
    shared.raw_connections.fetch_add(1, Ordering::Relaxed);
    shared.touch().await;
    let mut job = Vec::new();
    let mut buf = vec![0; 16 << 10];
    loop {
        let o = shared.get();
        if o.stall_print || matches!(o.condition, Condition::NoPaper | Condition::PaperJam | Condition::CoverOpen) {
            tokio::time::sleep(Duration::from_millis(20)).await;
            continue;
        }
        match socket.read(&mut buf).await {
            Ok(n) if n > 0 => {
                let from = job.len().saturating_sub(PAGE_END.len() - 1);
                job.extend_from_slice(&buf[..n]);
                let pages = job[from..].windows(PAGE_END.len()).filter(|w| *w == PAGE_END).count() as u32;
                if o.page_time.is_zero() {
                    shared.printed.fetch_add(pages, Ordering::Relaxed);
                } else {
                    let held = shared.held.fetch_add(pages, Ordering::Relaxed) + pages;
                    shared.most_held.fetch_max(held, Ordering::Relaxed);
                }
            }
            _ => break,
        }
    }
    if !job.is_empty() {
        lock(&shared.jobs).push(job);
    }
    Ok(())
}

async fn web(mut socket: TcpStream) -> std::io::Result<()> {
    let mut buf = [0; 1024];
    let n = socket.read(&mut buf).await?;
    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
    let (status, body) = if request.starts_with("GET /general/information.html") {
        (
            "200 OK",
            format!("<html><dl><dt>Model&#32;Name</dt><dd>Brother DCP-1610W series</dd><dt>SSID</dt><dd>{SSID}</dd></dl></html>"),
        )
    } else if request.starts_with("GET / ") {
        ("200 OK", "<html><title>Brother DCP-1610W series</title></html>".into())
    } else {
        ("404 Not Found", String::new())
    };
    let head =
        format!("HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    socket.write_all((head + &body).as_bytes()).await?;
    socket.shutdown().await
}
