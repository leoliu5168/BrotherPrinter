// Every sentence that depends on an engine code lives here. `satisfies Record<...>` makes the
// compiler refuse a build when a code has no text.
import type {
  AlertCode,
  AppError,
  CheckId,
  CheckOutcome,
  DeviceState,
  DiscoverySource,
  DocumentKind,
  ErrorCode,
  SaveFormat,
  Sides,
  CopySide,
  CardCopy,
  FitMode,
  FixId,
  JobKind,
  JobPhase,
  JobUpdate,
  PaperSize,
  PrinterStatus,
  PrintQuality,
  ScanColor,
  SetupStepId,
  SupplyLevel,
  Theme,
} from './types';

export interface Said {
  title: string;
  /** What to do next. */
  hint: string;
}

// ---------------------------------------------------------------- printer ---

export const deviceCopy = {
  ready: { title: '可以開始了', hint: '選擇檔案列印，或把原稿放上玻璃。' },
  sleeping: { title: '印表機正在休眠', hint: '直接開始就好，它會自己醒來，約需 10 秒。' },
  warmingUp: { title: '印表機正在暖機', hint: '再幾秒就好。現在送出的工作會先排隊。' },
  printing: { title: '正在列印', hint: '可以繼續送出其他文件，會依序印出。' },
  attention: { title: '印表機需要你看一下', hint: '請看機器螢幕上的訊息。' },
  offline: { title: '連不到印表機', hint: '請確認電源已開啟，並且和這台裝置在同一個網路。' },
  unknown: { title: '正在連線到印表機', hint: '通常 2 秒內就會有回應。' },
} satisfies Record<DeviceState, Said>;

export const alertCopy = {
  noPaper: { title: '沒有紙了', hint: '把紙放進前方紙匣。若沒有自動繼續，請按機器上的「啟動」鍵。' },
  lowPaper: { title: '紙快用完了', hint: '還可以列印，記得先補紙。' },
  noToner: { title: '碳粉用完了', hint: '更換碳粉匣（TN-1000）後就能繼續。' },
  lowToner: { title: '碳粉快用完了', hint: '還可以列印。建議先準備一支碳粉匣（TN-1000）。' },
  coverOpen: { title: '上蓋沒有關好', hint: '把上蓋往下壓緊，直到卡住為止。' },
  paperJam: { title: '卡紙了', hint: '打開上蓋，把紙慢慢拉出來，再關上蓋。' },
  serviceRequested: { title: '印表機要求維修', hint: '先關機 10 秒再開。若訊息還在，請聯絡維修。' },
  drumEndSoon: { title: '感光鼓快到壽命', hint: '還可以列印。建議先準備感光鼓（DR-1000）。' },
  other: { title: '印表機有訊息', hint: '請看機器螢幕上的文字。' },
} satisfies Record<AlertCode, Said>;

export const supplyCopy = {
  ok: '正常',
  low: '偏低',
  empty: '已用完',
  unknown: '未提供',
} satisfies Record<SupplyLevel, string>;

/** What the home screen says: an error first, then the device state, then a warning. */
export function statusCopy(status: PrinterStatus | null): Said {
  if (!status) return deviceCopy.unknown;
  const error = status.alerts.find((a) => a.severity === 'error');
  if (error && status.state !== 'offline') return alertCopy[error.code];
  if (status.state === 'attention') {
    const any = status.alerts[0];
    return any ? alertCopy[any.code] : deviceCopy.attention;
  }
  return deviceCopy[status.state];
}

export const sourceCopy = {
  mdns: '自動找到',
  snmpBroadcast: '自動找到',
  subnetScan: '逐一搜尋找到',
  manual: '手動輸入',
} satisfies Record<DiscoverySource, string>;

// ----------------------------------------------------------------- errors ---

