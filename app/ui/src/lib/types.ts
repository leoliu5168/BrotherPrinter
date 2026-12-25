// Mirrors crates/bp-types/src/lib.rs by hand. Change both together.

// ---------------------------------------------------------------- printer ---

export type DiscoverySource = 'mdns' | 'snmpBroadcast' | 'subnetScan' | 'manual';

export interface Printer {
  /** Stable across DHCP changes: serial, else MAC, else IP. */
  id: string;
  name: string;
  model: string;
  ip: string;
  mac: string | null;
  serial: string | null;
  canPrint: boolean;
  canScan: boolean;
  source: DiscoverySource;
}

export type DiscoveryEvent =
  | { type: 'found'; printer: Printer }
  | { type: 'progress'; progress: number }
  | { type: 'done'; count: number };

export type DeviceState = 'ready' | 'sleeping' | 'warmingUp' | 'printing' | 'attention' | 'offline' | 'unknown';

export type AlertCode =
  | 'lowPaper'
  | 'noPaper'
  | 'lowToner'
  | 'noToner'
  | 'coverOpen'
  | 'paperJam'
  | 'serviceRequested'
  | 'drumEndSoon'
  | 'other';

export type Severity = 'info' | 'warning' | 'error';

export interface Alert {
  code: AlertCode;
  severity: Severity;
}

export type SupplyLevel = 'ok' | 'low' | 'empty' | 'unknown';

export interface Supply {
  /** null when the device only reports ok/low/empty; never guess a number. */
  percent: number | null;
  level: SupplyLevel;
}

export interface PrinterStatus {
  state: DeviceState;
  /** Text on the machine's own LCD, e.g. "Deep Sleep". */
  panelText: string | null;
  alerts: Alert[];
  toner: Supply;
  drum: Supply;
  pageCount: number | null;
  firmware: string | null;
  uptimeSecs: number | null;
  latencyMs: number | null;
  /** Unix milliseconds. */
  updatedAt: number;
}

export interface WifiLink {
  ssid: string | null;
  /** 0..=100 */
  signal: number | null;
  /** "2.4 GHz" / "5 GHz" / "6 GHz" */
  band: string | null;
  ip: string | null;
}

export interface NetworkInfo {
  printer: WifiLink;
  host: WifiLink;
  /** null when it cannot be determined. */
  sameSubnet: boolean | null;
  /** Set when the host SSID needs a permission the user has not granted (Android location). */
  hostSsidNeedsPermission: boolean;
}

// ------------------------------------------------------------------- jobs ---

export type PaperSize = 'a4' | 'a5' | 'a6' | 'b5' | 'letter' | 'legal';
export type PrintQuality = 'draft' | 'normal' | 'fine';
export type FitMode = 'fit' | 'actual';

export interface PrintOptions {
  paper: PaperSize;
  quality: PrintQuality;
  copies: number;
  fit: FitMode;
  /** 1-based page numbers in print order; empty means all. */
  pages: number[];
  turned?: boolean;
  /** -50..=50; positive prints darker. */
  darkness: number;
}

export interface PrintRequest {
  path: string;
  title: string;
  options: PrintOptions;
}

export type DocumentKind = 'pdf' | 'image' | 'word' | 'powerPoint' | 'excel' | 'text';
export type Fidelity = 'exact' | 'approximate';

export interface DocumentInfo {
  /** What to preview and print: the file itself, or the PDF an Office file was converted to. */
  path: string;
  /** The file the user picked. */
  sourcePath: string;
  title: string;
  pages: number;
  kind: DocumentKind;
  fidelity: Fidelity;
}

export type ScanColor = 'color' | 'gray' | 'blackWhite';
export type ScanRoute = 'auto' | 'direct' | 'osDriver';

export interface ScanRequest {
  /** 100 / 150 / 200 / 300 / 600 */
  dpi: number;
  color: ScanColor;
  paper: PaperSize;
  /** 0..=100, 50 is neutral. */
  brightness: number;
  contrast: number;
  route: ScanRoute;
}

export interface ScannedPage {
  id: string;
  path: string;
  width: number;
  height: number;
  dpi: number;
  bytes: number;
}

export type ExportFormat = 'pdf' | 'pdfSmall' | 'jpg' | 'png';
/** What the user can pick; the small PDF is our own choice when a file is to be sent. */
export type SaveFormat = Exclude<ExportFormat, 'pdfSmall'>;

