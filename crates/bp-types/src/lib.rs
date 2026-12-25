//! Shared contract between the protocol crates, the engine, the Tauri shell and the UI.
//!
//! Everything here is serialised as camelCase JSON; `app/ui/src/lib/types.ts` mirrors it by hand.
//! Change both together.

use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::PathBuf;
use tokio::sync::{mpsc, watch};
pub use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------- printer ---

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Printer {
    /// Stable across DHCP changes: serial, else MAC, else IP.
    pub id: String,
    pub name: String,
    pub model: String,
    pub ip: IpAddr,
    pub mac: Option<String>,
    pub serial: Option<String>,
    pub can_print: bool,
    pub can_scan: bool,
    pub source: DiscoverySource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiscoverySource {
    Mdns,
    SnmpBroadcast,
    SubnetScan,
    Manual,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum DiscoveryEvent {
    /// A printer was found, or more became known about one already reported (same `id`).
    Found {
        printer: Printer,
    },
    /// 0.0..=1.0
    Progress {
        progress: f32,
    },
    Done {
        count: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceState {
    Ready,
    Sleeping,
    WarmingUp,
    Printing,
    /// Needs the user: paper, cover, jam, toner...
    Attention,
    Offline,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AlertCode {
    LowPaper,
    NoPaper,
    LowToner,
    NoToner,
    CoverOpen,
    PaperJam,
    ServiceRequested,
    DrumEndSoon,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Alert {
    pub code: AlertCode,
    pub severity: Severity,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Supply {
    /// None when the device only reports ok/low/empty; never guess a number.
    pub percent: Option<u8>,
    pub level: SupplyLevel,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SupplyLevel {
    Ok,
    Low,
    Empty,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterStatus {
    pub state: DeviceState,
    /// Text on the machine's own LCD, e.g. "Deep Sleep".
    pub panel_text: Option<String>,
    pub alerts: Vec<Alert>,
    pub toner: Supply,
    pub drum: Supply,
    pub page_count: Option<u32>,
    pub firmware: Option<String>,
    pub uptime_secs: Option<u64>,
    pub latency_ms: Option<u32>,
    /// Unix milliseconds.
    pub updated_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WifiLink {
    pub ssid: Option<String>,
    /// 0..=100
    pub signal: Option<u8>,
    /// "2.4 GHz" / "5 GHz" / "6 GHz"
    pub band: Option<String>,
    pub ip: Option<IpAddr>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkInfo {
    pub printer: WifiLink,
    pub host: WifiLink,
    /// None when it cannot be determined.
    pub same_subnet: Option<bool>,
    /// Set when the host SSID needs a permission the user has not granted (Android location).
    pub host_ssid_needs_permission: bool,
}

// ------------------------------------------------------------------- jobs ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PaperSize {
    A4,
    A5,
    A6,
    B5,
    Letter,
    Legal,
}

impl PaperSize {
    /// Portrait width x height in tenths of a millimetre.
    pub fn size_tenth_mm(self) -> (u32, u32) {
        match self {
            PaperSize::A4 => (2100, 2970),
            PaperSize::A5 => (1480, 2100),
            PaperSize::A6 => (1050, 1480),
            PaperSize::B5 => (1820, 2570),
            PaperSize::Letter => (2159, 2794),
            PaperSize::Legal => (2159, 3556),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrintQuality {
    /// 600 dpi, toner save on.
    Draft,
    /// 600 dpi.
    Normal,
    /// 1200HQ.
    Fine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FitMode {
    /// Scale to the printable area, keep aspect.
    Fit,
    /// 100 %, centred.
    Actual,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintOptions {
    pub paper: PaperSize,
    pub quality: PrintQuality,
    pub copies: u16,
    pub fit: FitMode,
    /// 1-based page numbers in print order; empty means all, 0 is an empty side.
    #[serde(default)]
    pub pages: Vec<u32>,
    /// Upside down: the back of a sheet that is turned over its long edge. The machine has no
    /// duplex unit; the user puts the stack back as it came out.
    #[serde(default)]
    pub turned: bool,
    /// -50..=50; positive prints darker.
    #[serde(default)]
    pub darkness: i8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintRequest {
    pub path: PathBuf,
    pub title: String,
    pub options: PrintOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentInfo {
    /// What to preview and print: the file itself, or the PDF an Office file was converted to.
    pub path: PathBuf,
    /// The file the user picked.
    pub source_path: PathBuf,
    pub title: String,
    pub pages: u32,
    pub kind: DocumentKind,
    pub fidelity: Fidelity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DocumentKind {
    Pdf,
    Image,
    Word,
    PowerPoint,
    Excel,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Fidelity {
    /// PDF, image, or laid out by the real Office program.
    Exact,
    /// Laid out by the built-in converter: fonts and line breaks may differ.
    Approximate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanColor {
    Color,
    Gray,
    /// Text: 1-bit look, smallest files.
    BlackWhite,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanRequest {
    /// 100 / 150 / 200 / 300 / 600
    pub dpi: u16,
    pub color: ScanColor,
    pub paper: PaperSize,
    /// 0..=100, 50 is neutral.
    pub brightness: u8,
    pub contrast: u8,
    /// How to reach the scanner. `Auto` tries direct, then the OS driver where there is one.
    pub route: ScanRoute,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanRoute {
    Auto,
    Direct,
    OsDriver,
}

/// A finished page, stored as JPEG in the app's cache directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedPage {
    pub id: String,
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub dpi: u16,
    /// Size of the file, so that the page can tell how large the document will be.
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExportFormat {
    Pdf,
    /// Chosen by the page for sending when the file would be too large for mail and messengers:
    /// 150 dpi and stronger compression, about a tenth of the size.
    PdfSmall,
    Jpg,
    Png,
}

impl ExportFormat {
    /// All pages in one file.
    pub fn is_pdf(self) -> bool {
        matches!(self, Self::Pdf | Self::PdfSmall)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyRequest {
    pub copies: u16,
    pub paper: PaperSize,
    pub quality: PrintQuality,
    pub darkness: i8,
    /// 25..=400
    pub zoom_percent: u16,
    /// An identity card or the like instead of a sheet of paper.
    #[serde(default)]
    pub card: Option<CardCopy>,
    /// Front and back of the card, as they lay on the glass: which of them has to be turned round.
    #[serde(default)]
    pub upside_down: [bool; 2],
    #[serde(default)]
    pub side: CopySide,
    /// As in [`PrintOptions`], for the back.
    #[serde(default)]
    pub turned: bool,
}

/// Where the two sides of a card go, always in their own size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CardCopy {
    /// One above the other on the same side of the paper, as the machine's own key does it.
    /// [`CopySide::Print`] prints both and nothing is left to finish.
    OnePage,
    /// Exactly behind each other on both sides of the paper.
    BothSides,
    /// Only the side that lies on the glass.
    OneSide,
}

/// Copying both sides takes three steps, between which the user turns the original and then puts
/// the paper back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CopySide {
    #[default]
    Single,
    /// Scan the front and keep it.
    Front,
    /// Scan the back and print it. The back of a card is only kept, so that the user can look at both
    /// sides first.
    Back,
    /// Print a card whose sides are kept: both, or the back when the front follows on the other side.
    Print,
    /// Print the front that was kept.
    Finish,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobKind {
    Print,
    Scan,
    Copy,
    Setup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobPhase {
    Queued,
    /// The printer is in (deep) sleep and is being woken.
    Waking,
    Connecting,
    Rendering,
    Sending,
    Scanning,
    Processing,
    Done,
    Failed,
    Cancelled,
}

impl JobPhase {
    pub fn is_final(self) -> bool {
        matches!(self, JobPhase::Done | JobPhase::Failed | JobPhase::Cancelled)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobUpdate {
    pub id: String,
    pub kind: JobKind,
    pub title: String,
    pub phase: JobPhase,
    /// 0.0..=1.0, None while indeterminate.
    pub progress: Option<f32>,
    pub page: Option<u32>,
    pub pages: Option<u32>,
    pub error: Option<AppError>,
    /// Filled in as scan pages finish.
    pub scanned: Vec<ScannedPage>,
    pub elapsed_ms: u64,
}

/// What a protocol crate reports while it works. The engine turns it into `JobUpdate`.
#[derive(Debug, Clone)]
pub struct Progress {
    pub phase: JobPhase,
    pub progress: Option<f32>,
    pub page: Option<u32>,
    pub pages: Option<u32>,
}

/// Handed to every long operation. Sending progress never blocks; dropping the receiver is fine.
#[derive(Debug, Clone)]
pub struct JobCtx {
    pub cancel: CancellationToken,
    pub progress: mpsc::UnboundedSender<Progress>,
    /// Sides of paper this job has put out so far, as the machine counts them; `None` when it
    /// cannot be told. A print stays only a few pages ahead of it.
    pub paper: Option<watch::Receiver<Option<u32>>>,
}

impl JobCtx {
    pub fn new() -> (Self, mpsc::UnboundedReceiver<Progress>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self { cancel: CancellationToken::new(), progress: tx, paper: None }, rx)
    }
    pub fn with_paper(&self, paper: watch::Receiver<Option<u32>>) -> Self {
        Self { paper: Some(paper), ..self.clone() }
    }
    pub fn report(&self, phase: JobPhase, progress: Option<f32>, page: Option<u32>, pages: Option<u32>) {
        let _ = self.progress.send(Progress { phase, progress, page, pages });
    }
}

// ------------------------------------------------------------ diagnostics ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckId {
    HostNetwork,
    SameSubnet,
    PrinterReachable,
    /// The saved printer moved to another IP (DHCP).
    AddressChanged,
    DeviceState,
    PrintPort,
    ScanPort,
    Spooler,
    Driver,
    Queue,
    PortAddress,
    ScannerDriver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckOutcome {
    Running,
    Pass,
    Warn,
    Fail,
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FixId {
    WakePrinter,
    Rediscover,
    RestartSpooler,
    ClearQueue,
    SetPrinterOnline,
    RepairPort,
    RunSetup,
    OpenWifiSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckResult {
    pub id: CheckId,
    pub outcome: CheckOutcome,
    /// Facts for the UI to interpolate or show verbatim (IP, port, job count...).
    pub detail: Option<String>,
    pub fix: Option<FixId>,
    pub elapsed_ms: u32,
}

// ----------------------------------------------------------------- setup ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SetupStepId {
    FindPrinter,
    FindDriver,
    InstallDriver,
    CreatePort,
    AddPrinter,
    InstallScanner,
    SetDefault,
    Verify,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupStep {
    pub id: SetupStepId,
    pub outcome: CheckOutcome,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupRequest {
    pub printer: Printer,
    pub set_default: bool,
    /// Folder or .exe/.inf the user picked when no driver could be found automatically.
    pub driver_path: Option<PathBuf>,
}

// ---------------------------------------------------------------- errors ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    /// No answer at all: off, other network, wrong IP.
    Unreachable,
    Timeout,
    ConnectionLost,
    /// Another client is using the scanner/printer.
    Busy,
    NoPaper,
    PaperJam,
    CoverOpen,
    NoToner,
    /// The device answered with something we do not understand; `detail` has the bytes.
    Protocol,
    UnsupportedFile,
    CorruptFile,
    PasswordProtected,
    FileAccess,
    DriverMissing,
    /// UAC refused or no admin rights.
    NeedsAdmin,
    NotSupportedHere,
    Cancelled,
    Internal,
}

/// The UI translates `code`; `detail` is technical and goes in the "details" fold and the report.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    pub code: ErrorCode,
    pub detail: String,
}

impl AppError {
    pub fn new(code: ErrorCode, detail: impl Into<String>) -> Self {
        Self { code, detail: detail.into() }
    }
    pub fn cancelled() -> Self {
        Self::new(ErrorCode::Cancelled, "")
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.detail)
    }
}

impl std::error::Error for AppError {}

pub type Result<T, E = AppError> = std::result::Result<T, E>;

// -------------------------------------------------------------- settings ----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub printer: Option<Printer>,
    pub theme: Theme,
    pub save_dir: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { printer: None, theme: Theme::System, save_dir: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    System,
    Light,
    Dark,
}