export const errorCopy = {
  unreachable: { title: '連不到印表機', hint: '請確認印表機電源已開啟，並且和這台裝置在同一個網路。' },
  timeout: { title: '印表機太久沒有回應', hint: '按一下機器上任一按鍵喚醒它，再試一次。' },
  connectionLost: { title: '連線中斷了', hint: 'Wi-Fi 訊號可能不穩。請靠近一點或稍後再試。' },
  busy: { title: '印表機正在忙', hint: '可能有其他人正在使用。等它忙完再試一次。' },
  noPaper: alertCopy.noPaper,
  paperJam: alertCopy.paperJam,
  coverOpen: alertCopy.coverOpen,
  noToner: alertCopy.noToner,
  protocol: { title: '看不懂印表機的回應', hint: '關掉印表機再開，然後重試。若一直發生，請到「設定 → 診斷」匯出報告。' },
  unsupportedFile: {
    title: '這個檔案沒辦法直接開啟',
    hint: '舊格式的 doc、ppt、xls，請先另存為 docx、pptx、xlsx 或 PDF 再開啟。',
  },
  corruptFile: { title: '檔案內容不完整', hint: '檔案可能沒有下載完，或已經損壞。請重新下載或另存一份。' },
  passwordProtected: { title: '這份文件有密碼保護', hint: '請用原本的程式開啟，移除密碼或另存一份，再回來列印。' },
  fileAccess: { title: '讀不到這個檔案', hint: '檔案可能被移動、刪除，或正由其他程式使用。儲存時也可能是空間不足。' },
  driverMissing: { title: '還缺少驅動程式', hint: '從 Brother 官方網站下載後，安裝會自動繼續。' },
  needsAdmin: { title: '需要系統管理員權限', hint: '請在 Windows 詢問時按「是」，再試一次。' },
  notSupportedHere: { title: '這台裝置不支援這個功能', hint: '請改用另一種方式，或在電腦版上操作。' },
  cancelled: { title: '已取消', hint: '隨時可以重新開始。' },
  internal: { title: '程式出了點問題', hint: '請再試一次。若一直發生，請到「設定 → 診斷」匯出報告。' },
} satisfies Record<ErrorCode, Said>;

export function toAppError(e: unknown): AppError {
  if (e && typeof e === 'object' && 'code' in e) {
    const { code, detail } = e as { code: unknown; detail?: unknown };
    if (typeof code === 'string' && code in errorCopy) {
      return { code: code as ErrorCode, detail: typeof detail === 'string' ? detail : '' };
    }
  }
  return { code: 'internal', detail: e instanceof Error ? e.message : String(e) };
}

// ------------------------------------------------------------------- jobs ---

export const jobKindCopy = {
  print: '列印',
  scan: '掃描',
  copy: '影印',
  setup: '安裝',
} satisfies Record<JobKind, string>;

export const phaseCopy = {
  queued: '排隊中',
  waking: '正在喚醒印表機',
  connecting: '正在連線',
  rendering: '正在準備頁面',
  sending: '正在列印',
  scanning: '正在掃描',
  processing: '正在整理影像',
  done: '完成',
  failed: '沒有完成',
  cancelled: '已取消',
} satisfies Record<JobPhase, string>;

/** After N seconds in a phase, say why it takes this long. Ordered by time. */
const phaseWaits = {
  queued: [[3, '前一份工作完成後就會開始']],
  waking: [
    [2, '印表機正在從深度睡眠醒來，約需 10 秒'],
    [14, '比平常久一點，請看看機器的燈有沒有亮'],
    [28, '還沒有醒來。按一下機器上任一按鍵會快很多'],
  ],
  connecting: [
    [3, 'Wi-Fi 回應比較慢，還在嘗試'],
    [9, '印表機可能剛斷線，正在重新連線'],
  ],
  rendering: [
    [4, '這一頁的內容比較多，正在逐段處理'],
    [15, '頁面很複雜，還在進行。印表機已經準備好了'],
  ],
  sending: [
    [12, '印表機正在印，請先不要關機'],
    [40, '圖片多的頁面會印得久一點'],
  ],
  scanning: [
    [7, '光棒正在慢慢走過原稿，請不要掀開上蓋'],
    [25, '解析度越高掃得越慢，還在進行'],
  ],
  processing: [[4, '影像比較大，正在存檔']],
  done: [],
  failed: [],
  cancelled: [],
} satisfies Record<JobPhase, [number, string][]>;

export function waitCopy(phase: JobPhase, seconds: number): string | null {
  let said: string | null = null;
  for (const [after, text] of phaseWaits[phase]) if (seconds >= after) said = text;
  return said;
}

export const phaseMark: Record<JobKind, string> = { print: '列印', scan: '掃描', copy: '影印', setup: '安裝' };

export function jobTitle(job: JobUpdate): string {
  return job.title || jobKindCopy[job.kind];
}

