//! Finding the machine: SNMP broadcast, a unicast SNMP sweep and mDNS, all at once.
//!
//! Everything goes over a handful of UDP sockets, so a sweep of 254 addresses costs a few
//! milliseconds and no connections.
use crate::snmp::{self, Value};
use crate::status::tcp_open;
use crate::Ports;
use bp_types::*;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::task::Poll;
use std::time::Duration;
use tokio::io::ReadBuf;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::time::Instant;

const MDNS: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);
/// A sleeping machine or a lossy network needs more than one question.
const ROUNDS_MS: [u64; 4] = [0, 500, 1300, 2400];
const RUN: Duration = Duration::from_millis(4000);
/// On Linux and Android a packet to an address that nobody has stays in the send queue of its
/// socket until ARP gives up, three seconds later. About 280 of them fill the queue: with one
/// socket the sweep stood still in the middle of the network, and a printer in the second half
/// was asked too late. All rounds to this many addresses fit.
const PER_SOCKET: usize = 32;
const IDENTIFY: [&str; 4] = [snmp::DEVICE_ID, snmp::SERIAL, snmp::MAC, snmp::SYS_DESCR];

pub struct Plan {
    pub broadcast: Vec<Ipv4Addr>,
    pub sweep: Vec<Ipv4Addr>,
    pub mdns: bool,
}

impl Plan {
    /// Every address of the networks this device is in, home-sized networks only.
    pub fn for_this_host(ports: Ports) -> Self {
        let mut broadcast = vec![Ipv4Addr::BROADCAST];
        let mut sweep = Vec::new();
        for i in if_addrs::get_if_addrs().unwrap_or_default() {
            let if_addrs::IfAddr::V4(v4) = i.addr else { continue };
            if v4.ip.is_loopback() || v4.ip.is_link_local() {
                continue;
            }
            let (ip, mask) = (u32::from(v4.ip), u32::from(v4.netmask));
            broadcast.push(Ipv4Addr::from(ip | !mask));
            // A wider network than /22 is not somebody's home; look at our own /24 there.
            let mask = if mask.count_ones() < 22 { 0xFFFF_FF00 } else { mask };
            let (first, last) = ((ip & mask) + 1, (ip | !mask).saturating_sub(1));
            sweep.extend((first..=last).filter(|a| *a != ip).map(Ipv4Addr::from));
        }
        if ports.snmp != Ports::default().snmp {
            // Non-standard ports mean the simulator on this very computer.
            sweep.push(Ipv4Addr::LOCALHOST);
        }
        broadcast.sort();
        broadcast.dedup();
        sweep.sort();
        sweep.dedup();
        Self { broadcast, sweep, mdns: true }
    }
}

pub fn run(ports: Ports, plan: Plan, cancel: CancellationToken) -> mpsc::Receiver<DiscoveryEvent> {
    let (tx, rx) = mpsc::channel(64);
    tokio::spawn(async move {
        let work = search(ports, plan, &tx);
        let count = tokio::select! {
            count = work => count,
            _ = cancel.cancelled() => return,
        };
        let _ = tx.send(DiscoveryEvent::Done { count }).await;
    });
    rx
}

