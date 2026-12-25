//! What state is the machine in, and bringing it out of sleep.
use crate::snmp::{self, Value};
use crate::Ports;
use bp_types::*;
use std::net::IpAddr;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

const PATIENCE: Duration = Duration::from_millis(2500);
const WAKE_LIMIT: Duration = Duration::from_secs(25);
const REFUSED_LIMIT: Duration = Duration::from_millis(2800);

const OIDS: [&str; 12] = [
    snmp::PANEL,
    snmp::DISPLAY,
    snmp::PRINTER_STATUS,
    snmp::ERROR_BITS,
    snmp::MAINTENANCE,
    snmp::PAGE_COUNT,
    snmp::COUNTERS,
    snmp::FIRMWARE,
    snmp::UPTIME,
    snmp::SUPPLY_MAX,
    snmp::SUPPLY_LEVEL,
    snmp::DEVICE_STATUS,
];

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub async fn fetch(ip: IpAddr, ports: Ports) -> PrinterStatus {
    let started = Instant::now();
    let mut status = PrinterStatus {
        state: DeviceState::Offline,
        panel_text: None,
        alerts: Vec::new(),
        toner: Supply::default(),
        drum: Supply::default(),
        page_count: None,
        firmware: None,
        uptime_secs: None,
        latency_ms: None,
        updated_at: 0,
    };
    match snmp::get(ip, ports.snmp, &OIDS, PATIENCE).await {
        Some(values) => {
            status.latency_ms = Some(started.elapsed().as_millis() as u32);
            interpret(&values, &mut status);
        }
        // SNMP can be switched off on the machine; it may still print.
        None if tcp_open(ip, ports.raw, Duration::from_millis(500)).await => status.state = DeviceState::Unknown,
        None => {}
    }
    status.updated_at = now_ms();
    status
}

fn interpret(values: &[Value], status: &mut PrinterStatus) {
    let [panel, display, printer, errors, care, pages, counters, firmware, uptime, max, level, _device] = values else { return };
    status.panel_text = panel.text().or_else(|| display.text());
    let care = blob(care);
    let counters = blob(counters);
    let count = pages.int().or_else(|| find(&counters, &[0x00]));
    status.page_count = count.and_then(|v| u32::try_from(v).ok()).filter(|v| *v > 0);
    status.firmware = firmware.text();
    status.uptime_secs = uptime.int().map(|t| t.unsigned_abs() / 100);
    status.alerts = alerts(errors.bytes().unwrap_or_default());
    status.toner = toner(&care, max.int(), level.int(), &status.alerts);
    status.drum = drum(&care);
    if status.drum.level == SupplyLevel::Low {
        status.alerts.push(Alert { code: AlertCode::DrumEndSoon, severity: Severity::Info });
    }
    status.state = state(status, printer.int());
}

fn state(status: &PrinterStatus, printer: Option<i64>) -> DeviceState {
    let text = status.panel_text.as_deref().unwrap_or_default().to_lowercase();
    let says = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if status.alerts.iter().any(|a| a.severity == Severity::Error) {
        DeviceState::Attention
    } else if says(&["sleep", "休眠", "睡眠"]) {
        DeviceState::Sleeping
    } else if printer == Some(4) || says(&["printing", "列印中"]) {
        DeviceState::Printing
    } else if printer == Some(5) || says(&["warming", "please wait", "暖機", "預熱", "請稍候"]) {
        DeviceState::WarmingUp
    } else if printer == Some(3) || says(&["ready", "copies", "就緒", "準備", "份數"]) {
        DeviceState::Ready
    } else {
        DeviceState::Unknown
    }
}

