//! Job manager and orchestration, independent of Tauri so it can be tested headless.
use bp_net::Ports;
use bp_types::*;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;

/// One-to-one with the Tauri events listed in docs/ARCHITECTURE.md.
#[derive(Debug, Clone)]
pub enum Event {
    Discovery(DiscoveryEvent),
    Status(PrinterStatus),
    Network(NetworkInfo),
    Job(JobUpdate),
    Check(CheckResult),
    ChecksDone,
    SetupStep(SetupStep),
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Scanned pages live here; emptied on start.
    pub cache_dir: PathBuf,
    /// `settings.json` lives here.
    pub config_dir: PathBuf,
    pub ports: Ports,
}

/// Cheap to clone. Must be created inside a tokio runtime. No method blocks the caller for long:
/// anything slow is spawned and reported through the event channel.
#[derive(Clone)]
pub struct Engine;

fn stub<T>() -> Result<T> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "stub"))
}

impl Engine {
    pub fn new(_config: EngineConfig) -> (Self, mpsc::UnboundedReceiver<Event>) {
        (Self, mpsc::unbounded_channel().1)
    }

    pub fn settings(&self) -> Settings {
        Settings::default()
    }
    pub fn save_settings(&self, _settings: Settings) -> Result<()> {
        stub()
    }

    pub fn start_discovery(&self) {}
    pub fn stop_discovery(&self) {}
    pub async fn probe_printer(&self, _ip: IpAddr) -> Result<Printer> {
        stub()
    }
    pub fn select_printer(&self, _printer: Printer) -> Result<()> {
        stub()
    }
    pub fn refresh_status(&self) {}
    /// Pauses polling while the window is hidden or minimised.
    pub fn set_visible(&self, _visible: bool) {}
    /// Android supplies this from its plugin; on Windows the engine asks `bp-windows` itself.
    pub fn set_host_wifi(&self, _link: WifiLink, _needs_permission: bool) {}
    pub async fn network_info(&self) -> NetworkInfo {
        NetworkInfo::default()
    }

    pub async fn document_info(&self, _path: &Path) -> Result<DocumentInfo> {
        stub()
    }
    pub async fn document_preview(&self, _path: &Path, _page: u32, _max_px: u32) -> Result<Vec<u8>> {
        stub()
    }

    /// Job ids are returned at once; progress arrives as `Event::Job`.
    pub fn start_print(&self, _request: PrintRequest) -> Result<String> {
        stub()
    }
    pub fn start_scan(&self, _request: ScanRequest) -> Result<String> {
        stub()
    }
    pub fn start_copy(&self, _request: CopyRequest) -> Result<String> {
        stub()
    }
    pub fn print_scanned(&self, _page_ids: Vec<String>, _options: PrintOptions) -> Result<String> {
        stub()
    }
    pub fn cancel_job(&self, _id: &str) {}

    pub async fn page_image(&self, _page_id: &str, _max_px: u32) -> Result<Vec<u8>> {
        stub()
    }
    /// 90 degrees clockwise.
    pub async fn rotate_page(&self, _page_id: &str) -> Result<ScannedPage> {
        stub()
    }
    pub fn delete_page(&self, _page_id: &str) -> Result<()> {
        stub()
    }
    pub async fn export_scan(&self, _page_ids: &[String], _format: ExportFormat, _dest: &Path) -> Result<PathBuf> {
        stub()
    }

    pub fn start_diagnostics(&self) {}
    pub async fn apply_fix(&self, _fix: FixId) -> Result<()> {
        stub()
    }
    pub fn start_setup(&self, _request: SetupRequest) -> Result<String> {
        stub()
    }
    pub async fn export_report(&self, _dest: &Path) -> Result<PathBuf> {
        stub()
    }
}
