//! Everything that talks to the machine except printing: discovery, status, scan, checks.
mod checks;
mod discover;
mod export;
mod scan;
mod snmp;
mod status;

use bp_types::*;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;

pub use checks::same_subnet;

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
/// Ends with `Done` after about four seconds; the channel just closes after a cancel.
pub fn discover(ports: Ports, cancel: CancellationToken) -> mpsc::Receiver<DiscoveryEvent> {
    discover::run(ports, discover::Plan::for_this_host(ports), cancel)
}

/// Identify one address (manual entry, or re-check after DHCP).
pub async fn probe(ip: IpAddr, ports: Ports) -> Result<Printer> {
    discover::probe(ip, ports).await
}

/// Never errors for an unreachable device: returns `DeviceState::Offline`.
pub async fn fetch_status(ip: IpAddr, ports: Ports) -> PrinterStatus {
    status::fetch(ip, ports).await
}

/// Brings the machine out of (deep) sleep. Returns when it accepts connections.
pub async fn wake(ip: IpAddr, ports: Ports, ctx: &JobCtx) -> Result<()> {
    status::wake(ip, ports, ctx).await
}

/// Wi-Fi the printer itself is joined to; fields are None when it will not say.
pub async fn printer_wifi(ip: IpAddr, ports: Ports) -> WifiLink {
    checks::printer_wifi(ip, ports).await
}

/// Flatbed scan over TCP 54921. JPEG pages are written into `out_dir`.
pub async fn scan(ip: IpAddr, ports: Ports, req: &ScanRequest, out_dir: &Path, ctx: &JobCtx) -> Result<Vec<ScannedPage>> {
    scan::scan(ip, ports, req, out_dir, ctx).await
}

/// Combine scanned pages into one PDF, or write JPG/PNG files (numbered when there are several).
/// Returns what was written.
pub async fn export_pages(pages: &[ScannedPage], format: ExportFormat, dest: &Path) -> Result<Vec<PathBuf>> {
    let (pages, dest) = (pages.to_vec(), dest.to_path_buf());
    tokio::task::spawn_blocking(move || export::export(&pages, format, &dest))
        .await
        .unwrap_or_else(|e| Err(AppError::new(ErrorCode::Internal, e.to_string())))
}

/// Network-side checks. Each `CheckId` is reported `Running` first, then with its outcome.
pub async fn network_checks(
    saved: Option<Printer>,
    host_ip: Option<IpAddr>,
    ports: Ports,
    out: mpsc::Sender<CheckResult>,
    cancel: CancellationToken,
) {
    checks::run(saved, host_ip, ports, out, cancel).await
}

/// Plain-text technical dump (SNMP values, port results, scan handshake bytes) for the report.
/// `progress` hears how much is done, from 0 to 1.
pub async fn capture_report(ip: IpAddr, ports: Ports, host_ssid: Option<&str>, progress: impl Fn(f32)) -> String {
    checks::report(ip, ports, host_ssid, progress).await
}

#[cfg(test)]
mod tests;
