# SwiftPrint 架構與介面約定

一個 Rust 核心 + 一套 Web UI，用 Tauri 2 包成 Windows `exe` 與 Android `apk`。
目標機種 Brother DCP-1610W（GDI/XL2HB、802.11b/g/n 2.4 GHz、單面平台掃描、無 ADF、無自動雙面）。

## 鐵則

1. **UI 永遠不等待。** 任何可能超過 50 ms 的指令立刻回傳（job id），之後用事件推進度。
2. **每個網路操作都有逾時，而且可取消。** 取消須在 300 ms 內生效。
3. CPU 工作（算圖、編碼）放 `spawn_blocking`/rayon，不佔 async 執行緒。
4. 不猜數字：機器沒回報的值就是 `None`，UI 顯示「未提供」。
5. 使用者看到的文字一律繁體中文（台灣用語）；程式碼、註解、log 用英文。
6. 不在 log、報告、錯誤裡放 Wi-Fi 密碼或文件內容。

## 目錄與負責範圍

| 路徑 | 內容 |
|---|---|
| `crates/bp-types` | 共用型別（合約）。改動要同步 `app/ui/src/lib/types.ts` |
| `crates/bp-print` | PDF/圖片 → 1-bit → XL2HB → TCP 9100 |
| `crates/bp-net` | 探索、SNMP 狀態、喚醒、54921 掃描、網路檢查 |
| `crates/printer-sim` | 模擬印表機（測試用，可注入故障） |
| `crates/bp-windows` | 佇列、驅動、連接埠、WIA、本機 Wi-Fi |
| `crates/bp-office` | Word/PowerPoint/Excel/純文字 → PDF（內建轉檔，所有平台） |
| `crates/bp-engine` | 工作管理、影印（掃描+列印）、狀態輪詢 |
| `app/src-tauri` | Tauri 殼：指令、事件、安裝程式 |
| `app/ui` | Svelte 5 + Vite + TypeScript |

## IPC（Tauri command → 回傳）

全部 camelCase。錯誤是 `AppError { code, detail }`。

| 指令 | 參數 | 回傳 |
|---|---|---|
| `get_settings` / `save_settings` | – / `{settings}` | `Settings` / – |
| `app_info` | – | `{version, os: "windows"\|"android"\|"linux", canSetup, canOsScan}` |
| `start_discovery` / `stop_discovery` | – | – |
| `probe_printer` | `{ip}` | `Printer` |
| `select_printer` | `{printer}` | – |
| `refresh_status` | – | –（結果走事件） |
| `get_network_info` | – | `NetworkInfo` |
| `document_info` | `{path, password}` | `DocumentInfo`（Office 檔會先轉 PDF，可能要數秒；之後預覽與列印都用回傳的 `path`） |
| `close_documents` | `{paths}` | –（釋放手機匯入時留下的副本） |
| `open_saved` | – | –（在檔案總管顯示剛存的檔案） |
| `export_document` | `{path, pages, name}` | `string \| null`（留下的頁面另存新檔） |
| `cancel_document` | – | –（取消進行中的 `document_info`） |
| `document_preview` | `{path, page, maxPx}` | `ArrayBuffer` PNG |
| `start_print` / `start_scan` / `start_copy` | `{request}` | job id `string` |
| `cancel_job` | `{id}` | – |
| `running_jobs` | – | `JobUpdate[]`（畫面重開時，讓還在跑的工作看得見） |
| `page_image` | `{pageId, maxPx}` | `ArrayBuffer` JPEG |
| `card_preview` | `{side}` | JPEG（證件已掃、還沒印的那一面） |
| `rotate_page` / `delete_page` | `{pageId}` | `ScannedPage` / – |
| `save_scan` | `{pageIds, format, name}` | `string \| null` 可讀的存放位置；電腦會先問位置，手機存到 下載/SwiftPrint |
| `share_scan` | `{pageIds, format, name}` | –（手機開分享選單，電腦開啟檔案所在資料夾） |
| `print_scanned` | `{pageIds, options}` | job id |
| `start_diagnostics` | – | –（走事件） |
| `apply_fix` | `{fix}` | – |
| `start_setup` | `{request: SetupRequest}` | job id |
| `export_report` | – | `string \| null` 可讀的存放位置 |
| `pick_files` / `pick_driver` | – | `string[]` / `string \| null` |
| `request_wifi_name` | – | –（取得顯示 Wi-Fi 名稱的權限，結果走 `network`） |
| `open_driver_page` / `ui_ready` | – | – |

事件：`discovery` → `DiscoveryEvent`；`status` → `PrinterStatus`；`network` → `NetworkInfo`；
`job` → `JobUpdate`；`check` → `CheckResult`；`checks-done` → `null`；`setup-step` → `SetupStep`；
`open-file` → `{paths}`；`drag-hover` → `boolean`。

## 協定筆記

### 列印（TCP 9100）
PJL 標頭 + `ESC *b1030m` 壓縮點陣（DeviceID 的 `CMD:PJL,XL2HB`）。格式與編碼器源自 brlaser（GPL-2.0-or-later）。
另外用到 Apache-2.0 的套件（與 GPLv2 不相容、與 GPLv3 相容），因此整個專案採 **GPL-3.0-or-later**。

### 狀態（SNMP v1/v2c, UDP 161, community `public`）
- `1.3.6.1.4.1.2435.2.3.9.1.1.7.0` DeviceID（`MFG:..;CMD:..;MDL:..`）
- `1.3.6.1.4.1.2435.2.3.9.4.2.1.5.4.5.2.0` 面板狀態文字
- `1.3.6.1.4.1.2435.2.3.9.4.2.1.5.5.{1,8,10,11,17}.0` 序號、耗材、計數、保養、韌體。
  8/10/11 是每 7 bytes 一筆：1 byte 代碼、`01 04`、4 byte big-endian 值，結尾 `ff`。
