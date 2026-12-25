// A stand-in engine with realistic timing, for the browser and for tests. Never shipped.
// ?scenario=ready|deepSleep|noPaper|jam|coverOpen|offline|noPrinter|firstRun|lowToner|driverMissing&os=android|windows&theme=dark&speed=5
import type { Api, Events } from './api';
import type { CheckId, CheckOutcome, FixId, JobPhase, JobUpdate, NetworkInfo, Printer, PrinterStatus, ScannedPage, Settings, SetupStepId } from './types';

const query = new URLSearchParams(location.search);
const scenario = query.get('scenario') ?? 'ready';
const android = query.get('os') === 'android';
const speed = Number(query.get('speed') ?? 1);
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms / speed));

const printer: Printer = {
  id: 'E73999A1N000042',
  name: 'Brother DCP-1610W',
  model: 'DCP-1610W',
  ip: '192.168.1.23',
  mac: '30:05:5C:12:34:56',
  serial: 'E73999A1N000042',
  canPrint: true,
  canScan: true,
  source: 'snmpBroadcast',
};

function picture(width: number, height: number, draw: (c: CanvasRenderingContext2D) => void, type = 'image/png'): Promise<Blob> {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const c = canvas.getContext('2d')!;
  c.fillStyle = '#fff';
  c.fillRect(0, 0, width, height);
  draw(c);
  return new Promise((r) => canvas.toBlob((b) => r(b!), type, 0.85));
}

const letter = (title: string, n: number, wide: boolean, size: number) => {
  const [w, h] = wide ? [size, Math.round(size * 0.5625)] : [Math.round(size * 0.7071), size];
  return picture(w, h, (c) => {
    const u = w / 100;
    c.fillStyle = '#1b1f20';
    c.font = `600 ${u * (wide ? 5 : 4)}px sans-serif`;
    c.fillText(title, u * 10, u * 14, u * 80);
    c.font = `${u * 2}px sans-serif`;
    c.fillText(`第 ${n} 頁`, u * 10, u * 19);
    c.fillStyle = '#8a9392';
    for (let y = 26; y < (wide ? 48 : 122); y += 3.4) c.fillRect(u * 10, u * y, u * (66 + ((y * 7 + n * 13) % 14)), u * 1.1);
    if (n % 3 === 1 && !wide) {
      const g = c.createLinearGradient(0, u * 60, u * 90, u * 90);
      g.addColorStop(0, '#3a6f8f');
      g.addColorStop(1, '#e6b04c');
      c.fillStyle = g;
      c.fillRect(u * 10, u * 60, u * 80, u * 32);
    }
  });
};

