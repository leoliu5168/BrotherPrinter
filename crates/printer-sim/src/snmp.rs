//! Just enough of an SNMP v1/v2c agent. Written separately from the client in bp-net on purpose:
//! a shared misunderstanding of BER would otherwise go unnoticed.
use crate::{Condition, Options, Shared, MAC};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio::net::UdpSocket;

type Oid = Vec<u32>;

enum Val {
    Int(i64),
    Str(Vec<u8>),
    Ticks(u32),
    Counter(u32),
}

pub async fn serve(socket: UdpSocket, shared: Arc<Shared>) {
    let socket = Arc::new(socket);
    let mut buf = [0u8; 2048];
    loop {
        let Ok((n, from)) = socket.recv_from(&mut buf).await else { continue };
        let count = shared.snmp_requests.fetch_add(1, Ordering::Relaxed) + 1;
        let o = shared.get();
        if o.snmp_off || (o.snmp_drop_every > 0 && count.is_multiple_of(o.snmp_drop_every)) {
            continue;
        }
        let pages = 1534 + if o.counts { shared.printed.load(Ordering::Relaxed) } else { 0 };
        let busy = shared.held.load(Ordering::Relaxed) > 0;
        let ticks = shared.started.elapsed().as_millis() as u32 / 10;
        let Some(reply) = answer(&buf[..n], &o, ticks, pages, busy) else { continue };
        let mut delay = o.snmp_delay;
        if o.condition == Condition::DeepSleep {
            delay += std::time::Duration::from_millis(150);
        }
        let socket = socket.clone();
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let _ = socket.send_to(&reply, from).await;
        });
    }
}

fn mib(o: &Options, ticks: u32, count: u32, busy: bool) -> BTreeMap<Oid, Val> {
    let (text, status, errors): (&str, i64, [u8; 2]) = match o.condition {
        Condition::Ready if busy => ("Printing", 4, [0, 0]),
        Condition::Ready => ("Ready", 3, [0, 0]),
        Condition::DeepSleep => ("Deep Sleep", 1, [0, 0]),
        Condition::Printing => ("Printing", 4, [0, 0]),
        Condition::NoPaper => ("No Paper", 1, [0x40, 0]),
        Condition::PaperJam => ("Paper Jam", 1, [0x04, 0]),
        Condition::CoverOpen => ("Cover is Open", 1, [0x08, 0]),
        Condition::LowToner => ("Toner Low", 3, [0x20, 0]),
    };
    let entry = |id: u8, v: u32| {
        let mut e = vec![id, 1, 4];
        e.extend(v.to_be_bytes());
        e
    };
    let mut care = vec![entry(0x11, count), entry(0x31, 1), entry(0x63, 1)];
    if o.reports_percent {
        care.extend([entry(0x41, 8700), entry(0x6f, if o.condition == Condition::LowToner { 900 } else { 6200 })]);
    }
    let mut care = care.concat();
    care.push(0xFF);
    let mut counters = [entry(0x00, count), entry(0x01, count)].concat();
    counters.push(0xFF);
    let s = |v: &str| Val::Str(v.as_bytes().to_vec());
    [
        ("1.3.6.1.2.1.1.1.0", s("Brother NC-8700w, Firmware Ver.1.08 ,MID 8C5-H1C")),
        ("1.3.6.1.2.1.1.3.0", Val::Ticks(ticks)),
        ("1.3.6.1.2.1.1.5.0", s("BRW30055C123456")),
        ("1.3.6.1.2.1.2.2.1.6.1", Val::Str(MAC.to_vec())),
        ("1.3.6.1.2.1.25.3.2.1.5.1", Val::Int(2)),
        ("1.3.6.1.2.1.25.3.5.1.1.1", Val::Int(status)),
        ("1.3.6.1.2.1.25.3.5.1.2.1", Val::Str(errors.to_vec())),
        ("1.3.6.1.2.1.43.10.2.1.4.1.1", Val::Counter(count)),
        ("1.3.6.1.2.1.43.11.1.1.8.1.1", Val::Int(-2)),
        ("1.3.6.1.2.1.43.11.1.1.9.1.1", Val::Int(-3)),
        ("1.3.6.1.2.1.43.16.5.1.2.1.1", s(text)),
        (
            "1.3.6.1.4.1.2435.2.3.9.1.1.7.0",
            s("MFG:Brother;CMD:PJL,XL2HB;MDL:DCP-1610W series;CLS:PRINTER;CID:Brother Laser Type1;URF:W8;"),
        ),
        ("1.3.6.1.4.1.2435.2.3.9.4.2.1.5.4.5.2.0", s(text)),
        ("1.3.6.1.4.1.2435.2.3.9.4.2.1.5.5.1.0", s(&o.serial)),
        ("1.3.6.1.4.1.2435.2.3.9.4.2.1.5.5.8.0", Val::Str(care)),
        ("1.3.6.1.4.1.2435.2.3.9.4.2.1.5.5.10.0", Val::Str(counters)),
        ("1.3.6.1.4.1.2435.2.3.9.4.2.1.5.5.17.0", s("1.08")),
    ]
    .into_iter()
    .map(|(k, v)| (k.split('.').map(|p| p.parse().expect("oid")).collect(), v))
    .collect()
}

