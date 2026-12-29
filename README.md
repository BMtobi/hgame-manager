# Hgame管理

> 以 **Rust 原生（`eframe` / `egui` + DirectX 12 `wgpu`）** 打造的單檔免安裝 **Steam 風格跨平台遊戲庫管理、離線標籤分類、多引擎存檔編輯與即時修改工具**。

![Rust](https://img.shields.io/badge/Rust-2021_Edition-orange?style=flat-square&logo=rust)
![Platform](https://img.shields.io/badge/Platform-Windows_10%2F11_x64-0078D6?style=flat-square&logo=windows)
![Version](https://img.shields.io/badge/Release-v1.4.0-1C9A4E?style=flat-square)
![License](https://img.shields.io/badge/License-MIT-66C0F4?style=flat-square)

<p align="center">
  <img src="docs/screenshot-dual-pane.png" alt="Hgame管理 Steam 雙欄遊戲庫介面" width="100%" />
</p>

---

## 介面預覽

### 16:10 封面牆視圖
<p align="center">
  <img src="docs/screenshot-cover-gallery.png" alt="Hgame管理 16:10 封面牆視圖" width="100%" />
</p>

### 精簡小視窗模式（960x640）
<p align="center">
  <img src="docs/screenshot-compact.png" alt="Hgame管理 精簡小視窗模式" width="80%" />
</p>

---

## 特色亮點

- **精簡雙列工具列 × 智慧收藏**：上方常駐工具列僅保留「來源／收藏／進度」3 個高頻篩選，評分、引擎、資料庫、排序、智慧收藏（`SavedFilterPreset`）、健康檢查、匯入清單與備份紀錄皆收納於「**進階篩選**」面板；標籤列預設折疊，版面清爽不擁擠。
- **Steam 雙欄遊戲庫 × 16:10 封面牆**：
  - 左側清單內建 `32x20` 縮圖與清晰「已安裝／未安裝」狀態膠囊。
  - 封面牆針對未安裝項目加上柔和暗化與「未安裝」角標，滑鼠懸停即可一鍵「**啟動**」或「**綁定**」。
- **鍵盤操作與多選批次編輯**：
  - 支援 `Ctrl+F` 搜尋、`↑/↓` 切換、`Enter` 啟動或綁定、`Esc` 清除、`Ctrl+Z` 復原編輯，以及清單雙擊直接啟動／綁定。
  - 支援 `Ctrl+Click` / `Shift+Click` 複選多款遊戲，透過「**批次編輯**」視窗一次增刪標籤、設定收藏分類、評分或「已遊玩」狀態，並建立單一復原快照。
- **健康檢查、清單匯入預覽與中繼資料復原**：
  - **健康檢查**：自動偵測失效路徑、缺少執行檔、重複識別碼（排除共用合集 `RA` 編號）、缺封面、缺標籤與未綁定條目，並支援勾選批次修復。
  - **CSV 匯入預覽**：正式寫入前預覽新增、覆寫、衝突與含行號的解析錯誤，匯入後回傳完整結果報告。
  - **復原與歷史快照**：`game_metadata.json` 每次覆寫前自動保存時間戳記備份（保留最近 20 份），支援 `Ctrl+Z` 即時復原與視窗內一鍵還原。
- **已安裝 / 未安裝嚴格功能隔離**：透過能力矩陣（`capabilities_for` / `guard_action`）同時在介面與邏輯層隔離操作。
- **純離線「取得標籤 (本地)」與多引擎修改器**：內建 8 大存檔解析器、無侵入式即時修改面板（F10）與通用 Win32 記憶體掃描。

---

## 已安裝 vs 未安裝隔離設計

| 功能 | 已安裝遊戲 | 未安裝資料庫條目 |
| :--- | :---: | :---: |
| 瀏覽、搜尋、收藏分類、評分、筆記、封面編輯 | 支援 | 支援 |
| 取得標籤（本地離線來源）與批次編輯 | 支援 | 支援 |
| 商店頁面跳轉與補丁狀態提示（繁中） | 支援 | 支援 |
| 手動綁定 / 解除綁定本地安裝資料夾 | 解除綁定 | 綁定轉已安裝 |
| 啟動遊戲 / 開啟資料夾 / 指定 `.exe` | 支援 | 隱藏並阻斷 |
| F10 即時修改外掛 / 存檔編輯 / 記憶體掃描 | 支援 | 隱藏並阻斷 |
| 隨機抽選（僅抽選未遊玩項目） | 支援 | 排除 |

---

## 主要功能詳解

### 1. 跨來源統一遊戲庫與篩選
- **首次啟動引導**：尚未設定任何遊戲資料夾與清單時，顯示三步驟引導卡片（加入資料夾 → 匯入整理清單 → 補抓本地標籤）。
- **多資料庫根目錄管理**：支援新增／移除多個本地遊戲根目錄、分庫重掃，以及手動加入單一獨立資料夾。
- **智慧快取與多執行緒掃描**：啟動先從 `library_cache.json` 秒開，背景並行掃描並保留離線磁碟快取與手動綁定資料夾。
- **智慧收藏（Filter Presets）**：可將目前搜尋與篩選條件存為具名組合，一鍵套用或右鍵刪除（持久化於 `cheat_config.json`）。

### 2. 完整資料編輯與商店整合
- **資訊層級優化**：右側詳情頁將高頻資訊（標題、狀態、評分、分類、標籤、筆記、補丁狀態）置於頂部，低頻技術欄位（`meta_key`、原始路徑、編號、`last_played_ts`）收合於「進階資訊」。
- **貼網址自動擷取編號**：支援 DLsite、072Project 與 Steam 網址直接貼上自動提取純 ID。
- **WebP 封面快取與 LRU 解碼**：支援剪貼簿貼圖、網址抓圖、本機匯入與背景多執行緒延遲解碼。

### 3. 雙端協作與資料安全

<p align="center">
  <img src="docs/architecture-flow.svg" alt="雙端協作單向同步架構圖" width="100%" />
</p>

- **持久化同步狀態**：每次成功匯出後自動記錄時間、平台筆數與警示清單至 `sync/sync_status.json`，頂部「同步雲端」旁顯示狀態膠囊，點擊即可檢視明細。
- **乾淨匯出（`sync/cheat-owned-games.csv`）**：固定 8 欄（`canonical_id,dlsite_id,steam_appid,ra_id,title,store,release_date,dlsite_url`），無商店 ID 時自動以 FNV-1a 雜湊 `local:<16-hex>`。
- **嚴格防護機制**：`game_metadata.json` 讀取異常時自動備份為 `.corrupt.bak` 並鎖定磁碟寫入與雲端匯出，防止空清單覆蓋既有資料。

---

## 支援引擎總覽

| 引擎類型 | 存檔格式 | 存檔編輯 | F10 即時面板 | 記憶體掃描 |
| :--- | :--- | :---: | :---: | :---: |
| RPG Maker MZ | `.rmmzsave` (zlib) | 支援 | 支援 | 支援 |
| RPG Maker MV | `.rpgsave` (LZ-String) | 支援 | 支援 | 支援 |
| RPG Maker XP / VX Ace (RGSS1 / RGSS3) | `.rxdata` / `.rvdata2` (Ruby Marshal) | 支援 | 支援 | 支援 |
| TyranoScript (NW.js) | `.sav` | 支援 | 支援 | 支援 |
| Unity (EasySave3 明文 / gzip / base64) | `.es3` | 支援 | — | 支援 |
| Unity PlayerPrefs | Windows Registry | 支援 | — | 支援 |
| Unreal Engine (GVAS) | `.sav` | 支援 | — | 支援 |
| Godot (Text Resource) | `.tres` / `.cfg` | 支援 | — | 支援 |
| Flash / Adobe AIR | `.sol` (AMF3) | 支援 | — | 支援 |
| Unity / WolfRPG / Clickteam / 一般 Win32 | — | — | — | 支援 |

---

## 建置與快速開始（Windows）

### 環境需求
- Windows 10 / 11（64-bit）
- [Rust Toolchain](https://rustup.rs/)（stable）

### 編譯指令
```powershell
git clone https://github.com/BMtobi/hgame-manager.git
cd hgame-manager
cargo build --release
```

編譯完成後於 `target\release\hgame_manager.exe` 取得單一執行檔；也可直接至 [Releases](https://github.com/BMtobi/hgame-manager/releases) 下載已編譯版本。

### 建議目錄結構
將執行檔與 `overlays/` 放在同一資料夾即可免安裝執行：

```text
Hgame管理/
├── hgame_manager.exe
├── overlays/
│   ├── live_nwjs_overlay.js
│   ├── live_rgss_hook.rb
│   └── LiveUnityOverlay.cs
├── game_catalog.csv       # （選填）未安裝／跨平台整理清單
├── game_catalog.md        # （選填）整理清單 Markdown 版
└── sync/                  # （自動產生）單向匯出、同步狀態與補丁覆蓋區
```

### 命令列工具參數
```powershell
hgame_manager.exe --list                # 列出掃描到的已安裝遊戲與引擎
hgame_manager.exe --export-owned        # 單向匯出乾淨清單至 sync/
hgame_manager.exe --install-all-hooks   # 批次安裝支援遊戲的 F10 即時面板
```

---

## 隱私與本機資料說明

所有個人設定、遊戲清單與快取均僅存放於執行檔同層目錄（已全數列入 `.gitignore`，絕不進入程式碼庫）：

- `cheat_config.json`：資料庫根目錄、獨立資料夾、排序偏好、智慧收藏與選填清單路徑
- `game_metadata.json`：顯示標題、編號、來源、標籤、收藏分類、筆記、評分與安裝／啟動路徑
- `library_cache.json`：快速啟動掃描快取
- `covers/`：本地 WebP 封面快取
- `backups/`：存檔修改前與中繼資料覆寫前自動建立的時間戳記備份（`_metadata/` 保留最近 20 份）
- `sync/`：雙端單向同步交換檔案與 `sync_status.json`

---

## 版本紀錄

- **v1.4.0**：
  - **Locale Emulator 與啟動參數**：支援於「資料庫」指定 `LEProc.exe` 絕對路徑，於「編輯資訊」設定個別遊戲啟動參數（雙引號與反斜線跳脫解析，不經過 shell）與預設透過 LE 啟動，並於已安裝遊戲右鍵選單提供「以 Locale Emulator 啟動」。
  - **健康檢查安全孤兒封面清理**：新增「空間清理（孤兒封面）」面板，手動掃描 `covers/` 並保護所有已安裝、未安裝清單與自訂封面（絕不刪除 `.orig` 備份）；具備兩段式確認、掃描狀態防呆與刪除前重新比對防護。
  - **模組化與視覺一致性**：將 `src/gui/modals.rs` 細分為 5 個領域子模組（`src/gui/modals/`），並將詳情頁重複的徽章與補丁狀態色彩收斂為 `src/gui/theme.rs` 統一常數。
  - 補齊 76 項自動化單元測試。
- **v1.3.0**：
  - 將 12,648 行 `gui.rs` 模組化拆分為 7 個清晰子模組（`src/gui/`）。
  - 全面移除舊版命名品牌字樣，統一使用 `live_*` / `LiveUnityOverlay.cs`（保留舊版 hook 偵測與清理相容）。
  - 精簡雙列工具列、折疊標籤列與右側「進階資訊」層級；移除雜訊 emoji 並收斂說明至 `?` 懸停提示。
  - 新增左側清單縮圖與狀態膠囊、封面牆懸停快捷「啟動／綁定」與未安裝暗化效果。
  - 新增鍵盤快捷鍵（`Ctrl+F`、`↑/↓`、`Enter`、`Esc`、`Ctrl+Z`）、雙擊啟動／綁定與 `Ctrl`/`Shift` 多選批次編輯。
  - 新增健康檢查、CSV 匯入預覽與結果報告、中繼資料復原與歷史備份還原、持久化同步狀態明細、智慧收藏與首次啟動三步驟引導。
  - 補齊 72 項自動化單元測試，並以真實執行畫面更新 README 截圖。
- **v1.2.0**：全新 Steam 雙欄遊戲庫與未安裝資料庫整合、功能嚴格隔離、純離線本地標籤、雙端單向同步與空清單防護。
- **v1.1.0**：穩定度、安全性、效能強化與 UI/UX 優化。
- **v1.0.0**：首次公開去個人化版本。

---

## 授權條款

本專案採用 [MIT License](LICENSE) 授權。
