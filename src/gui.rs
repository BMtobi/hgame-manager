//! Native Rust GUI (egui/eframe) — Steam-Style 16:10 Cover Gallery + Full-Window 3-Tab Cheat Workspace.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{
    self, Align, Color32, ColorImage, FontData, FontDefinitions, FontFamily, Frame, Layout, Margin,
    RichText, Rounding, ScrollArea, Sense, Stroke, TextureHandle, TextureOptions, Vec2,
};
use image::DynamicImage;
use serde_json::json;

use crate::backup::restore_original_backup;
use crate::cover_manager::{
    fetch_cover_image_by_code, fetch_cover_image_from_url, grab_image_from_clipboard,
    set_custom_cover_from_file, set_custom_cover_from_image,
};
use crate::game_scanner::{
    add_extra_game_folder, add_library_root, library_display_name, load_library_roots,
    load_sort_pref, remove_extra_game_folder, remove_library_root, save_sort_pref,
    scan_multiple_libraries, scan_single_library, sort_game_entries, GameEntry,
};
use crate::live_hook::{
    install_live_hook, is_live_hook_installed, read_live_state, send_live_command,
    uninstall_live_hook, LiveState,
};
use crate::memory_scanner::{
    list_running_processes, MemoryScanner, ProcessInfo, ScanCandidate, ScanComparison,
    ScanValueType,
};
use crate::metadata::{
    collect_all_tags, extract_any_store_code, fetch_all_store_info, fetch_dlsite_title_by_rj,
    fetch_release_date_by_code, fetch_release_date_for_game, fetch_release_date_with_source,
    fetch_steam_title_by_id, fetch_tags_by_code, format_detail_title, get_game_display_info,
    get_game_full_info, get_game_last_played, get_game_release_date, get_game_source_explicit,
    get_game_steam_id, get_game_store_urls, get_game_tags, get_game_tags_slice, infer_game_source,
    load_metadata, normalize_ra_code, normalize_release_date, normalize_rj_code,
    normalize_steam_id, normalize_tags, record_game_last_played, resolve_saved_exe_path,
    save_metadata, set_game_exe_path, set_game_tags, MetadataMap, StoreBundle,
};
use crate::save_es3::UnityEs3SaveEditor;
use crate::save_rgss::RgssSaveEditor;
use crate::save_rmmv_mz::{ActorInfo, RmmvMzSaveEditor};
use crate::save_sol::SolSaveEditor;
use crate::save_tyrano::{unlock_tyrano_system_cg, TyranoSaveEditor};

const BG_DARK: Color32 = Color32::from_rgb(23, 29, 37);
const BG_PANEL: Color32 = Color32::from_rgb(27, 34, 44);
const BG_CARD: Color32 = Color32::from_rgb(35, 45, 59);
const STEAM_BLUE: Color32 = Color32::from_rgb(102, 192, 244);
const ACCENT_BLUE: Color32 = Color32::from_rgb(31, 111, 235);
const TEXT_MAIN: Color32 = Color32::from_rgb(230, 237, 243);
const TEXT_MUTED: Color32 = Color32::from_rgb(148, 163, 184);
const PLAYED_GOLD: Color32 = Color32::from_rgb(245, 158, 11);
const DISABLED_BG: Color32 = Color32::from_rgb(30, 36, 46);
const DISABLED_TEXT: Color32 = Color32::from_rgb(100, 116, 139);
const PLAYED_TAG: &str = "已遊玩";
const MAX_COVER_TEXTURES: usize = 200;

fn is_save_supported(engine: &str) -> bool {
    matches!(
        engine,
        "RMMZ" | "RMMV" | "RGSS1" | "RGSS3" | "TyranoScript" | "Flash_SOL" | "Unity_ES3"
    )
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
            Self::All => "全部",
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

    fn matches(self, source: &str) -> bool {
        match self {
            Self::All => true,
            Self::DLsite => source == "DLsite",
            Self::Steam => source == "Steam",
            Self::P072 => source == "072",
            Self::Other => source == "其他",
        }
    }
}

enum ActiveSaveEditor {
    RmmvMz(Box<RmmvMzSaveEditor>),
    Rgss(Box<RgssSaveEditor>),
    Tyrano(TyranoSaveEditor),
    Sol(SolSaveEditor),
    Es3(UnityEs3SaveEditor),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppView {
    Gallery,
    Detail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetailTab {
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
enum EngineFilter {
    All,
    RmmvMz,
    Rgss,
    Tyrano,
    FlashEs3,
    Win32Wolf,
}

impl EngineFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::RmmvMz => "RMMZ / MV",
            Self::Rgss => "RGSS (XP/VX)",
            Self::Tyrano => "Tyrano",
            Self::FlashEs3 => "Flash / ES3",
            Self::Win32Wolf => "Win32 / Wolf",
        }
    }

    fn matches(self, engine: &str) -> bool {
        match self {
            Self::All => true,
            Self::RmmvMz => matches!(engine, "RMMZ" | "RMMV"),
            Self::Rgss => engine.starts_with("RGSS"),
            Self::Tyrano => engine == "TyranoScript",
            Self::FlashEs3 => matches!(engine, "Flash_SOL" | "Unity_ES3"),
            Self::Win32Wolf => matches!(engine, "Clickteam_Win32" | "WolfRPG" | "Unity"),
        }
    }
}

struct CoverModalState {
    game_name: String,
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
}

impl GameSortBy {
    fn label(self) -> &'static str {
        match self {
            Self::DateAdded => "入資料庫時間",
            Self::LastPlayed => "最近遊玩",
            Self::Name => "名稱",
            Self::ReleaseDate => "遊戲上市時間",
        }
    }

    fn as_key(self) -> &'static str {
        match self {
            Self::DateAdded => "date_added",
            Self::LastPlayed => "last_played",
            Self::Name => "name",
            Self::ReleaseDate => "release_date",
        }
    }

    fn from_key(k: &str) -> Self {
        match k {
            "date_added" => Self::DateAdded,
            "last_played" => Self::LastPlayed,
            "release_date" => Self::ReleaseDate,
            _ => Self::Name,
        }
    }

    fn default_asc(self) -> bool {
        matches!(self, Self::Name)
    }

    fn dir_label(self, asc: bool) -> &'static str {
        match (self, asc) {
            (Self::Name, true) => "↑ A→Z",
            (Self::Name, false) => "↓ Z→A",
            (_, true) => "↑ 舊→新",
            (_, false) => "↓ 新→舊",
        }
    }
}

enum ReleaseDateBatchMsg {
    Progress {
        folder: String,
        release_date: Option<String>,
        done: usize,
        total: usize,
    },
    Finished {
        updated: usize,
        total: usize,
    },
}

struct MetaModalState {
    folder_name: String,
    display_name: String,
    rj_code: String,
    ra_code: String,
    steam_id: String,
    release_date: String,
    source: String,
    status_msg: String,
}

struct TagModalState {
    folder_name: String,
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
    exp: String,
    param_plus: [String; 8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GalleryFilterKey {
    data_version: u64,
    search_query: String,
    engine_filter: EngineFilter,
    source_filter: SourceFilter,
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
        game_name: String,
        result: Result<(DynamicImage, String), String>,
    },
    QuickCoverApplied {
        game_name: String,
        result: Result<(PathBuf, String), String>,
    },
    MetaFieldFetched {
        folder: String,
        title: Option<String>,
        release_date: Option<String>,
        status: String,
    },
    TagsFetched {
        folder: String,
        tags: Vec<String>,
        status: String,
    },
}

struct FullFetchResultMsg {
    folder: String,
    rj: String,
    ra: String,
    steam_id: String,
    result: Result<(StoreBundle, Option<PathBuf>), String>,
}

type ScanResultMsg = (Option<PathBuf>, Vec<GameEntry>);

pub struct CheatGuiApp {
    library_roots: Vec<PathBuf>,
    games: Vec<GameEntry>,
    metadata: MetadataMap,
    data_version: u64,
    cached_filter_key: Option<GalleryFilterKey>,
    cached_filtered_indices: Vec<usize>,
    cached_tags_version: u64,
    cached_all_tags: Vec<(String, usize)>,
    cached_missing_release_cnt: usize,
    cover_textures: HashMap<String, Option<TextureHandle>>,
    cover_lru: VecDeque<String>,
    cover_loading: HashSet<String>,
    cover_req_tx: Sender<(String, PathBuf)>,
    cover_res_rx: Receiver<(String, Option<ColorImage>)>,
    scan_res_rx: Option<Receiver<ScanResultMsg>>,
    is_scanning: bool,
    release_date_rx: Option<Receiver<ReleaseDateBatchMsg>>,
    release_date_progress: Option<(usize, usize)>,
    full_fetch_rx: Option<Receiver<FullFetchResultMsg>>,
    is_full_fetching: bool,
    bg_tx: Sender<BgEvent>,
    bg_rx: Receiver<BgEvent>,
    mem_scanning: bool,
    retired_textures: Vec<(u8, TextureHandle)>,

    // Navigation & Filtering
    view: AppView,
    selected_game_idx: Option<usize>,
    search_query: String,
    engine_filter: EngineFilter,
    source_filter: SourceFilter,
    played_filter: PlayedFilter,
    sort_by: GameSortBy,
    sort_asc: bool,
    selected_library_filter: Option<PathBuf>,
    selected_tags: BTreeSet<String>,
    tags_expanded: bool,
    status_toast: String,

    // Detail View State
    detail_tab: DetailTab,
    live_state: Option<LiveState>,
    last_live_poll: Instant,
    live_gold_input: String,
    live_god_mode: bool,
    live_no_clip: bool,

    // Save Editor State
    selected_save_idx: usize,
    save_editor: Option<ActiveSaveEditor>,
    save_sub_tab: SaveSubTab,
    save_gold_input: String,
    save_var_search: String,
    save_sw_search: String,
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
    mem_val_type: ScanValueType,
    mem_scan_input: String,
    mem_write_input: String,
    mem_freeze_label: String,
    mem_status: String,

    // Modals
    cover_modal: Option<CoverModalState>,
    meta_modal: Option<MetaModalState>,
    tag_modal: Option<TagModalState>,
    actor_modal: Option<ActorModalState>,
    lucky_modal: Option<usize>,
    lucky_nonce: u64,
    library_modal_open: bool,
    store_picker_modal: Option<StorePickerModalState>,
}

impl CheatGuiApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_cjk_fonts(&cc.egui_ctx);
        setup_steam_theme(&cc.egui_ctx);

        let library_roots = load_library_roots();
        let metadata = load_metadata();
        let games = Vec::new();
        let processes = Vec::new();

        // Background cover decoder thread (lazy, non-blocking startup)
        let (cover_req_tx, req_rx) = mpsc::channel::<(String, PathBuf)>();
        let (res_tx, cover_res_rx) = mpsc::channel::<(String, Option<ColorImage>)>();
        let repaint_ctx = cc.egui_ctx.clone();
        thread::spawn(move || {
            while let Ok((name, path)) = req_rx.recv() {
                let decoded = decode_color_image_from_path(&path);
                let _ = res_tx.send((name, decoded));
                repaint_ctx.request_repaint();
            }
        });

        let (bg_tx, bg_rx) = mpsc::channel::<BgEvent>();
        let (saved_sort_key, saved_sort_asc) = load_sort_pref();
        let sort_by = GameSortBy::from_key(&saved_sort_key);
        let sort_asc = saved_sort_asc.unwrap_or_else(|| sort_by.default_asc());

