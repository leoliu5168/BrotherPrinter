//! Troubleshooting on the network side, and the technical report.
use crate::snmp::{self, Value};
use crate::status::{fetch, tcp_open};
use crate::{discover, Ports};
use bp_types::*;
use std::fmt::Write;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

struct Out {
    tx: mpsc::Sender<CheckResult>,
    started: Instant,
}

impl Out {
    async fn begin(&self, id: CheckId) {
        self.send(id, CheckOutcome::Running, None, None).await;
    }
    async fn send(&self, id: CheckId, outcome: CheckOutcome, detail: Option<String>, fix: Option<FixId>) {
        let elapsed_ms = self.started.elapsed().as_millis() as u32;
        let _ = self.tx.send(CheckResult { id, outcome, detail, fix, elapsed_ms }).await;
    }
}

/// Uses the real netmask. None when no interface information is available.
pub fn same_subnet(printer: IpAddr) -> Option<bool> {
    let IpAddr::V4(printer) = printer else { return None };
    let mut seen = false;
    for i in if_addrs::get_if_addrs().ok()? {
        if let if_addrs::IfAddr::V4(v4) = i.addr {
            if v4.ip.is_loopback() && !printer.is_loopback() {
                continue;
            }
            seen = true;
            let mask = u32::from(v4.netmask);
            if mask != 0 && u32::from(v4.ip) & mask == u32::from(printer) & mask {
                return Some(true);
            }
        }
    }
    seen.then_some(false)
}

pub async fn run(
    saved: Option<Printer>,
    host_ip: Option<IpAddr>,
    ports: Ports,
    tx: mpsc::Sender<CheckResult>,
    cancel: CancellationToken,
) {
    tokio::select! {
        _ = checks(saved, host_ip, ports, Out { tx, started: Instant::now() }) => {}
        _ = cancel.cancelled() => {}
    }
}

