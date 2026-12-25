// The one place that knows whether there is a real engine behind the window.
import type {
  AppInfo,
  CheckResult,
  CopyRequest,
  DiscoveryEvent,
  DocumentInfo,
  ExportFormat,
  FixId,
  JobUpdate,
  NetworkInfo,
  Printer,
  PrinterStatus,
  PrintOptions,
  PrintRequest,
  ScannedPage,
  ScanRequest,
  Settings,
  SetupRequest,
  SetupStep,
} from './types';

export interface Events {
  discovery: DiscoveryEvent;
  status: PrinterStatus;
  network: NetworkInfo;
  job: JobUpdate;
  check: CheckResult;
  'checks-done': null;
  'setup-step': SetupStep;
  /** From 0 to 1. */
  'report-progress': number;
  /** Dropped on the window, shared from another app, or given on the command line. */
  'open-file': { paths: string[] };
  /** Files hover over the window. */
  'drag-hover': boolean;
}

export interface Api {
  on<K extends keyof Events>(name: K, handler: (payload: Events[K]) => void): void;
  appInfo(): Promise<AppInfo>;
  getSettings(): Promise<Settings>;
  saveSettings(settings: Settings): Promise<void>;
  startDiscovery(): Promise<void>;
  stopDiscovery(): Promise<void>;
  probePrinter(ip: string): Promise<Printer>;
  selectPrinter(printer: Printer): Promise<void>;
  refreshStatus(): Promise<void>;
  getNetworkInfo(): Promise<NetworkInfo>;
  /** Android: ask for the permission that reveals the Wi-Fi name. */
  requestWifiName(): Promise<void>;
  /** Shows the system's file chooser; empty when the user backs out. */
  pickFiles(): Promise<string[]>;
  documentInfo(path: string, password: string | null): Promise<DocumentInfo>;
  cancelDocument(): Promise<void>;
  documentPreview(path: string, page: number, maxPx: number): Promise<Blob>;
  startPrint(request: PrintRequest): Promise<string>;
  startScan(request: ScanRequest): Promise<string>;
  startCopy(request: CopyRequest): Promise<string>;
  printScanned(pageIds: string[], options: PrintOptions): Promise<string>;
  /** What still runs when the page is opened. */
  runningJobs(): Promise<JobUpdate[]>;
  cancelJob(id: string): Promise<void>;
  pageImage(pageId: string, maxPx: number): Promise<Blob>;
  /** A side of a card that has been scanned and not printed yet. */
  cardPreview(side: 'front' | 'back'): Promise<Blob>;
  rotatePage(pageId: string): Promise<ScannedPage>;
  deletePage(pageId: string): Promise<void>;
  /** Asks where to save where that is customary. Resolves to a readable place, or null when cancelled. */
  saveScan(pageIds: string[], format: ExportFormat, name: string): Promise<string | null>;
  shareScan(pageIds: string[], format: ExportFormat, name: string): Promise<void>;
  startDiagnostics(): Promise<void>;
  applyFix(fix: FixId): Promise<void>;
  startSetup(request: SetupRequest): Promise<string>;
  pickDriver(): Promise<string | null>;
  openDriverPage(): Promise<void>;
  exportReport(): Promise<string | null>;
  /** Shows the file that was saved last in its folder. */
  openSaved(): Promise<void>;
  /** These pages as a new PDF; null when the user backs out. */
  exportDocument(path: string, pages: number[], name: string): Promise<string | null>;
  /** They are put away: copies that were made of them can go. */
  closeDocuments(paths: string[]): Promise<void>;
  /** Android: can other apps print through us? null when the system does not say. */
  printServiceEnabled(): Promise<boolean | null>;
  openPrintServiceSettings(): Promise<void>;
  /** The first screen is on display. */
  ready(): Promise<void>;
}

declare const __MOCK__: boolean;

export async function connect(): Promise<Api> {
  if ('__TAURI_INTERNALS__' in window) return (await import('./tauri')).create();
  if (__MOCK__) return (await import('./mock')).create();
  throw new Error('no engine');
}