/** The way of a job in steps that people know. */
const STEPS: Record<Exclude<JobKind, 'setup'>, JobPhase[][]> = {
  print: [['waking', 'connecting'], ['rendering'], ['sending']],
  scan: [['waking', 'connecting'], ['scanning'], ['processing']],
  copy: [['waking', 'connecting'], ['scanning'], ['processing', 'rendering'], ['sending']],
};
/** How many steps there are and which one it is at; past the last when done. */
export function stepsOf(job: JobUpdate): { count: number; at: number } {
  if (job.kind === 'setup') return { count: 1, at: 0 };
  const steps = STEPS[job.kind];
  const at = job.phase === 'done' ? steps.length : steps.findIndex((s) => s.includes(job.phase));
  return { count: steps.length, at: Math.max(0, at) };
}

/** Second line of the status strip: page facts, or the reason for the wait, or the phase. */
export function jobLine(job: JobUpdate, seconds: number): string {
  const phase =
    job.phase === 'done' && job.kind !== 'scan' && job.kind !== 'setup' ? '印好了' : phaseCopy[job.phase];
  if (job.phase === 'failed' && job.error) return errorCopy[job.error.code].title;
  if (job.phase === 'done' && job.kind === 'scan') return '掃描完成';
  if (job.phase === 'done' && job.kind === 'setup') return '安裝完成';
  const wait = waitCopy(job.phase, seconds);
  const page = job.page && job.pages && job.pages > 1 ? `第 ${job.page} 頁，共 ${job.pages} 頁` : null;
  // One thing at a time, so that it fits: how far it is, else why it takes a while.
  return page ?? wait ?? phase;
}

// --------------------------------------------------------------- options ---

export const paperCopy = {
  a4: 'A4',
  a5: 'A5',
  a6: 'A6',
  b5: 'B5',
  letter: 'Letter',
  legal: 'Legal',
} satisfies Record<PaperSize, string>;

/** Portrait width x height in millimetres, as in PaperSize::size_tenth_mm. */
export const paperMm = {
  a4: [210, 297],
  a5: [148, 210],
  a6: [105, 148],
  b5: [182, 257],
  letter: [215.9, 279.4],
  legal: [215.9, 355.6],
} satisfies Record<PaperSize, [number, number]>;

export const qualityCopy = {
  draft: { title: '草稿', hint: '顏色較淡，省碳粉' },
  normal: { title: '標準', hint: '一般文件都適合' },
  fine: { title: '精細', hint: '圖片與小字更清楚，較慢' },
} satisfies Record<PrintQuality, Said>;

export const fitCopy = {
  fit: { title: '符合紙張', hint: '縮放到剛好放進可列印範圍' },
  actual: { title: '實際大小', hint: '不縮放，超出紙張的部分不會印出' },
} satisfies Record<FitMode, Said>;

export const scanColorCopy = {
  color: { title: '彩色', hint: '照片、有顏色的文件' },
  gray: { title: '灰階', hint: '鉛筆字、黑白照片' },
  blackWhite: { title: '黑白文字', hint: '只有文字，檔案最小' },
} satisfies Record<ScanColor, Said>;

/** Up to what the machine agrees to: asked for 1200 dpi, a DCP-1610W answers 600. */
export const dpiCopy: { dpi: number; title: string; hint: string }[] = [
  { dpi: 100, title: '最小檔案', hint: '只在螢幕上看，掃描最快' },
  { dpi: 150, title: '快速', hint: '傳給別人在螢幕上看' },
  { dpi: 200, title: '一般', hint: '文字清楚，檔案小' },
  { dpi: 300, title: '文件（建議）', hint: '清楚好讀，也適合再印出來' },
  { dpi: 600, title: '照片（機器上限）', hint: '細節最多，掃描較慢、檔案較大' },
];
/** Text mode works on the whole page at once, which above this takes too much memory. */
export const MAX_TEXT_DPI = 600;
/** The same goes for PNG, which cannot be written straight from the scan. */
export const MAX_PNG_DPI = 600;

export const exportCopy = {
  pdf: 'PDF',
  jpg: 'JPG',
  png: 'PNG',
} satisfies Record<SaveFormat, string>;

export const docKindCopy = {
  pdf: 'PDF',
  image: '圖片',
  word: 'Word',
  powerPoint: 'PowerPoint',
  excel: 'Excel',
  text: '文字檔',
} satisfies Record<DocumentKind, string>;

