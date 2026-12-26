# Hgame管理

> 以 **Rust 原生（`eframe` / `egui` + DirectX 12 `wgpu`）** 打造的單檔免安裝 **Steam 風格跨平台遊戲庫管理、離線標籤分類、多引擎存檔編輯與即時修改工具**。

![Rust](https://img.shields.io/badge/Rust-2021_Edition-orange?style=flat-square&logo=rust)
![Platform](https://img.shields.io/badge/Platform-Windows_10%2F11_x64-0078D6?style=flat-square&logo=windows)
![Version](https://img.shields.io/badge/Release-v1.2.0-1C9A4E?style=flat-square)
![License](https://img.shields.io/badge/License-MIT-66C0F4?style=flat-square)

<p align="center">
  <img src="docs/hero-dual-pane.svg" alt="Hgame管理 Steam 雙欄遊戲庫介面示意" width="100%" />
</p>

---

## ✨ 特色亮點

- **Steam 雙欄遊戲庫 × 16:10 封面牆**：一鍵在「**雙欄**」與「**封面牆**」視圖間切換，採用統一扁平的 Steam 現代風按鈕系統（主動作強調色、次動作統一深灰藍扁平按鈕、精簡去噪音設計）。
- **未安裝也能統一翻找**：整合 **DLsite（`RJ`/`VJ`/`BJ`/`RE`）**、**072Project（`RA`）** 與 **Steam（`AppID`）**，支援匯入本地整理清單（`game_catalog.csv` / `.md`），即使尚未安裝於本機的作品也能瀏覽、搜尋、分類與撰寫筆記。
- **已安裝 / 未安裝嚴格功能隔離**：左側清單頂部提供 **全部 / 已安裝 / 未安裝** 分段切換，並透過能力矩陣（`capabilities_for` / `guard_action`）同時在介面與邏輯層隔離操作。
- **純離線「取得標籤 (本地)」**：僅讀取本地整理清單、`game_metadata.json`、補丁狀態覆蓋層與封面索引，**不額外連線抓取線上標籤**，確保離線隱私與速度。
- **多引擎存檔編輯 + F10 即時面板 + 通用記憶體掃描**：內建 8 大存檔解析器、無侵入式即時修改外掛，以及通用 Win32 記憶體掃描與數值鎖定。
- **雙端協作單向同步（Split-Authority）**：透過 `sync/cheat-owned-games.csv` 乾淨匯出已購清單（不含混雜標籤與本機路徑），並內建讀取失敗與空清單覆寫防護。

---

## 🧭 已安裝 vs 未安裝隔離設計

<p align="center">
  <img src="docs/isolation-comparison.svg" alt="已安裝與未安裝功能隔離對照" width="100%" />
</p>

| 功能 | 已安裝遊戲 | 未安裝資料庫條目 |
| :--- | :---: | :---: |
| 瀏覽、搜尋、收藏分類、評分、筆記、封面編輯 | ✅ | ✅ |
| 取得標籤（本地離線來源）與手動編輯標籤 | ✅ | ✅ |
| 商店頁面跳轉與補丁狀態提示（人類可讀繁中） | ✅ | ✅ |
| 手動綁定 / 解除綁定本地安裝資料夾 | ✅（解除） | ✅（綁定轉已安裝） |
| 啟動遊戲 / 開啟資料夾 / 指定 `.exe` | ✅ | 🚫 隱藏並阻斷 |
| F10 即時修改外掛 / 存檔編輯 / 記憶體掃描 | ✅ | 🚫 隱藏並阻斷 |
| 隨機抽選（僅抽選未遊玩項目） | ✅ | 🚫 排除 |

---

## 🗂 主要功能詳解

### 1. 跨來源統一遊戲庫與篩選
- **多資料庫根目錄管理**：支援新增／移除多個本地遊戲根目錄、分庫重掃，以及手動加入單一獨立資料夾。
- **智慧快取與多執行緒掃描**：啟動先從 `library_cache.json` 秒開，背景並行掃描並自動保留離線磁碟快取與手動綁定資料夾。
- **多維度即時篩選與排序**：
  - 依 **安裝狀態**、**平台來源（DLsite / Steam / 072 / 其他）**、**收藏分類**、**評分**、**遊玩進度**、**引擎**、**關鍵字** 與 **多標籤**（左鍵複選／右鍵單選跳轉）即時篩選。
  - 支援 **入庫時間、最近遊玩、名稱、上市日期** 升降冪排序並自動記憶偏好。

### 2. 完整資料編輯與商店整合
- **持久化中繼資料（`game_metadata.json`）**：可編輯顯示標題、編號、來源、標籤、收藏分類（`collections`）、個人筆記（`notes`）、評分（`rating`）、自訂封面與安裝／啟動路徑（`install_path` / `exe_path`）。
- **貼網址自動擷取編號**：支援 DLsite、072Project 與 Steam 網址直接貼上自動提取純 ID。
- **WebP 封面快取與 LRU 解碼**：支援剪貼簿貼圖、網址抓圖、本機匯入與背景多執行緒延遲解碼，大型遊戲庫捲動依舊流暢。

### 3. 雙端協作與資料安全

<p align="center">
  <img src="docs/architecture-flow.svg" alt="雙端協作單向同步架構圖" width="100%" />
</p>

- **乾淨匯出（`sync/cheat-owned-games.csv`）**：固定 8 欄（`canonical_id,dlsite_id,steam_appid,ra_id,title,store,release_date,dlsite_url`），無商店 ID 時自動以 FNV-1a 雜湊 `local:<16-hex>` 避免洩漏資料夾名稱。
- **嚴格防護機制**：
  - `game_metadata.json` 讀取失敗或解析異常時自動備份為 `.corrupt.bak` 並**鎖定磁碟寫入與雲端匯出**，防止空清單覆蓋既有資料。
  - 多個不同 `dlsite_id` 共用同一 `ra_id` 時自動保留各自獨立列並發出警示，絕不誤合併。
  - 內部補丁分類代號（`A`/`B`/`C`/`D`/`E`）一律轉換為人類可讀的繁體中文狀態標籤，UI 絕不暴露原始代碼。

---

## 🎮 支援引擎總覽

| 引擎類型 | 存檔格式 | 存檔編輯 | F10 即時面板 | 記憶體掃描 |
| :--- | :--- | :---: | :---: | :---: |
| RPG Maker MZ | `.rmmzsave` (zlib) | ✅ | ✅ | ✅ |
| RPG Maker MV | `.rpgsave` (LZ-String) | ✅ | ✅ | ✅ |
| RPG Maker XP / VX Ace (RGSS1 / RGSS3) | `.rxdata` / `.rvdata2` (Ruby Marshal) | ✅ | ✅ | ✅ |
| TyranoScript (NW.js) | `.sav` | ✅ | ✅ | ✅ |
| Unity (EasySave3 明文 / gzip / base64) | `.es3` | ✅ | — | ✅ |
| Unity PlayerPrefs | Windows Registry | ✅ | — | ✅ |
| Unreal Engine (GVAS) | `.sav` | ✅ | — | ✅ |
| Godot (Text Resource) | `.tres` / `.cfg` | ✅ | — | ✅ |
| Flash / Adobe AIR | `.sol` (AMF3) | ✅ | — | ✅ |
| Unity / WolfRPG / Clickteam / 一般 Win32 | — | — | — | ✅ |

---

## 🛠 建置與快速開始（Windows）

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
│   ├── mtool_nwjs_overlay.js
│   ├── mtool_rgss_hook.rb
│   └── MToolUnityOverlay.cs
├── game_catalog.csv       # （選填）未安裝／跨平台整理清單
├── game_catalog.md        # （選填）整理清單 Markdown 版
└── sync/                  # （自動產生）單向匯出與補丁狀態覆蓋區
```

### 命令列工具參數
```powershell
hgame_manager.exe --list                # 列出掃描到的已安裝遊戲與引擎
hgame_manager.exe --export-owned        # 單向匯出乾淨清單至 sync/
hgame_manager.exe --install-all-hooks   # 批次安裝支援遊戲的 F10 即時面板
```

---

## 🔒 隱私與本機資料說明

所有個人設定、遊戲清單與快取均僅存放於執行檔同層目錄（已全數列入 `.gitignore`，絕不進入程式碼庫）：

- `cheat_config.json`：資料庫根目錄、獨立資料夾、排序偏好與選填清單路徑
- `game_metadata.json`：顯示標題、編號、來源、標籤、收藏分類、筆記、評分與安裝／啟動路徑
- `library_cache.json`：快速啟動掃描快取
- `covers/`：本地 WebP 封面快取
- `backups/`：存檔修改前自動建立的時間戳記備份
- `sync/`：雙端單向同步交換檔案

---

## 📜 版本紀錄

- **v1.2.0**：全新 Steam 雙欄遊戲庫與未安裝資料庫整合、已安裝／未安裝功能嚴格隔離、純離線本地標籤取得、收藏／評分／筆記欄位、雙端協作單向同步與空清單防護、**統一 Steam 現代風按鈕與精簡 Emoji 改版**、補齊 64 項自動化測試。
- **v1.1.0**：穩定度、安全性、效能大幅強化與 UI/UX 優化。
- **v1.0.0**：首次公開去個人化版本。

---

## 📄 授權條款

本專案採用 [MIT License](LICENSE) 授權。
