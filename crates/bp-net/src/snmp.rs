//! Minimal SNMP v1/v2c client: GET and GETNEXT, nothing else.
//!
//! OID meanings follow the `brother` Python library (Apache-2.0, Maciej Bieniek).
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::time::{timeout_at, Instant};

pub const SYS_DESCR: &str = "1.3.6.1.2.1.1.1.0";
pub const UPTIME: &str = "1.3.6.1.2.1.1.3.0";
pub const MAC: &str = "1.3.6.1.2.1.2.2.1.6.1";
pub const DEVICE_ID: &str = "1.3.6.1.4.1.2435.2.3.9.1.1.7.0";
pub const SERIAL: &str = "1.3.6.1.4.1.2435.2.3.9.4.2.1.5.5.1.0";
pub const FIRMWARE: &str = "1.3.6.1.4.1.2435.2.3.9.4.2.1.5.5.17.0";
pub const PANEL: &str = "1.3.6.1.4.1.2435.2.3.9.4.2.1.5.4.5.2.0";
pub const MAINTENANCE: &str = "1.3.6.1.4.1.2435.2.3.9.4.2.1.5.5.8.0";
pub const NEXT_CARE: &str = "1.3.6.1.4.1.2435.2.3.9.4.2.1.5.5.11.0";
pub const COUNTERS: &str = "1.3.6.1.4.1.2435.2.3.9.4.2.1.5.5.10.0";
pub const PAGE_COUNT: &str = "1.3.6.1.2.1.43.10.2.1.4.1.1";
pub const DEVICE_STATUS: &str = "1.3.6.1.2.1.25.3.2.1.5.1";
pub const PRINTER_STATUS: &str = "1.3.6.1.2.1.25.3.5.1.1.1";
pub const ERROR_BITS: &str = "1.3.6.1.2.1.25.3.5.1.2.1";
pub const SUPPLY_MAX: &str = "1.3.6.1.2.1.43.11.1.1.8.1.1";
pub const SUPPLY_LEVEL: &str = "1.3.6.1.2.1.43.11.1.1.9.1.1";
pub const DISPLAY: &str = "1.3.6.1.2.1.43.16.5.1.2.1.1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Int(i64),
    Bytes(Vec<u8>),
    /// The device has no such object.
    Missing,
}

impl Value {
    pub fn int(&self) -> Option<i64> {
        if let Value::Int(v) = self {
            Some(*v)
        } else {
            None
        }
    }
    pub fn bytes(&self) -> Option<&[u8]> {
        if let Value::Bytes(b) = self {
            Some(b)
        } else {
            None
        }
    }
    /// Printable text with runs of white space collapsed; None when empty.
    pub fn text(&self) -> Option<String> {
        let raw = String::from_utf8_lossy(self.bytes()?);
        let text =
            raw.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
        (!text.is_empty()).then_some(text)
    }
}

pub type Oid = Vec<u32>;

pub fn oid(text: &str) -> Oid {
    text.split('.').filter_map(|p| p.parse().ok()).collect()
}

#[derive(Debug)]
pub struct Reply {
    pub id: u32,
    pub v1: bool,
    /// SNMPv1 "noSuchName": 1-based index of the value that spoiled the request.
    pub failed_at: Option<usize>,
    pub values: Vec<(Oid, Value)>,
}

// --------------------------------------------------------------------- BER ---

fn put(out: &mut Vec<u8>, tag: u8, content: &[u8]) {
    out.push(tag);
    match content.len() {
        n if n < 0x80 => out.push(n as u8),
        n => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend_from_slice(content);
}

fn put_int(out: &mut Vec<u8>, v: u32) {
    // A leading zero keeps the number positive; readers accept the redundant byte.
    let mut b = vec![0];
    b.extend(v.to_be_bytes());
    let skip = (0..4).take_while(|i| b[*i] == 0 && b[i + 1] < 0x80).count();
    put(out, 0x02, &b[skip..]);
}

fn put_oid(out: &mut Vec<u8>, oid: &[u32]) {
    let mut b = Vec::with_capacity(24);
    let first = oid.first().copied().unwrap_or(1) * 40 + oid.get(1).copied().unwrap_or(3);
    for v in std::iter::once(first).chain(oid.iter().skip(2).copied()) {
        for shift in (0..5).rev().map(|i| i * 7) {
            if v >> shift != 0 || shift == 0 {
                b.push((v >> shift & 0x7F) as u8 | if shift > 0 { 0x80 } else { 0 });
            }
        }
    }
    put(out, 0x06, &b);
}

/// Splits one element off the front. Lengths are checked against what is really there.
fn take<'a>(b: &mut &'a [u8]) -> Option<(u8, &'a [u8])> {
    let (&tag, rest) = b.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let n = usize::from(first & 0x7F);
        if n == 0 || n > 4 {
            return None;
        }
        let (len, rest) = rest.split_at_checked(n)?;
        (len.iter().fold(0usize, |v, x| v << 8 | usize::from(*x)), rest)
    };
    let (content, rest) = rest.split_at_checked(len)?;
    *b = rest;
    Some((tag, content))
}