        let mut app = Self {
            library_roots,
            games,
            metadata,
            data_version: 1,
            cached_filter_key: None,
            cached_filtered_indices: Vec::new(),
            cached_tags_version: 0,
            cached_all_tags: Vec::new(),
            cached_missing_release_cnt: 0,
            cover_textures: HashMap::new(),
            cover_lru: VecDeque::new(),
            cover_loading: HashSet::new(),
            cover_req_tx,
            cover_res_rx,
            scan_res_rx: None,
            is_scanning: false,
            release_date_rx: None,
            release_date_progress: None,
            full_fetch_rx: None,
            is_full_fetching: false,
            bg_tx,
            bg_rx,
            mem_scanning: false,
            retired_textures: Vec::new(),
            view: AppView::Gallery,
            selected_game_idx: None,
            search_query: String::new(),
            engine_filter: EngineFilter::All,
            source_filter: SourceFilter::All,
            played_filter: PlayedFilter::All,
            sort_by,
            sort_asc,
            selected_library_filter: None,
            selected_tags: BTreeSet::new(),
            tags_expanded: false,
            status_toast: String::new(),
            detail_tab: DetailTab::LiveHook,
            live_state: None,
            last_live_poll: Instant::now() - Duration::from_secs(5),
            live_gold_input: "9999999".to_string(),
            live_god_mode: false,
            live_no_clip: false,
            selected_save_idx: 0,
            save_editor: None,
            save_sub_tab: SaveSubTab::ActorsGold,
            save_gold_input: String::new(),
            save_var_search: String::new(),
            save_sw_search: String::new(),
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
            processes,
            selected_proc_idx: 0,
            mem_scanner: None,
            mem_val_type: ScanValueType::Int32,
            mem_scan_input: String::new(),
            mem_write_input: "99999".to_string(),
            mem_freeze_label: "鎖定數值".to_string(),
            mem_status: "請選擇正在執行的遊戲處理程序後點擊「附加進程」".to_string(),
            cover_modal: None,
            meta_modal: None,
            tag_modal: None,
            actor_modal: None,
            lucky_modal: None,
            lucky_nonce: 0,
            library_modal_open: false,
            store_picker_modal: None,
        };
        app.start_async_rescan(&cc.egui_ctx, None);
        app
    }

    fn bump_data_version(&mut self) {
        self.data_version = self.data_version.wrapping_add(1);
    }

    fn ensure_gallery_cache(&mut self) {
        if self.cached_tags_version != self.data_version {
            self.cached_all_tags = collect_all_tags(&self.metadata);
            self.cached_missing_release_cnt = self
                .games
                .iter()
                .filter(|g| {
                    if !get_game_release_date(&g.name, &self.metadata).is_empty() {
                        return false;
                    }
                    let (_, rj, ra) = get_game_full_info(&g.name, &self.metadata);
                    let sid = get_game_steam_id(&g.name, &self.metadata);
                    !rj.is_empty() || !ra.is_empty() || !sid.is_empty()
                })
                .count();
            self.cached_tags_version = self.data_version;
        }

        let cache_valid = self.cached_filter_key.as_ref().is_some_and(|k| {
            k.data_version == self.data_version
                && k.engine_filter == self.engine_filter
                && k.source_filter == self.source_filter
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
            engine_filter: self.engine_filter,
            source_filter: self.source_filter,
            played_filter: self.played_filter,
            sort_by: self.sort_by,
            sort_asc: self.sort_asc,
            selected_library_filter: self.selected_library_filter.clone(),
            selected_tags: self.selected_tags.clone(),
        });
    }

    fn start_async_rescan(&mut self, ctx: &egui::Context, target_root: Option<PathBuf>) {
        if self.is_scanning {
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
                "⏳ 正在背景掃描資料庫「{}」...",
                library_display_name(single)
            );
        } else {
            self.status_toast = format!("⏳ 正在背景掃描全部 {} 個資料庫...", roots_snapshot.len());
        }

        let meta_snapshot = self.metadata.clone();
        thread::spawn(move || {
            let mut scanned = match &target_root {
                Some(root) => scan_single_library(root, true),
                None => scan_multiple_libraries(&roots_snapshot, true),
            };
            apply_saved_exe_overrides(&mut scanned, &meta_snapshot);
            let _ = tx.send((target_root, scanned));
            repaint_ctx.request_repaint();
        });
    }

    fn poll_async_scan(&mut self) {
        let finished = match &self.scan_res_rx {
            Some(rx) => rx.try_recv().ok(),
            None => None,
        };
        if let Some((target_root, mut scanned)) = finished {
            self.scan_res_rx = None;
            self.is_scanning = false;
            // Re-apply latest authoritative main-thread exe overrides without overwriting self.metadata
            apply_saved_exe_overrides(&mut scanned, &self.metadata);
            self.selected_game_idx = None;
            self.lucky_modal = None;

            if let Some(root) = target_root {
                let root_low = root.to_string_lossy().to_ascii_lowercase();
                let scanned_cnt = scanned.len();
                let lib_name = library_display_name(&root);
                // Replace only games belonging to this specific database root
                self.games.retain(|g| {
                    g.is_extra || g.library_root.to_string_lossy().to_ascii_lowercase() != root_low
                });
                let mut existing_folders: HashSet<String> = self
                    .games
                    .iter()
                    .map(|g| g.folder.to_string_lossy().to_ascii_lowercase())
                    .collect();
                for entry in scanned {
                    let key = entry.folder.to_string_lossy().to_ascii_lowercase();
                    if existing_folders.insert(key) {
                        self.games.push(entry);
                    }
                }
                sort_game_entries(&mut self.games);
                self.status_toast = format!(
                    "✅ 已完成資料庫「{lib_name}」掃描（{scanned_cnt} 款，總計 {} 款）",
                    self.games.len()
                );
            } else {
                self.games = scanned;
                self.status_toast = format!("✅ 已重掃全部資料庫，共 {} 款遊戲", self.games.len());
            }
            self.bump_data_version();
        }
    }

    fn start_batch_fetch_release_dates(&mut self, ctx: &egui::Context) {
        if self.release_date_rx.is_some() {
            return;
        }
        let mut jobs: Vec<(String, String, String, String)> = Vec::new();
        for g in &self.games {
            if !get_game_release_date(&g.name, &self.metadata).is_empty() {
                continue;
            }
            let (_, rj, ra) = get_game_full_info(&g.name, &self.metadata);
            let sid = get_game_steam_id(&g.name, &self.metadata);
            if !rj.is_empty() || !ra.is_empty() || !sid.is_empty() {
                jobs.push((g.name.clone(), rj, ra, sid));
            }
        }
        if jobs.is_empty() {
            self.status_toast = "✅ 所有有編號的遊戲都已經有上市日期了".to_string();
            return;
        }
        let total = jobs.len();
        let (tx, rx) = mpsc::channel();
        self.release_date_rx = Some(rx);
        self.release_date_progress = Some((0, total));
        self.status_toast = format!("⏳ 背景補抓遊戲上市日期中 (0/{total})...");
        let repaint_ctx = ctx.clone();
        thread::spawn(move || {
            let mut updated = 0usize;
            for (idx, (folder, rj, ra, sid)) in jobs.into_iter().enumerate() {
                if idx > 0 {
                    thread::sleep(Duration::from_millis(350));
                }
                let found = fetch_release_date_for_game(&rj, &ra, &sid);
                if found.is_some() {
                    updated += 1;
                }
                let _ = tx.send(ReleaseDateBatchMsg::Progress {
                    folder,
                    release_date: found,
                    done: idx + 1,
                    total,
                });
                repaint_ctx.request_repaint();
            }
            let _ = tx.send(ReleaseDateBatchMsg::Finished { updated, total });
            repaint_ctx.request_repaint();
        });
    }

    fn poll_release_date_batch(&mut self) {
        let Some(rx) = self.release_date_rx.take() else {
            return;
        };
        let mut finished = false;
        let mut dirty = false;
        let mut last_done = 0usize;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                ReleaseDateBatchMsg::Progress {
                    folder,
                    release_date,
                    done,
                    total,
                } => {
                    last_done = done;
                    self.release_date_progress = Some((done, total));
                    if let Some(date) = release_date {
                        let entry = self.metadata.entry(folder).or_default();
                        entry.release_date = date;
                        dirty = true;
                    }
                    self.status_toast = format!("⏳ 背景補抓遊戲上市日期中 ({done}/{total})...");
                }
                ReleaseDateBatchMsg::Finished { updated, total } => {
                    finished = true;
                    self.release_date_progress = None;
                    self.status_toast =
                        format!("✅ 上市日期補抓完成：成功更新 {updated}/{total} 款遊戲");
                }
            }
        }
        if dirty {
            self.bump_data_version();
            if finished || last_done.is_multiple_of(15) {
                let _ = save_metadata(&self.metadata);
            }
        } else if finished {
            let _ = save_metadata(&self.metadata);
        }
        if !finished {
            self.release_date_rx = Some(rx);
        }
    }

    fn start_full_store_fetch(
        &mut self,
        ctx: &egui::Context,
        folder: String,
        rj: String,
        ra: String,
        steam_id: String,
    ) {
        if self.is_full_fetching {
            self.status_toast = "⏳ 已有抓取任務進行中，請稍候...".to_string();
            return;
        }
        let clean_rj = normalize_rj_code(&rj);
        let clean_ra = normalize_ra_code(&ra);
        let clean_sid = normalize_steam_id(&steam_id);
        if clean_rj.is_empty() && clean_ra.is_empty() && clean_sid.is_empty() {
            let msg = "⚠ 請先填寫 RJ / RA / Steam 編號（或貼上商店網址）".to_string();
            self.status_toast = msg.clone();
            if let Some(m) = self.meta_modal.as_mut() {
                if m.folder_name == folder {
                    m.status_msg = msg.clone();
                }
            }
            if let Some(m) = self.tag_modal.as_mut() {
                if m.folder_name == folder {
                    m.status_msg = msg;
                }
            }
            return;
        }

        let wait_msg = "⏳ 背景一鍵抓取標題、標籤、封面與上市日 (DLsite 優先)...".to_string();
        self.status_toast = wait_msg.clone();
        if let Some(m) = self.meta_modal.as_mut() {
            if m.folder_name == folder {
                m.status_msg = wait_msg.clone();
            }
        }
        if let Some(m) = self.tag_modal.as_mut() {
            if m.folder_name == folder {
                m.status_msg = wait_msg;
            }
        }

        let (tx, rx) = mpsc::channel();
        self.full_fetch_rx = Some(rx);
        self.is_full_fetching = true;
        let repaint_ctx = ctx.clone();

        thread::spawn(move || {
            let res = match fetch_all_store_info(&clean_rj, &clean_ra, &clean_sid) {
                Ok(bundle) => {
                    let cover_dst = bundle.cover_url.as_deref().and_then(|url| {
                        fetch_cover_image_from_url(url)
                            .and_then(|img| set_custom_cover_from_image(&folder, &img))
                            .ok()
                    });
                    Ok((bundle, cover_dst))
                }
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(FullFetchResultMsg {
                folder,
                rj: clean_rj,
                ra: clean_ra,
                steam_id: clean_sid,
                result: res,
            });
            repaint_ctx.request_repaint();
        });
    }

    fn poll_full_store_fetch(&mut self) {
        let finished = match &self.full_fetch_rx {
            Some(rx) => rx.try_recv().ok(),
            None => None,
        };
        let Some(msg) = finished else {
            return;
        };
        self.full_fetch_rx = None;
        self.is_full_fetching = false;

        match msg.result {
            Ok((bundle, cover_dst)) => {
                let mut parts: Vec<String> = Vec::new();
                let entry = self.metadata.entry(msg.folder.clone()).or_default();
                if !msg.rj.is_empty() {
                    entry.rj = msg.rj.clone();
                }
                if !msg.ra.is_empty() {
                    entry.ra = msg.ra.clone();
                }
                if !msg.steam_id.is_empty() {
                    entry.steam_id = msg.steam_id.clone();
                }
                if let Some(ref title) = bundle.title {
                    entry.display_name = title.clone();
                    parts.push("標題".to_string());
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
                let updated_tags = entry.tags.clone();
                let _ = save_metadata(&self.metadata);
                self.bump_data_version();

                if let Some(dst) = cover_dst {
                    self.invalidate_cover(&msg.folder, dst);
                    parts.push("封面".to_string());
                }

                let summary = format!(
                    "✅ [{}] 一鍵抓取完成：{}",
                    bundle.primary_source,
                    parts.join(" + ")
                );
                self.status_toast = summary.clone();
                if let Some(m) = self.meta_modal.as_mut() {
                    if m.folder_name == msg.folder {
                        if let Some(ref title) = bundle.title {
                            m.display_name = title.clone();
                        }
                        if let Some(ref rd) = bundle.release_date {
                            m.release_date = rd.clone();
                        }
                        m.status_msg = summary.clone();
                    }
                }
                if let Some(m) = self.tag_modal.as_mut() {
                    if m.folder_name == msg.folder {
                        if let Some(ref title) = bundle.title {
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
                    if m.folder_name == msg.folder {
                        m.status_msg = err_msg.clone();
                    }
                }
                if let Some(m) = self.tag_modal.as_mut() {
                    if m.folder_name == msg.folder {
                        m.status_msg = err_msg;
                    }
                }
            }
        }
    }

    fn touch_cover_lru(&mut self, game_name: &str) {
        if let Some(pos) = self.cover_lru.iter().position(|k| k == game_name) {
            self.cover_lru.remove(pos);
        }
        self.cover_lru.push_back(game_name.to_string());
    }

    fn evict_cover_lru_if_needed(&mut self) {
        while self.cover_textures.len() > MAX_COVER_TEXTURES {
            if let Some(oldest) = self.cover_lru.pop_front() {
                if let Some(Some(old_tex)) = self.cover_textures.remove(&oldest) {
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
        game_name: &str,
        cover_path: Option<&Path>,
    ) -> Option<TextureHandle> {
        if let Some(entry) = self.cover_textures.get(game_name).cloned() {
            self.touch_cover_lru(game_name);
            return entry;
        }
        if let Some(path) = cover_path {
            if self.cover_loading.insert(game_name.to_string()) {
                let _ = self
                    .cover_req_tx
                    .send((game_name.to_string(), path.to_path_buf()));
            }
        } else {
            self.cover_textures.insert(game_name.to_string(), None);
            self.touch_cover_lru(game_name);
            self.evict_cover_lru_if_needed();
        }
        None
    }

    fn drain_decoded_covers(&mut self, ctx: &egui::Context) {
        for _ in 0..8 {
            match self.cover_res_rx.try_recv() {
                Ok((name, img_opt)) => {
                    self.cover_loading.remove(&name);
                    let tex = img_opt.map(|ci| ctx.load_texture(&name, ci, TextureOptions::LINEAR));
                    if let Some(Some(old)) = self.cover_textures.insert(name.clone(), tex) {
                        self.retired_textures.push((3, old));
                    }
                    self.touch_cover_lru(&name);
                    self.evict_cover_lru_if_needed();
                }
                Err(_) => break,
            }
        }
    }

    fn invalidate_cover(&mut self, game_name: &str, new_path: PathBuf) {
        self.cover_loading.remove(game_name);
        if let Some(pos) = self.cover_lru.iter().position(|k| k == game_name) {
            self.cover_lru.remove(pos);
        }
        if let Some(Some(old_tex)) = self.cover_textures.remove(game_name) {
            self.retired_textures.push((3, old_tex));
        }
        for g in &mut self.games {
            if g.name == game_name {
                g.cover_path = Some(new_path.clone());
            }
        }
    }

    fn open_game_detail(&mut self, idx: usize) {
        self.selected_game_idx = Some(idx);
        self.view = AppView::Detail;
        self.save_editor = None;
        self.save_dirty = false;
        self.save_kv_search.clear();
        self.selected_save_idx = 0;
        self.live_god_mode = false;
        self.live_no_clip = false;
        self.edit_var_id = None;
        self.edit_item_id = None;
        self.edit_kv_key = None;

        if let Some(game) = self.games.get(idx) {
            self.mem_val_type = ScanValueType::from_str_key(&game.memory_scan_mode);
            self.detail_tab = if game.hook_supported {
                DetailTab::LiveHook
            } else if !game.save_files.is_empty() {
                DetailTab::SaveEditor
            } else {
                DetailTab::MemoryScanner
            };
            self.live_state = read_live_state(&game.folder, &game.engine);
            if !game.save_files.is_empty() {
                let first_save = game.save_files[0].clone();
                let engine = game.engine.clone();
                let data_dir = game.data_dir.clone();
                let folder = game.folder.clone();
                let gname = game.name.clone();
                self.load_save_file(&first_save, &engine, data_dir.as_deref(), &folder, &gname);
            }
        }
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
            "Unity_ES3" => UnityEs3SaveEditor::open(save_path, game_name)
                .map(ActiveSaveEditor::Es3)
                .map_err(|e| e.to_string()),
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
                self.status_toast = format!("❌ 解析存檔失敗: {err}");
            }
        }
    }

    fn pick_exe_for_game(&mut self, game_idx: usize) -> bool {
        let Some(game) = self.games.get(game_idx) else {
            return false;
        };
        let mut dlg = rfd::FileDialog::new()
            .set_title(format!(
                "選擇「{}」的遊戲啟動檔 (.exe / .bat / .lnk)",
                game.name
            ))
            .add_filter("執行檔", &["exe", "bat", "cmd", "lnk"])
            .add_filter("所有檔案", &["*"]);
        if game.folder.exists() {
            dlg = dlg.set_directory(&game.folder);
        }
        if let Some(chosen) = dlg.pick_file() {
            let folder_name = game.name.clone();
            let game_folder = game.folder.clone();
            self.games[game_idx].exe_path = Some(chosen.clone());
            match set_game_exe_path(&mut self.metadata, &folder_name, &game_folder, &chosen) {
                Ok(()) => {
                    self.status_toast = format!("✅ 已指定啟動檔: {}", chosen.display());
                }
                Err(e) => {
                    self.status_toast = format!("⚠ 已暫時指定啟動檔，但儲存設定失敗: {e}");
                }
            }
            return true;
        }
        false
    }

    fn launch_game_at(&mut self, game_idx: usize) {
        let needs_pick = self
            .games
            .get(game_idx)
            .is_none_or(|g| g.exe_path.as_ref().is_none_or(|p| !p.exists()));
        if needs_pick && !self.pick_exe_for_game(game_idx) {
            self.status_toast = "已取消選擇啟動檔".to_string();
            return;
        }
        if let Some(g) = self.games.get(game_idx) {
            let gname = g.name.clone();
            let msg = Self::launch_game(g);
            if msg.starts_with("🚀") {
                let _ = record_game_last_played(&mut self.metadata, &gname);
                self.bump_data_version();
            }
            self.status_toast = msg;
        }
    }

    fn launch_game(game: &GameEntry) -> String {
        if let Some(exe) = &game.exe_path {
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

    fn open_game_folder(folder: &Path) -> String {
        if !folder.exists() {
            return format!("❌ 找不到資料夾: {}", folder.display());
        }
        match Command::new("explorer").arg(folder).spawn() {
            Ok(_) => format!("📂 已開啟資料夾: {}", folder.display()),
            Err(e) => format!("❌ 開啟資料夾失敗: {e}"),
        }
    }

    fn open_store_url(url: &str) -> String {
        let trimmed = url.trim();
        if !(trimmed.starts_with("https://") || trimmed.starts_with("http://"))
            || trimmed.chars().any(|c| c.is_control())
        {
            return "❌ 拒絕開啟非法的商店網址（僅允許 http/https）".to_string();
        }
        let open_w: Vec<u16> = "open\0".encode_utf16().collect();
        let url_w: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: Both `open_w` and `url_w` are NUL-terminated UTF-16 buffers valid for the duration of the call.
        let res = unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                std::ptr::null_mut(),
                open_w.as_ptr(),
                url_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            )
        };
        if (res as isize) > 32 {
            format!("🌐 已開啟商店頁面: {trimmed}")
        } else {
            format!("❌ 開啟瀏覽器失敗 (ShellExecuteW code={})", res as isize)
        }
    }

    fn trigger_open_store(&mut self, folder_name: &str) {
        let urls = get_game_store_urls(folder_name, &self.metadata);
        if urls.is_empty() {
            self.status_toast = "⚠ 此遊戲尚未填寫 RJ / RA / Steam 編號".to_string();
        } else if urls.len() == 1 {
            self.status_toast = Self::open_store_url(&urls[0].1);
        } else {
            let (dn, _) = get_game_display_info(folder_name, &self.metadata);
            self.store_picker_modal = Some(StorePickerModalState {
                game_title: dn,
                urls,
            });
        }
    }

    fn has_played_tag(&self, folder_name: &str) -> bool {
        get_game_tags(folder_name, &self.metadata)
            .iter()
            .any(|t| t.eq_ignore_ascii_case(PLAYED_TAG))
    }

    fn toggle_played_tag(&mut self, folder_name: &str) {
        let mut tags = get_game_tags(folder_name, &self.metadata);
        let was_played = tags.iter().any(|t| t.eq_ignore_ascii_case(PLAYED_TAG));
        if was_played {
            tags.retain(|t| !t.eq_ignore_ascii_case(PLAYED_TAG));
        } else {
            tags.push(PLAYED_TAG.to_string());
        }
        match set_game_tags(&mut self.metadata, folder_name, tags) {
            Ok(()) => {
                self.bump_data_version();
                self.status_toast = if was_played {
                    format!("↩ 已移除「{folder_name}」的「{PLAYED_TAG}」標籤")
                } else {
                    format!("✅ 已將「{folder_name}」標記為「{PLAYED_TAG}」")
                };
            }
            Err(e) => self.status_toast = format!("❌ 更新標籤失敗: {e}"),
        }
    }

    fn filtered_game_indices(&self) -> Vec<usize> {
        let q = self.search_query.trim().to_lowercase();
        let q_tag = q.trim_start_matches('#');
        let mut items: Vec<(usize, String, u64, u64, String)> = self
            .games
            .iter()
            .enumerate()
            .filter_map(|(i, g)| {
                if let Some(ref sel_lib) = self.selected_library_filter {
                    let sel_low = sel_lib.to_string_lossy().to_ascii_lowercase();
                    if g.library_root.to_string_lossy().to_ascii_lowercase() != sel_low {
                        return None;
                    }
                }
                if !self.engine_filter.matches(&g.engine) {
                    return None;
                }
                let src = infer_game_source(&g.name, &self.metadata);
                if !self.source_filter.matches(src) {
                    return None;
                }
                let gtags = get_game_tags_slice(&g.name, &self.metadata);
                let is_played = gtags.iter().any(|t| t.eq_ignore_ascii_case(PLAYED_TAG));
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
                        .all(|req| gtags.iter().any(|gt| gt.eq_ignore_ascii_case(req)))
                {
                    return None;
                }
                let (dn, rj, ra) = get_game_full_info(&g.name, &self.metadata);
                let dn_low = dn.to_lowercase();
                if !q.is_empty() {
                    let sid = get_game_steam_id(&g.name, &self.metadata);
                    let matched = dn_low.contains(&q)
                        || g.name.to_lowercase().contains(&q)
                        || rj.to_lowercase().contains(&q)
                        || ra.to_lowercase().contains(&q)
                        || (!sid.is_empty() && sid.contains(&q))
                        || g.engine.to_lowercase().contains(&q)
                        || (!q_tag.is_empty()
                            && gtags.iter().any(|t| t.to_lowercase().contains(q_tag)));
                    if !matched {
                        return None;
                    }
                }
                // Schwartzian transform: precompute sort keys once per game (O(N) instead of O(N log N))
                let last_played = if self.sort_by == GameSortBy::LastPlayed {
                    get_game_last_played(&g.name, &self.metadata).max(g.latest_save_ts)
                } else {
                    0
                };
                let release_date = if self.sort_by == GameSortBy::ReleaseDate {
                    get_game_release_date(&g.name, &self.metadata)
                } else {
                    String::new()
                };
                Some((i, dn_low, g.added_ts, last_played, release_date))
            })
            .collect();

        let sort_by = self.sort_by;
        let asc = self.sort_asc;
        items.sort_by(|a, b| {
            let tie = || {
                a.1.cmp(&b.1)
                    .then_with(|| self.games[a.0].name.cmp(&self.games[b.0].name))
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
                    let ord = a.2.cmp(&b.2);
                    let ord = if asc { ord } else { ord.reverse() };
                    ord.then_with(tie)
                }
                GameSortBy::LastPlayed => match (a.3 == 0, b.3 == 0) {
                    (true, true) => tie(),
                    (true, false) => std::cmp::Ordering::Greater,
                    (false, true) => std::cmp::Ordering::Less,
                    (false, false) => {
                        let ord = a.3.cmp(&b.3);
                        let ord = if asc { ord } else { ord.reverse() };
                        ord.then_with(tie)
                    }
                },
                GameSortBy::ReleaseDate => match (a.4.is_empty(), b.4.is_empty()) {
                    (true, true) => tie(),
                    (true, false) => std::cmp::Ordering::Greater,
                    (false, true) => std::cmp::Ordering::Less,
                    (false, false) => {
                        let ord = a.4.cmp(&b.4);
                        let ord = if asc { ord } else { ord.reverse() };
                        ord.then_with(tie)
                    }
                },
            }
        });
        items.into_iter().map(|x| x.0).collect()
    }

    fn roll_lucky_game(&mut self, exclude_idx: Option<usize>) {
        // Prefer unplayed games in the current filter; fall back to all unplayed games in library
        let mut pool: Vec<usize> = self
            .filtered_game_indices()
            .into_iter()
            .filter(|&i| !self.has_played_tag(&self.games[i].name))
            .collect();
        let mut used_fallback = false;
        if pool.is_empty() {
            pool = (0..self.games.len())
                .filter(|&i| !self.has_played_tag(&self.games[i].name))
                .collect();
            used_fallback = true;
        }

        if pool.is_empty() {
            self.lucky_modal = None;
            self.status_toast =
                format!("🎉 所有遊戲都已標記「{PLAYED_TAG}」，沒有可抽選的未遊玩遊戲！");
            return;
        }

        // Avoid rolling the exact same game twice in a row if >= 2 candidates exist
        if let Some(ex) = exclude_idx {
            if pool.len() > 1 {
                pool.retain(|&i| i != ex);
            }
        }

        self.lucky_nonce = self.lucky_nonce.wrapping_add(1);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        // SplitMix64 mixing step for clean uniform index
        let mut x = nanos ^ self.lucky_nonce.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^= x >> 31;

        let picked = pool[(x as usize) % pool.len()];
        self.lucky_modal = Some(picked);
        let (dn, _) = get_game_display_info(&self.games[picked].name, &self.metadata);
        if used_fallback {
            self.status_toast = format!("🎲 目前篩選無未玩遊戲，已改從全部遊戲庫抽中：{dn}");
        } else {
            self.status_toast = format!("🎲 好手氣抽中：{dn}");
        }
    }

    fn open_cover_modal(&mut self, game_name: String) {
        let (_, rj, ra) = get_game_full_info(&game_name, &self.metadata);
        let sid = get_game_steam_id(&game_name, &self.metadata);
        let code_input = if !rj.is_empty() {
            rj
        } else if !ra.is_empty() {
            ra
        } else {
            sid
        };
        self.cover_modal = Some(CoverModalState {
            game_name,
            code_input,
            url_input: String::new(),
            pending_img: None,
            preview_tex: None,
            status_msg: "支援：剪貼簿圖片、RJ/VJ/RA/Steam AppID 預覽圖、圖片或商店網址、本機圖片"
                .to_string(),
        });
    }

    fn open_meta_modal(&mut self, folder_name: String) {
        let (dn, rj, ra) = get_game_full_info(&folder_name, &self.metadata);
        let steam_id = get_game_steam_id(&folder_name, &self.metadata);
        let release_date = get_game_release_date(&folder_name, &self.metadata);
        let explicit_src = get_game_source_explicit(&folder_name, &self.metadata);
        let source = if explicit_src.is_empty() {
            "自動".to_string()
        } else {
            explicit_src
        };
        self.meta_modal = Some(MetaModalState {
            folder_name,
            display_name: dn,
            rj_code: rj,
            ra_code: ra,
            steam_id,
            release_date,
            source,
            status_msg: String::new(),
        });
    }

    fn open_tag_modal(&mut self, folder_name: String) {
        let (dn, rj, ra) = get_game_full_info(&folder_name, &self.metadata);
        let steam_id = get_game_steam_id(&folder_name, &self.metadata);
        let tags = get_game_tags(&folder_name, &self.metadata);
        self.tag_modal = Some(TagModalState {
            folder_name,
            display_name: dn,
            rj_code: rj,
            ra_code: ra,
            steam_id,
            tags,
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
                BgEvent::CoverPreviewReady { game_name, result } => {
                    if let Some(modal) = self.cover_modal.as_mut() {
                        if modal.game_name == game_name {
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
                BgEvent::QuickCoverApplied { game_name, result } => match result {
                    Ok((dst, msg)) => {
                        self.invalidate_cover(&game_name, dst);
                        self.status_toast = msg.clone();
                        if let Some(m) = self.tag_modal.as_mut() {
                            if m.folder_name == game_name {
                                m.status_msg = msg;
                            }
                        }
                    }
                    Err(err) => {
                        self.status_toast = err.clone();
                        if let Some(m) = self.tag_modal.as_mut() {
                            if m.folder_name == game_name {
                                m.status_msg = err;
                            }
                        }
                    }
                },
                BgEvent::MetaFieldFetched {
                    folder,
                    title,
                    release_date,
                    status,
                } => {
                    if let Some(m) = self.meta_modal.as_mut() {
                        if m.folder_name == folder {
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
                    folder,
                    tags,
                    status,
                } => {
                    if let Some(m) = self.tag_modal.as_mut() {
                        if m.folder_name == folder {
                            if !tags.is_empty() {
                                m.tags.extend(tags);
                                m.tags = normalize_tags(std::mem::take(&mut m.tags));
                            }
                            m.status_msg = status;
                        }
                    }
                }
            }
        }
    }

    fn quick_paste_clipboard_cover(&mut self, ctx: &egui::Context, game_name: &str) {
        let gname = game_name.to_string();
        let tx = self.bg_tx.clone();
        let repaint_ctx = ctx.clone();
        self.status_toast = format!("⏳ 正在讀取剪貼簿並設定「{gname}」封面...");
        thread::spawn(move || {
            let result = match grab_image_from_clipboard() {
                Ok((img, src_desc)) => match set_custom_cover_from_image(&gname, &img) {
                    Ok(path) => Ok((path, format!("✅ 已套用{src_desc}為「{gname}」封面"))),
                    Err(e) => Err(format!("❌ 儲存封面失敗: {e}")),
                },
                Err(e) => Err(format!("⚠ {e}")),
            };
            let _ = tx.send(BgEvent::QuickCoverApplied {
                game_name: gname,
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
        // Upload up to 4 background-decoded cover textures per frame (zero startup stall)
        self.drain_decoded_covers(ctx);
        // Check if background library rescan finished
        self.poll_async_scan();
        // Check if background release-date batch fetch has updates
        self.poll_release_date_batch();
        // Check if background one-click full store fetch finished
        self.poll_full_store_fetch();
        // Drain unified background events (memory scan, modal HTTP fetches, cover downloads)
        self.poll_bg_events(ctx);
        // Periodic live state polling in Detail -> LiveHook tab
        if self.view == AppView::Detail && self.detail_tab == DetailTab::LiveHook {
            if self.last_live_poll.elapsed() >= Duration::from_secs(1) {
                self.last_live_poll = Instant::now();
                if let Some(game) = self.selected_game_idx.and_then(|i| self.games.get(i)) {
                    self.live_state = read_live_state(&game.folder, &game.engine);
                }
            }
            ctx.request_repaint_after(Duration::from_millis(500));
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
                    let lib_tooltip = self
                        .library_roots
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let shown = self.cached_filtered_indices.len();
                    let total = self.games.len();
                    let stats_txt = if shown == total {
                        format!("共 {total} 款｜{} 個資料庫", self.library_roots.len())
                    } else {
                        format!(
                            "顯示 {shown} / {total} 款｜{} 個資料庫",
                            self.library_roots.len()
                        )
                    };

                    let msg = if self.status_toast.is_empty() {
                        "就緒｜左鍵進入修改器，右鍵開啟快捷選單".to_string()
                    } else {
                        self.status_toast.clone()
                    };
                    let msg_col = toast_color(&msg);
                    let avail = (ui.available_width() - 220.0).max(160.0);
                    ui.add_sized(
                        [avail, 18.0],
                        egui::Label::new(RichText::new(&msg).size(12.0).color(msg_col)).truncate(),
                    )
                    .on_hover_text(&msg);

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(stats_txt).size(12.0).color(TEXT_MUTED))
                            .on_hover_text(lib_tooltip);
                    });
                });
            });

        // Main View
        match self.view {
            AppView::Gallery => self.render_gallery_view(ctx),
            AppView::Detail => self.render_detail_view(ctx),
        }

        // Modal Backdrop Scrim (absorbs background clicks & separates modal layer)
        let any_modal_open = self.cover_modal.is_some()
            || self.meta_modal.is_some()
            || self.tag_modal.is_some()
            || self.actor_modal.is_some()
            || self.lucky_modal.is_some()
            || self.library_modal_open
            || self.store_picker_modal.is_some();
        if any_modal_open {
            render_modal_backdrop(ctx);
        }

        // Modals
        self.render_cover_modal(ctx);
        self.render_meta_modal(ctx);
        self.render_tag_modal(ctx);
        self.render_actor_modal(ctx);
        self.render_lucky_modal(ctx);
        self.render_library_modal(ctx);
        self.render_store_picker_modal(ctx);
    }
}

impl CheatGuiApp {
    fn has_active_filters(&self) -> bool {
        !self.search_query.trim().is_empty()
            || self.engine_filter != EngineFilter::All
            || self.source_filter != SourceFilter::All
            || self.played_filter != PlayedFilter::All
            || self.selected_library_filter.is_some()
            || !self.selected_tags.is_empty()
    }

    fn clear_all_filters(&mut self) {
        self.search_query.clear();
        self.engine_filter = EngineFilter::All;
        self.source_filter = SourceFilter::All;
        self.played_filter = PlayedFilter::All;
        self.selected_library_filter = None;
        self.selected_tags.clear();
    }

    fn render_gallery_view(&mut self, ctx: &egui::Context) {
        self.ensure_gallery_cache();
        let shown_cnt = self.cached_filtered_indices.len();
        let total_cnt = self.games.len();
        let filters_active = self.has_active_filters();

        egui::TopBottomPanel::top("gallery_header")
            .frame(
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0, Color32::from_rgb(35, 45, 59)))
                    .inner_margin(Margin::symmetric(16.0, 10.0)),
            )
            .show(ctx, |ui| {
                // Row 1: Title + Responsive Search + Count + Primary Actions
                ui.horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = 28.0;
                    ui.label(
                        RichText::new("⚡ 通用遊戲修改器")
                            .size(19.0)
                            .strong()
                            .color(STEAM_BLUE),
                    );
                    ui.add_space(8.0);
                    let search_w = (ui.available_width() - 470.0).clamp(150.0, 290.0);
                    ui.add_sized(
                        [search_w, 28.0],
                        egui::TextEdit::singleline(&mut self.search_query)
                            .hint_text("🔍 搜尋名稱、RJ/RA、#標籤...")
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
                            "⏳ 掃描中"
                        } else if self.selected_library_filter.is_some() {
                            "🔄 重掃此庫"
                        } else {
                            "🔄 重掃"
                        };
                        if ui
                            .add_enabled(
                                !self.is_scanning,
                                egui::Button::new(rescan_label).min_size(Vec2::new(0.0, 28.0)),
                            )
                            .on_hover_text("重新掃描遊戲庫資料夾")
                            .clicked()
                        {
                            let target = self.selected_library_filter.clone();
                            self.start_async_rescan(ctx, target);
                        }
                        if ui
                            .add(egui::Button::new("📚 資料庫").min_size(Vec2::new(0.0, 28.0)))
                            .on_hover_text("管理多個遊戲資料庫根目錄")
                            .clicked()
                        {
                            self.library_modal_open = true;
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new("➕ 資料夾").color(Color32::WHITE))
                                    .fill(ACCENT_BLUE)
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
                                egui::Button::new(
                                    RichText::new("🎲 好手氣").strong().color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(124, 58, 237))
                                .min_size(Vec2::new(0.0, 28.0)),
                            )
                            .on_hover_text("隨機抽選一款未標記「已遊玩」的遊戲")
                            .clicked()
                        {
                            self.roll_lucky_game(None);
                        }
                    });
                });

                // Row 2: Compact Unified Filter & Sort Bar (uniform 26px height, vertically centered)
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = 26.0;
                    // Engine ComboBox
                    egui::ComboBox::from_id_salt("filter_engine_cb")
                        .selected_text(format!("⚙ {}", self.engine_filter.label()))
                        .width(105.0)
                        .show_ui(ui, |ui| {
                            for f in [
                                EngineFilter::All,
                                EngineFilter::RmmvMz,
                                EngineFilter::Rgss,
                                EngineFilter::Tyrano,
                                EngineFilter::FlashEs3,
                                EngineFilter::Win32Wolf,
                            ] {
                                ui.selectable_value(&mut self.engine_filter, f, f.label());
                            }
                        });

                    // Source ComboBox
                    egui::ComboBox::from_id_salt("filter_source_cb")
                        .selected_text(format!("🌐 {}", self.source_filter.label()))
                        .width(98.0)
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
                            .width(120.0)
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

                    // Progress quick toggle pills
                    for pf in [
                        PlayedFilter::All,
                        PlayedFilter::Unplayed,
                        PlayedFilter::Played,
                    ] {
                        let selected = self.played_filter == pf;
                        let fill = if selected {
                            match pf {
                                PlayedFilter::Played => PLAYED_GOLD,
                                PlayedFilter::Unplayed => Color32::from_rgb(22, 163, 74),
                                PlayedFilter::All => ACCENT_BLUE,
                            }
                        } else {
                            BG_CARD
                        };
                        let btn = egui::Button::new(
                            RichText::new(pf.label()).size(12.0).color(if selected {
                                Color32::WHITE
                            } else {
                                TEXT_MUTED
                            }),
                        )
                        .fill(fill)
                        .min_size(Vec2::new(0.0, 26.0));
                        if ui.add(btn).clicked() {
                            self.played_filter = pf;
                        }
                    }

                    ui.separator();

                    // Sort ComboBox + Direction Toggle
                    let prev_sort = self.sort_by;
                    egui::ComboBox::from_id_salt("sort_by_cb")
                        .selected_text(format!("↕ {}", self.sort_by.label()))
                        .width(116.0)
                        .show_ui(ui, |ui| {
                            for sb in [
                                GameSortBy::DateAdded,
                                GameSortBy::LastPlayed,
                                GameSortBy::Name,
                                GameSortBy::ReleaseDate,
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
                                    .color(STEAM_BLUE),
                            )
                            .fill(BG_CARD)
                            .min_size(Vec2::new(0.0, 26.0)),
                        )
                        .on_hover_text("切換升冪 / 降冪排列方向")
                        .clicked()
                    {
                        self.sort_asc = !self.sort_asc;
                        save_sort_pref(self.sort_by.as_key(), self.sort_asc);
                    }

                    if self.sort_by == GameSortBy::ReleaseDate
                        || self.release_date_progress.is_some()
                    {
                        if let Some((done, total)) = self.release_date_progress {
                            ui.spinner();
                            ui.label(
                                RichText::new(format!("補抓上市日 ({done}/{total})"))
                                    .size(12.0)
                                    .color(STEAM_BLUE),
                            );
                        } else {
                            let missing_cnt = self.cached_missing_release_cnt;
                            if missing_cnt > 0
                                && ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(format!("📅 補抓上市日 ({missing_cnt})"))
                                                .size(12.0)
                                                .color(Color32::WHITE),
                                        )
                                        .fill(ACCENT_BLUE)
                                        .min_size(Vec2::new(0.0, 26.0)),
                                    )
                                    .on_hover_text(
                                        "從 DLsite / 072Project / Steam 背景批次補抓缺少的上市日期",
                                    )
                                    .clicked()
                            {
                                self.start_batch_fetch_release_dates(ctx);
                            }
                        }
                    }

                    if filters_active
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("↺ 重設篩選")
                                        .size(12.0)
                                        .color(Color32::from_rgb(251, 191, 36)),
                                )
                                .fill(Color32::from_rgb(55, 42, 24))
                                .min_size(Vec2::new(0.0, 26.0)),
                            )
                            .on_hover_text("清除搜尋關鍵字、引擎、來源、進度、資料庫與標籤篩選")
                            .clicked()
                    {
                        self.clear_all_filters();
                    }
                });

                // Row 3: Tag filter row (excludes PLAYED_TAG to avoid conflict with Progress filter; height-bounded when expanded)
                let regular_all_tags: Vec<(String, usize)> = self
                    .cached_all_tags
                    .iter()
                    .filter(|(t, _)| !t.eq_ignore_ascii_case(PLAYED_TAG))
                    .cloned()
                    .collect();
                if !regular_all_tags.is_empty() {
                    const COLLAPSED_LIMIT: usize = 10;
                    let mut visible_tags: Vec<(String, usize)> = Vec::new();
                    let mut hidden_count: usize = 0;

                    if self.tags_expanded {
                        visible_tags = regular_all_tags;
                    } else {
                        for (idx_t, (tag, count)) in regular_all_tags.into_iter().enumerate() {
                            let is_selected = self.selected_tags.contains(&tag);
                            let is_popular = idx_t < COLLAPSED_LIMIT && count >= 3;
                            if is_selected || is_popular || (visible_tags.len() < 8 && idx_t < 8) {
                                visible_tags.push((tag, count));
                            } else {
                                hidden_count += 1;
                            }
                        }
                    }

                    ui.add_space(5.0);
                    let render_tag_bar =
                        |ui: &mut egui::Ui,
                         selected_tags: &mut BTreeSet<String>,
                         tags_expanded: &mut bool| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("🏷").size(12.0).color(TEXT_MUTED));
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
                                        .fill(if all_active { ACCENT_BLUE } else { BG_CARD })
                                        .rounding(Rounding::same(11.0)),
                                    )
                                    .clicked()
                                {
                                    selected_tags.clear();
                                }
                                for (tag, count) in &visible_tags {
                                    let active = selected_tags.contains(tag);
                                    let fill_col = if active {
                                        ACCENT_BLUE
                                    } else {
                                        Color32::from_rgb(30, 44, 60)
                                    };
                                    let txt_col = if active {
                                        Color32::WHITE
                                    } else {
                                        Color32::from_rgb(186, 230, 253)
                                    };
                                    let resp = ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(format!("#{tag} ({count})"))
                                                    .size(11.5)
                                                    .color(txt_col),
                                            )
                                            .fill(fill_col)
                                            .rounding(Rounding::same(11.0)),
                                        )
                                        .on_hover_text(
                                            "左鍵：複選／取消篩選\n右鍵：直接跳選為單一標籤",
                                        );
                                    if resp.secondary_clicked() {
                                        selected_tags.clear();
                                        selected_tags.insert(tag.clone());
                                    } else if resp.clicked() {
                                        if active {
                                            selected_tags.remove(tag);
                                        } else {
                                            selected_tags.insert(tag.clone());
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

                    if self.tags_expanded {
                        ScrollArea::vertical()
                            .id_salt("expanded_tags_scroll")
                            .max_height(88.0)
                            .show(ui, |ui| {
                                render_tag_bar(
                                    ui,
                                    &mut self.selected_tags,
                                    &mut self.tags_expanded,
                                );
                            });
                    } else {
                        render_tag_bar(ui, &mut self.selected_tags, &mut self.tags_expanded);
                    }
                }
            });

        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG_DARK).inner_margin(Margin::same(14.0)))
            .show(ctx, |ui| {
                self.ensure_gallery_cache();
                if self.cached_filtered_indices.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.35);
                        if self.is_scanning && self.games.is_empty() {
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

                let mut action_open: Option<usize> = None;
                let mut action_launch: Option<usize> = None;
                let mut action_open_folder: Option<PathBuf> = None;
                let mut action_open_store_game: Option<String> = None;
                let mut action_pick_exe: Option<usize> = None;
                let mut action_remove_extra: Option<PathBuf> = None;
                let mut action_paste_cover: Option<String> = None;
                let mut action_open_cover_modal: Option<String> = None;
                let mut action_open_meta_modal: Option<String> = None;
                let mut action_open_tag_modal: Option<String> = None;
                let mut action_toggle_played: Option<String> = None;
                let mut action_full_fetch: Option<String> = None;

                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, card_h, total_rows, |ui, row_range| {
                        ui.spacing_mut().item_spacing.y = gap;
                        for row_idx in row_range {
                            let start = row_idx * cols;
                            let end = (start + cols).min(self.cached_filtered_indices.len());
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                for pos in start..end {
                                    let idx = self.cached_filtered_indices[pos];
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::new(card_w, card_h),
                                        Sense::click(),
                                    );
                                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                    let tex = {
                                        let g = &self.games[idx];
                                        let gname = g.name.clone();
                                        let cpath = g.cover_path.clone();
                                        self.get_or_load_cover(ctx, &gname, cpath.as_deref())
                                    };
                                    let g = &self.games[idx];
                                    let gname = g.name.as_str();
                                    let is_extra = g.is_extra;
                                    let engine = g.engine.as_str();
                                    let hook_installed = g.hook_installed;
                                    let save_cnt = g.save_files.len();
                                    let (display_name, primary_code) =
                                        get_game_display_info(gname, &self.metadata);
                                    let gtags = get_game_tags_slice(gname, &self.metadata);
                                    let is_played =
                                        gtags.iter().any(|t| t.eq_ignore_ascii_case(PLAYED_TAG));
                                    let hovered = resp.hovered();
                                    let painter = ui.painter_at(rect);

                                    // Background card
                                    painter.rect_filled(rect, Rounding::same(8.0), BG_CARD);

                                    // Cover image with aspect-ratio-preserving center crop (object-fit: cover)
                                    if let Some(t) = &tex {
                                        let uv = aspect_cover_uv(t.size_vec2(), rect.size());
                                        let tint = if is_played {
                                            Color32::from_rgb(185, 192, 204)
                                        } else {
                                            Color32::WHITE
                                        };
                                        painter.image(t.id(), rect, uv, tint);
                                    } else {
                                        let mut job = egui::text::LayoutJob::simple(
                                            display_name.clone(),
                                            egui::FontId::proportional(13.5),
                                            TEXT_MUTED,
                                            card_w - 24.0,
                                        );
                                        job.wrap.max_rows = 2;
                                        let galley = painter.layout_job(job);
                                        let text_pos = egui::pos2(
                                            rect.center().x - galley.size().x * 0.5,
                                            rect.center().y - galley.size().y * 0.5 - 12.0,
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
                                        Color32::from_rgba_unmultiplied(11, 15, 22, 220),
                                    );

                                    // Save count tucked neatly on the right of the bottom scrim
                                    let save_reserved = if save_cnt > 0 {
                                        let stxt = format!("💾 {save_cnt}");
                                        let sgalley = painter.layout_no_wrap(
                                            stxt,
                                            egui::FontId::proportional(11.0),
                                            STEAM_BLUE,
                                        );
                                        let sw = sgalley.size().x;
                                        let spos = egui::pos2(
                                            rect.right() - sw - 10.0,
                                            scrim_rect.center().y - sgalley.size().y * 0.5,
                                        );
                                        painter.galley(spos, sgalley, STEAM_BLUE);
                                        sw + 16.0
                                    } else {
                                        0.0
                                    };

                                    // Title text truncated precisely to available pixel width
                                    let title_max_w = (card_w - 20.0 - save_reserved).max(80.0);
                                    let mut title_job = egui::text::LayoutJob::simple_singleline(
                                        display_name.clone(),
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
                                            scrim_rect.center().y - title_galley.size().y * 0.5,
                                        ),
                                        title_galley,
                                        TEXT_MAIN,
                                    );

                                    // Engine + Hook badge top-right (measured exact pixel width)
                                    let short_eng = match engine {
                                        "TyranoScript" => "Tyrano",
                                        "Clickteam_Win32" => "Win32",
                                        "Flash_SOL" => "Flash",
                                        "Unity_ES3" => "ES3",
                                        other => other,
                                    };
                                    let badge_text = if hook_installed {
                                        format!("{short_eng} • F10")
                                    } else {
                                        short_eng.to_string()
                                    };
                                    let badge_bg = if hook_installed {
                                        Color32::from_rgba_unmultiplied(22, 163, 74, 225)
                                    } else {
                                        Color32::from_rgba_unmultiplied(15, 23, 42, 210)
                                    };
                                    let badge_galley = painter.layout_no_wrap(
                                        badge_text,
                                        egui::FontId::proportional(10.5),
                                        Color32::WHITE,
                                    );
                                    let badge_w = badge_galley.size().x + 12.0;
                                    let badge_rect = egui::Rect::from_min_size(
                                        egui::pos2(rect.right() - badge_w - 8.0, rect.top() + 8.0),
                                        Vec2::new(badge_w, 19.0),
                                    );
                                    painter.rect_filled(badge_rect, Rounding::same(4.0), badge_bg);
                                    painter.galley(
                                        egui::pos2(
                                            badge_rect.center().x - badge_galley.size().x * 0.5,
                                            badge_rect.center().y - badge_galley.size().y * 0.5,
                                        ),
                                        badge_galley,
                                        Color32::WHITE,
                                    );

                                    // Top-left badge: only gold "★ 已遊玩" (zero collision with top-right)
                                    if is_played {
                                        let pgalley = painter.layout_no_wrap(
                                            "★ 已遊玩".to_string(),
                                            egui::FontId::proportional(10.5),
                                            Color32::WHITE,
                                        );
                                        let pw = pgalley.size().x + 12.0;
                                        let prect = egui::Rect::from_min_size(
                                            egui::pos2(rect.left() + 8.0, rect.top() + 8.0),
                                            Vec2::new(pw, 19.0),
                                        );
                                        painter.rect_filled(
                                            prect,
                                            Rounding::same(5.0),
                                            Color32::from_rgba_unmultiplied(217, 119, 6, 240),
                                        );
                                        painter.rect_stroke(
                                            prect,
                                            Rounding::same(5.0),
                                            Stroke::new(1.0, Color32::from_rgb(253, 224, 71)),
                                        );
                                        painter.galley(
                                            egui::pos2(
                                                prect.center().x - pgalley.size().x * 0.5,
                                                prect.center().y - pgalley.size().y * 0.5,
                                            ),
                                            pgalley,
                                            Color32::WHITE,
                                        );
                                    }

                                    // Tag pills above bottom scrim (measured exact pixel width, up to 3)
                                    let regular_tags: Vec<&String> = gtags
                                        .iter()
                                        .filter(|t| !t.eq_ignore_ascii_case(PLAYED_TAG))
                                        .take(3)
                                        .collect();
                                    if !regular_tags.is_empty() {
                                        let mut tx = rect.left() + 8.0;
                                        let ty = rect.bottom() - 62.0;
                                        for tag in regular_tags {
                                            let pill_txt = format!("#{}", truncate_chars(tag, 8));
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
                                                Color32::from_rgba_unmultiplied(15, 23, 42, 215),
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
                                                    prect.center().x - tgalley.size().x * 0.5,
                                                    prect.center().y - tgalley.size().y * 0.5,
                                                ),
                                                tgalley,
                                                Color32::WHITE,
                                            );
                                            tx += pw + 4.0;
                                        }
                                    }

                                    // Hover Steam blue glow border (or warm gold border for played games)
                                    let stroke = if hovered {
                                        Stroke::new(2.5, STEAM_BLUE)
                                    } else if is_played {
                                        Stroke::new(2.0, PLAYED_GOLD)
                                    } else {
                                        Stroke::new(1.0, Color32::from_rgb(48, 60, 77))
                                    };
                                    painter.rect_stroke(rect, Rounding::same(8.0), stroke);

                                    let resp = resp.on_hover_ui(|ui| {
                                        ui.label(
                                            RichText::new(&display_name)
                                                .strong()
                                                .color(Color32::WHITE),
                                        );
                                        if !primary_code.is_empty() {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{primary_code}｜{engine}｜存檔 {save_cnt}"
                                                ))
                                                .size(11.5)
                                                .color(STEAM_BLUE),
                                            );
                                        }
                                        if !gtags.is_empty() {
                                            ui.label(
                                                RichText::new(
                                                    gtags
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
                                            RichText::new("左鍵開啟詳情｜右鍵更多操作")
                                                .size(10.5)
                                                .color(DISABLED_TEXT),
                                        );
                                    });

                                    if resp.clicked() {
                                        action_open = Some(idx);
                                    }
                                    resp.context_menu(|ui| {
                                        let store_urls = get_game_store_urls(gname, &self.metadata);
                                        if ui.button("⚡ 開啟修改器").clicked() {
                                            action_open = Some(idx);
                                            ui.close_menu();
                                        }
                                        if ui.button("🚀 啟動遊戲").clicked() {
                                            action_launch = Some(idx);
                                            ui.close_menu();
                                        }
                                        if ui.button("📂 開啟遊戲資料夾").clicked() {
                                            action_open_folder = Some(g.folder.clone());
                                            ui.close_menu();
                                        }
                                        if store_urls.is_empty() {
                                            ui.add_enabled(
                                                false,
                                                egui::Button::new("🔒 開啟商店頁面 (無編號)"),
                                            );
                                        } else if ui.button("🌐 開啟商店頁面").clicked() {
                                            action_open_store_game = Some(gname.to_string());
                                            ui.close_menu();
                                        }
                                        if ui.button("📂 指定啟動檔 (.exe)...").clicked() {
                                            action_pick_exe = Some(idx);
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        let played_btn = if is_played {
                                            "↩ 取消「已遊玩」標記"
                                        } else {
                                            "✅ 標記為「已遊玩」"
                                        };
                                        if ui.button(played_btn).clicked() {
                                            action_toggle_played = Some(gname.to_string());
                                            ui.close_menu();
                                        }
                                        if ui.button("📋 直接貼上剪貼簿圖片/網址為封面").clicked()
                                        {
                                            action_paste_cover = Some(gname.to_string());
                                            ui.close_menu();
                                        }
                                        if ui.button("🖼 更換封面 (網址/剪貼簿/本機)...").clicked()
                                        {
                                            action_open_cover_modal = Some(gname.to_string());
                                            ui.close_menu();
                                        }
                                        if ui.button("✏ 編輯顯示名稱 / RJ 編號...").clicked()
                                        {
                                            action_open_meta_modal = Some(gname.to_string());
                                            ui.close_menu();
                                        }
                                        if ui.button("🏷 編輯標籤 (Tags)...").clicked() {
                                            action_open_tag_modal = Some(gname.to_string());
                                            ui.close_menu();
                                        }
                                        if store_urls.is_empty() {
                                            ui.add_enabled(
                                                false,
                                                egui::Button::new("🔒 一鍵抓全部 (無編號)"),
                                            );
                                        } else if ui
                                            .button("⚡ 一鍵抓全部 (標題+標籤+封面)")
                                            .on_hover_text(
                                                "優先以 DLsite 為主，缺漏欄位補抓 072 / Steam",
                                            )
                                            .clicked()
                                        {
                                            action_full_fetch = Some(gname.to_string());
                                            ui.close_menu();
                                        }
                                        if is_extra {
                                            ui.separator();
                                            if ui.button("🗑 從清單移除 (不刪檔案)").clicked()
                                            {
                                                action_remove_extra = Some(g.folder.clone());
                                                ui.close_menu();
                                            }
                                        }
                                    });
                                }
                            });
                        }
                    });

                if let Some(idx) = action_open {
                    self.open_game_detail(idx);
                }
                if let Some(idx) = action_launch {
                    self.launch_game_at(idx);
                }
                if let Some(folder) = action_open_folder {
                    self.status_toast = Self::open_game_folder(&folder);
                }
                if let Some(gname) = action_open_store_game {
                    self.trigger_open_store(&gname);
                }
                if let Some(idx) = action_pick_exe {
                    self.pick_exe_for_game(idx);
                }
                if let Some(gname) = action_toggle_played {
                    self.toggle_played_tag(&gname);
                }
                if let Some(gname) = action_full_fetch {
                    let (_, rj, ra) = get_game_full_info(&gname, &self.metadata);
                    let sid = get_game_steam_id(&gname, &self.metadata);
                    self.start_full_store_fetch(ctx, gname, rj, ra, sid);
                }
                if let Some(folder) = action_remove_extra {
                    if remove_extra_game_folder(&folder) {
                        self.start_async_rescan(ctx, None);
                        self.status_toast = format!("🗑 已從清單移除: {}", folder.display());
                    }
                }
                if let Some(gname) = action_paste_cover {
                    self.quick_paste_clipboard_cover(ctx, &gname);
                }
                if let Some(gname) = action_open_cover_modal {
                    self.open_cover_modal(gname);
                }
                if let Some(gname) = action_open_meta_modal {
                    self.open_meta_modal(gname);
                }
                if let Some(gname) = action_open_tag_modal {
                    self.open_tag_modal(gname);
                }
            });
    }

    fn render_detail_view(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.selected_game_idx else {
            self.view = AppView::Gallery;
            return;
        };
        if idx >= self.games.len() {
            self.view = AppView::Gallery;
            return;
        }
        let game = self.games[idx].clone();
        let detail_title = format_detail_title(&game.name, &self.metadata);
        let save_supported = is_save_supported(&game.engine);
        let source_label = infer_game_source(&game.name, &self.metadata);
        let (_, rj_code, ra_code) = get_game_full_info(&game.name, &self.metadata);
        let cur_tags = get_game_tags(&game.name, &self.metadata);
        let is_played = cur_tags.iter().any(|t| t.eq_ignore_ascii_case(PLAYED_TAG));
        let has_exe = game.exe_path.as_ref().is_some_and(|p| p.exists());
        let cover_tex = self.get_or_load_cover(ctx, &game.name, game.cover_path.as_deref());

        // Compact top navigation bar
        egui::TopBottomPanel::top("detail_header")
            .frame(
                Frame::none()
                    .fill(BG_PANEL)
                    .inner_margin(Margin::symmetric(16.0, 10.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("← 返回遊戲庫封面牆").size(13.5))
                                .fill(BG_CARD)
                                .min_size(Vec2::new(144.0, 32.0)),
                        )
                        .clicked()
                    {
                        self.view = AppView::Gallery;
                    }
                    ui.add_space(10.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(&detail_title)
                                .size(16.5)
                                .strong()
                                .color(TEXT_MAIN),
                        )
                        .wrap(),
                    );
                });
            });

        // Persistent Left Sidebar: responsive width, rounded cover, aligned 2-col actions & info
        let sidebar_w = if ctx.screen_rect().width() < 1100.0 {
            282.0
        } else {
            312.0
        };
        egui::SidePanel::left("detail_left_sidebar")
            .resizable(false)
            .exact_width(sidebar_w)
            .frame(
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0, Color32::from_rgb(35, 45, 59)))
                    .inner_margin(Margin::same(14.0)),
            )
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .id_salt("detail_left_scroll")
                    .show(ui, |ui| {
                        let inner_w = ui.available_width();
                        let cover_size = Vec2::new(inner_w, inner_w * (10.0 / 16.0));
                        if let Some(t) = &cover_tex {
                            let uv = aspect_cover_uv(t.size_vec2(), cover_size);
                            ui.add(
                                egui::Image::new((t.id(), cover_size))
                                    .uv(uv)
                                    .rounding(Rounding::same(6.0)),
                            );
                        } else {
                            let (rect, _) = ui.allocate_exact_size(cover_size, Sense::hover());
                            ui.painter().rect_filled(rect, Rounding::same(6.0), BG_CARD);
                            let placeholder = if game.cover_path.is_some() {
                                "⏳ 載入封面中..."
                            } else {
                                "尚無封面圖片"
                            };
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                placeholder,
                                egui::FontId::proportional(13.0),
                                TEXT_MUTED,
                            );
                        }

                        ui.add_space(10.0);
                        // Primary big launch button (uses available_width so scrollbar never clips it)
                        let (launch_txt, launch_fill) = if has_exe {
                            ("🚀 啟動遊戲", Color32::from_rgb(22, 163, 74))
                        } else {
                            ("⚠ 指定啟動檔並啟動", Color32::from_rgb(180, 83, 9))
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(launch_txt)
                                        .size(15.5)
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(launch_fill)
                                .rounding(Rounding::same(6.0))
                                .min_size(Vec2::new(inner_w, 38.0)),
                            )
                            .clicked()
                        {
                            self.launch_game_at(idx);
                        }

                        ui.add_space(8.0);
                        let half_w = ((inner_w - 8.0) * 0.5).max(100.0);
                        let store_urls = get_game_store_urls(&game.name, &self.metadata);
                        egui::Grid::new("detail_actions_grid")
                            .num_columns(2)
                            .spacing(Vec2::new(8.0, 6.0))
                            .show(ui, |ui| {
                                if ui
                                    .add_sized([half_w, 28.0], egui::Button::new("📂 開啟資料夾"))
                                    .clicked()
                                {
                                    self.status_toast = Self::open_game_folder(&game.folder);
                                }
                                if ui
                                    .add_sized([half_w, 28.0], egui::Button::new("📂 指定啟動檔"))
                                    .clicked()
                                {
                                    self.pick_exe_for_game(idx);
                                }
                                ui.end_row();

                                if ui
                                    .add_sized([half_w, 28.0], egui::Button::new("🖼 更換封面"))
                                    .clicked()
                                {
                                    self.open_cover_modal(game.name.clone());
                                }
                                if ui
                                    .add_sized([half_w, 28.0], egui::Button::new("✏ 編輯資訊"))
                                    .clicked()
                                {
                                    self.open_meta_modal(game.name.clone());
                                }
                                ui.end_row();

                                if store_urls.is_empty() {
                                    ui.add_enabled(
                                        false,
                                        egui::Button::new("🔒 無商店頁面")
                                            .min_size(Vec2::new(half_w, 28.0)),
                                    );
                                    ui.add_enabled(
                                        false,
                                        egui::Button::new("🔒 無編號")
                                            .min_size(Vec2::new(half_w, 28.0)),
                                    );
                                } else {
                                    if ui
                                        .add_sized([half_w, 28.0], egui::Button::new("🌐 商店頁面"))
                                        .clicked()
                                    {
                                        self.trigger_open_store(&game.name);
                                    }
                                    let fetch_btn = egui::Button::new(
                                        RichText::new(if self.is_full_fetching {
                                            "⏳ 抓取中..."
                                        } else {
                                            "⚡ 一鍵抓全部"
                                        })
                                        .color(Color32::WHITE),
                                    )
                                    .fill(ACCENT_BLUE)
                                    .min_size(Vec2::new(half_w, 28.0));
                                    if ui
                                        .add_enabled(!self.is_full_fetching, fetch_btn)
                                        .on_hover_text(
                                            "一鍵抓取封面、標籤、標題與上市日（DLsite 優先）",
                                        )
                                        .clicked()
                                    {
                                        let (_, rj, ra) =
                                            get_game_full_info(&game.name, &self.metadata);
                                        let sid = get_game_steam_id(&game.name, &self.metadata);
                                        self.start_full_store_fetch(
                                            ctx,
                                            game.name.clone(),
                                            rj,
                                            ra,
                                            sid,
                                        );
                                    }
                                }
                                ui.end_row();
                            });

                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // Game Info Section
                        ui.label(
                            RichText::new("📋 遊戲資訊")
                                .size(13.5)
                                .strong()
                                .color(STEAM_BLUE),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("來源：{source_label}"))
                                .size(12.5)
                                .color(Color32::from_rgb(196, 181, 253)),
                        );
                        ui.label(
                            RichText::new(format!("引擎：{}", game.engine_label))
                                .size(12.5)
                                .color(TEXT_MAIN),
                        );
                        if !rj_code.is_empty() {
                            ui.label(
                                RichText::new(format!("DLsite：{rj_code}"))
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                        if !ra_code.is_empty() {
                            ui.label(
                                RichText::new(format!("072Project：{ra_code}"))
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                        let steam_id = get_game_steam_id(&game.name, &self.metadata);
                        if !steam_id.is_empty() {
                            ui.label(
                                RichText::new(format!("Steam：{steam_id}"))
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                        let release_date = get_game_release_date(&game.name, &self.metadata);
                        if !release_date.is_empty() {
                            ui.label(
                                RichText::new(format!("📅 上市：{release_date}"))
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                        let hook_summary = if game.hook_installed {
                            "🟢 遊戲內外掛：已安裝 (F10)"
                        } else if game.hook_supported {
                            "⚪ 遊戲內外掛：支援 (未安裝)"
                        } else {
                            "🔒 遊戲內外掛：不支援"
                        };
                        ui.label(RichText::new(hook_summary).size(12.0).color(
                            if game.hook_supported {
                                TEXT_MAIN
                            } else {
                                DISABLED_TEXT
                            },
                        ));
                        let save_summary = if !save_supported {
                            "🔒 存檔修改：不支援（請用記憶體掃描）".to_string()
                        } else {
                            format!("💾 偵測存檔：{} 個", game.save_files.len())
                        };
                        ui.label(
                            RichText::new(save_summary)
                                .size(12.0)
                                .color(if save_supported {
                                    TEXT_MAIN
                                } else {
                                    DISABLED_TEXT
                                }),
                        );

                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&game.notes).size(11.5).color(TEXT_MUTED),
                            )
                            .wrap(),
                        );

                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // Played Status + Tags Section
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("🏷 標籤 (Tags)")
                                    .size(13.5)
                                    .strong()
                                    .color(STEAM_BLUE),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button("+ 編輯 / 捕捉").clicked() {
                                    self.open_tag_modal(game.name.clone());
                                }
                            });
                        });
                        ui.add_space(6.0);

                        // Prominent unique Played toggle button
                        let (played_label, played_fill) = if is_played {
                            ("★ 已遊玩（點擊取消標記）", PLAYED_GOLD)
                        } else {
                            ("☆ 標記為「已遊玩」", BG_CARD)
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(played_label).size(12.5).strong().color(
                                        if is_played {
                                            Color32::WHITE
                                        } else {
                                            PLAYED_GOLD
                                        },
                                    ),
                                )
                                .fill(played_fill)
                                .rounding(Rounding::same(6.0))
                                .min_size(Vec2::new(288.0, 28.0)),
                            )
                            .clicked()
                        {
                            self.toggle_played_tag(&game.name);
                        }

                        ui.add_space(6.0);
                        let mut remove_tag: Option<String> = None;
                        ui.horizontal_wrapped(|ui| {
                            let regular: Vec<&String> = cur_tags
                                .iter()
                                .filter(|t| !t.eq_ignore_ascii_case(PLAYED_TAG))
                                .collect();
                            if regular.is_empty() {
                                ui.label(
                                    RichText::new("（尚無其他標籤）")
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                );
                            } else {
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
                            }
                        });
                        if let Some(rm) = remove_tag {
                            let next: Vec<String> = cur_tags
                                .into_iter()
                                .filter(|t| !t.eq_ignore_ascii_case(&rm))
                                .collect();
                            if set_game_tags(&mut self.metadata, &game.name, next).is_ok() {
                                self.bump_data_version();
                                self.status_toast = format!("已移除標籤 #{rm}");
                            }
                        }
                    });
            });

        // Right Area: Mode Tabs + Game Data Control Workspace
        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG_DARK).inner_margin(Margin::same(16.0)))
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let tabs = [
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
                    for (tab, label, supported) in tabs {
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
                        let resp = ui.add(
                            egui::Button::new(RichText::new(label).size(13.5).color(text_col))
                                .fill(fill)
                                .min_size(Vec2::new(0.0, 32.0)),
                        );
                        if resp.clicked() {
                            self.detail_tab = tab;
                        }
                    }
                });
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);

                match self.detail_tab {
                    DetailTab::LiveHook => self.render_live_hook_tab(ui, idx, &game),
                    DetailTab::SaveEditor => self.render_save_editor_tab(ui, &game),
                    DetailTab::MemoryScanner => {
                        if self.processes.is_empty() {
                            self.processes = list_running_processes(false);
                        }
                        self.render_memory_scanner_tab(ui);
                    }
                }
            });
    }

    fn render_live_hook_tab(&mut self, ui: &mut egui::Ui, game_idx: usize, game: &GameEntry) {
        let supported = game.hook_supported;

        ScrollArea::vertical().show(ui, |ui| {
            Frame::none()
                .fill(if supported { BG_PANEL } else { DISABLED_BG })
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::same(16.0))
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
                                            self.games[game_idx].hook_installed =
                                                is_live_hook_installed(&game.folder);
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
                                        self.games[game_idx].hook_installed =
                                            is_live_hook_installed(&game.folder);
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
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::same(16.0))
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
                        ui.horizontal(|ui| {
                            ui.label("設定金錢：");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.live_gold_input)
                                    .desired_width(120.0),
                            );
                            if ui.button("💰 立即套用金錢").clicked() {
                                let val = self.live_gold_input.trim().parse::<i64>().unwrap_or(9_999_999);
                                let _ = send_live_command(
                                    &game.folder,
                                    &game.engine,
                                    &json!({"action": "set_gold", "value": val}),
                                );
                                self.status_toast = format!("已送出設定金錢 = {val} 指令");
                            }
                            if ui.button("🎒 全道具 x99").clicked() {
                                let _ = send_live_command(
                                    &game.folder,
                                    &game.engine,
                                    &json!({"action": "all_items", "value": 99}),
                                );
                                self.status_toast = "已送出全道具 x99 指令".to_string();
                            }
                        });

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label("⭐ 經驗值倍率：");
                            for m in [1, 2, 5, 10, 50] {
                                if ui.button(format!("{m}x")).clicked() {
                                    let _ = send_live_command(
                                        &game.folder,
                                        &game.engine,
                                        &json!({"action": "set_exp_mult", "value": m}),
                                    );
                                    self.status_toast = format!("已送出經驗倍率 = {m}x");
                                }
                            }
                        });

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label("🪙 金錢倍率：");
                            for m in [1, 2, 5, 10, 50] {
                                if ui.button(format!("{m}x")).clicked() {
                                    let _ = send_live_command(
                                        &game.folder,
                                        &game.engine,
                                        &json!({"action": "set_gold_mult", "value": m}),
                                    );
                                    self.status_toast = format!("已送出金錢倍率 = {m}x");
                                }
                            }
                        });

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .checkbox(&mut self.live_god_mode, "🛡 無敵模式 (God Mode)")
                                .changed()
                            {
                                let _ = send_live_command(
                                    &game.folder,
                                    &game.engine,
                                    &json!({"action": "god_mode", "value": self.live_god_mode}),
                                );
                                self.status_toast = format!(
                                    "已切換無敵模式: {}",
                                    if self.live_god_mode { "開" } else { "關" }
                                );
                            }
                            if ui
                                .checkbox(&mut self.live_no_clip, "👻 穿牆模式 (No-Clip)")
                                .changed()
                            {
                                let _ = send_live_command(
                                    &game.folder,
                                    &game.engine,
                                    &json!({"action": "no_clip", "value": self.live_no_clip}),
                                );
                                self.status_toast = format!(
                                    "已切換穿牆模式: {}",
                                    if self.live_no_clip { "開" } else { "關" }
                                );
                            }
                        });
                    });
                });
        });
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
                            "目前引擎為「{}」，請切換至「🧠 3. 即時記憶體掃描與鎖定器」於遊戲執行中修改數值。",
                            game.engine_label
                        ))
                        .color(DISABLED_TEXT),
                    );
                });
            return;
        }
        // Top save selector bar
        ui.horizontal_wrapped(|ui| {
            ui.label("存檔選擇：");
            let current_label = game
                .save_files
                .get(self.selected_save_idx)
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("(無偵測到存檔)");

            let mut newly_selected: Option<usize> = None;
            egui::ComboBox::from_id_salt("save_file_combo")
                .selected_text(current_label)
                .width(240.0)
                .show_ui(ui, |ui| {
                    for (i, p) in game.save_files.iter().enumerate() {
                        let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("save");
                        if ui
                            .selectable_value(&mut self.selected_save_idx, i, fname)
                            .clicked()
                        {
                            newly_selected = Some(i);
                        }
                    }
                });

            if let Some(i) = newly_selected {
                if let Some(p) = game.save_files.get(i) {
                    self.load_save_file(
                        p,
                        &game.engine,
                        game.data_dir.as_deref(),
                        &game.folder,
                        &game.name,
                    );
                }
            }

            if ui.button("📂 手動開啟存檔").clicked() {
                let mut dlg = rfd::FileDialog::new().set_title("選擇存檔檔案");
                if let Some(dir) = &game.save_dir {
                    if dir.exists() {
                        dlg = dlg.set_directory(dir);
                    }
                }
                if let Some(path) = dlg.pick_file() {
                    self.load_save_file(
                        &path,
                        &game.engine,
                        game.data_dir.as_deref(),
                        &game.folder,
                        &game.name,
                    );
                }
            }

            if game.engine == "TyranoScript" && ui.button("✨ 生成 Tyrano 全 CG 檔").clicked()
            {
                match unlock_tyrano_system_cg(&game.folder) {
                    Ok((p, cnt)) => {
                        self.status_toast =
                            format!("✅ 已解鎖 {cnt} 個 Tyrano 系統變數並寫入 {}", p.display());
                    }
                    Err(e) => self.status_toast = format!("❌ 失敗: {e}"),
                }
            }

            if self.save_editor.is_some() {
                let (save_lbl, save_fill) = if self.save_dirty {
                    ("💾 寫入存檔 ● 未儲存", Color32::from_rgb(217, 119, 6))
                } else {
                    ("💾 寫入存檔 (自動備份)", Color32::from_rgb(22, 163, 74))
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(save_lbl).color(Color32::WHITE))
                            .fill(save_fill),
                    )
                    .clicked()
                {
                    let res = match self.save_editor.as_ref() {
                        Some(ActiveSaveEditor::RmmvMz(e)) => e.save(),
                        Some(ActiveSaveEditor::Rgss(e)) => e.save(),
                        Some(ActiveSaveEditor::Tyrano(e)) => e.save(),
                        Some(ActiveSaveEditor::Sol(e)) => e.save(),
                        Some(ActiveSaveEditor::Es3(e)) => e.save(),
                        None => return,
                    };
                    match res {
                        Ok(p) => {
                            self.save_dirty = false;
                            self.status_toast = format!("✅ 已備份並儲存: {}", p.display());
                        }
                        Err(e) => self.status_toast = format!("❌ 儲存失敗: {e}"),
                    }
                }

                if ui.button("♻ 還原原始備份").clicked() {
                    let save_path = match self.save_editor.as_ref() {
                        Some(ActiveSaveEditor::RmmvMz(e)) => e.save_path.clone(),
                        Some(ActiveSaveEditor::Rgss(e)) => e.save_path.clone(),
                        Some(ActiveSaveEditor::Tyrano(e)) => e.save_path.clone(),
                        Some(ActiveSaveEditor::Sol(e)) => e.sol_path.clone(),
                        Some(ActiveSaveEditor::Es3(e)) => e.save_path.clone(),
                        None => return,
                    };
                    if restore_original_backup(&save_path) {
                        self.load_save_file(
                            &save_path,
                            &game.engine,
                            game.data_dir.as_deref(),
                            &game.folder,
                            &game.name,
                        );
                        self.status_toast = "♻ 已還原至首次修改前的原始存檔！".to_string();
                    } else {
                        self.status_toast = "⚠ 找不到此存檔的原始備份".to_string();
                    }
                }
            }
        });

        ui.separator();

        if self.save_editor.is_none() {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new("請選擇存檔檔案或點擊「📂 手動開啟存檔」")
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
                self.save_dirty = true;
                self.status_toast = "已設定金錢 = 9,999,999 (記得點擊「寫入存檔」)".to_string();
            }
            if ui.button("💪 全員 Lv99 滿屬性").clicked() {
                let n = match self.save_editor.as_mut() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.max_all_actors(99, 500),
                    Some(ActiveSaveEditor::Rgss(e)) => e.max_all_actors(99, 500),
                    _ => 0,
                };
                if n > 0 {
                    self.save_dirty = true;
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
                    self.save_dirty = true;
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
                    self.save_dirty = true;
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
                            self.save_dirty = true;
                            self.status_toast = format!("已更新金錢為 {v}");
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
                ui.horizontal(|ui| {
                    ui.label("🔍 搜尋變數：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.save_var_search).desired_width(240.0),
                    );
                    if let Some(vid) = self.edit_var_id {
                        ui.separator();
                        ui.label(format!("編輯 #{vid}:"));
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
                            self.save_dirty = true;
                            self.status_toast =
                                format!("已修改變數 #{vid} = {}", self.edit_var_val);
                        }
                    }
                });
                ui.add_space(6.0);

                let vars = match self.save_editor.as_ref() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.get_variables(),
                    Some(ActiveSaveEditor::Rgss(e)) => e.get_variables(),
                    _ => Vec::new(),
                };
                let q = self.save_var_search.trim().to_lowercase();
                let filtered: Vec<_> = vars
                    .into_iter()
                    .filter(|v| {
                        q.is_empty()
                            || v.name.to_lowercase().contains(&q)
                            || v.id.to_string().contains(&q)
                    })
                    .take(500)
                    .collect();

                ScrollArea::vertical().show(ui, |ui| {
                    egui::Grid::new("vars_grid")
                        .striped(true)
                        .min_col_width(60.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new("ID").strong().color(STEAM_BLUE));
                            ui.label(RichText::new("名稱").strong().color(STEAM_BLUE));
                            ui.label(RichText::new("數值").strong().color(STEAM_BLUE));
                            ui.label(RichText::new("操作").strong().color(STEAM_BLUE));
                            ui.end_row();

                            for v in filtered {
                                ui.label(v.id.to_string());
                                ui.label(&v.name);
                                ui.label(&v.value);
                                if ui.button("編輯").clicked() {
                                    self.edit_var_id = Some(v.id);
                                    self.edit_var_val = v.value;
                                }
                                ui.end_row();
                            }
                        });
                });
            }
            SaveSubTab::Switches => {
                ui.horizontal(|ui| {
                    ui.label("🔍 搜尋開關：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.save_sw_search).desired_width(240.0),
                    );
                });
                ui.add_space(6.0);

                let switches = match self.save_editor.as_ref() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.get_switches(),
                    Some(ActiveSaveEditor::Rgss(e)) => e.get_switches(),
                    _ => Vec::new(),
                };
                let q = self.save_sw_search.trim().to_lowercase();
                let filtered: Vec<_> = switches
                    .into_iter()
                    .filter(|s| {
                        q.is_empty()
                            || s.name.to_lowercase().contains(&q)
                            || s.id.to_string().contains(&q)
                    })
                    .take(500)
                    .collect();

                let mut toggle_cmd: Option<(usize, bool)> = None;
                ScrollArea::vertical().show(ui, |ui| {
                    egui::Grid::new("sw_grid")
                        .striped(true)
                        .min_col_width(60.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new("ID").strong().color(STEAM_BLUE));
                            ui.label(RichText::new("開關名稱").strong().color(STEAM_BLUE));
                            ui.label(RichText::new("狀態").strong().color(STEAM_BLUE));
                            ui.end_row();

                            for s in filtered {
                                ui.label(s.id.to_string());
                                ui.label(&s.name);
                                let mut val = s.value;
                                let lbl = if val { "ON" } else { "OFF" };
                                if ui.checkbox(&mut val, lbl).changed() {
                                    toggle_cmd = Some((s.id, val));
                                }
                                ui.end_row();
                            }
                        });
                });

                if let Some((sid, val)) = toggle_cmd {
                    match self.save_editor.as_mut() {
                        Some(ActiveSaveEditor::RmmvMz(e)) => e.set_switch(sid, val),
                        Some(ActiveSaveEditor::Rgss(e)) => e.set_switch(sid, val),
                        _ => {}
                    }
                    self.save_dirty = true;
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
                                self.save_dirty = true;
                                self.status_toast = format!("已設定道具 #{iid} 數量 = {cnt}");
                            }
                        }
                    }
                });
                ui.add_space(6.0);

                let items = match self.save_editor.as_ref() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.get_inventory(&self.save_inv_category),
                    Some(ActiveSaveEditor::Rgss(e)) => e.get_inventory(&self.save_inv_category),
                    _ => Vec::new(),
                };
                let q = self.save_inv_search.trim().to_lowercase();
                let filtered: Vec<_> = items
                    .into_iter()
                    .filter(|it| {
                        q.is_empty()
                            || it.name.to_lowercase().contains(&q)
                            || it.id.to_string().contains(&q)
                    })
                    .take(500)
                    .collect();

                ScrollArea::vertical().show(ui, |ui| {
                    egui::Grid::new("inv_grid")
                        .striped(true)
                        .min_col_width(50.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new("ID").strong().color(STEAM_BLUE));
                            ui.label(RichText::new("名稱").strong().color(STEAM_BLUE));
                            ui.label(RichText::new("持有數").strong().color(STEAM_BLUE));
                            ui.label(RichText::new("說明").strong().color(STEAM_BLUE));
                            ui.label(RichText::new("操作").strong().color(STEAM_BLUE));
                            ui.end_row();

                            for it in filtered {
                                ui.label(it.id.to_string());
                                ui.label(&it.name);
                                ui.label(it.count.to_string());
                                ui.label(truncate_chars(&it.description, 36));
                                if ui.button("修改").clicked() {
                                    self.edit_item_id = Some(it.id);
                                    self.edit_item_count = it.count.to_string();
                                }
                                ui.end_row();
                            }
                        });
                });
            }
        }
    }

    fn render_kv_save_editor(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            match self.save_editor.as_mut() {
                Some(ActiveSaveEditor::Sol(e))
                    if ui
                        .button("✨ LostLife 一鍵全解鎖 (滿好感/全服裝/全體位)")
                        .clicked() =>
                {
                    let n = e.unlock_all_lostlife();
                    if n > 0 {
                        self.save_dirty = true;
                    }
                    self.status_toast = format!("✅ 已解鎖 {n} 項 LostLife 欄位 (記得寫入存檔)");
                }
                Some(ActiveSaveEditor::Tyrano(e))
                    if ui.button("✨ 一鍵滿金錢 / 好感 / 等級").clicked() =>
                {
                    let n = e.apply_max_cheats();
                    if n > 0 {
                        self.save_dirty = true;
                    }
                    self.status_toast = format!("✅ 已套用 {n} 項 Tyrano 預設強化");
                }
                Some(ActiveSaveEditor::Es3(e))
                    if ui.button("✨ 一鍵解鎖全部 CG / 旗標").clicked() =>
                {
                    let n = e.unlock_all_flags();
                    if n > 0 {
                        self.save_dirty = true;
                    }
                    self.status_toast = format!("✅ 已解鎖 {n} 個 EasySave3 旗標");
                }
                _ => {}
            }

            if let Some(key) = self.edit_kv_key.clone() {
                ui.separator();
                ui.label(format!("編輯 [{key}]:"));
                ui.add(egui::TextEdit::singleline(&mut self.edit_kv_val).desired_width(140.0));
                if ui.button("套用").clicked() {
                    match self.save_editor.as_mut() {
                        Some(ActiveSaveEditor::Sol(e)) => e.set_scalar(&key, &self.edit_kv_val),
                        Some(ActiveSaveEditor::Tyrano(e)) => e.set_entry(&key, &self.edit_kv_val),
                        Some(ActiveSaveEditor::Es3(e)) => e.set_entry(&key, &self.edit_kv_val),
                        _ => {}
                    }
                    self.save_dirty = true;
                    self.status_toast =
                        format!("✅ 已更新 {key} = {}（記得按寫入存檔）", self.edit_kv_val);
                }
            }
        });

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("🔍 搜尋欄位：");
            ui.add(
                egui::TextEdit::singleline(&mut self.save_kv_search)
                    .hint_text("輸入鍵名或數值關鍵字...")
                    .desired_width(220.0),
            );
            if !self.save_kv_search.is_empty() && ui.small_button("✕").clicked() {
                self.save_kv_search.clear();
            }
        });

        ui.add_space(4.0);
        let kv_q = self.save_kv_search.trim().to_lowercase();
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
            _ => Vec::new(),
        };

        ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("kv_grid")
                .striped(true)
                .min_col_width(120.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("欄位名稱").strong().color(STEAM_BLUE));
                    ui.label(RichText::new("目前數值").strong().color(STEAM_BLUE));
                    ui.label(RichText::new("操作").strong().color(STEAM_BLUE));
                    ui.end_row();

                    for (k, display_v, raw_v, editable) in entries {
                        ui.label(&k);
                        ui.label(truncate_chars(&display_v, 60));
                        if editable {
                            if ui.button("編輯").clicked() {
                                self.edit_kv_key = Some(k);
                                self.edit_kv_val = raw_v;
                            }
                        } else {
                            ui.add_enabled(false, egui::Button::new("🔒 結構唯讀"))
                                .on_disabled_hover_text(
                                    "陣列或物件結構不支援純字串覆寫，以避免損毀存檔",
                                );
                        }
                        ui.end_row();
                    }
                });
        });
    }

    fn render_memory_scanner_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("目標進程：");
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
                .width(280.0)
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
                .add_enabled(!self.mem_scanning, egui::Button::new("🔄 重整進程"))
                .clicked()
            {
                self.processes = list_running_processes(false);
                self.selected_proc_idx = 0;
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
                    self.mem_scanner = Some(MemoryScanner::new(p.pid, self.mem_val_type));
                    self.mem_status = format!("✅ 已附加至 {} (PID: {})", p.name, p.pid);
                }
            }
            if self.mem_scanning {
                ui.spinner();
            }
        });

        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("數值型別：");
            egui::ComboBox::from_id_salt("val_type_combo")
                .selected_text(self.mem_val_type.label())
                .width(170.0)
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

            ui.label("搜尋數值：");
            ui.add(egui::TextEdit::singleline(&mut self.mem_scan_input).desired_width(110.0));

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
                if let (Some(sc), Ok(val)) = (
                    self.mem_scanner.as_ref(),
                    self.mem_scan_input.trim().parse::<f64>(),
                ) {
                    if !val.is_finite() {
                        self.mem_status = "⚠ 請輸入有限數字".to_string();
                    } else {
                        match sc.clone_handle() {
                            Ok(hproc) => {
                                let pid = sc.pid;
                                let vtype = self.mem_val_type;
                                let tx = self.bg_tx.clone();
                                let repaint_ctx = ui.ctx().clone();
                                self.mem_scanning = true;
                                self.mem_status = "⏳ 背景掃描記憶體中...".to_string();
                                thread::spawn(move || {
                                    let found = MemoryScanner::run_first_scan_on_handle(
                                        &hproc, val, vtype, true, 50_000,
                                    );
                                    let n = found.len();
                                    let _ = tx.send(BgEvent::MemScanDone {
                                        pid,
                                        vtype,
                                        candidates: found,
                                        status: format!("首次掃描完成：找到 {n} 個位址"),
                                    });
                                    repaint_ctx.request_repaint();
                                });
                            }
                            Err(e) => self.mem_status = format!("❌ 掃描失敗: {e}"),
                        }
                    }
                } else {
                    self.mem_status = "⚠ 請先附加進程並輸入有效數字".to_string();
                }
            }
            if ui
                .add_enabled(has_cands, egui::Button::new("🔎 精確篩選"))
                .clicked()
            {
                if let (Some(sc), Ok(val)) = (
                    self.mem_scanner.as_ref(),
                    self.mem_scan_input.trim().parse::<f64>(),
                ) {
                    if !val.is_finite() {
                        self.mem_status = "⚠ 請輸入有限數字".to_string();
                    } else {
                        match sc.clone_handle() {
                            Ok(hproc) => {
                                let pid = sc.pid;
                                let vtype = sc.value_type;
                                let prev = sc.candidates.clone();
                                let tx = self.bg_tx.clone();
                                let repaint_ctx = ui.ctx().clone();
                                self.mem_scanning = true;
                                self.mem_status = "⏳ 背景精確篩選中...".to_string();
                                thread::spawn(move || {
                                    let kept = MemoryScanner::run_next_scan_on_handle(
                                        &hproc,
                                        prev,
                                        vtype,
                                        Some(val),
                                        ScanComparison::Exact,
                                    );
                                    let n = kept.len();
                                    let _ = tx.send(BgEvent::MemScanDone {
                                        pid,
                                        vtype,
                                        candidates: kept,
                                        status: format!("篩選完成：剩餘 {n} 個位址"),
                                    });
                                    repaint_ctx.request_repaint();
                                });
                            }
                            Err(e) => self.mem_status = format!("❌ 篩選失敗: {e}"),
                        }
                    }
                }
            }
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
                    if let Some(sc) = self.mem_scanner.as_ref() {
                        match sc.clone_handle() {
                            Ok(hproc) => {
                                let pid = sc.pid;
                                let vtype = sc.value_type;
                                let prev = sc.candidates.clone();
                                let tx = self.bg_tx.clone();
                                let repaint_ctx = ui.ctx().clone();
                                self.mem_scanning = true;
                                self.mem_status = "⏳ 背景條件篩選中...".to_string();
                                thread::spawn(move || {
                                    let kept = MemoryScanner::run_next_scan_on_handle(
                                        &hproc, prev, vtype, None, cmp,
                                    );
                                    let n = kept.len();
                                    let _ = tx.send(BgEvent::MemScanDone {
                                        pid,
                                        vtype,
                                        candidates: kept,
                                        status: format!("篩選完成：剩餘 {n} 個位址"),
                                    });
                                    repaint_ctx.request_repaint();
                                });
                            }
                            Err(e) => self.mem_status = format!("❌ 失敗: {e}"),
                        }
                    }
                }
            }
        });

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("寫入 / 鎖定數值：");
            ui.add(egui::TextEdit::singleline(&mut self.mem_write_input).desired_width(110.0));
            ui.label("備註：");
            ui.add(egui::TextEdit::singleline(&mut self.mem_freeze_label).desired_width(120.0));
        });
        ui.label(
            RichText::new(&self.mem_status)
                .size(12.5)
                .color(toast_color(&self.mem_status)),
        );
        ui.separator();

        let mut write_addr: Option<usize> = None;
        let mut freeze_addr: Option<usize> = None;
        let mut unfreeze_addr: Option<usize> = None;

        let total_cands = self
            .mem_scanner
            .as_ref()
            .map(|s| s.candidates.len())
            .unwrap_or(0);
        ui.columns(2, |cols| {
            cols[0].label(
                RichText::new(format!("📋 掃描結果（共 {total_cands} 筆，顯示前 200 筆）"))
                    .strong(),
            );
            ScrollArea::vertical()
                .id_salt("mem_res_scroll")
                .show(&mut cols[0], |ui| {
                    if let Some(sc) = self.mem_scanner.as_ref() {
                        egui::Grid::new("mem_cand_grid")
                            .striped(true)
                            .show(ui, |ui| {
                                ui.label(RichText::new("位址").strong().color(STEAM_BLUE));
                                ui.label(RichText::new("目前數值").strong().color(STEAM_BLUE));
                                ui.label(RichText::new("操作").strong().color(STEAM_BLUE));
                                ui.end_row();
                                for c in sc.candidates.iter().take(200) {
                                    ui.monospace(format!("0x{:012X}", c.address));
                                    ui.label(format!("{}", c.current_value));
                                    ui.horizontal(|ui| {
                                        if ui.button("✏ 寫入").clicked() {
                                            write_addr = Some(c.address);
                                        }
                                        if ui.button("❄ 鎖定").clicked() {
                                            freeze_addr = Some(c.address);
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                    }
                });

            cols[1].label(RichText::new("❄ 已鎖定數值清單 (每 100ms 強制維持)").strong());
            ScrollArea::vertical()
                .id_salt("mem_frz_scroll")
                .show(&mut cols[1], |ui| {
                    if let Some(sc) = self.mem_scanner.as_ref() {
                        let frozen = sc.frozen_list();
                        egui::Grid::new("mem_frz_grid")
                            .striped(true)
                            .show(ui, |ui| {
                                ui.label(RichText::new("位址").strong().color(STEAM_BLUE));
                                ui.label(RichText::new("鎖定值").strong().color(STEAM_BLUE));
                                ui.label(RichText::new("備註").strong().color(STEAM_BLUE));
                                ui.label(RichText::new("操作").strong().color(STEAM_BLUE));
                                ui.end_row();
                                for (addr, entry) in frozen {
                                    ui.monospace(format!("0x{addr:012X}"));
                                    ui.label(format!("{}", entry.value));
                                    ui.label(&entry.label);
                                    if ui.button("解鎖").clicked() {
                                        unfreeze_addr = Some(addr);
                                    }
                                    ui.end_row();
                                }
                            });
                    }
                });
        });

        if let (Some(addr), Some(sc)) = (write_addr, self.mem_scanner.as_ref()) {
            if let Ok(v) = self.mem_write_input.trim().parse::<f64>() {
                if sc.write_value(addr, v, None) {
                    self.mem_status = format!("✅ 已寫入 0x{addr:X} = {v}");
                } else {
                    self.mem_status = format!("❌ 寫入 0x{addr:X} 失敗");
                }
            }
        }
        if let (Some(addr), Some(sc)) = (freeze_addr, self.mem_scanner.as_ref()) {
            if let Ok(v) = self.mem_write_input.trim().parse::<f64>() {
                sc.freeze_address(addr, v, self.mem_freeze_label.clone(), None);
                self.mem_status = format!("❄ 已鎖定 0x{addr:X} = {v}");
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
            let short_name = truncate_chars(&modal.game_name, 26);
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
                            let gname = modal.game_name.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            thread::spawn(move || {
                                let result = grab_image_from_clipboard()
                                    .map(|(img, desc)| (img, format!("✅ 已讀取{desc}")))
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::CoverPreviewReady {
                                    game_name: gname,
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
                                match set_custom_cover_from_file(&modal.game_name, &p) {
                                    Ok(dst) => {
                                        applied_cover = Some((modal.game_name.clone(), dst));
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
                            let gname = modal.game_name.clone();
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
                                    game_name: gname,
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
                            let gname = modal.game_name.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            thread::spawn(move || {
                                let result = fetch_cover_image_from_url(&url)
                                    .map(|img| (img, "✅ 下載成功，點擊下方套用".to_string()))
                                    .map_err(|e| format!("❌ {e}"));
                                let _ = tx.send(BgEvent::CoverPreviewReady {
                                    game_name: gname,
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
                                match set_custom_cover_from_image(&modal.game_name, img) {
                                    Ok(dst) => {
                                        applied_cover = Some((modal.game_name.clone(), dst));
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

        if let Some((gname, dst)) = applied_cover {
            self.invalidate_cover(&gname, dst);
            self.status_toast = format!("✅ 已更新「{gname}」封面");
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
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut save_req: Option<(String, String, String, String, String, String, String)> = None;
        let mut full_fetch_req: Option<(String, String, String, String)> = None;
        let is_fetching = self.is_full_fetching;
        let bg_tx = self.bg_tx.clone();

        if let Some(modal) = self.meta_modal.as_mut() {
            egui::Window::new("✏ 編輯遊戲資訊與來源")
                .id(egui::Id::new("meta_modal_win"))
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(510.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("資料夾：{}", modal.folder_name))
                                .size(12.0)
                                .color(TEXT_MUTED),
                        )
                        .truncate(),
                    );
                    ui.add_space(8.0);
                    let mut rj_changed = false;
                    let mut ra_changed = false;
                    let mut steam_changed = false;
                    let lbl_w = 96.0;
                    let field_w = 240.0;
                    let full_field_w = 374.0;
                    let btn_w = 126.0;
                    let row_h = 26.0;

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
                            let folder = modal.folder_name.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = "⏳ 正在背景從 DLsite 抓取標題...".to_string();
                            thread::spawn(move || {
                                let title = fetch_dlsite_title_by_rj(&rj);
                                let release_date = if title.is_some() {
                                    fetch_release_date_by_code(&rj)
                                } else {
                                    None
                                };
                                let status = if title.is_some() {
                                    "✅ 已從 DLsite 抓回繁中/日文標題".to_string()
                                } else {
                                    "⚠ 無法從 DLsite 抓取標題，請檢查 RJ 編號".to_string()
                                };
                                let _ = tx.send(BgEvent::MetaFieldFetched {
                                    folder,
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
                            let folder = modal.folder_name.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = "⏳ 正在背景從 Steam 抓取標題...".to_string();
                            thread::spawn(move || {
                                let title = fetch_steam_title_by_id(&sid);
                                let release_date = if title.is_some() && need_rd {
                                    fetch_release_date_for_game(&rj, &ra, &sid)
                                } else {
                                    None
                                };
                                let status = if title.is_some() {
                                    "✅ 已從 Steam 抓回繁中/官方標題".to_string()
                                } else {
                                    "⚠ 無法從 Steam 抓取標題，請檢查 AppID".to_string()
                                };
                                let _ = tx.send(BgEvent::MetaFieldFetched {
                                    folder,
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
                            let folder = modal.folder_name.clone();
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
                                    folder,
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
                    ui.add_space(6.0);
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

                    if !modal.status_msg.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&modal.status_msg)
                                .size(12.0)
                                .color(toast_color(&modal.status_msg)),
                        );
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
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
                                modal.folder_name.clone(),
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
                            save_req = Some((
                                modal.folder_name.clone(),
                                modal.display_name.clone(),
                                modal.rj_code.clone(),
                                modal.ra_code.clone(),
                                modal.steam_id.clone(),
                                modal.release_date.clone(),
                                modal.source.clone(),
                            ));
                            close_modal = true;
                        }
                        if ui.button("取消").clicked() {
                            close_modal = true;
                        }
                    });
                });
        }

        if let Some((folder, rj, ra, sid)) = full_fetch_req {
            self.start_full_store_fetch(ctx, folder, rj, ra, sid);
        }

        if let Some((folder, dn, rj, ra, sid, rdate, src)) = save_req {
            let entry = self.metadata.entry(folder).or_default();
            entry.display_name = dn.trim().to_string();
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
            entry.release_date = normalize_release_date(&rdate);
            let trimmed_src = src.trim();
            entry.source = if trimmed_src == "自動" {
                String::new()
            } else {
                trimmed_src.to_string()
            };
            match save_metadata(&self.metadata) {
                Ok(()) => {
                    self.bump_data_version();
                    self.status_toast = format!("✅ 已儲存資訊與來源: {dn}");
                }
                Err(e) => self.status_toast = format!("❌ 儲存資訊失敗: {e}"),
            }
        }
        if close_modal {
            self.meta_modal = None;
        }
    }

    fn render_tag_modal(&mut self, ctx: &egui::Context) {
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut save_req: Option<(String, String, String, String, Vec<String>)> = None;
        let mut full_fetch_req: Option<(String, String, String, String)> = None;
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

                    // Fetch official tags directly from DLsite (RJ/VJ), 072Project (RA), or Steam (AppID/URL)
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
                            let folder = modal.folder_name.clone();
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
                                    folder,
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
                            let gname = modal.folder_name.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = format!("⏳ 正在背景抓取 {code} 預覽圖...");
                            thread::spawn(move || {
                                let result = fetch_cover_image_by_code(&code)
                                    .and_then(|img| set_custom_cover_from_image(&gname, &img))
                                    .map(|dst| {
                                        (dst, format!("✅ 已將 {code} 第一個預覽圖設為封面！"))
                                    })
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::QuickCoverApplied {
                                    game_name: gname,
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
                            let folder = modal.folder_name.clone();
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
                                    folder,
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
                            let gname = modal.folder_name.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = format!("⏳ 正在背景抓取 {code} 預覽圖...");
                            thread::spawn(move || {
                                let result = fetch_cover_image_by_code(&code)
                                    .and_then(|img| set_custom_cover_from_image(&gname, &img))
                                    .map(|dst| {
                                        (dst, format!("✅ 已將 {code} 第一個預覽圖設為封面！"))
                                    })
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::QuickCoverApplied {
                                    game_name: gname,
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
                            let folder = modal.folder_name.clone();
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
                                    folder,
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
                            let folder = modal.folder_name.clone();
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
                                    folder,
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
                            let gname = modal.folder_name.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = format!("⏳ 正在背景抓取 Steam ({sid}) 預覽圖...");
                            thread::spawn(move || {
                                let result = fetch_cover_image_by_code(&sid)
                                    .and_then(|img| set_custom_cover_from_image(&gname, &img))
                                    .map(|dst| {
                                        (dst, format!("✅ 已將 Steam ({sid}) 預覽圖設為封面！"))
                                    })
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::QuickCoverApplied {
                                    game_name: gname,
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
                    ui.horizontal(|ui| {
                        let fetch_all_btn = egui::Button::new(
                            RichText::new(if is_fetching {
                                "⏳ 一鍵抓取中..."
                            } else {
                                "⚡ 一鍵抓全部 (標題+標籤+封面+上市日｜DLsite 優先)"
                            })
                            .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(79, 70, 229));
                        if ui
                            .add_enabled(!is_fetching, fetch_all_btn)
                            .on_hover_text("優先以 DLsite 為主，缺漏欄位再自動補抓 072 / Steam")
                            .clicked()
                        {
                            full_fetch_req = Some((
                                modal.folder_name.clone(),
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
                                modal.folder_name.clone(),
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

        if let Some((folder, rj, ra, sid)) = full_fetch_req {
            self.start_full_store_fetch(ctx, folder, rj, ra, sid);
        }
        if let Some((folder, rj, ra, sid, tags)) = save_req {
            let entry = self.metadata.entry(folder).or_default();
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
            match save_metadata(&self.metadata) {
                Ok(()) => {
                    self.bump_data_version();
                    self.status_toast = "✅ 已儲存遊戲標籤".to_string();
                }
                Err(e) => self.status_toast = format!("❌ 儲存標籤失敗: {e}"),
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
            if let Some(m) = self.actor_modal.as_ref() {
                let lv = m.level.trim().parse::<i64>().ok();
                let hp = m.hp.trim().parse::<i64>().ok();
                let mhp = m.mhp.trim().parse::<i64>().ok();
                let mp = m.mp.trim().parse::<i64>().ok();
                let mmp = m.mmp.trim().parse::<i64>().ok();
                let exp = m.exp.trim().parse::<i64>().ok();
                let mut pp = [0i64; 8];
                for (i, s) in m.param_plus.iter().enumerate() {
                    pp[i] = s.trim().parse::<i64>().unwrap_or(0);
                }

                match self.save_editor.as_mut() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => {
                        e.update_actor(m.actor_id, lv, hp, mp, exp, Some(pp), mhp, mmp, true);
                    }
                    Some(ActiveSaveEditor::Rgss(e)) => {
                        e.update_actor(m.actor_id, lv, hp, mp, exp, Some(pp), mhp, mmp, true);
                    }
                    _ => {}
                }
                self.save_dirty = true;
                self.status_toast = format!(
                    "✅ 已更新角色「{}」(含 HP/MP 最大值同步)，記得點擊「寫入存檔」",
                    m.actor_name
                );
            }
        }
        if close_modal {
            self.actor_modal = None;
        }
    }

    fn render_lucky_modal(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.lucky_modal else {
            return;
        };
        if idx >= self.games.len() {
            self.lucky_modal = None;
            return;
        }

        let game = self.games[idx].clone();
        let detail_title = format_detail_title(&game.name, &self.metadata);
        let tags = get_game_tags(&game.name, &self.metadata);
        let unplayed_total = self
            .games
            .iter()
            .filter(|g| !self.has_played_tag(&g.name))
            .count();
        let tex = self.get_or_load_cover(ctx, &game.name, game.cover_path.as_deref());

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
                            if game.cover_path.is_some() {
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
                    ui.label(
                        RichText::new(format!(
                            "引擎：{} | 剩餘未遊玩遊戲：{unplayed_total} 款",
                            game.engine_label
                        ))
                        .size(12.0)
                        .color(TEXT_MUTED),
                    );
                });

                if !tags.is_empty() {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        for t in tags.iter().take(10) {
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
                        .add(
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
                        .add(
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
                        .add(egui::Button::new("📂 開啟資料夾").min_size(Vec2::new(96.0, 32.0)))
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
            self.launch_game_at(idx);
        }
        if do_open_folder {
            self.status_toast = Self::open_game_folder(&game.folder);
        }
        if do_detail {
            self.open_game_detail(idx);
        }
        if do_mark_played {
            self.toggle_played_tag(&game.name);
        }
        if close_modal {
            self.lucky_modal = None;
        } else if do_reroll {
            self.roll_lucky_game(Some(idx));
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
                            let root_low = root.to_string_lossy().to_ascii_lowercase();
                            let count = self
                                .games
                                .iter()
                                .filter(|g| {
                                    !g.is_extra
                                        && g.library_root.to_string_lossy().to_ascii_lowercase()
                                            == root_low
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
                    for (lbl, url) in &modal.urls {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("🌐 開啟 {lbl}"))
                                        .size(14.0)
                                        .color(Color32::WHITE),
                                )
                                .fill(ACCENT_BLUE)
                                .min_size(Vec2::new(360.0, 32.0)),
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
    }
    ctx.set_fonts(fonts);
}

fn setup_steam_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_DARK;
    visuals.window_fill = BG_PANEL;
    visuals.extreme_bg_color = Color32::from_rgb(15, 20, 27);
    visuals.window_rounding = Rounding::same(8.0);
    visuals.window_stroke = Stroke::new(1.0, Color32::from_rgb(56, 72, 92));
    visuals.widgets.noninteractive.bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_MAIN);
    visuals.widgets.inactive.bg_fill = BG_CARD;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_MAIN);
    visuals.widgets.inactive.rounding = Rounding::same(6.0);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(47, 61, 80);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.hovered.rounding = Rounding::same(6.0);
    visuals.widgets.active.bg_fill = ACCENT_BLUE;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.active.rounding = Rounding::same(6.0);
    visuals.selection.bg_fill = ACCENT_BLUE;
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.button_padding = Vec2::new(9.0, 4.5);
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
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

fn render_modal_backdrop(ctx: &egui::Context) {
    let screen = ctx.screen_rect();
    egui::Area::new(egui::Id::new("modal_backdrop_scrim"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, Rounding::ZERO, Color32::from_black_alpha(150));
        });
}

fn decode_color_image_from_path(path: &Path) -> Option<ColorImage> {
    let img = image::open(path).ok()?;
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

pub fn run_gui() -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        vsync: true,
        viewport: egui::ViewportBuilder::default()
            .with_title("⚡ Hgame管理 — 遊戲庫與即時修改器")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([960.0, 640.0]),
        ..Default::default()
    };
    eframe::run_native(
        "hgame_manager",
        options,
        Box::new(|cc| Ok(Box::new(CheatGuiApp::new(cc)))),
    )
    .map_err(|e| anyhow::anyhow!("GUI 啟動失敗: {e}"))
}
