<div align="center">
  <img src="assets/logo.svg" alt="Hgame管理 Logo" width="360" />

  <h1>Hgame管理 (hgame-manager)</h1>

  <p>
    <strong>以 Rust 原生打造的單檔免安裝 Steam 風格遊戲庫管理、離線標籤與多引擎存檔／即時修改工具。</strong><br/>
    整合 DLsite、072Project 與 Steam 已安裝及未安裝清單，專為低耗電 Windows 筆電與大型本機遊戲庫設計。
  </p>

  <p>
    <a href="https://github.com/BMtobi/hgame-manager/releases/latest"><img src="https://img.shields.io/github/v/release/BMtobi/hgame-manager?style=flat-square&color=1c9a4e" alt="Latest Release" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/github/license/BMtobi/hgame-manager?style=flat-square&color=66c0f4" alt="License" /></a>
    <img src="https://img.shields.io/badge/Rust-2021_Edition-e57324?style=flat-square&logo=rust&logoColor=white" alt="Rust 2021" />
    <img src="https://img.shields.io/badge/Platform-Windows_10%2F11_x64-0078d6?style=flat-square&logo=windows&logoColor=white" alt="Windows 10/11 x64" />
  </p>

  <p>
    <a href="#快速開始">快速開始</a> ·
    <a href="#介面預覽">介面預覽</a> ·
    <a href="#核心功能">核心功能</a> ·
    <a href="#支援引擎">支援引擎</a> ·
    <a href="https://github.com/BMtobi/hgame-manager/issues">回報問題</a>
  </p>
</div>

<p align="center">
  <img src="docs/screenshot-dual-pane.png" alt="Hgame管理 Steam 雙欄遊戲庫實機畫面" width="100%" />
</p>

---

## 為什麼使用 Hgame管理？

- **像 Steam 一樣整理未安裝與已安裝遊戲**：支援匯入跨平台整理清單（DLsite `RJ/VJ/BJ/RE`、072Project `RA`、Steam `AppID`），沒安裝的作品也能搜尋、分類、評分、記筆記，並在功能層嚴格隔離不可用的啟動與修改操作。
- **單檔原生、輕薄筆電友善**：預設使用 `wgpu` 省電模式（`LowPower`，驅動不相容時自動切換 `--glow` OpenGL），依 CPU 執行緒數自適應縮放封面解析度與 LRU 快取上限，清單與封面牆皆採虛擬捲動。
- **離線優先、不汙染個人資料**：標籤補抓僅讀取本地清單與快取，所有中繼資料保存於同層 `game_metadata.json`，覆寫前自動保留最近 20 份備份並支援 `Ctrl+Z` 復原。
- **一套工具搞定管理與修改**：內建多引擎存檔編輯器、無侵入式 F10 即時面板與通用 Win32 記憶體掃描，另支援個別遊戲 **Locale Emulator 轉區啟動與啟動參數**。

---

## 目錄

