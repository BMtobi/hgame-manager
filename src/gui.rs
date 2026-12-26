//! Native Rust GUI (egui/eframe) — Steam-Style Dual-Pane Unified Library Manager & 3-Tab Cheat Workspace.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::{Local, TimeZone};
use eframe::egui::{
    self, Align, Color32, ColorImage, FontData, FontDefinitions, FontFamily, Frame, Layout, Margin,
    RichText, Rounding, ScrollArea, Sense, Stroke, TextureHandle, TextureOptions, Vec2,
};
use image::DynamicImage;
use serde_json::json;

use crate::backup::{
    app_root, list_save_backups, restore_backup_file, restore_original_backup, BackupEntry,
};
use crate::catalog::{
    acquire_local_tags, capabilities_for, count_by_install_status, guard_action,
    load_curated_catalog, materialize_meta_from_entry, reconcile_library, CatalogLoadReport,
    GameAction, InstallFilter, InstallStatus, UnifiedGameEntry,
};
use crate::cloud_sync::{
    export_owned_catalog_safe, is_safe_http_url, sync_dir, url_host, CloudPatchIndex, ExportReport,
};
use crate::cover_manager::{
    build_cover_index, fetch_cover_image_by_code, fetch_cover_image_from_url,
    fetch_cover_image_from_url_opts, grab_image_from_clipboard, set_custom_cover_from_file,
    set_custom_cover_from_image,
};
use crate::game_scanner::{
    add_extra_game_folder, add_library_root, detect_bound_game, detect_single_game,
    library_display_name, load_library_cache, load_library_roots, load_startup_config,
    next_library_cache_seq, normalize_bound_game_entry, remove_extra_game_folder,
    remove_library_root, save_library_cache_seq, save_sort_pref,
    scan_multiple_libraries_with_bound, scan_single_library, sort_game_entries, GameEntry,
};
use crate::live_hook::{
    install_live_hook, is_live_hook_installed, read_live_state_from_bridge, resolve_bridge_dir,
    send_live_command, uninstall_live_hook, LiveState,
};
use crate::memory_bookmarks::{load_game_bookmarks, save_game_bookmarks, MemoryBookmark};
use crate::memory_scanner::{
    list_running_processes, MemoryScanner, ProcessInfo, ScanCandidate, ScanComparison,
    ScanValueType,
};
use crate::metadata::{
    apply_install_binding_fields, auto_extract_codes_from_folder_name,
    clear_install_binding_fields, collect_all_collections, collect_all_tags,
    collect_bound_install_paths, extract_any_store_code, fetch_all_store_info_opts,
    fetch_dlsite_title_release_by_rj, fetch_release_date_with_source,
    fetch_steam_title_release_by_id, fetch_tags_by_code, get_game_display_info,
    get_game_last_played, get_game_release_date, get_game_source_explicit, get_game_store_urls,
    get_game_tags, get_game_tags_slice, load_metadata_checked, normalize_collections,
    normalize_path_key, normalize_ra_code, normalize_rating, normalize_release_date,
    normalize_rj_code, normalize_steam_id, normalize_tags, record_game_last_played,
    resolve_saved_exe_path, save_metadata, set_game_exe_path, set_game_exe_path_in_memory,
    set_game_tags, MetadataMap, StoreBundle,
};
use crate::save_es3::UnityEs3SaveEditor;
use crate::save_godot::GodotTextSaveEditor;
use crate::save_rgss::RgssSaveEditor;
use crate::save_rmmv_mz::{ActorInfo, ItemInfo, RmmvMzSaveEditor, SwitchInfo, VarInfo};
use crate::save_sol::SolSaveEditor;
use crate::save_tyrano::{unlock_tyrano_system_cg, TyranoSaveEditor};
use crate::save_unity_prefs::UnityPlayerPrefsEditor;
use crate::save_unreal::UnrealGvasSaveEditor;

const BG_DARK: Color32 = Color32::from_rgb(14, 19, 26);
const BG_PANEL: Color32 = Color32::from_rgb(21, 28, 38);
const BG_CARD: Color32 = Color32::from_rgb(29, 39, 52);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(42, 55, 73);
const STEAM_BLUE: Color32 = Color32::from_rgb(102, 192, 244);
const ACCENT_BLUE: Color32 = Color32::from_rgb(36, 118, 224);
const BTN_SEC_BG: Color32 = Color32::from_rgb(38, 49, 64);
const BTN_SEC_BORDER: Color32 = Color32::from_rgb(54, 70, 90);
const BTN_SEC_HOVER: Color32 = Color32::from_rgb(52, 67, 88);
const BTN_PRIMARY_GREEN: Color32 = Color32::from_rgb(28, 154, 78);
const BTN_PRIMARY_AMBER: Color32 = Color32::from_rgb(194, 112, 24);
const BTN_DANGER_RED: Color32 = Color32::from_rgb(176, 42, 46);
const TEXT_MAIN: Color32 = Color32::from_rgb(236, 242, 248);
const TEXT_MUTED: Color32 = Color32::from_rgb(139, 155, 176);
const PLAYED_GOLD: Color32 = Color32::from_rgb(245, 158, 11);
const DISABLED_BG: Color32 = Color32::from_rgb(30, 36, 46);
const DISABLED_TEXT: Color32 = Color32::from_rgb(100, 116, 139);
const PLAYED_TAG: &str = "已遊玩";
/// Adaptive cover decode/cache limits based on CPU parallelism:
/// - `<= 4` threads (lightweight laptops): 640x400, 120 textures
/// - `5..=8` threads (mid-range): 800x500, 160 textures
/// - `> 8` threads (high-end desktops / 4K): 1024x640, 220 textures
fn cover_limits() -> (u32, u32, usize) {
    static LIMITS: std::sync::OnceLock<(u32, u32, usize)> = std::sync::OnceLock::new();
    *LIMITS.get_or_init(|| {
        let threads = thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        if threads <= 4 {
            (640, 400, 120)
        } else if threads <= 8 {
            (800, 500, 160)
        } else {
            (1024, 640, 220)
        }
    })
}

fn max_cover_textures() -> usize {
    cover_limits().2
}

fn is_save_supported(engine: &str) -> bool {
    matches!(
        engine,
        "RMMZ"
            | "RMMV"
            | "RGSS1"
            | "RGSS3"
            | "TyranoScript"
            | "Flash_SOL"
            | "Unity_ES3"
            | "Unity_Mono"
            | "Unity_IL2CPP"
            | "Unity"
            | "Unreal"
            | "Godot"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LibraryViewMode {
    SteamDualPane,
    CoverGallery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlayedFilter {
    All,
    Unplayed,
    Played,
}

impl PlayedFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "全部進度",
            Self::Unplayed => "☆ 未遊玩",
            Self::Played => "★ 已遊玩",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceFilter {
    All,
    DLsite,
    Steam,
    P072,
    Other,
}

impl SourceFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "全部來源",
            Self::DLsite => "DLsite",
            Self::Steam => "Steam",
            Self::P072 => "072",
            Self::Other => "其他",
        }
    }

    fn matches(self, entry: &UnifiedGameEntry) -> bool {
        match self {
            Self::All => true,
            Self::DLsite => entry.source == "DLsite",
            Self::Steam => entry.source == "Steam" || !entry.steam_id.is_empty(),
            Self::P072 => entry.source == "072" || !entry.ra.is_empty(),
            Self::Other => {
                entry.source == "其他"
                    && entry.rj.is_empty()
                    && entry.steam_id.is_empty()
                    && entry.ra.is_empty()
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CollectionFilter {
    All,
    Uncategorized,
    Named(String),
}

impl CollectionFilter {
    fn label(&self) -> String {
        match self {
            Self::All => "全部收藏".to_string(),
            Self::Uncategorized => "未分類".to_string(),
            Self::Named(n) => n.clone(),
        }
    }

    fn matches(&self, collections: &[String]) -> bool {
        match self {
            Self::All => true,
            Self::Uncategorized => collections.is_empty(),
            Self::Named(name) => collections.iter().any(|c| c.eq_ignore_ascii_case(name)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RatingFilter {
    All,
    RatedOnly,
    AtLeast(u8),
}

impl RatingFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "全部評分",
            Self::RatedOnly => "已評分",
            Self::AtLeast(4) => "4★ 以上",
            Self::AtLeast(5) => "5★ 精選",
            Self::AtLeast(_) => "已評分",
        }
    }

    fn matches(self, rating: Option<u8>) -> bool {
        match self {
            Self::All => true,
            Self::RatedOnly => rating.is_some(),
            Self::AtLeast(min_r) => rating.is_some_and(|r| r >= min_r),
        }
    }
}

enum ActiveSaveEditor {
    RmmvMz(Box<RmmvMzSaveEditor>),
    Rgss(Box<RgssSaveEditor>),
    Tyrano(TyranoSaveEditor),
    Sol(SolSaveEditor),
    Es3(UnityEs3SaveEditor),
    UnityPrefs(UnityPlayerPrefsEditor),
    Unreal(UnrealGvasSaveEditor),
    GodotText(GodotTextSaveEditor),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetailTab {
    Overview,
    LiveHook,
    SaveEditor,
    MemoryScanner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveSubTab {
    ActorsGold,
    Variables,
    Switches,
    Inventory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemRightTab {
    Frozen,
    Bookmarks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EngineFilter {
    All,
    Unity,
    UnrealGodot,
    RmmvMz,
    Rgss,
    Tyrano,
    FlashEs3,
    Win32Wolf,
}

impl EngineFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "全部引擎",
            Self::Unity => "Unity",
            Self::UnrealGodot => "UE / Godot",
            Self::RmmvMz => "RMMZ / MV",
            Self::Rgss => "RGSS (XP/VX)",
            Self::Tyrano => "Tyrano",
            Self::FlashEs3 => "Flash / SOL",
            Self::Win32Wolf => "Win32 / ADV / Wolf",
        }
    }

    fn matches(self, entry: &UnifiedGameEntry) -> bool {
        match self {
            Self::All => true,
            _ => entry.installed.as_ref().is_some_and(|g| {
                let engine = g.engine.as_str();
                match self {
                    Self::All => true,
                    Self::Unity => engine.starts_with("Unity"),
                    Self::UnrealGodot => matches!(engine, "Unreal" | "Godot"),
                    Self::RmmvMz => matches!(engine, "RMMZ" | "RMMV"),
                    Self::Rgss => engine.starts_with("RGSS"),
                    Self::Tyrano => engine == "TyranoScript",
                    Self::FlashEs3 => engine == "Flash_SOL",
                    Self::Win32Wolf => matches!(
                        engine,
                        "Clickteam_Win32" | "WolfRPG" | "Kirikiri" | "Electron" | "ADV_PAC"
                    ),
                }
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SwitchSortMode {
    ById,
    OnFirst,
    OffFirst,
    OnlyOn,
    OnlyOff,
}

impl SwitchSortMode {
    fn label(self) -> &'static str {
        match self {
            Self::ById => "ID 順序",
            Self::OnFirst => "ON 優先",
            Self::OffFirst => "OFF 優先",
            Self::OnlyOn => "僅 ON",
            Self::OnlyOff => "僅 OFF",
        }
    }
}

struct CoverModalState {
    meta_key: String,
    folder_display: String,
    code_input: String,
    url_input: String,
    pending_img: Option<DynamicImage>,
    preview_tex: Option<TextureHandle>,
    status_msg: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GameSortBy {
    DateAdded,
    LastPlayed,
    Name,
    ReleaseDate,
    Rating,
    InstallStatus,
}

impl GameSortBy {
    fn label(self) -> &'static str {
        match self {
            Self::DateAdded => "入資料庫時間",
            Self::LastPlayed => "最近遊玩",
            Self::Name => "名稱",
            Self::ReleaseDate => "遊戲上市時間",
            Self::Rating => "個人評分",
            Self::InstallStatus => "安裝狀態",
        }
    }

    fn as_key(self) -> &'static str {
        match self {
            Self::DateAdded => "date_added",
            Self::LastPlayed => "last_played",
            Self::Name => "name",
            Self::ReleaseDate => "release_date",
            Self::Rating => "rating",
            Self::InstallStatus => "install_status",
        }
    }

    fn from_key(k: &str) -> Self {
        match k {
            "date_added" => Self::DateAdded,
            "last_played" => Self::LastPlayed,
            "release_date" => Self::ReleaseDate,
            "rating" => Self::Rating,
            "install_status" => Self::InstallStatus,
            _ => Self::Name,
        }
    }

    fn default_asc(self) -> bool {
        matches!(self, Self::Name | Self::InstallStatus)
    }

    fn dir_label(self, asc: bool) -> &'static str {
        match (self, asc) {
            (Self::Name, true) => "↑ A→Z",
            (Self::Name, false) => "↓ Z→A",
            (Self::Rating, true) => "↑ 低→高",
            (Self::Rating, false) => "↓ 高→低",
            (Self::InstallStatus, true) => "● 已安裝優先",
            (Self::InstallStatus, false) => "○ 未安裝優先",
            (_, true) => "↑ 舊→新",
            (_, false) => "↓ 新→舊",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BatchMode {
    Full,
    DatesOnly,
}

#[derive(Debug, Clone)]
enum PendingDirtyAction {
    SelectGame {
        meta_key: String,
        prefer_cheat_tab: bool,
    },
    SelectSave(usize),
    ManualOpenSave(PathBuf),
    ReloadSave,
    RestoreOriginal,
    RestoreBackup(PathBuf),
    OpenUnityPrefs,
}

struct BatchBackfillJob {
    meta_key: String,
    rj: String,
    ra: String,
    steam_id: String,
    needs_title: bool,
    needs_tags: bool,
    needs_date: bool,
    needs_cover: bool,
}

enum BatchBackfillMsg {
    Progress {
        meta_key: String,
        rj: String,
        ra: String,
        title: Option<String>,
        tags: Vec<String>,
        release_date: Option<String>,
        cover_path: Option<PathBuf>,
        done: usize,
        total: usize,
    },
    Finished {
        updated: usize,
        total: usize,
        cancelled: bool,
    },
}

struct BatchBackfillState {
    rx: Receiver<BatchBackfillMsg>,
    cancel: Arc<AtomicBool>,
    mode: BatchMode,
    done: usize,
    total: usize,
    updated: usize,
}

struct MetaModalState {
    meta_key: String,
    folder_display: String,
    display_name: String,
    rj_code: String,
    ra_code: String,
    steam_id: String,
    release_date: String,
    source: String,
    collections_input: String,
    rating_val: Option<u8>,
    notes_input: String,
    install_path_input: String,
    exe_path_input: String,
    status_msg: String,
}

struct TagModalState {
    meta_key: String,
    folder_display: String,
    display_name: String,
    rj_code: String,
    ra_code: String,
    steam_id: String,
    tags: Vec<String>,
    new_tag_input: String,
    tag_search: String,
    status_msg: String,
}

struct StorePickerModalState {
    game_title: String,
    urls: Vec<(String, String)>,
}

struct ActorModalState {
    actor_id: usize,
    actor_name: String,
    level: String,
    hp: String,
    mhp: String,
    mp: String,
    mmp: String,
    orig_mhp: Option<i64>,
    orig_mmp: Option<i64>,
    exp: String,
    param_plus: [String; 8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GalleryFilterKey {
    data_version: u64,
    search_query: String,
    install_filter: InstallFilter,
    engine_filter: EngineFilter,
    source_filter: SourceFilter,
    collection_filter: CollectionFilter,
    rating_filter: RatingFilter,
    played_filter: PlayedFilter,
    sort_by: GameSortBy,
    sort_asc: bool,
    selected_library_filter: Option<PathBuf>,
    selected_tags: BTreeSet<String>,
}

enum BgEvent {
    MemScanDone {
        pid: u32,
        vtype: ScanValueType,
        candidates: Vec<ScanCandidate>,
        status: String,
    },
    CoverPreviewReady {
        meta_key: String,
        result: Result<(DynamicImage, String), String>,
    },
    QuickCoverApplied {
        meta_key: String,
        result: Result<(PathBuf, String), String>,
    },
    MetaFieldFetched {
        meta_key: String,
        title: Option<String>,
        release_date: Option<String>,
        status: String,
    },
    TagsFetched {
        meta_key: String,
        tags: Vec<String>,
        status: String,
    },
    LiveStatePolled {
        target_dir: PathBuf,
        state: LiveState,
    },
    CloudExportFinished {
        result: Result<ExportReport, String>,
        open_folder: bool,
    },
    MetadataSaveFailed(String),
}

struct FullFetchResultMsg {
    meta_key: String,
    rj: String,
    ra: String,
    steam_id: String,
    result: Result<(StoreBundle, Option<PathBuf>), String>,
}

struct ScanResultMsg {
    target_root: Option<PathBuf>,
    scanned: Vec<GameEntry>,
    catalog_report: CatalogLoadReport,
    patch_index: CloudPatchIndex,
}

enum SidebarAction {
    SwitchGame(String),
    OpenCheat(String),
    Launch(String),
    OpenFolder(String),
    OpenStore(String),
    PickExe(String),
    BindInstall(String),
    UnbindInstall(String),
    AcquireLocalTags(String),
    TogglePlayed(String),
    PasteCover(String),
    OpenCoverModal(String),
    OpenMetaModal(String),
    OpenTagModal(String),
    FullFetch(String),
    RemoveExtra(PathBuf),
}

pub struct CheatGuiApp {
    library_roots: Vec<PathBuf>,
    installed_games: Vec<GameEntry>,
    catalog_report: CatalogLoadReport,
    unified_games: Vec<UnifiedGameEntry>,
    metadata: MetadataMap,
    cloud_patch_index: CloudPatchIndex,
    metadata_load_blocked: bool,
    metadata_load_error: Option<String>,
    metadata_dirty_on_disk: bool,
    #[cfg(test)]
    test_skip_disk_io: bool,
    data_version: u64,
    cached_filter_key: Option<GalleryFilterKey>,
    cached_filtered_indices: Vec<usize>,
    cached_tags_version: u64,
    cached_all_tags: Vec<(String, usize)>,
    cached_all_collections: Vec<(String, usize)>,
    cached_counts: (usize, usize, usize),
    cached_missing_release_cnt: usize,
    cached_unplayed_count: usize,
    cover_textures: HashMap<String, (PathBuf, TextureHandle)>,
    cover_index_cache: Option<HashMap<String, PathBuf>>,
    meta_save_tx: Option<Sender<(Vec<u8>, MetadataMap)>>,
    meta_save_handle: Option<thread::JoinHandle<()>>,
    cached_exe_exists: Option<(String, bool)>,
    cached_can_unbind: Option<(String, u64, Result<PathBuf, String>)>,
    cover_missing: HashSet<String>,
    cover_lru: VecDeque<String>,
    cover_loading: HashSet<String>,
    cover_req_seq: u64,
    cover_active_req: HashMap<String, u64>,
    cover_worker_txs: Vec<Sender<(u64, String, PathBuf)>>,
    cover_next_worker: usize,
    cover_res_rx: Receiver<(u64, String, PathBuf, Option<ColorImage>)>,
    scan_res_rx: Option<Receiver<ScanResultMsg>>,
    is_scanning: bool,
    pending_rescan: Option<Option<PathBuf>>,
    batch_backfill: Option<BatchBackfillState>,
    full_fetch_rx: Option<Receiver<FullFetchResultMsg>>,
    is_full_fetching: bool,
    bg_tx: Sender<BgEvent>,
    bg_rx: Receiver<BgEvent>,
    mem_scanning: bool,
    retired_textures: Vec<(u8, TextureHandle)>,

    // Navigation & Filtering
    view_mode: LibraryViewMode,
    selected_meta_key: Option<String>,
    search_query: String,
    install_filter: InstallFilter,
    engine_filter: EngineFilter,
    source_filter: SourceFilter,
    collection_filter: CollectionFilter,
    rating_filter: RatingFilter,
    played_filter: PlayedFilter,
    sort_by: GameSortBy,
    sort_asc: bool,
    selected_library_filter: Option<PathBuf>,
    selected_tags: BTreeSet<String>,
    tags_expanded: bool,
    status_toast: String,

    // Detail & Overview Workspace State
    detail_tab: DetailTab,
    overview_edit_key: Option<String>,
    overview_collections_input: String,
    overview_notes_input: String,
    overview_rating_val: Option<u8>,
    live_bridge_dir: Option<(PathBuf, bool)>,
    live_poll_in_flight: bool,
    live_state: Option<LiveState>,
    last_live_poll: Instant,
    live_gold_input: String,
    live_god_mode: bool,
    live_no_clip: bool,
    live_no_encounter: bool,
    live_var_id_input: String,
    live_var_val_input: String,
    live_sw_id_input: String,
    live_sw_val: bool,

    // Save Editor State
    selected_save_idx: usize,
    save_editor: Option<ActiveSaveEditor>,
    save_edit_rev: u64,
    backup_history_cache: Option<(PathBuf, Vec<BackupEntry>)>,
    cached_var_key: Option<(u64, String)>,
    cached_vars_total: usize,
    cached_var_rows: Vec<VarInfo>,
    cached_sw_key: Option<(u64, String, SwitchSortMode)>,
    cached_sw_total: usize,
    cached_sw_on: usize,
    cached_sw_rows: Vec<SwitchInfo>,
    cached_inv_key: Option<(u64, String, String)>,
    cached_inv_rows: Vec<ItemInfo>,
    cached_kv_key: Option<(u64, String)>,
    cached_kv_rows: Vec<(String, String, String, bool)>,
    pending_dirty_action: Option<PendingDirtyAction>,
    save_sub_tab: SaveSubTab,
    save_gold_input: String,
    save_var_search: String,
    save_var_step: i64,
    save_sw_search: String,
    save_sw_mode: SwitchSortMode,
    save_inv_category: String,
    save_inv_search: String,
    save_kv_search: String,
    save_dirty: bool,
    edit_var_id: Option<usize>,
    edit_var_val: String,
    edit_item_id: Option<usize>,
    edit_item_count: String,
    edit_kv_key: Option<String>,
    edit_kv_val: String,

    // Memory Scanner State
    processes: Vec<ProcessInfo>,
    selected_proc_idx: usize,
    mem_scanner: Option<MemoryScanner>,
    mem_prev_candidates: Vec<ScanCandidate>,
    mem_val_type: ScanValueType,
    mem_scan_input: String,
    mem_write_input: String,
    mem_freeze_label: String,
    mem_status: String,
    mem_bookmarks_game: Option<String>,
    mem_bookmarks: Vec<MemoryBookmark>,
    mem_bookmark_vals: Vec<Option<f64>>,
    mem_right_tab: MemRightTab,

    // Modals
    cover_modal: Option<CoverModalState>,
    meta_modal: Option<MetaModalState>,
    tag_modal: Option<TagModalState>,
    actor_modal: Option<ActorModalState>,
    lucky_modal: Option<String>,
    lucky_nonce: u64,
    library_modal_open: bool,
    store_picker_modal: Option<StorePickerModalState>,
}

impl CheatGuiApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_cjk_fonts(&cc.egui_ctx);
        setup_steam_theme(&cc.egui_ctx);

        let (library_roots, saved_sort_key, saved_sort_asc) = load_startup_config();
        let (metadata, meta_load_err) = load_metadata_checked();
        let catalog_report = load_curated_catalog();
        let cloud_patch_index = CloudPatchIndex::default();
        let metadata_load_blocked = meta_load_err.is_some();
        let initial_toast = meta_load_err
            .as_ref()
            .map(|e| format!("❌ 無法讀取 metadata（已鎖定自動儲存以免覆蓋）: {e}"))
            .unwrap_or_default();
        let mut installed_games = load_library_cache();
        apply_saved_exe_overrides(&mut installed_games, &metadata);
        let had_cached_games = !installed_games.is_empty();

        // Scale cover decoder threads conservatively (1..=2) so 4C/4T laptops stay responsive
        let worker_count = thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(1, 2))
            .unwrap_or(2);
        let (res_tx, cover_res_rx) = mpsc::channel::<(u64, String, PathBuf, Option<ColorImage>)>();
        let mut cover_worker_txs = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let (tx_w, rx_w) = mpsc::channel::<(u64, String, PathBuf)>();
            let tx_res = res_tx.clone();
            let repaint_ctx = cc.egui_ctx.clone();
            thread::spawn(move || {
                while let Ok((req_id, key, path)) = rx_w.recv() {
                    let decoded = decode_color_image_from_path(&path);
                    let _ = tx_res.send((req_id, key, path, decoded));
                    repaint_ctx.request_repaint();
                }
            });
            cover_worker_txs.push(tx_w);
        }

        let (bg_tx, bg_rx) = mpsc::channel::<BgEvent>();
        let sort_by = GameSortBy::from_key(&saved_sort_key);
        let sort_asc = saved_sort_asc.unwrap_or_else(|| sort_by.default_asc());

        let (meta_save_tx, meta_save_rx) = mpsc::channel::<(Vec<u8>, MetadataMap)>();
        let bg_tx_meta = bg_tx.clone();
        let meta_save_handle = thread::spawn(move || {
            while let Ok((mut latest_bytes, mut latest_meta)) = meta_save_rx.recv() {
                // Coalesce burst edits queued while waiting for Google Drive I/O
                while let Ok((b, m)) = meta_save_rx.try_recv() {
                    latest_bytes = b;
                    latest_meta = m;
                }
                if let Err(e) = crate::metadata::save_metadata_bytes(&latest_bytes) {
                    let _ = bg_tx_meta.send(BgEvent::MetadataSaveFailed(format!(
                        "寫入 game_metadata.json 失敗: {e}"
                    )));
                    continue;
                }
                let result =
                    export_owned_catalog_safe(&latest_meta, true).map_err(|e| e.to_string());
                let _ = bg_tx_meta.send(BgEvent::CloudExportFinished {
                    result,
                    open_folder: false,
                });
            }
        });

        let mut app = Self {
            library_roots,
            installed_games,
            catalog_report,
            unified_games: Vec::new(),
            metadata,
            cloud_patch_index,
            metadata_load_blocked,
            metadata_load_error: meta_load_err,
            metadata_dirty_on_disk: false,
            #[cfg(test)]
            test_skip_disk_io: false,
            data_version: 1,
            cached_filter_key: None,
            cached_filtered_indices: Vec::new(),
            cached_tags_version: 0,
            cached_all_tags: Vec::new(),
            cached_all_collections: Vec::new(),
            cached_counts: (0, 0, 0),
            cached_missing_release_cnt: 0,
            cached_unplayed_count: 0,
            cover_textures: HashMap::new(),
            cover_index_cache: None,
            meta_save_tx: Some(meta_save_tx),
            meta_save_handle: Some(meta_save_handle),
            cached_exe_exists: None,
            cached_can_unbind: None,
            cover_missing: HashSet::new(),
            cover_lru: VecDeque::new(),
            cover_loading: HashSet::new(),
            cover_req_seq: 0,
            cover_active_req: HashMap::new(),
            cover_worker_txs,
            cover_next_worker: 0,
            cover_res_rx,
            scan_res_rx: None,
            is_scanning: false,
            pending_rescan: None,
            batch_backfill: None,
            full_fetch_rx: None,
            is_full_fetching: false,
            bg_tx,
            bg_rx,
            mem_scanning: false,
            retired_textures: Vec::new(),
            view_mode: LibraryViewMode::SteamDualPane,
            selected_meta_key: None,
            search_query: String::new(),
            install_filter: InstallFilter::All,
            engine_filter: EngineFilter::All,
            source_filter: SourceFilter::All,
            collection_filter: CollectionFilter::All,
            rating_filter: RatingFilter::All,
            played_filter: PlayedFilter::All,
            sort_by,
            sort_asc,
            selected_library_filter: None,
            selected_tags: BTreeSet::new(),
            tags_expanded: false,
            status_toast: initial_toast,
            detail_tab: DetailTab::Overview,
            overview_edit_key: None,
            overview_collections_input: String::new(),
            overview_notes_input: String::new(),
            overview_rating_val: None,
            live_bridge_dir: None,
            live_poll_in_flight: false,
            live_state: None,
            last_live_poll: Instant::now() - Duration::from_secs(5),
            live_gold_input: "9999999".to_string(),
            live_god_mode: false,
            live_no_clip: false,
            live_no_encounter: false,
            live_var_id_input: "1".to_string(),
            live_var_val_input: "1".to_string(),
            live_sw_id_input: "1".to_string(),
            live_sw_val: true,
            selected_save_idx: 0,
            save_editor: None,
            save_edit_rev: 1,
            backup_history_cache: None,
            cached_var_key: None,
            cached_vars_total: 0,
            cached_var_rows: Vec::new(),
            cached_sw_key: None,
            cached_sw_total: 0,
            cached_sw_on: 0,
            cached_sw_rows: Vec::new(),
            cached_inv_key: None,
            cached_inv_rows: Vec::new(),
            cached_kv_key: None,
            cached_kv_rows: Vec::new(),
            pending_dirty_action: None,
            save_sub_tab: SaveSubTab::ActorsGold,
            save_gold_input: String::new(),
            save_var_search: String::new(),
            save_var_step: 1,
            save_sw_search: String::new(),
            save_sw_mode: SwitchSortMode::ById,
            save_inv_category: "items".to_string(),
            save_inv_search: String::new(),
            save_kv_search: String::new(),
            save_dirty: false,
            edit_var_id: None,
            edit_var_val: String::new(),
            edit_item_id: None,
            edit_item_count: String::new(),
            edit_kv_key: None,
            edit_kv_val: String::new(),
            processes: Vec::new(),
            selected_proc_idx: 0,
            mem_scanner: None,
            mem_prev_candidates: Vec::new(),
            mem_val_type: ScanValueType::Int32,
            mem_scan_input: String::new(),
            mem_write_input: "99999".to_string(),
            mem_freeze_label: "鎖定數值".to_string(),
            mem_status: "請選擇正在執行的遊戲處理程序後點擊「附加進程」".to_string(),
            mem_bookmarks_game: None,
            mem_bookmarks: Vec::new(),
            mem_bookmark_vals: Vec::new(),
            mem_right_tab: MemRightTab::Frozen,
            cover_modal: None,
            meta_modal: None,
            tag_modal: None,
            actor_modal: None,
            lucky_modal: None,
            lucky_nonce: 0,
            library_modal_open: false,
            store_picker_modal: None,
        };
        app.rebuild_unified_library();
        app.ensure_gallery_cache();
        if let Some(first_idx) = app.cached_filtered_indices.first().copied() {
            if let Some(first_key) = app.unified_games.get(first_idx).map(|e| e.meta_key.clone()) {
                app.apply_selected_entry(&first_key, false);
            }
        }
        app.start_async_rescan(&cc.egui_ctx, None);
        if had_cached_games && !app.metadata_load_blocked {
            let (total, inst, uninst) = app.cached_counts;
            app.status_toast = format!(
                "🔄 已從快取載入 {total} 款遊戲（已安裝 {inst} / 未安裝 {uninst}），背景同步更新中..."
            );
        }
        app
    }

    #[cfg(test)]
    fn new_for_test(
        library_roots: Vec<PathBuf>,
        installed_games: Vec<GameEntry>,
        catalog_report: CatalogLoadReport,
        metadata: MetadataMap,
        metadata_load_blocked: bool,
    ) -> Self {
        let (_res_tx, cover_res_rx) = mpsc::channel::<(u64, String, PathBuf, Option<ColorImage>)>();
        let (bg_tx, bg_rx) = mpsc::channel::<BgEvent>();

        let mut app = Self {
            library_roots,
            installed_games,
            catalog_report,
            unified_games: Vec::new(),
            metadata,
            cloud_patch_index: CloudPatchIndex::default(),
            metadata_load_blocked,
            metadata_load_error: metadata_load_blocked
                .then(|| "test metadata load error".to_string()),
            metadata_dirty_on_disk: false,
            test_skip_disk_io: true,
            data_version: 1,
            cached_filter_key: None,
            cached_filtered_indices: Vec::new(),
            cached_tags_version: 0,
            cached_all_tags: Vec::new(),
            cached_all_collections: Vec::new(),
            cached_counts: (0, 0, 0),
            cached_missing_release_cnt: 0,
            cached_unplayed_count: 0,
            cover_textures: HashMap::new(),
            cover_index_cache: None,
            meta_save_tx: None,
            meta_save_handle: None,
            cached_exe_exists: None,
            cached_can_unbind: None,
            cover_missing: HashSet::new(),
            cover_lru: VecDeque::new(),
            cover_loading: HashSet::new(),
            cover_req_seq: 0,
            cover_active_req: HashMap::new(),
            cover_worker_txs: Vec::new(),
            cover_next_worker: 0,
            cover_res_rx,
            scan_res_rx: None,
            is_scanning: false,
            pending_rescan: None,
            batch_backfill: None,
            full_fetch_rx: None,
            is_full_fetching: false,
            bg_tx,
            bg_rx,
            mem_scanning: false,
            retired_textures: Vec::new(),
            view_mode: LibraryViewMode::SteamDualPane,
            selected_meta_key: None,
            search_query: String::new(),
            install_filter: InstallFilter::All,
            engine_filter: EngineFilter::All,
            source_filter: SourceFilter::All,
            collection_filter: CollectionFilter::All,
            rating_filter: RatingFilter::All,
            played_filter: PlayedFilter::All,
            sort_by: GameSortBy::Name,
            sort_asc: true,
            selected_library_filter: None,
            selected_tags: BTreeSet::new(),
            tags_expanded: false,
            status_toast: String::new(),
            detail_tab: DetailTab::Overview,
            overview_edit_key: None,
            overview_collections_input: String::new(),
            overview_notes_input: String::new(),
            overview_rating_val: None,
            live_bridge_dir: None,
            live_poll_in_flight: false,
            live_state: None,
            last_live_poll: Instant::now(),
            live_gold_input: "9999999".to_string(),
            live_god_mode: false,
            live_no_clip: false,
            live_no_encounter: false,
            live_var_id_input: "1".to_string(),
            live_var_val_input: "1".to_string(),
            live_sw_id_input: "1".to_string(),
            live_sw_val: true,
            selected_save_idx: 0,
            save_editor: None,
            save_edit_rev: 1,
            backup_history_cache: None,
            cached_var_key: None,
            cached_vars_total: 0,
            cached_var_rows: Vec::new(),
            cached_sw_key: None,
            cached_sw_total: 0,
            cached_sw_on: 0,
            cached_sw_rows: Vec::new(),
            cached_inv_key: None,
            cached_inv_rows: Vec::new(),
            cached_kv_key: None,
            cached_kv_rows: Vec::new(),
            pending_dirty_action: None,
            save_sub_tab: SaveSubTab::ActorsGold,
            save_gold_input: String::new(),
            save_var_search: String::new(),
            save_var_step: 1,
            save_sw_search: String::new(),
            save_sw_mode: SwitchSortMode::ById,
            save_inv_category: "items".to_string(),
            save_inv_search: String::new(),
            save_kv_search: String::new(),
            save_dirty: false,
            edit_var_id: None,
            edit_var_val: String::new(),
            edit_item_id: None,
            edit_item_count: String::new(),
            edit_kv_key: None,
            edit_kv_val: String::new(),
            processes: Vec::new(),
            selected_proc_idx: 0,
            mem_scanner: None,
            mem_prev_candidates: Vec::new(),
            mem_val_type: ScanValueType::Int32,
            mem_scan_input: String::new(),
            mem_write_input: "99999".to_string(),
            mem_freeze_label: "鎖定數值".to_string(),
            mem_status: String::new(),
            mem_bookmarks_game: None,
            mem_bookmarks: Vec::new(),
            mem_bookmark_vals: Vec::new(),
            mem_right_tab: MemRightTab::Frozen,
            cover_modal: None,
            meta_modal: None,
            tag_modal: None,
            actor_modal: None,
            lucky_modal: None,
            lucky_nonce: 0,
            library_modal_open: false,
            store_picker_modal: None,
        };
        app.rebuild_unified_library();
        app.ensure_gallery_cache();
        app
    }

    fn bump_data_version(&mut self) {
        self.data_version = self.data_version.wrapping_add(1);
    }

    fn rebuild_unified_library(&mut self) {
        let prev_covers: HashMap<String, Option<PathBuf>> = self
            .unified_games
            .iter()
            .map(|u| (u.meta_key.clone(), u.cover_path.clone()))
            .collect();
        if self.cover_index_cache.is_none() {
            self.cover_index_cache = Some(build_cover_index());
        }
        let cover_index = self.cover_index_cache.as_ref().unwrap();
        self.unified_games = reconcile_library(
            &self.installed_games,
            &self.catalog_report.records,
            &self.metadata,
            cover_index,
            &self.cloud_patch_index,
        );
        self.cached_exe_exists = None;
        self.cached_can_unbind = None;
        for entry in &self.unified_games {
            let prev = prev_covers.get(&entry.meta_key).and_then(|p| p.as_ref());
            let changed = prev != entry.cover_path.as_ref();
            if entry.cover_path.is_some() || changed {
                self.cover_missing.remove(&entry.meta_key);
            }
            if changed {
                if let Some((_, old_tex)) = self.cover_textures.remove(&entry.meta_key) {
                    self.retired_textures.push((3, old_tex));
                }
                self.cover_loading.remove(&entry.meta_key);
                self.cover_active_req.remove(&entry.meta_key);
            }
        }
        self.bump_data_version();
    }

    fn find_unified_entry(&self, meta_key: &str) -> Option<&UnifiedGameEntry> {
        self.unified_games.iter().find(|e| e.meta_key == meta_key)
    }

    fn spawn_export_owned(&self, open_folder: bool) {
        if self.metadata_load_blocked {
            return;
        }
        #[cfg(test)]
        if self.test_skip_disk_io {
            return;
        }
        let meta_snapshot = self.metadata.clone();
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let result = export_owned_catalog_safe(&meta_snapshot, true).map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::CloudExportFinished {
                result,
                open_folder,
            });
        });
    }

    fn persist_metadata(&mut self) -> Result<(), String> {
        if self.metadata_load_blocked {
            return Err(
                "啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定磁碟寫入".to_string(),
            );
        }
        #[cfg(test)]
        if self.test_skip_disk_io {
            self.metadata_dirty_on_disk = false;
            return Ok(());
        }
        if let Some(ref tx) = self.meta_save_tx {
            let bytes = serde_json::to_vec_pretty(&self.metadata).map_err(|e| e.to_string())?;
            if tx.send((bytes, self.metadata.clone())).is_ok() {
                self.metadata_dirty_on_disk = false;
                return Ok(());
            }
        }
        save_metadata(&self.metadata).map_err(|e| e.to_string())?;
        self.metadata_dirty_on_disk = false;
        self.spawn_export_owned(false);
        Ok(())
    }

    fn mark_save_mutated(&mut self) {
        self.save_dirty = true;
        self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
    }

    fn ensure_gallery_cache(&mut self) {
        if self.cached_tags_version != self.data_version {
            self.cached_all_tags = collect_all_tags(&self.metadata);
            self.cached_all_collections = collect_all_collections(&self.metadata);
            self.cached_counts = count_by_install_status(&self.unified_games);
            self.cached_missing_release_cnt = self
                .unified_games
                .iter()
                .filter(|e| {
                    e.release_date.is_empty()
                        && (!e.rj.is_empty() || !e.ra.is_empty() || !e.steam_id.is_empty())
                })
                .count();
            self.cached_unplayed_count = self
                .unified_games
                .iter()
                .filter(|e| {
                    e.install_status == InstallStatus::Installed && !Self::entry_has_played_tag(e)
                })
                .count();
            self.cached_tags_version = self.data_version;
        }

        let cache_valid = self.cached_filter_key.as_ref().is_some_and(|k| {
            k.data_version == self.data_version
                && k.install_filter == self.install_filter
                && k.engine_filter == self.engine_filter
                && k.source_filter == self.source_filter
                && k.collection_filter == self.collection_filter
                && k.rating_filter == self.rating_filter
                && k.played_filter == self.played_filter
                && k.sort_by == self.sort_by
                && k.sort_asc == self.sort_asc
                && k.search_query == self.search_query
                && k.selected_library_filter == self.selected_library_filter
                && k.selected_tags == self.selected_tags
        });
        if cache_valid {
            return;
        }

        self.cached_filtered_indices = self.filtered_game_indices();
        self.cached_filter_key = Some(GalleryFilterKey {
            data_version: self.data_version,
            search_query: self.search_query.clone(),
            install_filter: self.install_filter,
            engine_filter: self.engine_filter,
            source_filter: self.source_filter,
            collection_filter: self.collection_filter.clone(),
            rating_filter: self.rating_filter,
            played_filter: self.played_filter,
            sort_by: self.sort_by,
            sort_asc: self.sort_asc,
            selected_library_filter: self.selected_library_filter.clone(),
            selected_tags: self.selected_tags.clone(),
        });
    }

    fn persist_library_cache_async(&self) {
        #[cfg(test)]
        if self.test_skip_disk_io {
            return;
        }
        let snap = self.installed_games.clone();
        let seq = next_library_cache_seq();
        thread::spawn(move || save_library_cache_seq(&snap, seq));
    }

    fn merge_pending_rescan(&mut self, next: Option<PathBuf>) {
        self.pending_rescan = Some(match (&self.pending_rescan, next) {
            (Some(None), _) | (_, None) => None,
            (_, Some(r)) => Some(r),
        });
    }

    fn start_async_rescan(&mut self, ctx: &egui::Context, target_root: Option<PathBuf>) {
        if self.is_scanning {
            self.merge_pending_rescan(target_root);
            return;
        }
        self.library_roots = load_library_roots();
        let roots_snapshot = self.library_roots.clone();
        let (tx, rx) = mpsc::channel::<ScanResultMsg>();
        let repaint_ctx = ctx.clone();
        self.is_scanning = true;
        self.scan_res_rx = Some(rx);

        if let Some(ref single) = target_root {
            self.status_toast = format!(
                "⏳ 正在背景掃描資料庫「{}」並重新匯入清單...",
                library_display_name(single)
            );
        } else {
            self.status_toast = format!(
                "⏳ 正在背景掃描全部 {} 個資料庫並匯入整理清單...",
                roots_snapshot.len()
            );
        }

        let meta_snapshot = self.metadata.clone();
        thread::spawn(move || {
            let bound_folders = collect_bound_install_paths(&meta_snapshot);
            let mut scanned = match &target_root {
                Some(root) => scan_single_library(root, true),
                None => scan_multiple_libraries_with_bound(&roots_snapshot, &bound_folders, true),
            };
            apply_saved_exe_overrides(&mut scanned, &meta_snapshot);
            let catalog_report = load_curated_catalog();
            let patch_index = CloudPatchIndex::load();
            let _ = tx.send(ScanResultMsg {
                target_root,
                scanned,
                catalog_report,
                patch_index,
            });
            repaint_ctx.request_repaint();
        });
    }

    fn poll_async_scan(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.scan_res_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(msg) => {
                self.is_scanning = false;
                let mut scanned = msg.scanned;
                self.catalog_report = msg.catalog_report;
                self.cloud_patch_index = msg.patch_index;
                // Re-apply latest authoritative main-thread exe overrides without overwriting self.metadata
                apply_saved_exe_overrides(&mut scanned, &self.metadata);
                self.cover_missing.clear();
                self.cover_index_cache = None;

                if let Some(root) = msg.target_root {
                    let root_low = normalize_path_key(&root);
                    let scanned_cnt = scanned.len();
                    let lib_name = library_display_name(&root);
                    // Replace only games belonging to this specific database root
                    self.installed_games.retain(|g| {
                        g.is_extra
                            || g.library_name == "手動綁定"
                            || normalize_path_key(&g.library_root) != root_low
                    });
                    let mut existing_folders: HashSet<String> = self
                        .installed_games
                        .iter()
                        .map(|g| normalize_path_key(&g.folder))
                        .collect();
                    for entry in scanned {
                        let key = normalize_path_key(&entry.folder);
                        if existing_folders.insert(key) {
                            self.installed_games.push(entry);
                        }
                    }
                    // Restore manually bound Unknown-engine folders located inside this rescanned root
                    let mut restored_bound = Vec::new();
                    for bound_dir in collect_bound_install_paths(&self.metadata) {
                        if bound_dir
                            .parent()
                            .is_some_and(|p| normalize_path_key(p) == root_low)
                        {
                            let key = normalize_path_key(&bound_dir);
                            if !existing_folders.contains(&key) {
                                if let Some(mut bound_entry) = detect_bound_game(&bound_dir) {
                                    bound_entry.library_root = root.clone();
                                    bound_entry.library_name = lib_name.clone();
                                    normalize_bound_game_entry(&mut bound_entry);
                                    existing_folders.insert(key);
                                    restored_bound.push(bound_entry);
                                }
                            }
                        }
                    }
                    if !restored_bound.is_empty() {
                        apply_saved_exe_overrides(&mut restored_bound, &self.metadata);
                        self.installed_games.extend(restored_bound);
                    }
                    sort_game_entries(&mut self.installed_games);
                    self.rebuild_unified_library();
                    let (total, inst, uninst) = count_by_install_status(&self.unified_games);
                    self.status_toast = format!(
                        "✅ 已完成資料庫「{lib_name}」掃描（本次 {scanned_cnt} 款｜資料庫共 {total} 款：已安裝 {inst} / 未安裝 {uninst}）"
                    );
                } else {
                    // Preserve cached entries for temporarily offline/unmounted library roots
                    let offline_roots_low: HashSet<String> = self
                        .library_roots
                        .iter()
                        .filter(|r| !r.is_dir())
                        .map(|r| normalize_path_key(r))
                        .collect();
                    let mut preserved_offline: Vec<GameEntry> = if offline_roots_low.is_empty() {
                        Vec::new()
                    } else {
                        self.installed_games
                            .iter()
                            .filter(|g| {
                                !g.is_extra
                                    && g.library_name != "手動綁定"
                                    && offline_roots_low
                                        .contains(&normalize_path_key(&g.library_root))
                            })
                            .cloned()
                            .collect()
                    };
                    if !preserved_offline.is_empty() {
                        let mut existing: HashSet<String> = scanned
                            .iter()
                            .map(|g| normalize_path_key(&g.folder))
                            .collect();
                        for g in preserved_offline.drain(..) {
                            let key = normalize_path_key(&g.folder);
                            if existing.insert(key) {
                                scanned.push(g);
                            }
                        }
                        sort_game_entries(&mut scanned);
                    }
                    self.installed_games = scanned;
                    self.rebuild_unified_library();
                    let (total, inst, uninst) = count_by_install_status(&self.unified_games);
                    if offline_roots_low.is_empty() {
                        self.status_toast = format!(
                            "✅ 已重掃並匯入清單，共 {total} 款遊戲（已安裝 {inst} / 未安裝 {uninst}）"
                        );
                    } else {
                        self.status_toast = format!(
                            "⚠ 部分資料庫離線（已保留快取），共 {total} 款遊戲（已安裝 {inst} / 未安裝 {uninst}）"
                        );
                    }
                }

                // Reconcile selected_meta_key after rebuild (preserve selection if still present)
                if let Some(sel_key) = self.selected_meta_key.clone() {
                    if let Some(entry) = self.find_unified_entry(&sel_key).cloned() {
                        if !capabilities_for(&entry).is_installed
                            && self.detail_tab != DetailTab::Overview
                        {
                            self.teardown_active_game_session();
                            self.detail_tab = DetailTab::Overview;
                        }
                    } else {
                        self.teardown_active_game_session();
                        self.selected_meta_key = None;
                        self.detail_tab = DetailTab::Overview;
                    }
                }
                if let Some(lkey) = self.lucky_modal.clone() {
                    if self
                        .find_unified_entry(&lkey)
                        .is_none_or(|e| e.install_status != InstallStatus::Installed)
                    {
                        self.lucky_modal = None;
                    }
                }
                self.persist_library_cache_async();
                if let Some(queued) = self.pending_rescan.take() {
                    self.start_async_rescan(ctx, queued);
                }
            }
            Err(mpsc::TryRecvError::Empty) => {
                self.scan_res_rx = Some(rx);
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.is_scanning = false;
                self.status_toast = "⚠ 背景掃描執行緒意外中斷".to_string();
                if let Some(queued) = self.pending_rescan.take() {
                    self.start_async_rescan(ctx, queued);
                }
            }
        }
    }

    fn start_batch_backfill(&mut self, ctx: &egui::Context, mode: BatchMode) {
        if self.batch_backfill.is_some() || self.is_full_fetching {
            self.status_toast = "⏳ 已有抓取任務進行中，請先停止或稍候...".to_string();
            return;
        }
        if self.metadata_load_blocked {
            self.status_toast =
                "❌ 啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定批次補抓".to_string();
            return;
        }
        // Step A (Full mode): instant zero-network extraction of RJ/RA from installed folder names
        let mut extracted_cnt = 0usize;
        if mode == BatchMode::Full {
            let snapshot = self.unified_games.clone();
            for entry in &snapshot {
                let Some(fname) = entry.folder_name.as_deref() else {
                    continue;
                };
                let mut probe = self
                    .metadata
                    .get(&entry.meta_key)
                    .cloned()
                    .unwrap_or_default();
                if auto_extract_codes_from_folder_name(fname, &mut probe) {
                    let meta_entry = materialize_meta_from_entry(&mut self.metadata, entry);
                    if meta_entry.rj.trim().is_empty() && !probe.rj.is_empty() {
                        meta_entry.rj = probe.rj;
                    }
                    if meta_entry.ra.trim().is_empty() && !probe.ra.is_empty() {
                        meta_entry.ra = probe.ra;
                    }
                    extracted_cnt += 1;
                }
            }
            if extracted_cnt > 0 {
                self.metadata_dirty_on_disk = true;
                if let Err(e) = self.persist_metadata() {
                    self.status_toast = format!("⚠ 已提取編號，但寫入 metadata 失敗: {e}");
                }
                self.rebuild_unified_library();
            }
        }

        // Step B: collect games that have a store code AND are missing requested fields
        let mut jobs: VecDeque<BatchBackfillJob> = VecDeque::new();
        for entry in &self.unified_games {
            let rj = entry.rj.clone();
            let ra = entry.ra.clone();
            let sid = entry.steam_id.clone();
            if rj.is_empty() && ra.is_empty() && sid.is_empty() {
                continue;
            }
            let meta_opt = self.metadata.get(&entry.meta_key);
            let needs_date = entry.release_date.trim().is_empty()
                && get_game_release_date(&entry.meta_key, &self.metadata).is_empty();
            let (needs_title, needs_tags, needs_cover) = if mode == BatchMode::DatesOnly {
                (false, false, false)
            } else {
                let nt = entry.display_name.trim().is_empty()
                    || (meta_opt.is_none_or(|m| m.display_name.trim().is_empty())
                        && entry.folder_name.is_some());
                let ng = !rj.is_empty()
                    && entry
                        .tags
                        .iter()
                        .filter(|t| !t.eq_ignore_ascii_case(PLAYED_TAG))
                        .count()
                        == 0;
                let nc = entry.cover_path.is_none();
                (nt, ng, nc)
            };
            if needs_title || needs_tags || needs_date || needs_cover {
                jobs.push_back(BatchBackfillJob {
                    meta_key: entry.meta_key.clone(),
                    rj,
                    ra,
                    steam_id: sid,
                    needs_title,
                    needs_tags,
                    needs_date,
                    needs_cover,
                });
            }
        }

        let total = jobs.len();
        if total == 0 {
            self.status_toast = if mode == BatchMode::DatesOnly {
                "✅ 所有有編號的遊戲都已經有上市日期了".to_string()
            } else if extracted_cnt > 0 {
                format!(
                    "✅ 已從資料夾自動捕捉 {extracted_cnt} 款遊戲編號；所有有編號遊戲資料皆已齊全"
                )
            } else {
                "✅ 所有有編號的遊戲（標題、標籤、上市日、封面）皆已齊全".to_string()
            };
            return;
        }

        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.batch_backfill = Some(BatchBackfillState {
            rx,
            cancel: Arc::clone(&cancel),
            mode,
            done: 0,
            total,
            updated: 0,
        });
        let op_name = if mode == BatchMode::DatesOnly {
            "背景補抓遊戲上市日期"
        } else {
            "3 線程批次補抓缺漏資料"
        };
        self.status_toast = format!(
            "⏳ 已啟動{op_name} (0/{total}){}",
            if extracted_cnt > 0 {
                format!("｜已先自動提取 {extracted_cnt} 個編號")
            } else {
                String::new()
            }
        );

        // Step C: bounded 3-worker pool
        let queue = Arc::new(Mutex::new(jobs));
        let completed_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let updated_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let worker_count = 3usize.min(total);
        let mut handles = Vec::with_capacity(worker_count);

        for _ in 0..worker_count {
            let q = Arc::clone(&queue);
            let tx_w = tx.clone();
            let cancel_w = Arc::clone(&cancel);
            let done_w = Arc::clone(&completed_count);
            let upd_w = Arc::clone(&updated_count);
            let rctx = ctx.clone();

            handles.push(thread::spawn(move || loop {
                if cancel_w.load(Ordering::Relaxed) {
                    break;
                }
                let job_opt = match q.lock() {
                    Ok(mut guard) => guard.pop_front(),
                    Err(_) => break,
                };
                let Some(job) = job_opt else {
                    break;
                };

                let mut title = None;
                let mut tags = Vec::new();
                let mut release_date = None;
                let mut cover_path = None;

                if let Ok(bundle) = fetch_all_store_info_opts(
                    &job.rj,
                    &job.ra,
                    &job.steam_id,
                    job.needs_tags,
                    Some(&cancel_w),
                ) {
                    if job.needs_title {
                        title = bundle.title;
                    }
                    if job.needs_tags && !bundle.tags.is_empty() {
                        tags = bundle.tags;
                    }
                    if job.needs_date {
                        release_date = bundle.release_date;
                    }
                    if job.needs_cover && !cancel_w.load(Ordering::Relaxed) {
                        if let Some(url) = bundle.cover_url.as_deref() {
                            if let Ok(img) = fetch_cover_image_from_url_opts(url, Some(&cancel_w)) {
                                if let Ok(dst) = set_custom_cover_from_image(&job.meta_key, &img) {
                                    cover_path = Some(dst);
                                }
                            }
                        }
                    }
                }

                if title.is_some()
                    || !tags.is_empty()
                    || release_date.is_some()
                    || cover_path.is_some()
                {
                    upd_w.fetch_add(1, Ordering::Relaxed);
                }
                let cur_done = done_w.fetch_add(1, Ordering::Relaxed) + 1;
                let _ = tx_w.send(BatchBackfillMsg::Progress {
                    meta_key: job.meta_key,
                    rj: job.rj,
                    ra: job.ra,
                    title,
                    tags,
                    release_date,
                    cover_path,
                    done: cur_done,
                    total,
                });
                rctx.request_repaint();
                thread::sleep(Duration::from_millis(150));
            }));
        }

        let tx_fin = tx;
        let cancel_fin = cancel;
        let upd_fin = updated_count;
        let rctx_fin = ctx.clone();
        thread::spawn(move || {
            for h in handles {
                let _ = h.join();
            }
            let _ = tx_fin.send(BatchBackfillMsg::Finished {
                updated: upd_fin.load(Ordering::Relaxed),
                total,
                cancelled: cancel_fin.load(Ordering::Relaxed),
            });
            rctx_fin.request_repaint();
        });
    }

    fn poll_batch_backfill(&mut self) {
        let Some(mut state) = self.batch_backfill.take() else {
            return;
        };
        let mut finished = false;
        let mut disconnected = false;
        let mut meta_dirty = false;
        let mut covers_to_invalidate: Vec<(String, PathBuf)> = Vec::new();
        let mut updated_in_tick = 0usize;

        loop {
            match state.rx.try_recv() {
                Ok(msg) => match msg {
                    BatchBackfillMsg::Progress {
                        meta_key,
                        rj,
                        ra,
                        title,
                        tags,
                        release_date,
                        cover_path,
                        done,
                        total,
                    } => {
                        state.done = done;
                        state.total = total;
                        if let Some(uentry) = self.find_unified_entry(&meta_key).cloned() {
                            let entry = materialize_meta_from_entry(&mut self.metadata, &uentry);
                            let mut row_changed = false;
                            if entry.rj.trim().is_empty() && !rj.is_empty() {
                                entry.rj = rj;
                                row_changed = true;
                            }
                            if entry.ra.trim().is_empty() && !ra.is_empty() {
                                entry.ra = ra;
                                row_changed = true;
                            }
                            if entry.display_name.trim().is_empty() {
                                if let Some(t) = title {
                                    entry.display_name = t;
                                    row_changed = true;
                                }
                            }
                            if !tags.is_empty() {
                                let mut merged = std::mem::take(&mut entry.tags);
                                let before = merged.len();
                                merged.extend(tags);
                                entry.tags = normalize_tags(merged);
                                if entry.tags.len() > before {
                                    row_changed = true;
                                }
                            }
                            if entry.release_date.trim().is_empty() {
                                if let Some(rd) = release_date {
                                    entry.release_date = rd;
                                    row_changed = true;
                                }
                            }
                            if let Some(dst) = cover_path {
                                if let Some(fname) = dst.file_name().and_then(|s| s.to_str()) {
                                    entry.custom_cover = fname.to_string();
                                }
                                covers_to_invalidate.push((meta_key, dst));
                                row_changed = true;
                            }
                            if row_changed {
                                meta_dirty = true;
                                self.metadata_dirty_on_disk = true;
                                state.updated += 1;
                                updated_in_tick += 1;
                            }
                        }
                        let prefix = if state.mode == BatchMode::DatesOnly {
                            "補抓上市日期"
                        } else {
                            "批次補抓缺漏資料"
                        };
                        self.status_toast = format!(
                            "⏳ {prefix} ({done}/{total})｜已補齊 {} 款...",
                            state.updated
                        );
                    }
                    BatchBackfillMsg::Finished {
                        updated,
                        total,
                        cancelled,
                    } => {
                        finished = true;
                        let label = if state.mode == BatchMode::DatesOnly {
                            "上市日期補抓"
                        } else {
                            "批次補抓"
                        };
                        self.status_toast = if cancelled {
                            format!(
                                "⏹ 已停止{label}：完成 {}/{total}，成功補齊 {updated} 款",
                                state.done
                            )
                        } else {
                            format!("✅ {label}完成：共處理 {total} 款，成功補齊 {updated} 款資料")
                        };
                    }
                },
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        if disconnected && !finished {
            finished = true;
            self.status_toast = "⚠ 批次補抓背景執行緒意外中斷".to_string();
        }

        for (meta_key, dst) in covers_to_invalidate {
            self.invalidate_cover(&meta_key, dst);
        }
        if meta_dirty {
            self.rebuild_unified_library();
        }
        if (meta_dirty && updated_in_tick > 0 && state.updated.is_multiple_of(10))
            || (finished && self.metadata_dirty_on_disk)
        {
            if let Err(e) = self.persist_metadata() {
                self.status_toast = format!("❌ 寫入 metadata 失敗: {e}");
            }
        }

        if !finished {
            self.batch_backfill = Some(state);
        }
    }

    fn start_full_store_fetch(
        &mut self,
        ctx: &egui::Context,
        meta_key: String,
        rj: String,
        ra: String,
        steam_id: String,
    ) {
        if self.is_full_fetching || self.batch_backfill.is_some() {
            self.status_toast = "⏳ 已有抓取任務進行中，請先停止或稍候...".to_string();
            return;
        }
        let clean_rj = normalize_rj_code(&rj);
        let clean_ra = normalize_ra_code(&ra);
        let clean_sid = normalize_steam_id(&steam_id);
        if clean_rj.is_empty() && clean_ra.is_empty() && clean_sid.is_empty() {
            let msg = "⚠ 請先填寫 RJ / RA / Steam 編號（或直接貼上商店網址）".to_string();
            self.status_toast = msg.clone();
            if let Some(m) = self.meta_modal.as_mut() {
                if m.meta_key == meta_key {
                    m.status_msg = msg.clone();
                }
            }
            if let Some(m) = self.tag_modal.as_mut() {
                if m.meta_key == meta_key {
                    m.status_msg = msg;
                }
            }
            return;
        }

        let wait_msg =
            "⏳ 背景一鍵抓取中（僅抓 DLsite 標籤；有 RA/Steam 時優先保留中文名稱）...".to_string();
        self.status_toast = wait_msg.clone();
        if let Some(m) = self.meta_modal.as_mut() {
            if m.meta_key == meta_key {
                m.status_msg = wait_msg.clone();
            }
        }
        if let Some(m) = self.tag_modal.as_mut() {
            if m.meta_key == meta_key {
                m.status_msg = wait_msg;
            }
        }

        let (tx, rx) = mpsc::channel();
        self.full_fetch_rx = Some(rx);
        self.is_full_fetching = true;
        let repaint_ctx = ctx.clone();

        thread::spawn(move || {
            let res = match fetch_all_store_info_opts(&clean_rj, &clean_ra, &clean_sid, true, None)
            {
                Ok(bundle) => {
                    let cover_dst = bundle.cover_url.as_deref().and_then(|url| {
                        fetch_cover_image_from_url(url)
                            .and_then(|img| set_custom_cover_from_image(&meta_key, &img))
                            .ok()
                    });
                    Ok((bundle, cover_dst))
                }
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(FullFetchResultMsg {
                meta_key,
                rj: clean_rj,
                ra: clean_ra,
                steam_id: clean_sid,
                result: res,
            });
            repaint_ctx.request_repaint();
        });
    }

    fn poll_full_store_fetch(&mut self) {
        let Some(rx) = self.full_fetch_rx.take() else {
            return;
        };
        let msg = match rx.try_recv() {
            Ok(msg) => {
                self.is_full_fetching = false;
                msg
            }
            Err(mpsc::TryRecvError::Empty) => {
                self.full_fetch_rx = Some(rx);
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.is_full_fetching = false;
                let err_msg = "⚠ 一鍵抓取背景執行緒意外中斷".to_string();
                self.status_toast = err_msg.clone();
                if let Some(m) = self.meta_modal.as_mut() {
                    m.status_msg = err_msg.clone();
                }
                if let Some(m) = self.tag_modal.as_mut() {
                    m.status_msg = err_msg;
                }
                return;
            }
        };

        match msg.result {
            Ok((bundle, cover_dst)) => {
                if self.metadata_load_blocked {
                    let err_msg = "❌ 啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已阻擋寫入"
                        .to_string();
                    self.status_toast = err_msg.clone();
                    if let Some(m) = self.meta_modal.as_mut() {
                        if m.meta_key == msg.meta_key {
                            m.status_msg = err_msg.clone();
                        }
                    }
                    if let Some(m) = self.tag_modal.as_mut() {
                        if m.meta_key == msg.meta_key {
                            m.status_msg = err_msg;
                        }
                    }
                    return;
                }
                let mut parts: Vec<String> = Vec::new();
                let uentry_opt = self.find_unified_entry(&msg.meta_key).cloned();
                let unsaved_modal_title = self
                    .meta_modal
                    .as_ref()
                    .filter(|m| m.meta_key == msg.meta_key && !m.display_name.trim().is_empty())
                    .map(|m| m.display_name.trim().to_string());
                let entry = if let Some(ref ue) = uentry_opt {
                    materialize_meta_from_entry(&mut self.metadata, ue)
                } else {
                    self.metadata.entry(msg.meta_key.clone()).or_default()
                };
                if !msg.rj.is_empty() {
                    entry.rj = msg.rj.clone();
                }
                if !msg.ra.is_empty() {
                    entry.ra = msg.ra.clone();
                }
                if !msg.steam_id.is_empty() {
                    entry.steam_id = msg.steam_id.clone();
                }
                let has_cn_store_id = !entry.ra.is_empty() || !entry.steam_id.is_empty();
                let mut applied_title: Option<String> = None;
                if let Some(ref title) = bundle.title {
                    let has_existing_title =
                        !entry.display_name.trim().is_empty() || unsaved_modal_title.is_some();
                    if has_cn_store_id && (has_existing_title || !bundle.title_from_chinese_store) {
                        parts.push("保留原中文名".to_string());
                    } else {
                        entry.display_name = title.clone();
                        applied_title = Some(title.clone());
                        parts.push("標題".to_string());
                    }
                }
                if !bundle.tags.is_empty() {
                    let added_cnt = bundle.tags.len();
                    let mut merged = std::mem::take(&mut entry.tags);
                    merged.extend(bundle.tags.iter().cloned());
                    entry.tags = normalize_tags(merged);
                    parts.push(format!("{added_cnt} 標籤"));
                }
                if let Some(ref rd) = bundle.release_date {
                    entry.release_date = rd.clone();
                    parts.push(format!("上市日 {rd}"));
                }
                if let Some(ref dst) = cover_dst {
                    if let Some(fname) = dst.file_name().and_then(|s| s.to_str()) {
                        entry.custom_cover = fname.to_string();
                    }
                }
                let updated_tags = entry.tags.clone();
                self.metadata_dirty_on_disk = true;
                let save_err = self.persist_metadata().err();

                if let Some(dst) = cover_dst {
                    self.invalidate_cover(&msg.meta_key, dst);
                    parts.push("封面".to_string());
                }
                self.rebuild_unified_library();

                let mut summary = format!(
                    "✅ [{}] 一鍵抓取完成：{}",
                    bundle.primary_source,
                    parts.join(" + ")
                );
                if let Some(e) = save_err {
                    summary = format!("⚠ 已抓回資料但儲存失敗: {e}");
                }
                self.status_toast = summary.clone();
                if let Some(m) = self.meta_modal.as_mut() {
                    if m.meta_key == msg.meta_key {
                        if let Some(ref title) = applied_title {
                            m.display_name = title.clone();
                        }
                        if let Some(ref rd) = bundle.release_date {
                            m.release_date = rd.clone();
                        }
                        m.status_msg = summary.clone();
                    }
                }
                if let Some(m) = self.tag_modal.as_mut() {
                    if m.meta_key == msg.meta_key {
                        if let Some(ref title) = applied_title {
                            m.display_name = title.clone();
                        }
                        m.tags = updated_tags;
                        m.status_msg = summary;
                    }
                }
            }
            Err(e) => {
                let err_msg = format!("⚠ 一鍵抓取失敗：{e}");
                self.status_toast = err_msg.clone();
                if let Some(m) = self.meta_modal.as_mut() {
                    if m.meta_key == msg.meta_key {
                        m.status_msg = err_msg.clone();
                    }
                }
                if let Some(m) = self.tag_modal.as_mut() {
                    if m.meta_key == msg.meta_key {
                        m.status_msg = err_msg;
                    }
                }
            }
        }
    }

    fn touch_cover_lru(&mut self, meta_key: &str) {
        if self.cover_lru.back().map(String::as_str) == Some(meta_key) {
            return;
        }
        if let Some(pos) = self.cover_lru.iter().position(|k| k == meta_key) {
            self.cover_lru.remove(pos);
        }
        self.cover_lru.push_back(meta_key.to_string());
    }

    fn evict_cover_lru_if_needed(&mut self) {
        let max_tex = max_cover_textures();
        while self.cover_textures.len() > max_tex {
            if let Some(oldest) = self.cover_lru.pop_front() {
                if let Some((_, old_tex)) = self.cover_textures.remove(&oldest) {
                    self.retired_textures.push((3, old_tex));
                }
            } else {
                break;
            }
        }
    }

    fn get_or_load_cover(
        &mut self,
        _ctx: &egui::Context,
        meta_key: &str,
        cover_path: Option<&Path>,
    ) -> Option<TextureHandle> {
        if let Some((cached_path, tex)) = self.cover_textures.get(meta_key).cloned() {
            if cover_path.is_some_and(|p| p == cached_path.as_path()) {
                if self.cover_textures.len() > max_cover_textures() * 3 / 4 {
                    self.touch_cover_lru(meta_key);
                }
                return Some(tex);
            }
            if let Some((_, old_tex)) = self.cover_textures.remove(meta_key) {
                self.retired_textures.push((3, old_tex));
            }
            self.cover_missing.remove(meta_key);
        }
        if self.cover_missing.contains(meta_key) {
            return None;
        }
        if let Some(path) = cover_path {
            if self.cover_loading.insert(meta_key.to_string()) && !self.cover_worker_txs.is_empty()
            {
                self.cover_req_seq = self.cover_req_seq.wrapping_add(1);
                let req_id = self.cover_req_seq;
                self.cover_active_req.insert(meta_key.to_string(), req_id);
                let worker = self.cover_next_worker % self.cover_worker_txs.len();
                self.cover_next_worker = self.cover_next_worker.wrapping_add(1);
                let _ = self.cover_worker_txs[worker].send((
                    req_id,
                    meta_key.to_string(),
                    path.to_path_buf(),
                ));
            }
        } else {
            self.cover_missing.insert(meta_key.to_string());
        }
        None
    }

    fn drain_decoded_covers(&mut self, ctx: &egui::Context) {
        const MAX_UPLOADS_PER_FRAME: usize = 6;
        let mut uploaded = 0usize;
        while uploaded < MAX_UPLOADS_PER_FRAME {
            match self.cover_res_rx.try_recv() {
                Ok((req_id, key, path, img_opt)) => {
                    // Ignore stale responses superseded by `invalidate_cover`
                    if self.cover_active_req.get(&key).copied() != Some(req_id) {
                        continue;
                    }
                    self.cover_active_req.remove(&key);
                    self.cover_loading.remove(&key);
                    if let Some(ci) = img_opt {
                        uploaded += 1;
                        self.cover_missing.remove(&key);
                        let tex = ctx.load_texture(&key, ci, TextureOptions::LINEAR);
                        if let Some((_, old)) = self.cover_textures.insert(key.clone(), (path, tex))
                        {
                            self.retired_textures.push((3, old));
                        }
                        self.touch_cover_lru(&key);
                        self.evict_cover_lru_if_needed();
                    } else {
                        self.cover_missing.insert(key);
                    }
                }
                Err(_) => break,
            }
        }
        if uploaded == MAX_UPLOADS_PER_FRAME {
            ctx.request_repaint();
        }
    }

    fn invalidate_cover(&mut self, meta_key: &str, new_path: PathBuf) {
        self.cover_index_cache = None;
        self.cover_req_seq = self.cover_req_seq.wrapping_add(1);
        self.cover_active_req.remove(meta_key);
        self.cover_loading.remove(meta_key);
        self.cover_missing.remove(meta_key);
        if let Some(pos) = self.cover_lru.iter().position(|k| k == meta_key) {
            self.cover_lru.remove(pos);
        }
        if let Some((_, old_tex)) = self.cover_textures.remove(meta_key) {
            self.retired_textures.push((3, old_tex));
        }
        let mut match_folder = None;
        for u in &mut self.unified_games {
            if u.meta_key == meta_key {
                u.cover_path = Some(new_path.clone());
                if let Some(ref mut g) = u.installed {
                    g.cover_path = Some(new_path.clone());
                    match_folder = Some(g.folder.clone());
                }
            }
        }
        if let Some(mf) = match_folder {
            let mf_norm = normalize_path_key(&mf);
            for g in &mut self.installed_games {
                if normalize_path_key(&g.folder) == mf_norm {
                    g.cover_path = Some(new_path.clone());
                }
            }
        }
        self.persist_library_cache_async();
    }

    fn teardown_active_game_session(&mut self) {
        self.save_editor = None;
        self.save_dirty = false;
        self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
        self.backup_history_cache = None;
        self.cached_var_key = None;
        self.cached_sw_key = None;
        self.cached_inv_key = None;
        self.cached_kv_key = None;
        self.cached_kv_rows.clear();
        self.selected_save_idx = 0;
        self.edit_var_id = None;
        self.edit_item_id = None;
        self.edit_kv_key = None;
        self.actor_modal = None;
        self.live_bridge_dir = None;
        self.live_state = None;
        self.live_poll_in_flight = false;
        self.live_god_mode = false;
        self.live_no_clip = false;
        self.live_no_encounter = false;
        self.mem_scanner = None;
        self.mem_scanning = false;
        self.mem_prev_candidates.clear();
        self.mem_bookmarks_game = None;
        self.mem_bookmarks.clear();
        self.mem_bookmark_vals.clear();
        self.overview_edit_key = None;
    }

    fn sync_overview_editor_fields(&mut self, entry: &UnifiedGameEntry) {
        if self.overview_edit_key.as_deref() != Some(entry.meta_key.as_str()) {
            self.overview_edit_key = Some(entry.meta_key.clone());
            self.overview_collections_input = entry.collections.join(", ");
            self.overview_notes_input = entry.notes.clone();
            self.overview_rating_val = entry.rating;
        }
    }

    fn apply_selected_entry(&mut self, meta_key: &str, prefer_cheat_tab: bool) {
        let Some(entry) = self.find_unified_entry(meta_key).cloned() else {
            self.selected_meta_key = None;
            self.detail_tab = DetailTab::Overview;
            return;
        };
        self.selected_meta_key = Some(entry.meta_key.clone());
        self.sync_overview_editor_fields(&entry);
        let caps = capabilities_for(&entry);
        if !caps.is_installed {
            self.detail_tab = DetailTab::Overview;
            self.live_bridge_dir = None;
            return;
        }
        let Some(game) = entry.installed.as_ref() else {
            self.detail_tab = DetailTab::Overview;
            self.live_bridge_dir = None;
            return;
        };
        self.mem_val_type = ScanValueType::from_str_key(&game.memory_scan_mode);
        if prefer_cheat_tab {
            self.detail_tab = if game.hook_supported {
                DetailTab::LiveHook
            } else if !game.save_files.is_empty() {
                DetailTab::SaveEditor
            } else {
                DetailTab::MemoryScanner
            };
        } else if (self.detail_tab == DetailTab::LiveHook && !game.hook_supported)
            || (self.detail_tab == DetailTab::SaveEditor && !is_save_supported(&game.engine))
        {
            self.detail_tab = DetailTab::Overview;
        }
        self.live_bridge_dir = if game.hook_installed {
            resolve_bridge_dir(&game.folder, &game.engine)
        } else {
            None
        };
        self.last_live_poll = Instant::now() - Duration::from_secs(5);
        if let Some((ref dir, is_nwjs)) = self.live_bridge_dir {
            self.live_state = Some(read_live_state_from_bridge(dir, is_nwjs));
        }
        if !game.save_files.is_empty() {
            let first_save = game.save_files[0].clone();
            self.load_save_file_for_entry(&entry, &first_save);
        }
    }

    fn switch_to_game(&mut self, meta_key: &str, prefer_cheat_tab: bool) {
        if self.selected_meta_key.as_deref() == Some(meta_key) {
            if prefer_cheat_tab {
                if let Some(entry) = self.find_unified_entry(meta_key).cloned() {
                    if capabilities_for(&entry).is_installed {
                        if let Some(g) = entry.installed.as_ref() {
                            self.detail_tab = if g.hook_supported {
                                DetailTab::LiveHook
                            } else if !g.save_files.is_empty() {
                                DetailTab::SaveEditor
                            } else {
                                DetailTab::MemoryScanner
                            };
                        }
                    } else {
                        self.detail_tab = DetailTab::Overview;
                    }
                }
            }
            return;
        }
        if self.save_dirty {
            self.pending_dirty_action = Some(PendingDirtyAction::SelectGame {
                meta_key: meta_key.to_string(),
                prefer_cheat_tab,
            });
            return;
        }
        self.teardown_active_game_session();
        self.apply_selected_entry(meta_key, prefer_cheat_tab);
    }

    fn open_game_detail_by_key(&mut self, meta_key: &str) {
        self.view_mode = LibraryViewMode::SteamDualPane;
        self.switch_to_game(meta_key, true);
    }

    fn load_save_file_for_entry(&mut self, entry: &UnifiedGameEntry, save_path: &Path) {
        if let Err(e) = guard_action(entry, GameAction::SaveManager) {
            self.save_editor = None;
            self.status_toast = format!("🔒 {e}");
            return;
        }
        let Some(game) = entry.installed.as_ref() else {
            return;
        };
        self.load_save_file(
            save_path,
            &game.engine,
            game.data_dir.as_deref(),
            &game.folder,
            &game.name,
        );
    }

    fn load_save_file(
        &mut self,
        save_path: &Path,
        engine: &str,
        data_dir: Option<&Path>,
        game_folder: &Path,
        game_name: &str,
    ) {
        self.save_dirty = false;
        self.backup_history_cache = None;
        self.edit_var_id = None;
        self.edit_item_id = None;
        self.edit_kv_key = None;

        let res: Result<ActiveSaveEditor, String> = match engine {
            "RMMZ" | "RMMV" => RmmvMzSaveEditor::open(save_path, data_dir, game_name)
                .map(|ed| ActiveSaveEditor::RmmvMz(Box::new(ed)))
                .map_err(|e| e.to_string()),
            e if e.starts_with("RGSS") => RgssSaveEditor::open(save_path, game_folder, game_name)
                .map(|ed| ActiveSaveEditor::Rgss(Box::new(ed)))
                .map_err(|e| e.to_string()),
            "TyranoScript" => TyranoSaveEditor::open(save_path, game_name)
                .map(ActiveSaveEditor::Tyrano)
                .map_err(|e| e.to_string()),
            "Flash_SOL" => SolSaveEditor::open(save_path, game_name)
                .map(ActiveSaveEditor::Sol)
                .map_err(|e| e.to_string()),
            "Unity_ES3" | "Unity_Mono" | "Unity_IL2CPP" | "Unity" => {
                UnityEs3SaveEditor::open(save_path, game_name)
                    .map(ActiveSaveEditor::Es3)
                    .map_err(|e| e.to_string())
            }
            "Unreal" => UnrealGvasSaveEditor::open(save_path, game_name)
                .map(ActiveSaveEditor::Unreal)
                .map_err(|e| e.to_string()),
            "Godot" => {
                let is_json = save_path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"));
                if is_json {
                    UnityEs3SaveEditor::open(save_path, game_name)
                        .map(ActiveSaveEditor::Es3)
                        .map_err(|e| e.to_string())
                } else {
                    match GodotTextSaveEditor::open(save_path, game_name) {
                        Ok(ed) => Ok(ActiveSaveEditor::GodotText(ed)),
                        Err(godot_err) => UnityEs3SaveEditor::open(save_path, game_name)
                            .map(ActiveSaveEditor::Es3)
                            .map_err(|_| godot_err.to_string()),
                    }
                }
            }
            _ => Err("此引擎不支援直接解析存檔，請使用「即時記憶體掃描器」".to_string()),
        };

        match res {
            Ok(ed) => {
                match &ed {
                    ActiveSaveEditor::RmmvMz(e) => self.save_gold_input = e.get_gold().to_string(),
                    ActiveSaveEditor::Rgss(e) => self.save_gold_input = e.get_gold().to_string(),
                    _ => {}
                }
                self.save_editor = Some(ed);
                self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
                self.status_toast = format!(
                    "已載入存檔: {}",
                    save_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("save")
                );
            }
            Err(err) => {
                self.save_editor = None;
                self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
                self.status_toast = format!("❌ 解析存檔失敗: {err}");
            }
        }
    }

    fn set_exe_for_entry(&mut self, meta_key: &str, chosen: PathBuf) -> Result<(), String> {
        let Some(entry) = self.find_unified_entry(meta_key).cloned() else {
            return Err("找不到對應的遊戲條目".to_string());
        };
        guard_action(&entry, GameAction::LaunchGame).map_err(|e| e.to_string())?;
        let Some(game) = entry.installed.as_ref() else {
            return Err("此遊戲尚未安裝於本機".to_string());
        };
        let game_folder = game.folder.clone();
        let target_norm = normalize_path_key(&game_folder);
        for g in &mut self.installed_games {
            if normalize_path_key(&g.folder) == target_norm {
                g.exe_path = Some(chosen.clone());
            }
        }
        self.persist_library_cache_async();
        if self.metadata_load_blocked {
            self.rebuild_unified_library();
            return Err("已暫時指定啟動檔，但因 metadata 載入失敗已鎖定磁碟寫入".to_string());
        }
        materialize_meta_from_entry(&mut self.metadata, &entry);
        set_game_exe_path(&mut self.metadata, meta_key, &game_folder, &chosen)
            .map_err(|e| e.to_string())?;
        self.spawn_export_owned(false);
        self.rebuild_unified_library();
        Ok(())
    }

    fn pick_exe_for_game(&mut self, meta_key: &str) -> bool {
        let Some(entry) = self.find_unified_entry(meta_key).cloned() else {
            return false;
        };
        if let Err(e) = guard_action(&entry, GameAction::LaunchGame) {
            self.status_toast = format!("🔒 {e}");
            return false;
        }
        let Some(game) = entry.installed.as_ref() else {
            return false;
        };
        let mut dlg = rfd::FileDialog::new()
            .set_title(format!(
                "選擇「{}」的遊戲啟動檔 (.exe / .bat / .lnk)",
                entry.display_name
            ))
            .add_filter("執行檔", &["exe", "bat", "cmd", "lnk"])
            .add_filter("所有檔案", &["*"]);
        if game.folder.exists() {
            dlg = dlg.set_directory(&game.folder);
        }
        if let Some(chosen) = dlg.pick_file() {
            match self.set_exe_for_entry(meta_key, chosen.clone()) {
                Ok(()) => {
                    self.status_toast = format!("✅ 已指定啟動檔: {}", chosen.display());
                    return true;
                }
                Err(e) => {
                    self.status_toast = format!("⚠ {e}");
                    return true;
                }
            }
        }
        false
    }

    fn launch_game_at(&mut self, meta_key: &str) {
        let Some(entry) = self.find_unified_entry(meta_key).cloned() else {
            self.status_toast = "⚠ 找不到對應的遊戲條目".to_string();
            return;
        };
        if let Err(e) = guard_action(&entry, GameAction::LaunchGame) {
            self.status_toast = format!("🔒 {e}");
            return;
        }
        let needs_pick = entry
            .installed
            .as_ref()
            .is_none_or(|g| g.exe_path.as_ref().is_none_or(|p| !p.exists()));
        if needs_pick && !self.pick_exe_for_game(meta_key) {
            self.status_toast = "已取消選擇啟動檔".to_string();
            return;
        }
        let Some(latest_entry) = self.find_unified_entry(meta_key).cloned() else {
            return;
        };
        let Some(game) = latest_entry.installed.as_ref() else {
            self.status_toast = "🔒 此遊戲尚未安裝於本機".to_string();
            return;
        };
        let msg = Self::launch_game(game);
        if msg.starts_with("🚀") {
            if self.metadata_load_blocked {
                self.status_toast = format!("{msg}（⚠ 因 metadata 載入失敗未紀錄遊玩時間）");
                return;
            }
            materialize_meta_from_entry(&mut self.metadata, &latest_entry);
            if let Err(e) = record_game_last_played(&mut self.metadata, meta_key) {
                self.status_toast = format!("{msg}（⚠ 紀錄最近遊玩時間失敗: {e}）");
                return;
            }
            self.spawn_export_owned(false);
            self.rebuild_unified_library();
        }
        self.status_toast = msg;
    }

    fn launch_game(game: &GameEntry) -> String {
        if let Some(exe) = &game.exe_path {
            let ext = exe
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(ext.as_str(), "lnk" | "bat" | "cmd") {
                let target_s = exe.to_string_lossy();
                return match Self::shell_open_target(&target_s, exe.parent()) {
                    Ok(()) => format!("🚀 已啟動遊戲: {}", exe.display()),
                    Err(code) => {
                        format!("❌ 啟動失敗 (ShellExecuteW code={code}): {}", exe.display())
                    }
                };
            }
            let mut cmd = Command::new(exe);
            if let Some(parent) = exe.parent() {
                cmd.current_dir(parent);
            }
            match cmd.spawn() {
                Ok(_) => format!("🚀 已啟動遊戲: {}", exe.display()),
                Err(e) => format!("❌ 啟動失敗: {e}"),
            }
        } else {
            "❌ 找不到此遊戲的執行檔 (.exe)".to_string()
        }
    }

    fn open_game_folder_for_entry(&mut self, meta_key: &str) {
        let Some(entry) = self.find_unified_entry(meta_key).cloned() else {
            self.status_toast = "⚠ 找不到對應的遊戲條目".to_string();
            return;
        };
        if let Err(e) = guard_action(&entry, GameAction::OpenGameFolder) {
            self.status_toast = format!("🔒 {e}");
            return;
        }
        if let Some(game) = entry.installed.as_ref() {
            self.status_toast = Self::open_game_folder(&game.folder);
        }
    }

    fn open_game_folder(folder: &Path) -> String {
        if !folder.exists() {
            return format!("❌ 找不到資料夾: {}", folder.display());
        }
        match Command::new("explorer").arg(folder).spawn() {
            Ok(_) => format!("📂 已開啟資料夾: {}", folder.display()),
            Err(e) => format!("❌ 開啟資料夾失敗: {e}"),
        }
    }

    fn shell_open_target(target: &str, working_dir: Option<&Path>) -> Result<(), isize> {
        let open_w: Vec<u16> = "open\0".encode_utf16().collect();
        let target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
        let dir_w: Option<Vec<u16>> = working_dir.map(|d| {
            d.as_os_str()
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect()
        });
        let dir_ptr = dir_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        // SAFETY: `open_w`, `target_w`, and optional `dir_w` are NUL-terminated UTF-16 buffers valid across the call.
        let res = unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                std::ptr::null_mut(),
                open_w.as_ptr(),
                target_w.as_ptr(),
                std::ptr::null(),
                dir_ptr,
                windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            )
        };
        let code = res as isize;
        if code > 32 {
            Ok(())
        } else {
            Err(code)
        }
    }

    fn open_store_url(url: &str) -> String {
        let trimmed = url.trim();
        if !is_safe_http_url(trimmed) {
            return "❌ 拒絕開啟非法的商店網址（僅允許安全 http/https）".to_string();
        }
        match Self::shell_open_target(trimmed, None) {
            Ok(()) => format!("🌐 已開啟商店頁面: {trimmed}"),
            Err(code) => format!("❌ 開啟瀏覽器失敗 (ShellExecuteW code={code})"),
        }
    }

    fn open_external_url(url: &str) -> String {
        let trimmed = url.trim();
        let Some(host) = url_host(trimmed) else {
            return "❌ 拒絕開啟非法的外部網址（僅允許安全 http/https）".to_string();
        };
        match Self::shell_open_target(trimmed, None) {
            Ok(()) => format!("🌐 已開啟外部連結 ({host})"),
            Err(code) => format!("❌ 開啟瀏覽器失敗 (ShellExecuteW code={code})"),
        }
    }

    fn trigger_open_store(&mut self, meta_key: &str) {
        let (title, urls) = if let Some(entry) = self.find_unified_entry(meta_key) {
            let mut u = entry.store_urls.clone();
            if u.is_empty() {
                u = get_game_store_urls(meta_key, &self.metadata);
            }
            (entry.display_name.clone(), u)
        } else {
            (
                meta_key.to_string(),
                get_game_store_urls(meta_key, &self.metadata),
            )
        };
        if urls.is_empty() {
            self.status_toast = "⚠ 此遊戲尚未填寫 RJ / RA / Steam 編號".to_string();
        } else if urls.len() == 1 {
            self.status_toast = Self::open_store_url(&urls[0].1);
        } else {
            self.store_picker_modal = Some(StorePickerModalState {
                game_title: title,
                urls,
            });
        }
    }

    fn entry_has_played_tag(entry: &UnifiedGameEntry) -> bool {
        entry
            .tags
            .iter()
            .any(|t| t.eq_ignore_ascii_case(PLAYED_TAG))
    }

    fn toggle_played_tag(&mut self, meta_key: &str) {
        if self.metadata_load_blocked {
            self.status_toast =
                "❌ 啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定寫入".to_string();
            return;
        }
        let Some(entry) = self.find_unified_entry(meta_key).cloned() else {
            return;
        };
        materialize_meta_from_entry(&mut self.metadata, &entry);
        let mut tags = if entry.tags.is_empty() {
            get_game_tags(meta_key, &self.metadata)
        } else {
            entry.tags.clone()
        };
        let was_played = tags.iter().any(|t| t.eq_ignore_ascii_case(PLAYED_TAG));
        if was_played {
            tags.retain(|t| !t.eq_ignore_ascii_case(PLAYED_TAG));
        } else {
            tags.push(PLAYED_TAG.to_string());
        }
        match set_game_tags(&mut self.metadata, meta_key, tags) {
            Ok(()) => {
                self.spawn_export_owned(false);
                self.rebuild_unified_library();
                self.status_toast = if was_played {
                    format!("↩ 已移除「{}」的「{PLAYED_TAG}」標籤", entry.display_name)
                } else {
                    format!("✅ 已將「{}」標記為「{PLAYED_TAG}」", entry.display_name)
                };
            }
            Err(e) => self.status_toast = format!("❌ 更新標籤失敗: {e}"),
        }
    }

    fn acquire_local_tags_for_entry(&mut self, meta_key: &str) -> Result<usize, String> {
        if self.metadata_load_blocked {
            let msg = "啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定寫入".to_string();
            self.status_toast = format!("❌ {msg}");
            return Err(msg);
        }
        let Some(entry) = self.find_unified_entry(meta_key).cloned() else {
            return Err("找不到對應的遊戲條目".to_string());
        };
        let cover_index = build_cover_index();
        let res = acquire_local_tags(
            &entry,
            &self.catalog_report.records,
            &self.metadata,
            &cover_index,
            &self.cloud_patch_index,
        );
        let added_cnt = res.added_tags.len();
        let has_id_updates = res.resolved_rj.is_some()
            || res.resolved_ra.is_some()
            || res.resolved_steam_id.is_some();

        if added_cnt == 0 && !has_id_updates {
            let msg = format!(
                "ℹ 「{}」本地未發現新標籤（已讀取本地整理清單／metadata／封面索引）",
                entry.display_name
            );
            self.status_toast = msg;
            return Ok(0);
        }

        let meta_entry = materialize_meta_from_entry(&mut self.metadata, &entry);
        if let Some(rj) = res.resolved_rj {
            if meta_entry.rj.trim().is_empty() {
                meta_entry.rj = rj;
            }
        }
        if let Some(ra) = res.resolved_ra {
            if meta_entry.ra.trim().is_empty() {
                meta_entry.ra = ra;
            }
        }
        if let Some(st) = res.resolved_steam_id {
            if meta_entry.steam_id.trim().is_empty() {
                meta_entry.steam_id = st;
            }
        }
        if added_cnt > 0 {
            let mut merged = std::mem::take(&mut meta_entry.tags);
            merged.extend(res.added_tags.iter().cloned());
            meta_entry.tags = normalize_tags(merged);
        }
        self.persist_metadata()?;
        self.rebuild_unified_library();

        let src_note = if res.matched_sources.is_empty() {
            "本地資料庫".to_string()
        } else {
            res.matched_sources.join("、")
        };
        self.status_toast = if added_cnt > 0 {
            format!(
                "✅ 已從本地取得 {added_cnt} 個標籤（來源：{src_note}）：{}",
                res.added_tags.join("、")
            )
        } else {
            format!("✅ 已從本地補齊平台編號（來源：{src_note}），標籤無新增")
        };
        Ok(added_cnt)
    }

    fn is_folder_inside_library_roots(folder: &Path, library_roots: &[PathBuf]) -> bool {
        let Some(parent) = folder.parent() else {
            return false;
        };
        let parent_norm = normalize_path_key(parent);
        if parent_norm.is_empty() {
            return false;
        }
        library_roots
            .iter()
            .any(|root| normalize_path_key(root) == parent_norm)
    }

    fn can_unbind_entry(&self, entry: &UnifiedGameEntry) -> Result<PathBuf, String> {
        let folder = entry
            .installed
            .as_ref()
            .map(|g| g.folder.clone())
            .or_else(|| {
                self.metadata
                    .get(&entry.meta_key)
                    .map(|m| m.install_path.trim())
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
            })
            .ok_or_else(|| "此條目尚未綁定本地資料夾".to_string())?;

        let has_meta_install_binding = self
            .metadata
            .get(&entry.meta_key)
            .is_some_and(|m| !m.install_path.trim().is_empty());
        let inside_roots = Self::is_folder_inside_library_roots(&folder, &self.library_roots);
        if inside_roots
            && !(has_meta_install_binding && detect_single_game(&folder).engine == "Unknown")
        {
            return Err("此資料夾位於遊戲庫根目錄下，會於掃描時自動偵測，無法解除綁定".to_string());
        }
        let has_manual_binding = has_meta_install_binding
            || entry
                .installed
                .as_ref()
                .is_some_and(|g| g.is_extra || g.library_name == "手動綁定");
        if !has_manual_binding {
            return Err("此遊戲非手動綁定資料夾".to_string());
        }
        Ok(folder)
    }

    fn validate_bind_folder_target(
        &self,
        meta_key: &str,
        chosen_folder: &Path,
    ) -> Result<String, String> {
        if !chosen_folder.is_dir() {
            return Err(format!("❌ 找不到資料夾: {}", chosen_folder.display()));
        }
        let target_norm = normalize_path_key(chosen_folder);
        if target_norm.is_empty() {
            return Err("⚠ 無效的資料夾路徑".to_string());
        }
        let forbidden_roots = [
            normalize_path_key(&app_root()),
            normalize_path_key(&sync_dir()),
        ];
        if forbidden_roots.contains(&target_norm)
            || self
                .library_roots
                .iter()
                .any(|r| normalize_path_key(r) == target_norm)
        {
            return Err(
                "⚠ 不可將整個遊戲庫根目錄或程式根目錄綁定為單一遊戲，請選擇具體的遊戲資料夾"
                    .to_string(),
            );
        }

        for other in &self.unified_games {
            if other.meta_key == meta_key {
                continue;
            }
            if other
                .installed
                .as_ref()
                .is_some_and(|g| normalize_path_key(&g.folder) == target_norm)
            {
                return Err(format!(
                    "⚠ 此資料夾已綁定至「{}」，請勿重複綁定；若要改綁請先解除原項目綁定",
                    other.display_name
                ));
            }
        }
        for (other_key, m) in &self.metadata {
            if other_key == meta_key || m.install_path.trim().is_empty() {
                continue;
            }
            if normalize_path_key(Path::new(&m.install_path)) == target_norm {
                let title = if m.display_name.trim().is_empty() {
                    other_key.as_str()
                } else {
                    m.display_name.trim()
                };
                return Err(format!(
                    "⚠ 此資料夾已綁定至「{title}」，請勿重複綁定；若要改綁請先解除原項目綁定"
                ));
            }
        }
        Ok(target_norm)
    }

    fn upsert_installed_game_entry(&mut self, mut entry: GameEntry) {
        normalize_bound_game_entry(&mut entry);
        let norm = normalize_path_key(&entry.folder);
        if let Some(existing) = self
            .installed_games
            .iter_mut()
            .find(|g| normalize_path_key(&g.folder) == norm)
        {
            *existing = entry;
        } else {
            self.installed_games.push(entry);
        }
        sort_game_entries(&mut self.installed_games);
    }

    fn bind_install_folder_in_memory(
        &mut self,
        meta_key: &str,
        chosen_folder: PathBuf,
    ) -> Result<String, String> {
        if self.metadata_load_blocked {
            let msg = "啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定綁定".to_string();
            self.status_toast = format!("❌ {msg}");
            return Err(msg);
        }
        let Some(uentry) = self.find_unified_entry(meta_key).cloned() else {
            return Err("找不到對應的遊戲條目".to_string());
        };
        let target_norm = self.validate_bind_folder_target(meta_key, &chosen_folder)?;
        if self.selected_meta_key.as_deref() == Some(meta_key)
            && self.save_dirty
            && uentry
                .installed
                .as_ref()
                .is_some_and(|prev| normalize_path_key(&prev.folder) != target_norm)
        {
            return Err(
                "⚠ 目前存檔編輯器有未寫入的修改，請先儲存或捨棄變更後再重新綁定資料夾".to_string(),
            );
        }

        let mut detected = detect_bound_game(&chosen_folder)
            .ok_or_else(|| format!("❌ 無法偵測資料夾: {}", chosen_folder.display()))?;
        let inside_roots =
            Self::is_folder_inside_library_roots(&chosen_folder, &self.library_roots);
        if let Some(parent) = chosen_folder.parent() {
            let parent_norm = normalize_path_key(parent);
            if let Some(root) = self
                .library_roots
                .iter()
                .find(|r| normalize_path_key(r) == parent_norm)
            {
                detected.library_root = root.clone();
                detected.library_name = library_display_name(root);
            }
        }

        // Remove any previous manually-bound folder if rebinding this entry to a new folder
        if let Some(prev_inst) = uentry.installed.as_ref() {
            let prev_norm = normalize_path_key(&prev_inst.folder);
            if prev_norm != target_norm {
                if !Self::is_folder_inside_library_roots(&prev_inst.folder, &self.library_roots) {
                    #[cfg(not(test))]
                    let _ = remove_extra_game_folder(&prev_inst.folder);
                    #[cfg(test)]
                    if !self.test_skip_disk_io {
                        let _ = remove_extra_game_folder(&prev_inst.folder);
                    }
                    self.installed_games
                        .retain(|g| normalize_path_key(&g.folder) != prev_norm);
                } else if detect_single_game(&prev_inst.folder).engine == "Unknown" {
                    self.installed_games
                        .retain(|g| normalize_path_key(&g.folder) != prev_norm);
                }
            }
        }

        if !inside_roots {
            #[cfg(not(test))]
            let _ = add_extra_game_folder(&chosen_folder);
            #[cfg(test)]
            if !self.test_skip_disk_io {
                let _ = add_extra_game_folder(&chosen_folder);
            }
        }

        let meta_entry = materialize_meta_from_entry(&mut self.metadata, &uentry);
        meta_entry.exe_path.clear();
        apply_install_binding_fields(meta_entry, &chosen_folder, detected.exe_path.as_deref());
        self.upsert_installed_game_entry(detected);
        Ok(uentry.display_name)
    }

    fn bind_install_folder_for_entry_path(
        &mut self,
        meta_key: &str,
        chosen_folder: PathBuf,
    ) -> Result<(), String> {
        let disp_name = self.bind_install_folder_in_memory(meta_key, chosen_folder.clone())?;
        self.persist_metadata()?;
        self.persist_library_cache_async();
        self.rebuild_unified_library();
        if self.selected_meta_key.as_deref() == Some(meta_key) {
            self.teardown_active_game_session();
            self.apply_selected_entry(meta_key, false);
        }
        self.status_toast = format!(
            "✅ 已將「{disp_name}」綁定至本地資料夾：{}",
            chosen_folder.display()
        );
        Ok(())
    }

    fn bind_install_folder_for_entry(&mut self, meta_key: &str) {
        if self.metadata_load_blocked {
            self.status_toast =
                "❌ 啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定綁定".to_string();
            return;
        }
        let Some(uentry) = self.find_unified_entry(meta_key).cloned() else {
            return;
        };
        let mut dlg = rfd::FileDialog::new().set_title(format!(
            "為「{}」選擇已安裝的遊戲資料夾",
            uentry.display_name
        ));
        if let Some(inst) = uentry.installed.as_ref() {
            if inst.folder.is_dir() {
                dlg = dlg.set_directory(&inst.folder);
            }
        }
        if let Some(chosen) = dlg.pick_folder() {
            if let Err(e) = self.bind_install_folder_for_entry_path(meta_key, chosen) {
                self.status_toast = e;
            }
        }
    }

    fn unbind_install_folder_for_entry(&mut self, meta_key: &str) -> Result<(), String> {
        if self.metadata_load_blocked {
            let msg =
                "啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定解除綁定".to_string();
            self.status_toast = format!("❌ {msg}");
            return Err(msg);
        }
        let Some(uentry) = self.find_unified_entry(meta_key).cloned() else {
            return Err("找不到對應的遊戲條目".to_string());
        };
        if self.selected_meta_key.as_deref() == Some(meta_key) && self.save_dirty {
            return Err(
                "⚠ 目前存檔編輯器有未寫入的修改，請先儲存或捨棄變更後再解除綁定".to_string(),
            );
        }
        let folder = self.can_unbind_entry(&uentry)?;
        let target_norm = normalize_path_key(&folder);
        #[cfg(not(test))]
        let _ = remove_extra_game_folder(&folder);
        #[cfg(test)]
        if !self.test_skip_disk_io {
            let _ = remove_extra_game_folder(&folder);
        }

        if let Some(meta_entry) = self.metadata.get_mut(meta_key) {
            clear_install_binding_fields(meta_entry);
        }
        self.persist_metadata()?;

        self.installed_games
            .retain(|g| normalize_path_key(&g.folder) != target_norm);
        self.persist_library_cache_async();

        if self.selected_meta_key.as_deref() == Some(meta_key) {
            self.teardown_active_game_session();
            self.detail_tab = DetailTab::Overview;
        }
        self.rebuild_unified_library();
        if self.selected_meta_key.as_deref() == Some(meta_key) {
            if let Some(updated) = self.find_unified_entry(meta_key).cloned() {
                self.sync_overview_editor_fields(&updated);
            }
        }
        self.status_toast = format!("🔓 已解除「{}」的本地安裝綁定", uentry.display_name);
        Ok(())
    }

    fn save_overview_personal_fields(
        &mut self,
        meta_key: &str,
        collections_csv: &str,
        rating: Option<u8>,
        notes: &str,
    ) -> Result<(), String> {
        if self.metadata_load_blocked {
            let msg = "啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定寫入".to_string();
            self.status_toast = format!("❌ {msg}");
            return Err(msg);
        }
        let Some(uentry) = self.find_unified_entry(meta_key).cloned() else {
            return Err("找不到對應的遊戲條目".to_string());
        };
        let cols = normalize_collections(
            collections_csv
                .split([',', '，', ';', '；'])
                .map(|s| s.to_string()),
        );
        let meta_entry = materialize_meta_from_entry(&mut self.metadata, &uentry);
        meta_entry.collections = cols;
        meta_entry.rating = normalize_rating(rating);
        meta_entry.notes = notes.trim().to_string();
        self.persist_metadata()?;
        self.rebuild_unified_library();
        self.overview_edit_key = None;
        if let Some(updated) = self.find_unified_entry(meta_key).cloned() {
            self.sync_overview_editor_fields(&updated);
        }
        self.status_toast = format!(
            "✅ 已儲存「{}」的收藏分類、評分與個人筆記",
            uentry.display_name
        );
        Ok(())
    }

    fn filtered_game_indices(&self) -> Vec<usize> {
        struct SortRow {
            idx: usize,
            dn_low: String,
            added_ts: u64,
            last_played: u64,
            release_date: String,
            rating: Option<u8>,
            inst_rank: u8,
        }

        let q = self.search_query.trim().to_lowercase();
        let q_tag = q.trim_start_matches('#');
        let mut items: Vec<SortRow> = self
            .unified_games
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                match self.install_filter {
                    InstallFilter::All => {}
                    InstallFilter::Installed if e.install_status != InstallStatus::Installed => {
                        return None;
                    }
                    InstallFilter::Uninstalled
                        if e.install_status != InstallStatus::Uninstalled =>
                    {
                        return None;
                    }
                    _ => {}
                }
                if let Some(ref sel_lib) = self.selected_library_filter {
                    let sel_low = normalize_path_key(sel_lib);
                    let match_lib = e
                        .installed
                        .as_ref()
                        .is_some_and(|g| normalize_path_key(&g.library_root) == sel_low);
                    if !match_lib {
                        return None;
                    }
                }
                if !self.engine_filter.matches(e) {
                    return None;
                }
                if !self.source_filter.matches(e) {
                    return None;
                }
                if !self.collection_filter.matches(&e.collections) {
                    return None;
                }
                if !self.rating_filter.matches(e.rating) {
                    return None;
                }
                let is_played = Self::entry_has_played_tag(e);
                match self.played_filter {
                    PlayedFilter::All => {}
                    PlayedFilter::Unplayed if is_played => return None,
                    PlayedFilter::Played if !is_played => return None,
                    _ => {}
                }
                if !self.selected_tags.is_empty()
                    && !self
                        .selected_tags
                        .iter()
                        .all(|req| e.tags.iter().any(|gt| gt.eq_ignore_ascii_case(req)))
                {
                    return None;
                }
                let dn_low = e.display_name.to_lowercase();
                if !q.is_empty() {
                    let meta_tags = get_game_tags_slice(&e.meta_key, &self.metadata);
                    let matched = dn_low.contains(&q)
                        || e.alt_titles.iter().any(|a| a.to_lowercase().contains(&q))
                        || e.folder_name
                            .as_deref()
                            .is_some_and(|f| f.to_lowercase().contains(&q))
                        || e.rj.to_lowercase().contains(&q)
                        || e.ra.to_lowercase().contains(&q)
                        || (!e.steam_id.is_empty() && e.steam_id.contains(&q))
                        || e.installed
                            .as_ref()
                            .is_some_and(|g| g.engine.to_lowercase().contains(&q))
                        || e.collections
                            .iter()
                            .any(|c| c.to_lowercase().contains(q_tag))
                        || (!q_tag.is_empty()
                            && (e.tags.iter().any(|t| t.to_lowercase().contains(q_tag))
                                || meta_tags.iter().any(|t| t.to_lowercase().contains(q_tag))));
                    if !matched {
                        return None;
                    }
                }
                let last_played = if self.sort_by == GameSortBy::LastPlayed {
                    e.last_played_ts
                        .max(e.latest_save_ts)
                        .max(get_game_last_played(&e.meta_key, &self.metadata))
                } else {
                    0
                };
                let release_date = if self.sort_by == GameSortBy::ReleaseDate {
                    e.release_date.clone()
                } else {
                    String::new()
                };
                let inst_rank = if e.install_status == InstallStatus::Installed {
                    0u8
                } else {
                    1u8
                };
                Some(SortRow {
                    idx: i,
                    dn_low,
                    added_ts: e.added_ts,
                    last_played,
                    release_date,
                    rating: e.rating,
                    inst_rank,
                })
            })
            .collect();

        let sort_by = self.sort_by;
        let asc = self.sort_asc;
        items.sort_by(|a, b| {
            let tie = || {
                a.dn_low.cmp(&b.dn_low).then_with(|| {
                    self.unified_games[a.idx]
                        .meta_key
                        .cmp(&self.unified_games[b.idx].meta_key)
                })
            };
            match sort_by {
                GameSortBy::Name => {
                    let ord = tie();
                    if asc {
                        ord
                    } else {
                        ord.reverse()
                    }
                }
                GameSortBy::DateAdded => {
                    let ord = a.added_ts.cmp(&b.added_ts);
                    let ord = if asc { ord } else { ord.reverse() };
                    ord.then_with(tie)
                }
                GameSortBy::LastPlayed => match (a.last_played == 0, b.last_played == 0) {
                    (true, true) => tie(),
                    (true, false) => std::cmp::Ordering::Greater,
                    (false, true) => std::cmp::Ordering::Less,
                    (false, false) => {
                        let ord = a.last_played.cmp(&b.last_played);
                        let ord = if asc { ord } else { ord.reverse() };
                        ord.then_with(tie)
                    }
                },
                GameSortBy::ReleaseDate => {
                    match (a.release_date.is_empty(), b.release_date.is_empty()) {
                        (true, true) => tie(),
                        (true, false) => std::cmp::Ordering::Greater,
                        (false, true) => std::cmp::Ordering::Less,
                        (false, false) => {
                            let ord = a.release_date.cmp(&b.release_date);
                            let ord = if asc { ord } else { ord.reverse() };
                            ord.then_with(tie)
                        }
                    }
                }
                GameSortBy::Rating => match (a.rating, b.rating) {
                    (None, None) => tie(),
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (Some(ra), Some(rb)) => {
                        let ord = ra.cmp(&rb);
                        let ord = if asc { ord } else { ord.reverse() };
                        ord.then_with(tie)
                    }
                },
                GameSortBy::InstallStatus => {
                    let ord = a.inst_rank.cmp(&b.inst_rank);
                    let ord = if asc { ord } else { ord.reverse() };
                    ord.then_with(tie)
                }
            }
        });
        items.into_iter().map(|x| x.idx).collect()
    }

    fn roll_lucky_game(&mut self, exclude_meta_key: Option<&str>) {
        // Strictly installed & unplayed games only (never pick uninstalled entries)
        let mut pool: Vec<usize> = self
            .filtered_game_indices()
            .into_iter()
            .filter(|&i| {
                let e = &self.unified_games[i];
                e.install_status == InstallStatus::Installed && !Self::entry_has_played_tag(e)
            })
            .collect();
        let mut used_fallback = false;
        if pool.is_empty() {
            pool = (0..self.unified_games.len())
                .filter(|&i| {
                    let e = &self.unified_games[i];
                    e.install_status == InstallStatus::Installed && !Self::entry_has_played_tag(e)
                })
                .collect();
            used_fallback = true;
        }

        if pool.is_empty() {
            self.lucky_modal = None;
            self.status_toast =
                format!("🎉 所有已安裝遊戲都已標記「{PLAYED_TAG}」，沒有可抽選的未遊玩遊戲！");
            return;
        }

        // Avoid rolling the exact same game twice in a row if >= 2 candidates exist
        if let Some(ex) = exclude_meta_key {
            if pool.len() > 1 {
                pool.retain(|&i| self.unified_games[i].meta_key != ex);
            }
        }

        self.lucky_nonce = self.lucky_nonce.wrapping_add(1);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let mut x = nanos ^ self.lucky_nonce.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^= x >> 31;

        let picked_idx = pool[(x as usize) % pool.len()];
        let picked = &self.unified_games[picked_idx];
        self.lucky_modal = Some(picked.meta_key.clone());
        let dn = picked.display_name.clone();
        if used_fallback {
            self.status_toast =
                format!("🎲 目前篩選無未玩已安裝遊戲，已改從全部已安裝遊戲抽中：{dn}");
        } else {
            self.status_toast = format!("🎲 好手氣抽中：{dn}");
        }
    }

    fn open_cover_modal(&mut self, meta_key: String) {
        let Some(entry) = self.find_unified_entry(&meta_key).cloned() else {
            return;
        };
        let code_input = if !entry.rj.is_empty() {
            entry.rj.clone()
        } else if !entry.ra.is_empty() {
            entry.ra.clone()
        } else {
            entry.steam_id.clone()
        };
        let folder_display = entry
            .folder_name
            .clone()
            .unwrap_or_else(|| entry.display_name.clone());
        self.cover_modal = Some(CoverModalState {
            meta_key,
            folder_display,
            code_input,
            url_input: String::new(),
            pending_img: None,
            preview_tex: None,
            status_msg: "支援：剪貼簿圖片、RJ/VJ/RA/Steam AppID 預覽圖、圖片或商店網址、本機圖片"
                .to_string(),
        });
    }

    fn open_meta_modal(&mut self, meta_key: String) {
        let Some(entry) = self.find_unified_entry(&meta_key).cloned() else {
            return;
        };
        let explicit_src = get_game_source_explicit(&meta_key, &self.metadata);
        let source = if explicit_src.is_empty() {
            "自動".to_string()
        } else {
            explicit_src
        };
        let folder_display = entry
            .folder_name
            .clone()
            .unwrap_or_else(|| entry.meta_key.clone());
        let meta_opt = self.metadata.get(&meta_key);
        let install_path_input = meta_opt
            .map(|m| m.install_path.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                entry
                    .installed
                    .as_ref()
                    .map(|g| g.folder.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
        let exe_path_input = meta_opt
            .map(|m| m.exe_path.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                entry
                    .installed
                    .as_ref()
                    .and_then(|g| g.exe_path.as_ref())
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
        self.meta_modal = Some(MetaModalState {
            meta_key,
            folder_display,
            display_name: entry.display_name,
            rj_code: entry.rj,
            ra_code: entry.ra,
            steam_id: entry.steam_id,
            release_date: entry.release_date,
            source,
            collections_input: entry.collections.join(", "),
            rating_val: entry.rating,
            notes_input: entry.notes,
            install_path_input,
            exe_path_input,
            status_msg: String::new(),
        });
    }

    fn open_tag_modal(&mut self, meta_key: String) {
        let Some(entry) = self.find_unified_entry(&meta_key).cloned() else {
            return;
        };
        let folder_display = entry
            .folder_name
            .clone()
            .unwrap_or_else(|| entry.meta_key.clone());
        self.tag_modal = Some(TagModalState {
            meta_key,
            folder_display,
            display_name: entry.display_name,
            rj_code: entry.rj,
            ra_code: entry.ra,
            steam_id: entry.steam_id,
            tags: entry.tags,
            new_tag_input: String::new(),
            tag_search: String::new(),
            status_msg: String::new(),
        });
    }

    fn poll_bg_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.bg_rx.try_recv() {
            match ev {
                BgEvent::MemScanDone {
                    pid,
                    vtype,
                    candidates,
                    status,
                } => {
                    self.mem_scanning = false;
                    if let Some(sc) = self.mem_scanner.as_mut() {
                        if sc.pid == pid {
                            sc.value_type = vtype;
                            sc.candidates = candidates;
                        }
                    }
                    self.mem_status = status;
                }
                BgEvent::CoverPreviewReady { meta_key, result } => {
                    if let Some(modal) = self.cover_modal.as_mut() {
                        if modal.meta_key == meta_key {
                            match result {
                                Ok((img, msg)) => {
                                    if let Some(old) = modal.preview_tex.take() {
                                        self.retired_textures.push((3, old));
                                    }
                                    modal.preview_tex =
                                        Some(dynamic_image_to_texture(ctx, "cover_preview", &img));
                                    modal.pending_img = Some(img);
                                    modal.status_msg = msg;
                                }
                                Err(err) => {
                                    modal.status_msg = err;
                                }
                            }
                        }
                    }
                }
                BgEvent::QuickCoverApplied { meta_key, result } => match result {
                    Ok((dst, msg)) => {
                        let mut final_msg = msg.clone();
                        if !self.metadata_load_blocked {
                            if let Some(uentry) = self.find_unified_entry(&meta_key).cloned() {
                                let meta_entry =
                                    materialize_meta_from_entry(&mut self.metadata, &uentry);
                                if let Some(fname) = dst.file_name().and_then(|s| s.to_str()) {
                                    meta_entry.custom_cover = fname.to_string();
                                }
                                if let Err(e) = self.persist_metadata() {
                                    final_msg = format!("⚠ 封面已套用，但寫入清單失敗: {e}");
                                }
                            } else if let Some(meta_entry) = self.metadata.get_mut(&meta_key) {
                                if let Some(fname) = dst.file_name().and_then(|s| s.to_str()) {
                                    meta_entry.custom_cover = fname.to_string();
                                }
                                if let Err(e) = self.persist_metadata() {
                                    final_msg = format!("⚠ 封面已套用，但寫入清單失敗: {e}");
                                }
                            } else {
                                final_msg =
                                    "⚠ 封面已儲存，但遊戲清單已更新且找不到目標條目（未寫入中繼資料）"
                                        .to_string();
                            }
                        }
                        self.invalidate_cover(&meta_key, dst);
                        self.rebuild_unified_library();
                        self.status_toast = final_msg.clone();
                        if let Some(m) = self.tag_modal.as_mut() {
                            if m.meta_key == meta_key {
                                m.status_msg = final_msg;
                            }
                        }
                    }
                    Err(err) => {
                        self.status_toast = err.clone();
                        if let Some(m) = self.tag_modal.as_mut() {
                            if m.meta_key == meta_key {
                                m.status_msg = err;
                            }
                        }
                    }
                },
                BgEvent::MetaFieldFetched {
                    meta_key,
                    title,
                    release_date,
                    status,
                } => {
                    if let Some(m) = self.meta_modal.as_mut() {
                        if m.meta_key == meta_key {
                            if let Some(t) = title {
                                m.display_name = t;
                            }
                            if let Some(rd) = release_date {
                                m.release_date = rd;
                            }
                            m.status_msg = status;
                        }
                    }
                }
                BgEvent::TagsFetched {
                    meta_key,
                    tags,
                    status,
                } => {
                    if let Some(m) = self.tag_modal.as_mut() {
                        if m.meta_key == meta_key {
                            if !tags.is_empty() {
                                m.tags.extend(tags);
                                m.tags = normalize_tags(std::mem::take(&mut m.tags));
                            }
                            m.status_msg = status;
                        }
                    }
                }
                BgEvent::LiveStatePolled { target_dir, state } => {
                    self.live_poll_in_flight = false;
                    if self
                        .live_bridge_dir
                        .as_ref()
                        .is_some_and(|(d, _)| *d == target_dir)
                    {
                        self.live_state = Some(state);
                    }
                }
                BgEvent::CloudExportFinished {
                    result,
                    open_folder,
                } => match result {
                    Ok(report) => {
                        let warn_note = if report.warnings.is_empty() {
                            String::new()
                        } else {
                            format!("（⚠ {} 項警示）", report.warnings.len())
                        };
                        if open_folder {
                            let open_msg = Self::open_game_folder(&sync_dir());
                            let folder_warn = if open_msg.starts_with('❌') {
                                format!("｜{open_msg}")
                            } else {
                                String::new()
                            };
                            let state = if report.changed {
                                "已更新"
                            } else {
                                "無變更"
                            };
                            self.status_toast = format!(
                                "📤 已匯出雲端清單（{} 款，DLsite {} / Steam {} / 072 {}，{state}）{warn_note}{folder_warn}",
                                report.exported_count,
                                report.dlsite_count,
                                report.steam_count,
                                report.ra_count
                            );
                        } else if !report.warnings.is_empty() {
                            self.status_toast = format!(
                                "⚠ 已自動同步雲端清單，但有 {} 項 ID 警示（請查閱 sync/cheat-owned-games.md）",
                                report.warnings.len()
                            );
                        }
                    }
                    Err(e) => {
                        self.status_toast = if open_folder {
                            format!("❌ 匯出雲端清單失敗: {e}")
                        } else {
                            format!("⚠ 本地已儲存，但背景同步雲端清單失敗: {e}")
                        };
                    }
                },
                BgEvent::MetadataSaveFailed(err) => {
                    self.metadata_dirty_on_disk = true;
                    self.status_toast = format!("❌ {err}");
                }
            }
        }
    }

    fn quick_paste_clipboard_cover(&mut self, ctx: &egui::Context, meta_key: &str) {
        let key = meta_key.to_string();
        let disp = self
            .find_unified_entry(meta_key)
            .map(|e| e.display_name.clone())
            .unwrap_or_else(|| get_game_display_info(&key, &self.metadata).0);
        let tx = self.bg_tx.clone();
        let repaint_ctx = ctx.clone();
        self.status_toast = format!("⏳ 正在讀取剪貼簿並設定「{disp}」封面...");
        thread::spawn(move || {
            let result = match grab_image_from_clipboard() {
                Ok((img, src_desc)) => match set_custom_cover_from_image(&key, &img) {
                    Ok(path) => Ok((path, format!("✅ 已套用{src_desc}為「{disp}」封面"))),
                    Err(e) => Err(format!("❌ 儲存封面失敗: {e}")),
                },
                Err(e) => Err(format!("⚠ {e}")),
            };
            let _ = tx.send(BgEvent::QuickCoverApplied {
                meta_key: key,
                result,
            });
            repaint_ctx.request_repaint();
        });
    }
}

impl eframe::App for CheatGuiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Safely free retired GPU textures after frames referencing them have presented
        self.retired_textures.retain_mut(|(ttl, _)| {
            *ttl = ttl.saturating_sub(1);
            *ttl > 0
        });
        // Upload up to 12 background-decoded cover textures per frame (zero startup stall)
        self.drain_decoded_covers(ctx);
        // Check if background library rescan finished
        self.poll_async_scan(ctx);
        // Check if background batch metadata/date/cover backfill has updates
        self.poll_batch_backfill();
        // Check if background one-click full store fetch finished
        self.poll_full_store_fetch();
        // Drain unified background events (memory scan, modal HTTP fetches, cover downloads, live bridge poll)
        self.poll_bg_events(ctx);
        // Keep gallery filter/stats cache synchronized before rendering status_bar
        self.ensure_gallery_cache();
        // Periodic off-UI-thread live state polling in SteamDualPane -> LiveHook tab (only when hook bridge active)
        if self.view_mode == LibraryViewMode::SteamDualPane
            && self.detail_tab == DetailTab::LiveHook
        {
            if let Some((ref target_dir, is_nwjs)) = self.live_bridge_dir {
                if !self.live_poll_in_flight
                    && self.last_live_poll.elapsed() >= Duration::from_secs(1)
                {
                    self.last_live_poll = Instant::now();
                    self.live_poll_in_flight = true;
                    let dir = target_dir.clone();
                    let tx = self.bg_tx.clone();
                    let rctx = ctx.clone();
                    thread::spawn(move || {
                        let state = read_live_state_from_bridge(&dir, is_nwjs);
                        let _ = tx.send(BgEvent::LiveStatePolled {
                            target_dir: dir,
                            state,
                        });
                        rctx.request_repaint();
                    });
                }
                ctx.request_repaint_after(Duration::from_millis(1000));
            }
        }

        // Bottom Status Bar (left: color-coded toast with truncation; right: concise library stats)
        egui::TopBottomPanel::bottom("status_bar")
            .frame(
                Frame::none()
                    .fill(Color32::from_rgb(16, 21, 28))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(35, 45, 59)))
                    .inner_margin(Margin::symmetric(14.0, 6.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let shown = self.cached_filtered_indices.len();
                    let (total, inst_cnt, uninst_cnt) = self.cached_counts;
                    let stats_txt = if shown == total {
                        format!(
                            "共 {total} 款（已安裝 {inst_cnt} / 未安裝 {uninst_cnt}）｜{} 個資料庫",
                            self.library_roots.len()
                        )
                    } else {
                        format!(
                            "顯示 {shown} / {total} 款（已安裝 {inst_cnt} / 未安裝 {uninst_cnt}）",
                        )
                    };

                    let msg = if self.status_toast.is_empty() {
                        "就緒｜Steam 雙欄模式：左側瀏覽與篩選，右側管理或修改".to_string()
                    } else {
                        self.status_toast.clone()
                    };
                    let msg_col = toast_color(&msg);
                    let avail = (ui.available_width() - 320.0).max(160.0);
                    ui.add_sized(
                        [avail, 18.0],
                        egui::Label::new(RichText::new(&msg).size(12.0).color(msg_col)).truncate(),
                    )
                    .on_hover_text(&msg);

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(stats_txt).size(12.0).color(TEXT_MUTED))
                            .on_hover_ui(|ui| {
                                for p in &self.library_roots {
                                    ui.label(p.display().to_string());
                                }
                            });
                    });
                });
            });

        // Persistent Unified Top Header Bar
        self.render_library_header(ctx);

        // Main View
        match self.view_mode {
            LibraryViewMode::SteamDualPane => self.render_dual_pane_view(ctx),
            LibraryViewMode::CoverGallery => self.render_gallery_view(ctx),
        }

        // Modal Backdrop Scrim (absorbs background clicks & separates modal layer)
        let any_modal_open = self.cover_modal.is_some()
            || self.meta_modal.is_some()
            || self.tag_modal.is_some()
            || self.actor_modal.is_some()
            || self.lucky_modal.is_some()
            || self.library_modal_open
            || self.store_picker_modal.is_some()
            || self.pending_dirty_action.is_some();
        if any_modal_open && render_modal_backdrop(ctx) {
            self.cover_modal = None;
            self.meta_modal = None;
            self.tag_modal = None;
            self.actor_modal = None;
            self.lucky_modal = None;
            self.library_modal_open = false;
            self.store_picker_modal = None;
            self.pending_dirty_action = None;
        }

        // Modals
        self.render_cover_modal(ctx);
        self.render_meta_modal(ctx);
        self.render_tag_modal(ctx);
        self.render_actor_modal(ctx);
        self.render_lucky_modal(ctx);
        self.render_library_modal(ctx);
        self.render_store_picker_modal(ctx);
        self.render_dirty_confirm_modal(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(bf) = &self.batch_backfill {
            bf.cancel.store(true, Ordering::Relaxed);
        }
        // Close writer channel and wait for any queued Google Drive save to finish
        self.meta_save_tx.take();
        if let Some(handle) = self.meta_save_handle.take() {
            let _ = handle.join();
        }
        if self.metadata_dirty_on_disk && !self.metadata_load_blocked {
            let _ = save_metadata(&self.metadata);
            let _ = export_owned_catalog_safe(&self.metadata, true);
        }
    }
}

impl CheatGuiApp {
    fn has_active_filters(&self) -> bool {
        !self.search_query.trim().is_empty()
            || self.install_filter != InstallFilter::All
            || self.engine_filter != EngineFilter::All
            || self.source_filter != SourceFilter::All
            || self.collection_filter != CollectionFilter::All
            || self.rating_filter != RatingFilter::All
            || self.played_filter != PlayedFilter::All
            || self.selected_library_filter.is_some()
            || !self.selected_tags.is_empty()
    }

    fn clear_all_filters(&mut self) {
        self.search_query.clear();
        self.install_filter = InstallFilter::All;
        self.engine_filter = EngineFilter::All;
        self.source_filter = SourceFilter::All;
        self.collection_filter = CollectionFilter::All;
        self.rating_filter = RatingFilter::All;
        self.played_filter = PlayedFilter::All;
        self.selected_library_filter = None;
        self.selected_tags.clear();
    }

    fn render_library_header(&mut self, ctx: &egui::Context) {
        self.ensure_gallery_cache();
        let shown_cnt = self.cached_filtered_indices.len();
        let (total_cnt, _inst_cnt, _uninst_cnt) = self.cached_counts;
        let filters_active = self.has_active_filters();

        egui::TopBottomPanel::top("library_header")
            .frame(
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0, Color32::from_rgb(35, 45, 59)))
                    .inner_margin(Margin::symmetric(14.0, 9.0)),
            )
            .show(ctx, |ui| {
                // Non-destructive Metadata Load Failure Banner
                if self.metadata_load_blocked {
                    Frame::none()
                        .fill(Color32::from_rgb(127, 29, 29))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(248, 113, 113)))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(Margin::symmetric(10.0, 6.0))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(
                                        "⚠ 啟動時讀取 game_metadata.json 失敗，為保護既有資料與 sync/cheat-owned-games.csv，已鎖定自動寫入與匯出（原檔已備份為 .corrupt.bak）。",
                                    )
                                    .size(12.0)
                                    .strong()
                                    .color(Color32::WHITE),
                                );
                                if let Some(ref err_txt) = self.metadata_load_error {
                                    ui.label(
                                        RichText::new(err_txt)
                                            .size(11.5)
                                            .color(Color32::from_rgb(254, 202, 202)),
                                    );
                                }
                            });
                        });
                    ui.add_space(6.0);
                }

                // Row 1: Title + Responsive Search + View Mode Toggle + Primary Actions
                ui.horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = 28.0;
                    ui.label(
                        RichText::new("⚡ 遊戲庫與修改器")
                            .size(18.5)
                            .strong()
                            .color(STEAM_BLUE),
                    );
                    ui.add_space(6.0);
                    let search_w = (ui.available_width() - 660.0).clamp(140.0, 290.0);
                    ui.add_sized(
                        [search_w, 28.0],
                        egui::TextEdit::singleline(&mut self.search_query)
                            .hint_text("🔍 搜尋名稱、RJ/RA/Steam、#標籤...")
                            .vertical_align(Align::Center),
                    );
                    if !self.search_query.is_empty()
                        && ui
                            .add(egui::Button::new("✕").min_size(Vec2::new(26.0, 28.0)))
                            .on_hover_text("清除搜尋關鍵字")
                            .clicked()
                    {
                        self.search_query.clear();
                    }
                    let count_txt = if shown_cnt == total_cnt {
                        format!("{total_cnt} 款")
                    } else {
                        format!("{shown_cnt} / {total_cnt} 款")
                    };
                    ui.label(
                        RichText::new(count_txt)
                            .size(12.0)
                            .color(if filters_active {
                                STEAM_BLUE
                            } else {
                                TEXT_MUTED
                            }),
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let rescan_label = if self.is_scanning {
                            "掃描中..."
                        } else if self.selected_library_filter.is_some() {
                            "重掃此庫"
                        } else {
                            "重掃"
                        };
                        if ui
                            .add_enabled(
                                !self.is_scanning,
                                egui::Button::new(rescan_label).min_size(Vec2::new(0.0, 28.0)),
                            )
                            .on_hover_text("重新掃描遊戲庫資料夾並匯入本地遊戲清單（game_catalog.csv / .md）")
                            .clicked()
                        {
                            let target = self.selected_library_filter.clone();
                            self.start_async_rescan(ctx, target);
                        }
                        if ui
                            .add(egui::Button::new("同步雲端").min_size(Vec2::new(0.0, 28.0)))
                            .on_hover_text("匯出本地已購買清單至 sync/ 並重新載入雲端 Patch 狀態")
                            .clicked()
                        {
                            let tx = self.bg_tx.clone();
                            let repaint_ctx = ctx.clone();
                            let meta_snapshot = self.metadata.clone();
                            let loaded_ok = !self.metadata_load_blocked;
                            if self.metadata_load_blocked {
                                self.status_toast =
                                    "❌ 啟動時讀取 game_metadata.json 失敗，已鎖定雲端匯出以免覆蓋清單"
                                        .to_string();
                            } else {
                                self.status_toast =
                                    "⏳ 正在背景同步雲端清單與 Patch 狀態...".to_string();
                            }
                            thread::spawn(move || {
                                let result = export_owned_catalog_safe(&meta_snapshot, loaded_ok)
                                    .map_err(|e| e.to_string());
                                let _ = tx.send(BgEvent::CloudExportFinished {
                                    result,
                                    open_folder: loaded_ok,
                                });
                                repaint_ctx.request_repaint();
                            });
                        }
                        if ui
                            .add(egui::Button::new("資料庫").min_size(Vec2::new(0.0, 28.0)))
                            .on_hover_text("管理多個遊戲資料庫根目錄")
                            .clicked()
                        {
                            self.library_modal_open = true;
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new("+ 加入").color(Color32::WHITE))
                                    .fill(ACCENT_BLUE)
                                    .stroke(Stroke::NONE)
                                    .min_size(Vec2::new(0.0, 28.0)),
                            )
                            .on_hover_text("手動加入單一獨立遊戲資料夾")
                            .clicked()
                        {
                            if let Some(dir) = rfd::FileDialog::new()
                                .set_title("選擇要加入的單獨遊戲資料夾")
                                .pick_folder()
                            {
                                let added = add_extra_game_folder(&dir);
                                self.start_async_rescan(ctx, None);
                                if added {
                                    self.status_toast =
                                        format!("✅ 已加入單獨遊戲資料夾: {}", dir.display());
                                } else {
                                    self.status_toast =
                                        format!("ℹ 此資料夾已在清單中: {}", dir.display());
                                }
                            }
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new("隨機抽選").color(TEXT_MAIN))
                                    .min_size(Vec2::new(0.0, 28.0)),
                            )
                            .on_hover_text("僅從「已安裝」且未標記「已遊玩」的遊戲中隨機抽選")
                            .clicked()
                        {
                            self.roll_lucky_game(None);
                        }

                        // View Mode Switcher
                        let (view_lbl, next_mode) = match self.view_mode {
                            LibraryViewMode::SteamDualPane => {
                                ("封面牆", LibraryViewMode::CoverGallery)
                            }
                            LibraryViewMode::CoverGallery => {
                                ("雙欄", LibraryViewMode::SteamDualPane)
                            }
                        };
                        if ui
                            .add(
                                egui::Button::new(RichText::new(view_lbl).color(TEXT_MAIN))
                                    .min_size(Vec2::new(0.0, 28.0)),
                            )
                            .on_hover_text("切換 Steam 雙欄工作區 / 16:10 封面牆總覽")
                            .clicked()
                        {
                            self.view_mode = next_mode;
                        }
                    });
                });

                // Row 2: Filters + Sort + Batch Backfill
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().interact_size.y = 26.0;

                    ui.separator();

                    // Source ComboBox
                    egui::ComboBox::from_id_salt("filter_source_cb")
                        .selected_text(format!("🌐 {}", self.source_filter.label()))
                        .width(96.0)
                        .show_ui(ui, |ui| {
                            for sf in [
                                SourceFilter::All,
                                SourceFilter::DLsite,
                                SourceFilter::Steam,
                                SourceFilter::P072,
                                SourceFilter::Other,
                            ] {
                                ui.selectable_value(&mut self.source_filter, sf, sf.label());
                            }
                        });

                    // Collection ComboBox
                    let collections_snap = self.cached_all_collections.clone();
                    egui::ComboBox::from_id_salt("filter_collection_cb")
                        .selected_text(format!("🗂 {}", self.collection_filter.label()))
                        .width(104.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.collection_filter,
                                CollectionFilter::All,
                                "全部收藏",
                            );
                            ui.selectable_value(
                                &mut self.collection_filter,
                                CollectionFilter::Uncategorized,
                                "未分類",
                            );
                            for (cname, cnt) in collections_snap {
                                ui.selectable_value(
                                    &mut self.collection_filter,
                                    CollectionFilter::Named(cname.clone()),
                                    format!("{cname} ({cnt})"),
                                );
                            }
                        });

                    // Rating ComboBox
                    egui::ComboBox::from_id_salt("filter_rating_cb")
                        .selected_text(format!("⭐ {}", self.rating_filter.label()))
                        .width(96.0)
                        .show_ui(ui, |ui| {
                            for rf in [
                                RatingFilter::All,
                                RatingFilter::RatedOnly,
                                RatingFilter::AtLeast(4),
                                RatingFilter::AtLeast(5),
                            ] {
                                ui.selectable_value(&mut self.rating_filter, rf, rf.label());
                            }
                        });

                    // Progress ComboBox
                    egui::ComboBox::from_id_salt("filter_played_cb")
                        .selected_text(self.played_filter.label())
                        .width(92.0)
                        .show_ui(ui, |ui| {
                            for pf in [
                                PlayedFilter::All,
                                PlayedFilter::Unplayed,
                                PlayedFilter::Played,
                            ] {
                                ui.selectable_value(&mut self.played_filter, pf, pf.label());
                            }
                        });

                    // Engine ComboBox
                    egui::ComboBox::from_id_salt("filter_engine_cb")
                        .selected_text(format!("⚙ {}", self.engine_filter.label()))
                        .width(102.0)
                        .show_ui(ui, |ui| {
                            for f in [
                                EngineFilter::All,
                                EngineFilter::Unity,
                                EngineFilter::UnrealGodot,
                                EngineFilter::RmmvMz,
                                EngineFilter::Rgss,
                                EngineFilter::Tyrano,
                                EngineFilter::FlashEs3,
                                EngineFilter::Win32Wolf,
                            ] {
                                ui.selectable_value(&mut self.engine_filter, f, f.label());
                            }
                        });

                    // Library ComboBox (only when >= 2 databases exist)
                    if self.library_roots.len() > 1 {
                        let cur_lib_lbl = self
                            .selected_library_filter
                            .as_ref()
                            .map(|p| library_display_name(p))
                            .unwrap_or_else(|| "全部資料庫".to_string());
                        let roots_clone = self.library_roots.clone();
                        egui::ComboBox::from_id_salt("filter_library_cb")
                            .selected_text(format!("📚 {cur_lib_lbl}"))
                            .width(114.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.selected_library_filter,
                                    None,
                                    "全部資料庫",
                                );
                                for root in roots_clone {
                                    let lbl = library_display_name(&root);
                                    ui.selectable_value(
                                        &mut self.selected_library_filter,
                                        Some(root),
                                        lbl,
                                    );
                                }
                            });
                    }

                    ui.separator();

                    // Sort ComboBox + Direction Toggle
                    let prev_sort = self.sort_by;
                    egui::ComboBox::from_id_salt("sort_by_cb")
                        .selected_text(format!("↕ {}", self.sort_by.label()))
                        .width(112.0)
                        .show_ui(ui, |ui| {
                            for sb in [
                                GameSortBy::Name,
                                GameSortBy::InstallStatus,
                                GameSortBy::ReleaseDate,
                                GameSortBy::Rating,
                                GameSortBy::LastPlayed,
                                GameSortBy::DateAdded,
                            ] {
                                ui.selectable_value(&mut self.sort_by, sb, sb.label());
                            }
                        });
                    if self.sort_by != prev_sort {
                        self.sort_asc = self.sort_by.default_asc();
                        save_sort_pref(self.sort_by.as_key(), self.sort_asc);
                    }

                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(self.sort_by.dir_label(self.sort_asc))
                                    .size(12.0)
                                    .color(TEXT_MAIN),
                            )
                            .min_size(Vec2::new(0.0, 26.0)),
                        )
                        .on_hover_text("切換升冪 / 降冪排列方向")
                        .clicked()
                    {
                        self.sort_asc = !self.sort_asc;
                        save_sort_pref(self.sort_by.as_key(), self.sort_asc);
                    }

                    if self.sort_by == GameSortBy::ReleaseDate && self.batch_backfill.is_none() {
                        let missing_cnt = self.cached_missing_release_cnt;
                        if missing_cnt > 0
                            && ui
                                .add_enabled(
                                    !self.is_full_fetching,
                                    egui::Button::new(
                                        RichText::new(format!("補抓上市日 ({missing_cnt})"))
                                            .size(12.0)
                                            .color(TEXT_MAIN),
                                    )
                                    .min_size(Vec2::new(0.0, 26.0)),
                                )
                                .on_hover_text(
                                    "從 DLsite / 072Project / Steam 背景批次補抓缺少的上市日期",
                                )
                                .clicked()
                        {
                            self.start_batch_backfill(ctx, BatchMode::DatesOnly);
                        }
                    }

                    if let Some(ref bf) = self.batch_backfill {
                        ui.spinner();
                        let bf_label = if bf.mode == BatchMode::DatesOnly {
                            format!("補抓上市日 ({}/{})", bf.done, bf.total)
                        } else {
                            format!("補抓資料 ({}/{})", bf.done, bf.total)
                        };
                        ui.label(RichText::new(bf_label).size(12.0).color(STEAM_BLUE));
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("停止").size(12.0).color(Color32::WHITE),
                                )
                                .fill(BTN_DANGER_RED)
                                .stroke(Stroke::NONE)
                                .min_size(Vec2::new(0.0, 26.0)),
                            )
                            .on_hover_text("停止背景批次補抓任務")
                            .clicked()
                        {
                            bf.cancel.store(true, Ordering::Relaxed);
                        }
                    } else if ui
                        .add_enabled(
                            !self.is_full_fetching,
                            egui::Button::new(
                                RichText::new("補抓缺漏").size(12.0).color(TEXT_MAIN),
                            )
                            .min_size(Vec2::new(0.0, 26.0)),
                        )
                        .on_hover_text(
                            "從資料夾提取 RJ/RA 並以 3 線程背景批次補齊缺漏的標題、標籤、上市日與封面（不覆寫既有欄位）",
                        )
                        .clicked()
                    {
                        self.start_batch_backfill(ctx, BatchMode::Full);
                    }

                    if filters_active
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("↺ 重設篩選")
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .min_size(Vec2::new(0.0, 26.0)),
                            )
                            .on_hover_text("清除搜尋與全部篩選條件")
                            .clicked()
                    {
                        self.clear_all_filters();
                    }
                });

                // Row 3: Collapsible Tag filter bar (excludes PLAYED_TAG)
                let mut visible_tags: Vec<(&str, usize)> = Vec::new();
                let mut hidden_count: usize = 0;
                const COLLAPSED_LIMIT: usize = 10;
                for (t, count) in self
                    .cached_all_tags
                    .iter()
                    .filter(|(t, _)| !t.eq_ignore_ascii_case(PLAYED_TAG))
                {
                    if self.tags_expanded {
                        visible_tags.push((t.as_str(), *count));
                    } else {
                        let idx_t = visible_tags.len() + hidden_count;
                        let is_selected = self.selected_tags.contains(t);
                        let is_popular = idx_t < COLLAPSED_LIMIT && *count >= 3;
                        if is_selected || is_popular || (visible_tags.len() < 8 && idx_t < 8) {
                            visible_tags.push((t.as_str(), *count));
                        } else {
                            hidden_count += 1;
                        }
                    }
                }
                if !visible_tags.is_empty() || hidden_count > 0 {
                    ui.add_space(5.0);
                    let selected_tags = &mut self.selected_tags;
                    let tags_expanded = &mut self.tags_expanded;
                    let render_tag_bar =
                        |ui: &mut egui::Ui,
                         selected_tags: &mut BTreeSet<String>,
                         tags_expanded: &mut bool| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("標籤").size(11.5).color(TEXT_MUTED));
                                let all_active = selected_tags.is_empty();
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new("全部").size(11.5).color(
                                            if all_active {
                                                Color32::WHITE
                                            } else {
                                                TEXT_MUTED
                                            },
                                        ))
                                        .fill(if all_active { ACCENT_BLUE } else { BTN_SEC_BG })
                                        .stroke(if all_active {
                                            Stroke::NONE
                                        } else {
                                            Stroke::new(1.0_f32, BTN_SEC_BORDER)
                                        })
                                        .rounding(Rounding::same(5.0)),
                                    )
                                    .clicked()
                                {
                                    selected_tags.clear();
                                }
                                for &(tag, count) in &visible_tags {
                                    let active = selected_tags.contains(tag);
                                    let fill_col = if active {
                                        ACCENT_BLUE
                                    } else {
                                        Color32::from_rgb(30, 41, 54)
                                    };
                                    let txt_col = if active {
                                        Color32::WHITE
                                    } else {
                                        Color32::from_rgb(192, 212, 232)
                                    };
                                    let resp = ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(format!("#{tag} ({count})"))
                                                    .size(11.5)
                                                    .color(txt_col),
                                            )
                                            .fill(fill_col)
                                            .stroke(if active {
                                                Stroke::NONE
                                            } else {
                                                Stroke::new(1.0_f32, BTN_SEC_BORDER)
                                            })
                                            .rounding(Rounding::same(5.0)),
                                        )
                                        .on_hover_text(
                                            "左鍵：複選／取消篩選\n右鍵：直接跳選為單一標籤",
                                        );
                                    if resp.secondary_clicked() {
                                        selected_tags.clear();
                                        selected_tags.insert(tag.to_string());
                                    } else if resp.clicked() {
                                        if active {
                                            selected_tags.remove(tag);
                                        } else {
                                            selected_tags.insert(tag.to_string());
                                        }
                                    }
                                }

                                if !*tags_expanded && hidden_count > 0 {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(format!("▼ 更多 (+{hidden_count})"))
                                                    .size(11.5)
                                                    .color(STEAM_BLUE),
                                            )
                                            .fill(BG_CARD)
                                            .rounding(Rounding::same(11.0)),
                                        )
                                        .clicked()
                                    {
                                        *tags_expanded = true;
                                    }
                                } else if *tags_expanded
                                    && ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("▲ 收合")
                                                    .size(11.5)
                                                    .color(STEAM_BLUE),
                                            )
                                            .fill(BG_CARD)
                                            .rounding(Rounding::same(11.0)),
                                        )
                                        .clicked()
                                {
                                    *tags_expanded = false;
                                }
                            });
                        };

                    if *tags_expanded {
                        ScrollArea::vertical()
                            .id_salt("expanded_tags_scroll")
                            .max_height(88.0)
                            .show(ui, |ui| {
                                render_tag_bar(ui, selected_tags, tags_expanded);
                            });
                    } else {
                        render_tag_bar(ui, selected_tags, tags_expanded);
                    }
                }
            });
    }

    fn render_context_menu_for_entry(
        ui: &mut egui::Ui,
        entry: &UnifiedGameEntry,
        can_unbind: bool,
        pending_action: &mut Option<SidebarAction>,
    ) {
        let caps = capabilities_for(entry);
        let key = entry.meta_key.clone();
        let is_played = Self::entry_has_played_tag(entry);

        if caps.is_installed {
            if ui.button("開啟修改器").clicked() {
                *pending_action = Some(SidebarAction::OpenCheat(key.clone()));
                ui.close_menu();
            }
            if ui.button("啟動遊戲").clicked() {
                *pending_action = Some(SidebarAction::Launch(key.clone()));
                ui.close_menu();
            }
            if ui.button("開啟遊戲資料夾").clicked() {
                *pending_action = Some(SidebarAction::OpenFolder(key.clone()));
                ui.close_menu();
            }
            if caps.can_open_store_link {
                if ui.button("開啟商店頁面").clicked() {
                    *pending_action = Some(SidebarAction::OpenStore(key.clone()));
                    ui.close_menu();
                }
            } else {
                ui.add_enabled(false, egui::Button::new("開啟商店頁面 (無編號)"));
            }
            if ui.button("指定啟動檔 (.exe)...").clicked() {
                *pending_action = Some(SidebarAction::PickExe(key.clone()));
                ui.close_menu();
            }
            if can_unbind && ui.button("解除本地綁定").clicked() {
                *pending_action = Some(SidebarAction::UnbindInstall(key.clone()));
                ui.close_menu();
            }
        } else {
            if ui.button("檢視資料庫資訊").clicked() {
                *pending_action = Some(SidebarAction::SwitchGame(key.clone()));
                ui.close_menu();
            }
            if ui.button("綁定本地資料夾...").clicked() {
                *pending_action = Some(SidebarAction::BindInstall(key.clone()));
                ui.close_menu();
            }
            if caps.can_open_store_link {
                if ui.button("開啟商店頁面").clicked() {
                    *pending_action = Some(SidebarAction::OpenStore(key.clone()));
                    ui.close_menu();
                }
            } else {
                ui.add_enabled(false, egui::Button::new("開啟商店頁面 (無編號)"));
            }
        }

        ui.separator();
        if ui.button("取得標籤 (本地)").clicked() {
            *pending_action = Some(SidebarAction::AcquireLocalTags(key.clone()));
            ui.close_menu();
        }
        if ui.button("編輯標籤...").clicked() {
            *pending_action = Some(SidebarAction::OpenTagModal(key.clone()));
            ui.close_menu();
        }
        if ui.button("編輯資訊...").clicked() {
            *pending_action = Some(SidebarAction::OpenMetaModal(key.clone()));
            ui.close_menu();
        }
        if ui.button("更換封面...").clicked() {
            *pending_action = Some(SidebarAction::OpenCoverModal(key.clone()));
            ui.close_menu();
        }
        if ui.button("貼上剪貼簿圖片為封面").clicked() {
            *pending_action = Some(SidebarAction::PasteCover(key.clone()));
            ui.close_menu();
        }
        let played_btn = if is_played {
            "↩ 取消「已遊玩」標記"
        } else {
            "✅ 標記為「已遊玩」"
        };
        if ui.button(played_btn).clicked() {
            *pending_action = Some(SidebarAction::TogglePlayed(key.clone()));
            ui.close_menu();
        }
        if caps.can_open_store_link
            && (!entry.rj.is_empty() || !entry.ra.is_empty() || !entry.steam_id.is_empty())
            && ui
                .button("⚡ 一鍵抓全部 (標題+標籤+封面)")
                .on_hover_text("優先以 DLsite 為主，缺漏欄位補抓 072 / Steam")
                .clicked()
        {
            *pending_action = Some(SidebarAction::FullFetch(key.clone()));
            ui.close_menu();
        }
        if let Some(inst) = entry.installed.as_ref() {
            if inst.is_extra {
                ui.separator();
                if ui.button("🗑 從清單移除 (不刪檔案)").clicked() {
                    *pending_action = Some(SidebarAction::RemoveExtra(inst.folder.clone()));
                    ui.close_menu();
                }
            }
        }
    }

    fn apply_sidebar_action(&mut self, ctx: &egui::Context, action: SidebarAction) {
        match action {
            SidebarAction::SwitchGame(k) => {
                self.view_mode = LibraryViewMode::SteamDualPane;
                self.switch_to_game(&k, false);
            }
            SidebarAction::OpenCheat(k) => self.open_game_detail_by_key(&k),
            SidebarAction::Launch(k) => self.launch_game_at(&k),
            SidebarAction::OpenFolder(k) => self.open_game_folder_for_entry(&k),
            SidebarAction::OpenStore(k) => self.trigger_open_store(&k),
            SidebarAction::PickExe(k) => {
                self.pick_exe_for_game(&k);
            }
            SidebarAction::BindInstall(k) => self.bind_install_folder_for_entry(&k),
            SidebarAction::UnbindInstall(k) => {
                if let Err(e) = self.unbind_install_folder_for_entry(&k) {
                    self.status_toast = format!("⚠ {e}");
                }
            }
            SidebarAction::AcquireLocalTags(k) => {
                let _ = self.acquire_local_tags_for_entry(&k);
            }
            SidebarAction::TogglePlayed(k) => self.toggle_played_tag(&k),
            SidebarAction::PasteCover(k) => self.quick_paste_clipboard_cover(ctx, &k),
            SidebarAction::OpenCoverModal(k) => self.open_cover_modal(k),
            SidebarAction::OpenMetaModal(k) => self.open_meta_modal(k),
            SidebarAction::OpenTagModal(k) => self.open_tag_modal(k),
            SidebarAction::FullFetch(k) => {
                if let Some(entry) = self.find_unified_entry(&k).cloned() {
                    self.start_full_store_fetch(ctx, k, entry.rj, entry.ra, entry.steam_id);
                }
            }
            SidebarAction::RemoveExtra(folder) => {
                if remove_extra_game_folder(&folder) {
                    self.start_async_rescan(ctx, None);
                    self.status_toast = format!("🗑 已從清單移除: {}", folder.display());
                } else {
                    self.status_toast =
                        format!("⚠ 無法移除或項目已不在清單中: {}", folder.display());
                }
            }
        }
    }

    fn render_dual_pane_view(&mut self, ctx: &egui::Context) {
        self.ensure_gallery_cache();

        // Auto-select first visible game if nothing is selected (and don't disrupt dirty saves)
        let current_valid = self
            .selected_meta_key
            .as_deref()
            .is_some_and(|k| self.find_unified_entry(k).is_some());
        if !current_valid && !self.save_dirty {
            if let Some(first_idx) = self.cached_filtered_indices.first().copied() {
                if let Some(first_key) = self
                    .unified_games
                    .get(first_idx)
                    .map(|e| e.meta_key.clone())
                {
                    self.apply_selected_entry(&first_key, false);
                }
            } else {
                self.selected_meta_key = None;
            }
        }

        let mut sidebar_action: Option<SidebarAction> = None;
        let shown_cnt = self.cached_filtered_indices.len();

        // Steam-Style Persistent Resizable Left Sidebar (240-420px, default 300px)
        egui::SidePanel::left("steam_library_sidebar")
            .resizable(true)
            .default_width(300.0)
            .width_range(240.0..=420.0)
            .frame(
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0, Color32::from_rgb(35, 45, 59)))
                    .inner_margin(Margin::symmetric(6.0, 8.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("遊戲清單 ({shown_cnt})"))
                            .size(12.5)
                            .strong()
                            .color(STEAM_BLUE),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let only_inst = self.install_filter == InstallFilter::Installed;
                        let (lbl, fill, txt_col) = if only_inst {
                            (
                                "僅已安裝",
                                Color32::from_rgb(22, 101, 52),
                                Color32::from_rgb(187, 247, 208),
                            )
                        } else {
                            ("含未安裝", BG_CARD, TEXT_MUTED)
                        };
                        if ui
                            .add(
                                egui::Button::new(RichText::new(lbl).size(11.0).color(txt_col))
                                    .fill(fill)
                                    .rounding(Rounding::same(5.0))
                                    .min_size(Vec2::new(0.0, 22.0)),
                            )
                            .on_hover_text("切換是否顯示未安裝的遊戲（未安裝項目會以暗色文字顯示）")
                            .clicked()
                        {
                            self.install_filter = if only_inst {
                                InstallFilter::All
                            } else {
                                InstallFilter::Installed
                            };
                        }
                    });
                });
                ui.add_space(4.0);

                if shown_cnt == 0 {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("沒有符合條件的遊戲")
                                .size(13.0)
                                .color(TEXT_MUTED),
                        );
                        if self.has_active_filters() {
                            ui.add_space(6.0);
                            if ui.button("↺ 重設篩選").clicked() {
                                self.clear_all_filters();
                            }
                        }
                    });
                    return;
                }

                let row_h = 28.0;
                let selected_key = self.selected_meta_key.clone();
                ScrollArea::vertical()
                    .id_salt("steam_sidebar_scroll")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, shown_cnt, |ui, row_range| {
                        let avail_w = ui.available_width();
                        for pos in row_range {
                            let idx = self.cached_filtered_indices[pos];
                            let entry = &self.unified_games[idx];
                            let is_selected =
                                selected_key.as_deref() == Some(entry.meta_key.as_str());
                            let is_inst = entry.install_status == InstallStatus::Installed;

                            ui.push_id((pos, &entry.meta_key), |ui| {
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(avail_w, row_h - 1.0),
                                    Sense::click(),
                                );
                                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                let hovered = resp.hovered();
                                let painter = ui.painter_at(rect);

                                let bg = if is_selected {
                                    Color32::from_rgb(38, 56, 80)
                                } else if hovered {
                                    Color32::from_rgb(28, 38, 52)
                                } else {
                                    Color32::TRANSPARENT
                                };
                                if bg != Color32::TRANSPARENT {
                                    painter.rect_filled(rect, Rounding::same(4.0), bg);
                                }
                                if is_selected {
                                    let bar = egui::Rect::from_min_max(
                                        rect.min,
                                        egui::pos2(rect.left() + 3.0, rect.bottom()),
                                    );
                                    painter.rect_filled(bar, Rounding::same(2.0), STEAM_BLUE);
                                }

                                // Steam-style name-only row: crisp bright for installed, dimmed for uninstalled
                                let title_col = if is_selected {
                                    if is_inst {
                                        Color32::WHITE
                                    } else {
                                        Color32::from_rgb(180, 194, 212)
                                    }
                                } else if is_inst {
                                    TEXT_MAIN
                                } else {
                                    Color32::from_rgb(108, 122, 140)
                                };
                                let title_max_w = (rect.width() - 18.0).max(60.0);
                                let mut tjob = egui::text::LayoutJob::simple_singleline(
                                    entry.display_name.clone(),
                                    egui::FontId::proportional(12.5),
                                    title_col,
                                );
                                tjob.wrap.max_width = title_max_w;
                                tjob.wrap.max_rows = 1;
                                tjob.wrap.break_anywhere = true;
                                let tgal = painter.layout_job(tjob);
                                painter.galley(
                                    egui::pos2(
                                        rect.left() + 10.0,
                                        rect.center().y - tgal.size().y * 0.5,
                                    ),
                                    tgal,
                                    title_col,
                                );

                                if resp.clicked() {
                                    sidebar_action =
                                        Some(SidebarAction::SwitchGame(entry.meta_key.clone()));
                                }
                                resp.context_menu(|ui| {
                                    let can_unbind = self.can_unbind_entry(entry).is_ok();
                                    Self::render_context_menu_for_entry(
                                        ui,
                                        entry,
                                        can_unbind,
                                        &mut sidebar_action,
                                    );
                                });
                            });
                        }
                    });
            });

        if let Some(act) = sidebar_action {
            self.apply_sidebar_action(ctx, act);
        }

        // Main Workspace (CentralPanel)
        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG_DARK).inner_margin(Margin::same(14.0)))
            .show(ctx, |ui| {
                let Some(sel_key) = self.selected_meta_key.clone() else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.35);
                        if self.is_scanning && self.unified_games.is_empty() {
                            ui.spinner();
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("正在載入遊戲庫與整理清單...")
                                    .size(15.0)
                                    .color(TEXT_MUTED),
                            );
                        } else {
                            ui.label(
                                RichText::new("請從左側清單選擇一款遊戲")
                                    .size(16.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                    });
                    return;
                };
                let Some(entry) = self.find_unified_entry(&sel_key).cloned() else {
                    return;
                };
                self.sync_overview_editor_fields(&entry);
                let caps = capabilities_for(&entry);
                if !caps.is_installed && self.detail_tab != DetailTab::Overview {
                    self.detail_tab = DetailTab::Overview;
                }

                // Steam-Style Hero Banner
                self.render_hero_header(ui, ctx, &entry);
                ui.add_space(10.0);

                // Sub-Navigation Tabs
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::symmetric(10.0, 8.0))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let overview_active = self.detail_tab == DetailTab::Overview;
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("📋 資料庫與管理")
                                            .size(13.0)
                                            .strong()
                                            .color(if overview_active {
                                                Color32::WHITE
                                            } else {
                                                TEXT_MUTED
                                            }),
                                    )
                                    .fill(if overview_active { ACCENT_BLUE } else { BG_CARD })
                                    .rounding(Rounding::same(6.0))
                                    .min_size(Vec2::new(0.0, 30.0)),
                                )
                                .clicked()
                            {
                                self.detail_tab = DetailTab::Overview;
                            }

                            if caps.is_installed {
                                if let Some(game) = entry.installed.as_ref() {
                                    let save_supported = is_save_supported(&game.engine);
                                    let cheat_tabs = [
                                        (
                                            DetailTab::LiveHook,
                                            if game.hook_supported {
                                                "🎮 即時外掛 (F10)"
                                            } else {
                                                "🔒 即時外掛 (不支援)"
                                            },
                                            game.hook_supported,
                                        ),
                                        (
                                            DetailTab::SaveEditor,
                                            if save_supported {
                                                if self.save_dirty {
                                                    "💾 存檔修改 ●"
                                                } else {
                                                    "💾 存檔修改"
                                                }
                                            } else {
                                                "🔒 存檔修改 (不支援)"
                                            },
                                            save_supported,
                                        ),
                                        (DetailTab::MemoryScanner, "🧠 記憶體掃描", true),
                                    ];
                                    for (tab, label, supported) in cheat_tabs {
                                        let active = self.detail_tab == tab;
                                        let (fill, text_col) = if !supported {
                                            (
                                                if active {
                                                    Color32::from_rgb(51, 65, 85)
                                                } else {
                                                    DISABLED_BG
                                                },
                                                DISABLED_TEXT,
                                            )
                                        } else if active {
                                            (ACCENT_BLUE, Color32::WHITE)
                                        } else {
                                            (BG_CARD, TEXT_MUTED)
                                        };
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(label)
                                                        .size(13.0)
                                                        .strong()
                                                        .color(text_col),
                                                )
                                                .fill(fill)
                                                .rounding(Rounding::same(6.0))
                                                .min_size(Vec2::new(0.0, 30.0)),
                                            )
                                            .clicked()
                                        {
                                            self.detail_tab = tab;
                                        }
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        Frame::none()
                                            .fill(BG_CARD)
                                            .rounding(Rounding::same(6.0))
                                            .inner_margin(Margin::symmetric(8.0, 4.0))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(&game.engine_label)
                                                        .size(11.5)
                                                        .color(STEAM_BLUE),
                                                );
                                            });
                                    });
                                }
                            } else {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(
                                            "🔒 未安裝條目：外掛 / 存檔 / 記憶體功能已隔離，請先綁定本地資料夾",
                                        )
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                    );
                                });
                            }
                        });
                    });
                ui.add_space(10.0);

                match self.detail_tab {
                    DetailTab::Overview => self.render_overview_tab(ui, &entry),
                    DetailTab::LiveHook => {
                        if let Err(e) = guard_action(&entry, GameAction::LiveHookCheat) {
                            self.detail_tab = DetailTab::Overview;
                            self.status_toast = format!("🔒 {e}");
                        } else if let Some(game) = entry.installed.as_ref() {
                            self.render_live_hook_tab(ui, &entry.meta_key, game);
                        }
                    }
                    DetailTab::SaveEditor => {
                        if let Err(e) = guard_action(&entry, GameAction::SaveManager) {
                            self.detail_tab = DetailTab::Overview;
                            self.status_toast = format!("🔒 {e}");
                        } else if let Some(game) = entry.installed.as_ref() {
                            self.render_save_editor_tab(ui, game);
                        }
                    }
                    DetailTab::MemoryScanner => {
                        if let Err(e) = guard_action(&entry, GameAction::MemoryScanner) {
                            self.detail_tab = DetailTab::Overview;
                            self.status_toast = format!("🔒 {e}");
                        } else if let Some(game) = entry.installed.as_ref() {
                            if self.processes.is_empty() {
                                self.refresh_processes_and_auto_select(Some(game));
                            }
                            self.render_memory_scanner_tab(ui, Some(game));
                        }
                    }
                }
            });
    }

    fn render_hero_header(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        entry: &UnifiedGameEntry,
    ) {
        let caps = capabilities_for(entry);
        let cover_tex = self.get_or_load_cover(ctx, &entry.meta_key, entry.cover_path.as_deref());
        let is_played = Self::entry_has_played_tag(entry);
        let full_title = format_unified_detail_title(entry);

        Frame::none()
            .fill(BG_PANEL)
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::same(12.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // 16:10 Hero Cover (192x120)
                    let cover_sz = Vec2::new(192.0, 120.0);
                    let cover_resp = if let Some(t) = &cover_tex {
                        let uv = aspect_cover_uv(t.size_vec2(), cover_sz);
                        ui.add(
                            egui::Image::new((t.id(), cover_sz))
                                .uv(uv)
                                .rounding(Rounding::same(6.0))
                                .sense(Sense::click()),
                        )
                    } else {
                        let (rect, resp) = ui.allocate_exact_size(cover_sz, Sense::click());
                        ui.painter().rect_filled(rect, Rounding::same(6.0), BG_CARD);
                        let placeholder = if entry.cover_path.is_some() {
                            "⏳ 載入封面中..."
                        } else {
                            "尚無封面"
                        };
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            placeholder,
                            egui::FontId::proportional(12.5),
                            TEXT_MUTED,
                        );
                        resp
                    };
                    if cover_resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("點擊更換封面")
                        .clicked()
                    {
                        self.open_cover_modal(entry.meta_key.clone());
                    }

                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&full_title)
                                    .size(17.0)
                                    .strong()
                                    .color(TEXT_MAIN),
                            )
                            .wrap(),
                        );
                        if !entry.alt_titles.is_empty() {
                            ui.label(
                                RichText::new(format!("別名：{}", entry.alt_titles.join(" / ")))
                                    .size(11.5)
                                    .color(TEXT_MUTED),
                            );
                        }

                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            if caps.is_installed {
                                Frame::none()
                                    .fill(Color32::from_rgb(20, 83, 45))
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(Margin::symmetric(7.0, 2.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("🟢 已安裝")
                                                .size(11.5)
                                                .strong()
                                                .color(Color32::from_rgb(134, 239, 172)),
                                        );
                                    });
                            } else {
                                Frame::none()
                                    .fill(Color32::from_rgb(51, 65, 85))
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(Margin::symmetric(7.0, 2.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("⚪ 未安裝（資料庫條目）")
                                                .size(11.5)
                                                .strong()
                                                .color(Color32::from_rgb(203, 213, 225)),
                                        );
                                    });
                            }

                            Frame::none()
                                .fill(Color32::from_rgb(49, 46, 129))
                                .rounding(Rounding::same(4.0))
                                .inner_margin(Margin::symmetric(7.0, 2.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(&entry.source)
                                            .size(11.5)
                                            .color(Color32::from_rgb(199, 210, 254)),
                                    );
                                });

                            if let Some(r) = entry.rating {
                                Frame::none()
                                    .fill(Color32::from_rgb(120, 53, 15))
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(Margin::symmetric(7.0, 2.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(format!("⭐ {r}/5"))
                                                .size(11.5)
                                                .color(Color32::from_rgb(253, 224, 71)),
                                        );
                                    });
                            }

                            if let Some(ref pinfo) = entry.patch_info {
                                if !pinfo.patch_status.is_empty() {
                                    let p_col = match pinfo.patch_status.as_str() {
                                        "不需補丁" => Color32::from_rgb(74, 222, 128),
                                        "官方補丁" => Color32::from_rgb(96, 165, 250),
                                        "社群補丁（未驗證）" => Color32::from_rgb(251, 191, 36),
                                        "需要補丁（無可靠來源）" => Color32::from_rgb(248, 113, 113),
                                        _ => TEXT_MUTED,
                                    };
                                    Frame::none()
                                        .fill(Color32::from_rgb(26, 35, 47))
                                        .stroke(Stroke::new(1.0, Color32::from_rgb(48, 63, 84)))
                                        .rounding(Rounding::same(4.0))
                                        .inner_margin(Margin::symmetric(7.0, 2.0))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(format!("☁ {}", pinfo.patch_status))
                                                    .size(11.5)
                                                    .color(p_col),
                                            );
                                        });
                                }
                            }
                        });

                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            if caps.is_installed {
                                let has_exe = if self
                                    .cached_exe_exists
                                    .as_ref()
                                    .is_some_and(|(k, _)| k == &entry.meta_key)
                                {
                                    self.cached_exe_exists.as_ref().unwrap().1
                                } else {
                                    let exists = entry.installed.as_ref().is_some_and(|g| {
                                        g.exe_path.as_ref().is_some_and(|p| p.exists())
                                    });
                                    self.cached_exe_exists =
                                        Some((entry.meta_key.clone(), exists));
                                    exists
                                };
                                let (launch_txt, launch_fill) = if has_exe {
                                    ("啟動遊戲", BTN_PRIMARY_GREEN)
                                } else {
                                    ("指定啟動檔並啟動", BTN_PRIMARY_AMBER)
                                };
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(launch_txt)
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(launch_fill)
                                        .stroke(Stroke::NONE)
                                        .min_size(Vec2::new(0.0, 30.0)),
                                    )
                                    .clicked()
                                {
                                    self.launch_game_at(&entry.meta_key);
                                }
                                if ui
                                    .add(
                                        egui::Button::new("開啟資料夾")
                                            .min_size(Vec2::new(0.0, 30.0)),
                                    )
                                    .clicked()
                                {
                                    self.open_game_folder_for_entry(&entry.meta_key);
                                }
                                if ui
                                    .add(
                                        egui::Button::new("指定啟動檔")
                                            .min_size(Vec2::new(0.0, 30.0)),
                                    )
                                    .clicked()
                                {
                                    self.pick_exe_for_game(&entry.meta_key);
                                }
                            } else if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("綁定本地資料夾")
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(ACCENT_BLUE)
                                    .stroke(Stroke::NONE)
                                    .min_size(Vec2::new(0.0, 30.0)),
                                )
                                .on_hover_text("選擇本機已安裝的遊戲資料夾，將此條目轉為「已安裝」")
                                .clicked()
                            {
                                self.bind_install_folder_for_entry(&entry.meta_key);
                            }

                            if caps.can_open_store_link {
                                if ui
                                    .add(
                                        egui::Button::new("商店頁面")
                                            .min_size(Vec2::new(0.0, 30.0)),
                                    )
                                    .clicked()
                                {
                                    self.trigger_open_store(&entry.meta_key);
                                }
                            } else {
                                ui.add_enabled(
                                    false,
                                    egui::Button::new("無商店連結")
                                        .min_size(Vec2::new(0.0, 30.0)),
                                );
                            }

                            if ui
                                .add(
                                    egui::Button::new("取得標籤 (本地)")
                                        .min_size(Vec2::new(0.0, 30.0)),
                                )
                                .on_hover_text(
                                    "僅從本地整理清單、game_metadata.json 與封面索引離線取得標籤（不連線）",
                                )
                                .clicked()
                            {
                                let _ = self.acquire_local_tags_for_entry(&entry.meta_key);
                            }

                            if ui
                                .add(egui::Button::new("編輯資訊").min_size(Vec2::new(0.0, 30.0)))
                                .clicked()
                            {
                                self.open_meta_modal(entry.meta_key.clone());
                            }
                            if ui
                                .add(egui::Button::new("更換封面").min_size(Vec2::new(0.0, 30.0)))
                                .clicked()
                            {
                                self.open_cover_modal(entry.meta_key.clone());
                            }

                            let (pl_lbl, pl_fill, pl_stroke, pl_txt) = if is_played {
                                (
                                    "★ 已遊玩",
                                    Color32::from_rgb(168, 108, 16),
                                    Stroke::NONE,
                                    Color32::WHITE,
                                )
                            } else {
                                (
                                    "☆ 標記已遊玩",
                                    BTN_SEC_BG,
                                    Stroke::new(1.0_f32, BTN_SEC_BORDER),
                                    PLAYED_GOLD,
                                )
                            };
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(pl_lbl).color(pl_txt))
                                        .fill(pl_fill)
                                        .stroke(pl_stroke)
                                        .min_size(Vec2::new(0.0, 30.0)),
                                )
                                .clicked()
                            {
                                self.toggle_played_tag(&entry.meta_key);
                            }
                        });
                    });
                });
            });
    }

    fn render_overview_tab(&mut self, ui: &mut egui::Ui, entry: &UnifiedGameEntry) {
        let caps = capabilities_for(entry);
        let can_unbind = match &self.cached_can_unbind {
            Some((k, ver, res)) if k == &entry.meta_key && *ver == self.data_version => res.clone(),
            _ => {
                let res = self.can_unbind_entry(entry);
                self.cached_can_unbind =
                    Some((entry.meta_key.clone(), self.data_version, res.clone()));
                res
            }
        };

        ScrollArea::vertical()
            .id_salt("overview_tab_scroll")
            .show(ui, |ui| {
                // Card 1: Database Identity & Cloud Patch Status
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::same(14.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("📋 資料庫資訊與平台識別")
                                .size(14.5)
                                .strong()
                                .color(STEAM_BLUE),
                        );
                        ui.add_space(6.0);
                        egui::Grid::new("overview_info_grid")
                            .num_columns(2)
                            .spacing(Vec2::new(18.0, 5.0))
                            .show(ui, |ui| {
                                ui.label(RichText::new("條目鍵值").color(TEXT_MUTED));
                                ui.label(RichText::new(&entry.meta_key).monospace().color(TEXT_MAIN));
                                ui.end_row();

                                ui.label(RichText::new("來源平台").color(TEXT_MUTED));
                                ui.label(RichText::new(&entry.source).color(TEXT_MAIN));
                                ui.end_row();

                                if !entry.rj.is_empty() {
                                    ui.label(RichText::new("DLsite 編號").color(TEXT_MUTED));
                                    ui.label(RichText::new(&entry.rj).color(STEAM_BLUE));
                                    ui.end_row();
                                }
                                if !entry.ra.is_empty() {
                                    ui.label(RichText::new("072Project 編號").color(TEXT_MUTED));
                                    ui.label(RichText::new(&entry.ra).color(STEAM_BLUE));
                                    ui.end_row();
                                }
                                if !entry.steam_id.is_empty() {
                                    ui.label(RichText::new("Steam AppID").color(TEXT_MUTED));
                                    ui.label(RichText::new(&entry.steam_id).color(STEAM_BLUE));
                                    ui.end_row();
                                }
                                if !entry.release_date.is_empty() {
                                    ui.label(RichText::new("上市日期").color(TEXT_MUTED));
                                    ui.label(RichText::new(&entry.release_date).color(TEXT_MAIN));
                                    ui.end_row();
                                }
                                if entry.last_played_ts > 0 {
                                    let dt_str = Local
                                        .timestamp_opt(entry.last_played_ts as i64, 0)
                                        .single()
                                        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                                        .unwrap_or_else(|| entry.last_played_ts.to_string());
                                    ui.label(RichText::new("最近遊玩").color(TEXT_MUTED));
                                    ui.label(RichText::new(dt_str).color(TEXT_MAIN));
                                    ui.end_row();
                                }
                            });

                        if let Some(ref pinfo) = entry.patch_info {
                            if !pinfo.patch_status.is_empty()
                                || !pinfo.patch_urls.is_empty()
                                || !pinfo.version_notes.is_empty()
                            {
                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(6.0);
                                let status_label = if pinfo.patch_status.is_empty() {
                                    "待判定"
                                } else {
                                    pinfo.patch_status.as_str()
                                };
                                let badge_color = match status_label {
                                    "不需補丁" => Color32::from_rgb(74, 222, 128),
                                    "官方補丁" => Color32::from_rgb(96, 165, 250),
                                    "社群補丁（未驗證）" => Color32::from_rgb(251, 191, 36),
                                    "需要補丁（無可靠來源）" => Color32::from_rgb(248, 113, 113),
                                    _ => TEXT_MUTED,
                                };
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new("☁ Patch 狀態：")
                                            .strong()
                                            .color(STEAM_BLUE),
                                    );
                                    ui.label(
                                        RichText::new(status_label)
                                            .strong()
                                            .color(badge_color),
                                    );
                                    for (u_idx, url) in pinfo.patch_urls.iter().enumerate() {
                                        let host =
                                            url_host(url).unwrap_or_else(|| "外部".to_string());
                                        let lbl = if pinfo.patch_urls.len() == 1 {
                                            format!("🔗 {host}")
                                        } else {
                                            format!("🔗 來源 {} ({host})", u_idx + 1)
                                        };
                                        if ui
                                            .small_button(lbl)
                                            .on_hover_text(format!("開啟外部連結：{url}"))
                                            .clicked()
                                        {
                                            self.status_toast = Self::open_external_url(url);
                                        }
                                    }
                                });
                                if !pinfo.version_notes.is_empty() {
                                    ui.add_space(4.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&pinfo.version_notes)
                                                .size(12.0)
                                                .color(TEXT_MUTED),
                                        )
                                        .wrap(),
                                    );
                                }
                            }
                        }
                    });

                ui.add_space(10.0);

                // Card 2: Local Install Binding & Path Management
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::same(14.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("📁 本機安裝狀態與路徑綁定")
                                .size(14.5)
                                .strong()
                                .color(STEAM_BLUE),
                        );
                        ui.add_space(6.0);
                        if caps.is_installed {
                            if let Some(game) = entry.installed.as_ref() {
                                ui.label(
                                    RichText::new(format!("安裝資料夾：{}", game.folder.display()))
                                        .size(12.5)
                                        .color(TEXT_MAIN),
                                );
                                let exe_disp = game
                                    .exe_path
                                    .as_ref()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_else(|| "（尚未偵測／未指定）".to_string());
                                ui.label(
                                    RichText::new(format!("啟動檔：{exe_disp}"))
                                        .size(12.5)
                                        .color(TEXT_MUTED),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "偵測引擎：{}｜存檔數量：{} 個",
                                        game.engine_label,
                                        game.save_files.len()
                                    ))
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                                );
                                ui.add_space(8.0);
                                ui.horizontal_wrapped(|ui| {
                                    if ui.button("📂 開啟資料夾").clicked() {
                                        self.open_game_folder_for_entry(&entry.meta_key);
                                    }
                                    if ui.button("📂 指定啟動檔...").clicked() {
                                        self.pick_exe_for_game(&entry.meta_key);
                                    }
                                    if ui.button("🔄 變更綁定資料夾...").clicked() {
                                        self.bind_install_folder_for_entry(&entry.meta_key);
                                    }
                                    match &can_unbind {
                                        Ok(_) => {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("🔓 解除綁定")
                                                            .color(Color32::WHITE),
                                                    )
                                                    .fill(Color32::from_rgb(180, 83, 9)),
                                                )
                                                .clicked()
                                            {
                                                if let Err(e) =
                                                    self.unbind_install_folder_for_entry(&entry.meta_key)
                                                {
                                                    self.status_toast = format!("⚠ {e}");
                                                }
                                            }
                                        }
                                        Err(reason) => {
                                            ui.add_enabled(false, egui::Button::new("🔒 解除綁定"))
                                                .on_disabled_hover_text(reason);
                                        }
                                    }
                                });
                            }
                        } else {
                            let broken_path = self
                                .metadata
                                .get(&entry.meta_key)
                                .map(|m| m.install_path.trim())
                                .filter(|s| !s.is_empty())
                                .map(ToOwned::to_owned);
                            if let Some(bp) = broken_path {
                                ui.label(
                                    RichText::new(format!(
                                        "⚠ 紀錄的安裝路徑目前已不存在於本機：{bp}"
                                    ))
                                    .size(12.5)
                                    .color(Color32::from_rgb(251, 191, 36)),
                                );
                            } else {
                                ui.label(
                                    RichText::new(
                                        "此遊戲目前未安裝於本機，點擊下方按鈕可將資料庫條目手動綁定到本地資料夾。",
                                    )
                                    .size(12.5)
                                    .color(TEXT_MUTED),
                                );
                            }
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("📁 綁定本地資料夾...")
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(ACCENT_BLUE),
                                    )
                                    .clicked()
                                {
                                    self.bind_install_folder_for_entry(&entry.meta_key);
                                }
                                if ui.button("✏ 手動輸入路徑 / 編輯資訊...").clicked() {
                                    self.open_meta_modal(entry.meta_key.clone());
                                }
                            });
                        }
                    });

                ui.add_space(10.0);

                // Card 3: Personal Rating, Collections & Notes (Inline Editor)
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::same(14.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("⭐ 個人評分、收藏分類與筆記")
                                .size(14.5)
                                .strong()
                                .color(STEAM_BLUE),
                        );
                        ui.add_space(6.0);

                        // Rating Selector
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("個人評分：").color(TEXT_MUTED));
                            let mut rating_changed = false;
                            if ui
                                .selectable_label(self.overview_rating_val.is_none(), "無評分")
                                .clicked()
                            {
                                self.overview_rating_val = None;
                                rating_changed = true;
                            }
                            for star in 1u8..=5u8 {
                                let active = self.overview_rating_val == Some(star);
                                let lbl = "★".repeat(star as usize);
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new(lbl).color(if active {
                                            Color32::WHITE
                                        } else {
                                            PLAYED_GOLD
                                        }))
                                        .fill(if active { PLAYED_GOLD } else { BG_CARD }),
                                    )
                                    .clicked()
                                {
                                    self.overview_rating_val = Some(star);
                                    rating_changed = true;
                                }
                            }
                            if rating_changed {
                                let cols = self.overview_collections_input.clone();
                                let rat = self.overview_rating_val;
                                let notes = self.overview_notes_input.clone();
                                let _ = self.save_overview_personal_fields(
                                    &entry.meta_key,
                                    &cols,
                                    rat,
                                    &notes,
                                );
                            }
                        });

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("收藏分類：").color(TEXT_MUTED));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.overview_collections_input)
                                    .hint_text("以逗號分隔，例如：精選, 待破關, 全CG")
                                    .desired_width(320.0),
                            );
                        });
                        if !self.cached_all_collections.is_empty() {
                            ui.add_space(4.0);
                            let all_cols = self.cached_all_collections.clone();
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new("快速切換：").size(11.5).color(TEXT_MUTED),
                                );
                                let cur_list = normalize_collections(
                                    self.overview_collections_input
                                        .split([',', '，', ';', '；'])
                                        .map(|s| s.to_string()),
                                );
                                for (cname, cnt) in all_cols {
                                    let has = cur_list.iter().any(|c| c.eq_ignore_ascii_case(&cname));
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(format!("{cname} ({cnt})"))
                                                    .size(11.5)
                                                    .color(if has {
                                                        Color32::WHITE
                                                    } else {
                                                        TEXT_MUTED
                                                    }),
                                            )
                                            .fill(if has { ACCENT_BLUE } else { BG_CARD })
                                            .rounding(Rounding::same(10.0)),
                                        )
                                        .clicked()
                                    {
                                        let mut next = cur_list.clone();
                                        if has {
                                            next.retain(|c| !c.eq_ignore_ascii_case(&cname));
                                        } else {
                                            next.push(cname);
                                        }
                                        self.overview_collections_input = next.join(", ");
                                    }
                                }
                            });
                        }

                        ui.add_space(6.0);
                        ui.label(RichText::new("個人筆記：").color(TEXT_MUTED));
                        ui.add(
                            egui::TextEdit::multiline(&mut self.overview_notes_input)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .hint_text("記錄攻略進度、補丁備忘或心得..."),
                        );
                        ui.add_space(6.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("💾 儲存分類／評分／筆記").color(Color32::WHITE),
                                )
                                .fill(ACCENT_BLUE),
                            )
                            .clicked()
                        {
                            let cols = self.overview_collections_input.clone();
                            let rat = self.overview_rating_val;
                            let notes = self.overview_notes_input.clone();
                            let _ = self.save_overview_personal_fields(
                                &entry.meta_key,
                                &cols,
                                rat,
                                &notes,
                            );
                        }
                    });

                ui.add_space(10.0);

                // Card 4: Tags & Pure Offline Local Tag Acquisition
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::same(14.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("🏷 標籤管理")
                                    .size(14.5)
                                    .strong()
                                    .color(STEAM_BLUE),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button("✏ 編輯標籤...").clicked() {
                                    self.open_tag_modal(entry.meta_key.clone());
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("🏷 取得標籤 (本地)")
                                                .color(Color32::WHITE),
                                        )
                                        .fill(Color32::from_rgb(13, 148, 136)),
                                    )
                                    .on_hover_text(
                                        "100% 離線從本地整理清單、game_metadata.json 與封面索引補全標籤",
                                    )
                                    .clicked()
                                {
                                    let _ = self.acquire_local_tags_for_entry(&entry.meta_key);
                                }
                            });
                        });
                        ui.add_space(6.0);
                        let mut remove_tag: Option<String> = None;
                        let regular: Vec<&String> = entry
                            .tags
                            .iter()
                            .filter(|t| !t.eq_ignore_ascii_case(PLAYED_TAG))
                            .collect();
                        if regular.is_empty() {
                            ui.label(
                                RichText::new("（尚無標籤，可點擊「🏷 取得標籤 (本地)」或「✏ 編輯標籤」）")
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                for tag in regular {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(format!("#{tag} ×"))
                                                    .size(11.5)
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(Color32::from_rgb(13, 148, 136))
                                            .rounding(Rounding::same(11.0)),
                                        )
                                        .on_hover_text("點擊移除此標籤")
                                        .clicked()
                                    {
                                        remove_tag = Some(tag.clone());
                                    }
                                }
                            });
                        }
                        if let Some(rm) = remove_tag {
                            if self.metadata_load_blocked {
                                self.status_toast =
                                    "❌ 啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定寫入"
                                        .to_string();
                            } else {
                                materialize_meta_from_entry(&mut self.metadata, entry);
                                let next: Vec<String> = entry
                                    .tags
                                    .iter()
                                    .filter(|t| !t.eq_ignore_ascii_case(&rm))
                                    .cloned()
                                    .collect();
                                match set_game_tags(&mut self.metadata, &entry.meta_key, next) {
                                    Ok(()) => {
                                        self.spawn_export_owned(false);
                                        self.rebuild_unified_library();
                                        self.status_toast = format!("已移除標籤 #{rm}");
                                    }
                                    Err(e) => {
                                        self.status_toast = format!("❌ 移除標籤失敗: {e}");
                                    }
                                }
                            }
                        }
                    });
            });
    }

    fn render_gallery_view(&mut self, ctx: &egui::Context) {
        self.ensure_gallery_cache();
        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG_DARK).inner_margin(Margin::same(14.0)))
            .show(ctx, |ui| {
                if self.cached_filtered_indices.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.35);
                        if self.is_scanning && self.unified_games.is_empty() {
                            ui.spinner();
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("正在背景掃描遊戲資料庫，請稍候...")
                                    .size(15.0)
                                    .color(TEXT_MUTED),
                            );
                        } else {
                            ui.label(
                                RichText::new("找不到符合條件的遊戲")
                                    .size(16.0)
                                    .color(TEXT_MUTED),
                            );
                            if self.has_active_filters() {
                                ui.add_space(8.0);
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("↺ 清除全部篩選").color(Color32::WHITE),
                                        )
                                        .fill(ACCENT_BLUE),
                                    )
                                    .clicked()
                                {
                                    self.clear_all_filters();
                                }
                            }
                        }
                    });
                    return;
                }

                let avail_w = (ui.available_width() - 18.0).max(300.0);
                let gap = 14.0;
                let cols = ((avail_w + gap) / (272.0 + gap)).floor().max(1.0) as usize;
                let card_w =
                    ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).clamp(210.0, 320.0);
                let card_h = card_w * (10.0 / 16.0);
                let total_rows = self.cached_filtered_indices.len().div_ceil(cols);

                let mut card_action: Option<SidebarAction> = None;

                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = gap;
                    ScrollArea::vertical()
                        .id_salt("gallery_cards_scroll")
                        .auto_shrink([false, false])
                        .show_rows(ui, card_h, total_rows, |ui, row_range| {
                            for row_idx in row_range {
                                ui.push_id(row_idx, |ui| {
                                    let start = row_idx * cols;
                                    let end =
                                        (start + cols).min(self.cached_filtered_indices.len());
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = gap;
                                        for pos in start..end {
                                            let idx = self.cached_filtered_indices[pos];
                                            let mkey = self.unified_games[idx].meta_key.clone();
                                            ui.push_id((pos, &mkey), |ui| {
                                                let (rect, resp) = ui.allocate_exact_size(
                                                    Vec2::new(card_w, card_h),
                                                    Sense::click(),
                                                );
                                                let resp = resp.on_hover_cursor(
                                                    egui::CursorIcon::PointingHand,
                                                );
                                                let tex = {
                                                    let e = &self.unified_games[idx];
                                                    let cpath = e.cover_path.clone();
                                                    self.get_or_load_cover(
                                                        ctx,
                                                        &mkey,
                                                        cpath.as_deref(),
                                                    )
                                                };
                                                let entry = &self.unified_games[idx];
                                                let caps = capabilities_for(entry);
                                                let is_played = Self::entry_has_played_tag(entry);
                                                let save_cnt = entry
                                                    .installed
                                                    .as_ref()
                                                    .map(|g| g.save_files.len())
                                                    .unwrap_or(0);
                                                let hovered = resp.hovered();
                                                let painter = ui.painter_at(rect);

                                                // Background card
                                                painter.rect_filled(
                                                    rect,
                                                    Rounding::same(8.0),
                                                    BG_CARD,
                                                );

                                                // Cover image
                                                if let Some(t) = &tex {
                                                    let uv =
                                                        aspect_cover_uv(t.size_vec2(), rect.size());
                                                    let tint = if !caps.is_installed {
                                                        Color32::from_rgb(168, 178, 194)
                                                    } else if is_played {
                                                        Color32::from_rgb(185, 192, 204)
                                                    } else {
                                                        Color32::WHITE
                                                    };
                                                    painter.image(t.id(), rect, uv, tint);
                                                } else {
                                                    let mut job = egui::text::LayoutJob::simple(
                                                        entry.display_name.clone(),
                                                        egui::FontId::proportional(13.5),
                                                        TEXT_MUTED,
                                                        card_w - 24.0,
                                                    );
                                                    job.wrap.max_rows = 2;
                                                    let galley = painter.layout_job(job);
                                                    let text_pos = egui::pos2(
                                                        rect.center().x - galley.size().x * 0.5,
                                                        rect.center().y
                                                            - galley.size().y * 0.5
                                                            - 12.0,
                                                    );
                                                    painter.galley(text_pos, galley, TEXT_MUTED);
                                                }

                                                // Bottom gradient scrim
                                                let scrim_rect = egui::Rect::from_min_max(
                                                    egui::pos2(rect.left(), rect.bottom() - 40.0),
                                                    rect.max,
                                                );
                                                painter.rect_filled(
                                                    scrim_rect,
                                                    Rounding {
                                                        nw: 0.0,
                                                        ne: 0.0,
                                                        sw: 8.0,
                                                        se: 8.0,
                                                    },
                                                    Color32::from_rgba_unmultiplied(
                                                        11, 15, 22, 220,
                                                    ),
                                                );

                                                let save_reserved =
                                                    if caps.is_installed && save_cnt > 0 {
                                                        let stxt = format!("💾 {save_cnt}");
                                                        let sgalley = painter.layout_no_wrap(
                                                            stxt,
                                                            egui::FontId::proportional(11.0),
                                                            STEAM_BLUE,
                                                        );
                                                        let sw = sgalley.size().x;
                                                        let spos = egui::pos2(
                                                            rect.right() - sw - 10.0,
                                                            scrim_rect.center().y
                                                                - sgalley.size().y * 0.5,
                                                        );
                                                        painter.galley(spos, sgalley, STEAM_BLUE);
                                                        sw + 16.0
                                                    } else {
                                                        0.0
                                                    };

                                                let title_max_w =
                                                    (card_w - 20.0 - save_reserved).max(80.0);
                                                let mut title_job =
                                                    egui::text::LayoutJob::simple_singleline(
                                                        entry.display_name.clone(),
                                                        egui::FontId::proportional(13.0),
                                                        TEXT_MAIN,
                                                    );
                                                title_job.wrap.max_width = title_max_w;
                                                title_job.wrap.max_rows = 1;
                                                title_job.wrap.break_anywhere = true;
                                                let title_galley = painter.layout_job(title_job);
                                                painter.galley(
                                                    egui::pos2(
                                                        rect.left() + 10.0,
                                                        scrim_rect.center().y
                                                            - title_galley.size().y * 0.5,
                                                    ),
                                                    title_galley,
                                                    TEXT_MAIN,
                                                );

                                                // Top-right badge: engine+F10 when installed, source when uninstalled
                                                let (badge_text, badge_bg) =
                                                    if let Some(inst) = entry.installed.as_ref() {
                                                        let short_eng =
                                                            short_engine_label(&inst.engine);
                                                        if inst.hook_installed {
                                                            (
                                                                format!("{short_eng} • F10"),
                                                                Color32::from_rgba_unmultiplied(
                                                                    22, 163, 74, 225,
                                                                ),
                                                            )
                                                        } else {
                                                            (
                                                                short_eng.to_string(),
                                                                Color32::from_rgba_unmultiplied(
                                                                    15, 23, 42, 210,
                                                                ),
                                                            )
                                                        }
                                                    } else {
                                                        (
                                                            format!("○ 未安裝 • {}", entry.source),
                                                            Color32::from_rgba_unmultiplied(
                                                                30, 41, 59, 225,
                                                            ),
                                                        )
                                                    };
                                                let badge_galley = painter.layout_no_wrap(
                                                    badge_text,
                                                    egui::FontId::proportional(10.5),
                                                    Color32::WHITE,
                                                );
                                                let badge_w = badge_galley.size().x + 12.0;
                                                let badge_rect = egui::Rect::from_min_size(
                                                    egui::pos2(
                                                        rect.right() - badge_w - 8.0,
                                                        rect.top() + 8.0,
                                                    ),
                                                    Vec2::new(badge_w, 19.0),
                                                );
                                                painter.rect_filled(
                                                    badge_rect,
                                                    Rounding::same(4.0),
                                                    badge_bg,
                                                );
                                                painter.galley(
                                                    egui::pos2(
                                                        badge_rect.center().x
                                                            - badge_galley.size().x * 0.5,
                                                        badge_rect.center().y
                                                            - badge_galley.size().y * 0.5,
                                                    ),
                                                    badge_galley,
                                                    Color32::WHITE,
                                                );

                                                // Top-left badge: Played gold or Installed green pill
                                                if is_played {
                                                    let pgalley = painter.layout_no_wrap(
                                                        "★ 已遊玩".to_string(),
                                                        egui::FontId::proportional(10.5),
                                                        Color32::WHITE,
                                                    );
                                                    let pw = pgalley.size().x + 12.0;
                                                    let prect = egui::Rect::from_min_size(
                                                        egui::pos2(
                                                            rect.left() + 8.0,
                                                            rect.top() + 8.0,
                                                        ),
                                                        Vec2::new(pw, 19.0),
                                                    );
                                                    painter.rect_filled(
                                                        prect,
                                                        Rounding::same(5.0),
                                                        Color32::from_rgba_unmultiplied(
                                                            217, 119, 6, 240,
                                                        ),
                                                    );
                                                    painter.rect_stroke(
                                                        prect,
                                                        Rounding::same(5.0),
                                                        Stroke::new(
                                                            1.0,
                                                            Color32::from_rgb(253, 224, 71),
                                                        ),
                                                    );
                                                    painter.galley(
                                                        egui::pos2(
                                                            prect.center().x
                                                                - pgalley.size().x * 0.5,
                                                            prect.center().y
                                                                - pgalley.size().y * 0.5,
                                                        ),
                                                        pgalley,
                                                        Color32::WHITE,
                                                    );
                                                } else if caps.is_installed {
                                                    let igalley = painter.layout_no_wrap(
                                                        "● 已安裝".to_string(),
                                                        egui::FontId::proportional(10.0),
                                                        Color32::from_rgb(134, 239, 172),
                                                    );
                                                    let iw = igalley.size().x + 10.0;
                                                    let irect = egui::Rect::from_min_size(
                                                        egui::pos2(
                                                            rect.left() + 8.0,
                                                            rect.top() + 8.0,
                                                        ),
                                                        Vec2::new(iw, 18.0),
                                                    );
                                                    painter.rect_filled(
                                                        irect,
                                                        Rounding::same(4.0),
                                                        Color32::from_rgba_unmultiplied(
                                                            20, 83, 45, 220,
                                                        ),
                                                    );
                                                    painter.galley(
                                                        egui::pos2(
                                                            irect.center().x
                                                                - igalley.size().x * 0.5,
                                                            irect.center().y
                                                                - igalley.size().y * 0.5,
                                                        ),
                                                        igalley,
                                                        Color32::from_rgb(134, 239, 172),
                                                    );
                                                }

                                                // Tag pills above bottom scrim
                                                let regular_tags: Vec<&String> = entry
                                                    .tags
                                                    .iter()
                                                    .filter(|t| !t.eq_ignore_ascii_case(PLAYED_TAG))
                                                    .take(3)
                                                    .collect();
                                                if !regular_tags.is_empty() {
                                                    let mut tx = rect.left() + 8.0;
                                                    let ty = rect.bottom() - 62.0;
                                                    for tag in regular_tags {
                                                        let pill_txt =
                                                            format!("#{}", truncate_chars(tag, 8));
                                                        let tgalley = painter.layout_no_wrap(
                                                            pill_txt,
                                                            egui::FontId::proportional(10.0),
                                                            Color32::WHITE,
                                                        );
                                                        let pw = tgalley.size().x + 10.0;
                                                        if tx + pw > rect.right() - 8.0 {
                                                            break;
                                                        }
                                                        let prect = egui::Rect::from_min_size(
                                                            egui::pos2(tx, ty),
                                                            Vec2::new(pw, 17.0),
                                                        );
                                                        painter.rect_filled(
                                                            prect,
                                                            Rounding::same(8.0),
                                                            Color32::from_rgba_unmultiplied(
                                                                15, 23, 42, 215,
                                                            ),
                                                        );
                                                        painter.rect_stroke(
                                                            prect,
                                                            Rounding::same(8.0),
                                                            Stroke::new(
                                                                0.8,
                                                                Color32::from_rgba_unmultiplied(
                                                                    102, 192, 244, 150,
                                                                ),
                                                            ),
                                                        );
                                                        painter.galley(
                                                            egui::pos2(
                                                                prect.center().x
                                                                    - tgalley.size().x * 0.5,
                                                                prect.center().y
                                                                    - tgalley.size().y * 0.5,
                                                            ),
                                                            tgalley,
                                                            Color32::WHITE,
                                                        );
                                                        tx += pw + 4.0;
                                                    }
                                                }

                                                // Border stroke
                                                let stroke = if hovered {
                                                    Stroke::new(2.5, STEAM_BLUE)
                                                } else if is_played {
                                                    Stroke::new(2.0, PLAYED_GOLD)
                                                } else if caps.is_installed {
                                                    Stroke::new(1.0, Color32::from_rgb(48, 60, 77))
                                                } else {
                                                    Stroke::new(1.0, Color32::from_rgb(38, 46, 58))
                                                };
                                                painter.rect_stroke(
                                                    rect,
                                                    Rounding::same(8.0),
                                                    stroke,
                                                );

                                                let resp = resp.on_hover_ui(|ui| {
                                                    ui.label(
                                                        RichText::new(&entry.display_name)
                                                            .strong()
                                                            .color(Color32::WHITE),
                                                    );
                                                    let st_lbl = if caps.is_installed {
                                                        format!(
                                                            "已安裝｜{}｜存檔 {save_cnt}",
                                                            entry
                                                                .installed
                                                                .as_ref()
                                                                .map(|g| g.engine_label.as_str())
                                                                .unwrap_or("")
                                                        )
                                                    } else {
                                                        format!(
                                                            "未安裝（資料庫條目）｜{}",
                                                            entry.source
                                                        )
                                                    };
                                                    ui.label(
                                                        RichText::new(st_lbl)
                                                            .size(11.5)
                                                            .color(STEAM_BLUE),
                                                    );
                                                    if !entry.tags.is_empty() {
                                                        ui.label(
                                                            RichText::new(
                                                                entry
                                                                    .tags
                                                                    .iter()
                                                                    .take(8)
                                                                    .map(|t| format!("#{t}"))
                                                                    .collect::<Vec<_>>()
                                                                    .join(" "),
                                                            )
                                                            .size(11.0)
                                                            .color(TEXT_MUTED),
                                                        );
                                                    }
                                                    ui.label(
                                                        RichText::new(if caps.is_installed {
                                                            "左鍵開啟詳情｜右鍵更多操作"
                                                        } else {
                                                            "左鍵檢視資料庫資訊｜右鍵綁定／編輯"
                                                        })
                                                        .size(10.5)
                                                        .color(DISABLED_TEXT),
                                                    );
                                                });

                                                if resp.clicked() {
                                                    card_action = Some(if caps.is_installed {
                                                        SidebarAction::OpenCheat(
                                                            entry.meta_key.clone(),
                                                        )
                                                    } else {
                                                        SidebarAction::SwitchGame(
                                                            entry.meta_key.clone(),
                                                        )
                                                    });
                                                }
                                                resp.context_menu(|ui| {
                                                    let can_unbind =
                                                        self.can_unbind_entry(entry).is_ok();
                                                    Self::render_context_menu_for_entry(
                                                        ui,
                                                        entry,
                                                        can_unbind,
                                                        &mut card_action,
                                                    );
                                                });
                                            });
                                        }
                                    });
                                });
                            }
                        });
                });

                if let Some(act) = card_action {
                    self.apply_sidebar_action(ctx, act);
                }
            });
    }

    fn render_live_hook_tab(&mut self, ui: &mut egui::Ui, meta_key: &str, game: &GameEntry) {
        if let Some(uentry) = self.find_unified_entry(meta_key) {
            if let Err(e) = guard_action(uentry, GameAction::LiveHookCheat) {
                ui.label(RichText::new(format!("🔒 {e}")).color(DISABLED_TEXT));
                return;
            }
        }
        let supported = game.hook_supported;
        let target_norm = normalize_path_key(&game.folder);

        ScrollArea::vertical().show(ui, |ui| {
            Frame::none()
                .fill(if supported { BG_PANEL } else { DISABLED_BG })
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::same(14.0))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("🎮 遊戲內即時外掛安裝與管理")
                            .size(15.0)
                            .strong()
                            .color(if supported { STEAM_BLUE } else { DISABLED_TEXT }),
                    );
                    ui.add_space(6.0);
                    let hook_txt = if game.hook_installed {
                        "✅ 遊戲內外掛狀態：已安裝 (遊戲中按 F10 或滑鼠移到右上角呼出)"
                    } else if supported {
                        "⚪ 遊戲內外掛狀態：尚未安裝"
                    } else {
                        "🔒 此引擎不支援腳本注入外掛，相關控制已停用。請切換至「💾 存檔修改器」或「🧠 即時記憶體掃描與鎖定器」。"
                    };
                    ui.label(RichText::new(hook_txt).color(if supported {
                        TEXT_MAIN
                    } else {
                        DISABLED_TEXT
                    }));
                    ui.add_space(10.0);
                    ui.add_enabled_ui(supported, |ui| {
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("💉 安裝 / 更新遊戲內修改器外掛")
                                            .color(Color32::WHITE),
                                    )
                                    .fill(if supported { ACCENT_BLUE } else { DISABLED_BG }),
                                )
                                .clicked()
                            {
                                match install_live_hook(&game.folder, &game.name) {
                                    Ok((ok, msg)) => {
                                        self.status_toast = msg;
                                        if ok {
                                            let installed_now = is_live_hook_installed(&game.folder);
                                            for g in &mut self.installed_games {
                                                if normalize_path_key(&g.folder) == target_norm {
                                                    g.hook_installed = installed_now;
                                                }
                                            }
                                            self.live_bridge_dir =
                                                resolve_bridge_dir(&game.folder, &game.engine);
                                            self.last_live_poll =
                                                Instant::now() - Duration::from_secs(5);
                                            self.persist_library_cache_async();
                                            self.rebuild_unified_library();
                                        }
                                    }
                                    Err(e) => {
                                        self.status_toast = format!("❌ 安裝失敗: {e}");
                                    }
                                }
                            }
                            if ui
                                .add_enabled(
                                    game.hook_installed,
                                    egui::Button::new("🗑 移除外掛並還原"),
                                )
                                .clicked()
                            {
                                match uninstall_live_hook(&game.folder) {
                                    Ok((_, msg)) => {
                                        self.status_toast = msg;
                                        let installed_now = is_live_hook_installed(&game.folder);
                                        for g in &mut self.installed_games {
                                            if normalize_path_key(&g.folder) == target_norm {
                                                g.hook_installed = installed_now;
                                            }
                                        }
                                        self.live_bridge_dir =
                                            resolve_bridge_dir(&game.folder, &game.engine);
                                        self.live_state = None;
                                        self.persist_library_cache_async();
                                        self.rebuild_unified_library();
                                    }
                                    Err(e) => {
                                        self.status_toast = format!("❌ 移除失敗: {e}");
                                    }
                                }
                            }
                        });
                    });
                });

            ui.add_space(14.0);
            Frame::none()
                .fill(if supported { BG_PANEL } else { DISABLED_BG })
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::same(14.0))
                .show(ui, |ui| {
                    ui.add_enabled_ui(supported, |ui| {
                        ui.label(
                            RichText::new("📡 即時遠端橋接遙控 (遊戲執行中即時生效)")
                                .size(15.0)
                                .strong()
                                .color(if supported { STEAM_BLUE } else { DISABLED_TEXT }),
                        );
                        ui.add_space(6.0);
                        if !supported {
                            ui.label(
                                RichText::new("🔒 此遊戲引擎無法使用遠端腳本橋接")
                                    .color(DISABLED_TEXT),
                            );
                        } else {
                            match &self.live_state {
                                Some(st) if st.connected => {
                                    ui.label(
                                        RichText::new(format!(
                                            "🟢 遊戲已連線 ({:.1}s 前回報) | {}",
                                            st.age_sec, st.raw_summary
                                        ))
                                        .color(Color32::from_rgb(74, 222, 128)),
                                    );
                                }
                                Some(st) if st.pending => {
                                    ui.label(
                                        RichText::new("🟡 指令已送出，等待遊戲讀取...")
                                            .color(Color32::from_rgb(250, 204, 21)),
                                    );
                                }
                                _ => {
                                    ui.label(
                                        RichText::new(
                                            "⚪ 等待遊戲啟動並連線 (請先安裝外掛並啟動遊戲)",
                                        )
                                        .color(TEXT_MUTED),
                                    );
                                }
                            }
                        }

                        ui.add_space(10.0);
                        if game.engine == "Unity_Mono" {
                            ui.label(
                                RichText::new(
                                    "Unity Mono 外掛透過 BepInEx 5 + 輕量檔案橋接控制（每 0.5 秒同步，不增加背景 CPU/RAM 負擔）",
                                )
                                .size(12.0)
                                .color(TEXT_MUTED),
                            );
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.label("⏩ Unity 遊戲倍速 (Time.timeScale)：");
                                for spd in [0.5_f64, 1.0, 2.0, 3.0, 5.0] {
                                    if ui.button(format!("{spd}x")).clicked() {
                                        self.dispatch_live_cmd(
                                            game,
                                            json!({"action": "set_speed", "value": spd}),
                                            format!("已送出 Unity 遊戲倍速 = {spd}x"),
                                        );
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                if ui.button("💾 立即寫入 PlayerPrefs").clicked() {
                                    self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "save_prefs"}),
                                        "已送出 PlayerPrefs.Save() 指令".to_string(),
                                    );
                                }
                                if ui.button("🪟 切換遊戲內面板 (F10)").clicked() {
                                    self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "toggle_ui"}),
                                        "已送出切換遊戲內面板指令".to_string(),
                                    );
                                }
                            });
                        } else {
                        ui.separator();
                        ui.add_space(6.0);
                        ui.label(RichText::new("💰 資源與道具").size(12.5).strong().color(STEAM_BLUE));
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label("設定金錢：");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.live_gold_input)
                                    .desired_width(120.0),
                            );
                            if ui.button("💰 立即套用金錢").clicked() {
                                if let Ok(val) = self.live_gold_input.trim().parse::<i64>() {
                                    self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "set_gold", "value": val}),
                                        format!("已送出設定金錢 = {val} 指令"),
                                    );
                                } else {
                                    self.status_toast = "⚠ 金錢數值需為整數".to_string();
                                }
                            }
                            if ui.button("🎒 全道具 x99").clicked() {
                                self.dispatch_live_cmd(
                                    game,
                                    json!({"action": "all_items", "value": 99}),
                                    "已送出全道具 x99 指令".to_string(),
                                );
                            }
                        });

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);
                        ui.label(RichText::new("⭐ 倍率與倍速").size(12.5).strong().color(STEAM_BLUE));
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label("經驗值倍率：");
                            for m in [1, 2, 5, 10, 50] {
                                if ui.button(format!("{m}x")).clicked() {
                                    self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "set_exp_mult", "value": m}),
                                        format!("已送出經驗倍率 = {m}x"),
                                    );
                                }
                            }
                        });

                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label("金錢倍率：");
                            for m in [1, 2, 5, 10, 50] {
                                if ui.button(format!("{m}x")).clicked() {
                                    self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "set_gold_mult", "value": m}),
                                        format!("已送出金錢倍率 = {m}x"),
                                    );
                                }
                            }
                        });

                        if matches!(game.engine.as_str(), "RMMZ" | "RMMV") {
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label("遊戲倍速 (NW.js)：");
                                for spd in [1, 2, 3, 5] {
                                    if ui.button(format!("{spd}x")).clicked() {
                                        self.dispatch_live_cmd(
                                            game,
                                            json!({"action": "set_speed", "value": spd}),
                                            format!("已送出遊戲倍速 = {spd}x"),
                                        );
                                    }
                                }
                            });
                        }

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);
                        ui.label(RichText::new("🛡 狀態開關").size(12.5).strong().color(STEAM_BLUE));
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .checkbox(&mut self.live_god_mode, "🛡 無敵模式 (God Mode)")
                                .changed()
                            {
                                let next = self.live_god_mode;
                                if !self.dispatch_live_cmd(
                                    game,
                                    json!({"action": "god_mode", "value": next}),
                                    format!("已切換無敵模式: {}", if next { "開" } else { "關" }),
                                ) {
                                    self.live_god_mode = !next;
                                }
                            }
                            if ui
                                .checkbox(&mut self.live_no_clip, "👻 穿牆模式 (No-Clip)")
                                .changed()
                            {
                                let next = self.live_no_clip;
                                if !self.dispatch_live_cmd(
                                    game,
                                    json!({"action": "no_clip", "value": next}),
                                    format!("已切換穿牆模式: {}", if next { "開" } else { "關" }),
                                ) {
                                    self.live_no_clip = !next;
                                }
                            }
                            if ui
                                .checkbox(&mut self.live_no_encounter, "🚫 關閉遇敵")
                                .changed()
                            {
                                let next = self.live_no_encounter;
                                if !self.dispatch_live_cmd(
                                    game,
                                    json!({"action": "no_encounter", "value": next}),
                                    format!("已切換關閉遇敵: {}", if next { "開" } else { "關" }),
                                ) {
                                    self.live_no_encounter = !next;
                                }
                            }
                            if ui.button("❤ 全隊滿血滿魔").clicked() {
                                self.dispatch_live_cmd(
                                    game,
                                    json!({"action": "heal_all"}),
                                    "已送出全隊滿血滿魔指令".to_string(),
                                );
                            }
                        });

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);
                        ui.label(RichText::new("🔧 進階變數 / 開關").size(12.5).strong().color(STEAM_BLUE));
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label("變數 #");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.live_var_id_input)
                                    .desired_width(54.0),
                            );
                            ui.label("值:");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.live_var_val_input)
                                    .desired_width(72.0),
                            );
                            if ui.button("送出變數").clicked() {
                                if let (Ok(vid), Ok(vval)) = (
                                    self.live_var_id_input.trim().parse::<i64>(),
                                    self.live_var_val_input.trim().parse::<i64>(),
                                ) {
                                    self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "set_var", "id": vid, "value": vval}),
                                        format!("已送出即時修改變數 #{vid} = {vval}"),
                                    );
                                } else {
                                    self.status_toast = "⚠ 變數 ID 與數值需為整數".to_string();
                                }
                            }
                            ui.separator();
                            ui.label("開關 #");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.live_sw_id_input)
                                    .desired_width(54.0),
                            );
                            ui.checkbox(&mut self.live_sw_val, "ON");
                            if ui.button("送出開關").clicked() {
                                if let Ok(sid) = self.live_sw_id_input.trim().parse::<i64>() {
                                    let sw_val = self.live_sw_val;
                                    self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "set_switch", "id": sid, "value": sw_val}),
                                        format!(
                                            "已送出即時切換開關 #{sid} -> {}",
                                            if sw_val { "ON" } else { "OFF" }
                                        ),
                                    );
                                } else {
                                    self.status_toast = "⚠ 開關 ID 需為整數".to_string();
                                }
                            }
                        });
                        }
                    });
                });
        });
    }

    fn dispatch_live_cmd(
        &mut self,
        game: &GameEntry,
        cmd: serde_json::Value,
        ok_msg: String,
    ) -> bool {
        if let Some(sel_key) = self.selected_meta_key.as_deref() {
            if let Some(uentry) = self.find_unified_entry(sel_key) {
                if let Err(e) = guard_action(uentry, GameAction::LiveHookCheat) {
                    self.status_toast = format!("🔒 {e}");
                    return false;
                }
            }
        }
        if !game.folder.is_dir() {
            self.status_toast = "🔒 找不到遊戲安裝資料夾".to_string();
            return false;
        }
        match send_live_command(&game.folder, &game.engine, &cmd) {
            Ok(true) => {
                self.status_toast = ok_msg;
                true
            }
            Ok(false) => {
                self.status_toast = "⚠ 此遊戲引擎不支援遠端指令或尚未找到橋接目錄".to_string();
                false
            }
            Err(e) => {
                self.status_toast = format!("❌ 傳送即時指令失敗: {e}");
                false
            }
        }
    }

    fn save_current_save_editor(&mut self) -> Result<(), String> {
        let res = match self.save_editor.as_mut() {
            Some(ActiveSaveEditor::RmmvMz(e)) => e.save(),
            Some(ActiveSaveEditor::Rgss(e)) => e.save(),
            Some(ActiveSaveEditor::Tyrano(e)) => e.save(),
            Some(ActiveSaveEditor::Sol(e)) => e.save(),
            Some(ActiveSaveEditor::Es3(e)) => e.save(),
            Some(ActiveSaveEditor::UnityPrefs(e)) => e.save(),
            Some(ActiveSaveEditor::Unreal(e)) => e.save(),
            Some(ActiveSaveEditor::GodotText(e)) => e.save(),
            None => return Err("目前未載入任何存檔".to_string()),
        };
        match res {
            Ok(p) => {
                self.save_dirty = false;
                self.backup_history_cache = None;
                self.status_toast = format!("✅ 已備份並儲存: {}", p.display());
                Ok(())
            }
            Err(e) => {
                let msg = format!("❌ 儲存失敗: {e}");
                self.status_toast = msg.clone();
                Err(msg)
            }
        }
    }

    fn reload_current_save(&mut self) {
        let Some(sel_key) = self.selected_meta_key.clone() else {
            return;
        };
        let Some(uentry) = self.find_unified_entry(&sel_key).cloned() else {
            return;
        };
        if let Err(e) = guard_action(&uentry, GameAction::SaveManager) {
            self.status_toast = format!("🔒 {e}");
            return;
        }
        let Some((folder, engine, data_dir, gname)) = uentry.installed.as_ref().map(|g| {
            (
                g.folder.clone(),
                g.engine.clone(),
                g.data_dir.clone(),
                g.name.clone(),
            )
        }) else {
            return;
        };
        if matches!(self.save_editor, Some(ActiveSaveEditor::UnityPrefs(_))) {
            match UnityPlayerPrefsEditor::open_for_game(&folder, &gname) {
                Ok(ed) => {
                    let cnt = ed.entries.len();
                    let subkey = ed.reg_subkey.clone();
                    self.save_dirty = false;
                    self.edit_kv_key = None;
                    self.save_editor = Some(ActiveSaveEditor::UnityPrefs(ed));
                    self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
                    self.status_toast =
                        format!("🔄 已重新載入 PlayerPrefs (HKCU\\{subkey}，共 {cnt} 個鍵值)");
                }
                Err(e) => {
                    self.status_toast = format!("⚠ 重新載入 PlayerPrefs 失敗: {e}");
                }
            }
            return;
        }
        let cur_open_path = self.save_editor_path();
        let refreshed = detect_single_game(&folder);
        let new_files = refreshed.save_files;
        let new_save_dir = refreshed.save_dir;
        let new_latest_ts = refreshed.latest_save_ts;
        let folder_norm = normalize_path_key(&folder);
        for g in &mut self.installed_games {
            if normalize_path_key(&g.folder) == folder_norm {
                g.save_files = new_files.clone();
                g.save_dir = new_save_dir.clone();
                g.latest_save_ts = new_latest_ts;
            }
        }
        self.persist_library_cache_async();
        self.rebuild_unified_library();

        let target_path = if let Some(p) = cur_open_path.filter(|p| p.exists()) {
            if let Some(pos) = new_files.iter().position(|f| f == &p) {
                self.selected_save_idx = pos;
            }
            Some(p)
        } else if !new_files.is_empty() {
            if self.selected_save_idx >= new_files.len() {
                self.selected_save_idx = 0;
            }
            Some(new_files[self.selected_save_idx].clone())
        } else {
            self.selected_save_idx = 0;
            None
        };

        if let Some(p) = target_path {
            self.load_save_file(&p, &engine, data_dir.as_deref(), &folder, &gname);
            self.status_toast = format!(
                "🔄 已重新載入存檔：{}（共偵測到 {} 個存檔）",
                p.file_name().and_then(|s| s.to_str()).unwrap_or("save"),
                new_files.len()
            );
        } else {
            self.save_editor = None;
            self.save_dirty = false;
            self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
            self.backup_history_cache = None;
            self.status_toast = "⚠ 重新掃描後仍未偵測到任何存檔檔案".to_string();
        }
    }

    fn execute_pending_dirty_action(&mut self, action: PendingDirtyAction) {
        match action {
            PendingDirtyAction::SelectGame {
                meta_key,
                prefer_cheat_tab,
            } => {
                self.teardown_active_game_session();
                self.apply_selected_entry(&meta_key, prefer_cheat_tab);
            }
            PendingDirtyAction::SelectSave(i) => {
                if let Some((uentry, p, engine, data_dir, folder, gname)) = self
                    .selected_meta_key
                    .as_deref()
                    .and_then(|k| self.find_unified_entry(k))
                    .and_then(|u| {
                        u.installed.as_ref().and_then(|g| {
                            g.save_files.get(i).map(|p| {
                                (
                                    u.clone(),
                                    p.clone(),
                                    g.engine.clone(),
                                    g.data_dir.clone(),
                                    g.folder.clone(),
                                    g.name.clone(),
                                )
                            })
                        })
                    })
                {
                    if let Err(e) = guard_action(&uentry, GameAction::SaveManager) {
                        self.status_toast = format!("🔒 {e}");
                        return;
                    }
                    self.selected_save_idx = i;
                    self.load_save_file(&p, &engine, data_dir.as_deref(), &folder, &gname);
                }
            }
            PendingDirtyAction::ManualOpenSave(path) => {
                if let Some((uentry, engine, data_dir, folder, gname)) = self
                    .selected_meta_key
                    .as_deref()
                    .and_then(|k| self.find_unified_entry(k))
                    .and_then(|u| {
                        u.installed.as_ref().map(|g| {
                            (
                                u.clone(),
                                g.engine.clone(),
                                g.data_dir.clone(),
                                g.folder.clone(),
                                g.name.clone(),
                            )
                        })
                    })
                {
                    if let Err(e) = guard_action(&uentry, GameAction::SaveManager) {
                        self.status_toast = format!("🔒 {e}");
                        return;
                    }
                    self.load_save_file(&path, &engine, data_dir.as_deref(), &folder, &gname);
                }
            }
            PendingDirtyAction::ReloadSave => {
                self.reload_current_save();
            }
            PendingDirtyAction::RestoreOriginal => {
                if let Some(ActiveSaveEditor::UnityPrefs(e)) = self.save_editor.as_mut() {
                    match e.restore_original() {
                        Ok(n) => {
                            self.save_dirty = false;
                            self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
                            self.status_toast =
                                format!("♻ 已還原 {n} 項原始 PlayerPrefs 登錄檔鍵值！");
                        }
                        Err(err) => {
                            self.status_toast = format!("⚠ 還原 PlayerPrefs 失敗: {err}");
                        }
                    }
                    return;
                }
                if let (Some(save_path), Some((uentry, engine, data_dir, folder, gname))) = (
                    self.save_editor_path(),
                    self.selected_meta_key
                        .as_deref()
                        .and_then(|k| self.find_unified_entry(k))
                        .and_then(|u| {
                            u.installed.as_ref().map(|g| {
                                (
                                    u.clone(),
                                    g.engine.clone(),
                                    g.data_dir.clone(),
                                    g.folder.clone(),
                                    g.name.clone(),
                                )
                            })
                        }),
                ) {
                    if let Err(e) = guard_action(&uentry, GameAction::SaveManager) {
                        self.status_toast = format!("🔒 {e}");
                        return;
                    }
                    if restore_original_backup(&save_path) {
                        self.load_save_file(
                            &save_path,
                            &engine,
                            data_dir.as_deref(),
                            &folder,
                            &gname,
                        );
                        self.status_toast = "♻ 已還原至首次修改前的原始存檔！".to_string();
                    } else {
                        self.status_toast = "⚠ 找不到此存檔的原始備份".to_string();
                    }
                }
            }
            PendingDirtyAction::RestoreBackup(bak_p) => {
                if let (Some(save_path), Some((uentry, engine, data_dir, folder, gname))) = (
                    self.save_editor_path(),
                    self.selected_meta_key
                        .as_deref()
                        .and_then(|k| self.find_unified_entry(k))
                        .and_then(|u| {
                            u.installed.as_ref().map(|g| {
                                (
                                    u.clone(),
                                    g.engine.clone(),
                                    g.data_dir.clone(),
                                    g.folder.clone(),
                                    g.name.clone(),
                                )
                            })
                        }),
                ) {
                    if let Err(e) = guard_action(&uentry, GameAction::SaveManager) {
                        self.status_toast = format!("🔒 {e}");
                        return;
                    }
                    match restore_backup_file(&bak_p, &save_path) {
                        Ok(()) => {
                            self.load_save_file(
                                &save_path,
                                &engine,
                                data_dir.as_deref(),
                                &folder,
                                &gname,
                            );
                            self.status_toast = format!(
                                "♻ 已從備份還原：{}",
                                bak_p
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("backup")
                            );
                        }
                        Err(e) => self.status_toast = format!("❌ 還原備份失敗: {e}"),
                    }
                }
            }
            PendingDirtyAction::OpenUnityPrefs => {
                if let Some((uentry, folder, gname)) = self
                    .selected_meta_key
                    .as_deref()
                    .and_then(|k| self.find_unified_entry(k))
                    .and_then(|u| {
                        u.installed
                            .as_ref()
                            .map(|g| (u.clone(), g.folder.clone(), g.name.clone()))
                    })
                {
                    if let Err(e) = guard_action(&uentry, GameAction::SaveManager) {
                        self.status_toast = format!("🔒 {e}");
                        return;
                    }
                    match UnityPlayerPrefsEditor::open_for_game(&folder, &gname) {
                        Ok(ed) => {
                            let cnt = ed.entries.len();
                            let subkey = ed.reg_subkey.clone();
                            self.save_dirty = false;
                            self.backup_history_cache = None;
                            self.edit_kv_key = None;
                            self.save_editor = Some(ActiveSaveEditor::UnityPrefs(ed));
                            self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
                            self.status_toast =
                                format!("✅ 已載入 PlayerPrefs (HKCU\\{subkey}，共 {cnt} 個鍵值)");
                        }
                        Err(e) => {
                            self.status_toast = format!("⚠ {e}");
                        }
                    }
                }
            }
        }
    }

    fn save_editor_path(&self) -> Option<PathBuf> {
        match self.save_editor.as_ref()? {
            ActiveSaveEditor::RmmvMz(e) => Some(e.save_path.clone()),
            ActiveSaveEditor::Rgss(e) => Some(e.save_path.clone()),
            ActiveSaveEditor::Tyrano(e) => Some(e.save_path.clone()),
            ActiveSaveEditor::Sol(e) => Some(e.sol_path.clone()),
            ActiveSaveEditor::Es3(e) => Some(e.save_path.clone()),
            ActiveSaveEditor::UnityPrefs(_) => None,
            ActiveSaveEditor::Unreal(e) => Some(e.save_path.clone()),
            ActiveSaveEditor::GodotText(e) => Some(e.save_path.clone()),
        }
    }

    fn apply_kv_update(&mut self, key: &str, val: &str) -> bool {
        let ok = match self.save_editor.as_mut() {
            Some(ActiveSaveEditor::Sol(e)) => {
                e.set_scalar(key, val);
                true
            }
            Some(ActiveSaveEditor::Tyrano(e)) => {
                e.set_entry(key, val);
                true
            }
            Some(ActiveSaveEditor::Es3(e)) => e.set_entry(key, val),
            Some(ActiveSaveEditor::UnityPrefs(e)) => e.set_entry(key, val),
            Some(ActiveSaveEditor::Unreal(e)) => e.set_entry(key, val),
            Some(ActiveSaveEditor::GodotText(e)) => e.set_entry(key, val),
            _ => false,
        };
        if ok {
            self.mark_save_mutated();
        }
        ok
    }

    fn kv_display_key(&self, raw_key: &str) -> String {
        match self.save_editor.as_ref() {
            Some(ActiveSaveEditor::UnityPrefs(e)) => e.display_key_for(raw_key).to_string(),
            _ => raw_key.to_string(),
        }
    }

    fn refresh_processes_and_auto_select(&mut self, game: Option<&GameEntry>) {
        self.processes = list_running_processes(false);
        self.selected_proc_idx = 0;
        let Some(g) = game else {
            return;
        };
        let exe_stem = g
            .exe_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase());
        if let Some(target_exe) = exe_stem {
            if let Some(pos) = self
                .processes
                .iter()
                .position(|p| p.name.to_ascii_lowercase() == target_exe)
            {
                self.selected_proc_idx = pos;
                return;
            }
        }
        let gname_low = g.name.to_ascii_lowercase();
        if let Some(pos) = self.processes.iter().position(|p| {
            let pl = p.name.to_ascii_lowercase();
            pl.contains(&gname_low) || p.is_game
        }) {
            self.selected_proc_idx = pos;
        }
    }

    fn render_save_editor_tab(&mut self, ui: &mut egui::Ui, game: &GameEntry) {
        if !is_save_supported(&game.engine) {
            Frame::none()
                .fill(DISABLED_BG)
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::same(20.0))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("🔒 此遊戲引擎不支援直接解析修改存檔")
                            .size(16.0)
                            .strong()
                            .color(DISABLED_TEXT),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "目前引擎為「{}」，請切換至「🧠 記憶體掃描」於遊戲執行中修改數值。",
                            game.engine_label
                        ))
                        .color(DISABLED_TEXT),
                    );
                });
            return;
        }
        // Structured 2-row Save Toolbar Card
        Frame::none()
            .fill(BG_PANEL)
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::symmetric(12.0, 10.0))
            .show(ui, |ui| {
                // Row 1: Save Source & Engine-specific Loaders
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("存檔來源").size(12.5).strong().color(STEAM_BLUE));
                    let current_label = game
                        .save_files
                        .get(self.selected_save_idx)
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("(無偵測到存檔)");

                    let mut newly_selected: Option<usize> = None;
                    egui::ComboBox::from_id_salt("save_file_combo")
                        .selected_text(current_label)
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            for (i, p) in game.save_files.iter().enumerate() {
                                let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("save");
                                if ui
                                    .selectable_label(self.selected_save_idx == i, fname)
                                    .clicked()
                                {
                                    newly_selected = Some(i);
                                }
                            }
                        });

                    if let Some(i) = newly_selected {
                        if self.save_dirty {
                            self.pending_dirty_action = Some(PendingDirtyAction::SelectSave(i));
                        } else {
                            self.execute_pending_dirty_action(PendingDirtyAction::SelectSave(i));
                        }
                    }

                    if ui.button("📂 開啟檔案").clicked() {
                        let mut dlg = rfd::FileDialog::new().set_title("選擇存檔檔案");
                        if let Some(dir) = &game.save_dir {
                            if dir.exists() {
                                dlg = dlg.set_directory(dir);
                            }
                        }
                        if let Some(path) = dlg.pick_file() {
                            if self.save_dirty {
                                self.pending_dirty_action =
                                    Some(PendingDirtyAction::ManualOpenSave(path));
                            } else {
                                self.load_save_file(
                                    &path,
                                    &game.engine,
                                    game.data_dir.as_deref(),
                                    &game.folder,
                                    &game.name,
                                );
                            }
                        }
                    }

                    if ui
                        .button("🔄 重載")
                        .on_hover_text("重新掃描存檔資料夾並從硬碟／登錄檔重讀目前存檔")
                        .clicked()
                    {
                        if self.save_dirty {
                            self.pending_dirty_action = Some(PendingDirtyAction::ReloadSave);
                        } else {
                            self.reload_current_save();
                        }
                    }

                    if ui
                        .button("📁 存檔位置")
                        .on_hover_text("開啟此遊戲的存檔所在資料夾")
                        .clicked()
                    {
                        let target_dir = game.save_dir.as_deref().unwrap_or(&game.folder);
                        self.status_toast = Self::open_game_folder(target_dir);
                    }

                    if game.engine == "TyranoScript"
                        && ui.button("✨ 生成 Tyrano 全 CG 檔").clicked()
                    {
                        match unlock_tyrano_system_cg(&game.folder) {
                            Ok((p, cnt)) => {
                                self.status_toast = format!(
                                    "✅ 已解鎖 {cnt} 個 Tyrano 系統變數並寫入 {}",
                                    p.display()
                                );
                            }
                            Err(e) => self.status_toast = format!("❌ 失敗: {e}"),
                        }
                    }

                    if game.engine.starts_with("Unity")
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("🔑 PlayerPrefs (登錄檔)")
                                        .color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(37, 99, 235)),
                            )
                            .on_hover_text(
                                "即時讀取 HKCU\\Software\\<Company>\\<Product> 登錄檔（不佔用背景資源）",
                            )
                            .clicked()
                    {
                        if self.save_dirty {
                            self.pending_dirty_action = Some(PendingDirtyAction::OpenUnityPrefs);
                        } else {
                            self.execute_pending_dirty_action(PendingDirtyAction::OpenUnityPrefs);
                        }
                    }
                });

                // Row 2: Active Save Write & Backup Controls
                if self.save_editor.is_some() {
                    let cur_save_path = self.save_editor_path();
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let (save_lbl, save_fill) = if self.save_dirty {
                            ("💾 寫入存檔 ● 未儲存", Color32::from_rgb(217, 119, 6))
                        } else {
                            ("💾 寫入存檔 (自動備份)", Color32::from_rgb(22, 163, 74))
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(save_lbl).strong().color(Color32::WHITE),
                                )
                                .fill(save_fill)
                                .rounding(Rounding::same(5.0)),
                            )
                            .clicked()
                        {
                            let _ = self.save_current_save_editor();
                        }

                        if ui.button("♻ 還原原始備份").clicked() {
                            if self.save_dirty {
                                self.pending_dirty_action =
                                    Some(PendingDirtyAction::RestoreOriginal);
                            } else {
                                self.execute_pending_dirty_action(
                                    PendingDirtyAction::RestoreOriginal,
                                );
                            }
                        }

                        if let Some(save_path) = cur_save_path.as_ref() {
                            let mut chosen_bak: Option<PathBuf> = None;
                            ui.menu_button("📜 備份歷史", |ui| {
                                let cache_stale = self
                                    .backup_history_cache
                                    .as_ref()
                                    .is_none_or(|(p, _)| p != save_path);
                                if cache_stale {
                                    self.backup_history_cache = Some((
                                        save_path.clone(),
                                        list_save_backups(&game.name, save_path),
                                    ));
                                }
                                let baks = self
                                    .backup_history_cache
                                    .as_ref()
                                    .map(|(_, list)| list.as_slice())
                                    .unwrap_or(&[]);
                                if baks.is_empty() {
                                    ui.label(
                                        RichText::new("（尚無時間戳備份紀錄）")
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new("點擊項目立即還原該次存檔備份：")
                                            .size(11.5)
                                            .color(TEXT_MUTED),
                                    );
                                    ui.separator();
                                    ScrollArea::vertical()
                                        .id_salt("bak_hist_scroll")
                                        .max_height(240.0)
                                        .show(ui, |ui| {
                                            for b in baks {
                                                let dt_str = Local
                                                    .timestamp_opt(b.modified_ts as i64, 0)
                                                    .single()
                                                    .map(|dt| {
                                                        dt.format("%Y-%m-%d %H:%M:%S").to_string()
                                                    })
                                                    .unwrap_or_else(|| b.file_name.clone());
                                                let kb = (b.size_bytes as f64 / 1024.0).max(0.1);
                                                if ui
                                                    .button(format!("{dt_str} ({kb:.1} KB)"))
                                                    .on_hover_text(&b.file_name)
                                                    .clicked()
                                                {
                                                    chosen_bak = Some(b.path.clone());
                                                    ui.close_menu();
                                                }
                                            }
                                        });
                                }
                            });
                            if let Some(bak_p) = chosen_bak {
                                if self.save_dirty {
                                    self.pending_dirty_action =
                                        Some(PendingDirtyAction::RestoreBackup(bak_p));
                                } else {
                                    self.execute_pending_dirty_action(
                                        PendingDirtyAction::RestoreBackup(bak_p),
                                    );
                                }
                            }
                        }

                        // Active editing target indicator
                        let target_badge = match self.save_editor.as_ref() {
                            Some(ActiveSaveEditor::UnityPrefs(e)) => {
                                format!("登錄檔：HKCU\\{}", e.reg_subkey)
                            }
                            _ => cur_save_path
                                .as_ref()
                                .and_then(|p| {
                                    p.file_name().and_then(|s| s.to_str()).map(String::from)
                                })
                                .map(|n| format!("目前檔案：{n}"))
                                .unwrap_or_default(),
                        };
                        if !target_badge.is_empty() {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(truncate_chars(&target_badge, 42))
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                )
                                .on_hover_text(&target_badge);
                            });
                        }
                    });
                }
            });

        ui.add_space(8.0);

        if self.save_editor.is_none() {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new("請選擇存檔檔案或點擊「📂 開啟檔案」")
                        .size(15.0)
                        .color(TEXT_MUTED),
                );
            });
            return;
        }

        // Branch by editor kind
        let is_rpg = matches!(
            self.save_editor,
            Some(ActiveSaveEditor::RmmvMz(_) | ActiveSaveEditor::Rgss(_))
        );

        if is_rpg {
            self.render_rpg_save_editor(ui);
        } else {
            self.render_kv_save_editor(ui);
        }
    }

    fn render_rpg_save_editor(&mut self, ui: &mut egui::Ui) {
        // 1-Click Cheats Bar
        ui.horizontal_wrapped(|ui| {
            if ui.button("💰 金錢 9,999,999").clicked() {
                match self.save_editor.as_mut() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.set_gold(9_999_999),
                    Some(ActiveSaveEditor::Rgss(e)) => e.set_gold(9_999_999),
                    _ => {}
                }
                self.save_gold_input = "9999999".to_string();
                self.mark_save_mutated();
                self.status_toast = "已設定金錢 = 9,999,999 (記得點擊「寫入存檔」)".to_string();
            }
            if ui.button("💪 全員 Lv99 滿屬性").clicked() {
                let n = match self.save_editor.as_mut() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.max_all_actors(99, 500),
                    Some(ActiveSaveEditor::Rgss(e)) => e.max_all_actors(99, 500),
                    _ => 0,
                };
                if n > 0 {
                    self.mark_save_mutated();
                }
                self.status_toast = format!("已強化 {n} 位角色至 Lv99 + 屬性滿值");
            }
            if ui.button("🎒 全道具/裝備 x99").clicked() {
                let n = match self.save_editor.as_mut() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.give_all_items(99),
                    Some(ActiveSaveEditor::Rgss(e)) => e.give_all_items(99),
                    _ => 0,
                };
                if n > 0 {
                    self.mark_save_mutated();
                }
                self.status_toast = format!("已給予 {n} 項道具/裝備 x99");
            }
            if ui.button("🖼 解鎖 CG/回想開關").clicked() {
                let n = match self.save_editor.as_mut() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.unlock_cg_switches(false),
                    Some(ActiveSaveEditor::Rgss(e)) => e.unlock_cg_switches(false),
                    _ => 0,
                };
                if n > 0 {
                    self.mark_save_mutated();
                }
                self.status_toast = format!("已開啟 {n} 個 CG/回想相關開關");
            }
        });

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            for (st, label) in [
                (SaveSubTab::ActorsGold, "👤 金錢與角色"),
                (SaveSubTab::Variables, "🔢 變數 (Variables)"),
                (SaveSubTab::Switches, "🔘 開關 (Switches)"),
                (SaveSubTab::Inventory, "🎒 道具/武器/防具"),
            ] {
                let active = self.save_sub_tab == st;
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).color(if active {
                            Color32::WHITE
                        } else {
                            TEXT_MUTED
                        }))
                        .fill(if active { ACCENT_BLUE } else { BG_CARD }),
                    )
                    .clicked()
                {
                    self.save_sub_tab = st;
                }
            }
        });
        ui.add_space(6.0);

        match self.save_sub_tab {
            SaveSubTab::ActorsGold => {
                ui.horizontal(|ui| {
                    ui.label("目前持有金錢：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.save_gold_input).desired_width(140.0),
                    );
                    if ui.button("套用金錢").clicked() {
                        if let Ok(v) = self.save_gold_input.trim().parse::<i64>() {
                            match self.save_editor.as_mut() {
                                Some(ActiveSaveEditor::RmmvMz(e)) => e.set_gold(v),
                                Some(ActiveSaveEditor::Rgss(e)) => e.set_gold(v),
                                _ => {}
                            }
                            self.mark_save_mutated();
                            self.status_toast = format!("已更新金錢為 {v}");
                        } else {
                            self.status_toast = "⚠ 金錢需為有效整數".to_string();
                        }
                    }
                });
                ui.add_space(8.0);

                let actors: Vec<ActorInfo> = match self.save_editor.as_ref() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.get_actors(),
                    Some(ActiveSaveEditor::Rgss(e)) => e.get_actors(),
                    _ => Vec::new(),
                };

                ScrollArea::vertical().show(ui, |ui| {
                    egui::Grid::new("actors_grid")
                        .striped(true)
                        .min_col_width(70.0)
                        .show(ui, |ui| {
                            for h in [
                                "ID",
                                "名稱",
                                "Lv",
                                "HP / MaxHP",
                                "MP / MaxMP",
                                "EXP",
                                "操作",
                            ] {
                                ui.label(RichText::new(h).strong().color(STEAM_BLUE));
                            }
                            ui.end_row();

                            for a in &actors {
                                ui.label(a.id.to_string());
                                ui.label(&a.name);
                                ui.label(a.level.to_string());
                                let hp_txt = match a.mhp {
                                    Some(m) => format!("{} / {}", a.hp, m),
                                    None => a.hp.to_string(),
                                };
                                let mp_txt = match a.mmp {
                                    Some(m) => format!("{} / {}", a.mp, m),
                                    None => a.mp.to_string(),
                                };
                                ui.label(hp_txt);
                                ui.label(mp_txt);
                                ui.label(a.exp.to_string());
                                if ui.button("✏ 編輯").clicked() {
                                    self.actor_modal = Some(ActorModalState {
                                        actor_id: a.id,
                                        actor_name: a.name.clone(),
                                        level: a.level.to_string(),
                                        hp: a.hp.to_string(),
                                        mhp: a.mhp.map(|v| v.to_string()).unwrap_or_default(),
                                        mp: a.mp.to_string(),
                                        mmp: a.mmp.map(|v| v.to_string()).unwrap_or_default(),
                                        orig_mhp: a.mhp,
                                        orig_mmp: a.mmp,
                                        exp: a.exp.to_string(),
                                        param_plus: std::array::from_fn(|i| {
                                            a.param_plus[i].to_string()
                                        }),
                                    });
                                }
                                ui.end_row();
                            }
                        });
                });
            }
            SaveSubTab::Variables => {
                ui.horizontal_wrapped(|ui| {
                    ui.label("🔍 搜尋變數：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.save_var_search)
                            .hint_text("輸入 ID、名稱或數值...")
                            .desired_width(180.0),
                    );
                    if !self.save_var_search.is_empty() && ui.small_button("✕").clicked() {
                        self.save_var_search.clear();
                    }
                    ui.separator();
                    ui.label(RichText::new("步進值:").size(12.0).color(TEXT_MUTED));
                    for step in [1_i64, 10, 100, 1000] {
                        let active = self.save_var_step == step;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("±{step}"))
                                        .size(12.0)
                                        .color(if active { Color32::WHITE } else { TEXT_MUTED }),
                                )
                                .fill(if active {
                                    ACCENT_BLUE
                                } else {
                                    BG_CARD
                                }),
                            )
                            .on_hover_text("點擊設定 ▲/▼ 與滑鼠滾輪調整幅度（按住 Shift 為 10 倍）")
                            .clicked()
                        {
                            self.save_var_step = step;
                        }
                    }
                    if let Some(vid) = self.edit_var_id {
                        ui.separator();
                        ui.label(format!("文字編輯 #{vid}:"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.edit_var_val).desired_width(120.0),
                        );
                        if ui.button("套用").clicked() {
                            match self.save_editor.as_mut() {
                                Some(ActiveSaveEditor::RmmvMz(e)) => {
                                    e.set_variable(vid, &self.edit_var_val);
                                }
                                Some(ActiveSaveEditor::Rgss(e)) => {
                                    e.set_variable(vid, &self.edit_var_val);
                                }
                                _ => {}
                            }
                            self.mark_save_mutated();
                            self.status_toast =
                                format!("已修改變數 #{vid} = {}", self.edit_var_val);
                        }
                    }
                });
                ui.add_space(4.0);

                let q = self.save_var_search.trim().to_lowercase();
                let var_key = (self.save_edit_rev, q.clone());
                if self.cached_var_key.as_ref() != Some(&var_key) {
                    let vars = match self.save_editor.as_ref() {
                        Some(ActiveSaveEditor::RmmvMz(e)) => e.get_variables(),
                        Some(ActiveSaveEditor::Rgss(e)) => e.get_variables(),
                        _ => Vec::new(),
                    };
                    self.cached_vars_total = vars.len();
                    self.cached_var_rows = vars
                        .into_iter()
                        .filter(|v| {
                            q.is_empty()
                                || v.name.to_lowercase().contains(&q)
                                || v.id.to_string().contains(&q)
                                || v.value.to_lowercase().contains(&q)
                        })
                        .collect();
                    self.cached_var_key = Some(var_key);
                }
                let total_vars = self.cached_vars_total;
                let shown_vars = self.cached_var_rows.len();
                ui.label(
                    RichText::new(format!(
                        "共 {total_vars} 個變數（目前顯示 {shown_vars} 個｜可在數值框上使用滑鼠滾輪或 ▲/▼ 按鈕調整）"
                    ))
                    .size(11.5)
                    .color(TEXT_MUTED),
                );
                ui.add_space(4.0);

                let mut var_update: Option<(usize, String)> = None;
                let mut open_var_edit: Option<(usize, String)> = None;
                let shift_held = ui.input(|i| i.modifiers.shift);
                let eff_step = if shift_held {
                    self.save_var_step.saturating_mul(10)
                } else {
                    self.save_var_step
                };
                let row_h = 28.0;
                ScrollArea::vertical()
                    .id_salt("vars_scroll")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, shown_vars, |ui, row_range| {
                        for idx in row_range {
                            let v = &self.cached_var_rows[idx];
                            ui.push_id(v.id, |ui| {
                                let bg = if idx % 2 == 0 {
                                    Color32::from_rgb(24, 31, 40)
                                } else {
                                    Color32::from_rgb(29, 37, 48)
                                };
                                Frame::none()
                                    .fill(bg)
                                    .inner_margin(Margin::symmetric(8.0, 3.0))
                                    .show(ui, |ui| {
                                        ui.set_min_height(row_h - 6.0);
                                        ui.horizontal(|ui| {
                                            ui.add_sized(
                                                [54.0, 22.0],
                                                egui::Label::new(
                                                    RichText::new(format!("#{}", v.id))
                                                        .monospace()
                                                        .size(12.5)
                                                        .color(STEAM_BLUE),
                                                ),
                                            );
                                            let name_w = (ui.available_width() - 210.0).max(120.0);
                                            ui.add_sized(
                                                [name_w, 22.0],
                                                egui::Label::new(
                                                    RichText::new(&v.name)
                                                        .size(13.5)
                                                        .color(TEXT_MAIN),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&v.name);

                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if let Some(new_val) =
                                                        render_numeric_stepper_str(
                                                            ui, &v.value, eff_step,
                                                        )
                                                    {
                                                        var_update = Some((v.id, new_val));
                                                    } else {
                                                        if ui.button("編輯").clicked() {
                                                            open_var_edit =
                                                                Some((v.id, v.value.clone()));
                                                        }
                                                        ui.label(
                                                            RichText::new(truncate_chars(
                                                                &v.value, 22,
                                                            ))
                                                            .size(12.5)
                                                            .color(TEXT_MUTED),
                                                        )
                                                        .on_hover_text(&v.value);
                                                    }
                                                },
                                            );
                                        });
                                    });
                            });
                        }
                    });

                if let Some((vid, val)) = open_var_edit {
                    self.edit_var_id = Some(vid);
                    self.edit_var_val = val;
                }
                if let Some((vid, new_val)) = var_update {
                    match self.save_editor.as_mut() {
                        Some(ActiveSaveEditor::RmmvMz(e)) => e.set_variable(vid, &new_val),
                        Some(ActiveSaveEditor::Rgss(e)) => e.set_variable(vid, &new_val),
                        _ => {}
                    }
                    self.mark_save_mutated();
                    self.status_toast = format!("已調整變數 #{vid} = {new_val}");
                }
            }
            SaveSubTab::Switches => {
                ui.horizontal_wrapped(|ui| {
                    ui.label("🔍 搜尋開關：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.save_sw_search)
                            .hint_text("輸入 ID 或開關名稱...")
                            .desired_width(180.0),
                    );
                    if !self.save_sw_search.is_empty() && ui.small_button("✕").clicked() {
                        self.save_sw_search.clear();
                    }
                    ui.separator();
                    for mode in [
                        SwitchSortMode::ById,
                        SwitchSortMode::OnFirst,
                        SwitchSortMode::OffFirst,
                        SwitchSortMode::OnlyOn,
                        SwitchSortMode::OnlyOff,
                    ] {
                        let active = self.save_sw_mode == mode;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(mode.label()).size(12.0).color(if active {
                                        Color32::WHITE
                                    } else {
                                        TEXT_MUTED
                                    }),
                                )
                                .fill(if active {
                                    ACCENT_BLUE
                                } else {
                                    BG_CARD
                                }),
                            )
                            .clicked()
                        {
                            self.save_sw_mode = mode;
                        }
                    }
                });
                ui.add_space(4.0);

                let q = self.save_sw_search.trim().to_lowercase();
                let sw_key = (self.save_edit_rev, q.clone(), self.save_sw_mode);
                if self.cached_sw_key.as_ref() != Some(&sw_key) {
                    let switches = match self.save_editor.as_ref() {
                        Some(ActiveSaveEditor::RmmvMz(e)) => e.get_switches(),
                        Some(ActiveSaveEditor::Rgss(e)) => e.get_switches(),
                        _ => Vec::new(),
                    };
                    self.cached_sw_total = switches.len();
                    self.cached_sw_on = switches.iter().filter(|s| s.value).count();
                    let mode = self.save_sw_mode;
                    let mut filtered: Vec<_> = switches
                        .into_iter()
                        .filter(|s| {
                            let match_q = q.is_empty()
                                || s.name.to_lowercase().contains(&q)
                                || s.id.to_string().contains(&q);
                            let match_mode = match mode {
                                SwitchSortMode::OnlyOn => s.value,
                                SwitchSortMode::OnlyOff => !s.value,
                                _ => true,
                            };
                            match_q && match_mode
                        })
                        .collect();
                    match mode {
                        SwitchSortMode::OnFirst => {
                            filtered.sort_by(|a, b| b.value.cmp(&a.value).then(a.id.cmp(&b.id)));
                        }
                        SwitchSortMode::OffFirst => {
                            filtered.sort_by(|a, b| a.value.cmp(&b.value).then(a.id.cmp(&b.id)));
                        }
                        _ => {}
                    }
                    self.cached_sw_rows = filtered;
                    self.cached_sw_key = Some(sw_key);
                }
                let total_sw = self.cached_sw_total;
                let on_cnt = self.cached_sw_on;
                let shown_sw = self.cached_sw_rows.len();
                ui.label(
                    RichText::new(format!(
                        "共 {total_sw} 個開關｜已開啟 (ON)：{on_cnt} 個｜目前顯示 {shown_sw} 個"
                    ))
                    .size(11.5)
                    .color(TEXT_MUTED),
                );
                ui.add_space(4.0);

                let mut toggle_cmd: Option<(usize, bool)> = None;
                let row_h = 28.0;
                ScrollArea::vertical()
                    .id_salt("sw_scroll")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, shown_sw, |ui, row_range| {
                        for idx in row_range {
                            let s = &self.cached_sw_rows[idx];
                            ui.push_id(s.id, |ui| {
                                let bg = if idx % 2 == 0 {
                                    Color32::from_rgb(24, 31, 40)
                                } else {
                                    Color32::from_rgb(29, 37, 48)
                                };
                                Frame::none()
                                    .fill(bg)
                                    .inner_margin(Margin::symmetric(8.0, 3.0))
                                    .show(ui, |ui| {
                                        ui.set_min_height(row_h - 6.0);
                                        ui.horizontal(|ui| {
                                            ui.add_sized(
                                                [54.0, 22.0],
                                                egui::Label::new(
                                                    RichText::new(format!("#{}", s.id))
                                                        .monospace()
                                                        .size(12.5)
                                                        .color(STEAM_BLUE),
                                                ),
                                            );
                                            let name_w = (ui.available_width() - 100.0).max(120.0);
                                            ui.add_sized(
                                                [name_w, 22.0],
                                                egui::Label::new(
                                                    RichText::new(&s.name)
                                                        .size(13.5)
                                                        .color(TEXT_MAIN),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&s.name);

                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let (lbl, fill, txt_col) = if s.value {
                                                        (
                                                            "● ON",
                                                            Color32::from_rgb(22, 163, 74),
                                                            Color32::WHITE,
                                                        )
                                                    } else {
                                                        (
                                                            "○ OFF",
                                                            Color32::from_rgb(40, 51, 68),
                                                            Color32::from_rgb(203, 213, 225),
                                                        )
                                                    };
                                                    if ui
                                                        .add(
                                                            egui::Button::new(
                                                                RichText::new(lbl)
                                                                    .size(12.5)
                                                                    .strong()
                                                                    .color(txt_col),
                                                            )
                                                            .fill(fill)
                                                            .min_size(Vec2::new(76.0, 22.0)),
                                                        )
                                                        .clicked()
                                                    {
                                                        toggle_cmd = Some((s.id, !s.value));
                                                    }
                                                },
                                            );
                                        });
                                    });
                            });
                        }
                    });

                if let Some((sid, val)) = toggle_cmd {
                    match self.save_editor.as_mut() {
                        Some(ActiveSaveEditor::RmmvMz(e)) => e.set_switch(sid, val),
                        Some(ActiveSaveEditor::Rgss(e)) => e.set_switch(sid, val),
                        _ => {}
                    }
                    self.mark_save_mutated();
                    self.status_toast =
                        format!("已切換開關 #{sid} -> {}", if val { "ON" } else { "OFF" });
                }
            }
            SaveSubTab::Inventory => {
                ui.horizontal(|ui| {
                    for (cat, label) in [("items", "道具"), ("weapons", "武器"), ("armors", "防具")]
                    {
                        let active = self.save_inv_category == cat;
                        if ui
                            .add(egui::Button::new(label).fill(if active {
                                ACCENT_BLUE
                            } else {
                                BG_CARD
                            }))
                            .clicked()
                        {
                            self.save_inv_category = cat.to_string();
                            self.edit_item_id = None;
                        }
                    }
                    ui.add(
                        egui::TextEdit::singleline(&mut self.save_inv_search)
                            .hint_text("🔍 搜尋道具...")
                            .desired_width(180.0),
                    );
                    if let Some(iid) = self.edit_item_id {
                        ui.separator();
                        ui.label(format!("#{iid} 數量:"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.edit_item_count)
                                .desired_width(70.0),
                        );
                        if ui.button("套用").clicked() {
                            if let Ok(cnt) = self.edit_item_count.trim().parse::<i64>() {
                                match self.save_editor.as_mut() {
                                    Some(ActiveSaveEditor::RmmvMz(e)) => {
                                        e.set_item_count(&self.save_inv_category, iid, cnt);
                                    }
                                    Some(ActiveSaveEditor::Rgss(e)) => {
                                        e.set_item_count(&self.save_inv_category, iid, cnt);
                                    }
                                    _ => {}
                                }
                                self.mark_save_mutated();
                                self.status_toast = format!("已設定道具 #{iid} 數量 = {cnt}");
                            } else {
                                self.status_toast = "⚠ 道具數量需為有效整數".to_string();
                            }
                        }
                    }
                });
                ui.add_space(6.0);

                let q = self.save_inv_search.trim().to_lowercase();
                let inv_key = (
                    self.save_edit_rev,
                    self.save_inv_category.clone(),
                    q.clone(),
                );
                if self.cached_inv_key.as_ref() != Some(&inv_key) {
                    let items = match self.save_editor.as_ref() {
                        Some(ActiveSaveEditor::RmmvMz(e)) => {
                            e.get_inventory(&self.save_inv_category)
                        }
                        Some(ActiveSaveEditor::Rgss(e)) => e.get_inventory(&self.save_inv_category),
                        _ => Vec::new(),
                    };
                    self.cached_inv_rows = items
                        .into_iter()
                        .filter(|it| {
                            q.is_empty()
                                || it.name.to_lowercase().contains(&q)
                                || it.id.to_string().contains(&q)
                        })
                        .collect();
                    self.cached_inv_key = Some(inv_key);
                }

                let shown_inv = self.cached_inv_rows.len();
                let mut open_item_edit: Option<(usize, String)> = None;
                let row_h = 28.0;
                ScrollArea::vertical()
                    .id_salt("inv_scroll")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, shown_inv, |ui, row_range| {
                        for idx in row_range {
                            let it = &self.cached_inv_rows[idx];
                            ui.push_id(it.id, |ui| {
                                let bg = if idx % 2 == 0 {
                                    Color32::from_rgb(24, 31, 40)
                                } else {
                                    Color32::from_rgb(29, 37, 48)
                                };
                                Frame::none()
                                    .fill(bg)
                                    .inner_margin(Margin::symmetric(8.0, 3.0))
                                    .show(ui, |ui| {
                                        ui.set_min_height(row_h - 6.0);
                                        ui.horizontal(|ui| {
                                            ui.add_sized(
                                                [52.0, 22.0],
                                                egui::Label::new(
                                                    RichText::new(format!("#{}", it.id))
                                                        .monospace()
                                                        .size(12.5)
                                                        .color(STEAM_BLUE),
                                                ),
                                            );
                                            let name_w =
                                                (ui.available_width() * 0.28).clamp(110.0, 230.0);
                                            ui.add_sized(
                                                [name_w, 22.0],
                                                egui::Label::new(
                                                    RichText::new(&it.name)
                                                        .size(13.0)
                                                        .color(TEXT_MAIN),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&it.name);

                                            let desc_w = (ui.available_width() - 135.0).max(80.0);
                                            ui.add_sized(
                                                [desc_w, 22.0],
                                                egui::Label::new(
                                                    RichText::new(truncate_chars(
                                                        &it.description,
                                                        42,
                                                    ))
                                                    .size(12.0)
                                                    .color(TEXT_MUTED),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&it.description);

                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if ui.button("修改").clicked() {
                                                        open_item_edit =
                                                            Some((it.id, it.count.to_string()));
                                                    }
                                                    ui.label(
                                                        RichText::new(format!("x{}", it.count))
                                                            .monospace()
                                                            .size(12.5)
                                                            .color(STEAM_BLUE),
                                                    );
                                                },
                                            );
                                        });
                                    });
                            });
                        }
                    });
                if let Some((iid, cnt_str)) = open_item_edit {
                    self.edit_item_id = Some(iid);
                    self.edit_item_count = cnt_str;
                }
            }
        }
    }

    fn render_kv_save_editor(&mut self, ui: &mut egui::Ui) {
        Frame::none()
            .fill(BG_PANEL)
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::symmetric(12.0, 8.0))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    match self.save_editor.as_mut() {
                        Some(ActiveSaveEditor::Sol(e))
                            if ui
                                .button("✨ LostLife 一鍵全解鎖 (滿好感/全服裝/全體位)")
                                .clicked() =>
                        {
                            let n = e.unlock_all_lostlife();
                            if n > 0 {
                                self.mark_save_mutated();
                            }
                            self.status_toast =
                                format!("✅ 已解鎖 {n} 項 LostLife 欄位 (記得寫入存檔)");
                        }
                        Some(ActiveSaveEditor::Tyrano(e))
                            if ui.button("✨ 一鍵滿金錢 / 好感 / 等級").clicked() =>
                        {
                            let n = e.apply_max_cheats();
                            if n > 0 {
                                self.mark_save_mutated();
                            }
                            self.status_toast = format!("✅ 已套用 {n} 項 Tyrano 預設強化");
                        }
                        Some(ActiveSaveEditor::Es3(e))
                            if ui.button("✨ 一鍵解鎖全部 CG / 旗標").clicked() =>
                        {
                            let n = e.unlock_all_flags();
                            if n > 0 {
                                self.mark_save_mutated();
                            }
                            self.status_toast = format!("✅ 已解鎖 {n} 個 EasySave3 / JSON 旗標");
                        }
                        Some(ActiveSaveEditor::UnityPrefs(e)) => {
                            let mut unlocked_prefs: Option<usize> = None;
                            let mut toggled_sys = false;
                            if ui.button("✨ 一鍵解鎖全部 CG / 旗標").clicked() {
                                unlocked_prefs = Some(e.unlock_all_flags());
                            }
                            if ui
                                .checkbox(&mut e.show_system_keys, "顯示 Unity 系統鍵")
                                .changed()
                            {
                                toggled_sys = true;
                            }
                            if let Some(n) = unlocked_prefs {
                                if n > 0 {
                                    self.mark_save_mutated();
                                }
                                self.status_toast = format!("✅ 已解鎖 {n} 個 PlayerPrefs 旗標");
                            }
                            if toggled_sys {
                                self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
                            }
                        }
                        Some(ActiveSaveEditor::Unreal(e))
                            if ui.button("✨ 一鍵解鎖全部 CG / 旗標").clicked() =>
                        {
                            let n = e.unlock_all_flags();
                            if n > 0 {
                                self.mark_save_mutated();
                            }
                            self.status_toast = format!("✅ 已解鎖 {n} 個 Unreal GVAS 旗標");
                        }
                        Some(ActiveSaveEditor::GodotText(e))
                            if ui.button("✨ 一鍵解鎖全部 CG / 旗標").clicked() =>
                        {
                            let n = e.unlock_all_flags();
                            if n > 0 {
                                self.mark_save_mutated();
                            }
                            self.status_toast = format!("✅ 已解鎖 {n} 個 Godot 旗標");
                        }
                        _ => {}
                    }

                    let has_action = matches!(
                        self.save_editor,
                        Some(
                            ActiveSaveEditor::Sol(_)
                                | ActiveSaveEditor::Tyrano(_)
                                | ActiveSaveEditor::Es3(_)
                                | ActiveSaveEditor::UnityPrefs(_)
                                | ActiveSaveEditor::Unreal(_)
                                | ActiveSaveEditor::GodotText(_)
                        )
                    );
                    if has_action {
                        ui.add_space(6.0);
                    }
                    ui.label("🔍 搜尋：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.save_kv_search)
                            .hint_text("鍵名或數值關鍵字...")
                            .desired_width(200.0),
                    );
                    if !self.save_kv_search.is_empty() && ui.small_button("✕").clicked() {
                        self.save_kv_search.clear();
                    }
                });
            });

        if let Some(key) = self.edit_kv_key.clone() {
            ui.add_space(6.0);
            let disp_key = self.kv_display_key(&key);
            let mut close_edit = false;
            Frame::none()
                .fill(BG_CARD)
                .stroke(Stroke::new(1.0_f32, ACCENT_BLUE))
                .rounding(Rounding::same(6.0))
                .inner_margin(Margin::symmetric(10.0, 6.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("✏ 編輯 [{disp_key}]"))
                                .strong()
                                .color(STEAM_BLUE),
                        );
                        let edit_resp = ui.add(
                            egui::TextEdit::singleline(&mut self.edit_kv_val).desired_width(220.0),
                        );
                        let enter_submit =
                            edit_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let esc_cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
                        if enter_submit
                            || ui
                                .add(
                                    egui::Button::new(RichText::new("套用").color(Color32::WHITE))
                                        .fill(ACCENT_BLUE),
                                )
                                .clicked()
                        {
                            let val = self.edit_kv_val.clone();
                            if self.apply_kv_update(&key, &val) {
                                self.status_toast =
                                    format!("✅ 已更新 {disp_key} = {val}（記得按寫入存檔）");
                                close_edit = true;
                            } else {
                                self.status_toast =
                                    format!("⚠ 數值格式與欄位「{disp_key}」的型別不符，未套用");
                            }
                        }
                        if esc_cancel || ui.button("✕ 取消").clicked() {
                            close_edit = true;
                        }
                    });
                });
            if close_edit {
                self.edit_kv_key = None;
            }
        }

        ui.add_space(6.0);
        let kv_trimmed = self.save_kv_search.trim();
        let cache_hit = self
            .cached_kv_key
            .as_ref()
            .is_some_and(|(rev, q)| *rev == self.save_edit_rev && q.as_str() == kv_trimmed);
        if !cache_hit {
            let kv_q = kv_trimmed.to_lowercase();
            let kv_key = (self.save_edit_rev, kv_trimmed.to_string());
            // (key, display_value, editable_raw_value, is_scalar_editable)
            let entries: Vec<(String, String, String, bool)> = match self.save_editor.as_ref() {
                Some(ActiveSaveEditor::Sol(e)) => e
                    .data
                    .iter()
                    .map(|(k, v)| {
                        let s = v.display_compact();
                        (k.clone(), s.clone(), s, v.is_scalar())
                    })
                    .filter(|(k, d, _, _)| {
                        kv_q.is_empty()
                            || k.to_lowercase().contains(&kv_q)
                            || d.to_lowercase().contains(&kv_q)
                    })
                    .collect(),
                Some(ActiveSaveEditor::Tyrano(e)) => e
                    .get_editable_entries()
                    .into_iter()
                    .map(|(k, raw, editable)| (k, raw.clone(), raw, editable))
                    .filter(|(k, d, _, _)| {
                        kv_q.is_empty()
                            || k.to_lowercase().contains(&kv_q)
                            || d.to_lowercase().contains(&kv_q)
                    })
                    .collect(),
                Some(ActiveSaveEditor::Es3(e)) => e
                    .get_entries()
                    .into_iter()
                    .map(|(k, t, raw, editable)| (k, format!("[{t}] {raw}"), raw, editable))
                    .filter(|(k, d, _, _)| {
                        kv_q.is_empty()
                            || k.to_lowercase().contains(&kv_q)
                            || d.to_lowercase().contains(&kv_q)
                    })
                    .collect(),
                Some(ActiveSaveEditor::UnityPrefs(e)) => e
                    .get_entries()
                    .into_iter()
                    .filter(|(k, d, _, _)| {
                        kv_q.is_empty()
                            || e.display_key_for(k).to_lowercase().contains(&kv_q)
                            || k.to_lowercase().contains(&kv_q)
                            || d.to_lowercase().contains(&kv_q)
                    })
                    .collect(),
                Some(ActiveSaveEditor::Unreal(e)) => e
                    .get_entries()
                    .into_iter()
                    .filter(|(k, d, _, _)| {
                        kv_q.is_empty()
                            || k.to_lowercase().contains(&kv_q)
                            || d.to_lowercase().contains(&kv_q)
                    })
                    .collect(),
                Some(ActiveSaveEditor::GodotText(e)) => e
                    .get_entries()
                    .into_iter()
                    .filter(|(k, d, _, _)| {
                        kv_q.is_empty()
                            || k.to_lowercase().contains(&kv_q)
                            || d.to_lowercase().contains(&kv_q)
                    })
                    .collect(),
                _ => Vec::new(),
            };
            self.cached_kv_rows = entries;
            self.cached_kv_key = Some(kv_key);
        }

        let shown_kv = self.cached_kv_rows.len();
        ui.label(
            RichText::new(format!(
                "共 {shown_kv} 個欄位（支援直接切換布林或滾輪/按鈕調數值）"
            ))
            .size(11.5)
            .color(TEXT_MUTED),
        );
        ui.add_space(4.0);

        let mut kv_inline_update: Option<(String, String)> = None;
        let mut open_kv_edit: Option<(String, String)> = None;
        let shift_held = ui.input(|i| i.modifiers.shift);
        let eff_step = if shift_held { 10 } else { 1 };
        let row_h = 28.0;
        ScrollArea::vertical()
            .id_salt("kv_scroll")
            .auto_shrink([false, false])
            .show_rows(ui, row_h, shown_kv, |ui, row_range| {
                for idx in row_range {
                    let (k, display_v, raw_v, editable) = &self.cached_kv_rows[idx];
                    ui.push_id(k.as_str(), |ui| {
                        let bg = if idx % 2 == 0 {
                            Color32::from_rgb(24, 31, 40)
                        } else {
                            Color32::from_rgb(29, 37, 48)
                        };
                        Frame::none()
                            .fill(bg)
                            .inner_margin(Margin::symmetric(8.0, 3.0))
                            .show(ui, |ui| {
                                ui.set_min_height(row_h - 6.0);
                                ui.horizontal(|ui| {
                                    let key_w = (ui.available_width() * 0.36).clamp(110.0, 260.0);
                                    let shown_key = match self.save_editor.as_ref() {
                                        Some(ActiveSaveEditor::UnityPrefs(e)) => {
                                            e.display_key_for(k)
                                        }
                                        _ => k.as_str(),
                                    };
                                    ui.add_sized(
                                        [key_w, 22.0],
                                        egui::Label::new(
                                            RichText::new(shown_key).size(13.0).color(STEAM_BLUE),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(k);

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if !*editable {
                                            ui.add_enabled(false, egui::Button::new("🔒 結構唯讀"))
                                                .on_disabled_hover_text(
                                                    "陣列或物件結構不支援純字串覆寫，以避免損毀存檔",
                                                );
                                            ui.label(
                                                RichText::new(truncate_chars(display_v, 36))
                                                    .size(12.0)
                                                    .color(TEXT_MUTED),
                                            )
                                            .on_hover_text(display_v);
                                        } else if raw_v.eq_ignore_ascii_case("true")
                                            || raw_v.eq_ignore_ascii_case("false")
                                        {
                                            let is_on = raw_v.eq_ignore_ascii_case("true");
                                            let (lbl, fill, txt_col) = if is_on {
                                                ("● TRUE", Color32::from_rgb(22, 163, 74), Color32::WHITE)
                                            } else {
                                                (
                                                    "○ FALSE",
                                                    Color32::from_rgb(40, 51, 68),
                                                    Color32::from_rgb(203, 213, 225),
                                                )
                                            };
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(lbl)
                                                            .size(12.0)
                                                            .strong()
                                                            .color(txt_col),
                                                    )
                                                    .fill(fill)
                                                    .min_size(Vec2::new(78.0, 22.0)),
                                                )
                                                .clicked()
                                            {
                                                kv_inline_update = Some((
                                                    k.clone(),
                                                    if is_on { "false" } else { "true" }.to_string(),
                                                ));
                                            }
                                        } else if let Some(new_val) =
                                            render_numeric_stepper_str(ui, raw_v, eff_step)
                                        {
                                            kv_inline_update = Some((k.clone(), new_val));
                                        } else {
                                            if ui.button("編輯").clicked() {
                                                open_kv_edit = Some((k.clone(), raw_v.clone()));
                                            }
                                            ui.label(
                                                RichText::new(truncate_chars(display_v, 36))
                                                    .size(12.5)
                                                    .color(TEXT_MAIN),
                                            )
                                            .on_hover_text(display_v);
                                        }
                                    });
                                });
                            });
                    });
                }
            });

        if let Some((k, v)) = open_kv_edit {
            self.edit_kv_key = Some(k);
            self.edit_kv_val = v;
        }
        if let Some((k, new_val)) = kv_inline_update {
            let disp_k = self.kv_display_key(&k);
            if self.apply_kv_update(&k, &new_val) {
                self.status_toast = format!("✅ 已更新 {disp_k} = {new_val}（記得按寫入存檔）");
            } else {
                self.status_toast = format!("⚠ 數值格式與欄位「{disp_k}」的型別不符，未套用");
            }
        }
    }

    fn start_mem_bg_op(
        &mut self,
        ctx: &egui::Context,
        save_undo: bool,
        use_ui_vtype: bool,
        busy_msg: &str,
        op: impl FnOnce(
                Arc<crate::memory_scanner::SafeHandle>,
                ScanValueType,
                Vec<ScanCandidate>,
            ) -> (Vec<ScanCandidate>, String)
            + Send
            + 'static,
    ) {
        if let Some(entry) = self
            .selected_meta_key
            .as_deref()
            .and_then(|k| self.find_unified_entry(k))
        {
            if let Err(reason) = guard_action(entry, GameAction::MemoryScanner) {
                self.mem_status = format!("⚠ {reason}");
                return;
            }
        }
        let Some(sc) = self.mem_scanner.as_ref() else {
            self.mem_status = "⚠ 請先附加進程".to_string();
            return;
        };
        match sc.clone_handle() {
            Ok(hproc) => {
                let pid = sc.pid;
                let vtype = if use_ui_vtype {
                    self.mem_val_type
                } else {
                    sc.value_type
                };
                let cands = sc.candidates.clone();
                if save_undo {
                    self.mem_prev_candidates = cands.clone();
                }
                let tx = self.bg_tx.clone();
                let repaint_ctx = ctx.clone();
                self.mem_scanning = true;
                self.mem_status = busy_msg.to_string();
                thread::spawn(move || {
                    let (candidates, status) = op(hproc, vtype, cands);
                    let _ = tx.send(BgEvent::MemScanDone {
                        pid,
                        vtype,
                        candidates,
                        status,
                    });
                    repaint_ctx.request_repaint();
                });
            }
            Err(e) => self.mem_status = format!("❌ 操作失敗: {e}"),
        }
    }

    fn render_memory_scanner_tab(&mut self, ui: &mut egui::Ui, game: Option<&GameEntry>) {
        // Lazy-load per-game memory address bookmarks strictly on-demand
        if let Some(g) = game {
            if self.mem_bookmarks_game.as_deref() != Some(g.name.as_str()) {
                self.mem_bookmarks = load_game_bookmarks(&g.name);
                self.mem_bookmark_vals = vec![None; self.mem_bookmarks.len()];
                self.mem_bookmarks_game = Some(g.name.clone());
            }
        }
        let mut add_bookmark_addr: Option<usize> = None;
        let mut del_bookmark_idx: Option<usize> = None;
        let mut write_bm: Option<(usize, usize, ScanValueType)> = None;
        let mut freeze_bm: Option<(usize, ScanValueType, String)> = None;
        let mut refresh_bookmarks = false;

        // Card 1: Process Attachment & Scan Controls
        Frame::none()
            .fill(BG_PANEL)
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::symmetric(12.0, 10.0))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("目標進程")
                            .size(12.5)
                            .strong()
                            .color(STEAM_BLUE),
                    );
                    let cur_proc_label = self
                        .processes
                        .get(self.selected_proc_idx)
                        .map(|p| {
                            let prefix = if p.is_game { "🎮 " } else { "" };
                            format!("{prefix}{} (PID: {})", p.name, p.pid)
                        })
                        .unwrap_or_else(|| "(無)".to_string());

                    egui::ComboBox::from_id_salt("proc_combo")
                        .selected_text(cur_proc_label)
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            for (i, p) in self.processes.iter().enumerate() {
                                let prefix = if p.is_game { "🎮 " } else { "" };
                                ui.selectable_value(
                                    &mut self.selected_proc_idx,
                                    i,
                                    format!("{prefix}{} (PID: {})", p.name, p.pid),
                                );
                            }
                        });

                    if ui
                        .add_enabled(!self.mem_scanning, egui::Button::new("🔄 重整"))
                        .clicked()
                    {
                        self.refresh_processes_and_auto_select(game);
                    }
                    if ui
                        .add_enabled(
                            !self.mem_scanning,
                            egui::Button::new(RichText::new("🔗 附加進程").color(Color32::WHITE))
                                .fill(ACCENT_BLUE),
                        )
                        .clicked()
                    {
                        if let Some(p) = self.processes.get(self.selected_proc_idx) {
                            match MemoryScanner::try_new(p.pid, Some(&p.name), self.mem_val_type) {
                                Ok(sc) => {
                                    self.mem_scanner = Some(sc);
                                    self.mem_prev_candidates.clear();
                                    self.mem_bookmark_vals.fill(None);
                                    self.mem_status =
                                        format!("✅ 已附加至 {} (PID: {})", p.name, p.pid);
                                }
                                Err(e) => {
                                    let err = format!(
                                        "❌ 附加進程 {} (PID: {}) 失敗: {e}",
                                        p.name, p.pid
                                    );
                                    self.mem_status = err.clone();
                                    self.status_toast = err;
                                }
                            }
                        } else {
                            self.mem_status = "⚠ 請先選擇要附加的目標進程".to_string();
                        }
                    }
                    if self.mem_scanning {
                        ui.spinner();
                    }
                });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("掃描條件")
                            .size(12.5)
                            .strong()
                            .color(STEAM_BLUE),
                    );
                    egui::ComboBox::from_id_salt("val_type_combo")
                        .selected_text(self.mem_val_type.label())
                        .width(155.0)
                        .show_ui(ui, |ui| {
                            for vt in [
                                ScanValueType::Int32,
                                ScanValueType::RgssFixnum,
                                ScanValueType::Int16,
                                ScanValueType::Int64,
                                ScanValueType::Float,
                                ScanValueType::Double,
                            ] {
                                ui.selectable_value(&mut self.mem_val_type, vt, vt.label());
                            }
                        });

                    ui.add(
                        egui::TextEdit::singleline(&mut self.mem_scan_input)
                            .hint_text("輸入數值...")
                            .desired_width(105.0),
                    );

                    let attached = self.mem_scanner.is_some() && !self.mem_scanning;
                    let has_cands = !self.mem_scanning
                        && self
                            .mem_scanner
                            .as_ref()
                            .is_some_and(|s| !s.candidates.is_empty());

                    if ui
                        .add_enabled(
                            attached,
                            egui::Button::new(if self.mem_scanning {
                                "⏳ 掃描中..."
                            } else {
                                "🔍 首次掃描"
                            }),
                        )
                        .clicked()
                    {
                        if let Ok(val) = self.mem_scan_input.trim().parse::<f64>() {
                            if !val.is_finite() {
                                self.mem_status = "⚠ 請輸入有限數字".to_string();
                            } else {
                                self.mem_prev_candidates.clear();
                                self.start_mem_bg_op(
                                    ui.ctx(),
                                    false,
                                    true,
                                    "⏳ 背景掃描記憶體中...",
                                    move |hproc, vtype, _| {
                                        let found = MemoryScanner::run_first_scan_on_handle(
                                            &hproc, val, vtype, true, 50_000,
                                        );
                                        let n = found.len();
                                        (found, format!("首次掃描完成：找到 {n} 個位址"))
                                    },
                                );
                            }
                        } else {
                            self.mem_status = "⚠ 請先附加進程並輸入有效數字".to_string();
                        }
                    }
                    if ui
                        .add_enabled(has_cands, egui::Button::new("🔎 精確篩選"))
                        .clicked()
                    {
                        if let Ok(val) = self.mem_scan_input.trim().parse::<f64>() {
                            if !val.is_finite() {
                                self.mem_status = "⚠ 請輸入有限數字".to_string();
                            } else {
                                self.start_mem_bg_op(
                                    ui.ctx(),
                                    true,
                                    false,
                                    "⏳ 背景精確篩選中...",
                                    move |hproc, vtype, prev| {
                                        let kept = MemoryScanner::run_next_scan_on_handle(
                                            &hproc,
                                            prev,
                                            vtype,
                                            Some(val),
                                            ScanComparison::Exact,
                                        );
                                        let n = kept.len();
                                        (kept, format!("篩選完成：剩餘 {n} 個位址"))
                                    },
                                );
                            }
                        } else {
                            self.mem_status = "⚠ 請輸入有效數字".to_string();
                        }
                    }
                    ui.add_space(6.0);
                    for (cmp, label) in [
                        (ScanComparison::Increased, "📈 增加"),
                        (ScanComparison::Decreased, "📉 減少"),
                        (ScanComparison::Changed, "🔄 變動"),
                        (ScanComparison::Unchanged, "⏸ 未變"),
                    ] {
                        if ui
                            .add_enabled(has_cands, egui::Button::new(label))
                            .clicked()
                        {
                            self.start_mem_bg_op(
                                ui.ctx(),
                                true,
                                false,
                                "⏳ 背景條件篩選中...",
                                move |hproc, vtype, prev| {
                                    let kept = MemoryScanner::run_next_scan_on_handle(
                                        &hproc, prev, vtype, None, cmp,
                                    );
                                    let n = kept.len();
                                    (kept, format!("篩選完成：剩餘 {n} 個位址"))
                                },
                            );
                        }
                    }
                    if ui
                        .add_enabled(has_cands, egui::Button::new("🔄 刷新"))
                        .on_hover_text("重讀目前所有候選位址的最新數值")
                        .clicked()
                    {
                        self.start_mem_bg_op(
                            ui.ctx(),
                            false,
                            false,
                            "⏳ 背景刷新候選位址數值中...",
                            move |hproc, vtype, prev| {
                                let refreshed =
                                    MemoryScanner::run_refresh_on_handle(&hproc, prev, vtype);
                                let n = refreshed.len();
                                (refreshed, format!("🔄 已刷新 {n} 個位址數值"))
                            },
                        );
                    }
                    if ui
                        .add_enabled(
                            !self.mem_scanning && !self.mem_prev_candidates.is_empty(),
                            egui::Button::new("↩ 復原"),
                        )
                        .on_hover_text("還原上一次篩選前的候選位址清單")
                        .clicked()
                    {
                        let prev = std::mem::take(&mut self.mem_prev_candidates);
                        let n = prev.len();
                        if let Some(sc) = self.mem_scanner.as_mut() {
                            sc.candidates = prev;
                        }
                        self.mem_status = format!("↩ 已復原上一步（共 {n} 個候選位址）");
                    }
                });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                // Row 3: Write / Freeze Parameters & Status
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("寫入 / 鎖定")
                            .size(12.5)
                            .strong()
                            .color(STEAM_BLUE),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.mem_write_input)
                            .hint_text("目標數值")
                            .desired_width(100.0),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.mem_freeze_label)
                            .hint_text("備註 / 書籤名稱")
                            .desired_width(120.0),
                    );

                    let cand_cnt = self
                        .mem_scanner
                        .as_ref()
                        .map(|s| s.candidates.len())
                        .unwrap_or(0);
                    if ui
                        .add_enabled(
                            !self.mem_scanning && (1..=50).contains(&cand_cnt),
                            egui::Button::new(format!("✏ 批次寫入全部 ({cand_cnt})")),
                        )
                        .on_hover_text("僅在候選位址 ≤ 50 筆時啟用，一次將所有候選位址寫入指定數值")
                        .clicked()
                    {
                        if let (Some(sc), Ok(v)) = (
                            self.mem_scanner.as_ref(),
                            self.mem_write_input.trim().parse::<f64>(),
                        ) {
                            if !v.is_finite() {
                                self.mem_status = "⚠ 請輸入有限數字".to_string();
                            } else {
                                let addrs: Vec<usize> =
                                    sc.candidates.iter().map(|c| c.address).collect();
                                let ok_cnt = sc.write_many(&addrs, v, None);
                                self.mem_status =
                                    format!("✅ 已批次寫入 {ok_cnt}/{} 筆 = {v}", addrs.len());
                            }
                        } else {
                            self.mem_status = "⚠ 請輸入有效數字".to_string();
                        }
                    }
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(&self.mem_status)
                        .size(12.0)
                        .color(toast_color(&self.mem_status)),
                );
            });
        ui.add_space(10.0);

        let mut write_addr: Option<usize> = None;
        let mut freeze_addr: Option<usize> = None;
        let mut unfreeze_addr: Option<usize> = None;

        let total_cands = self
            .mem_scanner
            .as_ref()
            .map(|s| s.candidates.len())
            .unwrap_or(0);
        let frozen_cnt = self
            .mem_scanner
            .as_ref()
            .map(|sc| sc.frozen_count())
            .unwrap_or(0);
        let card_h = (ui.available_height() - 4.0).max(200.0);

        ui.columns(2, |cols| {
            // Left Column Card: Scan Results
            Frame::none()
                .fill(BG_PANEL)
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::same(10.0))
                .show(&mut cols[0], |ui| {
                    ui.set_height((card_h - 20.0).max(160.0));
                    ui.label(
                        RichText::new(format!("📋 掃描結果（共 {total_cands} 筆）"))
                            .size(13.0)
                            .strong()
                            .color(STEAM_BLUE),
                    );
                    ui.add_space(6.0);
                    let row_h = 26.0;
                    ScrollArea::vertical()
                        .id_salt("mem_res_scroll")
                        .auto_shrink([false, false])
                        .show_rows(ui, row_h, total_cands, |ui, row_range| {
                            if let Some(sc) = self.mem_scanner.as_ref() {
                                for idx in row_range {
                                    let Some(c) = sc.candidates.get(idx) else {
                                        continue;
                                    };
                                    ui.push_id(c.address, |ui| {
                                        let bg = if idx % 2 == 0 {
                                            Color32::from_rgb(24, 31, 40)
                                        } else {
                                            Color32::from_rgb(29, 37, 48)
                                        };
                                        Frame::none()
                                            .fill(bg)
                                            .inner_margin(Margin::symmetric(6.0, 2.0))
                                            .show(ui, |ui| {
                                                ui.set_min_height(row_h - 4.0);
                                                ui.horizontal(|ui| {
                                                    ui.monospace(format!("0x{:012X}", c.address));
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{}",
                                                            c.current_value
                                                        ))
                                                        .color(STEAM_BLUE),
                                                    );
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            if ui.button("❄ 鎖定").clicked() {
                                                                freeze_addr = Some(c.address);
                                                            }
                                                            if ui.button("✏ 寫入").clicked() {
                                                                write_addr = Some(c.address);
                                                            }
                                                            if game.is_some()
                                                                && ui
                                                                    .small_button("⭐")
                                                                    .on_hover_text(
                                                                        "加入本遊戲記憶體位址書籤",
                                                                    )
                                                                    .clicked()
                                                            {
                                                                add_bookmark_addr = Some(c.address);
                                                            }
                                                        },
                                                    );
                                                });
                                            });
                                    });
                                }
                            }
                        });
                });

            // Right Column Card: Clean Tab Switcher (Frozen | Bookmarks)
            Frame::none()
                .fill(BG_PANEL)
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::same(10.0))
                .show(&mut cols[1], |ui| {
                    ui.set_height((card_h - 20.0).max(160.0));
                    ui.horizontal(|ui| {
                        let frz_active = self.mem_right_tab == MemRightTab::Frozen;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("❄ 已鎖定 ({frozen_cnt})"))
                                        .size(12.5)
                                        .strong()
                                        .color(if frz_active { Color32::WHITE } else { TEXT_MUTED }),
                                )
                                .fill(if frz_active { ACCENT_BLUE } else { BG_CARD })
                                .rounding(Rounding::same(5.0)),
                            )
                            .clicked()
                        {
                            self.mem_right_tab = MemRightTab::Frozen;
                        }
                        if game.is_some() {
                            let bm_active = self.mem_right_tab == MemRightTab::Bookmarks;
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!(
                                            "⭐ 位址書籤 ({})",
                                            self.mem_bookmarks.len()
                                        ))
                                        .size(12.5)
                                        .strong()
                                        .color(if bm_active { Color32::WHITE } else { TEXT_MUTED }),
                                    )
                                    .fill(if bm_active { ACCENT_BLUE } else { BG_CARD })
                                    .rounding(Rounding::same(5.0)),
                                )
                                .clicked()
                            {
                                self.mem_right_tab = MemRightTab::Bookmarks;
                            }
                        }
                        if game.is_some()
                            && self.mem_right_tab == MemRightTab::Bookmarks
                            && !self.mem_bookmarks.is_empty()
                        {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add_enabled(
                                        self.mem_scanner.is_some(),
                                        egui::Button::new("🔄 讀取數值"),
                                    )
                                    .clicked()
                                {
                                    refresh_bookmarks = true;
                                }
                            });
                        }
                    });
                    ui.add_space(6.0);

                    if self.mem_right_tab == MemRightTab::Frozen || game.is_none() {
                        let frozen_list = self
                            .mem_scanner
                            .as_ref()
                            .map(|sc| sc.frozen_list())
                            .unwrap_or_default();
                        ui.label(
                            RichText::new("每 100ms 強制維持鎖定值，遊戲關閉即自動停止")
                                .size(11.0)
                                .color(TEXT_MUTED),
                        );
                        ui.add_space(4.0);
                        ScrollArea::vertical()
                            .id_salt("mem_frz_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if frozen_list.is_empty() {
                                    ui.label(
                                        RichText::new("（尚無鎖定項目，點擊左側 ❄ 鎖定加入）")
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    );
                                } else {
                                    egui::Grid::new("mem_frz_grid")
                                        .striped(true)
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new("位址").strong().color(STEAM_BLUE),
                                            );
                                            ui.label(
                                                RichText::new("鎖定值").strong().color(STEAM_BLUE),
                                            );
                                            ui.label(
                                                RichText::new("備註").strong().color(STEAM_BLUE),
                                            );
                                            ui.label(
                                                RichText::new("操作").strong().color(STEAM_BLUE),
                                            );
                                            ui.end_row();
                                            for (addr, entry) in &frozen_list {
                                                ui.monospace(format!("0x{addr:012X}"));
                                                ui.label(format!("{}", entry.value));
                                                ui.label(&entry.label);
                                                if ui.button("解鎖").clicked() {
                                                    unfreeze_addr = Some(*addr);
                                                }
                                                ui.end_row();
                                            }
                                        });
                                }
                            });
                    } else {
                        ui.label(
                            RichText::new(
                                "⚠ 僅記錄當次執行位址；遊戲重啟後可能因 ASLR 失效，寫入前請先按「讀取數值」確認",
                            )
                            .size(11.0)
                            .color(TEXT_MUTED),
                        );
                        ui.add_space(4.0);
                        ScrollArea::vertical()
                            .id_salt("mem_bm_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if self.mem_bookmarks.is_empty() {
                                    ui.label(
                                        RichText::new("（點擊左側掃描結果的 ⭐ 即可儲存常用位址）")
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    );
                                } else {
                                    egui::Grid::new("mem_bm_grid")
                                        .striped(true)
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new("位址").strong().color(STEAM_BLUE),
                                            );
                                            ui.label(
                                                RichText::new("型別/值").strong().color(STEAM_BLUE),
                                            );
                                            ui.label(
                                                RichText::new("標籤").strong().color(STEAM_BLUE),
                                            );
                                            ui.label(
                                                RichText::new("操作").strong().color(STEAM_BLUE),
                                            );
                                            ui.end_row();
                                            for (bi, bm) in self.mem_bookmarks.iter().enumerate() {
                                                let vt = ScanValueType::from_str_key(&bm.value_type);
                                                let val_txt = self
                                                    .mem_bookmark_vals
                                                    .get(bi)
                                                    .and_then(|v| *v)
                                                    .map(|v| format!("{} = {v}", bm.value_type))
                                                    .unwrap_or_else(|| bm.value_type.clone());
                                                ui.monospace(format!("0x{:012X}", bm.address));
                                                ui.label(val_txt);
                                                ui.label(&bm.label);
                                                ui.horizontal(|ui| {
                                                    if ui
                                                        .add_enabled(
                                                            self.mem_scanner.is_some(),
                                                            egui::Button::new("✏"),
                                                        )
                                                        .on_hover_text("套用上方寫入值")
                                                        .clicked()
                                                    {
                                                        write_bm = Some((bi, bm.address, vt));
                                                    }
                                                    if ui
                                                        .add_enabled(
                                                            self.mem_scanner.is_some(),
                                                            egui::Button::new("❄"),
                                                        )
                                                        .on_hover_text("鎖定為上方寫入值")
                                                        .clicked()
                                                    {
                                                        freeze_bm = Some((
                                                            bm.address,
                                                            vt,
                                                            bm.label.clone(),
                                                        ));
                                                    }
                                                    if ui.small_button("🗑").clicked() {
                                                        del_bookmark_idx = Some(bi);
                                                    }
                                                });
                                                ui.end_row();
                                            }
                                        });
                                }
                            });
                    }
                });
        });

        if refresh_bookmarks {
            if let Some(sc) = self.mem_scanner.as_ref() {
                self.mem_bookmark_vals = self
                    .mem_bookmarks
                    .iter()
                    .map(|bm| {
                        let vt = ScanValueType::from_str_key(&bm.value_type);
                        sc.read_value(bm.address, Some(vt))
                    })
                    .collect();
                self.mem_status = "🔄 已更新所有書籤的即時記憶體數值".to_string();
            }
        }
        if let (Some(addr), Some(g)) = (add_bookmark_addr, game) {
            if self.mem_bookmarks.iter().any(|b| b.address == addr) {
                self.mem_status = format!("⚠ 0x{addr:X} 已在書籤清單中");
            } else {
                let lbl = {
                    let t = self.mem_freeze_label.trim();
                    if t.is_empty() || t == "鎖定數值" {
                        format!("Addr_{addr:X}")
                    } else {
                        t.to_string()
                    }
                };
                let vt_str = self
                    .mem_scanner
                    .as_ref()
                    .map(|s| s.value_type.to_str_key())
                    .unwrap_or_else(|| self.mem_val_type.to_str_key());
                self.mem_bookmarks.push(MemoryBookmark {
                    label: lbl,
                    address: addr,
                    value_type: vt_str.to_string(),
                });
                self.mem_bookmark_vals.push(None);
                self.mem_right_tab = MemRightTab::Bookmarks;
                match save_game_bookmarks(&g.name, &self.mem_bookmarks) {
                    Ok(()) => self.mem_status = format!("⭐ 已加入位址書籤 0x{addr:X}"),
                    Err(e) => self.mem_status = format!("⚠ 書籤僅暫存於記憶體（寫檔失敗: {e}）"),
                }
            }
        }
        if let (Some(bi), Some(g)) = (del_bookmark_idx, game) {
            if bi < self.mem_bookmarks.len() {
                let removed = self.mem_bookmarks.remove(bi);
                if bi < self.mem_bookmark_vals.len() {
                    self.mem_bookmark_vals.remove(bi);
                }
                match save_game_bookmarks(&g.name, &self.mem_bookmarks) {
                    Ok(()) => self.mem_status = format!("🗑 已移除書籤 0x{:X}", removed.address),
                    Err(e) => self.mem_status = format!("⚠ 書籤寫檔失敗: {e}"),
                }
            }
        }
        if let (Some((bi, addr, vt)), Some(sc)) = (write_bm, self.mem_scanner.as_ref()) {
            if let Some(v) = self
                .mem_write_input
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
            {
                if sc.write_value(addr, v, Some(vt)) {
                    if let Some(slot) = self.mem_bookmark_vals.get_mut(bi) {
                        *slot = sc.read_value(addr, Some(vt));
                    }
                    self.mem_status = format!("✅ 已寫入書籤 0x{addr:X} = {v}");
                } else {
                    self.mem_status = format!("❌ 寫入書籤 0x{addr:X} 失敗");
                }
            } else {
                self.mem_status = "⚠ 請輸入有效有限數字".to_string();
            }
        }
        if let (Some((addr, vt, lbl)), Some(sc)) = (freeze_bm, self.mem_scanner.as_ref()) {
            if let Some(v) = self
                .mem_write_input
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
            {
                if sc.freeze_address(addr, v, lbl, Some(vt)) {
                    self.mem_status = format!("❄ 已鎖定書籤 0x{addr:X} = {v}");
                } else {
                    self.mem_status = format!("❌ 鎖定書籤 0x{addr:X} 失敗");
                }
            } else {
                self.mem_status = "⚠ 請輸入有效有限數字".to_string();
            }
        }

        if let (Some(addr), Some(sc)) = (write_addr, self.mem_scanner.as_ref()) {
            if let Some(v) = self
                .mem_write_input
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
            {
                if sc.write_value(addr, v, None) {
                    self.mem_status = format!("✅ 已寫入 0x{addr:X} = {v}");
                } else {
                    self.mem_status = format!("❌ 寫入 0x{addr:X} 失敗");
                }
            } else {
                self.mem_status = "⚠ 請輸入有效有限數字".to_string();
            }
        }
        if let (Some(addr), Some(sc)) = (freeze_addr, self.mem_scanner.as_ref()) {
            if let Some(v) = self
                .mem_write_input
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
            {
                if sc.freeze_address(addr, v, self.mem_freeze_label.clone(), None) {
                    self.mem_right_tab = MemRightTab::Frozen;
                    self.mem_status = format!("❄ 已鎖定 0x{addr:X} = {v}");
                } else {
                    self.mem_status =
                        format!("❌ 鎖定 0x{addr:X} 失敗（數值超出型別範圍或無法寫入）");
                }
            } else {
                self.mem_status = "⚠ 請輸入有效有限數字".to_string();
            }
        }
        if let (Some(addr), Some(sc)) = (unfreeze_addr, self.mem_scanner.as_ref()) {
            sc.unfreeze_address(addr);
            self.mem_status = format!("已解除鎖定 0x{addr:X}");
        }
    }

    fn render_cover_modal(&mut self, ctx: &egui::Context) {
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut applied_cover: Option<(String, PathBuf)> = None;
        let bg_tx = self.bg_tx.clone();

        if let Some(modal) = self.cover_modal.as_mut() {
            let title_src = if modal.folder_display.is_empty() {
                modal.meta_key.as_str()
            } else {
                modal.folder_display.as_str()
            };
            let short_name = truncate_chars(title_src, 26);
            egui::Window::new(format!("🖼 更換封面 — {short_name}"))
                .id(egui::Id::new("cover_modal_win"))
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(480.0);
                    ui.horizontal(|ui| {
                        if ui.button("📋 從剪貼簿讀取 (圖片或網址)").clicked() {
                            modal.status_msg = "⏳ 正在背景讀取剪貼簿...".to_string();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            thread::spawn(move || {
                                let result = grab_image_from_clipboard()
                                    .map(|(img, desc)| (img, format!("✅ 已讀取{desc}")))
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::CoverPreviewReady {
                                    meta_key: mkey,
                                    result,
                                });
                                rctx.request_repaint();
                            });
                        }
                        if ui.button("📂 選擇本機圖片...").clicked() {
                            if let Some(p) = rfd::FileDialog::new()
                                .add_filter("Images", &["png", "jpg", "jpeg", "webp", "bmp"])
                                .pick_file()
                            {
                                match set_custom_cover_from_file(&modal.meta_key, &p) {
                                    Ok(dst) => {
                                        applied_cover = Some((modal.meta_key.clone(), dst));
                                        close_modal = true;
                                    }
                                    Err(e) => modal.status_msg = format!("❌ {e}"),
                                }
                            }
                        }
                    });

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("編號：");
                        let code_resp = ui.add(
                            egui::TextEdit::singleline(&mut modal.code_input)
                                .hint_text("RJ / VJ / RA / Steam ID 或貼上網址")
                                .desired_width(210.0),
                        );
                        if code_resp.changed() && has_extra_url_or_noise(&modal.code_input) {
                            let clean = extract_any_store_code(&modal.code_input);
                            if !clean.is_empty() {
                                modal.code_input = clean;
                            }
                        }
                        if ui.button("🖼 抓取第一個預覽圖").clicked() {
                            let clean = extract_any_store_code(&modal.code_input);
                            if !clean.is_empty() {
                                modal.code_input = clean;
                            }
                            let code = modal.code_input.trim().to_ascii_uppercase();
                            modal.status_msg = format!("⏳ 正在背景抓取 {code} 預覽圖...");
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            thread::spawn(move || {
                                let result = fetch_cover_image_by_code(&code)
                                    .map(|img| {
                                        (
                                            img,
                                            format!("✅ 已抓取 {code} 第一個預覽圖，點擊下方套用"),
                                        )
                                    })
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::CoverPreviewReady {
                                    meta_key: mkey,
                                    result,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("網址：");
                        ui.add(
                            egui::TextEdit::singleline(&mut modal.url_input)
                                .hint_text("貼上圖片網址 / DLsite 作品頁 / Steam 商店頁")
                                .desired_width(320.0),
                        );
                        if ui.button("🌐 下載預覽").clicked() {
                            let url = modal.url_input.clone();
                            modal.status_msg = "⏳ 正在背景下載圖片預覽...".to_string();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            thread::spawn(move || {
                                let result = fetch_cover_image_from_url(&url)
                                    .map(|img| (img, "✅ 下載成功，點擊下方套用".to_string()))
                                    .map_err(|e| format!("❌ {e}"));
                                let _ = tx.send(BgEvent::CoverPreviewReady {
                                    meta_key: mkey,
                                    result,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });

                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(&modal.status_msg)
                            .size(12.0)
                            .color(toast_color(&modal.status_msg)),
                    );

                    if let Some(tex) = &modal.preview_tex {
                        ui.add_space(6.0);
                        let sz = Vec2::new(320.0, 200.0);
                        let uv = aspect_cover_uv(tex.size_vec2(), sz);
                        ui.add(
                            egui::Image::new((tex.id(), sz))
                                .uv(uv)
                                .rounding(Rounding::same(6.0)),
                        );
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if let Some(img) = &modal.pending_img {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("✅ 套用為封面").color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(22, 163, 74)),
                                )
                                .clicked()
                            {
                                match set_custom_cover_from_image(&modal.meta_key, img) {
                                    Ok(dst) => {
                                        applied_cover = Some((modal.meta_key.clone(), dst));
                                        close_modal = true;
                                    }
                                    Err(e) => modal.status_msg = format!("❌ 儲存失敗: {e}"),
                                }
                            }
                        }
                        if ui.button("關閉").clicked() {
                            close_modal = true;
                        }
                    });
                });
        }

        if let Some((mkey, dst)) = applied_cover {
            let mut warn_msg: Option<String> = None;
            if !self.metadata_load_blocked {
                if let Some(uentry) = self.find_unified_entry(&mkey).cloned() {
                    let meta_entry = materialize_meta_from_entry(&mut self.metadata, &uentry);
                    if let Some(fname) = dst.file_name().and_then(|s| s.to_str()) {
                        meta_entry.custom_cover = fname.to_string();
                    }
                    if let Err(e) = self.persist_metadata() {
                        warn_msg = Some(format!("⚠ 封面已儲存，但更新清單失敗: {e}"));
                    }
                } else if let Some(meta_entry) = self.metadata.get_mut(&mkey) {
                    if let Some(fname) = dst.file_name().and_then(|s| s.to_str()) {
                        meta_entry.custom_cover = fname.to_string();
                    }
                    if let Err(e) = self.persist_metadata() {
                        warn_msg = Some(format!("⚠ 封面已儲存，但更新清單失敗: {e}"));
                    }
                } else {
                    warn_msg = Some(
                        "⚠ 封面已儲存，但遊戲清單已重整且找不到對應條目（未寫入中繼資料）"
                            .to_string(),
                    );
                }
            }
            self.invalidate_cover(&mkey, dst);
            self.rebuild_unified_library();
            let disp = self
                .find_unified_entry(&mkey)
                .map(|e| e.display_name.clone())
                .unwrap_or_else(|| get_game_display_info(&mkey, &self.metadata).0);
            self.status_toast = warn_msg.unwrap_or_else(|| format!("✅ 已更新「{disp}」封面"));
        }
        if close_modal {
            if let Some(mut modal) = self.cover_modal.take() {
                if let Some(old) = modal.preview_tex.take() {
                    self.retired_textures.push((3, old));
                }
            }
        }
    }

    fn render_meta_modal(&mut self, ctx: &egui::Context) {
        struct MetaSaveReq {
            meta_key: String,
            display_name: String,
            rj_code: String,
            ra_code: String,
            steam_id: String,
            release_date: String,
            source: String,
            collections_input: String,
            rating_val: Option<u8>,
            notes_input: String,
            install_path_input: String,
            exe_path_input: String,
        }

        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut save_req: Option<MetaSaveReq> = None;
        let mut full_fetch_req: Option<(String, String, String, String)> = None;
        let mut local_tags_req: Option<String> = None;
        let mut unbind_req: Option<String> = None;
        let is_fetching = self.is_full_fetching;
        let bg_tx = self.bg_tx.clone();
        let lib_roots = self.library_roots.clone();

        if let Some(modal) = self.meta_modal.as_mut() {
            egui::Window::new("✏ 編輯遊戲資訊與來源")
                .id(egui::Id::new("meta_modal_win"))
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(540.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "識別鍵：{}  |  資料夾：{}",
                                modal.meta_key, modal.folder_display
                            ))
                            .size(12.0)
                            .color(TEXT_MUTED),
                        )
                        .truncate(),
                    );
                    ui.add_space(6.0);
                    let mut rj_changed = false;
                    let mut ra_changed = false;
                    let mut steam_changed = false;
                    let lbl_w = 98.0;
                    let field_w = 260.0;
                    let full_field_w = 400.0;
                    let btn_w = 132.0;
                    let row_h = 25.0;

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("顯示名稱："));
                        ui.add_sized(
                            [full_field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.display_name)
                                .vertical_align(Align::Center),
                        );
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("RJ / VJ 編號："));
                        let rj_resp = ui.add_sized(
                            [field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.rj_code)
                                .hint_text("RJ399541 或貼上 DLsite 網址")
                                .vertical_align(Align::Center),
                        );
                        rj_changed = rj_resp.changed();
                        if ui
                            .add(
                                egui::Button::new("🔍 DLsite 抓標題")
                                    .min_size(Vec2::new(btn_w, row_h)),
                            )
                            .clicked()
                        {
                            let clean = normalize_rj_code(&modal.rj_code);
                            if !clean.is_empty() {
                                modal.rj_code = clean;
                            }
                            let rj = modal.rj_code.clone();
                            let need_rd = modal.release_date.trim().is_empty();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = "⏳ 正在背景從 DLsite 抓取標題...".to_string();
                            thread::spawn(move || {
                                let (title, rd) =
                                    fetch_dlsite_title_release_by_rj(&rj).unwrap_or((None, None));
                                let release_date = if need_rd { rd } else { None };
                                let status = if title.is_some() || release_date.is_some() {
                                    "✅ 已從 DLsite 抓回繁中/日文標題".to_string()
                                } else {
                                    "⚠ 無法從 DLsite 抓取標題，請檢查 RJ 編號".to_string()
                                };
                                let _ = tx.send(BgEvent::MetaFieldFetched {
                                    meta_key: mkey,
                                    title,
                                    release_date,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("RA 編號："));
                        let ra_resp = ui.add_sized(
                            [field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.ra_code)
                                .hint_text("RA25069898 或貼上 072 網址")
                                .vertical_align(Align::Center),
                        );
                        ra_changed = ra_resp.changed();
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("Steam ID："));
                        let steam_resp = ui.add_sized(
                            [field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.steam_id)
                                .hint_text("AppID 或貼上 Steam 網址")
                                .vertical_align(Align::Center),
                        );
                        steam_changed = steam_resp.changed();
                        if ui
                            .add(
                                egui::Button::new("🔍 Steam 抓標題")
                                    .min_size(Vec2::new(btn_w, row_h)),
                            )
                            .clicked()
                        {
                            let clean = normalize_steam_id(&modal.steam_id);
                            if !clean.is_empty() {
                                modal.steam_id = clean;
                            }
                            let sid = modal.steam_id.clone();
                            let rj = modal.rj_code.clone();
                            let ra = modal.ra_code.clone();
                            let need_rd = modal.release_date.trim().is_empty();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = "⏳ 正在背景從 Steam 抓取標題...".to_string();
                            thread::spawn(move || {
                                let (title, steam_rd) =
                                    fetch_steam_title_release_by_id(&sid).unwrap_or((None, None));
                                let release_date =
                                    if need_rd && (title.is_some() || steam_rd.is_some()) {
                                        if !rj.is_empty() || !ra.is_empty() {
                                            fetch_release_date_with_source(&rj, &ra, "")
                                                .map(|(d, _)| d)
                                                .or(steam_rd)
                                        } else {
                                            steam_rd
                                        }
                                    } else {
                                        None
                                    };
                                let status = if title.is_some() {
                                    "✅ 已從 Steam 抓回繁中/官方標題".to_string()
                                } else {
                                    "⚠ 無法從 Steam 抓取標題，請檢查 AppID".to_string()
                                };
                                let _ = tx.send(BgEvent::MetaFieldFetched {
                                    meta_key: mkey,
                                    title,
                                    release_date,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("上市日期："));
                        ui.add_sized(
                            [field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.release_date)
                                .hint_text("YYYY-MM-DD，例如 2024-05-18")
                                .vertical_align(Align::Center),
                        );
                        if ui
                            .add(
                                egui::Button::new("📅 商店抓上市日")
                                    .min_size(Vec2::new(btn_w, row_h)),
                            )
                            .on_hover_text("多平台優先順序：DLsite > 072Project > Steam")
                            .clicked()
                        {
                            let rj = modal.rj_code.clone();
                            let ra = modal.ra_code.clone();
                            let sid = modal.steam_id.clone();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = "⏳ 正在背景查詢商店上市日期...".to_string();
                            thread::spawn(move || {
                                let (release_date, status) = match fetch_release_date_with_source(
                                    &rj, &ra, &sid,
                                ) {
                                    Some((d, src)) => (
                                        Some(d.clone()),
                                        format!("✅ 已從 {src} 抓回上市日期：{d}"),
                                    ),
                                    None => (
                                        None,
                                        "⚠ 無法從商店取得上市日期（請確認 RJ / RA / Steam 編號）"
                                            .to_string(),
                                    ),
                                };
                                let _ = tx.send(BgEvent::MetaFieldFetched {
                                    meta_key: mkey,
                                    title: None,
                                    release_date,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });
                    auto_extract_store_inputs(
                        &mut modal.rj_code,
                        &mut modal.ra_code,
                        &mut modal.steam_id,
                        &mut modal.status_msg,
                        rj_changed,
                        ra_changed,
                        steam_changed,
                    );
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("遊戲來源："));
                        for opt in ["自動", "DLsite", "Steam", "072", "其他"] {
                            let active = modal.source == opt;
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(opt).size(12.0).color(if active {
                                            Color32::WHITE
                                        } else {
                                            TEXT_MUTED
                                        }),
                                    )
                                    .fill(if active {
                                        Color32::from_rgb(79, 70, 229)
                                    } else {
                                        BG_CARD
                                    }),
                                )
                                .clicked()
                            {
                                modal.source = opt.to_string();
                            }
                        }
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("收藏分類："));
                        ui.add_sized(
                            [full_field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.collections_input)
                                .hint_text("以逗號分隔，例如：最愛, 本週待玩")
                                .vertical_align(Align::Center),
                        );
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("個人評分："));
                        let none_active = modal.rating_val.is_none();
                        if ui
                            .add(
                                egui::Button::new(RichText::new("未評分").size(12.0).color(
                                    if none_active {
                                        Color32::WHITE
                                    } else {
                                        TEXT_MUTED
                                    },
                                ))
                                .fill(if none_active {
                                    ACCENT_BLUE
                                } else {
                                    BG_CARD
                                }),
                            )
                            .clicked()
                        {
                            modal.rating_val = None;
                        }
                        for star in 1u8..=5u8 {
                            let active = modal.rating_val == Some(star);
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!("★ {star}")).size(12.0).color(
                                            if active { Color32::WHITE } else { PLAYED_GOLD },
                                        ),
                                    )
                                    .fill(if active {
                                        Color32::from_rgb(180, 83, 9)
                                    } else {
                                        BG_CARD
                                    }),
                                )
                                .clicked()
                            {
                                modal.rating_val = Some(star);
                            }
                        }
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("安裝資料夾："));
                        ui.add_sized(
                            [field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.install_path_input)
                                .hint_text("本地遊戲資料夾完整路徑（可留空）")
                                .vertical_align(Align::Center),
                        );
                        if ui.button("📂 瀏覽").clicked() {
                            if let Some(dir) = rfd::FileDialog::new()
                                .set_title("選擇本地安裝資料夾")
                                .pick_folder()
                            {
                                modal.install_path_input = dir.display().to_string();
                            }
                        }
                        let inst_trimmed = modal.install_path_input.trim();
                        if !inst_trimmed.is_empty() {
                            let inst_path = Path::new(inst_trimmed);
                            let inside_auto =
                                Self::is_folder_inside_library_roots(inst_path, &lib_roots)
                                    && detect_single_game(inst_path).engine != "Unknown";
                            if ui
                                .add_enabled(!inside_auto, egui::Button::new("🔓 解除"))
                                .on_disabled_hover_text(
                                    "此資料夾位於遊戲庫根目錄下，無法手動解除綁定",
                                )
                                .clicked()
                            {
                                unbind_req = Some(modal.meta_key.clone());
                            }
                        }
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("執行檔路徑："));
                        ui.add_sized(
                            [field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.exe_path_input)
                                .hint_text("指定啟動 .exe 完整路徑（可留空自動偵測）")
                                .vertical_align(Align::Center),
                        );
                        if ui.button("🎯 選擇 EXE").clicked() {
                            let mut dlg = rfd::FileDialog::new()
                                .set_title("選擇遊戲主執行檔")
                                .add_filter("Executable", &["exe"]);
                            let inst_dir = Path::new(modal.install_path_input.trim());
                            if inst_dir.is_dir() {
                                dlg = dlg.set_directory(inst_dir);
                            }
                            if let Some(exe) = dlg.pick_file() {
                                modal.exe_path_input = exe.display().to_string();
                            }
                        }
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("個人筆記："));
                        ui.add_sized(
                            [full_field_w, 54.0],
                            egui::TextEdit::multiline(&mut modal.notes_input)
                                .desired_rows(2)
                                .hint_text("備註、攻略提示或存檔說明..."),
                        );
                    });

                    if !modal.status_msg.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&modal.status_msg)
                                .size(12.0)
                                .color(toast_color(&modal.status_msg)),
                        );
                    }

                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button("🏷 取得標籤 (本地)")
                            .on_hover_text("100% 離線比對本地整理清單、metadata 與封面索引")
                            .clicked()
                        {
                            local_tags_req = Some(modal.meta_key.clone());
                        }
                        let fetch_all_btn = egui::Button::new(
                            RichText::new(if is_fetching {
                                "⏳ 一鍵抓取中..."
                            } else {
                                "⚡ 一鍵抓全部 (標題+標籤+封面)"
                            })
                            .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(13, 148, 136));
                        if ui
                            .add_enabled(!is_fetching, fetch_all_btn)
                            .on_hover_text("以 DLsite 為主一鍵抓取標題、標籤、封面與上市日")
                            .clicked()
                        {
                            full_fetch_req = Some((
                                modal.meta_key.clone(),
                                modal.rj_code.clone(),
                                modal.ra_code.clone(),
                                modal.steam_id.clone(),
                            ));
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new("💾 儲存").color(Color32::WHITE))
                                    .fill(ACCENT_BLUE),
                            )
                            .clicked()
                        {
                            save_req = Some(MetaSaveReq {
                                meta_key: modal.meta_key.clone(),
                                display_name: modal.display_name.clone(),
                                rj_code: modal.rj_code.clone(),
                                ra_code: modal.ra_code.clone(),
                                steam_id: modal.steam_id.clone(),
                                release_date: modal.release_date.clone(),
                                source: modal.source.clone(),
                                collections_input: modal.collections_input.clone(),
                                rating_val: modal.rating_val,
                                notes_input: modal.notes_input.clone(),
                                install_path_input: modal.install_path_input.clone(),
                                exe_path_input: modal.exe_path_input.clone(),
                            });
                            close_modal = true;
                        }
                        if ui.button("取消").clicked() {
                            close_modal = true;
                        }
                    });
                });
        }

        if let Some(mkey) = unbind_req {
            match self.unbind_install_folder_for_entry(&mkey) {
                Ok(()) => {
                    if let Some(m) = self.meta_modal.as_mut() {
                        if m.meta_key == mkey {
                            m.install_path_input.clear();
                            m.exe_path_input.clear();
                            m.status_msg = "🔓 已解除本地安裝綁定".to_string();
                        }
                    }
                }
                Err(e) => {
                    if let Some(m) = self.meta_modal.as_mut() {
                        if m.meta_key == mkey {
                            m.status_msg = format!("⚠ {e}");
                        }
                    }
                }
            }
        }

        if let Some(mkey) = local_tags_req {
            match self.acquire_local_tags_for_entry(&mkey) {
                Ok(cnt) => {
                    let msg = self.status_toast.clone();
                    let updated_entry = self.find_unified_entry(&mkey).cloned();
                    if let Some(m) = self.meta_modal.as_mut() {
                        if m.meta_key == mkey {
                            if let Some(u) = updated_entry {
                                if m.rj_code.trim().is_empty() && !u.rj.is_empty() {
                                    m.rj_code = u.rj;
                                }
                                if m.ra_code.trim().is_empty() && !u.ra.is_empty() {
                                    m.ra_code = u.ra;
                                }
                                if m.steam_id.trim().is_empty() && !u.steam_id.is_empty() {
                                    m.steam_id = u.steam_id;
                                }
                            }
                            m.status_msg = if cnt > 0 {
                                msg
                            } else {
                                "ℹ 本地未發現新標籤（已比對整理清單／metadata／封面索引）"
                                    .to_string()
                            };
                        }
                    }
                }
                Err(e) => {
                    if let Some(m) = self.meta_modal.as_mut() {
                        if m.meta_key == mkey {
                            m.status_msg = format!("❌ {e}");
                        }
                    }
                }
            }
        }

        if let Some((mkey, rj, ra, sid)) = full_fetch_req {
            self.start_full_store_fetch(ctx, mkey, rj, ra, sid);
        }

        if let Some(req) = save_req {
            match self.apply_meta_modal_save(
                &req.meta_key,
                &req.display_name,
                &req.rj_code,
                &req.ra_code,
                &req.steam_id,
                &req.release_date,
                &req.source,
                &req.collections_input,
                req.rating_val,
                &req.notes_input,
                &req.install_path_input,
                &req.exe_path_input,
            ) {
                Ok(msg) => {
                    self.status_toast = msg;
                }
                Err(err) => {
                    self.status_toast = err.clone();
                    if let Some(m) = self.meta_modal.as_mut() {
                        m.status_msg = err;
                    }
                    close_modal = false;
                }
            }
        }
        if close_modal {
            self.meta_modal = None;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_meta_modal_save(
        &mut self,
        meta_key: &str,
        display_name: &str,
        rj_code: &str,
        ra_code: &str,
        steam_id: &str,
        release_date: &str,
        source: &str,
        collections_input: &str,
        rating_val: Option<u8>,
        notes_input: &str,
        install_path_input: &str,
        exe_path_input: &str,
    ) -> Result<String, String> {
        if self.metadata_load_blocked {
            return Err(
                "❌ 啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定寫入".to_string(),
            );
        }
        let uentry_opt = self.find_unified_entry(meta_key).cloned();
        if uentry_opt.is_none() && !self.metadata.contains_key(meta_key) {
            return Err(
                "⚠ 遊戲清單已重整，找不到對應條目（可能已被背景掃描合併），請重新開啟編輯視窗"
                    .to_string(),
            );
        }

        let prev_inst = uentry_opt
            .as_ref()
            .and_then(|e| {
                e.installed
                    .as_ref()
                    .map(|g| g.folder.to_string_lossy().into_owned())
            })
            .or_else(|| {
                self.metadata
                    .get(meta_key)
                    .map(|m| m.install_path.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default();
        let new_inst = install_path_input.trim().to_string();
        let new_exe = exe_path_input.trim().to_string();
        let prev_norm = normalize_path_key(Path::new(&prev_inst));
        let new_norm = normalize_path_key(Path::new(&new_inst));

        // Refuse overriding install_path on auto-scanned library_roots entries
        if let Some(auto_ig) = uentry_opt
            .as_ref()
            .and_then(|u| u.installed.as_ref())
            .filter(|ig| {
                Self::is_folder_inside_library_roots(&ig.folder, &self.library_roots)
                    && detect_single_game(&ig.folder).engine != "Unknown"
            })
        {
            if new_inst.is_empty() || new_norm != normalize_path_key(&auto_ig.folder) {
                return Err("⚠ 此遊戲位於遊戲庫根目錄下，無法手動覆寫安裝路徑".to_string());
            }
        }

        // Validate exe_path early before mutating any install binding or metadata
        if !new_inst.is_empty() && !new_exe.is_empty() {
            let inst_p = Path::new(&new_inst);
            if inst_p.is_dir() {
                let exe_abs = if Path::new(&new_exe).is_absolute() {
                    PathBuf::from(&new_exe)
                } else {
                    inst_p.join(&new_exe)
                };
                if !exe_abs.is_file() {
                    return Err(format!(
                        "❌ 找不到指定的執行檔（未套用變更）：{}",
                        exe_abs.display()
                    ));
                }
            }
        }

        let mut bind_warning: Option<String> = None;
        if new_inst.is_empty() {
            if !prev_inst.is_empty() {
                if Self::is_folder_inside_library_roots(Path::new(&prev_inst), &self.library_roots)
                    && detect_single_game(Path::new(&prev_inst)).engine != "Unknown"
                {
                    bind_warning = Some(
                        "⚠ 原安裝資料夾位於遊戲庫根目錄下，已保留自動偵測狀態（僅儲存其他欄位）"
                            .to_string(),
                    );
                } else {
                    if self.selected_meta_key.as_deref() == Some(meta_key) && self.save_dirty {
                        return Err(
                            "⚠ 目前存檔編輯器有未寫入的修改，請先儲存或捨棄變更後再解除綁定"
                                .to_string(),
                        );
                    }
                    if !Self::is_folder_inside_library_roots(
                        Path::new(&prev_inst),
                        &self.library_roots,
                    ) {
                        #[cfg(not(test))]
                        let _ = remove_extra_game_folder(Path::new(&prev_inst));
                        #[cfg(test)]
                        if !self.test_skip_disk_io {
                            let _ = remove_extra_game_folder(Path::new(&prev_inst));
                        }
                    }
                    if let Some(m) = self.metadata.get_mut(meta_key) {
                        clear_install_binding_fields(m);
                    }
                    self.installed_games
                        .retain(|g| normalize_path_key(&g.folder) != prev_norm);
                    if self.selected_meta_key.as_deref() == Some(meta_key) {
                        self.teardown_active_game_session();
                        self.detail_tab = DetailTab::Overview;
                    }
                }
            }
        } else {
            let inst_p = PathBuf::from(&new_inst);
            if new_norm.is_empty() {
                return Err("⚠ 無效的安裝資料夾路徑".to_string());
            }
            if [
                normalize_path_key(&app_root()),
                normalize_path_key(&sync_dir()),
            ]
            .contains(&new_norm)
                || self
                    .library_roots
                    .iter()
                    .any(|r| normalize_path_key(r) == new_norm)
            {
                return Err("⚠ 不可將整個遊戲庫根目錄或程式根目錄綁定為單一遊戲".to_string());
            }
            if let Some(conflict) = self.unified_games.iter().find(|other| {
                if other.meta_key == meta_key {
                    return false;
                }
                other
                    .installed
                    .as_ref()
                    .is_some_and(|g| normalize_path_key(&g.folder) == new_norm)
                    || self
                        .metadata
                        .get(&other.meta_key)
                        .map(|m| m.install_path.trim())
                        .filter(|s| !s.is_empty())
                        .is_some_and(|p| normalize_path_key(Path::new(p)) == new_norm)
            }) {
                return Err(format!("⚠ 此資料夾已綁定至「{}」", conflict.display_name));
            }

            if inst_p.is_dir() {
                if prev_norm != new_norm {
                    self.bind_install_folder_in_memory(meta_key, inst_p)?;
                    if self.selected_meta_key.as_deref() == Some(meta_key) {
                        self.teardown_active_game_session();
                    }
                }
            } else {
                if !prev_inst.is_empty()
                    && !Self::is_folder_inside_library_roots(
                        Path::new(&prev_inst),
                        &self.library_roots,
                    )
                {
                    #[cfg(not(test))]
                    let _ = remove_extra_game_folder(Path::new(&prev_inst));
                    #[cfg(test)]
                    if !self.test_skip_disk_io {
                        let _ = remove_extra_game_folder(Path::new(&prev_inst));
                    }
                    self.installed_games
                        .retain(|g| normalize_path_key(&g.folder) != prev_norm);
                    if self.selected_meta_key.as_deref() == Some(meta_key) {
                        self.teardown_active_game_session();
                        self.detail_tab = DetailTab::Overview;
                    }
                }
                bind_warning = Some(format!(
                    "⚠ 已儲存設定，但安裝路徑不存在於本機（狀態維持未安裝）：{}",
                    inst_p.display()
                ));
            }
        }

        let refreshed_uentry = self.find_unified_entry(meta_key).cloned();
        let meta_entry = if let Some(u) = refreshed_uentry.as_ref().or(uentry_opt.as_ref()) {
            materialize_meta_from_entry(&mut self.metadata, u)
        } else {
            self.metadata.entry(meta_key.to_string()).or_default()
        };
        meta_entry.display_name = display_name.trim().to_string();
        let clean_rj = normalize_rj_code(rj_code);
        meta_entry.rj = if !clean_rj.is_empty() {
            clean_rj
        } else if rj_code.contains("://") {
            String::new()
        } else {
            rj_code.trim().to_ascii_uppercase()
        };
        let clean_ra = normalize_ra_code(ra_code);
        meta_entry.ra = if !clean_ra.is_empty() {
            clean_ra
        } else if ra_code.contains("://") {
            String::new()
        } else {
            ra_code.trim().to_ascii_uppercase()
        };
        meta_entry.steam_id = normalize_steam_id(steam_id);
        meta_entry.release_date = normalize_release_date(release_date);
        let trimmed_src = source.trim();
        meta_entry.source = if trimmed_src == "自動" {
            String::new()
        } else {
            trimmed_src.to_string()
        };
        meta_entry.collections = normalize_collections(
            collections_input
                .split([',', '，', ';', '；'])
                .map(|s| s.to_string()),
        );
        meta_entry.rating = normalize_rating(rating_val);
        meta_entry.notes = notes_input.trim().to_string();

        if !new_inst.is_empty() {
            let inst_p = Path::new(&new_inst);
            if !inst_p.is_dir() {
                meta_entry.install_path = new_inst.clone();
                meta_entry.exe_path = new_exe;
            } else if !new_exe.is_empty() {
                let exe_abs = if Path::new(&new_exe).is_absolute() {
                    PathBuf::from(&new_exe)
                } else {
                    inst_p.join(&new_exe)
                };
                set_game_exe_path_in_memory(meta_entry, inst_p, &exe_abs);
                if let Some(ig) = self
                    .installed_games
                    .iter_mut()
                    .find(|g| normalize_path_key(&g.folder) == new_norm)
                {
                    ig.exe_path = Some(exe_abs);
                }
            } else {
                meta_entry.exe_path.clear();
                let auto_exe = detect_single_game(inst_p).exe_path;
                if let Some(ig) = self
                    .installed_games
                    .iter_mut()
                    .find(|g| normalize_path_key(&g.folder) == new_norm)
                {
                    ig.exe_path = auto_exe;
                }
            }
        }

        self.persist_metadata()
            .map_err(|e| format!("❌ 儲存資訊失敗: {e}"))?;
        self.persist_library_cache_async();
        self.rebuild_unified_library();
        if self.selected_meta_key.as_deref() == Some(meta_key) {
            if prev_norm != new_norm && !new_inst.is_empty() && Path::new(&new_inst).is_dir() {
                self.apply_selected_entry(meta_key, false);
            } else if let Some(updated) = self.find_unified_entry(meta_key).cloned() {
                self.overview_edit_key = None;
                self.sync_overview_editor_fields(&updated);
            }
        }
        Ok(bind_warning.unwrap_or_else(|| format!("✅ 已儲存資訊與來源: {}", display_name.trim())))
    }

    fn render_tag_modal(&mut self, ctx: &egui::Context) {
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut save_req: Option<(String, String, String, String, Vec<String>)> = None;
        let mut full_fetch_req: Option<(String, String, String, String)> = None;
        let mut local_tags_req: Option<String> = None;
        let is_fetching = self.is_full_fetching;
        let bg_tx = self.bg_tx.clone();

        if let Some(modal) = self.tag_modal.as_mut() {
            let existing_all: Vec<(String, usize)> =
                if self.cached_tags_version == self.data_version {
                    self.cached_all_tags.clone()
                } else {
                    collect_all_tags(&self.metadata)
                };
            let presets = [
                "已遊玩",
                "收藏",
                "遊玩中",
                "已通關",
                "全CG",
                "RPG",
                "SLG",
                "ACT",
                "純愛",
                "NTR",
                "觸手",
            ];

            let short_title = truncate_chars(&modal.display_name, 26);
            egui::Window::new(format!("🏷 編輯標籤 — {short_title}"))
                .id(egui::Id::new("tag_modal_win"))
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(560.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "識別鍵：{}  |  資料夾：{}",
                                modal.meta_key, modal.folder_display
                            ))
                            .size(12.0)
                            .color(TEXT_MUTED),
                        )
                        .truncate(),
                    );
                    ui.add_space(4.0);

                    let mut rj_changed = false;
                    let mut ra_changed = false;
                    let mut steam_changed = false;
                    ui.horizontal(|ui| {
                        ui.label("RJ / VJ 編號：");
                        let rj_resp = ui.add(
                            egui::TextEdit::singleline(&mut modal.rj_code)
                                .hint_text("RJ399541 或直接貼上網址")
                                .desired_width(170.0),
                        );
                        rj_changed = rj_resp.changed();
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("🌐 抓 DLsite 標籤").color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(13, 148, 136)),
                            )
                            .clicked()
                        {
                            let clean = normalize_rj_code(&modal.rj_code);
                            if !clean.is_empty() {
                                modal.rj_code = clean;
                            }
                            let code = modal.rj_code.trim().to_ascii_uppercase();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = format!("⏳ 正在背景從 DLsite ({code}) 抓標籤...");
                            thread::spawn(move || {
                                let (tags, status) = match fetch_tags_by_code(&code) {
                                    Ok(fetched) => {
                                        let cnt = fetched.len();
                                        (
                                            fetched,
                                            format!("✅ 已從 DLsite ({code}) 捕捉 {cnt} 個標籤"),
                                        )
                                    }
                                    Err(e) => (Vec::new(), format!("⚠ {e}")),
                                };
                                let _ = tx.send(BgEvent::TagsFetched {
                                    meta_key: mkey,
                                    tags,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                        if ui.button("🖼 抓預覽圖設封面").clicked() {
                            let clean = normalize_rj_code(&modal.rj_code);
                            if !clean.is_empty() {
                                modal.rj_code = clean;
                            }
                            let code = modal.rj_code.trim().to_ascii_uppercase();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = format!("⏳ 正在背景抓取 {code} 預覽圖...");
                            thread::spawn(move || {
                                let result = fetch_cover_image_by_code(&code)
                                    .and_then(|img| set_custom_cover_from_image(&mkey, &img))
                                    .map(|dst| {
                                        (dst, format!("✅ 已將 {code} 第一個預覽圖設為封面！"))
                                    })
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::QuickCoverApplied {
                                    meta_key: mkey,
                                    result,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("RA 編號：");
                        let ra_resp = ui.add(
                            egui::TextEdit::singleline(&mut modal.ra_code)
                                .hint_text("RA25069898 或直接貼上網址")
                                .desired_width(160.0),
                        );
                        ra_changed = ra_resp.changed();
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("🌐 抓 072 標籤").color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(13, 148, 136)),
                            )
                            .clicked()
                        {
                            let clean = normalize_ra_code(&modal.ra_code);
                            if !clean.is_empty() {
                                modal.ra_code = clean;
                            }
                            let code = modal.ra_code.trim().to_ascii_uppercase();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg =
                                format!("⏳ 正在背景從 072Project ({code}) 抓標籤...");
                            thread::spawn(move || {
                                let (tags, status) = match fetch_tags_by_code(&code) {
                                    Ok(fetched) => {
                                        let cnt = fetched.len();
                                        (
                                            fetched,
                                            format!(
                                                "✅ 已從 072Project ({code}) 捕捉 {cnt} 個標籤"
                                            ),
                                        )
                                    }
                                    Err(e) => (Vec::new(), format!("⚠ {e}")),
                                };
                                let _ = tx.send(BgEvent::TagsFetched {
                                    meta_key: mkey,
                                    tags,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                        if ui.button("🖼 抓預覽圖設封面").clicked() {
                            let clean = normalize_ra_code(&modal.ra_code);
                            if !clean.is_empty() {
                                modal.ra_code = clean;
                            }
                            let code = modal.ra_code.trim().to_ascii_uppercase();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = format!("⏳ 正在背景抓取 {code} 預覽圖...");
                            thread::spawn(move || {
                                let result = fetch_cover_image_by_code(&code)
                                    .and_then(|img| set_custom_cover_from_image(&mkey, &img))
                                    .map(|dst| {
                                        (dst, format!("✅ 已將 {code} 第一個預覽圖設為封面！"))
                                    })
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::QuickCoverApplied {
                                    meta_key: mkey,
                                    result,
                                });
                                rctx.request_repaint();
                            });
                        }
                        if !modal.rj_code.trim().is_empty()
                            && !modal.ra_code.trim().is_empty()
                            && ui.button("⚡ 兩邊一起抓").clicked()
                        {
                            let clean_rj = normalize_rj_code(&modal.rj_code);
                            if !clean_rj.is_empty() {
                                modal.rj_code = clean_rj;
                            }
                            let clean_ra = normalize_ra_code(&modal.ra_code);
                            if !clean_ra.is_empty() {
                                modal.ra_code = clean_ra;
                            }
                            let rj_c = modal.rj_code.clone();
                            let ra_c = modal.ra_code.clone();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = "⏳ 正在背景同時抓取 RJ 與 RA 標籤...".to_string();
                            thread::spawn(move || {
                                let mut combined = Vec::new();
                                let mut errs = Vec::new();
                                for code in [rj_c, ra_c] {
                                    match fetch_tags_by_code(&code) {
                                        Ok(f) => combined.extend(f),
                                        Err(e) => errs.push(e.to_string()),
                                    }
                                }
                                let total = combined.len();
                                let status = if errs.is_empty() {
                                    format!("✅ 已從 RJ 與 RA 共捕捉 {total} 個標籤（已去重合併）")
                                } else {
                                    format!("⚠ 已捕捉 {total} 個，部分失敗：{}", errs.join("；"))
                                };
                                let _ = tx.send(BgEvent::TagsFetched {
                                    meta_key: mkey,
                                    tags: combined,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Steam ID：");
                        let steam_resp = ui.add(
                            egui::TextEdit::singleline(&mut modal.steam_id)
                                .hint_text("4150720 或直接貼上網址")
                                .desired_width(160.0),
                        );
                        steam_changed = steam_resp.changed();
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("🌐 抓 Steam 標籤").color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(13, 148, 136)),
                            )
                            .clicked()
                        {
                            let clean = normalize_steam_id(&modal.steam_id);
                            if !clean.is_empty() {
                                modal.steam_id = clean;
                            }
                            let sid = modal.steam_id.trim().to_string();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = format!("⏳ 正在背景從 Steam ({sid}) 抓標籤...");
                            thread::spawn(move || {
                                let (tags, status) = match fetch_tags_by_code(&sid) {
                                    Ok(fetched) => {
                                        let cnt = fetched.len();
                                        (
                                            fetched,
                                            format!("✅ 已從 Steam ({sid}) 捕捉 {cnt} 個標籤"),
                                        )
                                    }
                                    Err(e) => (Vec::new(), format!("⚠ {e}")),
                                };
                                let _ = tx.send(BgEvent::TagsFetched {
                                    meta_key: mkey,
                                    tags,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                        if ui.button("🖼 抓預覽圖設封面").clicked() {
                            let clean = normalize_steam_id(&modal.steam_id);
                            if !clean.is_empty() {
                                modal.steam_id = clean;
                            }
                            let sid = modal.steam_id.trim().to_string();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = format!("⏳ 正在背景抓取 Steam ({sid}) 預覽圖...");
                            thread::spawn(move || {
                                let result = fetch_cover_image_by_code(&sid)
                                    .and_then(|img| set_custom_cover_from_image(&mkey, &img))
                                    .map(|dst| {
                                        (dst, format!("✅ 已將 Steam ({sid}) 預覽圖設為封面！"))
                                    })
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::QuickCoverApplied {
                                    meta_key: mkey,
                                    result,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });
                    auto_extract_store_inputs(
                        &mut modal.rj_code,
                        &mut modal.ra_code,
                        &mut modal.steam_id,
                        &mut modal.status_msg,
                        rj_changed,
                        ra_changed,
                        steam_changed,
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button("🏷 取得標籤 (本地)")
                            .on_hover_text("100% 離線比對本地整理清單、metadata 與封面索引")
                            .clicked()
                        {
                            local_tags_req = Some(modal.meta_key.clone());
                        }
                        let fetch_all_btn = egui::Button::new(
                            RichText::new(if is_fetching {
                                "⏳ 一鍵抓取中..."
                            } else {
                                "⚡ 一鍵抓全部 (DLsite 標籤｜RA/Steam 中文名優先)"
                            })
                            .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(79, 70, 229));
                        if ui
                            .add_enabled(!is_fetching, fetch_all_btn)
                            .on_hover_text(
                                "僅抓 DLsite 標籤；有 072 (RA) 或 Steam ID 時優先保留／抓取中文名稱，封面與上市日以 DLsite 為主",
                            )
                            .clicked()
                        {
                            full_fetch_req = Some((
                                modal.meta_key.clone(),
                                modal.rj_code.clone(),
                                modal.ra_code.clone(),
                                modal.steam_id.clone(),
                            ));
                        }
                    });
                    if !modal.status_msg.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&modal.status_msg)
                                .size(12.0)
                                .color(toast_color(&modal.status_msg)),
                        );
                    }
                    ui.separator();

                    ui.label(
                        RichText::new(format!(
                            "目前標籤（共 {} 個，點擊可移除）：",
                            modal.tags.len()
                        ))
                        .size(12.5)
                        .color(TEXT_MUTED),
                    );
                    ui.add_space(4.0);
                    if modal.tags.is_empty() {
                        ui.label(RichText::new("（尚無標籤）").size(12.0).color(TEXT_MUTED));
                    } else {
                        let mut to_remove: Option<usize> = None;
                        ScrollArea::vertical()
                            .id_salt("tag_modal_cur_scroll")
                            .max_height(88.0)
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for (i, t) in modal.tags.iter().enumerate() {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(format!("#{t} ×"))
                                                        .size(12.5)
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(Color32::from_rgb(13, 148, 136))
                                                .rounding(Rounding::same(12.0)),
                                            )
                                            .clicked()
                                        {
                                            to_remove = Some(i);
                                        }
                                    }
                                });
                            });
                        if let Some(idx) = to_remove {
                            modal.tags.remove(idx);
                        }
                    }

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut modal.new_tag_input)
                                .hint_text("輸入新標籤（可用逗號一次輸入多個，或直接貼上商店網址）")
                                .desired_width(360.0),
                        );
                        if resp.changed() && modal.new_tag_input.contains("://") {
                            let rj = normalize_rj_code(&modal.new_tag_input);
                            let ra = normalize_ra_code(&modal.new_tag_input);
                            let st = normalize_steam_id(&modal.new_tag_input);
                            if !rj.is_empty() {
                                modal.rj_code = rj.clone();
                                modal.new_tag_input.clear();
                                modal.status_msg = format!("✨ 已從網址自動捕捉 RJ 編號：{rj}");
                            } else if !ra.is_empty() {
                                modal.ra_code = ra.clone();
                                modal.new_tag_input.clear();
                                modal.status_msg = format!("✨ 已從網址自動捕捉 RA 編號：{ra}");
                            } else if !st.is_empty() {
                                modal.steam_id = st.clone();
                                modal.new_tag_input.clear();
                                modal.status_msg = format!("✨ 已從網址自動捕捉 Steam ID：{st}");
                            }
                        }
                        let enter_pressed =
                            resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (ui.button("➕ 新增").clicked() || enter_pressed)
                            && !modal.new_tag_input.trim().is_empty()
                        {
                            let pieces: Vec<String> = modal
                                .new_tag_input
                                .split([',', '，', ';', '；'])
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            modal.tags.extend(pieces);
                            modal.tags = normalize_tags(std::mem::take(&mut modal.tags));
                            modal.new_tag_input.clear();
                        }
                    });

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("快速點選（搜尋既有標籤）：")
                                .size(12.5)
                                .color(TEXT_MUTED),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut modal.tag_search)
                                .hint_text("🔍 輸入關鍵字篩選標籤...")
                                .desired_width(210.0),
                        );
                        if !modal.tag_search.is_empty() && ui.button("✕").clicked() {
                            modal.tag_search.clear();
                        }
                    });
                    ui.add_space(4.0);
                    let search_q = modal
                        .tag_search
                        .trim()
                        .trim_start_matches('#')
                        .to_lowercase();
                    let mut suggestions: Vec<(String, Option<usize>)> = Vec::new();
                    for (t, cnt) in &existing_all {
                        suggestions.push((t.clone(), Some(*cnt)));
                    }
                    for p in presets {
                        if !suggestions.iter().any(|(s, _)| s.eq_ignore_ascii_case(p)) {
                            suggestions.push((p.to_string(), None));
                        }
                    }
                    let filtered_sugs: Vec<(String, Option<usize>)> = suggestions
                        .into_iter()
                        .filter(|(s, _)| {
                            search_q.is_empty() || s.to_lowercase().contains(&search_q)
                        })
                        .collect();

                    ScrollArea::vertical()
                        .id_salt("tag_modal_sug_scroll")
                        .max_height(150.0)
                        .show(ui, |ui| {
                            if filtered_sugs.is_empty() {
                                ui.label(
                                    RichText::new("找不到相符的既有標籤，可直接在上方輸入框新增")
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                );
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    for (sug, cnt_opt) in filtered_sugs {
                                        let has =
                                            modal.tags.iter().any(|t| t.eq_ignore_ascii_case(&sug));
                                        let btn_txt = match cnt_opt {
                                            Some(c) => format!("#{sug} ({c})"),
                                            None => format!("#{sug}"),
                                        };
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(btn_txt).size(12.0).color(
                                                        if has {
                                                            Color32::WHITE
                                                        } else {
                                                            Color32::from_rgb(186, 230, 253)
                                                        },
                                                    ),
                                                )
                                                .fill(if has {
                                                    Color32::from_rgb(13, 148, 136)
                                                } else {
                                                    BG_CARD
                                                })
                                                .rounding(Rounding::same(12.0)),
                                            )
                                            .clicked()
                                        {
                                            if has {
                                                modal
                                                    .tags
                                                    .retain(|t| !t.eq_ignore_ascii_case(&sug));
                                            } else {
                                                modal.tags.push(sug);
                                            }
                                        }
                                    }
                                });
                            }
                        });

                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("💾 儲存標籤").color(Color32::WHITE),
                                )
                                .fill(ACCENT_BLUE),
                            )
                            .clicked()
                        {
                            save_req = Some((
                                modal.meta_key.clone(),
                                modal.rj_code.clone(),
                                modal.ra_code.clone(),
                                modal.steam_id.clone(),
                                modal.tags.clone(),
                            ));
                            close_modal = true;
                        }
                        if ui.button("取消").clicked() {
                            close_modal = true;
                        }
                    });
                });
        }

        if let Some(mkey) = local_tags_req {
            match self.acquire_local_tags_for_entry(&mkey) {
                Ok(_) => {
                    let msg = self.status_toast.clone();
                    let updated_entry = self.find_unified_entry(&mkey).cloned();
                    if let Some(m) = self.tag_modal.as_mut() {
                        if m.meta_key == mkey {
                            if let Some(u) = updated_entry {
                                let mut merged = std::mem::take(&mut m.tags);
                                merged.extend(u.tags);
                                m.tags = normalize_tags(merged);
                                if m.rj_code.trim().is_empty() && !u.rj.is_empty() {
                                    m.rj_code = u.rj;
                                }
                                if m.ra_code.trim().is_empty() && !u.ra.is_empty() {
                                    m.ra_code = u.ra;
                                }
                                if m.steam_id.trim().is_empty() && !u.steam_id.is_empty() {
                                    m.steam_id = u.steam_id;
                                }
                            }
                            m.status_msg = msg;
                        }
                    }
                }
                Err(e) => {
                    if let Some(m) = self.tag_modal.as_mut() {
                        if m.meta_key == mkey {
                            m.status_msg = format!("❌ {e}");
                        }
                    }
                }
            }
        }
        if let Some((mkey, rj, ra, sid)) = full_fetch_req {
            self.start_full_store_fetch(ctx, mkey, rj, ra, sid);
        }
        if let Some((mkey, rj, ra, sid, tags)) = save_req {
            if self.metadata_load_blocked {
                self.status_toast =
                    "❌ 啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定寫入".to_string();
                close_modal = false;
            } else {
                let uentry_opt = self.find_unified_entry(&mkey).cloned();
                if uentry_opt.is_none() && !self.metadata.contains_key(&mkey) {
                    let msg = "⚠ 遊戲清單已重整，找不到對應條目，請重新開啟標籤視窗".to_string();
                    self.status_toast = msg.clone();
                    if let Some(m) = self.tag_modal.as_mut() {
                        m.status_msg = msg;
                    }
                    close_modal = false;
                } else {
                    let entry = if let Some(u) = uentry_opt.as_ref() {
                        materialize_meta_from_entry(&mut self.metadata, u)
                    } else {
                        self.metadata.entry(mkey).or_default()
                    };
                    let clean_rj = normalize_rj_code(&rj);
                    entry.rj = if !clean_rj.is_empty() {
                        clean_rj
                    } else if rj.contains("://") {
                        String::new()
                    } else {
                        rj.trim().to_ascii_uppercase()
                    };
                    let clean_ra = normalize_ra_code(&ra);
                    entry.ra = if !clean_ra.is_empty() {
                        clean_ra
                    } else if ra.contains("://") {
                        String::new()
                    } else {
                        ra.trim().to_ascii_uppercase()
                    };
                    entry.steam_id = normalize_steam_id(&sid);
                    entry.tags = normalize_tags(tags);
                    match self.persist_metadata() {
                        Ok(()) => {
                            self.rebuild_unified_library();
                            self.status_toast = "✅ 已儲存遊戲標籤".to_string();
                        }
                        Err(e) => self.status_toast = format!("❌ 儲存標籤失敗: {e}"),
                    }
                }
            }
        }
        if close_modal {
            self.tag_modal = None;
        }
    }

    fn render_actor_modal(&mut self, ctx: &egui::Context) {
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut apply_actor = false;

        if let Some(modal) = self.actor_modal.as_mut() {
            egui::Window::new(format!(
                "👤 編輯角色 #{} — {}",
                modal.actor_id,
                truncate_chars(&modal.actor_name, 20)
            ))
            .id(egui::Id::new("actor_modal_win"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(360.0);
                ui.label(
                    RichText::new("提示：修改 HP / MP 時會自動同步更新最大值 (MaxHP / MaxMP)")
                        .size(12.0)
                        .color(STEAM_BLUE),
                );
                ui.add_space(6.0);
                egui::Grid::new("actor_edit_grid").show(ui, |ui| {
                    ui.label("等級 (Level):");
                    ui.text_edit_singleline(&mut modal.level);
                    ui.end_row();
                    ui.label("目前 HP:");
                    ui.text_edit_singleline(&mut modal.hp);
                    ui.end_row();
                    ui.label("最大 HP (留空自動同步):");
                    ui.text_edit_singleline(&mut modal.mhp);
                    ui.end_row();
                    ui.label("目前 MP / SP:");
                    ui.text_edit_singleline(&mut modal.mp);
                    ui.end_row();
                    ui.label("最大 MP (留空自動同步):");
                    ui.text_edit_singleline(&mut modal.mmp);
                    ui.end_row();
                    ui.label("經驗值 (EXP):");
                    ui.text_edit_singleline(&mut modal.exp);
                    ui.end_row();
                });

                ui.separator();
                ui.label(RichText::new("額外屬性加成 (ParamPlus，保留原值不預設999)").size(12.0));
                let pnames = [
                    "MHP+", "MMP+", "ATK+", "DEF+", "MAT+", "MDF+", "AGI+", "LUK+",
                ];
                egui::Grid::new("actor_pp_grid").show(ui, |ui| {
                    for i in (0..8).step_by(2) {
                        ui.label(pnames[i]);
                        ui.add(
                            egui::TextEdit::singleline(&mut modal.param_plus[i])
                                .desired_width(70.0),
                        );
                        ui.label(pnames[i + 1]);
                        ui.add(
                            egui::TextEdit::singleline(&mut modal.param_plus[i + 1])
                                .desired_width(70.0),
                        );
                        ui.end_row();
                    }
                });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("✅ 套用修改").color(Color32::WHITE))
                                .fill(ACCENT_BLUE),
                        )
                        .clicked()
                    {
                        apply_actor = true;
                        close_modal = true;
                    }
                    if ui.button("取消").clicked() {
                        close_modal = true;
                    }
                });
            });
        }

        if apply_actor {
            let parsed_req = self.actor_modal.as_ref().map(|m| {
                let parse_opt_i64 = |s: &str| -> Result<Option<i64>, ()> {
                    let t = s.trim();
                    if t.is_empty() {
                        Ok(None)
                    } else {
                        t.parse::<i64>().map(Some).map_err(|_| ())
                    }
                };
                let parsed_all = (|| -> Result<_, ()> {
                    let lv = parse_opt_i64(&m.level)?;
                    let hp = parse_opt_i64(&m.hp)?;
                    let mhp = parse_opt_i64(&m.mhp)?;
                    let mp = parse_opt_i64(&m.mp)?;
                    let mmp = parse_opt_i64(&m.mmp)?;
                    let exp = parse_opt_i64(&m.exp)?;
                    let mut pp = [0i64; 8];
                    for (i, s) in m.param_plus.iter().enumerate() {
                        pp[i] = parse_opt_i64(s)?.unwrap_or(0);
                    }
                    Ok((lv, hp, mhp, mp, mmp, exp, pp))
                })();
                (
                    m.actor_id,
                    m.actor_name.clone(),
                    m.orig_mhp,
                    m.orig_mmp,
                    parsed_all,
                )
            });

            if let Some((actor_id, actor_name, orig_mhp, orig_mmp, parsed_all)) = parsed_req {
                match parsed_all {
                    Ok((lv, hp, mhp, mp, mmp, exp, pp)) => {
                        let mhp_arg = if mhp == orig_mhp { None } else { mhp };
                        let mmp_arg = if mmp == orig_mmp { None } else { mmp };
                        match self.save_editor.as_mut() {
                            Some(ActiveSaveEditor::RmmvMz(e)) => {
                                e.update_actor(
                                    actor_id,
                                    lv,
                                    hp,
                                    mp,
                                    exp,
                                    Some(pp),
                                    mhp_arg,
                                    mmp_arg,
                                    true,
                                );
                            }
                            Some(ActiveSaveEditor::Rgss(e)) => {
                                e.update_actor(
                                    actor_id,
                                    lv,
                                    hp,
                                    mp,
                                    exp,
                                    Some(pp),
                                    mhp_arg,
                                    mmp_arg,
                                    true,
                                );
                            }
                            _ => {}
                        }
                        self.mark_save_mutated();
                        self.status_toast =
                            format!("✅ 已更新角色「{}」，記得點擊「寫入存檔」", actor_name);
                    }
                    Err(()) => {
                        self.status_toast =
                            "❌ 角色數值格式錯誤：所有欄位必須為有效整數（未套用變更）".to_string();
                        close_modal = false;
                    }
                }
            }
        }
        if close_modal {
            self.actor_modal = None;
        }
    }

    fn render_lucky_modal(&mut self, ctx: &egui::Context) {
        let Some(key) = self.lucky_modal.clone() else {
            return;
        };
        let Some(entry) = self.find_unified_entry(&key).cloned() else {
            self.lucky_modal = None;
            return;
        };
        if entry.install_status != InstallStatus::Installed {
            self.lucky_modal = None;
            return;
        }

        let caps = capabilities_for(&entry);
        let detail_title = format_unified_detail_title(&entry);
        let unplayed_total = self.cached_unplayed_count;
        let tex = self.get_or_load_cover(ctx, &entry.meta_key, entry.cover_path.as_deref());

        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut do_reroll = false;
        let mut do_launch = false;
        let mut do_detail = false;
        let mut do_open_folder = false;
        let mut do_mark_played = false;

        egui::Window::new("🎲 好手氣抽選結果（未標記「已遊玩」）")
            .id(egui::Id::new("lucky_modal_win"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(460.0);
                ui.vertical_centered(|ui| {
                    let cover_sz = Vec2::new(352.0, 220.0);
                    if let Some(t) = &tex {
                        let uv = aspect_cover_uv(t.size_vec2(), cover_sz);
                        ui.add(
                            egui::Image::new((t.id(), cover_sz))
                                .uv(uv)
                                .rounding(Rounding::same(8.0)),
                        );
                    } else {
                        let (rect, _) = ui.allocate_exact_size(cover_sz, Sense::hover());
                        ui.painter().rect_filled(
                            rect,
                            Rounding::same(8.0),
                            Color32::from_rgb(20, 27, 36),
                        );
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            if entry.cover_path.is_some() {
                                "⏳ 載入封面中..."
                            } else {
                                "尚無封面圖片"
                            },
                            egui::FontId::proportional(13.0),
                            TEXT_MUTED,
                        );
                    }
                    ui.add_space(8.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(&detail_title)
                                .size(16.0)
                                .strong()
                                .color(TEXT_MAIN),
                        )
                        .wrap(),
                    );
                    ui.add_space(4.0);
                    let eng_disp = entry
                        .installed
                        .as_ref()
                        .map(|g| g.engine_label.as_str())
                        .unwrap_or("未安裝");
                    ui.label(
                        RichText::new(format!(
                            "引擎：{eng_disp} | 剩餘未遊玩遊戲：{unplayed_total} 款"
                        ))
                        .size(12.0)
                        .color(TEXT_MUTED),
                    );
                });

                if !entry.tags.is_empty() {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        for t in entry.tags.iter().take(10) {
                            ui.add(
                                egui::Button::new(
                                    RichText::new(format!("#{t}"))
                                        .size(11.5)
                                        .color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(13, 148, 136))
                                .rounding(Rounding::same(10.0))
                                .sense(Sense::hover()),
                            );
                        }
                    });
                }

                ui.add_space(12.0);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            caps.can_launch,
                            egui::Button::new(
                                RichText::new("🚀 直接啟動遊戲")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(22, 163, 74))
                            .min_size(Vec2::new(124.0, 32.0)),
                        )
                        .clicked()
                    {
                        do_launch = true;
                    }
                    if ui
                        .add_enabled(
                            caps.can_live_hook || caps.can_manage_saves || caps.can_memory_scan,
                            egui::Button::new(RichText::new("⚡ 進入修改器").color(Color32::WHITE))
                                .fill(ACCENT_BLUE)
                                .min_size(Vec2::new(100.0, 32.0)),
                        )
                        .clicked()
                    {
                        do_detail = true;
                        close_modal = true;
                    }
                    if ui
                        .add_enabled(
                            caps.can_open_folder,
                            egui::Button::new("📂 開啟資料夾").min_size(Vec2::new(96.0, 32.0)),
                        )
                        .clicked()
                    {
                        do_open_folder = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new("🎲 再抽一次").color(Color32::WHITE))
                                .fill(Color32::from_rgb(147, 51, 234))
                                .min_size(Vec2::new(92.0, 32.0)),
                        )
                        .clicked()
                    {
                        do_reroll = true;
                    }
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("✅ 標記為「已遊玩」並再抽").clicked() {
                        do_mark_played = true;
                        do_reroll = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("關閉").clicked() {
                            close_modal = true;
                        }
                    });
                });
            });

        if do_launch {
            self.launch_game_at(&key);
        }
        if do_open_folder {
            self.open_game_folder_for_entry(&key);
        }
        if do_detail {
            self.open_game_detail_by_key(&key);
        }
        if do_mark_played {
            self.toggle_played_tag(&key);
        }
        if close_modal {
            self.lucky_modal = None;
        } else if do_reroll {
            self.roll_lucky_game(Some(&key));
        }
    }

    fn render_library_modal(&mut self, ctx: &egui::Context) {
        if !self.library_modal_open {
            return;
        }
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut scan_single_req: Option<PathBuf> = None;
        let mut scan_all_req = false;
        let mut remove_req: Option<PathBuf> = None;
        let mut open_folder_req: Option<PathBuf> = None;
        let mut add_new_root: Option<PathBuf> = None;

        let roots_snapshot = self.library_roots.clone();
        egui::Window::new("📚 遊戲資料庫管理")
            .id(egui::Id::new("library_modal_win"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(560.0);
                ui.label(
                    RichText::new(
                        "每個資料庫資料夾下的子資料夾都會自動掃描為遊戲，你也可以隨時針對單一資料庫重新掃描。",
                    )
                    .size(12.0)
                    .color(TEXT_MUTED),
                );
                ui.add_space(8.0);

                ScrollArea::vertical()
                    .id_salt("lib_modal_scroll")
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for root in &roots_snapshot {
                            let lib_name = library_display_name(root);
                            let root_low = normalize_path_key(root);
                            let count = self
                                .installed_games
                                .iter()
                                .filter(|g| {
                                    !g.is_extra && normalize_path_key(&g.library_root) == root_low
                                })
                                .count();
                            Frame::none()
                                .fill(BG_CARD)
                                .rounding(Rounding::same(6.0))
                                .inner_margin(Margin::symmetric(10.0, 8.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.set_max_width(300.0);
                                            ui.label(
                                                RichText::new(format!(
                                                    "📁 {lib_name}  ({count} 款遊戲)"
                                                ))
                                                .size(13.5)
                                                .strong()
                                                .color(TEXT_MAIN),
                                            );
                                            let path_str = root.display().to_string();
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&path_str)
                                                        .size(11.5)
                                                        .color(TEXT_MUTED),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(path_str);
                                        });
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .add_enabled(
                                                        roots_snapshot.len() > 1,
                                                        egui::Button::new("🗑 移除"),
                                                    )
                                                    .on_disabled_hover_text("至少需保留一個資料庫")
                                                    .clicked()
                                                {
                                                    remove_req = Some(root.clone());
                                                }
                                                if ui.button("📂 開啟").clicked() {
                                                    open_folder_req = Some(root.clone());
                                                }
                                                if ui
                                                    .add_enabled(
                                                        !self.is_scanning,
                                                        egui::Button::new(
                                                            RichText::new("🔄 單獨掃描")
                                                                .color(Color32::WHITE),
                                                        )
                                                        .fill(Color32::from_rgb(2, 132, 199)),
                                                    )
                                                    .clicked()
                                                {
                                                    scan_single_req = Some(root.clone());
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(6.0);
                        }
                    });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("➕ 新增資料庫資料夾...").color(Color32::WHITE),
                            )
                            .fill(ACCENT_BLUE),
                        )
                        .clicked()
                    {
                        if let Some(dir) = rfd::FileDialog::new()
                            .set_title("選擇要加入的遊戲資料庫根目錄")
                            .pick_folder()
                        {
                            add_new_root = Some(dir);
                        }
                    }
                    if ui
                        .add_enabled(!self.is_scanning, egui::Button::new("🔄 掃描全部資料庫"))
                        .clicked()
                    {
                        scan_all_req = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("關閉").clicked() {
                            close_modal = true;
                        }
                    });
                });
            });

        if let Some(dir) = add_new_root {
            if add_library_root(&dir) {
                self.library_roots = load_library_roots();
                self.start_async_rescan(ctx, Some(dir));
            } else {
                self.status_toast = format!("ℹ 此資料庫資料夾已存在: {}", dir.display());
            }
        }
        if let Some(root) = remove_req {
            if remove_library_root(&root) {
                self.library_roots = load_library_roots();
                if self.selected_library_filter.as_ref() == Some(&root) {
                    self.selected_library_filter = None;
                }
                self.start_async_rescan(ctx, None);
            } else {
                self.status_toast =
                    format!("⚠ 無法移除資料庫或該項目已不在清單中: {}", root.display());
            }
        }
        if let Some(root) = open_folder_req {
            self.status_toast = Self::open_game_folder(&root);
        }
        if let Some(root) = scan_single_req {
            self.start_async_rescan(ctx, Some(root));
        } else if scan_all_req {
            self.start_async_rescan(ctx, None);
        }
        if close_modal {
            self.library_modal_open = false;
        }
    }

    fn render_store_picker_modal(&mut self, ctx: &egui::Context) {
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut open_urls: Vec<String> = Vec::new();

        if let Some(modal) = self.store_picker_modal.as_ref() {
            let short_title = truncate_chars(&modal.game_title, 26);
            egui::Window::new(format!("🌐 開啟商店頁面 — {short_title}"))
                .id(egui::Id::new("store_picker_modal_win"))
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(380.0);
                    ui.label(
                        RichText::new("此遊戲設定了多個商店編號，請選擇要開啟哪一個商店頁面：")
                            .size(12.5)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(10.0);
                    let btn_w = ui.available_width().max(320.0);
                    for (lbl, url) in &modal.urls {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("🌐 開啟 {lbl}"))
                                        .size(14.0)
                                        .color(Color32::WHITE),
                                )
                                .fill(ACCENT_BLUE)
                                .min_size(Vec2::new(btn_w, 32.0)),
                            )
                            .on_hover_text(url)
                            .clicked()
                        {
                            open_urls.push(url.clone());
                            close_modal = true;
                        }
                        ui.add_space(6.0);
                    }

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("🌐 全部一起開啟").clicked() {
                            open_urls.extend(modal.urls.iter().map(|(_, u)| u.clone()));
                            close_modal = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("取消").clicked() {
                                close_modal = true;
                            }
                        });
                    });
                });
        }

        for url in open_urls {
            self.status_toast = Self::open_store_url(&url);
        }
        if close_modal {
            self.store_picker_modal = None;
        }
    }

    fn render_dirty_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending_dirty_action.clone() else {
            return;
        };
        let mut choice: Option<u8> = if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            Some(0)
        } else {
            None
        };

        egui::Window::new("⚠ 尚未儲存的存檔變更")
            .id(egui::Id::new("dirty_confirm_modal_win"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(400.0);
                ui.label(
                    RichText::new("目前存檔仍有尚未寫入磁碟的修改，確定要繼續此操作嗎？")
                        .size(13.5)
                        .color(TEXT_MAIN),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("建議先點擊「寫入存檔並繼續」，避免修改內容遺失。")
                        .size(12.0)
                        .color(TEXT_MUTED),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("💾 寫入存檔並繼續").color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(22, 163, 74)),
                        )
                        .clicked()
                    {
                        choice = Some(1);
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("⚠ 捨棄修改並繼續").color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(185, 28, 28)),
                        )
                        .clicked()
                    {
                        choice = Some(2);
                    }
                    if ui.button("取消").clicked() {
                        choice = Some(0);
                    }
                });
            });

        match choice {
            Some(1) => {
                self.pending_dirty_action = None;
                if self.save_current_save_editor().is_ok() {
                    self.execute_pending_dirty_action(action);
                }
            }
            Some(2) => {
                self.pending_dirty_action = None;
                self.save_dirty = false;
                self.execute_pending_dirty_action(action);
            }
            Some(0) => {
                self.pending_dirty_action = None;
            }
            _ => {}
        }
    }
}

fn render_numeric_stepper_str(ui: &mut egui::Ui, raw: &str, eff_step: i64) -> Option<String> {
    let mut updated = None;
    if let Ok(mut num) = raw.trim().parse::<i64>() {
        if ui
            .add(egui::Button::new("▲").min_size(Vec2::new(26.0, 22.0)))
            .on_hover_text(format!("+{eff_step}"))
            .clicked()
        {
            updated = Some(num.saturating_add(eff_step).to_string());
        }
        let drag_resp = ui.add_sized(
            [96.0, 22.0],
            egui::DragValue::new(&mut num).speed((eff_step as f64 * 0.2).max(0.2)),
        );
        if drag_resp.changed() {
            updated = Some(num.to_string());
        } else if drag_resp.hovered() {
            let dy = ui.input(|i| i.raw_scroll_delta.y);
            if dy.abs() > 0.5 {
                let delta = if dy > 0.0 { eff_step } else { -eff_step };
                updated = Some(num.saturating_add(delta).to_string());
                ui.ctx().input_mut(|i| {
                    i.raw_scroll_delta.y = 0.0;
                    i.smooth_scroll_delta.y = 0.0;
                });
            }
        }
        if ui
            .add(egui::Button::new("▼").min_size(Vec2::new(26.0, 22.0)))
            .on_hover_text(format!("-{eff_step}"))
            .clicked()
        {
            updated = Some(num.saturating_sub(eff_step).to_string());
        }
    } else if let Ok(mut fnum) = raw.trim().parse::<f64>() {
        if !fnum.is_finite() {
            return None;
        }
        if ui
            .add(egui::Button::new("▲").min_size(Vec2::new(26.0, 22.0)))
            .on_hover_text(format!("+{eff_step}"))
            .clicked()
        {
            updated = Some((fnum + eff_step as f64).to_string());
        }
        let drag_resp = ui.add_sized(
            [96.0, 22.0],
            egui::DragValue::new(&mut fnum).speed((eff_step as f64 * 0.2).max(0.1)),
        );
        if drag_resp.changed() {
            updated = Some(fnum.to_string());
        } else if drag_resp.hovered() {
            let dy = ui.input(|i| i.raw_scroll_delta.y);
            if dy.abs() > 0.5 {
                let delta = if dy > 0.0 {
                    eff_step as f64
                } else {
                    -(eff_step as f64)
                };
                updated = Some((fnum + delta).to_string());
                ui.ctx().input_mut(|i| {
                    i.raw_scroll_delta.y = 0.0;
                    i.smooth_scroll_delta.y = 0.0;
                });
            }
        }
        if ui
            .add(egui::Button::new("▼").min_size(Vec2::new(26.0, 22.0)))
            .on_hover_text(format!("-{eff_step}"))
            .clicked()
        {
            updated = Some((fnum - eff_step as f64).to_string());
        }
    }
    updated
}

fn apply_saved_exe_overrides(games: &mut [GameEntry], meta: &MetadataMap) {
    for g in games {
        if let Some(saved) = resolve_saved_exe_path(&g.name, &g.folder, meta) {
            g.exe_path = Some(saved);
        }
    }
}

fn setup_cjk_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates = [
        r"C:\Windows\Fonts\msjh.ttc",
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\meiryo.ttc",
        r"C:\Windows\Fonts\YuGothR.ttc",
        r"C:\Windows\Fonts\msgothic.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("cjk_ui".to_owned(), FontData::from_owned(bytes));
            if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
                prop.insert(0, "cjk_ui".to_owned());
            }
            if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
                mono.push("cjk_ui".to_owned());
            }
            break;
        }
    }
    // Add Windows Segoe UI Symbol as fallback so all icons render without tofu boxes
    if let Ok(sym_bytes) = std::fs::read(r"C:\Windows\Fonts\seguisym.ttf") {
        fonts
            .font_data
            .insert("win_sym".to_owned(), FontData::from_owned(sym_bytes));
        if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
            let pos = prop.len().min(1);
            prop.insert(pos, "win_sym".to_owned());
        }
        if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
            mono.push("win_sym".to_owned());
        }
    }
    ctx.set_fonts(fonts);
}

fn setup_steam_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_DARK;
    visuals.window_fill = BG_PANEL;
    visuals.extreme_bg_color = Color32::from_rgb(10, 14, 20);
    visuals.window_rounding = Rounding::same(10.0);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_MAIN);
    visuals.widgets.inactive.bg_fill = BTN_SEC_BG;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BTN_SEC_BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_MAIN);
    visuals.widgets.inactive.rounding = Rounding::same(5.0);
    visuals.widgets.hovered.bg_fill = BTN_SEC_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(88, 118, 152));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.rounding = Rounding::same(5.0);
    visuals.widgets.active.bg_fill = ACCENT_BLUE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, STEAM_BLUE);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.rounding = Rounding::same(5.0);
    visuals.selection.bg_fill = Color32::from_rgb(26, 86, 168);
    visuals.selection.stroke = Stroke::new(1.0_f32, STEAM_BLUE);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.button_padding = Vec2::new(11.0, 5.0);
    style.spacing.item_spacing = Vec2::new(7.0, 6.0);
    style.spacing.window_margin = Margin::same(14.0);
    ctx.set_style(style);
}

fn toast_color(msg: &str) -> Color32 {
    if msg.starts_with('❌') {
        Color32::from_rgb(248, 113, 113)
    } else if msg.starts_with('⚠') {
        Color32::from_rgb(251, 191, 36)
    } else if msg.starts_with('✅') || msg.starts_with('🚀') {
        Color32::from_rgb(74, 222, 128)
    } else {
        STEAM_BLUE
    }
}

/// Compute `object-fit: cover` UV rect so non-16:10 covers never stretch or distort.
fn aspect_cover_uv(tex_size: Vec2, rect_size: Vec2) -> egui::Rect {
    if tex_size.x <= 0.0 || tex_size.y <= 0.0 || rect_size.x <= 0.0 || rect_size.y <= 0.0 {
        return egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    }
    let tex_aspect = tex_size.x / tex_size.y;
    let dst_aspect = rect_size.x / rect_size.y;
    if (tex_aspect - dst_aspect).abs() < 0.01 {
        return egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    }
    if tex_aspect > dst_aspect {
        let keep = dst_aspect / tex_aspect;
        let pad = (1.0 - keep) * 0.5;
        egui::Rect::from_min_max(egui::pos2(pad, 0.0), egui::pos2(1.0 - pad, 1.0))
    } else {
        let keep = tex_aspect / dst_aspect;
        let pad = (1.0 - keep) * 0.5;
        egui::Rect::from_min_max(egui::pos2(0.0, pad), egui::pos2(1.0, 1.0 - pad))
    }
}

fn render_modal_backdrop(ctx: &egui::Context) -> bool {
    let screen = ctx.screen_rect();
    let mut clicked = false;
    egui::Area::new(egui::Id::new("modal_backdrop_scrim"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, Rounding::ZERO, Color32::from_black_alpha(150));
            clicked = resp.clicked();
        });
    clicked
}

fn decode_color_image_from_path(path: &Path) -> Option<ColorImage> {
    let img = image::open(path).ok()?;
    let (max_w, max_h, _) = cover_limits();
    let img = if img.width() > max_w || img.height() > max_h {
        img.resize(max_w, max_h, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

fn dynamic_image_to_texture(ctx: &egui::Context, name: &str, img: &DynamicImage) -> TextureHandle {
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color_image = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    ctx.load_texture(name, color_image, TextureOptions::LINEAR)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn has_extra_url_or_noise(s: &str) -> bool {
    s.contains('/')
        || s.contains('\\')
        || s.contains('.')
        || s.contains(':')
        || s.contains('?')
        || s.contains('&')
        || s.contains('[')
        || s.contains('(')
        || s.contains(' ')
}

fn auto_extract_store_inputs(
    rj: &mut String,
    ra: &mut String,
    steam: &mut String,
    status_msg: &mut String,
    rj_changed: bool,
    ra_changed: bool,
    steam_changed: bool,
) {
    if rj_changed && has_extra_url_or_noise(rj) {
        let extracted_rj = normalize_rj_code(rj);
        if !extracted_rj.is_empty() {
            *rj = extracted_rj;
        } else if rj.contains("://") {
            let extracted_ra = normalize_ra_code(rj);
            let extracted_st = normalize_steam_id(rj);
            if !extracted_ra.is_empty() {
                *ra = extracted_ra.clone();
                rj.clear();
                *status_msg = format!("✨ 已從網址自動捕捉 RA 編號：{extracted_ra}");
            } else if !extracted_st.is_empty() {
                *steam = extracted_st.clone();
                rj.clear();
                *status_msg = format!("✨ 已從網址自動捕捉 Steam ID：{extracted_st}");
            }
        }
    }
    if ra_changed && has_extra_url_or_noise(ra) {
        let extracted_ra = normalize_ra_code(ra);
        if !extracted_ra.is_empty() {
            *ra = extracted_ra;
        } else if ra.contains("://") {
            let extracted_rj = normalize_rj_code(ra);
            let extracted_st = normalize_steam_id(ra);
            if !extracted_rj.is_empty() {
                *rj = extracted_rj.clone();
                ra.clear();
                *status_msg = format!("✨ 已從網址自動捕捉 RJ 編號：{extracted_rj}");
            } else if !extracted_st.is_empty() {
                *steam = extracted_st.clone();
                ra.clear();
                *status_msg = format!("✨ 已從網址自動捕捉 Steam ID：{extracted_st}");
            }
        }
    }
    if steam_changed && has_extra_url_or_noise(steam) {
        let extracted_st = normalize_steam_id(steam);
        if !extracted_st.is_empty() {
            *steam = extracted_st;
        } else if steam.contains("://") {
            let extracted_rj = normalize_rj_code(steam);
            let extracted_ra = normalize_ra_code(steam);
            if !extracted_rj.is_empty() {
                *rj = extracted_rj.clone();
                steam.clear();
                *status_msg = format!("✨ 已從網址自動捕捉 RJ 編號：{extracted_rj}");
            } else if !extracted_ra.is_empty() {
                *ra = extracted_ra.clone();
                steam.clear();
                *status_msg = format!("✨ 已從網址自動捕捉 RA 編號：{extracted_ra}");
            }
        }
    }
}

fn load_app_icon() -> Option<egui::IconData> {
    const ICON_PNG: &[u8] = include_bytes!("../assets/app_icon_64.png");
    let img = image::load_from_memory(ICON_PNG).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn format_unified_detail_title(entry: &UnifiedGameEntry) -> String {
    let mut codes = Vec::new();
    if !entry.rj.is_empty() {
        codes.push(entry.rj.as_str());
    }
    if !entry.ra.is_empty() {
        codes.push(entry.ra.as_str());
    }
    if !entry.steam_id.is_empty() {
        codes.push(entry.steam_id.as_str());
    }
    if codes.is_empty() {
        entry.display_name.clone()
    } else {
        format!("[{}] {}", codes.join(" / "), entry.display_name)
    }
}

fn short_engine_label(engine: &str) -> &str {
    match engine {
        "RMMZ" => "RPG Maker MZ",
        "RMMV" => "RPG Maker MV",
        "RGSS1" => "RPG Maker XP",
        "RGSS3" => "RPG Maker VX Ace",
        "TyranoScript" => "TyranoScript",
        "Flash_SOL" => "Flash / Adobe AIR",
        "Unity_Mono" | "Unity_ES3" => "Unity (Mono)",
        "Unity_IL2CPP" => "Unity (IL2CPP)",
        "Unity" => "Unity",
        "Unreal" => "Unreal Engine",
        "Godot" => "Godot",
        "Clickteam_Win32" | "Unknown" => "Clickteam / Win32",
        other => other,
    }
}

pub fn run_gui(force_glow: bool) -> anyhow::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("⚡ 通用遊戲修改器 (Rust Native) — MTool Style")
        .with_inner_size([1280.0, 820.0])
        .with_min_inner_size([960.0, 640.0]);
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = if force_glow {
        eframe::NativeOptions {
            renderer: eframe::Renderer::Glow,
            vsync: true,
            viewport,
            ..Default::default()
        }
    } else {
        let wgpu_options = eframe::egui_wgpu::WgpuConfiguration {
            power_preference: eframe::wgpu::PowerPreference::LowPower,
            present_mode: eframe::wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: Some(2),
            ..Default::default()
        };
        eframe::NativeOptions {
            renderer: eframe::Renderer::Wgpu,
            vsync: true,
            wgpu_options,
            viewport,
            ..Default::default()
        }
    };

    let res = eframe::run_native(
        "hgame_cheat",
        options,
        Box::new(|cc| Ok(Box::new(CheatGuiApp::new(cc)))),
    );
    match res {
        Ok(()) => Ok(()),
        Err(wgpu_err) if !force_glow && matches!(wgpu_err, eframe::Error::Wgpu(_)) => {
            let log_path = crate::backup::app_root().join("crash.log");
            let note = format!(
                "[{}] INFO: Wgpu 初始化失敗，自動切換至 Glow (OpenGL): {wgpu_err}\n",
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
            );
            let _ = std::fs::write(&log_path, note.as_bytes());
            // Re-exec in a fresh process with OpenGL (`glow`) so winit never recreates EventLoop.
            if let Ok(exe) = std::env::current_exe() {
                if std::process::Command::new(exe)
                    .arg("--glow")
                    .args(std::env::args_os().skip(1))
                    .spawn()
                    .is_ok()
                {
                    return Ok(());
                }
            }
            Err(anyhow::anyhow!(
                "GUI 啟動失敗 (Wgpu 且 Glow fallback 失敗): {wgpu_err}"
            ))
        }
        Err(e) => Err(anyhow::anyhow!("GUI 啟動失敗: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::CatalogRecord;

    fn make_uninstalled_record(
        title: &str,
        steam_id: &str,
        rj: &str,
        patch_status: &str,
    ) -> CatalogRecord {
        let mut store_urls = Vec::new();
        if !rj.is_empty() {
            store_urls.push((
                format!("DLsite ({rj})"),
                format!("https://www.dlsite.com/maniax/work/=/product_id/{rj}.html"),
            ));
        }
        if !steam_id.is_empty() {
            store_urls.push((
                format!("Steam ({steam_id})"),
                format!("https://store.steampowered.com/app/{steam_id}/"),
            ));
        }
        CatalogRecord {
            canonical_id: if !rj.is_empty() {
                format!("dlsite:{rj}")
            } else {
                format!("steam:{steam_id}")
            },
            source: if !steam_id.is_empty() {
                "Steam".to_string()
            } else {
                "DLsite".to_string()
            },
            title: title.to_string(),
            alt_titles: Vec::new(),
            dlsite_id: rj.to_string(),
            steam_appid: steam_id.to_string(),
            ra_id: String::new(),
            store_urls,
            patch_status: patch_status.to_string(),
            needs_patch: patch_status.contains("補丁"),
            release_date: String::new(),
            local_tags: Vec::new(),
        }
    }

    fn make_installed_entry(root: &Path, folder_name: &str, exe_name: &str) -> GameEntry {
        let folder = root.join(folder_name);
        let exe_path = Some(folder.join(exe_name));
        GameEntry {
            name: folder_name.to_string(),
            folder,
            exe_path,
            engine: "RMMV".to_string(),
            engine_label: "RPG Maker MV".to_string(),
            data_dir: None,
            save_dir: None,
            save_files: Vec::new(),
            hook_supported: true,
            hook_installed: false,
            memory_scan_mode: "direct".to_string(),
            notes: String::new(),
            cover_path: None,
            is_extra: false,
            library_root: root.to_path_buf(),
            library_name: "TestLib".to_string(),
            added_ts: 0,
            latest_save_ts: 0,
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("hgame_gui_m3_{name}_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn no_emoji_variation_selector_fe0f_in_gui_rs() {
        let fe0f = char::from_u32(0xFE0F).unwrap();
        assert!(
            !include_str!("gui.rs").contains(fe0f),
            "gui.rs must contain zero U+FE0F characters"
        );
    }

    #[test]
    fn uninstalled_entries_have_strict_isolation_and_no_raw_patch_letters() {
        let report = CatalogLoadReport {
            records: vec![make_uninstalled_record(
                "Uninstalled Cloud Title",
                "998877",
                "RJ123456",
                "繁中補丁可下載",
            )],
            ..Default::default()
        };
        let mut app = CheatGuiApp::new_for_test(vec![], vec![], report, MetadataMap::new(), false);
        assert_eq!(app.unified_games.len(), 1);
        let entry = app.unified_games[0].clone();
        assert_eq!(entry.install_status, InstallStatus::Uninstalled);
        assert_eq!(
            entry.patch_info.as_ref().map(|p| p.patch_status.as_str()),
            Some("繁中補丁可下載")
        );

        let caps = capabilities_for(&entry);
        assert!(!caps.can_launch);
        assert!(!caps.can_open_folder);
        assert!(!caps.can_live_hook);
        assert!(!caps.can_manage_saves);
        assert!(!caps.can_memory_scan);
        assert!(caps.can_edit_metadata);
        assert!(caps.can_edit_tags);
        assert!(caps.can_acquire_local_tags);
        assert!(caps.can_open_store_link);
        assert!(caps.can_bind_install);

        for act in [
            GameAction::LaunchGame,
            GameAction::OpenGameFolder,
            GameAction::LiveHookCheat,
            GameAction::SaveManager,
            GameAction::MemoryScanner,
        ] {
            assert!(
                guard_action(&entry, act).is_err(),
                "{act:?} must be refused for uninstalled entry"
            );
        }

        // Verify GUI handlers reject uninstalled execution safely
        let key = entry.meta_key.clone();
        app.switch_to_game(&key, false);
        assert_eq!(app.detail_tab, DetailTab::Overview);
        app.detail_tab = DetailTab::SaveEditor;
        app.switch_to_game(&key, true);
        assert_eq!(app.detail_tab, DetailTab::Overview);

        app.launch_game_at(&key);
        assert!(app.status_toast.contains('🔒') || app.status_toast.contains('⚠'));
        app.open_game_folder_for_entry(&key);
        assert!(app.status_toast.contains('🔒') || app.status_toast.contains('⚠'));

        let non_existent_dir = std::env::temp_dir().join("hgame_nonexistent_dir_12345");
        let fake_game = make_installed_entry(&non_existent_dir, "Missing", "Missing.exe");
        let dispatched = app.dispatch_live_cmd(
            &fake_game,
            json!({"command": "gold", "value": 999}),
            "ok".into(),
        );
        assert!(!dispatched);
        assert!(
            app.status_toast.contains('🔒')
                || app.status_toast.contains('⚠')
                || app.status_toast.contains('❌')
        );
    }

    #[test]
    fn roll_lucky_game_never_picks_uninstalled() {
        let dir = temp_dir("lucky");
        let gdir = dir.join("InstalledGame");
        std::fs::create_dir_all(&gdir).unwrap();
        std::fs::write(gdir.join("Game.exe"), b"MZ").unwrap();

        let report = CatalogLoadReport {
            records: vec![make_uninstalled_record(
                "Cloud Only Game",
                "112233",
                "",
                "內建繁中",
            )],
            ..Default::default()
        };
        let mut app = CheatGuiApp::new_for_test(
            vec![dir.clone()],
            vec![],
            report.clone(),
            MetadataMap::new(),
            false,
        );
        app.roll_lucky_game(None);
        assert!(
            app.lucky_modal.is_none(),
            "Must not pick uninstalled game in lucky roll"
        );

        let inst = make_installed_entry(&dir, "InstalledGame", "Game.exe");
        let mut app2 = CheatGuiApp::new_for_test(
            vec![dir.clone()],
            vec![inst],
            report,
            MetadataMap::new(),
            false,
        );
        for _ in 0..8 {
            app2.roll_lucky_game(None);
            let picked = app2.lucky_modal.as_deref().unwrap();
            let entry = app2.find_unified_entry(picked).unwrap();
            assert_eq!(entry.install_status, InstallStatus::Installed);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_dirty_action_select_game_guards_dirty_save() {
        let dir = temp_dir("dirty_switch");
        let ga_dir = dir.join("GameA");
        std::fs::create_dir_all(&ga_dir).unwrap();
        std::fs::write(ga_dir.join("GameA.exe"), b"MZ").unwrap();
        let ga = make_installed_entry(&dir, "GameA", "GameA.exe");
        let report = CatalogLoadReport {
            records: vec![make_uninstalled_record("GameB", "556677", "", "未提供補丁")],
            ..Default::default()
        };
        let mut app = CheatGuiApp::new_for_test(
            vec![dir.clone()],
            vec![ga],
            report,
            MetadataMap::new(),
            false,
        );
        let key_a = app
            .unified_games
            .iter()
            .find(|e| e.install_status == InstallStatus::Installed)
            .unwrap()
            .meta_key
            .clone();
        let key_b = app
            .unified_games
            .iter()
            .find(|e| e.install_status == InstallStatus::Uninstalled)
            .unwrap()
            .meta_key
            .clone();

        app.selected_meta_key = Some(key_a.clone());
        app.detail_tab = DetailTab::SaveEditor;
        app.save_dirty = true;

        app.switch_to_game(&key_b, true);
        assert_eq!(app.selected_meta_key.as_deref(), Some(key_a.as_str()));
        assert!(matches!(
            app.pending_dirty_action,
            Some(PendingDirtyAction::SelectGame {
                ref meta_key,
                prefer_cheat_tab: true
            }) if meta_key == &key_b
        ));

        let pending = app.pending_dirty_action.take().unwrap();
        app.execute_pending_dirty_action(pending);
        assert_eq!(app.selected_meta_key.as_deref(), Some(key_b.as_str()));
        assert!(!app.save_dirty);
        assert_eq!(app.detail_tab, DetailTab::Overview);

        // Switching to an installed entry with prefer_cheat_tab=true via PendingDirtyAction preserves prefer_cheat_tab
        app.save_dirty = true;
        app.switch_to_game(&key_a, true);
        let pending_inst = app.pending_dirty_action.take().unwrap();
        app.execute_pending_dirty_action(pending_inst);
        assert_eq!(app.selected_meta_key.as_deref(), Some(key_a.as_str()));
        assert!(!app.save_dirty);
        assert_eq!(app.detail_tab, DetailTab::LiveHook);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cover_missing_and_cover_textures_invalidate_when_cover_path_changes() {
        let dir = temp_dir("cover_inval");
        let gdir = dir.join("CoverGame");
        std::fs::create_dir_all(&gdir).unwrap();
        let cover_a = dir.join("a.png");
        let cover_b = dir.join("b.png");
        std::fs::write(&cover_a, b"PNG_A").unwrap();
        std::fs::write(&cover_b, b"PNG_B").unwrap();

        let report = CatalogLoadReport {
            records: vec![make_uninstalled_record(
                "CoverGame",
                "910001",
                "",
                "內建繁中",
            )],
            ..Default::default()
        };
        let mut app =
            CheatGuiApp::new_for_test(vec![dir.clone()], vec![], report, MetadataMap::new(), false);
        let key = "steam:910001";

        // Initially no cover -> cover_missing gets populated
        let ctx = egui::Context::default();
        assert!(app.get_or_load_cover(&ctx, key, None).is_none());
        assert!(app.cover_missing.contains(key));

        // Simulate a cover texture cached at cover_a
        let tex_a = ctx.load_texture("a", ColorImage::example(), TextureOptions::LINEAR);
        app.cover_textures
            .insert(key.to_string(), (cover_a.clone(), tex_a));

        // Calling get_or_load_cover with cover_b must evict stale cover_a texture and clear missing
        assert!(app.get_or_load_cover(&ctx, key, Some(&cover_b)).is_none());
        assert!(!app.cover_textures.contains_key(key));
        assert!(!app.cover_missing.contains(key));
        assert_eq!(app.retired_textures.len(), 1);

        // Rebuilding unified library when a newly matched cover appears clears cover_missing
        app.cover_missing.insert(key.to_string());
        std::fs::write(gdir.join("Game.exe"), b"MZ").unwrap();
        app.metadata.insert(
            key.to_string(),
            crate::metadata::GameMeta {
                install_path: gdir.to_string_lossy().into_owned(),
                ..Default::default()
            },
        );
        app.installed_games.push(GameEntry {
            cover_path: Some(cover_a.clone()),
            ..make_installed_entry(&dir, "CoverGame", "Game.exe")
        });
        app.rebuild_unified_library();
        assert!(app
            .find_unified_entry(key)
            .is_some_and(|e| e.cover_path.as_deref() == Some(cover_a.as_path())));
        assert!(!app.cover_missing.contains(key));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn meta_modal_save_resets_overview_and_normalizes_exe_path_and_blocks_auto_override() {
        let dir = temp_dir("meta_save");
        let ext_dir = dir.join("ExternalTitle");
        let sub_bin = ext_dir.join("bin");
        std::fs::create_dir_all(&sub_bin).unwrap();
        let default_exe = ext_dir.join("Game.exe");
        let custom_exe = sub_bin.join("CustomStart.exe");
        std::fs::write(&default_exe, b"MZ").unwrap();
        std::fs::write(&custom_exe, b"MZ").unwrap();

        let report = CatalogLoadReport {
            records: vec![make_uninstalled_record(
                "ExternalTitle",
                "920001",
                "",
                "內建繁中",
            )],
            ..Default::default()
        };
        let mut app = CheatGuiApp::new_for_test(
            vec![dir.join("LibRoot")],
            vec![],
            report,
            MetadataMap::new(),
            false,
        );
        let key = "steam:920001";
        app.bind_install_folder_for_entry_path(key, ext_dir.clone())
            .unwrap();
        app.selected_meta_key = Some(key.to_string());
        app.overview_edit_key = Some(key.to_string());
        app.overview_notes_input = "舊筆記".to_string();

        // Missing exe_path must error without corrupting installed_games
        let err = app.apply_meta_modal_save(
            key,
            "ExternalTitle",
            "",
            "",
            "920001",
            "",
            "自動",
            "新分類",
            Some(5),
            "更新筆記",
            &ext_dir.to_string_lossy(),
            "bin/DoesNotExist.exe",
        );
        assert!(err.is_err());
        assert_eq!(
            app.find_unified_entry(key)
                .unwrap()
                .installed
                .as_ref()
                .unwrap()
                .exe_path
                .as_deref(),
            Some(default_exe.as_path())
        );

        // Relative exe_path normalizes into metadata & syncs installed_games + resets overview_edit_key
        app.apply_meta_modal_save(
            key,
            "ExternalTitle",
            "",
            "",
            "920001",
            "",
            "自動",
            "新分類",
            Some(5),
            "更新筆記",
            &ext_dir.to_string_lossy(),
            "bin/CustomStart.exe",
        )
        .expect("meta modal save with relative exe should succeed");

        assert_eq!(app.metadata[key].exe_path, "bin/CustomStart.exe");
        assert_eq!(
            app.find_unified_entry(key)
                .unwrap()
                .installed
                .as_ref()
                .unwrap()
                .exe_path
                .as_deref(),
            Some(custom_exe.as_path())
        );
        assert_eq!(app.overview_notes_input, "更新筆記");
        assert_eq!(app.overview_collections_input, "新分類");
        assert_eq!(app.overview_rating_val, Some(5));

        // Clearing exe_path restores auto-detected exe in installed_games
        app.apply_meta_modal_save(
            key,
            "ExternalTitle",
            "",
            "",
            "920001",
            "",
            "自動",
            "新分類",
            Some(5),
            "更新筆記",
            &ext_dir.to_string_lossy(),
            "",
        )
        .expect("clearing exe_path should restore auto-detected exe");
        assert!(app.metadata[key].exe_path.is_empty());
        assert_eq!(
            app.find_unified_entry(key)
                .unwrap()
                .installed
                .as_ref()
                .unwrap()
                .exe_path
                .as_deref(),
            Some(default_exe.as_path())
        );

        // Auto-scanned library_roots entry cannot have install_path overridden
        let lib_root = dir.join("LibRoot");
        let auto_sub = lib_root.join("AutoScannedGame");
        std::fs::create_dir_all(auto_sub.join("www")).unwrap();
        std::fs::write(auto_sub.join("www").join("package.json"), b"{}").unwrap();
        std::fs::write(auto_sub.join("Game.exe"), b"MZ").unwrap();
        app.installed_games.push(make_installed_entry(
            &lib_root,
            "AutoScannedGame",
            "Game.exe",
        ));
        app.rebuild_unified_library();
        let auto_key = app
            .unified_games
            .iter()
            .find(|e| e.folder_name.as_deref() == Some("AutoScannedGame"))
            .unwrap()
            .meta_key
            .clone();
        assert!(app
            .apply_meta_modal_save(
                &auto_key,
                "AutoScannedGame",
                "",
                "",
                "",
                "",
                "自動",
                "",
                None,
                "",
                &ext_dir.to_string_lossy(),
                "",
            )
            .is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_engine_bound_inside_library_root_can_unbind_while_auto_scanned_cannot() {
        let root = temp_dir("unknown_in_root");
        let lib_root = root.join("LibRoot");
        let unknown_sub = lib_root.join("UnknownSub");
        std::fs::create_dir_all(&unknown_sub).unwrap();
        // No exe or engine markers -> detect_single_game returns "Unknown"
        std::fs::write(unknown_sub.join("readme.txt"), b"hello").unwrap();

        let report = CatalogLoadReport {
            records: vec![make_uninstalled_record(
                "UnknownSub",
                "930001",
                "",
                "內建繁中",
            )],
            ..Default::default()
        };
        let mut app = CheatGuiApp::new_for_test(
            vec![lib_root.clone()],
            vec![],
            report,
            MetadataMap::new(),
            false,
        );
        let key = "steam:930001";
        app.bind_install_folder_for_entry_path(key, unknown_sub.clone())
            .expect("binding Unknown-engine subfolder inside library_root should succeed");
        let bound = app.find_unified_entry(key).unwrap();
        assert_eq!(bound.install_status, InstallStatus::Installed);
        assert!(app.can_unbind_entry(bound).is_ok());

        app.unbind_install_folder_for_entry(key)
            .expect("unbinding Unknown-engine subfolder inside library_root should succeed");
        assert_eq!(
            app.find_unified_entry(key).unwrap().install_status,
            InstallStatus::Uninstalled
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn manual_bind_rejects_roots_collisions_and_flips_uninstalled_to_installed() {
        let root = temp_dir("bind_test");
        let lib_root = root.join("LibraryRoot");
        let external_game = root.join("ExternalGame");
        std::fs::create_dir_all(&lib_root).unwrap();
        std::fs::create_dir_all(&external_game).unwrap();
        std::fs::write(external_game.join("Launch.exe"), b"MZ").unwrap();

        let report = CatalogLoadReport {
            records: vec![
                make_uninstalled_record("TargetGame", "777001", "", "內建繁中"),
                make_uninstalled_record("OtherGame", "777002", "", "內建繁中"),
            ],
            ..Default::default()
        };
        let mut app = CheatGuiApp::new_for_test(
            vec![lib_root.clone()],
            vec![],
            report,
            MetadataMap::new(),
            false,
        );
        let target_key = "steam:777001";
        let other_key = "steam:777002";

        // Reject root paths (library_roots, app_root, sync_dir)
        assert!(app
            .bind_install_folder_for_entry_path(target_key, lib_root.clone())
            .is_err());
        assert!(app
            .bind_install_folder_for_entry_path(target_key, app_root())
            .is_err());
        assert!(app
            .bind_install_folder_for_entry_path(target_key, sync_dir())
            .is_err());

        // Bind TargetGame -> ExternalGame
        app.bind_install_folder_for_entry_path(target_key, external_game.clone())
            .expect("manual bind should succeed");
        let updated = app.find_unified_entry(target_key).unwrap();
        assert_eq!(updated.install_status, InstallStatus::Installed);
        assert_eq!(
            updated.installed.as_ref().unwrap().engine,
            "Clickteam_Win32"
        );
        assert!(capabilities_for(updated).can_launch);

        // Reject double-binding ExternalGame to OtherGame
        assert!(app
            .bind_install_folder_for_entry_path(other_key, external_game.clone())
            .is_err());

        // Unbind TargetGame -> returns to Uninstalled and resets active session
        app.selected_meta_key = Some(target_key.to_string());
        app.detail_tab = DetailTab::MemoryScanner;
        app.unbind_install_folder_for_entry(target_key)
            .expect("manual unbind outside library_roots should succeed");
        let unbound = app.find_unified_entry(target_key).unwrap();
        assert_eq!(unbound.install_status, InstallStatus::Uninstalled);
        assert_eq!(app.detail_tab, DetailTab::Overview);

        // Library-root auto-scanned subfolder cannot be manually unbound
        let lib_sub = lib_root.join("AutoGame");
        std::fs::create_dir_all(&lib_sub).unwrap();
        std::fs::write(lib_sub.join("Game.exe"), b"MZ").unwrap();
        let auto_entry = make_installed_entry(&lib_root, "AutoGame", "Game.exe");
        app.installed_games.push(auto_entry);
        app.rebuild_unified_library();
        let auto_key = app
            .unified_games
            .iter()
            .find(|e| e.folder_name.as_deref() == Some("AutoGame"))
            .unwrap()
            .meta_key
            .clone();
        let auto_unified = app.find_unified_entry(&auto_key).unwrap();
        assert!(app.can_unbind_entry(auto_unified).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn gallery_filter_key_invalidates_on_new_filters_and_blocked_metadata_prevents_writes() {
        let dir = temp_dir("filter_block");
        let gdir = dir.join("BoundCandidate");
        std::fs::create_dir_all(&gdir).unwrap();
        std::fs::write(gdir.join("Play.exe"), b"MZ").unwrap();

        let report = CatalogLoadReport {
            records: vec![
                make_uninstalled_record("RatedFive", "880001", "", "內建繁中"),
                make_uninstalled_record("RatedTwo", "880002", "", "未提供補丁"),
            ],
            ..Default::default()
        };
        let mut meta = MetadataMap::new();
        meta.insert(
            "steam:880001".to_string(),
            crate::metadata::GameMeta {
                rating: Some(5),
                ..Default::default()
            },
        );
        meta.insert(
            "steam:880002".to_string(),
            crate::metadata::GameMeta {
                collections: vec!["特別收藏".to_string()],
                rating: Some(2),
                ..Default::default()
            },
        );

        let mut app = CheatGuiApp::new_for_test(vec![dir.clone()], vec![], report, meta, true);

        // Blocked metadata load must refuse writes, binds, and exports
        assert!(app.persist_metadata().is_err());
        assert!(app
            .bind_install_folder_for_entry_path("steam:880001", gdir.clone())
            .is_err());
        assert!(app
            .save_overview_personal_fields("steam:880001", "測試", Some(5), "note")
            .is_err());
        assert!(app.acquire_local_tags_for_entry("steam:880001").is_err());
        assert!(export_owned_catalog_safe(&app.metadata, !app.metadata_load_blocked).is_err());

        // Filter cache invalidation for install_filter, collection_filter, and rating_filter
        app.ensure_gallery_cache();
        assert_eq!(app.cached_filtered_indices.len(), 2);

        app.rating_filter = RatingFilter::AtLeast(4);
        app.ensure_gallery_cache();
        assert_eq!(app.cached_filtered_indices.len(), 1);
        assert_eq!(
            app.unified_games[app.cached_filtered_indices[0]].meta_key,
            "steam:880001"
        );

        app.rating_filter = RatingFilter::All;
        app.collection_filter = CollectionFilter::Named("特別收藏".to_string());
        app.ensure_gallery_cache();
        assert_eq!(app.cached_filtered_indices.len(), 1);
        assert_eq!(
            app.unified_games[app.cached_filtered_indices[0]].meta_key,
            "steam:880002"
        );

        app.collection_filter = CollectionFilter::All;
        app.install_filter = InstallFilter::Installed;
        app.ensure_gallery_cache();
        assert_eq!(app.cached_filtered_indices.len(), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
