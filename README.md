# ⚡ Hgame管理

以 **Rust 原生（`eframe` / `egui` + DirectX 12 `wgpu`）** 打造的單檔免安裝本機遊戲庫管理、標籤分類、多引擎存檔編輯與即時修改工具。

---

## ✨ 主要功能

### 1. 多資料庫遊戲庫管理
- **多資料夾資料庫**：透過 **📚 資料庫管理** 可新增／移除多個遊戲根目錄，支援分資料庫瀏覽與個別重掃，亦可手動加入單一獨立遊戲資料夾。
- **自動引擎偵測與啟動**：自動掃描子資料夾並辨識常見引擎與執行檔（支援深層子目錄結構），也可為個別遊戲手動指定 `.exe` 啟動檔（以相對路徑保存）。
- **極速非同步介面**：啟動時非同步背景掃描、畫廊虛擬捲動（`show_rows`）、WebP 封面快取與延遲解碼，大型遊戲庫也能流暢捲動。
- **多維度篩選與排序**：
  - 依 **引擎**、**來源分類（DLsite / Steam / 072 / 其他）**、**遊玩進度（全部 / 未遊玩 / 已遊玩）**、**資料庫**、**關鍵字** 與 **多標籤** 即時篩選。
  - **標籤快速跳選**：左鍵複選／取消標籤，**右鍵**直接跳選為單一標籤。
  - **4 種顯示排序**（支援升冪／降冪切換並自動記憶）：入資料庫時間、最近遊玩（自動記錄啟動與存檔時間）、名稱、遊戲上市時間（支援背景批次補抓）。
- **🎲 好手氣抽選**：從未標記「★ 已遊玩」的遊戲中隨機抽選，並提供一鍵開啟遊戲資料夾與商店頁面。

### 2. 商店資訊、標籤與 WebP 封面整合
- **跨平台支援**：同時支援 **DLsite（`RJ`/`VJ`/`BJ`/`RE`）**、**072Project（`RA`）** 與 **Steam（`AppID`）**，多商店並存時開啟商店頁面會彈出選擇視窗。
- **網址貼上自動擷取**：在編號欄或標籤輸入框直接貼上完整商店網址（DLsite / 072Project / Steam），自動忽略其他文字並擷取純編號。
- **⚡ 一鍵抓取全部資訊（DLsite 優先）**：單鍵背景抓取並套用**標題 + 官方繁中標籤 + 預覽圖封面（自動轉 WebP） + 上市日期**，多平台時以 DLsite 為主、缺漏欄位自動補抓 072Project／Steam。
- **彈性封面更換**：支援剪貼簿貼圖／貼網址、本機圖片匯入或直接抓取商店預覽圖，統一標準化為高壓縮 WebP 格式快取。

### 3. 多引擎存檔編輯、即時面板與通用記憶體掃描
- **遊戲內即時修改面板（F10 Hook）**：內建無侵入式安裝／移除（附原始檔自動備份），支援 RPG Maker MV / MZ、TyranoScript（NW.js）與 RGSS（XP / VX Ace）。
- **跨引擎存檔編輯器**：修改前自動建立時間戳記備份，支援檢視與編輯金幣、角色數值、變數、開關、道具／武器／防具與鍵值存檔。
- **通用 Win32 即時記憶體掃描與鎖定器**：支援 `Int32` / `Int64` / `Float` / `Double` 首次掃描、二次篩選、直接寫入與數值鎖定，適用於任意 Windows 遊戲。

---

## 🎮 支援引擎總覽

| 引擎類型 | 存檔格式 | 存檔編輯 | F10 即時面板 | 記憶體掃描 |
| :--- | :--- | :---: | :---: | :---: |
| RPG Maker MZ | `.rmmzsave` (zlib) | ✅ | ✅ | ✅ |
| RPG Maker MV | `.rpgsave` (LZ-String) | ✅ | ✅ | ✅ |
| RPG Maker XP / VX Ace (RGSS1 / RGSS3) | `.rxdata` / `.rvdata2` (Ruby Marshal) | ✅ | ✅ | ✅ |
| TyranoScript (NW.js) | `.sav` | ✅ | ✅ | ✅ |
| Unity (EasySave3 明文) | `.es3` | ✅ | — | ✅ |
| Flash / Adobe AIR | `.sol` (AMF3) | ✅ | — | ✅ |
| Unity / WolfRPG / Clickteam / 一般 Win32 | — | — | — | ✅ |

---

## 🛠 建置與執行（Windows）

### 環境需求
- Windows 10 / 11（64-bit）
- [Rust Toolchain](https://rustup.rs/)（stable）

### 編譯指令
```powershell
git clone https://github.com/BMtobi/hgame-manager.git
cd hgame-manager
cargo build --release
```

編譯完成後可於 `target\release\hgame_manager.exe` 取得單一執行檔。

### 目錄結構建議
將編譯好的 `hgame_manager.exe` 與本專案的 `overlays/` 資料夾放在同一目錄下執行：
```text
Hgame管理/
├── hgame_manager.exe
└── overlays/
    ├── mtool_nwjs_overlay.js
    └── mtool_rgss_hook.rb
```

首次開啟後，點擊右上角 **📚 資料庫管理** 新增您的遊戲根目錄即可開始使用。

---

## 🔒 本機資料與隱私
所有個人設定、遊戲清單與快取均僅儲存於執行檔同層目錄（已加入 `.gitignore`，不會包含於程式碼庫中）：
- `cheat_config.json`：資料庫根目錄、獨立資料夾與排序偏好
- `game_metadata.json`：遊戲顯示名稱、編號、來源、標籤、上市日期與最近遊玩時間
- `covers/`：本地 WebP 封面快取
- `backups/`：存檔修改前的自動備份

---

## 📄 授權條款
本專案採用 [MIT License](LICENSE) 授權。