async fn search(ports: Ports, plan: Plan, tx: &mpsc::Sender<DiscoveryEvent>) -> usize {
    let started = Instant::now();
    let targets: Vec<Ipv4Addr> = plan.broadcast.iter().chain(&plan.sweep).copied().collect();
    let mut sockets = Vec::new();
    for _ in targets.chunks(PER_SOCKET) {
        let Ok(socket) = snmp::socket_for(Ipv4Addr::UNSPECIFIED.into()).await else { break };
        let _ = socket.set_broadcast(true);
        sockets.push(socket);
    }
    let mdns = snmp::socket_for(Ipv4Addr::UNSPECIFIED.into()).await.ok().filter(|_| plan.mdns);

    let names: Vec<_> = IDENTIFY.iter().map(|o| snmp::oid(o)).collect();
    let v2 = snmp::request(false, false, snmp::next_id(), &names);
    // A v1 request fails as a whole when one object is missing; the model alone is enough.
    let v1 = snmp::request(true, false, snmp::next_id(), &names[..1]);

    let ask = async {
        for at in ROUNDS_MS {
            tokio::time::sleep_until(started + Duration::from_millis(at)).await;
            if let Some(mdns) = &mdns {
                let _ = mdns.send_to(&mdns_question(), MDNS).await;
            }
            for (socket, targets) in sockets.iter().zip(targets.chunks(PER_SOCKET)) {
                for (ip, packet) in targets.iter().flat_map(|ip| [(ip, &v2), (ip, &v1)]) {
                    let sent = socket.send_to(packet, (*ip, ports.snmp));
                    if tokio::time::timeout(Duration::from_millis(20), sent).await.is_err() {
                        break; // full after all; the others must not wait for it
                    }
                }
                // Home routers drop bursts of packets to unknown addresses.
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
        }
        std::future::pending::<()>().await
    };

    // Addresses named by mDNS or v1 still have to be identified.
    let (probed_tx, mut probed) = mpsc::unbounded_channel::<Option<Printer>>();
    let mut probing = HashSet::new();
    let mut found: HashMap<String, Printer> = HashMap::new();
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    let (mut buf, mut mdns_buf) = ([0u8; 4096], [0u8; 4096]);
    let end = tokio::time::sleep_until(started + RUN);
    tokio::pin!(ask, end);

    loop {
        let candidate = tokio::select! {
            _ = &mut ask => None,
            _ = &mut end => break,
            _ = tick.tick() => {
                let progress = started.elapsed().as_secs_f32() / RUN.as_secs_f32();
                if tx.send(DiscoveryEvent::Progress { progress: progress.min(1.0) }).await.is_err() {
                    break;
                }
                None
            }
            (n, from) = datagram(&sockets, &mut buf) => match snmp::parse(&buf[..n]) {
                Some(reply) if reply.values.len() == IDENTIFY.len() => {
                    let values: Vec<Value> = reply.values.into_iter().map(|(_, v)| v).collect();
                    let known = identify(from.ip(), &values, DiscoverySource::SnmpBroadcast);
                    if let Some(printer) = known {
                        report(&mut found, printer, tx).await;
                    }
                    None
                }
                Some(reply) if reply.v1 && reply.values.iter().any(|(_, v)| is_brother(v)) => Some((from.ip(), DiscoverySource::SnmpBroadcast)),
                _ => None,
            },
            (_, from) = async { match &mdns { Some(s) => datagram(std::slice::from_ref(s), &mut mdns_buf).await, None => std::future::pending().await } } => {
                Some((from.ip(), DiscoverySource::Mdns))
            }
            Some(printer) = probed.recv() => {
                if let Some(printer) = printer {
                    report(&mut found, printer, tx).await;
                }
                None
            }
        };
        if let Some((ip, source)) = candidate {
            if !found.values().any(|p| p.ip == ip) && probing.insert(ip) {
                let probed = probed_tx.clone();
                tokio::spawn(async move {
                    let values = snmp::get(ip, ports.snmp, &IDENTIFY, Duration::from_millis(1500)).await;
                    let _ = probed.send(values.and_then(|v| identify(ip, &v, source)));
                });
            }
        }
    }
    found.len()
}

/// The next answer on any of the sockets.
///
/// Windows also reports every computer that has no SNMP as a failed read (10054). `select!` would
/// drop the branch then and look again only at the next tick, one per tick, while the printer's
/// answer waits behind them.
async fn datagram(sockets: &[UdpSocket], buf: &mut [u8]) -> (usize, SocketAddr) {
    std::future::poll_fn(|cx| {
        for socket in sockets {
            loop {
                let mut read = ReadBuf::new(buf);
                match socket.poll_recv_from(cx, &mut read) {
                    Poll::Ready(Ok(from)) => return Poll::Ready((read.filled().len(), from)),
                    Poll::Ready(Err(_)) => {}
                    Poll::Pending => break,
                }
            }
        }
        Poll::Pending
    })
    .await
}

async fn report(found: &mut HashMap<String, Printer>, printer: Printer, tx: &mpsc::Sender<DiscoveryEvent>) {
    let old = found.get(&printer.id);
    // Two answers from the same machine (broadcast and sweep) are one printer.
    if old.is_some_and(|o| o.ip == printer.ip) {
        return;
    }
    found.insert(printer.id.clone(), printer.clone());
    let _ = tx.send(DiscoveryEvent::Found { printer }).await;
}

fn is_brother(value: &Value) -> bool {
    value.text().is_some_and(|t| {
        device_field(&t, "MFG").or(device_field(&t, "MANUFACTURER")).is_some_and(|m| m.eq_ignore_ascii_case("brother"))
    })
}

/// IEEE 1284 device id: `KEY:value;KEY:value;`
fn device_field<'a>(id: &'a str, key: &str) -> Option<&'a str> {
    id.split(';').find_map(|part| part.split_once(':').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim()))
}