const convertWaits: [number, string][] = [
  [0, '正在排好每一頁，稍後就能預覽。'],
  [3, '可以先在旁邊選好份數和紙張。'],
  [9, '圖片或表格多的檔案，轉檔會久一點。'],
  [25, '這個檔案比較大，還在進行。也可以取消，另存成 PDF 再開啟。'],
];
export function convertCopy(seconds: number): string {
  let said = '';
  for (const [after, text] of convertWaits) if (seconds >= after) said = text;
  return said;
}

export const themeCopy = {
  system: '跟隨系統',
  light: '淺色',
  dark: '深色',
} satisfies Record<Theme, string>;

// ------------------------------------------------------------ diagnostics ---

/** `ask` while waiting, then the sentence for each outcome. */
export const checkCopy = {
  hostNetwork: {
    ask: '這台裝置的網路',
    pass: '這台裝置已連上網路',
    warn: '這台裝置的網路不太穩',
    fail: '這台裝置沒有連上網路',
  },
  sameSubnet: {
    ask: '是否在同一個網路',
    pass: '和印表機在同一個網路',
    warn: '和印表機可能不在同一個網路',
    fail: '和印表機不在同一個網路',
  },
  addressChanged: {
    ask: '印表機的位址',
    pass: '印表機位址沒有變',
    warn: '印表機換了位址',
    fail: '印表機換了位址',
  },
  printerReachable: {
    ask: '印表機有沒有回應',
    pass: '印表機有回應',
    warn: '印表機回應很慢',
    fail: '印表機沒有回應',
  },
  deviceState: {
    ask: '機器本身的狀態',
    pass: '機器狀態正常',
    warn: '機器有事要注意',
    fail: '機器需要處理',
  },
  printPort: {
    ask: '列印通道',
    pass: '列印通道暢通',
    warn: '列印通道回應很慢',
    fail: '列印通道打不開',
  },
  scanPort: {
    ask: '掃描通道',
    pass: '掃描通道暢通',
    warn: '掃描通道正在忙',
    fail: '掃描通道打不開',
  },
  spooler: {
    ask: 'Windows 列印服務',
    pass: 'Windows 列印服務正常',
    warn: 'Windows 列印服務不太正常',
    fail: 'Windows 列印服務停止了',
  },
  driver: {
    ask: '印表機驅動程式',
    pass: '印表機驅動程式已安裝',
    warn: '印表機驅動程式版本較舊',
    fail: '沒有安裝印表機驅動程式',
  },
  queue: {
    ask: '等待中的列印工作',
    pass: '沒有卡住的列印工作',
    warn: '有列印工作卡住了',
    fail: '印表機在 Windows 中是離線狀態',
  },
  portAddress: {
    ask: 'Windows 記錄的印表機位址',
    pass: 'Windows 記錄的位址正確',
    warn: 'Windows 記錄的位址和實際不同',
    fail: 'Windows 記錄的位址是舊的',
  },
  scannerDriver: {
    ask: '掃描器驅動程式',
    pass: '掃描器驅動程式已安裝',
    warn: '其他程式還找不到掃描器',
    fail: '其他程式還找不到掃描器',
  },
} satisfies Record<CheckId, { ask: string; pass: string; warn: string; fail: string }>;

export const outcomeCopy = {
  running: '檢查中',
  pass: '正常',
  warn: '注意',
  fail: '有問題',
  skipped: '略過',
} satisfies Record<CheckOutcome, string>;

export function checkLine(id: CheckId, outcome: CheckOutcome | null): string {
  const c = checkCopy[id];
  return outcome === 'pass' || outcome === 'warn' || outcome === 'fail' ? c[outcome] : c.ask;
}

export const fixCopy = {
  wakePrinter: { title: '喚醒印表機', hint: '正在喚醒，約需 10 秒' },
  rediscover: { title: '重新尋找', hint: '正在網路上找這台印表機' },
  restartSpooler: { title: '重新啟動列印服務', hint: '正在重新啟動 Windows 列印服務' },
  clearQueue: { title: '清除卡住的工作', hint: '正在清除等待中的工作' },
  setPrinterOnline: { title: '恢復連線', hint: '正在把印表機切回連線狀態' },
  repairPort: { title: '更新位址', hint: '正在更新 Windows 裡的印表機位址' },
  runSetup: { title: '前往安裝', hint: '' },
  openWifiSettings: { title: '開啟 Wi-Fi 設定', hint: '換好網路後會自動重新檢查' },
} satisfies Record<FixId, Said>;