- [介面預覽](#介面預覽)
- [快速開始](#快速開始)
- [核心功能](#核心功能)
- [雙端協作與資料安全](#雙端協作與資料安全)
- [支援引擎](#支援引擎)
- [命令列參數與本機檔案](#命令列參數與本機檔案)
- [從原始碼建置與測試](#從原始碼建置與測試)
- [專案結構](#專案結構)
- [版本紀錄](#版本紀錄)
- [授權條款](#授權條款)

---

## 介面預覽

<table>
  <tr>
    <th align="center" width="55%">16:10 封面牆視圖</th>
    <th align="center" width="45%">精簡小視窗模式（960×640）</th>
  </tr>
  <tr>
    <td align="center">
      <img src="docs/screenshot-cover-gallery.png" alt="16:10 封面牆視圖" width="100%" />
    </td>
    <td align="center">
      <img src="docs/screenshot-compact.png" alt="960x640 精簡小視窗模式" width="100%" />
    </td>
  </tr>
</table>

---

## 快速開始

### 方式一：下載免安裝執行檔（建議）

1. 前往 [Releases](https://github.com/BMtobi/hgame-manager/releases/latest) 下載 `HgameManager-v1.4.0-windows-x64.zip`。
2. 解壓縮至任意資料夾，保持執行檔與 `overlays/` 在同一層：

```text
Hgame管理/
├── hgame_manager.exe
├── overlays/
│   ├── live_nwjs_overlay.js
│   ├── live_rgss_hook.rb
│   └── LiveUnityOverlay.cs
├── game_catalog.csv       # 選填：未安裝／跨平台整理清單
└── game_catalog.md        # 選填：整理清單 Markdown 版
```

3. 執行 `hgame_manager.exe`：首次開啟若資料庫為空，依畫面上的三步引導操作即可開始使用（**加入資料夾 → 匯入整理清單 → 補抓本地標籤**）。

---

## 核心功能

### 1. 已安裝 vs 未安裝嚴格隔離

程式透過 `capabilities_for` / `guard_action` 在 UI 與動作層同步強制隔離，避免誤操作未安裝條目：

| 操作項目 | 已安裝遊戲 | 未安裝資料庫條目 |
| :--- | :---: | :---: |
| 瀏覽、搜尋、收藏分類、評分、筆記、封面編輯 | 支援 | 支援 |
| 取得標籤（本地離線）與多選批次編輯 | 支援 | 支援 |
| 商店頁面連結與補丁狀態提示（繁中標籤） | 支援 | 支援 |
| 手動綁定／解除綁定本地資料夾 | 解除綁定 | 綁定轉為已安裝 |
| 啟動遊戲 / LE 轉區啟動 / 開啟資料夾 / 指定 `.exe` | 支援 | 隱藏並阻斷 |
| F10 即時修改外掛 / 存檔編輯 / 記憶體掃描 | 支援 | 隱藏並阻斷 |
| 隨機抽選（僅抽選未遊玩項目） | 支援 | 排除 |

### 2. 日常管理與批次整理

| 功能 | 說明 |
| :--- | :--- |
| **精簡雙列工具列** | 常駐「來源／收藏／進度」3 個高頻篩選，其餘評分、引擎、資料庫、排序與進階工具收合於「進階篩選」；標籤列預設折疊。 |
| **鍵盤與雙擊操作** | `Ctrl+F` 搜尋、`↑/↓` 移動、`Enter` 啟動或綁定、`Esc` 清除、`Ctrl+Z` 復原中繼資料，左清單雙擊直接啟動／綁定。 |
| **多選批次編輯** | `Ctrl+Click` / `Shift+Click` 複選，一次增刪標籤、設定收藏、評分或「已遊玩」（自動壓入單筆復原快照）。 |
| **智慧收藏（Filter Presets）** | 將常用搜尋與篩選條件存為具名預設，一鍵套用（儲存於 `cheat_config.json`）。 |
| **Locale Emulator 與啟動參數** | 於「資料庫」設定 `LEProc.exe` 絕對路徑；個別遊戲可設定預設轉區與啟動參數（無 shell 直接傳遞 argv，防注入）。 |
| **健康檢查與孤兒封面清理** | 集中偵測失效路徑、缺 `.exe`、重複 ID、缺封面、缺標籤與未綁定條目；內建兩段式確認的「孤兒封面清理」，保護已安裝、未安裝與自訂封面。 |
| **CSV 匯入預覽與復原** | 匯入前預覽新增／覆寫／衝突與含行號錯誤；`game_metadata.json` 覆寫前自動保留最近 20 份備份可一鍵還原。 |

---

## 雙端協作與資料安全

<p align="center">
  <img src="docs/architecture-flow.svg" alt="雙端協作單向同步架構圖" width="100%" />
</p>

- **單向乾淨匯出（`sync/cheat-owned-games.csv`）**：固定 8 欄（`canonical_id,dlsite_id,steam_appid,ra_id,title,store,release_date,dlsite_url`），不匯出混雜標籤與本機路徑；無商店 ID 時自動以 FNV-1a 雜湊產生 `local:<16-hex>`。
- **持久化同步狀態（`sync/sync_status.json`）**：頂部「同步雲端」旁顯示上次匯出時間、筆數與警示數，點擊可展開詳情。
- **毀損防護**：`game_metadata.json` 讀取異常時自動備份為 `.corrupt.bak` 並鎖定磁碟寫入與匯出，避免空清單覆蓋既有資料。
- **內部代碼隔離**：補丁分類原始代號不顯示於介面，一律轉換為人類可讀的繁體中文標籤。

---

## 支援引擎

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

## 命令列參數與本機檔案

### 實測可用 CLI 參數

```powershell
hgame_manager.exe --list                # 列出掃描到的已安裝遊戲與引擎
hgame_manager.exe --install-all-hooks   # 批次安裝支援遊戲的 F10 即時面板
hgame_manager.exe --export-owned        # 單向匯出乾淨已購清單至 sync/
hgame_manager.exe --test                # 執行本機遊戲庫與記憶體掃描自我測試
hgame_manager.exe --glow                # 強制使用 OpenGL (glow) 渲染模式啟動
```

### 本機資料檔案（皆不進入 Git）

| 檔案／資料夾 | 用途 |
| :--- | :--- |
| `cheat_config.json` | 資料庫根目錄、獨立資料夾、排序偏好、`le_proc_path`、智慧收藏與選填清單路徑 |
| `game_metadata.json` | 顯示標題、編號、來源、標籤、收藏、筆記、評分、封面、安裝／啟動路徑與 LE 參數 |
| `library_cache.json` | 啟動秒開快取 |
| `covers/` | 本機 WebP 封面快取 |
| `backups/` | 存檔修改備份與 `_metadata/` 最近 20 份中繼資料歷史快照 |
| `sync/` | 單向匯出的 `cheat-owned-games.csv` / `.md`、`sync_status.json` 與唯讀補丁覆蓋檔 |
| `crash.log` | 異常錯誤與 Panic 紀錄 |

---

## 從原始碼建置與測試

### 環境需求
- Windows 10 / 11（64-bit）
- [Rust Toolchain](https://rustup.rs/)（stable，Edition 2021）

### 編譯與驗證

```powershell
git clone https://github.com/BMtobi/hgame-manager.git
cd hgame-manager

# 格式、靜態檢查與單元測試
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

# 發行版編譯（輸出於 target\release\hgame_manager.exe）
cargo build --release
```

---

## 專案結構

```text
hgame-manager/
├── assets/                 # 應用程式圖示與 README 雙主題 SVG Logo
├── docs/                   # 實機截圖與雙端同步架構圖
├── overlays/               # F10 即時修改外掛腳本 (NW.js / RGSS / Unity)
└── src/
    ├── main.rs             # CLI 入口與 Panic 紀錄
    ├── catalog.rs          # 統一資料庫整合、健康檢查、匯入預覽與離線標籤
    ├── cloud_sync.rs       # 單向匯出、同步狀態持久化與補丁狀態唯讀覆蓋
    ├── cover_manager.rs    # WebP 封面快取與安全孤兒封面掃描／刪除
    ├── game_scanner.rs     # 多庫並行掃描、引擎偵測與設定檔／智慧收藏
    ├── metadata.rs         # game_metadata.json 讀寫、參數解析與復原堆疊
    ├── backup.rs           # 原子寫入與存檔／中繼資料備份管理
    ├── live_hook.rs        # 外掛安裝、偵測與舊版相容清除
    ├── memory_scanner.rs   # Win32 記憶體掃描與數值鎖定
    ├── save_*.rs           # 各引擎存檔解析器 (RMMV/MZ, RGSS, ES3, SOL, Tyrano, Godot, Unreal, UnityPrefs)
    └── gui/                # Steam 雙欄 / 封面牆 UI 模組
        ├── mod.rs          # App 狀態、事件迴圈與渲染啟動
        ├── theme.rs        # 色彩、圓角、間距與狀態徽章設計常數
        ├── library.rs      # 精簡工具列、左清單、封面牆與鍵盤快捷鍵
        ├── detail.rs       # 詳情頁主區、總覽與即時修改分頁
        ├── save_editor.rs  # RPG 與 KV 存檔編輯介面
        ├── memory.rs       # 記憶體掃描器介面
        └── modals/         # 獨立彈窗模組 (meta, health, sync_import, library)
```

---

## 版本紀錄

- **v1.4.0**：新增 Locale Emulator (`LEProc.exe`) 與啟動參數設定、健康檢查安全孤兒封面清理（兩段式確認＋防呆鎖定）、拆分 `src/gui/modals/` 5 個子模組、集中 `theme.rs` 徽章設計常數（76 項測試通過）。

<details>
<summary>展開早期版本紀錄（v1.0.0 – v1.3.0）</summary>

- **v1.3.0**：`gui.rs` 拆分為 7 個子模組、全面移除舊版品牌命名並統一為 `live_*`、精簡雙列工具列與折疊標籤列、清單縮圖與徽章、鍵盤快捷鍵與雙擊、多選批次編輯、健康檢查、CSV 匯入預覽、中繼資料復原與 20 份備份、同步狀態詳情、智慧收藏、首次啟動引導，並更新 3 張實機截圖（72 項測試通過）。
- **v1.2.0**：全新 Steam 雙欄遊戲庫與未安裝資料庫整合、功能嚴格隔離、純離線本地標籤、雙端單向同步與空清單防護。
- **v1.1.0**：穩定度、安全性、效能強化與 UI/UX 優化。
- **v1.0.0**：首次公開去個人化版本。

</details>

---

## 授權條款

本專案採用 [MIT License](LICENSE) 授權。
