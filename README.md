# 巴哈姆特動畫瘋 Native Rust Video Player (`ani-gamer-client`)

完全以 **Rust (`egui` / `eframe` + `libmpv` OpenGL Render API + 自研高幀率彈幕引擎)** 打造的原生高效能動畫瘋桌面播放器，無需 WebView / Chromium，使用 **Podman** 容器化建置。

## 架構與特色

- **原生 GPU 硬體加速播放器 (`src/player.rs`, `src/mpv_ffi.rs`)**：
  - 動態載入系統 `libmpv.so.2`，透過 OpenGL FBO (`mpv_render_context_render`) 與 `glBlitFramebuffer` 直接渲染至視窗，啟用 `hwdec=auto-safe`。
  - 僅在影片有新影格時才觸發畫面重繪，極低記憶體與 CPU 佔用。
- **自研 Rust 60fps 彈幕引擎 (`src/danmu.rs`)**：
  - 串接 `ani.gamer.com.tw/ajax/danmuGet.php`，支援滾動、頂部、底部三種模式。
  - 二分搜尋時間窗 + 防重疊軌道配置 + 黑邊描邊渲染，可即時調整透明度、字體大小、速度與顯示區域。
- **完整自訂播放器 OSD 與集數管理 (`src/ui.rs`, `src/api.rs`)**：
  - 自動隱藏的懸浮控制列：進度條、跳過 OP/ED (`+85s`)、音量/靜音、播放速度 (`0.5x–2.0x`)、HLS 多畫質切換 (`1080p/720p/540p/360p`，保留當前播放秒數)、集數側邊欄與上一集/下一集。
  - 支援輸入 `sn`（預設 `53391`）、動畫瘋網址、直接 `.m3u8` 串流網址或本機影片檔案。
- **個人 Chrome 跳轉登入與 Cookie 自動同步 (`src/auth.rs`, `chrome-extension/`)**：
  - 點擊工具列「🔑 Chrome 登入」，會直接以您**原本的個人 Chrome Profile** 開啟登入 / 動畫瘋頁面（不使用隱私模式或獨立設定檔）。
  - 首次使用時在個人 Chrome 開啟 `chrome://extensions` → 啟用「開發人員模式」→ 點「載入未封裝項目」選擇本專案的 `chrome-extension/` 資料夾；之後每次點「Chrome 登入」皆透過 Chrome 官方 `chrome.cookies` API 自動回傳 `.gamer.com.tw` Cookie（含 `HttpOnly`）與 User-Agent、關閉分頁並自動跳回 Rust 播放器開始播放。
  - 亦支援手動貼上瀏覽器 `Cookie:` 字串或 Cookie-Editor JSON，設定保存於 `~/.config/ani-gamer-client/config.toml`。
  - 遵循官方驗證與播放流程，不繞過廣告、VIP 權限或 Cloudflare。

## 使用 Podman 建置與執行

```bash
cd /home/yuhu/.gemini/antigravity/scratch/ani-gamer-client

# 透過 Podman 編譯 release 執行檔（產出至 ./target/release/ani-gamer-client）
./build.sh release

# 透過 Podman 執行單元測試
./build.sh test

# 啟動播放器（預設載入 sn=53391；若尚未編譯會自動呼叫 build.sh）
./run.sh
./run.sh 53391
./run.sh "https://ani.gamer.com.tw/animeVideo.php?sn=53391"
```

## 快捷鍵

| 快捷鍵 | 功能 |
| --- | --- |
| `Space` / 左鍵點擊 | 播放 / 暫停 |
| `←` / `→` | 快退 / 快進 5 秒 |
| `↑` / `↓` | 音量 ±5% |
| `K` | 跳過 OP / ED (`+85s`) |
| `D` | 開啟 / 關閉彈幕 |
| `S` | 切換集數側邊欄 |
| `M` | 靜音切換 |
| `F` / `F11` / 雙擊畫面 | 切換全螢幕 |