export function create(): Api {
  const handlers = new Map<string, ((p: never) => void)[]>();
  const emit = <K extends keyof Events>(name: K, payload: Events[K]) => handlers.get(name)?.forEach((h) => h(payload as never));

  let settings: Settings = {
    printer: scenario === 'firstRun' || scenario === 'noPrinter' ? null : printer,
    theme: (query.get('theme') as Settings['theme']) ?? 'light',
    saveDir: null,
  };
  const status: PrinterStatus = {
    state: 'ready',
    panelText: 'Stack Copies:01 Ready',
    alerts: [],
    toner: { percent: 62, level: 'ok' },
    drum: { percent: 87, level: 'ok' },
    pageCount: 1534,
    firmware: '1.08',
    uptimeSecs: 8123,
    latencyMs: 14,
    updatedAt: Date.now(),
  };
  const set = (part: Partial<PrinterStatus>) => {
    Object.assign(status, part, { updatedAt: Date.now() });
    if (settings.printer) emit('status', structuredClone(status));
  };
  if (scenario === 'deepSleep') Object.assign(status, { state: 'sleeping', panelText: 'Stack Copies:01 Deep Sleep' });
  if (scenario === 'noPaper') Object.assign(status, { state: 'attention', panelText: 'No Paper', alerts: [{ code: 'noPaper', severity: 'error' }] });
  if (scenario === 'jam') Object.assign(status, { state: 'attention', panelText: 'Paper Jam', alerts: [{ code: 'paperJam', severity: 'error' }] });
  if (scenario === 'coverOpen') Object.assign(status, { state: 'attention', panelText: 'Cover is Open', alerts: [{ code: 'coverOpen', severity: 'error' }] });
  if (scenario === 'lowToner') Object.assign(status, { alerts: [{ code: 'lowToner', severity: 'warning' }], toner: { percent: null, level: 'low' }, drum: { percent: null, level: 'unknown' } });
  if (scenario === 'offline') Object.assign(status, { state: 'offline', panelText: null, latencyMs: null, toner: { percent: null, level: 'unknown' }, drum: { percent: null, level: 'unknown' }, pageCount: null });
  const network: NetworkInfo = {
    printer: { ssid: scenario === 'lowToner' ? null : '我家 2.4G', signal: null, band: scenario === 'lowToner' ? null : '2.4 GHz', ip: printer.ip },
    host: { ssid: android ? null : '我家 5G', signal: 82, band: '5 GHz', ip: '192.168.1.40' },
    sameSubnet: scenario === 'offline' ? false : true,
    hostSsidNeedsPermission: android,
  };

  type Step = [JobPhase, number, boolean?];
  let nth = 0;
  const cancelled = new Set<string>();
  const scans = new Map<string, ScannedPage & { turns: number }>();
  function job(kind: JobUpdate['kind'], title: string, script: Step[], end?: (u: JobUpdate) => void): string {
    const id = `job-${++nth}`;
    const began = Date.now();
    const u: JobUpdate = { id, kind, title, phase: 'queued', progress: null, page: null, pages: null, error: null, scanned: [], elapsedMs: 0 };
    const send = (part: Partial<JobUpdate>) => emit('job', structuredClone(Object.assign(u, part, { elapsedMs: Date.now() - began })));
    void (async () => {
      send({});
      for (const [phase, ms, counts] of script) {
        if (phase === 'waking' && status.state !== 'sleeping') continue;
        const steps = counts ? 20 : 1;
        for (let i = 0; i < steps; i++) {
          if (cancelled.has(id)) {
            set({ state: 'ready', panelText: 'Stack Copies:01 Ready' });
            return send({ phase: 'cancelled', progress: null });
          }
          send({ phase, progress: counts ? i / steps : null });
          await sleep(ms / steps);
        }
        if (phase === 'waking') set({ state: 'ready', panelText: 'Stack Copies:01 Ready' });
      }
      if (scenario === 'offline') return send({ phase: 'failed', error: { code: 'unreachable', detail: '192.168.1.23:9100: connection timed out' } });
      end?.(u);
      send({ phase: 'done', progress: 1 });
    })();
    return id;
  }

  setTimeout(() => {
    if (settings.printer) emit('status', structuredClone(status));
  }, 120 / speed);
  addEventListener('mock-open', (e) => emit('open-file', { paths: (e as CustomEvent<string[]>).detail }));

  let stopDocument = () => {};
  const checks: [CheckId, CheckOutcome, string | null, FixId | null][] =
    scenario === 'offline'
      ? [
          ['hostNetwork', 'pass', '192.168.1.40', null],
          ['sameSubnet', 'pass', '192.168.1.40 / 192.168.1.23', null],
          ['printerReachable', 'fail', '192.168.1.23', 'rediscover'],
          ['addressChanged', 'fail', '192.168.1.23 → 192.168.1.57', 'rediscover'],
          ['deviceState', 'skipped', null, null],
          ['printPort', 'skipped', null, null],
          ['scanPort', 'skipped', null, null],
          ['spooler', 'pass', null, null],
          ['driver', 'pass', 'Brother DCP-1610W series', null],
          ['queue', 'warn', '3 個工作', 'clearQueue'],
          ['portAddress', 'fail', '192.168.1.23 → 192.168.1.57', 'repairPort'],
          ['scannerDriver', 'warn', null, 'runSetup'],
        ]
      : [
          ['hostNetwork', 'pass', '192.168.1.40', null],
          ['sameSubnet', 'pass', '192.168.1.40 / 192.168.1.23', null],
          ['printerReachable', 'pass', '192.168.1.23, 14 ms', null],
          ['addressChanged', 'pass', '192.168.1.23', null],
          ['deviceState', 'pass', status.panelText, status.state === 'sleeping' ? 'wakePrinter' : null],
          ['printPort', 'pass', '9100', null],
          ['scanPort', 'pass', '54921', null],
          ['spooler', 'pass', null, null],
          ['driver', 'pass', 'Brother DCP-1610W series', null],
          ['queue', 'pass', null, null],
          ['portAddress', 'pass', '192.168.1.23', null],
          ['scannerDriver', 'pass', null, null],
        ];

  return {
    on(name, handler) {
      handlers.set(name, [...(handlers.get(name) ?? []), handler as never]);
    },
    appInfo: async () => ({ version: '0.1.0', os: android ? 'android' : 'windows', canSetup: !android, canOsScan: !android }),
    getSettings: async () => structuredClone(settings),
    saveSettings: async (s) => void (settings = s),
    async startDiscovery() {
      for (let i = 1; i <= 20; i++) {
        await sleep(200);
        emit('discovery', { type: 'progress', progress: i / 20 });
        if (i === 4 && scenario !== 'noPrinter') emit('discovery', { type: 'found', printer });
        if (i === 9 && scenario === 'firstRun') {
          emit('discovery', { type: 'found', printer: { ...printer, id: 'x', name: 'Brother HL-L2375DW', ip: '192.168.1.88', canScan: false } });
        }
      }
      emit('discovery', { type: 'done', count: 1 });
    },
    stopDiscovery: async () => {},
    async probePrinter() {
      await sleep(1200);
      if (scenario === 'noPrinter') throw { code: 'unreachable', detail: 'no answer from 192.168.1.9' };
      return printer;
    },
    async selectPrinter(p) {
      settings.printer = p;
      setTimeout(() => (emit('status', structuredClone(status)), emit('network', network)), 300);
    },
    refreshStatus: async () => set({}),
    async getNetworkInfo() {
      await sleep(250);
      emit('network', structuredClone(network));
      return network;
    },
    async requestWifiName() {
      network.host.ssid = '我家 5G';
      network.hostSsidNeedsPermission = false;
      emit('network', structuredClone(network));
    },
    pickFiles: async () => (query.get('pick') ?? '115年度業務計畫書（最終版）.docx').split('|'),
    async documentInfo(path, password) {
      const name = path.split('/').pop()!;
      const ext = name.split('.').pop()!.toLowerCase();
      const office = ['docx', 'pptx', 'xlsx', 'txt'].includes(ext);
      await new Promise<void>((resolve, reject) => {
        stopDocument = () => reject({ code: 'cancelled', detail: '' });
        void sleep(office ? 3500 : 350).then(resolve);
      });
      if (['doc', 'xls', 'ppt'].includes(ext)) throw { code: 'unsupportedFile', detail: 'pre-2007 Office format' };
      if (name.includes('密碼') && password !== '1234') throw { code: 'passwordProtected', detail: '' };
      const kind = ({ docx: 'word', pptx: 'powerPoint', xlsx: 'excel', txt: 'text', jpg: 'image', png: 'image' } as const)[ext as 'docx'] ?? 'pdf';
      return { path, sourcePath: path, title: name, pages: (kind as string) === 'image' ? 1 : Number(query.get('pages') ?? 12), kind, fidelity: office ? 'approximate' : 'exact' };
    },
    cancelDocument: async () => stopDocument(),
    async exportDocument(_path, _pages, name) {
      await sleep(900);
      return `下載/SwiftPrint/${name}.pdf`;
    },
    closeDocuments: async () => {},
    async documentPreview(path, page, maxPx) {
      await sleep(180);
      return letter(path.split('/').pop()!.replace(/\.\w+$/, ''), page, path.endsWith('pptx'), maxPx);
    },
    startPrint: async (r) => job('print', r.title, [['waking', 7000], ['connecting', 300], ['rendering', 200], ['sending', 9000, true]]),
    startScan: async (r) =>
      job('scan', '', [['waking', 7000], ['connecting', 500], ['scanning', 6000, true], ['processing', 500]], (u) => {
        // ?scans=200: a whole book at once.
        u.scanned = Array.from({ length: Number(query.get('scans') ?? 1) }, () => {
          const page = { id: `scan-${++nth}`, path: '', width: 2480, height: 3508, dpi: r.dpi, bytes: Math.round(2.3e6 * (r.dpi / 300) ** 2), turns: 0 };
          scans.set(page.id, page);
          return page;
        });
      }),
    startCopy: async (r) => {
      const scan: Step[] = r.side === 'finish' ? [] : [['scanning', 5000, true], ['processing', 400]];
      const print: Step[] = r.side === 'front' ? [] : [['sending', 4000, true]];
      return job('copy', '', [['waking', 7000], ['connecting', 500], ...scan, ...print]);
    },
    printScanned: async () => job('print', '', [['connecting', 300], ['sending', 5000, true]]),
    // ?left=1: a print of the time before the page was opened.
    runningJobs: async () => {
      if (query.get('left')) job('print', '上次的檔案.pdf', [['sending', 60000, true]]);
      return [];
    },
    cancelJob: async (id) => void cancelled.add(id),
    async pageImage(id, maxPx) {
      await sleep(80);
      const p = scans.get(id)!;
      const flat = await createImageBitmap(await letter('掃描的文件', Number(id.split('-')[1]), false, maxPx));
      const odd = p.turns % 2 === 1;
      return picture(odd ? flat.height : flat.width, odd ? flat.width : flat.height, (c) => {
        c.translate(c.canvas.width / 2, c.canvas.height / 2);
        c.rotate((p.turns * Math.PI) / 2);
        c.drawImage(flat, -flat.width / 2, -flat.height / 2);
      }, 'image/jpeg');
    },
    async cardPreview(side) {
      await sleep(120);
      return picture(860, 550, (c) => {
        c.fillStyle = '#fff';
        c.fillRect(0, 0, 860, 550);
        c.fillStyle = '#8fa39b';
        c.fillRect(side === 'front' ? 50 : 560, 90, 250, 340);
        c.fillStyle = '#222';
        c.font = '64px sans-serif';
        c.fillText(side === 'front' ? '證件正面' : '證件背面', side === 'front' ? 350 : 60, 150);
        for (let i = 0; i < 4; i++) c.fillRect(side === 'front' ? 350 : 60, 220 + i * 60, 400 - i * 50, 14);
      }, 'image/jpeg');
    },
    async rotatePage(id) {
      const p = scans.get(id)!;
      p.turns++;
      [p.width, p.height] = [p.height, p.width];
      return structuredClone(p);
    },
    deletePage: async (id) => void scans.delete(id),
    async saveScan(_ids, format, name) {
      await sleep(500);
      return android ? `下載/SwiftPrint/${name}.${format}` : `C:\\Users\\me\\Documents\\${name}.${format}`;
    },
    shareScan: async () => sleep(300),
    async startDiagnostics() {
      const list = checks.filter(([id]) => !android || !['spooler', 'driver', 'queue', 'portAddress', 'scannerDriver'].includes(id));
      for (const [id, outcome, detail, fix] of list) {
        emit('check', { id, outcome: 'running', detail: null, fix: null, elapsedMs: 0 });
        await sleep(280);
        emit('check', { id, outcome, detail, fix, elapsedMs: 280 });
      }
      emit('checks-done', null);
    },
    applyFix: async () => sleep(1500),
    async startSetup(r) {
      const missing = scenario === 'driverMissing' && !r.driverPath;
      const id = `job-${++nth}`;
      const u: JobUpdate = { id, kind: 'setup', title: r.printer.name, phase: 'processing', progress: null, page: null, pages: null, error: null, scanned: [], elapsedMs: 0 };
      void (async () => {
        await sleep(20);
        emit('job', { ...u });
        const ids: SetupStepId[] = ['findPrinter', 'findDriver', 'installDriver', 'createPort', 'addPrinter', 'installScanner', 'setDefault', 'verify'];
        for (const step of ids.filter((s) => r.setDefault || s !== 'setDefault')) {
          emit('setup-step', { id: step, outcome: 'running', detail: null });
          await sleep(700);
          if (missing && step === 'findDriver') {
            emit('setup-step', { id: step, outcome: 'fail', detail: null });
            return emit('job', { ...u, phase: 'failed', error: { code: 'driverMissing', detail: 'no INF for DCP-1610W' } });
          }
          emit('setup-step', { id: step, outcome: 'pass', detail: step === 'createPort' ? printer.ip : null });
        }
        emit('job', { ...u, phase: 'done' });
      })();
      return id;
    },
    pickDriver: async () => 'C:\\Users\\me\\Downloads\\DCP-1610W.exe',
    openDriverPage: async () => {},
    async exportReport() {
      for (let i = 1; i <= 10; i++) {
        await sleep(150);
        emit('report-progress', i / 10);
      }
      return '下載/SwiftPrint/SwiftPrint 診斷報告.txt';
    },
    openSaved: async () => {},
    printServiceEnabled: async () => query.get('service') === 'on',
    openPrintServiceSettings: async () => {},
    ready: async () => {},
  };
}