fn number(content: &[u8]) -> Option<i64> {
    let (&first, _) = content.split_first()?;
    if content.len() > 9 {
        return None;
    }
    let start = if first & 0x80 != 0 { -1i64 } else { 0 };
    Some(content.iter().fold(start, |v, b| v << 8 | i64::from(*b)))
}

fn parse_oid(content: &[u8]) -> Option<Oid> {
    let mut out = Oid::new();
    let mut v = 0u32;
    for b in content {
        v = v.checked_mul(128)? | u32::from(b & 0x7F);
        if b & 0x80 == 0 {
            if out.is_empty() {
                let first = (v / 40).min(2);
                out.extend([first, v - first * 40]);
            } else {
                out.push(v);
            }
            v = 0;
        }
    }
    Some(out)
}

pub fn request(v1: bool, next: bool, id: u32, oids: &[Oid]) -> Vec<u8> {
    let mut binds = Vec::new();
    for oid in oids {
        let mut bind = Vec::new();
        put_oid(&mut bind, oid);
        put(&mut bind, 0x05, &[]);
        put(&mut binds, 0x30, &bind);
    }
    let mut pdu = Vec::new();
    put_int(&mut pdu, id);
    put_int(&mut pdu, 0);
    put_int(&mut pdu, 0);
    put(&mut pdu, 0x30, &binds);
    let mut body = Vec::new();
    put_int(&mut body, u32::from(!v1));
    put(&mut body, 0x04, b"public");
    put(&mut body, if next { 0xA1 } else { 0xA0 }, &pdu);
    let mut out = Vec::new();
    put(&mut out, 0x30, &body);
    out
}

pub fn parse(mut packet: &[u8]) -> Option<Reply> {
    let (0x30, mut body) = take(&mut packet)? else { return None };
    let (0x02, version) = take(&mut body)? else { return None };
    let v1 = number(version)? == 0;
    let (0x04, _community) = take(&mut body)? else { return None };
    let (0xA2, mut pdu) = take(&mut body)? else { return None };
    let id = u32::try_from(number(take(&mut pdu)?.1)?).ok()?;
    let status = number(take(&mut pdu)?.1)?;
    let index = number(take(&mut pdu)?.1)?;
    let (0x30, mut binds) = take(&mut pdu)? else { return None };
    if status != 0 {
        let at = usize::try_from(index).ok().filter(|i| *i > 0)?;
        return Some(Reply { id, v1, failed_at: Some(at), values: Vec::new() });
    }
    let mut values = Vec::new();
    while !binds.is_empty() {
        let (0x30, mut bind) = take(&mut binds)? else { return None };
        let (0x06, name) = take(&mut bind)? else { return None };
        let (tag, content) = take(&mut bind)?;
        let value = match tag {
            0x02 | 0x41 | 0x42 | 0x43 | 0x46 => Value::Int(number(content)?),
            0x04 | 0x44 | 0x40 => Value::Bytes(content.to_vec()),
            _ => Value::Missing,
        };
        values.push((parse_oid(name)?, value));
    }
    Some(Reply { id, v1, failed_at: None, values })
}

pub fn next_id() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(0x5150);
    NEXT.fetch_add(1, Ordering::Relaxed) & 0x7FFF_FFFF
}

// ------------------------------------------------------------------ client ---

pub async fn socket_for(ip: IpAddr) -> std::io::Result<UdpSocket> {
    match ip {
        IpAddr::V4(_) => UdpSocket::bind(("0.0.0.0", 0)).await,
        IpAddr::V6(_) => UdpSocket::bind(("::", 0)).await,
    }
}

