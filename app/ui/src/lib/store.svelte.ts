// Everything the screens share. Screens read it, the engine's events write it.
import { SvelteMap } from 'svelte/reactivity';
import { connect, type Api } from './api';
import { toAppError } from './copy';
import type {
  AppError,
  AppInfo,
  CheckId,
  CheckResult,
  DocumentInfo,
  JobUpdate,
  NetworkInfo,
  Printer,
  PrinterStatus,
  PrintOptions,
  ScannedPage,
  Settings,
  SetupStep,
  SetupStepId,
} from './types';

export type Screen = 'home' | 'print' | 'copy' | 'scan' | 'setup' | 'settings';

export interface JobView extends JobUpdate {
  /** When the current phase began, for "why does this take so long". */
  since: number;
}

export interface OpenDoc {
  path: string;
  name: string;
  /** locked: a PDF that needs its password. */
  state: 'opening' | 'locked' | 'ready' | 'failed';
  /** For the next attempt only; the engine remembers one that fits. */
  password: string | null;
  wrongPassword: boolean;
  since: number;
  info: DocumentInfo | null;
  error: AppError | null;
}

const FINAL = new Set(['done', 'failed', 'cancelled']);
export const isFinal = (job: JobUpdate) => FINAL.has(job.phase);

export const defaultOptions = (): PrintOptions => ({
  paper: 'a4',
  quality: 'normal',
  copies: 1,
  fit: 'fit',
  pages: [],
  darkness: 0,
});

class Store {
  api!: Api;
  info = $state<AppInfo>({ version: '', os: 'windows', canSetup: false, canOsScan: false });
  settings = $state<Settings>({ printer: null, theme: 'system', saveDir: null });
  screen = $state<Screen>('home');
  /** Choosing a printer covers every screen until there is one. */
  choosing = $state(false);
  started = $state(false);

  status = $state<PrinterStatus | null>(null);
  network = $state<NetworkInfo | null>(null);

  printers = $state<Printer[]>([]);
  searching = $state(false);
  searchProgress = $state(0);

  jobs = $state<JobView[]>([]);
  docs = $state<OpenDoc[]>([]);
  current = $state(0);
  options = $state<PrintOptions>(defaultOptions());
  pages = $state<ScannedPage[]>([]);
  /** Resolution asked for with the latest scan. */
  askedDpi = 0;
  /** Bumped when a page's picture changes under the same id. */
  revision = new SvelteMap<string, number>();

  checks = new SvelteMap<CheckId, CheckResult>();
  checking = $state(false);
  checkedAt = $state(0);
  /** Counts requests to bring the checks into view. */
  showChecks = $state(0);
  steps = new SvelteMap<SetupStepId, SetupStep>();
  setupJob = $state<string | null>(null);

  dragging = $state(false);
  /** Android: whether other apps can print through us. undefined = not asked yet. */
  printService = $state<boolean | null | undefined>(undefined);
  notice = $state<{ text: string; error: AppError | null } | null>(null);
  now = $state(Date.now());

  printer = $derived(this.settings.printer);
  doc = $derived(this.docs[this.current] ?? null);
  active = $derived(this.jobs.filter((j) => !isFinal(j) && j.kind !== 'setup'));
  /** The job shown on the machine and in the strip: the one running, else the latest result. */
  shown = $derived(
    this.active.find((j) => j.phase !== 'queued') ?? this.active[0] ?? this.jobs.findLast((j) => j.kind !== 'setup') ?? null,
  );
  waiting = $derived(this.active.length > 0 || this.docs.some((d) => d.state === 'opening') || this.checking || !!this.setupJob);
  android = $derived(this.info.os === 'android');

  #noticeTimer = 0;