- `1.3.6.1.2.1.25.3.{2.1.5.1, 5.1.1.1, 5.1.2.1}` 裝置狀態、印表機狀態、錯誤位元
- `1.3.6.1.2.1.43.10.2.1.4.1.1` 頁數；`1.3.6.1.2.1.43.16.5.1.2.1.1` LCD 文字；`1.3.6.1.2.1.2.2.1.6.1` MAC

### 掃描（TCP 54921）
來源：https://brother-mfc.sourceforge.net/network.html（非官方逆向文件，其他機型）。
- 連線後機器送 `+OK 200\r\n`；忙碌時是別的 `+/-` 行。
- 指令 `ESC <cmd> LF (key=value LF)* 0x80`。
- `ESC I`：`R=x,y` `M=mode` → 回 2-byte LE 長度 + 逗號分隔文字
  `xdpi,ydpi,?,寬mm,寬px,長mm,長px`（例 `100,100,2,209,816,346,1362`）。
- `ESC X`：`R= M= C=JPEG J=MID B=50 N=50 U=OFF A=x0,y0,x1,y1` → 資料流。
- 資料流：每筆以型別 byte 開頭；`0x80` = 工作結束；`0x82` + 9 bytes = 一頁結束。
  已知兩種記錄頭：舊式 `44 <LE16 長度> <資料>`；新式 `型別 <LE16 頭長=7> <7 bytes 頭> <LE16 長度> <資料>`。
  **DCP-1610W 用哪一種尚未在實機確認**，解析器必須自動判別，並在看不懂時把前 256 bytes 放進 `AppError.detail`。
- 短時間大量連線後機器會拒絕 54921 幾秒：探測要節制，被拒時退避重試。

## 效能與體驗預算（驗收條件，要實測，不能只宣稱）

| 項目 | 上限 |
|---|---|
| 點擊到畫面有反應 | 100 ms（任何狀況，包含印表機斷線） |
| 指令回傳（不含工作本身） | 50 ms |
| 冷啟動到可操作 | 1.5 s |
| Rust 行程閒置記憶體 | 40 MB |
| 印 A4 1200 dpi 時 Rust 行程峰值（單頁） | 120 MB，且不隨頁數成長 |
| 掃描 A4 600 dpi 彩色時峰值 | 120 MB（邊收邊寫檔，不整頁留在記憶體） |
| 視窗隱藏時 | 停止輪詢、停止動畫、CPU ≈ 0 |
| UI 首包（JS+CSS gzip） | 120 KB |

- 點陣圖分帶處理（band），不要整頁 8-bit 1200 dpi（139 MB）放記憶體。
- 列印是串流：第一帶算好就開始送，後面邊算邊送，用有上限的 channel 做背壓。
- 每一種等待都要有對應的動畫與文字：探索、喚醒（深度睡眠）、連線、算圖、傳送、掃描、處理、診斷、安裝。
  超過預期時間要換成說明原因的文字，不能只是一直轉圈。
- 動畫只用 transform/opacity；遵守 `prefers-reduced-motion`；頁面不可見就停。
- 縮圖按需載入，離開畫面就 `revokeObjectURL`。

## 檔案與系統列印（使用者需求）

- 介面可載入 PDF、JPG/PNG/WebP/BMP、Word（docx/doc）、PowerPoint（pptx/ppt）、Excel（xlsx/xls）、txt，
  全部可預覽與選擇規格（紙張、份數、頁面範圍、品質、縮放、濃淡）。
- Office 檔轉檔順序：(1) Windows 上已安裝的 Microsoft Office（COM 匯出 PDF，`Fidelity::Exact`，由 `bp-windows` 提供）；
  (2) 內建轉檔 `bp-office`（`Fidelity::Approximate`，UI 要用一句話說明版面可能略有差異）。
  舊格式 doc/ppt/xls 若無法轉，回 `UnsupportedFile`，UI 說明可另存為 docx/pptx/xlsx 或 PDF。
- 其他程式直接按「列印」：Windows 靠一鍵安裝建立的系統印表機；
  Android 靠本 App 註冊的 `PrintService`，由 Word/PowerPoint/Chrome 自己排版後交給我們印（最準）。

## 以當下為主

- 在哪一個畫面按開始，就做那件事；其他模式還在跑、在排隊或做到一半的工作會停掉（`store.takeOver`）。只切換畫面不影響工作。
- 印表機有幾十頁的記憶體，收進去的頁面無法收回，會印在下一份工作之前。所以列印最多只比紙張快 3 頁：引擎讀印表機的頁數計數器（SNMP），經由 `JobCtx::paper` 告訴 `bp-print`。計數器不動時（20 秒閒置或 60 秒忙碌）改為直接送完，並記住這台不必再等。
- 工作「完成」是指紙已經出來，不是資料送完。
- 關閉 App（手機從最近使用清單滑掉、電腦關視窗）會取消工作，並把正在傳的那一頁正確結束後才離開。

## 影印證件

`CopyRequest.card` 不是空的時候，只以 600 dpi 掃玻璃左上角一張 A6 的範圍，`bp-engine/src/card.rs` 找出證件、把底色變白，並照原尺寸排在紙上。掃完背面先讓使用者看兩面的方向（`card_preview`），倒的那面用 `upsideDown` 轉正，再以 `side: print` 印。`onePage` 兩面上下排在同一面（和機器上的「2 in 1 (ID)」鍵一樣），`bothSides` 兩面都置中，翻面後正好相對。找不到證件的邊時，就取請使用者放的左上角那一塊。