async fn checks(saved: Option<Printer>, host_ip: Option<IpAddr>, ports: Ports, out: Out) {
    use CheckId::*;
    use CheckOutcome::*;
    out.begin(HostNetwork).await;
    match host_ip.filter(|ip| !matches!(ip, IpAddr::V4(v4) if v4.is_link_local() || v4.is_unspecified())) {
        Some(ip) => out.send(HostNetwork, Pass, Some(ip.to_string()), None).await,
        None => out.send(HostNetwork, Fail, None, Some(FixId::OpenWifiSettings)).await,
    }
    let Some(printer) = saved else {
        for id in [SameSubnet, PrinterReachable, AddressChanged, DeviceState, PrintPort, ScanPort] {
            out.send(id, Skipped, None, None).await;
        }
        return;
    };
    let ip = printer.ip;
    for id in [SameSubnet, PrinterReachable, AddressChanged, DeviceState, PrintPort, ScanPort] {
        out.begin(id).await;
    }

    let short = Duration::from_millis(2500);
    let started = Instant::now();
    let (status, raw, scan) = tokio::join!(fetch(ip, ports), tcp_open(ip, ports.raw, short), scan_port(ip, ports.scan, short));
    let reachable = status.latency_ms.is_some() || raw || scan != ScanPortState::Closed;

    match same_subnet(ip) {
        Some(true) => out.send(SameSubnet, Pass, host_ip.map(|h| format!("{h} / {ip}")), None).await,
        // A routed network is unusual but fine as long as the machine answers.
        Some(false) if reachable => out.send(SameSubnet, Pass, host_ip.map(|h| format!("{h} / {ip}")), None).await,
        Some(false) => {
            let detail = host_ip.map(|h| format!("{h} / {ip}"));
            out.send(SameSubnet, Fail, detail, Some(FixId::OpenWifiSettings)).await;
        }
        None => out.send(SameSubnet, Skipped, None, None).await,
    }

    if reachable {
        let ms = status.latency_ms.unwrap_or(started.elapsed().as_millis() as u32);
        let outcome = if ms > 1500 { Warn } else { Pass };
        out.send(PrinterReachable, outcome, Some(format!("{ip}, {ms} ms")), None).await;
        // Is it still the same machine that lives there?
        let now = discover::probe(ip, ports).await.ok();
        match now {
            Some(p) if p.id != printer.id && p.serial.is_some() && printer.serial.is_some() => {
                out.send(AddressChanged, Fail, Some(format!("{ip} = {}", p.name)), Some(FixId::Rediscover)).await;
            }
            _ => out.send(AddressChanged, Pass, Some(ip.to_string()), None).await,
        }
    } else {
        out.send(PrinterReachable, Fail, Some(ip.to_string()), Some(FixId::Rediscover)).await;
        // Look for it elsewhere: DHCP hands out new addresses after a router restart.
        let stop = CancellationToken::new();
        let _guard = stop.clone().drop_guard();
        let mut found = discover::run(ports, discover::Plan::for_this_host(ports), stop);
        let mut moved = None;
        while let Some(event) = found.recv().await {
            if let DiscoveryEvent::Found { printer: p } = event {
                if p.id == printer.id && p.ip != ip {
                    moved = Some(p.ip);
                    break;
                }
            }
        }
        match moved {
            Some(new) => out.send(AddressChanged, Fail, Some(format!("{ip} \u{2192} {new}")), Some(FixId::Rediscover)).await,
            None => out.send(AddressChanged, Skipped, None, None).await,
        }
    }

    let text = status.panel_text.clone();
    match status.state {
        _ if !reachable => out.send(DeviceState, Skipped, None, None).await,
        bp_types::DeviceState::Sleeping => out.send(DeviceState, Pass, text, Some(FixId::WakePrinter)).await,
        bp_types::DeviceState::Attention => out.send(DeviceState, Fail, text, None).await,
        _ if status.alerts.iter().any(|a| a.severity != Severity::Info) => out.send(DeviceState, Warn, text, None).await,
        _ => out.send(DeviceState, Pass, text, None).await,
    }

    let closed = |open: bool, port: u16| match (reachable, open) {
        (_, true) => (Pass, Some(port.to_string()), None),
        (true, false) => (Fail, Some(port.to_string()), Some(FixId::WakePrinter)),
        (false, false) => (Skipped, None, None),
    };
    let (outcome, detail, fix) = closed(raw, ports.raw);
    out.send(PrintPort, outcome, detail, fix).await;
    let (mut outcome, detail, mut fix) = closed(scan != ScanPortState::Closed, ports.scan);
    if scan == ScanPortState::Busy {
        (outcome, fix) = (Warn, None);
    }
    out.send(ScanPort, outcome, detail, fix).await;
}

#[derive(PartialEq, Clone, Copy)]
enum ScanPortState {
    Closed,
    Busy,
    Free,
}

async fn scan_port(ip: IpAddr, port: u16, patience: Duration) -> ScanPortState {
    let ask = async {
        let mut socket = TcpStream::connect((ip, port)).await.ok()?;
        let mut head = [0u8; 3];
        // Connected is good enough; the greeting only tells free from busy.
        let greeted = tokio::time::timeout(Duration::from_millis(1200), socket.read_exact(&mut head)).await;
        Some(if matches!(greeted, Ok(Ok(_))) && &head == b"-NG" { ScanPortState::Busy } else { ScanPortState::Free })
    };
    tokio::time::timeout(patience, ask).await.ok().flatten().unwrap_or(ScanPortState::Closed)
}

// -------------------------------------------------------------------- Wi-Fi ---

/// dot11DesiredSSID; the index is the interface.
const DOT11_SSID: &str = "1.2.840.10036.1.1.1.9";

/// What the printer says about its own Wi-Fi. Nothing is inferred.
pub async fn printer_wifi(ip: IpAddr, ports: Ports) -> WifiLink {
    let by_snmp = async {
        let socket = snmp::socket_for(ip).await.ok()?;
        let root = snmp::oid(DOT11_SSID);
        let (name, value) = snmp::get_next(&socket, SocketAddr::new(ip, ports.snmp), &root).await?;
        if name.starts_with(&root) {
            value.text()
        } else {
            None
        }
    };
    let by_web = async {
        for page in ["/general/information.html?kind=item", "/general/information.html", "/net/net/net.html"] {
            if let Some(ssid) = http_get(ip, ports.http, page).await.as_deref().and_then(ssid_in_html) {
                return Some(ssid);
            }
        }
        None
    };
    let (a, b) = tokio::join!(by_snmp, tokio::time::timeout(Duration::from_secs(4), by_web));
    let ssid = a.or(b.ok().flatten());
    // This model's radio only does 2.4 GHz, so the band is a fact and not a guess.
    let band = ssid.is_some().then(|| "2.4 GHz".to_string());
    WifiLink { ssid, signal: None, band, ip: Some(ip) }
}