  async start() {
    const api = (this.api = await connect());
    api.on('discovery', (e) => {
      if (e.type === 'found') {
        const at = this.printers.findIndex((p) => p.id === e.printer.id);
        if (at >= 0) this.printers[at] = e.printer;
        else this.printers.push(e.printer);
        // The engine follows our printer to a new address by itself; show the same.
        if (this.printer?.id === e.printer.id) this.settings.printer = e.printer;
      } else if (e.type === 'progress') this.searchProgress = e.progress;
      else this.searching = false;
    });
    api.on('status', (s) => (this.status = s));
    api.on('network', (n) => (this.network = n));
    api.on('job', (j) => this.#job(j));
    api.on('check', (c) => this.checks.set(c.id, c));
    api.on('checks-done', () => {
      this.checking = false;
      this.checkedAt = Date.now();
    });
    api.on('setup-step', (s) => this.steps.set(s.id, s));
    api.on('open-file', (e) => this.open(e.paths));
    api.on('drag-hover', (over) => (this.dragging = over));
    [this.info, this.settings] = await Promise.all([api.appInfo(), api.getSettings()]);
    this.started = true;
    if (this.info.os === 'android') {
      this.checkPrintService();
      // It is switched on in the system's settings: look again on the way back.
      document.addEventListener('visibilitychange', () => {
        if (!document.hidden) this.checkPrintService();
      });
    }
    if (!this.printer) this.choose();
    else void api.getNetworkInfo().catch(() => {});
  }

  go(screen: Screen) {
    this.screen = screen;
    this.choosing = false;
  }

  tell(text: string, error: AppError | null = null) {
    clearTimeout(this.#noticeTimer);
    this.notice = { text, error };
    this.#noticeTimer = window.setTimeout(() => (this.notice = null), error ? 9000 : 4500);
  }

  /** Runs something that may fail and says so in plain words. */
  async run<T>(work: Promise<T>): Promise<T | undefined> {
    try {
      return await work;
    } catch (e) {
      const error = toAppError(e);
      if (error.code !== 'cancelled') this.tell('', error);
      return undefined;
    }
  }

  #job(update: JobUpdate) {
    const at = this.jobs.findIndex((j) => j.id === update.id);
    const old = this.jobs[at];
    const view: JobView = { ...update, since: old?.phase === update.phase ? old.since : Date.now() };
    if (at >= 0) this.jobs[at] = view;
    else {
      // An old failure must not come back once the next job is through.
      this.jobs = [...this.jobs.filter((j) => !isFinal(j)), view];
    }
    if (isFinal(update)) {
      if (update.kind === 'scan' && update.scanned.length) {
        this.pages.push(...update.scanned);
        const dpi = update.scanned[0]!.dpi;
        if (dpi < this.askedDpi) this.tell(`這台機器實際以 ${dpi} dpi 掃描，這是它回報的上限`);
      }
      if (update.id === this.setupJob) this.setupJob = null;
      if (this.jobs.length > 20) this.jobs.splice(0, this.jobs.length - 20);
      if (update.phase !== 'failed') setTimeout(() => this.dismiss(update.id), 6000);
    }
  }

  dismiss(id: string) {
    const at = this.jobs.findIndex((j) => j.id === id && isFinal(j));
    if (at >= 0) this.jobs.splice(at, 1);
  }

  checkPrintService() {
    this.api.printServiceEnabled().then(
      (on) => (this.printService = on),
      () => (this.printService = null),
    );
  }

  // ------------------------------------------------------------- printers ---

  choose() {
    this.choosing = true;
    this.search();
  }

  search() {
    this.printers = [];
    this.searchProgress = 0;
    this.searching = true;
    void this.run(this.api.startDiscovery());
  }

  async use(printer: Printer) {
    this.settings.printer = printer;
    this.status = null;
    this.network = null;
    this.choosing = false;
    this.searching = false;
    void this.api.stopDiscovery();
    await this.run(this.api.selectPrinter(printer));
  }

  // ------------------------------------------------------------ documents ---

  async pick() {
    const paths = await this.run(this.api.pickFiles());
    if (paths?.length) this.open(paths);
  }

  open(paths: string[]) {
    if (!paths.length) return;
    this.dragging = false;
    this.go('print');
    const fresh = paths.map(
      (path): OpenDoc => ({
        path,
        name: path.split(/[\\/]/).pop() || path,
        state: 'opening',
        password: null,
        wrongPassword: false,
        since: Date.now(),
        info: null,
        error: null,
      }),
    );
    const first = this.docs.length;
    this.docs.push(...fresh);
    this.current = first;
    this.options.pages = [];
    void this.#load();
  }

  #loading = false;
  /** One after the other: converting is heavy, and the engine does one document at a time. */
  async #load() {
    if (this.#loading) return;
    this.#loading = true;
    for (;;) {
      const doc = this.docs.find((d) => d.state === 'opening');
      if (!doc) break;
      doc.since = Date.now();
      try {
        const info = await this.api.documentInfo(doc.path, doc.password);
        doc.info = info;
        doc.name = info.title;
        doc.state = 'ready';
      } catch (e) {
        doc.error = toAppError(e);
        doc.state = 'failed';
        if (doc.error.code === 'cancelled') this.close(doc);
        // We can open a protected PDF ourselves; a protected Office file only Office can.
        if (doc.error.code === 'passwordProtected' && /\.pdf$/i.test(doc.path)) {
          doc.state = 'locked';
          doc.wrongPassword = doc.password !== null;
        }
      }
      doc.password = null;
    }
    this.#loading = false;
  }

  unlock(doc: OpenDoc, password: string) {
    doc.password = password;
    doc.state = 'opening';
    void this.#load();
  }

  close(doc: OpenDoc) {
    const at = this.docs.indexOf(doc);
    if (at < 0) return;
    if (doc.state === 'opening') void this.api.cancelDocument();
    this.docs.splice(at, 1);
    if (this.current >= at && this.current > 0) this.current--;
  }

  // ---------------------------------------------------------- diagnostics ---

  /** From anywhere: what is wrong? */
  diagnose() {
    this.go('settings');
    this.showChecks++;
    this.check();
  }

  check() {
    this.checks.clear();
    this.checking = true;
    void this.run(this.api.startDiagnostics());
  }
}

export const app = new Store();
