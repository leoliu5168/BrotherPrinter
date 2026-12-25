// Everything the screens share. Screens read it, the engine's events write it.
import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import type { Batch } from './batches';
import { connect, type Api } from './api';
import { jobKindCopy, toAppError } from './copy';
import type {
  AppError,
  AppInfo,
  CheckId,
  CheckResult,
  CopySettings,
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
  Sides,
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
  /** The password window is open for it, also while a password is being tried. */
  asking: boolean;
  since: number;
  /** It needed a password, so a copy without one can be of use. */
  unlocked: boolean;
  /** Pages the user has taken out of this print. The file itself stays as it is. */
  removed: number[];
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
  /** For printing documents. Never remembered: one side unless asked for. */
  sides = $state<Sides>('one');
  pages = $state<ScannedPage[]>([]);
  /** Resolution asked for with the latest scan. */
  askedDpi = 0;
  /** Pages that have been saved or shared as they are. */
  kept = new SvelteSet<string>();
  /** Printing on both sides, one stack after the other: what is left. */
  batch = $state<{
    left: Batch[];
    /** What has gone out so far, and the jobs of the latest portion. */
    sent: Batch[];
    jobs: string[];
    failed: boolean;
    /** Shows how the paper goes back. */
    ask: boolean;
    options: PrintOptions;
  } | null>(null);
  /** Counts scans for copies, so that a new one is never shown as an old picture. */
  copySeen = 0;
  /** A two-sided copy: the step that runs, or that waits for the user. */
  copying = $state<{
    step: 'front' | 'back' | 'print' | 'finish';
    upsideDown: [boolean, boolean];
    /** The scan of this step is over; what follows is printing. */
    scanned: boolean;
    job: string | null;
    failed: boolean;
    ask: boolean;
    request: CopySettings;
    over: 'long' | 'short';
  } | null>(null);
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
  notice = $state<{ text: string; error: AppError | null; place: boolean } | null>(null);
  /** The report: how far it is while it is written, then where it lies. */
  report = $state<{ progress: number; place: string | null } | null>(null);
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
    api.on('report-progress', (part) => {
      if (this.report && this.report.place === null) this.report.progress = Math.max(this.report.progress, part);
    });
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
    // What still runs from before is shown, so that it can be stopped.
    for (const j of await api.runningJobs().catch(() => [])) this.#job(j);
    if (!this.printer) this.choose();
    else void api.getNetworkInfo().catch(() => {});
  }

  go(screen: Screen) {
    this.screen = screen;
    this.choosing = false;
  }

  /** place: the text says where something was saved, and a tap leads there. */
  tell(text: string, error: AppError | null = null, place = false) {
    clearTimeout(this.#noticeTimer);
    this.notice = { text, error, place };
    this.#noticeTimer = window.setTimeout(() => (this.notice = null), error || place ? 9000 : 4500);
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
    if (update.phase === 'processing' && this.copying?.job === update.id) this.copying.scanned = true;
    if (isFinal(update)) {
      this.#settle(update);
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
        asking: false,
        since: Date.now(),
        unlocked: false,
        removed: [],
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
        doc.unlocked = doc.asking;
        doc.asking = false;
      } catch (e) {
        doc.error = toAppError(e);
        doc.state = 'failed';
        doc.asking = false;
        if (doc.error.code === 'cancelled') this.close(doc);
        // We can open a protected PDF ourselves; a protected Office file only Office can.
        if (doc.error.code === 'passwordProtected' && /\.pdf$/i.test(doc.path)) {
          doc.state = 'locked';
          doc.asking = true;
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

  /** Works without any printer. 報告.docx -> 報告_PrinterModify.pdf */
  exporting = $state(false);
  async exportDoc(doc: OpenDoc) {
    if (!doc.info || this.exporting) return;
    this.exporting = true;
    const gone = new Set(doc.removed);
    const pages = Array.from({ length: doc.info.pages }, (_, i) => i + 1).filter((p) => !gone.has(p));
    const name = `${doc.name.replace(/\.[a-z0-9]{1,5}$/i, '')}_PrinterModify`;
    const place = await this.run(this.api.exportDocument(doc.info.path, pages, name));
    this.exporting = false;
    if (place) this.tell(`已存到 ${place}`, null, true);
  }

  close(doc: OpenDoc) {
    const at = this.docs.indexOf(doc);
    if (at < 0) return;
    if (doc.state === 'opening') void this.api.cancelDocument();
    // Its other side would come out for a file that is no longer here.
    if (this.batchOf(doc)) this.stopPrinting();
    this.docs.splice(at, 1);
    void this.api.closeDocuments([doc.path]).catch(() => {});
    if (this.current >= at && this.current > 0) this.current--;
  }

  /** Prints that are on their way or wait for their turn. */
  printing = $derived(this.active.filter((j) => j.kind === 'print'));
  stopPrinting() {
    this.batch = null;
    for (const j of this.printing) void this.run(this.api.cancelJob(j.id));
  }

  /**
   * The screen on which the key is pressed decides what happens now. Whatever another mode has left
   * running, waiting or half done ends here; nothing of it may come out later.
   */
  takeOver(kind: 'print' | 'copy' | 'scan') {
    if (kind !== 'print') this.batch = null;
    if (kind !== 'copy') this.copying = null;
    const old = this.active.filter((j) => j.kind !== kind);
    for (const j of old) void this.run(this.api.cancelJob(j.id));
    if (old[0]) this.tell(`已停止${jobKindCopy[old[0].kind]}${old[0].title ? `「${old[0].title}」` : ''}，改做${jobKindCopy[kind]}`);
  }

  /** All documents at once. The files themselves stay. Prints on their way are another matter: ask. */
  clearDocs() {
    if (this.docs.some((d) => d.state === 'opening')) void this.api.cancelDocument();
    void this.api.closeDocuments(this.docs.map((d) => d.path)).catch(() => {});
    this.docs = [];
    this.current = 0;
    this.batch = null;
  }

  // ----------------------------------------------------------- both sides ---

  /** Whether the two-sided print in progress is about this document. */
  batchOf(doc: OpenDoc | null) {
    const b = this.batch;
    return !!b && !!doc?.info && [...b.left, ...b.sent].some((x) => x.parts.some((p) => p.path === doc.info!.path));
  }
  startBatch(left: Batch[]) {
    // Both sides look the same, whatever is set meanwhile.
    this.batch = { left, sent: [], jobs: [], failed: false, ask: false, options: $state.snapshot(this.options) };
  }
  batchSent(jobs: string[]) {
    const b = this.batch;
    if (!b) return;
    const portion = b.left.shift()!;
    b.sent.push(portion);
    Object.assign(b, { jobs, failed: false, ask: false });
    // The second side stays until it is on the paper: it may have to be printed again.
    if (!b.left.length && !portion.reload) this.batch = null;
    else this.jobs.filter((j) => isFinal(j)).forEach((j) => this.#settle(j));
  }
  /** After a jam: both sides of that stack again, on new paper. */
  redoBatch() {
    const b = this.batch;
    if (!b) return;
    b.left.unshift(...b.sent.splice(b.sent.at(-1)?.reload ? -2 : -1));
    Object.assign(b, { jobs: [], failed: false });
  }

  async startCopy(request: CopySettings, sides: Sides) {
    this.takeOver('copy');
    this.copying = null;
    if (sides === 'one') return void (await this.run(this.api.startCopy({ ...request, upsideDown: [false, false], side: 'single', turned: false })));
    this.copying = { step: 'front', upsideDown: [false, false], scanned: false, job: null, failed: false, ask: false, request, over: sides };
    await this.copyStep();
  }
  async copyStep() {
    const c = this.copying;
    if (!c || c.job) return;
    c.ask = false;
    c.scanned = false;
    // The side that is printed first stands on its head when the other follows on its back.
    const first = c.request.card ? c.step === 'print' && c.request.card === 'bothSides' : c.step === 'back';
    const request = { ...$state.snapshot(c.request), upsideDown: $state.snapshot(c.upsideDown), side: c.step, turned: first && c.over === 'long' };
    const id = await this.run(this.api.startCopy(request));
    if (this.copying !== c) return;
    if (!id) {
      if (c.step === 'front') this.copying = null;
      else c.failed = true;
      return;
    }
    Object.assign(c, { job: id, failed: false });
    // It may have been quicker than its own number.
    const known = this.jobs.find((j) => j.id === id);
    if (known && isFinal(known)) this.#settle(known);
  }

  /** The back of the card once more, for instance because it had slipped. */
  scanBackAgain() {
    if (this.copying) Object.assign(this.copying, { step: 'back', upsideDown: [this.copying.upsideDown[0], false], ask: true, failed: false });
  }

  /** A job is over: what does the user have to do now? */
  #settle(j: JobUpdate) {
    const well = j.phase === 'done';
    const b = this.batch;
    if (b?.jobs.includes(j.id)) {
      if (!well) b.failed = true;
      else if (b.left[0]?.reload) b.ask = true;
      else if (!b.left.length) this.batch = null;
    }
    const c = this.copying;
    if (c?.job === j.id) {
      c.job = null;
      this.copySeen++;
      if (!well) {
        // Without a front there is nothing to go on with.
        if (c.step === 'front') this.copying = null;
        else c.failed = true;
      } else if (c.step === 'finish' || (c.step === 'print' && c.request.card === 'onePage')) this.copying = null;
      else Object.assign(c, { step: c.step === 'front' ? 'back' : c.step === 'back' && c.request.card ? 'print' : 'finish', ask: true });
    }
  }

  // -------------------------------------------------------- scanned pages ---

  /** Pages that are neither saved nor shared yet. */
  unsaved = $derived(this.pages.filter((p) => !this.kept.has(p.id)).length);

  /** Taken out by the user, with the place where each was. They come back until everything is cleared. */
  dropped = $state<{ page: ScannedPage; at: number }[]>([]);
  dropPages(ids: string[]) {
    const gone = new Set(ids);
    // From the end, so that each place counts what was still there.
    for (let i = this.pages.length - 1; i >= 0; i--) {
      if (gone.has(this.pages[i]!.id)) this.dropped.push({ page: this.pages.splice(i, 1)[0]!, at: i });
    }
  }
  restorePages() {
    for (const { page, at } of this.dropped.splice(0).reverse()) this.pages.splice(Math.min(at, this.pages.length), 0, page);
  }

  async clearPages() {
    const ids = [...this.pages, ...this.dropped.map((d) => d.page)].map((p) => p.id);
    this.pages = [];
    this.dropped = [];
    this.kept.clear();
    for (const id of ids) await this.api.deletePage(id).catch(() => {});
  }

  // --------------------------------------------------------------- dialogs ---

  /** Height of the page while something floats above it; the keyboard must not squeeze it. */
  held = $state(0);
  #holders = 0;
  #letGo = 0;
  hold() {
    clearTimeout(this.#letGo);
    if (this.#holders++ === 0 && !this.held) this.held = document.querySelector('.frame')?.clientHeight ?? 0;
  }
  release() {
    // The keyboard takes a moment to leave.
    if (--this.#holders === 0) this.#letGo = window.setTimeout(() => (this.held = 0), 450);
  }

  // ---------------------------------------------------------- diagnostics ---

  /** From anywhere: what is wrong? */
  diagnose() {
    this.go('settings');
    this.showChecks++;
    this.check();
  }

  async exportReport() {
    if (this.report && this.report.place === null) return;
    this.report = { progress: 0, place: null };
    const place = await this.run(this.api.exportReport());
    this.report = place ? { progress: 1, place } : null;
  }

  check() {
    this.checks.clear();
    this.checking = true;
    void this.run(this.api.startDiagnostics());
  }
}

export const app = new Store();
