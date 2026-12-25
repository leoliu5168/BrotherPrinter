# SwiftPrint 印表助手

給 **Brother DCP-1610W** 用的列印、影印、掃描程式。一套核心，兩個成品：Windows 的 `exe` 與 Android 的 `apk`。

不需要安裝 Brother 的驅動程式或 App：列印資料由程式自己產生，直接經 Wi-Fi 送到印表機。

## 功能

- **列印** PDF、JPG、PNG、WebP、BMP、Word、PowerPoint、Excel、文字檔；先預覽，再選份數、頁面、紙張、品質、縮放、濃淡
- **影印** 原稿放上玻璃，一鍵完成；可調份數、濃淡、縮放
- **掃描** 彩色、灰階、黑白文字；多頁排序、旋轉、刪除，存成 PDF、JPG、PNG 或直接列印
- **狀態** 碳粉、感光鼓、頁數、面板文字、印表機與本機各連到哪個 Wi-Fi
- **診斷** 逐項檢查網路、印表機、連接埠與 Windows 列印系統，找到問題可直接修復
- **安裝**（Windows）一鍵建立系統印表機，之後 Word、瀏覽器等程式都能直接列印
- 深度睡眠自動喚醒；路由器換了 IP 會自動找回

Microsoft Office 檔案：Windows 裝有 Office 時由 Office 轉檔，版面完全一致；否則用內建轉檔，換行與字型可能略有不同。
舊格式 `doc`、`ppt`、`xls` 請先另存為新格式或 PDF。

## 建置

需要 Rust、Node.js 20 以上。

```sh
# Windows（在 Windows 上，需要 Visual Studio Build Tools）
cd app && npm ci && npx tauri build

# Android（Linux 或 macOS，需要 Java 17；SDK 與 NDK 會自動安裝）
scripts/build-apk.sh
```

## 開發

```sh
cargo test --release --workspace            # 轉檔引擎在 debug 模式非常慢，請用 release
cargo run --release -p printer-sim          # 模擬印表機
SWIFTPRINT_SIM=1 npx tauri dev              # 在 app/ 執行，連到模擬印表機
cd app/ui && npm run dev                    # 只看介面：http://127.0.0.1:1420/?scenario=deepSleep&os=android
```

架構、介面約定、協定筆記與效能預算見 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## 授權

GPL-3.0-or-later。列印編碼改寫自 [brlaser](https://github.com/pdewacht/brlaser)（Peter De Wachter，GPL-2.0-or-later）。

本專案與 Brother Industries, Ltd. 沒有關係。Brother 是該公司的商標。
