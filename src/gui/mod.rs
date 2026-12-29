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
    load_curated_catalog, materialize_meta_from_entry, reconcile_library, run_health_check,
    CatalogLoadReport, GameAction, HealthIssue, ImportPreview, ImportReport, InstallFilter,
    InstallStatus, UnifiedGameEntry,
};
use crate::cloud_sync::{
    export_owned_catalog_safe, is_safe_http_url, load_sync_status, sync_dir, url_host,
    CloudPatchIndex, ExportReport, SyncStatusSummary,
};
use crate::cover_manager::{
    build_cover_index, delete_orphan_covers, fetch_cover_image_by_code, fetch_cover_image_from_url,
    fetch_cover_image_from_url_opts, grab_image_from_clipboard, scan_orphan_covers,
    set_custom_cover_from_file, set_custom_cover_from_image, OrphanCoverScan,
};
use crate::game_scanner::{
    add_extra_game_folder, add_library_root, detect_bound_game, detect_single_game,
    library_display_name, load_filter_presets, load_le_proc_path, load_library_cache,
    load_library_roots, load_startup_config, next_library_cache_seq, normalize_bound_game_entry,
    remove_extra_game_folder, remove_library_root, save_filter_presets, save_le_proc_path,
    save_library_cache_seq, save_sort_pref, scan_multiple_libraries_with_bound,
    scan_single_library, sort_game_entries, GameEntry, SavedFilterPreset,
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
    normalize_rj_code, normalize_steam_id, normalize_tags, parse_launch_args,
    record_game_last_played, resolve_saved_exe_path, save_metadata, set_game_exe_path,
    set_game_exe_path_in_memory, set_game_tags, MetadataMap, MetadataUndoStack, StoreBundle,
};
use crate::save_es3::UnityEs3SaveEditor;
use crate::save_godot::GodotTextSaveEditor;
use crate::save_rgss::RgssSaveEditor;
use crate::save_rmmv_mz::{ActorInfo, ItemInfo, RmmvMzSaveEditor, SwitchInfo, VarInfo};
use crate::save_sol::SolSaveEditor;
use crate::save_tyrano::{unlock_tyrano_system_cg, TyranoSaveEditor};
use crate::save_unity_prefs::UnityPlayerPrefsEditor;
use crate::save_unreal::UnrealGvasSaveEditor;

mod detail;
mod library;
mod memory;
mod modals;
mod save_editor;
mod theme;

use self::theme::*;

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
            Self::Unplayed => "未遊玩",
            Self::Played => "已遊玩",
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
    use_locale_emulator: bool,
    launch_args_input: String,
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

struct CatalogImportModalState {
    csv_path: Option<PathBuf>,
    preview: Option<ImportPreview>,
    report: Option<ImportReport>,
    status_msg: String,
}

enum SidebarAction {
    SwitchGame(String),
    OpenCheat(String),
    Launch(String),
    LaunchWithLe(String),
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

    // Phase 2 UI / workflow state
    selected_keys: BTreeSet<String>,
    last_clicked_idx: Option<usize>,
    advanced_filters_open: bool,
    tag_bar_open: bool,
    search_focus_requested: bool,
    saved_presets: Vec<SavedFilterPreset>,
    preset_name_input: String,
    undo_stack: MetadataUndoStack,
    sync_status: Option<SyncStatusSummary>,
    sync_detail_open: bool,
    health_modal_open: bool,
    health_issues: Vec<HealthIssue>,
    health_selected: BTreeSet<usize>,
    import_preview_state: Option<CatalogImportModalState>,
    metadata_backup_modal_open: bool,
    metadata_backups_cache: Option<Vec<BackupEntry>>,
    batch_edit_modal_open: bool,
    detail_advanced_open: bool,