const checkOrder: CheckId[] = [
  'hostNetwork',
  'sameSubnet',
  'printerReachable',
  'addressChanged',
  'deviceState',
  'printPort',
  'scanPort',
];
const windowsChecks: CheckId[] = ['spooler', 'driver', 'queue', 'portAddress', 'scannerDriver'];
export function expectedChecks(os: string): CheckId[] {
  return os === 'windows' ? [...checkOrder, ...windowsChecks] : checkOrder;
}

// ----------------------------------------------------------------- setup ----

export const setupCopy = {
  findPrinter: { title: '找到印表機', hint: '在網路上確認它的位址' },
  findDriver: { title: '尋找驅動程式', hint: '先看這台電腦有沒有，沒有就從 Microsoft 下載' },
  installDriver: { title: '安裝驅動程式', hint: 'Windows 會詢問是否允許，請按「是」' },
  createPort: { title: '建立網路連線', hint: '告訴 Windows 印表機在哪裡' },
  addPrinter: { title: '加入印表機', hint: '讓 Word、瀏覽器都看得到它' },
  installScanner: { title: '加入掃描器', hint: '讓小畫家、Windows 掃描等程式也能直接掃描' },
  setDefault: { title: '設為預設印表機', hint: '按下列印時直接選好這台' },
  verify: { title: '最後確認', hint: '確認 Windows 真的能用' },
} satisfies Record<SetupStepId, Said>;

export const setupOrder = Object.keys(setupCopy) as SetupStepId[];

/** For people: 27 MB, 1.2 GB. */
export const fileSize = (bytes: number) =>
  bytes >= 1e9 ? `${(bytes / 1e9).toFixed(1)} GB` : bytes >= 1e6 ? `${Math.round(bytes / 1e6)} MB` : `${Math.max(1, Math.round(bytes / 1e3))} KB`;

export const sidesCopy = {
  one: { title: '單面', hint: '每張紙只印一面' },
  long: { title: '長邊翻', hint: '像書本左右翻，直式文件用這個' },
  short: { title: '短邊翻', hint: '像月曆往上翻，橫式簡報用這個' },
} satisfies Record<Sides, Said>;

type Step = Exclude<CopySide, 'single'>;

/** Between two steps the user has something to do: what, and the key for "done". */
export function copyTurn(step: Step, card: CardCopy | null): { before: string; go: string; key: string } {
  if (step === 'back')
    return card
      ? { before: '正面掃好了，把證件翻到背面', go: '翻好了，掃背面', key: '掃背面' }
      : { before: '第一面掃好了，把原稿翻面', go: '翻好了，掃第二面', key: '掃第二面' };
  if (step === 'print') return { before: '印之前看一下方向', go: '方向正確，列印', key: '看一下再印' };
  return { before: '一面印好了，把紙放回去印另一面', go: '放好了，印另一面', key: '印另一面' };
}

/**
 * What a step does. Both sides are scanned first. The second step for a sheet of paper scans and then
 * prints; for a card the user looks at both sides in between, so printing is a step of its own.
 */
export function copyDoing(step: Step, scanned: boolean, card: CardCopy | null): { text: string; nth: number } {
  if (step === 'front') return { text: card ? '掃正面' : '掃第一面', nth: 1 };
  if (step === 'finish') return { text: '印另一面', nth: 4 };
  if (step === 'print') return { text: card === 'onePage' ? '正在印證件' : '先印一面', nth: 3 };
  if (card) return { text: '掃背面', nth: 2 };
  return scanned ? { text: '兩面都掃好了，先印一面', nth: 3 } : { text: '掃第二面', nth: 2 };
}
export const copySteps = (card: CardCopy | null) => (card === 'onePage' ? 3 : 4);

export const cardCopy = {
  onePage: { title: '同一面', hint: '正反面上下排在同一面，不用放紙，最常用' },
  bothSides: { title: '正反兩面', hint: '背面正好印在正面後方，中途要放一次紙' },
  oneSide: { title: '只印一面', hint: '只要一面時用，例如健保卡' },
} satisfies Record<CardCopy, Said>;