async fn http_get(ip: IpAddr, port: u16, path: &str) -> Option<String> {
    let run = async {
        let mut socket = TcpStream::connect((ip, port)).await.ok()?;
        let request = format!("GET {path} HTTP/1.1\r\nHost: {ip}\r\nConnection: close\r\n\r\n");
        socket.write_all(request.as_bytes()).await.ok()?;
        let mut body = Vec::new();
        socket.take(128 << 10).read_to_end(&mut body).await.ok()?;
        let text = String::from_utf8_lossy(&body).into_owned();
        (text.starts_with("HTTP/1.1 200") || text.starts_with("HTTP/1.0 200")).then_some(text)
    };
    tokio::time::timeout(Duration::from_millis(2500), run).await.ok().flatten()
}

/// The table cell after a cell that reads "SSID".
fn ssid_in_html(html: &str) -> Option<String> {
    let mut cells = html.split('<').filter_map(|t| t.split_once('>')).map(|(_, text)| text.trim()).filter(|t| !t.is_empty());
    cells.find(|t| matches!(t.to_ascii_uppercase().as_str(), "SSID" | "SSID (NETWORK NAME)" | "SSID(NETWORK NAME)"))?;
    let value = cells.next()?;
    let value = value
        .replace("&#32;", " ")
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let value = value.trim();
    (!value.is_empty() && value.len() <= 32 && !value.starts_with('-')).then(|| value.to_string())
}

// ------------------------------------------------------------------- report ---

/// Everything needed to correct a protocol assumption later. No passwords, no full serial number.
pub async fn report(ip: IpAddr, ports: Ports, host_ssid: Option<&str>, progress: impl Fn(f32)) -> String {
    // The answers of the printer, five ports, three talks with the scanner, which take longest.
    const PARTS: f32 = 1.0 + 5.0 + 3.0 * 4.0;
    let mut done = 0.0;
    let mut step = move |parts: f32| {
        done += parts;
        progress(done / PARTS);
    };
    let mut out = String::new();
    let patience = Duration::from_millis(2500);
    let oids = [
        ("sysDescr", snmp::SYS_DESCR),
        ("deviceId", snmp::DEVICE_ID),
        ("panel", snmp::PANEL),
        ("display", snmp::DISPLAY),
        ("deviceStatus", snmp::DEVICE_STATUS),
        ("printerStatus", snmp::PRINTER_STATUS),
        ("errorBits", snmp::ERROR_BITS),
        ("maintenance", snmp::MAINTENANCE),
        ("nextCare", snmp::NEXT_CARE),
        ("counters", snmp::COUNTERS),
        ("pageCount", snmp::PAGE_COUNT),
        ("supplyMax", snmp::SUPPLY_MAX),
        ("supplyLevel", snmp::SUPPLY_LEVEL),
        ("firmware", snmp::FIRMWARE),
        ("serial", snmp::SERIAL),
    ];
    let names: Vec<&str> = oids.iter().map(|(_, o)| *o).collect();
    let _ = writeln!(out, "[snmp]");
    match snmp::get(ip, ports.snmp, &names, patience).await {
        None => out.push_str("no answer\n"),
        Some(values) => {
            for ((name, _), value) in oids.iter().zip(values) {
                let shown = match value {
                    Value::Missing => "-".into(),
                    Value::Int(v) => v.to_string(),
                    v if *name == "serial" => mask(&v.text().unwrap_or_default()),
                    Value::Bytes(b) if b.iter().all(|c| (0x20..0x7F).contains(c)) => format!("{:?}", String::from_utf8_lossy(&b)),
                    Value::Bytes(b) => hex(&b),
                };
                let _ = writeln!(out, "{name}: {shown}");
            }
        }
    }

    step(1.0);
    let _ = writeln!(out, "[ports]");
    for (name, port) in [("raw", ports.raw), ("scan", ports.scan), ("http", ports.http), ("lpr", 515), ("ipp", 631)] {
        let started = Instant::now();
        let open = tcp_open(ip, port, Duration::from_millis(1500)).await;
        let _ = writeln!(out, "{name} {port}: {} ({} ms)", if open { "open" } else { "closed" }, started.elapsed().as_millis());
        step(1.0);
    }

    let _ = writeln!(out, "[scan]");
    // The scanner dislikes quick reconnects.
    tokio::time::sleep(Duration::from_millis(800)).await;
    for (mode, dpi) in [("CGRAY", "300,300"), ("GRAY64", "300,300"), ("CGRAY", "1200,1200")] {
        out.push_str(&handshake(ip, ports.scan, mode, dpi).await);
        // Quick connections one after the other are refused.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        step(4.0);
    }

    // Find out where this firmware keeps the network name, without writing any value down.
    if let Some(ssid) = host_ssid.filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "[ssid]");
        let hits = locate(ip, ports, ssid).await;
        let _ = writeln!(out, "{}", if hits.is_empty() { "not found".into() } else { hits.join("\n") });
    }
    out
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
}