    // v1.4.0 state
    le_proc_path: String,
    orphan_cover_scan: Option<OrphanCoverScan>,
    orphan_cover_confirm: bool,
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
            selected_keys: BTreeSet::new(),
            last_clicked_idx: None,
            advanced_filters_open: false,
            tag_bar_open: false,
            search_focus_requested: false,
            saved_presets: load_filter_presets(),
            preset_name_input: String::new(),
            undo_stack: MetadataUndoStack::default(),
            sync_status: load_sync_status(),
            sync_detail_open: false,
            health_modal_open: false,
            health_issues: Vec::new(),
            health_selected: BTreeSet::new(),
            import_preview_state: None,
            metadata_backup_modal_open: false,
            metadata_backups_cache: None,
            batch_edit_modal_open: false,
            detail_advanced_open: false,
            le_proc_path: load_le_proc_path(),
            orphan_cover_scan: None,
            orphan_cover_confirm: false,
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
            selected_keys: BTreeSet::new(),
            last_clicked_idx: None,
            advanced_filters_open: false,
            tag_bar_open: false,
            search_focus_requested: false,
            saved_presets: Vec::new(),
            preset_name_input: String::new(),
            undo_stack: MetadataUndoStack::default(),
            sync_status: None,
            sync_detail_open: false,
            health_modal_open: false,
            health_issues: Vec::new(),
            health_selected: BTreeSet::new(),
            import_preview_state: None,
            metadata_backup_modal_open: false,
            metadata_backups_cache: None,
            batch_edit_modal_open: false,
            detail_advanced_open: false,
            le_proc_path: String::new(),
            orphan_cover_scan: None,
            orphan_cover_confirm: false,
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
        self.orphan_cover_scan = None;
        self.orphan_cover_confirm = false;
        let valid_keys: HashSet<&str> = self
            .unified_games
            .iter()
            .map(|g| g.meta_key.as_str())
            .collect();
        self.selected_keys
            .retain(|k| valid_keys.contains(k.as_str()));
        self.last_clicked_idx = None;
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

    pub(super) fn push_metadata_undo(&mut self, label: &str) {
        self.undo_stack
            .push(label.to_string(), self.metadata.clone());
    }

    pub(super) fn undo_last_metadata(&mut self) {
        if self.metadata_load_blocked {
            self.status_toast = "啟動時讀取 game_metadata.json 失敗，已鎖定復原寫入".to_string();
            return;
        }
        let Some((label, prev)) = self.undo_stack.undo() else {
            self.status_toast = "目前沒有可復原的編輯紀錄".to_string();
            return;
        };
        self.metadata = prev;
        self.overview_edit_key = None;
        self.rebuild_unified_library();
        match self.persist_metadata() {
            Ok(()) => {
                self.status_toast = format!("已復原：{label}");
            }
            Err(e) => {
                self.status_toast = format!("已復原「{label}」，但寫入磁碟失敗: {e}");
            }
        }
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
        self.orphan_cover_scan = None;
        self.orphan_cover_confirm = false;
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
        self.launch_game_inner(meta_key, false);
    }

    pub(super) fn launch_game_with_le(&mut self, meta_key: &str) {
        self.launch_game_inner(meta_key, true);
    }