fn identify(ip: IpAddr, values: &[Value], source: DiscoverySource) -> Option<Printer> {
    let [device, serial, mac, _descr] = values else { return None };
    if !is_brother(device) {
        return None;
    }
    let id = device.text()?;
    let model = device_field(&id, "MDL")
        .or(device_field(&id, "MODEL"))
        .unwrap_or("Brother")
        .trim_end_matches("series")
        .trim()
        .to_string();
    let serial = serial.text().filter(|s| s.len() >= 6);
    let mac = mac.bytes().filter(|b| b.len() == 6 && b.iter().any(|x| *x != 0));
    let mac = mac.map(|b| b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(":"));
    let multi = ["DCP", "MFC", "ADS", "FAX"].iter().any(|p| model.starts_with(p));
    Some(Printer {
        id: serial.clone().or_else(|| mac.clone()).unwrap_or_else(|| ip.to_string()),
        name: format!("Brother {}", model.trim_start_matches("Brother").trim()),
        can_print: !model.starts_with("ADS"),
        can_scan: multi,
        model,
        ip,
        mac,
        serial,
        source,
    })
}

/// Identify one address. Works without SNMP too, with less detail.
pub async fn probe(ip: IpAddr, ports: Ports) -> Result<Printer> {
    let short = Duration::from_millis(2500);
    let (values, raw, scan) = tokio::join!(
        snmp::get(ip, ports.snmp, &IDENTIFY, short),
        tcp_open(ip, ports.raw, short),
        tcp_open(ip, ports.scan, short),
    );
    if let Some(printer) = values.as_ref().and_then(|v| identify(ip, v, DiscoverySource::Manual)) {
        return Ok(printer);
    }
    // Only Brother machines listen on 54921.
    if scan {
        return Ok(Printer {
            id: ip.to_string(),
            name: "Brother".into(),
            model: "Brother".into(),
            ip,
            mac: None,
            serial: None,
            can_print: raw,
            can_scan: true,
            source: DiscoverySource::Manual,
        });
    }
    if values.is_some() || raw {
        return Err(AppError::new(ErrorCode::NotSupportedHere, format!("{ip} answers but is not a Brother machine")));
    }
    Err(AppError::new(ErrorCode::Unreachable, format!("no answer from {ip}")))
}

/// PTR questions for the usual printer services. Sent from an ordinary port, so responders reply
/// straight to us (RFC 6762, 6.7) and no multicast membership is needed. Who answers is all we
/// use; what they say is asked over SNMP.
fn mdns_question() -> Vec<u8> {
    let services = ["_pdl-datastream", "_printer", "_scanner", "_ipp"];
    let mut out = vec![0, 0, 0, 0, 0, services.len() as u8, 0, 0, 0, 0, 0, 0];
    for service in services {
        for label in [service, "_tcp", "local"] {
            out.push(label.len() as u8);
            out.extend_from_slice(label.as_bytes());
        }
        out.extend([0, 0, 12, 0, 1]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_ids() {
        let v = |s: &str| Value::Bytes(s.as_bytes().to_vec());
        let ip = IpAddr::from([192, 168, 1, 9]);
        let id = |device: &str, serial: Value, mac: Value| {
            identify(ip, &[v(device), serial, mac, Value::Missing], DiscoverySource::Mdns)
        };
        let p = id(
            "MFG:Brother;CMD:PJL,XL2HB;MDL:DCP-1610W series;CLS:PRINTER;",
            v("E73999A1N000042"),
            Value::Bytes(vec![0, 1, 2, 3, 4, 0xAB]),
        )
        .unwrap();
        assert_eq!((p.model.as_str(), p.name.as_str(), p.id.as_str()), ("DCP-1610W", "Brother DCP-1610W", "E73999A1N000042"));
        assert_eq!(p.mac.as_deref(), Some("00:01:02:03:04:AB"));
        assert!(p.can_print && p.can_scan);
        let p = id("MFG:Brother;MDL:HL-L2375DW series;", Value::Missing, Value::Missing).unwrap();
        assert!(!p.can_scan);
        assert_eq!(p.id, "192.168.1.9");
        assert!(id("MFG:HP;MDL:LaserJet;", Value::Missing, Value::Missing).is_none());
        assert!(id("", Value::Missing, Value::Missing).is_none());
    }
}