/// hrPrinterDetectedErrorState: bit 0 is the most significant bit of the first byte.
fn alerts(bits: &[u8]) -> Vec<Alert> {
    use AlertCode::*;
    use Severity::*;
    let known = [
        (0, LowPaper, Warning),
        (1, NoPaper, Error),
        (2, LowToner, Warning),
        (3, NoToner, Error),
        (4, CoverOpen, Error),
        (5, PaperJam, Error),
        (7, ServiceRequested, Error),
        (8, NoPaper, Error),  // input tray missing
        (13, NoPaper, Error), // input tray empty
    ];
    let mut out: Vec<Alert> = Vec::new();
    for (bit, code, severity) in known {
        let set = bits.get(bit / 8).is_some_and(|b| b & (0x80 >> (bit % 8)) != 0);
        if set && !out.iter().any(|a| a.code == code) {
            out.push(Alert { code, severity });
        }
    }
    out
}

/// Brother's lists: records of `id 01 04 <value, 4 bytes big-endian>`, closed by FF.
fn blob(value: &Value) -> Vec<(u8, i64)> {
    let bytes = value.bytes().unwrap_or_default();
    bytes
        .chunks_exact(7)
        .take_while(|r| r[1] == 1 && r[2] == 4)
        .map(|r| (r[0], i64::from(u32::from_be_bytes([r[3], r[4], r[5], r[6]]))))
        .collect()
}

fn find(list: &[(u8, i64)], ids: &[u8]) -> Option<i64> {
    ids.iter().find_map(|id| list.iter().find(|(i, _)| i == id).map(|(_, v)| *v))
}

/// Remaining life comes in hundredths of a percent.
fn percent(list: &[(u8, i64)], id: u8) -> Option<u8> {
    let v = find(list, &[id])?;
    (0..=10_000).contains(&v).then(|| ((v + 50) / 100) as u8)
}

fn toner(care: &[(u8, i64)], max: Option<i64>, level: Option<i64>, alerts: &[Alert]) -> Supply {
    let has = |code| alerts.iter().any(|a: &Alert| a.code == code);
    // The standard printer MIB uses negative numbers for "some left" and "unknown".
    let standard = match (max, level) {
        (Some(max), Some(level)) if max > 0 && (0..=max).contains(&level) => Some((level * 100 / max) as u8),
        _ => None,
    };
    let percent = percent(care, 0x6F).or(standard);
    let level = if has(AlertCode::NoToner) {
        SupplyLevel::Empty
    } else if has(AlertCode::LowToner) {
        SupplyLevel::Low
    } else if percent.is_some() || find(care, &[0x31]) == Some(1) || level == Some(-3) {
        SupplyLevel::Ok
    } else {
        SupplyLevel::Unknown
    };
    Supply { percent, level }
}

fn drum(care: &[(u8, i64)]) -> Supply {
    let percent = percent(care, 0x41).or_else(|| percent(care, 0x80));
    let level = match (percent, find(care, &[0x63])) {
        (Some(0), _) => SupplyLevel::Empty,
        (Some(p), _) if p <= 5 => SupplyLevel::Low,
        (Some(_), _) | (None, Some(1)) => SupplyLevel::Ok,
        _ => SupplyLevel::Unknown,
    };
    Supply { percent, level }
}

pub async fn tcp_open(ip: IpAddr, port: u16, patience: Duration) -> bool {
    matches!(tokio::time::timeout(patience, TcpStream::connect((ip, port))).await, Ok(Ok(_)))
}

