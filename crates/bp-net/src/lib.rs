//! Everything that talks to the machine except printing: discovery, status, scan, checks.
use bp_types::*;
use std::net::IpAddr;
use std::path::Path;
use tokio::sync::mpsc;

/// Ports, overridable so tests can point at `printer-sim`.
#[derive(Debug, Clone, Copy)]
pub struct Ports {
    pub snmp: u16,
    pub raw: u16,
    pub scan: u16,
    pub http: u16,
}

impl Default for Ports {
    fn default() -> Self {
        Self { snmp: 161, raw: 9100, scan: 54921, http: 80 }
    }
}

/// Runs mDNS, SNMP broadcast and a subnet sweep at once and reports results as they arrive.
pub fn discover(_ports: Ports, _cancel: CancellationToken) -> mpsc::Receiver<DiscoveryEvent> {
    mpsc::channel(1).1
}

/// Identify one address (manual entry, or re-check after DHCP).
pub async fn probe(_ip: IpAddr, _ports: Ports) -> Result<Printer> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}

/// Never errors for an unreachable device: returns `DeviceState::Offline`.
pub async fn fetch_status(_ip: IpAddr, _ports: Ports) -> PrinterStatus {
    unimplemented!()
}

/// Brings the machine out of (deep) sleep. Returns when it accepts connections.
pub async fn wake(_ip: IpAddr, _ports: Ports, _ctx: &JobCtx) -> Result<()> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}

/// Wi-Fi the printer itself is joined to; fields are None when it will not say.
pub async fn printer_wifi(_ip: IpAddr, _ports: Ports) -> WifiLink {
    WifiLink::default()
}

/// Flatbed scan over TCP 54921. JPEG pages are written into `out_dir`.
pub async fn scan(_ip: IpAddr, _ports: Ports, _req: &ScanRequest, _out_dir: &Path, _ctx: &JobCtx) -> Result<Vec<ScannedPage>> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}

/// Combine scanned pages into one PDF, or write a single JPG/PNG.
pub async fn export_pages(_pages: &[ScannedPage], _format: ExportFormat, _dest: &Path) -> Result<()> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}

/// Network-side checks. Each `CheckId` is reported `Running` first, then with its outcome.
pub async fn network_checks(
    _saved: Option<Printer>,
    _host_ip: Option<IpAddr>,
    _ports: Ports,
    _out: mpsc::Sender<CheckResult>,
    _cancel: CancellationToken,
) {
}

/// Plain-text technical dump (SNMP values, port results, scan handshake bytes) for the report.
pub async fn capture_report(_ip: IpAddr, _ports: Ports) -> String {
    String::new()
}