export interface CopyRequest {
  copies: number;
  paper: PaperSize;
  quality: PrintQuality;
  darkness: number;
  /** 25..=400 */
  zoomPercent: number;
  /** An identity card instead of a sheet: where its two sides go. */
  card: CardCopy | null;
  /** Front and back of a card: which of them lay the wrong way round. */
  upsideDown: [boolean, boolean];
  side: CopySide;
  turned: boolean;
}

export type CardCopy = 'onePage' | 'bothSides' | 'oneSide';

/** What the user sets; the steps for both sides are up to the app. */
export type CopySettings = Omit<CopyRequest, 'side' | 'turned' | 'upsideDown'>;

/** Both sides take three steps: front of the original, its back, and the paper put back. */
export type CopySide = 'single' | 'front' | 'back' | 'print' | 'finish';

/** On which side of the sheet; long and short: over which edge it is turned. */
export type Sides = 'one' | 'long' | 'short';

export type JobKind = 'print' | 'scan' | 'copy' | 'setup';

export type JobPhase =
  | 'queued'
  | 'waking'
  | 'connecting'
  | 'rendering'
  | 'sending'
  | 'scanning'
  | 'processing'
  | 'done'
  | 'failed'
  | 'cancelled';

export interface JobUpdate {
  id: string;
  kind: JobKind;
  title: string;
  phase: JobPhase;
  /** 0..=1, null while indeterminate. */
  progress: number | null;
  page: number | null;
  pages: number | null;
  error: AppError | null;
  /** Filled in as scan pages finish. */
  scanned: ScannedPage[];
  elapsedMs: number;
}

// ------------------------------------------------------------ diagnostics ---

export type CheckId =
  | 'hostNetwork'
  | 'sameSubnet'
  | 'printerReachable'
  | 'addressChanged'
  | 'deviceState'
  | 'printPort'
  | 'scanPort'
  | 'spooler'
  | 'driver'
  | 'queue'
  | 'portAddress'
  | 'scannerDriver';

export type CheckOutcome = 'running' | 'pass' | 'warn' | 'fail' | 'skipped';

export type FixId =
  | 'wakePrinter'
  | 'rediscover'
  | 'restartSpooler'
  | 'clearQueue'
  | 'setPrinterOnline'
  | 'repairPort'
  | 'runSetup'
  | 'openWifiSettings';

export interface CheckResult {
  id: CheckId;
  outcome: CheckOutcome;
  /** Facts for the UI to show verbatim (IP, port, job count...). */
  detail: string | null;
  fix: FixId | null;
  elapsedMs: number;
}

// ----------------------------------------------------------------- setup ----

export type SetupStepId =
  | 'findPrinter'
  | 'findDriver'
  | 'installDriver'
  | 'createPort'
  | 'addPrinter'
  | 'installScanner'
  | 'setDefault'
  | 'verify';

export interface SetupStep {
  id: SetupStepId;
  outcome: CheckOutcome;
  detail: string | null;
}

export interface SetupRequest {
  printer: Printer;
  setDefault: boolean;
  /** Folder or .exe/.inf the user picked when no driver could be found automatically. */
  driverPath: string | null;
}

// ---------------------------------------------------------------- errors ----

export type ErrorCode =
  | 'unreachable'
  | 'timeout'
  | 'connectionLost'
  | 'busy'
  | 'noPaper'
  | 'paperJam'
  | 'coverOpen'
  | 'noToner'
  | 'protocol'
  | 'unsupportedFile'
  | 'corruptFile'
  | 'passwordProtected'
  | 'fileAccess'
  | 'driverMissing'
  | 'needsAdmin'
  | 'notSupportedHere'
  | 'cancelled'
  | 'internal';

export interface AppError {
  code: ErrorCode;
  /** Technical; shown in a fold and in the report only. */
  detail: string;
}

// -------------------------------------------------------------- settings ----

export type Theme = 'system' | 'light' | 'dark';

export interface Settings {
  printer: Printer | null;
  theme: Theme;
  saveDir: string | null;
}

export interface AppInfo {
  version: string;
  os: 'windows' | 'android' | 'linux';
  canSetup: boolean;
  canOsScan: boolean;
}