    fn launch_game_inner(&mut self, meta_key: &str, force_le: bool) {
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
        let (use_le, raw_args) = self
            .metadata
            .get(meta_key)
            .map(|m| (force_le || m.use_locale_emulator, m.launch_args.as_str()))
            .unwrap_or((force_le, ""));
        let parsed_args = parse_launch_args(raw_args);
        let msg = if use_le {
            let le_path_str = self.le_proc_path.trim();
            let le_path = Path::new(le_path_str);
            if le_path_str.is_empty() || !le_path.is_absolute() || !le_path.is_file() {
                self.status_toast =
                    "請先在「資料庫」設定 Locale Emulator (LEProc.exe) 的完整路徑".to_string();
                return;
            }
            Self::launch_game_via_le(game, le_path, &parsed_args)
        } else {
            Self::launch_game_with_args(game, &parsed_args)
        };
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

    fn launch_game_via_le(game: &GameEntry, le_proc: &Path, args: &[String]) -> String {
        let Some(exe) = &game.exe_path else {
            return "❌ 找不到此遊戲的執行檔 (.exe)".to_string();
        };
        let mut cmd = Command::new(le_proc);
        cmd.arg(exe).args(args);
        if let Some(parent) = exe.parent() {
            cmd.current_dir(parent);
        }
        match cmd.spawn() {
            Ok(_) => format!("🚀 已透過 Locale Emulator 啟動遊戲: {}", exe.display()),
            Err(e) => format!("❌ Locale Emulator 啟動失敗: {e}"),
        }
    }

    fn launch_game_with_args(game: &GameEntry, args: &[String]) -> String {
        if args.is_empty() {
            return Self::launch_game(game);
        }
        let Some(exe) = &game.exe_path else {
            return "❌ 找不到此遊戲的執行檔 (.exe)".to_string();
        };
        let mut cmd = Command::new(exe);
        cmd.args(args);
        if let Some(parent) = exe.parent() {
            cmd.current_dir(parent);
        }
        match cmd.spawn() {
            Ok(_) => format!("🚀 已啟動遊戲: {}", exe.display()),
            Err(e) => format!("❌ 啟動失敗: {e}"),
        }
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
        self.push_metadata_undo(&format!("切換已遊玩：{}", entry.display_name));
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

        self.push_metadata_undo(&format!("取得本地標籤：{}", entry.display_name));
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

        self.push_metadata_undo(&format!("編輯總覽資訊：{}", uentry.display_name));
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
        let prev_meta = self.metadata.clone();
        let disp_name = self.bind_install_folder_in_memory(meta_key, chosen_folder.clone())?;
        self.undo_stack
            .push(format!("綁定資料夾：{disp_name}"), prev_meta);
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

        self.push_metadata_undo(&format!("解除綁定：{}", uentry.display_name));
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
        self.push_metadata_undo(&format!("編輯總覽資訊：{}", uentry.display_name));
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
        let use_locale_emulator = meta_opt.is_some_and(|m| m.use_locale_emulator);
        let launch_args_input = meta_opt.map(|m| m.launch_args.clone()).unwrap_or_default();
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
            use_locale_emulator,
            launch_args_input,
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
                        self.sync_status = load_sync_status();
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
            || self.pending_dirty_action.is_some()
            || self.sync_detail_open
            || self.health_modal_open
            || self.import_preview_state.is_some()
            || self.metadata_backup_modal_open
            || self.batch_edit_modal_open;
        if any_modal_open && render_modal_backdrop(ctx) {
            self.cover_modal = None;
            self.meta_modal = None;
            self.tag_modal = None;
            self.actor_modal = None;
            self.lucky_modal = None;
            self.library_modal_open = false;
            self.store_picker_modal = None;
            self.pending_dirty_action = None;
            self.sync_detail_open = false;
            self.health_modal_open = false;
            self.orphan_cover_scan = None;
            self.orphan_cover_confirm = false;
            self.import_preview_state = None;
            self.metadata_backup_modal_open = false;
            self.metadata_backups_cache = None;
            self.batch_edit_modal_open = false;
        }

        // Global keyboard shortcuts (Ctrl+F, Ctrl+Z, Esc, ArrowUp/Down, Enter)
        self.handle_library_shortcuts(ctx, any_modal_open);

        // Modals
        self.render_cover_modal(ctx);
        self.render_meta_modal(ctx);
        self.render_tag_modal(ctx);
        self.render_actor_modal(ctx);
        self.render_lucky_modal(ctx);
        self.render_library_modal(ctx);
        self.render_store_picker_modal(ctx);
        self.render_dirty_confirm_modal(ctx);
        self.render_batch_edit_modal(ctx);
        self.render_health_modal(ctx);
        self.render_import_preview_modal(ctx);
        self.render_metadata_backup_modal(ctx);
        self.render_sync_detail_modal(ctx);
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

fn apply_saved_exe_overrides(games: &mut [GameEntry], meta: &MetadataMap) {
    for g in games {
        if let Some(saved) = resolve_saved_exe_path(&g.name, &g.folder, meta) {
            g.exe_path = Some(saved);
        }
    }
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
        .with_title("⚡ 通用遊戲修改器 (Rust Native)")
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
        "hgame_manager",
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
        fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    collect_rs(&path, out);
                } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
                    out.push(path);
                }
            }
        }
        let fe0f = char::from_u32(0xFE0F).unwrap();
        let gui_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("gui");
        let mut files = Vec::new();
        collect_rs(&gui_dir, &mut files);
        for path in &files {
            let text = std::fs::read_to_string(path).unwrap();
            assert!(
                !text.contains(fe0f),
                "{} must contain zero U+FE0F characters",
                path.display()
            );
        }
        assert!(
            files.len() >= 11,
            "expected at least 11 gui module files (including modals/), checked {}",
            files.len()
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
            app.status_toast.contains("未安裝")
                || app.status_toast.contains("綁定")
                || app.status_toast.contains("找不到")
                || app.status_toast.contains("失敗")
                || app.status_toast.contains('🔒')
                || app.status_toast.contains('⚠')
                || app.status_toast.contains('❌'),
            "unexpected toast: {}",
            app.status_toast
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
            false,
            "",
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
            true,
            "-popupwindow \"--lang=ja\"",
        )
        .expect("meta modal save with relative exe should succeed");
        assert!(app.metadata[key].use_locale_emulator);
        assert_eq!(app.metadata[key].launch_args, "-popupwindow \"--lang=ja\"");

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
            false,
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
                false,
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
