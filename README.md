# 巴哈姆特動畫瘋 Desktop Client (`ani-gamer-client`)

以 **Python + GTK4 + Libadwaita + WebKitGTK 6.0** 打造的 Linux 桌面版巴哈姆特動畫瘋播放器，預設載入 `https://ani.gamer.com.tw/animeVideo.php?sn=53391`。

## 功能特色

- **直接支援輸入 `sn` 或網址**：在頂部網址列輸入純數字（如 `53391`）或完整動畫瘋網址即可播放。
- **集數切換**：自動偵測頁面的集數清單，支援工具列「上一集 / 下一集」與集數下拉選單。
- **畫質切換**：播放後自動讀取播放器提供的畫質選項，可直接在工具列切換。
- **彈幕支援**：完整相容動畫瘋原生彈幕，並提供工具列快速開關。
- **純淨劇院模式**：一鍵隱藏多餘網頁區塊，讓播放器與彈幕滿版呈現（`Ctrl+T`）。
- **巴哈姆特帳號與 Cookie 持久化**：
  - 登入狀態自動儲存在 `~/.local/share/ani-gamer-client/cookies.sqlite`。
  - 可直接在視窗內點「帳號 → 登入巴哈姆特帳號」登入。
  - 或使用「帳號 → 匯入瀏覽器 Cookie...」貼上瀏覽器 `Cookie:` 字串或 Cookie-Editor JSON。
- **遵循官方機制**：所有串流播放、廣告、VIP 權限與驗證皆透過標準瀏覽器引擎正常運作，不做任何繞過。

## 執行方式

```bash
cd /home/yuhu/.gemini/antigravity/scratch/ani-gamer-client

# 直接啟動（預設開啟 sn=53391）
./run.sh

# 指定其他 sn 編號或網址
./run.sh 53391
./run.sh "https://ani.gamer.com.tw/animeVideo.php?sn=53391"

# 或以 Python 模組執行
python3 -m ani_gamer_client 53391
```

## 快捷鍵

| 快捷鍵 | 功能 |
| --- | --- |
| `F11` / `Esc` | 切換 / 退出全螢幕 |
| `Ctrl+T` | 切換純淨劇院模式 |
| `Ctrl+L` | 聚焦 `sn` / 網址輸入欄 |
| `Ctrl+R` / `F5` | 重新整理 |
| `Alt+Left` / `Alt+Right` | 上一頁 / 下一頁 |