/// Connect and hand over an empty job (only the "end of job" marker, nothing prints), then wait
/// until the machine no longer says that it sleeps.
pub async fn wake(ip: IpAddr, ports: Ports, ctx: &JobCtx) -> Result<()> {
    let started = Instant::now();
    ctx.report(JobPhase::Waking, None, None, None);
    let work = async {
        let mut refused: Option<Instant> = None;
        loop {
            let attempt = Instant::now();
            match tokio::time::timeout(Duration::from_secs(3), TcpStream::connect((ip, ports.raw))).await {
                Ok(Ok(mut socket)) => {
                    let _ = socket.write_all(b"\x1b%-12345X\x1b%-12345X").await;
                    let _ = socket.shutdown().await;
                    return Ok(());
                }
                // Something at this address actively says no. A printer that is starting up does
                // that for a moment, while its SNMP side already answers at once. (Windows takes
                // two seconds to say that a port is closed.)
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    if refused.get_or_insert(attempt).elapsed() > REFUSED_LIMIT {
                        return Err(AppError::new(ErrorCode::Unreachable, format!("{ip}:{} refused the connection", ports.raw)));
                    }
                }
                Ok(Err(e)) if started.elapsed() > Duration::from_secs(8) => {
                    return Err(AppError::new(ErrorCode::Unreachable, format!("{ip}: {e}")));
                }
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            // Deep sleep listens to little; SNMP is among it.
            let _ = snmp::get(ip, ports.snmp, &[snmp::PANEL], Duration::from_millis(400)).await;
        }
    };
    tokio::select! {
        result = work => result?,
        _ = ctx.cancel.cancelled() => return Err(AppError::cancelled()),
        _ = tokio::time::sleep(WAKE_LIMIT) => {
            return Err(AppError::new(ErrorCode::Timeout, format!("{ip} did not wake up within {} s", WAKE_LIMIT.as_secs())));
        }
    }
    // It accepts connections, which is all that printing needs. Wait a little longer only if
    // it still reports sleep, so that scanning does not start against a dozing scanner.
    let settle = async {
        while started.elapsed() < WAKE_LIMIT {
            let panel = snmp::get(ip, ports.snmp, &[snmp::PANEL], Duration::from_millis(800)).await;
            let text = panel.and_then(|v| v[0].text()).unwrap_or_default().to_lowercase();
            if !text.contains("sleep") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    };
    tokio::select! {
        _ = tokio::time::timeout(Duration::from_secs(6), settle) => Ok(()),
        _ = ctx.cancel.cancelled() => Err(AppError::cancelled()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_bits() {
        let codes = |b: &[u8]| alerts(b).iter().map(|a| a.code).collect::<Vec<_>>();
        assert_eq!(codes(&[0]), []);
        assert_eq!(codes(&[]), []);
        assert_eq!(codes(&[0x40]), [AlertCode::NoPaper]);
        assert_eq!(codes(&[0x28]), [AlertCode::LowToner, AlertCode::CoverOpen]);
        assert_eq!(codes(&[0x40, 0x04]), [AlertCode::NoPaper]);
    }

    #[test]
    fn supplies_are_never_invented() {
        let real = b"c\x01\x04\x00\x00\x00\x01\x11\x01\x04\x00\x00\x05,A\x01\x04\x00\x00\"\xc41\x01\x04\x00\x00\x00\x01o\x01\x04\x00\x00\x19\x00\x81\x01\x04\x00\x00\x00F\x86\x01\x04\x00\x00\x00\n\xff";
        let care = blob(&Value::Bytes(real.to_vec()));
        assert_eq!(toner(&care, None, None, &[]), Supply { percent: Some(64), level: SupplyLevel::Ok });
        assert_eq!(drum(&care), Supply { percent: Some(89), level: SupplyLevel::Ok });
        assert_eq!(toner(&[], Some(-2), Some(-3), &[]), Supply { percent: None, level: SupplyLevel::Ok });
        assert_eq!(toner(&[], None, None, &[]), Supply::default());
        assert_eq!(drum(&blob(&Value::Bytes(vec![0x41, 9, 9, 9]))), Supply::default());
    }

    #[test]
    fn the_real_panel_text_means_sleep() {
        let mut values = vec![Value::Missing; OIDS.len()];
        values[0] = Value::Bytes(b"Stack  Copies:01\r\nDeep Sleep      ".to_vec());
        values[2] = Value::Int(1);
        let mut s = PrinterStatus {
            state: DeviceState::Offline,
            panel_text: None,
            alerts: vec![],
            toner: Supply::default(),
            drum: Supply::default(),
            page_count: None,
            firmware: None,
            uptime_secs: None,
            latency_ms: None,
            updated_at: 0,
        };
        interpret(&values, &mut s);
        assert_eq!(s.state, DeviceState::Sleeping);
        assert_eq!(s.panel_text.as_deref(), Some("Stack Copies:01 Deep Sleep"));
    }
}