/// Values in the order asked for, or None when nothing answers within `patience`.
///
/// Requests are repeated on a rising interval and any answer counts: a sleeping machine is slow
/// and Wi-Fi loses packets, but a healthy one replies within milliseconds and is not kept waiting.
pub async fn get(ip: IpAddr, port: u16, oids: &[&str], patience: Duration) -> Option<Vec<Value>> {
    let target = SocketAddr::new(ip, port);
    let socket = socket_for(ip).await.ok()?;
    socket.connect(target).await.ok()?;
    let deadline = Instant::now() + patience;

    let mut wanted: Vec<(usize, Oid)> = oids.iter().map(|o| oid(o)).enumerate().collect();
    let mut out = vec![Value::Missing; oids.len()];
    let mut ids = Vec::new();
    let mut pause = Duration::from_millis(250);
    let mut buf = [0u8; 4096];
    let mut round = 0;
    while !wanted.is_empty() {
        let names: Vec<Oid> = wanted.iter().map(|(_, o)| o.clone()).collect();
        let id = next_id();
        ids.push(id);
        // v2c first; if that stays unanswered the device may only know v1.
        let _ = socket.send(&request(false, false, id, &names)).await;
        if round > 0 {
            let _ = socket.send(&request(true, false, id, &names)).await;
        }
        round += 1;
        let until = (Instant::now() + pause).min(deadline);
        pause = (pause * 2).min(Duration::from_millis(1500));
        let reply = loop {
            match timeout_at(until, socket.recv(&mut buf)).await {
                Err(_) => break None,
                // Connected UDP sockets report "port unreachable"; the machine may still be booting.
                Ok(Err(_)) => tokio::time::sleep(Duration::from_millis(50)).await,
                Ok(Ok(n)) => match parse(&buf[..n]) {
                    Some(r) if ids.contains(&r.id) => break Some(r),
                    _ => {}
                },
            }
            if Instant::now() >= until {
                break None;
            }
        };
        match reply {
            Some(Reply { failed_at: Some(at), id, .. }) => {
                // Only meaningful for the list we asked last.
                if ids.last() == Some(&id) {
                    if at > wanted.len() {
                        return Some(out);
                    }
                    wanted.remove(at - 1);
                    ids.clear();
                }
            }
            Some(reply) => {
                for (name, value) in reply.values {
                    if let Some((slot, _)) = wanted.iter().find(|(_, o)| *o == name) {
                        out[*slot] = value;
                    }
                }
                return Some(out);
            }
            None if Instant::now() >= deadline => return None,
            None => {}
        }
    }
    Some(out)
}

/// The object after `from`, for exploring what a device offers.
pub async fn get_next(socket: &UdpSocket, target: SocketAddr, from: &Oid) -> Option<(Oid, Value)> {
    let mut buf = [0u8; 4096];
    for _ in 0..2 {
        let id = next_id();
        socket.send_to(&request(false, true, id, std::slice::from_ref(from)), target).await.ok()?;
        let until = Instant::now() + Duration::from_millis(600);
        while let Ok(Ok((n, sender))) = timeout_at(until, socket.recv_from(&mut buf)).await {
            match parse(&buf[..n]) {
                Some(r) if r.id == id && sender.ip() == target.ip() => {
                    return r.values.into_iter().next().filter(|(name, v)| name > from && *v != Value::Missing);
                }
                _ => {}
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_packet() {
        // Captured shape of a v1 GET for sysDescr.0, id 1 (as net-snmp sends it).
        let want = b"\x30\x26\x02\x01\x00\x04\x06public\xa0\x19\x02\x01\x01\x02\x01\x00\x02\x01\x00\x30\x0e\x30\x0c\x06\x08\x2b\x06\x01\x02\x01\x01\x01\x00\x05\x00";
        assert_eq!(request(true, false, 1, &[oid(SYS_DESCR)]), want);
    }

    #[test]
    fn oid_round_trip() {
        for text in [DEVICE_ID, MAC, "1.3.6.1.4.1.4294967295.127.128.16384.0", "2.100.3"] {
            let mut b = Vec::new();
            put_oid(&mut b, &oid(text));
            assert_eq!(parse_oid(take(&mut &b[..]).unwrap().1).unwrap(), oid(text));
        }
    }

    #[test]
    fn hostile_packets_do_not_panic() {
        let mut seed = 1u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as u8
        };
        let good = b"\x30\x2c\x02\x01\x01\x04\x06public\xa2\x1f\x02\x01\x05\x02\x01\x00\x02\x01\x00\x30\x14\x30\x12\x06\x08\x2b\x06\x01\x02\x01\x01\x01\x00\x04\x06abcdef";
        assert_eq!(parse(good).unwrap().values[0].1, Value::Bytes(b"abcdef".to_vec()));
        for cut in 0..good.len() {
            let _ = parse(&good[..cut]);
        }
        for _ in 0..200_000 {
            let mut p = good.to_vec();
            for _ in 0..1 + rnd() % 4 {
                let at = usize::from(rnd()) % p.len();
                p[at] = rnd();
            }
            let _ = parse(&p);
        }
        assert!(parse(b"\x30\x84\xff\xff\xff\xff").is_none());
        assert!(parse(&[0x30; 2000]).is_none());
    }
}