/// Splits one BER element off: tag, content, rest.
fn element(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, b) = b.split_first()?;
    let (&first, mut b) = b.split_first()?;
    let mut len = usize::from(first);
    if first & 0x80 != 0 {
        let (head, rest) = b.split_at_checked(usize::from(first & 0x7F))?;
        len = head.iter().fold(0, |n, x| n << 8 | usize::from(*x));
        b = rest;
    }
    let (content, rest) = b.split_at_checked(len)?;
    Some((tag, content, rest))
}

fn put(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    match content.len() {
        n if n < 128 => out.push(n as u8),
        n => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend_from_slice(content);
    out
}

fn read_oid(b: &[u8]) -> Oid {
    let mut out = Vec::new();
    let mut v = 0u32;
    for x in b {
        v = v << 7 | u32::from(x & 0x7F);
        if x & 0x80 == 0 {
            if out.is_empty() {
                out.extend([v / 40, v % 40]);
            } else {
                out.push(v);
            }
            v = 0;
        }
    }
    out
}

fn write_oid(oid: &[u32]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in std::iter::once(oid[0] * 40 + oid[1]).chain(oid[2..].iter().copied()) {
        let mut parts = vec![(v & 0x7F) as u8];
        let mut rest = v >> 7;
        while rest > 0 {
            parts.push((rest & 0x7F) as u8 | 0x80);
            rest >>= 7;
        }
        out.extend(parts.iter().rev());
    }
    out
}

fn write_int(tag: u8, v: i64) -> Vec<u8> {
    let bytes = v.to_be_bytes();
    let skip =
        (0..7).take_while(|i| (bytes[*i] == 0 && bytes[i + 1] < 0x80) || (bytes[*i] == 0xFF && bytes[i + 1] >= 0x80)).count();
    put(tag, &bytes[skip..])
}

fn answer(packet: &[u8], o: &Options, ticks: u32, count: u32, busy: bool) -> Option<Vec<u8>> {
    let (0x30, body, _) = element(packet)? else { return None };
    let (0x02, version, body) = element(body)? else { return None };
    let (0x04, b"public", body) = element(body)? else { return None };
    let v2 = version == [1];
    if v2 && o.snmp_v1_only {
        return None;
    }
    let (kind @ (0xA0 | 0xA1), pdu, _) = element(body)? else { return None };
    let (_, id, pdu) = element(pdu)?;
    let (_, _, pdu) = element(pdu)?;
    let (_, _, pdu) = element(pdu)?;
    let (0x30, mut binds, _) = element(pdu)? else { return None };

    let mib = mib(o, ticks, count, busy);
    let (mut out, mut echo, mut missing, mut index) = (Vec::new(), Vec::new(), 0, 0);
    while !binds.is_empty() {
        let (_, bind, rest) = element(binds)?;
        binds = rest;
        index += 1;
        let (_, raw, _) = element(bind)?;
        let mut oid = read_oid(raw);
        echo.extend(put(0x30, bind));
        let found = if kind == 0xA0 {
            mib.get(&oid)
        } else {
            let next = mib.range((std::ops::Bound::Excluded(oid.clone()), std::ops::Bound::Unbounded)).next();
            next.map(|(k, v)| {
                oid = k.clone();
                v
            })
        };
        let value = match found {
            Some(Val::Int(v)) => write_int(0x02, *v),
            Some(Val::Str(s)) => put(0x04, s),
            Some(Val::Ticks(t)) => write_int(0x43, i64::from(*t)),
            Some(Val::Counter(c)) => write_int(0x41, i64::from(*c)),
            None => {
                missing = if missing == 0 { index } else { missing };
                put(if kind == 0xA0 { 0x80 } else { 0x82 }, &[])
            }
        };
        out.extend(put(0x30, &[put(0x06, &write_oid(&oid)), value].concat()));
    }
    // v1 cannot mark a single value as missing: the whole request fails.
    let failed = !v2 && missing > 0;
    let (status, at, binds) = if failed { (2, missing, echo) } else { (0, 0, out) };
    let pdu = [put(0x02, id), write_int(0x02, status), write_int(0x02, at), put(0x30, &binds)].concat();
    Some(put(0x30, &[put(0x02, version), put(0x04, b"public"), put(0xA2, &pdu)].concat()))
}