fn mask(serial: &str) -> String {
    let n = serial.chars().count();
    serial.chars().enumerate().map(|(i, c)| if i + 4 < n { '*' } else { c }).collect()
}

async fn handshake(ip: IpAddr, port: u16, mode: &str, dpi: &str) -> String {
    let run = async {
        let mut socket = TcpStream::connect((ip, port)).await.map_err(|e| e.to_string())?;
        let mut buf = [0u8; 512];
        let n = socket.read(&mut buf).await.map_err(|e| e.to_string())?;
        let greeting = String::from_utf8_lossy(&buf[..n]).trim().to_string();
        let command = [format!("\x1bI\nR={dpi}\nM={mode}\n").as_bytes(), &[0x80]].concat();
        socket.write_all(&command).await.map_err(|e| e.to_string())?;
        let n = socket.read(&mut buf).await.map_err(|e| e.to_string())?;
        Ok::<_, String>(format!("{mode} {dpi}: greeting {greeting:?}, reply {}", hex(&buf[..n])))
    };
    match tokio::time::timeout(Duration::from_secs(6), run).await {
        Ok(Ok(s)) => s + "\n",
        Ok(Err(e)) => format!("{mode} {dpi}: {e}\n"),
        Err(_) => format!("{mode} {dpi}: no answer\n"),
    }
}

async fn locate(ip: IpAddr, ports: Ports, ssid: &str) -> Vec<String> {
    let mut hits = Vec::new();
    let Ok(socket) = snmp::socket_for(ip).await else { return hits };
    let target = SocketAddr::new(ip, ports.snmp);
    for root in ["1.2.840.10036", "1.3.6.1.4.1.2435.2.4"] {
        let root = snmp::oid(root);
        let mut at = root.clone();
        let until = Instant::now() + Duration::from_secs(8);
        while Instant::now() < until {
            let Some((name, value)) = snmp::get_next(&socket, target, &at).await else { break };
            if !name.starts_with(&root) {
                break;
            }
            if value.bytes().is_some_and(|b| b.windows(ssid.len()).any(|w| w == ssid.as_bytes())) {
                hits.push(name.iter().map(u32::to_string).collect::<Vec<_>>().join("."));
            }
            at = name;
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssid_from_web_page() {
        let page = |v: &str| {
            format!("HTTP/1.1 200 OK\r\n\r\n<table><tr><td>Model</td><td>X</td></tr><tr><th>SSID</th><td> {v} </td></tr></table>")
        };
        assert_eq!(ssid_in_html(&page("Tom &amp; Co")).as_deref(), Some("Tom & Co"));
        assert_eq!(ssid_in_html(&page("---")), None);
        assert_eq!(ssid_in_html(&page(&"x".repeat(40))), None);
        assert_eq!(ssid_in_html("<b>nothing</b>"), None);
    }

    #[test]
    fn serial_is_masked() {
        assert_eq!(mask("E73999A1N000042"), "***********0042");
        assert_eq!(mask("12"), "12");
    }
}
