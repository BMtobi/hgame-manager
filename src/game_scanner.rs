//! Automatic Game Library Scanner & Engine Detector for local game libraries.

use std::collections::{HashMap, HashSet};
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::backup::{app_root, atomic_write, backup_corrupt_file};
use crate::cover_manager::{build_cover_index, find_existing_cover_path, lookup_cover_in_index};
use crate::live_hook::{
    is_nwjs_hook_installed_in, is_rgss_hook_installed_in, is_unity_hook_installed_in,
    is_unity_overlay_available,
};
use crate::metadata::normalize_path_key;
use crate::save_sol::find_lostlife_sol_files;
use crate::save_unity_prefs::parse_unity_app_info;

/// User-saved filter preset (smart collection) stored inside `cheat_config.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedFilterPreset {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub install_filter: String,
    #[serde(default)]
    pub source_filter: String,
    #[serde(default)]
    pub collection_filter: String,
    #[serde(default)]
    pub rating_filter: String,
    #[serde(default)]
    pub played_filter: String,
    #[serde(default)]
    pub engine_filter: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub search_query: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CheatConfig {
    #[serde(default)]
    hgame_root: String,
    #[serde(default)]
    library_roots: Vec<String>,
    #[serde(default)]
    extra_game_folders: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    sort_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sort_asc: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "String::is_empty",
        alias = "curated_catalog_csv_path"
    )]
    catalog_csv_path: String,
    #[serde(
        default,
        skip_serializing_if = "String::is_empty",
        alias = "curated_catalog_md_path"
    )]
    catalog_md_path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    filter_presets: Vec<SavedFilterPreset>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub le_proc_path: String,
}

#[allow(dead_code)]
pub fn load_catalog_path_overrides() -> (Option<PathBuf>, Option<PathBuf>) {
    let cfg = load_config();
    let csv = (!cfg.catalog_csv_path.trim().is_empty())
        .then(|| PathBuf::from(cfg.catalog_csv_path.trim()));
    let md =
        (!cfg.catalog_md_path.trim().is_empty()).then(|| PathBuf::from(cfg.catalog_md_path.trim()));
    (csv, md)
}

pub fn load_startup_config() -> (Vec<PathBuf>, String, Option<bool>) {
    let cfg = load_config();
    let mut roots: Vec<PathBuf> = cfg
        .library_roots
        .iter()
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    if roots.is_empty() {
        roots.push(find_default_hgame_root_from(&cfg));
    }
    (roots, cfg.sort_by, cfg.sort_asc)
}

pub fn save_sort_pref(sort_by: &str, sort_asc: bool) {
    let mut cfg = load_config();
    cfg.sort_by = sort_by.to_string();
    cfg.sort_asc = Some(sort_asc);
    write_config(&cfg);
}

#[allow(dead_code)]
pub fn load_filter_presets() -> Vec<SavedFilterPreset> {
    load_config().filter_presets
}

#[allow(dead_code)]
pub fn save_filter_presets(presets: &[SavedFilterPreset]) {
    let mut cfg = load_config();
    cfg.filter_presets = presets.to_vec();
    write_config(&cfg);
}

#[allow(dead_code)]
pub fn load_le_proc_path() -> String {
    load_config().le_proc_path
}

#[allow(dead_code)]
pub fn save_le_proc_path(path: &str) {
    let mut cfg = load_config();
    cfg.le_proc_path = path.trim().to_string();
    write_config(&cfg);
}

fn config_file() -> PathBuf {
    app_root().join("cheat_config.json")
}

fn load_config() -> CheatConfig {
    let p = config_file();
    match fs::read_to_string(&p) {
        Ok(txt) => match serde_json::from_str::<CheatConfig>(&txt) {
            Ok(cfg) => cfg,
            Err(_) => {
                backup_corrupt_file(&p);
                CheatConfig::default()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => CheatConfig::default(),
        Err(_) => {
            backup_corrupt_file(&p);
            CheatConfig::default()
        }
    }
}

fn write_config(cfg: &CheatConfig) {
    if let Ok(txt) = serde_json::to_string_pretty(cfg) {
        let _ = atomic_write(&config_file(), txt.as_bytes());
    }
}

fn find_default_hgame_root_from(cfg: &CheatConfig) -> PathBuf {
    if !cfg.hgame_root.is_empty() {
        let saved = PathBuf::from(&cfg.hgame_root);
        if saved.exists() && saved.is_dir() {
            return saved;
        }
    }
    let candidates = [
        PathBuf::from(r"D:\My Drive\HGame"),
        PathBuf::from(r"E:\My Drive\HGame"),
        PathBuf::from(r"D:\HGame"),
        PathBuf::from(r"E:\HGame"),
        app_root()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(app_root),
    ];
    for c in candidates {
        if c.exists() && c.is_dir() {
            return c;
        }
    }
    app_root()
}

pub fn find_default_hgame_root() -> PathBuf {
    let cfg = load_config();
    find_default_hgame_root_from(&cfg)
}

pub fn load_library_roots() -> Vec<PathBuf> {
    let cfg = load_config();
    let mut roots: Vec<PathBuf> = cfg
        .library_roots
        .iter()
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    if roots.is_empty() {
        roots.push(find_default_hgame_root());
    }
    roots
}

pub fn add_library_root(folder: &Path) -> bool {
    let mut cfg = load_config();
    if cfg.library_roots.is_empty() {
        cfg.library_roots
            .push(find_default_hgame_root().to_string_lossy().into_owned());
    }
    let target = folder.to_string_lossy().into_owned();
    let target_low = target.to_ascii_lowercase();
    if cfg
        .library_roots
        .iter()
        .any(|p| p.to_ascii_lowercase() == target_low)
    {
        return false;
    }
    cfg.library_roots.push(target);
    write_config(&cfg);
    true
}

pub fn remove_library_root(folder: &Path) -> bool {
    let mut cfg = load_config();
    if cfg.library_roots.is_empty() {
        cfg.library_roots
            .push(find_default_hgame_root().to_string_lossy().into_owned());
    }
    let target_low = folder.to_string_lossy().to_ascii_lowercase();
    let before = cfg.library_roots.len();
    cfg.library_roots
        .retain(|p| p.to_ascii_lowercase() != target_low);
    if cfg.library_roots.len() != before {
        if let Some(first) = cfg.library_roots.first() {
            cfg.hgame_root = first.clone();
        }
        write_config(&cfg);
        return true;
    }
    false
}

pub fn add_extra_game_folder(folder: &Path) -> bool {
    let mut cfg = load_config();
    let target = folder.to_string_lossy().into_owned();
    let target_low = target.to_ascii_lowercase();
    if cfg
        .extra_game_folders
        .iter()
        .any(|p| p.to_ascii_lowercase() == target_low)
    {
        return false;
    }
    cfg.extra_game_folders.push(target);
    write_config(&cfg);
    true
}

pub fn remove_extra_game_folder(folder: &Path) -> bool {
    let mut cfg = load_config();
    let target_low = folder.to_string_lossy().to_ascii_lowercase();
    let before = cfg.extra_game_folders.len();
    cfg.extra_game_folders
        .retain(|p| p.to_ascii_lowercase() != target_low);
    if cfg.extra_game_folders.len() != before {
        write_config(&cfg);
        return true;
    }
    false
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameEntry {
    pub name: String,
    pub folder: PathBuf,
    pub engine: String,
    pub engine_label: String,
    pub exe_path: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub save_dir: Option<PathBuf>,
    pub save_files: Vec<PathBuf>,
    pub hook_supported: bool,
    pub hook_installed: bool,
    pub memory_scan_mode: String,
    pub notes: String,
    pub cover_path: Option<PathBuf>,
    pub is_extra: bool,
    pub library_root: PathBuf,
    pub library_name: String,
    pub added_ts: u64,
    pub latest_save_ts: u64,
}

const LIBRARY_CACHE_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct LibraryCacheFile {
    version: u32,
    entries: Vec<GameEntry>,
}

fn library_cache_file() -> PathBuf {
    app_root().join("library_cache.json")
}

/// Fast-load cached library entries at GUI startup without probing disk game folders.
/// Returns an empty vector if missing, unreadable, corrupted, or version-mismatched.
pub fn load_library_cache() -> Vec<GameEntry> {
    let Ok(bytes) = fs::read(library_cache_file()) else {
        return Vec::new();
    };
    let Ok(cache) = serde_json::from_slice::<LibraryCacheFile>(&bytes) else {
        return Vec::new();
    };
    if cache.version != LIBRARY_CACHE_VERSION {
        return Vec::new();
    }
    cache.entries
}

static LIBRARY_CACHE_NEXT_SEQ: AtomicU64 = AtomicU64::new(1);
static LIBRARY_CACHE_STATE: OnceLock<Mutex<(u64, Vec<u8>)>> = OnceLock::new();

pub fn next_library_cache_seq() -> u64 {
    LIBRARY_CACHE_NEXT_SEQ.fetch_add(1, Ordering::Relaxed)
}

pub fn save_library_cache_seq(entries: &[GameEntry], seq: u64) {
    let lock = LIBRARY_CACHE_STATE.get_or_init(|| Mutex::new((0, Vec::new())));
    let Ok(mut state) = lock.lock() else {
        return;
    };
    if seq < state.0 {
        return;
    }
    let cache = LibraryCacheFile {
        version: LIBRARY_CACHE_VERSION,
        entries: entries.to_vec(),
    };
    if let Ok(bytes) = serde_json::to_vec(&cache) {
        if !state.1.is_empty() && bytes == state.1 {
            state.0 = seq;
            return;
        }
        if atomic_write(&library_cache_file(), &bytes).is_ok() {
            state.0 = seq;
            state.1 = bytes;
        }
    }
}

#[allow(dead_code)]
pub fn save_library_cache(entries: &[GameEntry]) {
    let seq = next_library_cache_seq();
    save_library_cache_seq(entries, seq);
}

fn system_time_to_unix(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn added_ts_from_meta(meta: &Metadata) -> u64 {
    meta.created()
        .or_else(|_| meta.modified())
        .map(system_time_to_unix)
        .unwrap_or(0)
}

fn folder_added_ts(folder: &Path) -> u64 {
    let Ok(meta) = fs::metadata(folder) else {
        return 0;
    };
    added_ts_from_meta(&meta)
}

fn latest_files_mtime(files: &[PathBuf]) -> u64 {
    files
        .iter()
        .filter_map(|p| fs::metadata(p).ok()?.modified().ok())
        .map(system_time_to_unix)
        .max()
        .unwrap_or(0)
}

fn entry_is_dir(entry: &fs::DirEntry, path: &Path) -> bool {
    entry
        .file_type()
        .is_ok_and(|ft| ft.is_dir() || (ft.is_symlink() && path.is_dir()))
}

fn entry_is_file(entry: &fs::DirEntry, path: &Path) -> bool {
    entry
        .file_type()
        .is_ok_and(|ft| ft.is_file() || (ft.is_symlink() && path.is_file()))
}

fn list_files_with_ext_and_mtime_filtered<F>(
    dir: &Path,
    ext_no_dot: &str,
    mut pred: F,
) -> (Vec<PathBuf>, u64)
where
    F: FnMut(&Path) -> bool,
{
    let mut out = Vec::new();
    let mut latest = 0u64;
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !entry_is_file(&entry, &p) {
                continue;
            }
            if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
                if ext.eq_ignore_ascii_case(ext_no_dot) && pred(&p) {
                    if let Ok(mtime) = entry.metadata().and_then(|m| m.modified()) {
                        latest = latest.max(system_time_to_unix(mtime));
                    }
                    out.push(p);
                }
            }
        }
    }
    out.sort();
    (out, latest)
}

fn list_files_with_ext_and_mtime(dir: &Path, ext_no_dot: &str) -> (Vec<PathBuf>, u64) {
    list_files_with_ext_and_mtime_filtered(dir, ext_no_dot, |_| true)
}

fn is_helper_exe(name_lower: &str) -> bool {
    const SKIP: &[&str] = &[
        "crashhandler",
        "notification_helper",
        "reipatcher",
        "unins",
        "ueprereq",
        "vcredist",
        "dxsetup",
        "config",
    ];
    SKIP.iter().any(|k| name_lower.contains(k))
}

struct DirSnapshot {
    dirs: HashMap<String, PathBuf>,
    files: HashMap<String, PathBuf>,
    exes: Vec<PathBuf>,
    unity_data_dirs: Vec<PathBuf>,
    has_unity_player: bool,
}

impl DirSnapshot {
    fn read(folder: &Path) -> Self {
        let mut dirs = HashMap::new();
        let mut files = HashMap::new();
        let mut exes = Vec::new();
        let mut unity_data_dirs = Vec::new();
        let mut has_unity_player = false;

        if let Ok(rd) = fs::read_dir(folder) {
            for entry in rd.flatten() {
                let p = entry.path();
                let fname = entry.file_name().to_string_lossy().into_owned();
                let low = fname.to_ascii_lowercase();
                if entry_is_dir(&entry, &p) {
                    if low.ends_with("_data") {
                        unity_data_dirs.push(p.clone());
                    }
                    dirs.insert(low, p);
                } else if entry_is_file(&entry, &p) {
                    if low == "unityplayer.dll" {
                        has_unity_player = true;
                    }
                    if low.ends_with(".exe") && !is_helper_exe(&low) {
                        exes.push(p.clone());
                    }
                    files.insert(low, p);
                }
            }
        }
        unity_data_dirs.sort();
        sort_exe_candidates(&mut exes);
        Self {
            dirs,
            files,
            exes,
            unity_data_dirs,
            has_unity_player,
        }
    }
}

fn sort_exe_candidates(exes: &mut [PathBuf]) {
    exes.sort_by(|a, b| {
        let alow = a
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let blow = b
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let apr = if alow == "game.exe" {
            0u8
        } else if alow == "nw.exe" {
            2u8
        } else {
            1u8
        };
        let bpr = if blow == "game.exe" {
            0u8
        } else if blow == "nw.exe" {
            2u8
        } else {
            1u8
        };
        apr.cmp(&bpr).then_with(|| alow.cmp(&blow))
    });
}

fn find_exe_in_dir(dir: &Path) -> Option<PathBuf> {
    let game_exe = dir.join("Game.exe");
    if game_exe.is_file() {
        return Some(game_exe);
    }
    let mut exes = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_file() {
                continue;
            }
            let p = entry.path();
            if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
                if ext.eq_ignore_ascii_case("exe") {
                    let low = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if !is_helper_exe(&low) {
                        exes.push(p);
                    }
                }
            }
        }
    }
    sort_exe_candidates(&mut exes);
    exes.into_iter().next()
}

fn find_best_exe(
    primary_dir: &Path,
    fallback_dir: &Path,
    fallback_snap: Option<&DirSnapshot>,
) -> Option<PathBuf> {
    let same_dir = primary_dir == fallback_dir;

    if same_dir {
        if let Some(snap) = fallback_snap {
            if let Some(found) = snap.exes.first() {
                return Some(found.clone());
            }
        } else if let Some(found) = find_exe_in_dir(primary_dir) {
            return Some(found);
        }
    } else {
        if let Some(found) = find_exe_in_dir(primary_dir) {
            return Some(found);
        }
        if let Some(snap) = fallback_snap {
            if let Some(found) = snap.exes.first() {
                return Some(found.clone());
            }
        } else if let Some(found) = find_exe_in_dir(fallback_dir) {
            return Some(found);
        }
    }

    // Depth-3 fallback search inside fallback_dir, pruning asset trees
    for entry in WalkDir::new(fallback_dir)
        .max_depth(3)
        .into_iter()
        .filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            if !e.file_type().is_dir() {
                return true;
            }
            let low = e.file_name().to_string_lossy().to_ascii_lowercase();
            !is_skip_subdir(&low)
        })
        .flatten()
    {
        if entry.file_type().is_file() {
            let p = entry.path();
            if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
                if ext.eq_ignore_ascii_case("exe") {
                    let low = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if !is_helper_exe(&low) {
                        return Some(p.to_path_buf());
                    }
                }
            }
        }
    }
    None
}

fn is_skip_subdir(low: &str) -> bool {
    const SKIP_SUBDIRS: &[&str] = &[
        "_orig_backup",
        "node_modules",
        "audio",
        "css",
        "data",
        "dictionaries",
        "effects",
        "fonts",
        "icon",
        "img",
        "js",
        "locales",
        "movies",
        "swiftshader",
        "www",
        "save",
        "tyrano",
        "monobleedingedge",
    ];
    low.ends_with("_data") || SKIP_SUBDIRS.contains(&low)
}

fn collect_nested_game_roots(snap: &DirSnapshot) -> Vec<PathBuf> {
    let mut top_dirs: Vec<(&String, &PathBuf)> = snap.dirs.iter().collect();
    top_dirs.sort_by(|a, b| a.0.cmp(b.0));

    let mut dirs = Vec::new();
    for (low, child) in top_dirs {
        if is_skip_subdir(low) {
            continue;
        }
        for entry in WalkDir::new(child)
            .max_depth(2)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return e.file_type().is_dir();
                }
                if !e.file_type().is_dir() {
                    return false;
                }
                let l = e.file_name().to_string_lossy().to_ascii_lowercase();
                !is_skip_subdir(&l)
            })
            .flatten()
        {
            if entry.file_type().is_dir() {
                dirs.push(entry.into_path());
            }
        }
    }
    dirs
}

pub fn detect_single_game(folder: &Path) -> GameEntry {
    let name = folder
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown");
    let cover = find_existing_cover_path(name);
    detect_single_game_with_cover(folder, cover, None)
}

fn build_rm_entry(
    name: String,
    folder: &Path,
    sub: &Path,
    is_mz: bool,
    snap: &DirSnapshot,
    cached_cover: Option<PathBuf>,
    added_ts: u64,
) -> GameEntry {
    let data_dir = if is_mz {
        sub.join("data")
    } else {
        sub.join("www").join("data")
    };
    let save_dir = if is_mz {
        sub.join("save")
    } else {
        sub.join("www").join("save")
    };
    let ext = if is_mz { "rmmzsave" } else { "rpgsave" };
    let (savs, latest_save_ts) = if save_dir.is_dir() {
        list_files_with_ext_and_mtime(&save_dir, ext)
    } else {
        (Vec::new(), 0)
    };
    let exe = find_best_exe(sub, folder, Some(snap));
    let hook_root = if sub == folder { sub } else { folder };
    let hook_installed = if is_nwjs_hook_installed_in(sub, is_mz) {
        true
    } else if hook_root != sub {
        is_nwjs_hook_installed_in(hook_root, is_mz)
    } else {
        false
    };
    GameEntry {
        name,
        folder: folder.to_path_buf(),
        engine: if is_mz { "RMMZ" } else { "RMMV" }.to_string(),
        engine_label: if is_mz {
            "RPG Maker MZ"
        } else {
            "RPG Maker MV"
        }
        .to_string(),
        exe_path: exe,
        data_dir: Some(data_dir),
        save_dir: Some(save_dir),
        save_files: savs,
        hook_supported: true,
        hook_installed,
        memory_scan_mode: "double".to_string(),
        notes: "支援 F10 遊戲內懸浮修改器 (金錢/穿牆/無敵/變速/道具/變數/開關) + 存檔修改"
            .to_string(),
        cover_path: cached_cover,
        is_extra: false,
        library_root: PathBuf::new(),
        library_name: String::new(),
        added_ts,
        latest_save_ts,
    }
}

fn detect_single_game_with_cover(
    folder: &Path,
    cached_cover: Option<PathBuf>,
    prefetched_added_ts: Option<u64>,
) -> GameEntry {
    let name = folder
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown")
        .to_string();
    let added_ts = prefetched_added_ts.unwrap_or_else(|| folder_added_ts(folder));
    let snap = DirSnapshot::read(folder);

    // 1. TyranoScript (top-level fast path first, then localized subfolder)
    let mut tyrano_cand = None;
    if snap.dirs.contains_key("tyrano") && folder.join("data").join("scenario").exists() {
        tyrano_cand = Some(folder.to_path_buf());
    } else if let Some(cn_sub) = snap.dirs.get("中国版_本体") {
        if cn_sub.join("tyrano").exists() && cn_sub.join("data").join("scenario").exists() {
            tyrano_cand = Some(cn_sub.clone());
        }
    }
    if let Some(cand) = tyrano_cand {
        let exe = find_best_exe(&cand, folder, Some(&snap));
        let (savs, latest_save_ts) = list_files_with_ext_and_mtime(&cand, "sav");
        let hook_installed = is_nwjs_hook_installed_in(&cand, true);
        return GameEntry {
            name,
            folder: folder.to_path_buf(),
            engine: "TyranoScript".to_string(),
            engine_label: "TyranoScript (NW.js)".to_string(),
            exe_path: exe,
            data_dir: Some(cand.join("data")),
            save_dir: Some(cand),
            save_files: savs,
            hook_supported: true,
            hook_installed,
            memory_scan_mode: "double".to_string(),
            notes: "支援 F10 遊戲內即時修改器面板 + .sav 存檔變數/CG全開修改".to_string(),
            cover_path: cached_cover,
            is_extra: false,
            library_root: PathBuf::new(),
            library_name: String::new(),
            added_ts,
            latest_save_ts,
        };
    }

    // 2. RPG Maker MV / MZ (top-level + data/www fast paths BEFORE walking nested wrapper dirs)
    let has_top_mz =
        snap.dirs.contains_key("data") && folder.join("data").join("System.json").exists();
    let has_top_mv = snap.dirs.contains_key("www")
        && folder.join("www").join("data").join("System.json").exists();
    if has_top_mz || has_top_mv {
        let is_mz = has_top_mz && !has_top_mv;
        return build_rm_entry(name, folder, folder, is_mz, &snap, cached_cover, added_ts);
    }
    if let Some(data_sub) = snap.dirs.get("data") {
        if data_sub
            .join("www")
            .join("data")
            .join("System.json")
            .exists()
        {
            return build_rm_entry(name, folder, data_sub, false, &snap, cached_cover, added_ts);
        }
    }

    for sub in collect_nested_game_roots(&snap) {
        let www_data = sub.join("www").join("data").join("System.json");
        let mz_data = sub.join("data").join("System.json");
        if mz_data.exists() || www_data.exists() {
            let is_mz = mz_data.exists() && !www_data.exists();
            return build_rm_entry(name, folder, &sub, is_mz, &snap, cached_cover, added_ts);
        }
    }

    // 3. RPG Maker XP / VX / VX Ace (RGSS)
    let mut rgss_cands = Vec::with_capacity(3);
    rgss_cands.push(folder.to_path_buf());
    if let Some(g) = snap.dirs.get("game") {
        rgss_cands.push(g.clone());
    }
    if let Some(g) = snap.dirs.get("game 簡体字") {
        rgss_cands.push(g.clone());
    }
    for sub in rgss_cands {
        let (has_rgss1, has_rgss3) = if sub == folder {
            let r1 = snap.files.contains_key("rgss103j.dll")
                || snap.files.contains_key("game.rgssad")
                || (snap.dirs.contains_key("data")
                    && folder.join("Data").join("System.rxdata").exists());
            let r3 = snap.files.contains_key("game.rgss3a")
                || (snap.dirs.contains_key("system")
                    && (folder.join("System").join("RGSS301.dll").exists()
                        || folder.join("System").join("RGSS300.dll").exists()));
            (r1, r3)
        } else {
            let r1 = sub.join("RGSS103J.dll").exists()
                || sub.join("Data").join("System.rxdata").exists()
                || sub.join("Game.rgssad").exists();
            let r3 = sub.join("System").join("RGSS301.dll").exists()
                || sub.join("System").join("RGSS300.dll").exists()
                || sub.join("Game.rgss3a").exists();
            (r1, r3)
        };
        if has_rgss1 || has_rgss3 {
            let eng = if has_rgss1 { "RGSS1" } else { "RGSS3" };
            let label = if has_rgss1 {
                "RPG Maker XP (RGSS1)"
            } else {
                "RPG Maker VX Ace (RGSS3)"
            };
            let save_ext = if has_rgss1 { "rxdata" } else { "rvdata2" };
            let save_dir = if sub.join("Save").is_dir() {
                sub.join("Save")
            } else {
                sub.clone()
            };
            let (savs, latest_save_ts) =
                list_files_with_ext_and_mtime_filtered(&save_dir, save_ext, |p| {
                    p.file_stem()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| s.to_ascii_lowercase().starts_with("save"))
                });
            let exe = find_best_exe(&sub, folder, Some(&snap));
            let hook_ok = sub.join("Patch").join("patch1.rb").exists()
                || sub.join("Data").join("Scripts.rxdata").exists()
                || sub.join("Data").join("Scripts.rvdata2").exists()
                || sub.join("Game.rgss3a").exists()
                || sub.join("Game.rgssad").exists();
            let data_dir = if sub.join("Data").is_dir() {
                sub.join("Data")
            } else {
                sub.clone()
            };
            let notes = if hook_ok {
                "支援存檔讀寫 (含加密包內變數/道具名解析) + RGSS Fixnum (2x+1) 即時記憶體修改 + 遊戲內熱鍵外掛"
            } else {
                "支援存檔讀寫 (含加密包內變數/道具名解析) + RGSS Fixnum (2x+1) 即時記憶體修改"
            };
            let hook_installed = is_rgss_hook_installed_in(&sub);
            return GameEntry {
                name,
                folder: folder.to_path_buf(),
                engine: eng.to_string(),
                engine_label: label.to_string(),
                exe_path: exe,
                data_dir: Some(data_dir),
                save_dir: Some(save_dir),
                save_files: savs,
                hook_supported: hook_ok,
                hook_installed,
                memory_scan_mode: "rgss_fixnum".to_string(),
                notes: notes.to_string(),
                cover_path: cached_cover,
                is_extra: false,
                library_root: PathBuf::new(),
                library_name: String::new(),
                added_ts,
                latest_save_ts,
            };
        }
    }

    // 4. Wolf RPG Editor
    if (snap.dirs.contains_key("data") && folder.join("Data").join("BasicData").exists())
        || snap.files.contains_key("gurugurusmf4.dll")
    {
        let save_dir = if snap.dirs.contains_key("save") {
            folder.join("Save")
        } else {
            folder.join("Data").join("Save")
        };
        let (savs, latest_save_ts) = if save_dir.is_dir() {
            list_files_with_ext_and_mtime(&save_dir, "sav")
        } else {
            (Vec::new(), 0)
        };
        let exe = snap.files.get("game.exe").cloned();
        return GameEntry {
            name,
            folder: folder.to_path_buf(),
            engine: "WolfRPG".to_string(),
            engine_label: "Wolf RPG Editor".to_string(),
            exe_path: exe,
            data_dir: Some(folder.join("Data").join("BasicData")),
            save_dir: Some(save_dir),
            save_files: savs,
            hook_supported: false,
            hook_installed: false,
            memory_scan_mode: "int32".to_string(),
            notes: "支援即時記憶體數值掃描與鎖定 (HP/金錢/屬性) + BasicData 資料庫檢視".to_string(),
            cover_path: cached_cover,
            is_extra: false,
            library_root: PathBuf::new(),
            library_name: String::new(),
            added_ts,
            latest_save_ts,
        };
    }

    // 5. Flash / Adobe AIR (LostLife)
    if snap.files.contains_key("lostlife_1.52.swf") || snap.files.contains_key("lostlife_1.52.exe")
    {
        let sols: Vec<PathBuf> = find_lostlife_sol_files()
            .into_iter()
            .filter(|p| {
                let low = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                low.contains("hlb") || low.contains("lost")
            })
            .collect();
        let save_dir = sols
            .first()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| folder.to_path_buf());
        let latest_save_ts = latest_files_mtime(&sols);
        let exe = snap.files.get("lostlife_1.52.exe").cloned();
        return GameEntry {
            name,
            folder: folder.to_path_buf(),
            engine: "Flash_SOL".to_string(),
            engine_label: "Adobe AIR / Flash (.sol)".to_string(),
            exe_path: exe,
            data_dir: Some(folder.to_path_buf()),
            save_dir: Some(save_dir),
            save_files: sols,
            hook_supported: false,
            hook_installed: false,
            memory_scan_mode: "double".to_string(),
            notes: "支援 Flash .sol (AMF3) 存檔修改：一鍵滿好感度/淫亂度/全服裝/全體位/全動畫解鎖"
                .to_string(),
            cover_path: cached_cover,
            is_extra: false,
            library_root: PathBuf::new(),
            library_name: String::new(),
            added_ts,
            latest_save_ts,
        };
    }

    // 6. Unity / Unity EasySave3
    let name_is_data_ch = name.to_ascii_lowercase().ends_with("_data_ch");
    let mut unity_data_dirs = snap.unity_data_dirs.clone();
    let mut has_unity = name_is_data_ch || !unity_data_dirs.is_empty() || snap.has_unity_player;
    if unity_data_dirs.is_empty() {
        let mut top_dirs: Vec<(&String, &PathBuf)> = snap.dirs.iter().collect();
        top_dirs.sort_by(|a, b| a.0.cmp(b.0));
        for (low, child) in top_dirs {
            if is_skip_subdir(low) {
                continue;
            }
            for entry in WalkDir::new(child)
                .max_depth(2)
                .into_iter()
                .filter_entry(|e| {
                    if e.depth() == 0 {
                        return true;
                    }
                    let l = e.file_name().to_string_lossy().to_ascii_lowercase();
                    !matches!(
                        l.as_str(),
                        "_orig_backup"
                            | "node_modules"
                            | "audio"
                            | "img"
                            | "movies"
                            | "fonts"
                            | "locales"
                            | "www"
                            | "save"
                            | "tyrano"
                            | "monobleedingedge"
                    )
                })
                .flatten()
            {
                let l = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if entry.file_type().is_dir() && l.ends_with("_data") {
                    has_unity = true;
                    unity_data_dirs.push(entry.into_path());
                } else if entry.file_type().is_file() && l == "unityplayer.dll" {
                    has_unity = true;
                }
            }
        }
    }

    if has_unity {
        let is_il2cpp = snap.files.contains_key("gameassembly.dll")
            || unity_data_dirs.iter().any(|d| {
                d.parent()
                    .is_some_and(|p| p.join("GameAssembly.dll").is_file())
            });
        let is_mono = !is_il2cpp
            && unity_data_dirs
                .iter()
                .any(|d| d.join("Managed").join("Assembly-CSharp.dll").is_file());
        let unity_root = unity_data_dirs
            .first()
            .and_then(|d| d.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| folder.to_path_buf());

        let mut unity_save_files: Vec<PathBuf> = Vec::new();
        let mut latest_save_ts = 0u64;
        const MAX_UNITY_SAVES: usize = 128;
        let mut collect_unity_saves = |dir: &Path, max_depth: usize| {
            if !dir.is_dir() || unity_save_files.len() >= MAX_UNITY_SAVES {
                return;
            }
            for f in WalkDir::new(dir)
                .max_depth(max_depth)
                .into_iter()
                .filter_entry(|e| {
                    if e.depth() == 0 {
                        return true;
                    }
                    if e.file_type().is_dir() {
                        let l = e.file_name().to_string_lossy().to_ascii_lowercase();
                        return !matches!(
                            l.as_str(),
                            "unity"
                                | "analytics"
                                | "crashes"
                                | "il2cpp"
                                | "shader_cache"
                                | "logs"
                                | "cache"
                                | "temp"
                                | "tmp"
                                | "assetbundles"
                                | "addressables"
                        );
                    }
                    true
                })
                .flatten()
            {
                if unity_save_files.len() >= MAX_UNITY_SAVES {
                    break;
                }
                if !f.file_type().is_file() {
                    continue;
                }
                let fname_low = f.file_name().to_string_lossy().to_ascii_lowercase();
                if matches!(
                    fname_low.as_str(),
                    "player.log"
                        | "player-prev.log"
                        | "output_log.txt"
                        | "readme.txt"
                        | "log.txt"
                        | "license.txt"
                ) {
                    continue;
                }
                let ext_ok = f
                    .path()
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "es3" | "json" | "sav" | "dat" | "txt"
                        )
                    });
                if !ext_ok {
                    continue;
                }
                if let Ok(meta) = f.metadata() {
                    if meta.len() == 0 || meta.len() > 16 * 1024 * 1024 {
                        continue;
                    }
                    if let Ok(mtime) = meta.modified() {
                        latest_save_ts = latest_save_ts.max(system_time_to_unix(mtime));
                    }
                }
                unity_save_files.push(f.path().to_path_buf());
            }
        };

        if let Ok(profile) = std::env::var("USERPROFILE") {
            let locallow = PathBuf::from(profile).join("AppData").join("LocalLow");
            let mut app_infos: Vec<PathBuf> = Vec::new();
            for data_dir in &unity_data_dirs {
                let cand = data_dir.join("app.info");
                if cand.is_file() {
                    app_infos.push(cand);
                }
            }
            if app_infos.is_empty() && name_is_data_ch {
                if let Some(sub) = snap.dirs.values().find(|p| p.join("app.info").is_file()) {
                    app_infos.push(sub.join("app.info"));
                }
            }
            for info_path in app_infos {
                if let Some((company, product)) = parse_unity_app_info(&info_path) {
                    let ll_dir = locallow.join(company).join(product);
                    collect_unity_saves(&ll_dir, 3);
                }
            }
        }

        // Also check common portable in-folder Save directories (shallow, filename-only)
        collect_unity_saves(&unity_root.join("Save"), 2);
        collect_unity_saves(&unity_root.join("SaveData"), 2);
        for data_dir in &unity_data_dirs {
            collect_unity_saves(&data_dir.join("Save"), 2);
        }
        // Prioritize .es3 / .json before .sav / .dat / .txt so auto-open picks parseable saves first
        unity_save_files.sort_by(|a, b| {
            let rank = |p: &Path| -> u8 {
                match p
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .as_deref()
                {
                    Some("es3") => 0,
                    Some("json") => 1,
                    Some("sav") => 2,
                    Some("dat") => 3,
                    _ => 4,
                }
            };
            rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
        });
        unity_save_files.dedup();

        let exe_path = find_best_exe(folder, folder, Some(&snap));
        let save_dir = unity_save_files
            .first()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf);

        let hook_installed = is_mono && is_unity_hook_installed_in(&unity_root);
        let hook_supported = is_mono && (hook_installed || is_unity_overlay_available());

        let (engine, engine_label, notes) = if is_il2cpp {
            (
                "Unity_IL2CPP",
                if unity_save_files.is_empty() {
                    "Unity (IL2CPP)"
                } else {
                    "Unity IL2CPP (含存檔)"
                },
                "Unity IL2CPP：支援 JSON/ES3 存檔編輯、Windows 登錄檔 PlayerPrefs 編輯與即時記憶體掃描",
            )
        } else if is_mono {
            (
                "Unity_Mono",
                if unity_save_files.is_empty() {
                    "Unity (Mono)"
                } else {
                    "Unity Mono (含存檔)"
                },
                if hook_supported {
                    "Unity Mono：支援 JSON/ES3 巢狀存檔、PlayerPrefs 登錄檔編輯、BepInEx 即時外掛與記憶體掃描"
                } else {
                    "Unity Mono：支援 JSON/ES3 巢狀存檔、PlayerPrefs 登錄檔編輯與即時記憶體掃描"
                },
            )
        } else {
            (
                "Unity",
                "Unity",
                "Unity 遊戲：支援 JSON/ES3 存檔、PlayerPrefs 登錄檔編輯與即時記憶體掃描",
            )
        };

        return GameEntry {
            name,
            folder: folder.to_path_buf(),
            engine: engine.to_string(),
            engine_label: engine_label.to_string(),
            exe_path,
            data_dir: Some(unity_root),
            save_dir,
            save_files: unity_save_files,
            hook_supported,
            hook_installed,
            memory_scan_mode: "int32".to_string(),
            notes: notes.to_string(),
            cover_path: cached_cover,
            is_extra: false,
            library_root: PathBuf::new(),
            library_name: String::new(),
            added_ts,
            latest_save_ts,
        };
    }

    // 7. Unreal Engine (UE4 / UE5)
    if let Some(eng_dir) = snap.dirs.get("engine") {
        let valid_engine_dir =
            eng_dir.join("Binaries").is_dir() || eng_dir.join("Content").is_dir();
        if valid_engine_dir {
            let mut ue_candidates: Vec<(u8, String, PathBuf)> = snap
                .dirs
                .iter()
                .filter(|(k, _)| k.as_str() != "engine")
                .filter_map(|(_, p)| {
                    let prio = if p.join("Content").join("Paks").is_dir() {
                        0u8
                    } else if p.join("Binaries").join("Win64").is_dir() {
                        1u8
                    } else if p.join("Content").is_dir() {
                        2u8
                    } else {
                        return None;
                    };
                    let pname = p
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    Some((prio, pname, p.clone()))
                })
                .collect();
            ue_candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            let ue_project = ue_candidates
                .into_iter()
                .next()
                .map(|(_, pname, p)| (pname, p));
            let has_ue_manifest = snap.files.keys().any(|k| {
                k.starts_with("manifest_nonufsfiles") || k.starts_with("manifest_ufsfiles")
            });
            if ue_project.is_some() || has_ue_manifest {
                let mut ue_saves: Vec<PathBuf> = Vec::new();
                let mut latest_save_ts = 0u64;
                if let Some((ref proj_name, ref proj_dir)) = ue_project {
                    let mut scan_dirs = vec![proj_dir.join("Saved").join("SaveGames")];
                    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
                        if !proj_name.is_empty() {
                            scan_dirs.push(
                                PathBuf::from(local_app)
                                    .join(proj_name)
                                    .join("Saved")
                                    .join("SaveGames"),
                            );
                        }
                    }
                    for sdir in scan_dirs {
                        if sdir.is_dir() {
                            let (mut found, ts) = list_files_with_ext_and_mtime(&sdir, "sav");
                            latest_save_ts = latest_save_ts.max(ts);
                            ue_saves.append(&mut found);
                        }
                    }
                }
                ue_saves.sort();
                ue_saves.dedup();
                ue_saves.truncate(64);
                let save_dir = ue_saves
                    .first()
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf);
                let exe_path = find_best_exe(folder, folder, Some(&snap));
                return GameEntry {
                    name,
                    folder: folder.to_path_buf(),
                    engine: "Unreal".to_string(),
                    engine_label: if ue_saves.is_empty() {
                        "Unreal Engine".to_string()
                    } else {
                        "Unreal Engine (含 GVAS 存檔)".to_string()
                    },
                    exe_path,
                    data_dir: ue_project.map(|(_, p)| p),
                    save_dir,
                    save_files: ue_saves,
                    hook_supported: false,
                    hook_installed: false,
                    memory_scan_mode: "int32".to_string(),
                    notes: "Unreal Engine：支援標準未加密 GVAS (.sav) 存檔編輯與即時記憶體掃描"
                        .to_string(),
                    cover_path: cached_cover,
                    is_extra: false,
                    library_root: PathBuf::new(),
                    library_name: String::new(),
                    added_ts,
                    latest_save_ts,
                };
            }
        }
    }

    // 8. Godot Engine (.pck)
    if let Some(pck_path) = snap
        .files
        .iter()
        .find(|(k, _)| k.ends_with(".pck"))
        .map(|(_, p)| p.clone())
    {
        let mut godot_saves: Vec<PathBuf> = Vec::new();
        let mut latest_save_ts = 0u64;
        let mut collect_godot_dir = |dir: &Path| {
            if !dir.is_dir() || godot_saves.len() >= 64 {
                return;
            }
            for f in WalkDir::new(dir)
                .max_depth(2)
                .into_iter()
                .filter_entry(|e| {
                    if e.depth() == 0 {
                        return true;
                    }
                    if e.file_type().is_dir() {
                        let l = e.file_name().to_string_lossy().to_ascii_lowercase();
                        return !matches!(l.as_str(), "shader_cache" | "vulkan" | "logs" | "cache");
                    }
                    true
                })
                .flatten()
            {
                if godot_saves.len() >= 64 || !f.file_type().is_file() {
                    continue;
                }
                let ext_ok = f
                    .path()
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "tres" | "cfg" | "json" | "sav" | "save" | "ini"
                        )
                    });
                if !ext_ok {
                    continue;
                }
                if let Ok(meta) = f.metadata() {
                    if meta.len() == 0 || meta.len() > 16 * 1024 * 1024 {
                        continue;
                    }
                    if let Ok(mtime) = meta.modified() {
                        latest_save_ts = latest_save_ts.max(system_time_to_unix(mtime));
                    }
                }
                godot_saves.push(f.path().to_path_buf());
            }
        };

        // Match single best %APPDATA%\Godot\app_userdata\<dir> (exact match first, then strict Unicode token overlap)
        if let Ok(appdata) = std::env::var("APPDATA") {
            let ud_root = PathBuf::from(appdata).join("Godot").join("app_userdata");
            if let Ok(rd) = fs::read_dir(&ud_root) {
                let norm_tokens = |s: &str| -> Vec<String> {
                    s.to_lowercase()
                        .split(|c: char| !c.is_alphanumeric())
                        .filter(|w| {
                            w.chars().count() >= 2
                                && !matches!(
                                    *w,
                                    "ver"
                                        | "the"
                                        | "and"
                                        | "for"
                                        | "game"
                                        | "data"
                                        | "main"
                                        | "demo"
                                        | "trial"
                                        | "project"
                                        | "app"
                                        | "build"
                                        | "win"
                                        | "windows"
                                        | "rpg"
                                        | "adv"
                                )
                        })
                        .map(String::from)
                        .collect()
                };
                let pck_stem = pck_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&name);
                let pck_low = pck_stem.to_lowercase();
                let name_low = name.to_lowercase();
                let target_tokens = norm_tokens(pck_stem);
                let mut best_match: Option<(usize, PathBuf)> = None;
                for entry in rd.flatten() {
                    let p = entry.path();
                    if !p.is_dir() {
                        continue;
                    }
                    let dname = entry.file_name().to_string_lossy().into_owned();
                    let dlow = dname.to_lowercase();
                    if dlow == pck_low || dlow == name_low {
                        best_match = Some((usize::MAX, p));
                        break;
                    }
                    if target_tokens.is_empty() {
                        continue;
                    }
                    let dir_tokens = norm_tokens(&dname);
                    if dir_tokens.is_empty() {
                        continue;
                    }
                    let overlap = target_tokens
                        .iter()
                        .filter(|t| dir_tokens.iter().any(|dt| dt == *t))
                        .count();
                    let min_needed = if target_tokens.len() == 1 {
                        // Single token must be >= 4 chars and match cleanly
                        if target_tokens[0].chars().count() >= 4 && dir_tokens.len() <= 2 {
                            1
                        } else {
                            usize::MAX
                        }
                    } else {
                        2
                    };
                    if overlap >= min_needed
                        && best_match
                            .as_ref()
                            .is_none_or(|(best_score, _)| overlap > *best_score)
                    {
                        best_match = Some((overlap, p));
                    }
                }
                if let Some((_, best_dir)) = best_match {
                    collect_godot_dir(&best_dir);
                }
            }
        }
        collect_godot_dir(&folder.join("Save"));
        collect_godot_dir(&folder.join("saves"));
        godot_saves.sort_by(|a, b| {
            let rank = |p: &Path| -> u8 {
                match p
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .as_deref()
                {
                    Some("tres") => 0,
                    Some("json") => 1,
                    Some("cfg") | Some("ini") => 2,
                    _ => 3,
                }
            };
            rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
        });
        godot_saves.dedup();
        let save_dir = godot_saves
            .first()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf);
        let exe_path = find_best_exe(folder, folder, Some(&snap));
        return GameEntry {
            name,
            folder: folder.to_path_buf(),
            engine: "Godot".to_string(),
            engine_label: if godot_saves.is_empty() {
                "Godot Engine".to_string()
            } else {
                "Godot (含存檔)".to_string()
            },
            exe_path,
            data_dir: Some(folder.to_path_buf()),
            save_dir,
            save_files: godot_saves,
            hook_supported: false,
            hook_installed: false,
            memory_scan_mode: "int32".to_string(),
            notes: "Godot 引擎：支援 .tres / .cfg / .json 存檔編輯與即時記憶體掃描".to_string(),
            cover_path: cached_cover,
            is_extra: false,
            library_root: PathBuf::new(),
            library_name: String::new(),
            added_ts,
            latest_save_ts,
        };
    }

    // 9. Kirikiri / KAG (.xp3)
    if snap.files.keys().any(|k| k.ends_with(".xp3")) {
        let save_dir = if snap.dirs.contains_key("savedata") {
            Some(folder.join("savedata"))
        } else if snap.dirs.contains_key("save") {
            Some(folder.join("save"))
        } else {
            None
        };
        let exe_path = find_best_exe(folder, folder, Some(&snap));
        return GameEntry {
            name,
            folder: folder.to_path_buf(),
            engine: "Kirikiri".to_string(),
            engine_label: "Kirikiri / KAG (.xp3)".to_string(),
            exe_path,
            data_dir: Some(folder.to_path_buf()),
            save_dir,
            save_files: Vec::new(),
            hook_supported: false,
            hook_installed: false,
            memory_scan_mode: "int32".to_string(),
            notes: "Kirikiri / KAG 引擎：請使用即時記憶體掃描與位址書籤".to_string(),
            cover_path: cached_cover,
            is_extra: false,
            library_root: PathBuf::new(),
            library_name: String::new(),
            added_ts,
            latest_save_ts: 0,
        };
    }

    // 10. Electron
    if let Some(res_dir) = snap.dirs.get("resources") {
        let has_electron_app = res_dir.join("app.asar").is_file()
            || res_dir.join("app").is_dir()
            || res_dir.join("default_app.asar").is_file();
        if has_electron_app
            && (snap.files.contains_key("v8_context_snapshot.bin")
                || snap.files.contains_key("icudtl.dat")
                || snap.files.contains_key("ffmpeg.dll"))
        {
            let exe_path = find_best_exe(folder, folder, Some(&snap));
            return GameEntry {
                name,
                folder: folder.to_path_buf(),
                engine: "Electron".to_string(),
                engine_label: "Electron (Chromium)".to_string(),
                exe_path,
                data_dir: Some(folder.to_path_buf()),
                save_dir: None,
                save_files: Vec::new(),
                hook_supported: false,
                hook_installed: false,
                memory_scan_mode: "double".to_string(),
                notes: "Electron 引擎：建議使用即時記憶體掃描（Double/Int32）與位址書籤"
                    .to_string(),
                cover_path: cached_cover,
                is_extra: false,
                library_root: PathBuf::new(),
                library_name: String::new(),
                added_ts,
                latest_save_ts: 0,
            };
        }
    }

    // 11. Japanese ADV (.pac + startup.exe, checking top-level and 1-level child dir)
    let adv_pac_root: Option<PathBuf> = if snap.files.contains_key("system.pac")
        || (snap.files.contains_key("voice.pac") && snap.files.contains_key("startup.exe"))
    {
        Some(folder.to_path_buf())
    } else {
        snap.dirs.values().find_map(|child| {
            if child.join("system.pac").is_file()
                || (child.join("voice.pac").is_file() && child.join("startup.exe").is_file())
            {
                Some(child.clone())
            } else {
                None
            }
        })
    };
    if let Some(pac_root) = adv_pac_root {
        let save_dir = if pac_root.join("save").is_dir() {
            Some(pac_root.join("save"))
        } else {
            None
        };
        let exe_path = find_best_exe(&pac_root, folder, Some(&snap));
        return GameEntry {
            name,
            folder: folder.to_path_buf(),
            engine: "ADV_PAC".to_string(),
            engine_label: "日式 ADV (.pac)".to_string(),
            exe_path,
            data_dir: Some(pac_root),
            save_dir,
            save_files: Vec::new(),
            hook_supported: false,
            hook_installed: false,
            memory_scan_mode: "int32".to_string(),
            notes: "日式 ADV 封包引擎：請使用即時記憶體掃描與位址書籤".to_string(),
            cover_path: cached_cover,
            is_extra: false,
            library_root: PathBuf::new(),
            library_name: String::new(),
            added_ts,
            latest_save_ts: 0,
        };
    }

    // 12. Clickteam Fusion / Win32 Standalone
    let exe_path = find_best_exe(folder, folder, Some(&snap));
    let has_exe = exe_path.is_some();
    GameEntry {
        name,
        folder: folder.to_path_buf(),
        engine: if has_exe {
            "Clickteam_Win32"
        } else {
            "Unknown"
        }
        .to_string(),
        engine_label: if has_exe {
            "Clickteam Fusion / Win32 動作遊戲"
        } else {
            "未知 / 非遊戲資料夾"
        }
        .to_string(),
        exe_path,
        data_dir: Some(folder.to_path_buf()),
        save_dir: Some(folder.to_path_buf()),
        save_files: Vec::new(),
        hook_supported: false,
        hook_installed: false,
        memory_scan_mode: "int32".to_string(),
        notes: "無獨立存檔之動作遊戲，支援即時記憶體掃描與鎖定 (鎖定良心=0 / 無限注意力)"
            .to_string(),
        cover_path: cached_cover,
        is_extra: false,
        library_root: PathBuf::new(),
        library_name: String::new(),
        added_ts,
        latest_save_ts: 0,
    }
}

pub fn library_display_name(root: &Path) -> String {
    root.file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| root.to_string_lossy().into_owned())
}

pub fn sort_game_entries(entries: &mut [GameEntry]) {
    entries.sort_by(|a, b| {
        engine_sort_order(&a.engine)
            .cmp(&engine_sort_order(&b.engine))
            .then_with(|| a.name.cmp(&b.name))
    });
}

pub fn normalize_bound_game_entry(entry: &mut GameEntry) {
    if entry.engine == "Unknown" {
        entry.engine = "Clickteam_Win32".to_string();
        entry.engine_label = "手動綁定遊戲 (可指定啟動檔 / 記憶體修改)".to_string();
    }
}

#[allow(dead_code)]
pub fn detect_bound_game(folder: &Path) -> Option<GameEntry> {
    if !folder.is_dir() {
        return None;
    }
    let mut entry = detect_single_game(folder);
    normalize_bound_game_entry(&mut entry);
    if entry.library_name.is_empty() {
        entry.library_root = folder.to_path_buf();
        entry.library_name = "手動綁定".to_string();
    }
    Some(entry)
}

struct ScanTask {
    folder: PathBuf,
    added_ts: Option<u64>,
    is_extra: bool,
    is_bound: bool,
    library_root: PathBuf,
    library_name: String,
}

fn collect_root_tasks(
    root_dir: &Path,
    bound_set: &HashSet<String>,
    seen_paths: &mut HashSet<String>,
    out: &mut Vec<ScanTask>,
) {
    const SKIP_NAMES: &[&str] = &[
        "cheat",
        "tool",
        "othertool",
        "backups",
        "core",
        "overlays",
        "__pycache__",
    ];
    let lib_name = library_display_name(root_dir);
    let Ok(rd) = fs::read_dir(root_dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if !entry_is_dir(&entry, &p) {
            continue;
        }
        let low = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if SKIP_NAMES.contains(&low.as_str()) {
            continue;
        }
        let key = normalize_path_key(&p);
        let is_bound = bound_set.contains(&key);
        if !seen_paths.insert(key) {
            continue;
        }
        let added_ts = entry.metadata().ok().map(|m| added_ts_from_meta(&m));
        out.push(ScanTask {
            folder: p,
            added_ts,
            is_extra: false,
            is_bound,
            library_root: root_dir.to_path_buf(),
            library_name: lib_name.clone(),
        });
    }
}

fn run_scan_tasks_parallel(tasks: Vec<ScanTask>, include_unity: bool) -> Vec<GameEntry> {
    if tasks.is_empty() {
        return Vec::new();
    }
    let cover_index = build_cover_index();
    let next_idx = AtomicUsize::new(0);
    let worker_count = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(4, 12)
        .min(tasks.len());

    let mut entries = thread::scope(|s| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let tasks_ref = &tasks;
            let idx_ref = &next_idx;
            let covers_ref = &cover_index;
            handles.push(s.spawn(move || {
                let mut local = Vec::new();
                loop {
                    let i = idx_ref.fetch_add(1, Ordering::Relaxed);
                    let Some(task) = tasks_ref.get(i) else {
                        break;
                    };
                    let folder_name = task
                        .folder
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Unknown");
                    let cover = lookup_cover_in_index(covers_ref, folder_name);
                    let mut entry =
                        detect_single_game_with_cover(&task.folder, cover, task.added_ts);
                    if task.is_extra {
                        entry.is_extra = true;
                        entry.library_root = task.library_root.clone();
                        entry.library_name = task.library_name.clone();
                        if entry.engine == "Unknown" {
                            entry.engine = "Clickteam_Win32".to_string();
                            entry.engine_label =
                                "手動加入遊戲 (可指定啟動檔 / 記憶體修改)".to_string();
                        }
                        local.push(entry);
                    } else if task.is_bound {
                        entry.is_extra = false;
                        entry.library_root = task.library_root.clone();
                        entry.library_name = task.library_name.clone();
                        normalize_bound_game_entry(&mut entry);
                        local.push(entry);
                    } else {
                        if entry.engine == "Unknown" {
                            continue;
                        }
                        if !include_unity && entry.engine == "Unity" {
                            continue;
                        }
                        entry.library_root = task.library_root.clone();
                        entry.library_name = task.library_name.clone();
                        local.push(entry);
                    }
                }
                local
            }));
        }
        let mut combined = Vec::with_capacity(tasks.len());
        for h in handles {
            if let Ok(part) = h.join() {
                combined.extend(part);
            }
        }
        combined
    });

    sort_game_entries(&mut entries);
    entries
}

/// Scan only the direct subfolders of a single library database root in parallel.
pub fn scan_single_library(root_dir: &Path, include_unity: bool) -> Vec<GameEntry> {
    let mut tasks = Vec::new();
    let mut seen_paths = HashSet::new();
    let bound_set = HashSet::new();
    collect_root_tasks(root_dir, &bound_set, &mut seen_paths, &mut tasks);
    run_scan_tasks_parallel(tasks, include_unity)
}

fn scan_libraries_inner(
    roots: &[PathBuf],
    bound_folders: &[PathBuf],
    extra_folders: &[PathBuf],
    include_unity: bool,
) -> Vec<GameEntry> {
    let mut tasks = Vec::new();
    let mut seen_paths = HashSet::new();
    let bound_set: HashSet<String> = bound_folders
        .iter()
        .map(|p| normalize_path_key(p))
        .filter(|k| !k.is_empty())
        .collect();

    for root in roots {
        collect_root_tasks(root, &bound_set, &mut seen_paths, &mut tasks);
    }

    for p in extra_folders {
        let key = normalize_path_key(p);
        if key.is_empty() || !seen_paths.insert(key) {
            continue;
        }
        let Ok(meta) = fs::metadata(p) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        tasks.push(ScanTask {
            folder: p.clone(),
            added_ts: Some(added_ts_from_meta(&meta)),
            is_extra: true,
            is_bound: false,
            library_root: p.clone(),
            library_name: "單獨加入".to_string(),
        });
    }

    for p in bound_folders {
        let key = normalize_path_key(p);
        if key.is_empty() || !seen_paths.insert(key) {
            continue;
        }
        let Ok(meta) = fs::metadata(p) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        tasks.push(ScanTask {
            folder: p.clone(),
            added_ts: Some(added_ts_from_meta(&meta)),
            is_extra: false,
            is_bound: true,
            library_root: p.clone(),
            library_name: "手動綁定".to_string(),
        });
    }

    run_scan_tasks_parallel(tasks, include_unity)
}

/// Scan all configured library database roots, standalone extra folders, and bound install folders in parallel.
pub fn scan_multiple_libraries_with_bound(
    roots: &[PathBuf],
    bound_folders: &[PathBuf],
    include_unity: bool,
) -> Vec<GameEntry> {
    let cfg = load_config();
    let extra_folders: Vec<PathBuf> = cfg
        .extra_game_folders
        .iter()
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    scan_libraries_inner(roots, bound_folders, &extra_folders, include_unity)
}

/// Scan all configured library database roots plus standalone extra game folders in parallel.
pub fn scan_multiple_libraries(roots: &[PathBuf], include_unity: bool) -> Vec<GameEntry> {
    scan_multiple_libraries_with_bound(roots, &[], include_unity)
}

pub fn scan_hgame_library(root_dir: &Path, include_unity: bool) -> Vec<GameEntry> {
    scan_multiple_libraries(&[root_dir.to_path_buf()], include_unity)
}

fn engine_sort_order(eng: &str) -> u8 {
    match eng {
        "RMMZ" => 1,
        "RMMV" => 2,
        "RGSS1" => 3,
        "RGSS3" => 4,
        "TyranoScript" => 5,
        "Flash_SOL" => 6,
        "WolfRPG" => 7,
        "Clickteam_Win32" => 8,
        "Unity_ES3" => 9,
        "Unity" => 10,
        _ => 99,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "hgame_manager_scan_test_{tag}_{}_{}",
            std::process::id(),
            system_time_to_unix(SystemTime::now())
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn detect_fast_paths_rmmz_rmmv_rgss_and_unity() {
        let root = temp_test_dir("engines");

        // RMMZ
        let mz = root.join("GameMZ");
        fs::create_dir_all(mz.join("data")).unwrap();
        fs::create_dir_all(mz.join("save")).unwrap();
        fs::write(mz.join("data").join("System.json"), b"{}").unwrap();
        fs::write(mz.join("save").join("file1.rmmzsave"), b"{}").unwrap();
        fs::write(mz.join("Game.exe"), b"MZ").unwrap();
        let emz = detect_single_game(&mz);
        assert_eq!(emz.engine, "RMMZ");
        assert_eq!(emz.save_files.len(), 1);
        assert!(emz.exe_path.is_some());

        // RMMV
        let mv = root.join("GameMV");
        fs::create_dir_all(mv.join("www").join("data")).unwrap();
        fs::create_dir_all(mv.join("www").join("save")).unwrap();
        fs::write(mv.join("www").join("data").join("System.json"), b"{}").unwrap();
        fs::write(mv.join("www").join("save").join("file1.rpgsave"), b"{}").unwrap();
        let emv = detect_single_game(&mv);
        assert_eq!(emv.engine, "RMMV");
        assert_eq!(emv.save_files.len(), 1);

        // RGSS3
        let rgss = root.join("GameRGSS3");
        fs::create_dir_all(rgss.join("System")).unwrap();
        fs::create_dir_all(rgss.join("Data")).unwrap();
        fs::write(rgss.join("System").join("RGSS301.dll"), b"").unwrap();
        fs::write(rgss.join("Data").join("Scripts.rvdata2"), b"stub").unwrap();
        fs::write(rgss.join("Save01.rvdata2"), b"stub").unwrap();
        let erg = detect_single_game(&rgss);
        assert_eq!(erg.engine, "RGSS3");
        assert_eq!(erg.save_files.len(), 1);
        assert!(!erg.hook_installed);

        // Unity
        let uni = root.join("GameUnity");
        fs::create_dir_all(uni.join("MyGame_Data")).unwrap();
        fs::write(uni.join("UnityPlayer.dll"), b"").unwrap();
        fs::write(
            uni.join("MyGame_Data").join("app.info"),
            b"Bad\nMissingGame",
        )
        .unwrap();
        let euni = detect_single_game(&uni);
        assert_eq!(euni.engine, "Unity");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn library_cache_serialization_and_version_check() {
        let root = temp_test_dir("cache");
        let cache_path = root.join("library_cache.json");

        let sample = GameEntry {
            name: "SampleGame".to_string(),
            folder: root.join("SampleGame"),
            engine: "RMMZ".to_string(),
            engine_label: "RPG Maker MZ".to_string(),
            exe_path: None,
            data_dir: None,
            save_dir: None,
            save_files: Vec::new(),
            hook_supported: true,
            hook_installed: false,
            memory_scan_mode: "double".to_string(),
            notes: String::new(),
            cover_path: None,
            is_extra: false,
            library_root: root.clone(),
            library_name: "Root".to_string(),
            added_ts: 1234,
            latest_save_ts: 5678,
        };
        let payload = LibraryCacheFile {
            version: LIBRARY_CACHE_VERSION,
            entries: vec![sample],
        };
        let raw = serde_json::to_vec(&payload).unwrap();
        atomic_write(&cache_path, &raw).unwrap();
        let parsed: LibraryCacheFile =
            serde_json::from_slice(&fs::read(&cache_path).unwrap()).unwrap();
        assert_eq!(parsed.version, LIBRARY_CACHE_VERSION);
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(parsed.entries[0].name, "SampleGame");

        let mismatch = serde_json::json!({"version": 999, "entries": []});
        let parsed_bad: LibraryCacheFile = serde_json::from_value(mismatch).unwrap();
        assert_ne!(parsed_bad.version, LIBRARY_CACHE_VERSION);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cheat_config_parses_catalog_path_overrides_and_bound_folder_normalizes_unknown() {
        let json_cfg = r#"{
          "library_roots": ["C:/Games"],
          "extra_game_folders": ["D:/Extra/G1"],
          "catalog_csv_path": "C:/Demo/Catalog/game_catalog.csv",
          "catalog_md_path": "C:/Demo/Catalog/game_catalog.md"
        }"#;
        let parsed: CheatConfig = serde_json::from_str(json_cfg).expect("parse CheatConfig");
        assert_eq!(parsed.catalog_csv_path, "C:/Demo/Catalog/game_catalog.csv");
        assert_eq!(parsed.catalog_md_path, "C:/Demo/Catalog/game_catalog.md");

        // Also verify alias deserialization (`curated_catalog_csv_path` / `curated_catalog_md_path`)
        let alias_cfg = r#"{
          "curated_catalog_csv_path": "C:/list.csv",
          "curated_catalog_md_path": "C:/list.md"
        }"#;
        let parsed_alias: CheatConfig = serde_json::from_str(alias_cfg).expect("parse alias");
        assert_eq!(parsed_alias.catalog_csv_path, "C:/list.csv");
        assert_eq!(parsed_alias.catalog_md_path, "C:/list.md");

        // Bound folder outside library_roots with no exe ("Unknown") normalizes to Clickteam_Win32
        let dir = temp_test_dir("bound_unknown");
        let root_dir = dir.join("LibraryRoot");
        let bound_dir = dir.join("BoundOutside");
        fs::create_dir_all(&root_dir).unwrap();
        fs::create_dir_all(&bound_dir).unwrap();

        let scanned =
            scan_libraries_inner(&[root_dir], std::slice::from_ref(&bound_dir), &[], false);
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].folder, bound_dir);
        assert_eq!(scanned[0].engine, "Clickteam_Win32");
        assert_eq!(scanned[0].library_name, "手動綁定");
        assert!(!scanned[0].is_extra);

        let bound_direct = detect_bound_game(&bound_dir).expect("detect_bound_game");
        assert_eq!(bound_direct.engine, "Clickteam_Win32");

        // Bound "Unknown"-engine subfolder INSIDE library_roots is also preserved as Clickteam_Win32
        let bound_inside = dir.join("LibraryRoot").join("BoundInsideUnknown");
        fs::create_dir_all(&bound_inside).unwrap();
        let scanned_inside = scan_libraries_inner(
            &[dir.join("LibraryRoot")],
            std::slice::from_ref(&bound_inside),
            &[],
            false,
        );
        assert_eq!(scanned_inside.len(), 1);
        assert_eq!(scanned_inside[0].folder, bound_inside);
        assert_eq!(scanned_inside[0].engine, "Clickteam_Win32");
        assert_eq!(scanned_inside[0].library_name, "LibraryRoot");
        assert!(!scanned_inside[0].is_extra);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_filter_presets_backward_compat_and_roundtrip() {
        // Legacy cheat_config.json without filter_presets loads seamlessly
        let legacy_json = r#"{
          "library_roots": ["C:/Games"],
          "sort_by": "name",
          "sort_asc": true
        }"#;
        let legacy_cfg: CheatConfig = serde_json::from_str(legacy_json).expect("legacy parse");
        assert!(legacy_cfg.filter_presets.is_empty());

        // Empty filter_presets is omitted on serialization
        let serialized_legacy = serde_json::to_string(&legacy_cfg).expect("serialize legacy");
        assert!(!serialized_legacy.contains("filter_presets"));

        // Populated preset round-trips cleanly
        let preset = SavedFilterPreset {
            name: "已安裝高分 RPG".to_string(),
            install_filter: "installed".to_string(),
            source_filter: "DLsite".to_string(),
            collection_filter: "精選".to_string(),
            rating_filter: "4+".to_string(),
            played_filter: "played".to_string(),
            engine_filter: "RMMZ".to_string(),
            tags: vec!["RPG".to_string(), "純愛".to_string()],
            search_query: "勇者".to_string(),
        };
        let cfg = CheatConfig {
            filter_presets: vec![preset.clone()],
            ..legacy_cfg
        };
        let encoded = serde_json::to_string_pretty(&cfg).expect("serialize preset");
        let decoded: CheatConfig = serde_json::from_str(&encoded).expect("deserialize preset");
        assert_eq!(decoded.filter_presets, vec![preset]);

        // Partial preset JSON fills missing fields via serde(default)
        let partial_json = r#"{"filter_presets":[{"name":"快速檢視"}]}"#;
        let partial: CheatConfig = serde_json::from_str(partial_json).expect("parse partial");
        assert_eq!(partial.filter_presets.len(), 1);
        assert_eq!(partial.filter_presets[0].name, "快速檢視");
        assert!(partial.filter_presets[0].tags.is_empty());
        assert!(partial.filter_presets[0].search_query.is_empty());
    }

    #[test]
    fn le_proc_path_backward_compat_and_roundtrip() {
        let legacy_json = r#"{"library_roots":["C:/Games"]}"#;
        let legacy_cfg: CheatConfig = serde_json::from_str(legacy_json).expect("legacy parse");
        assert!(legacy_cfg.le_proc_path.is_empty());

        let serialized_empty = serde_json::to_string(&legacy_cfg).expect("serialize empty");
        assert!(!serialized_empty.contains("le_proc_path"));

        let cfg = CheatConfig {
            le_proc_path: r"C:\Tools\LocaleEmulator\LEProc.exe".to_string(),
            ..legacy_cfg
        };
        let encoded = serde_json::to_string_pretty(&cfg).expect("serialize le_proc_path");
        let decoded: CheatConfig =
            serde_json::from_str(&encoded).expect("deserialize le_proc_path");
        assert_eq!(decoded.le_proc_path, r"C:\Tools\LocaleEmulator\LEProc.exe");
    }
}
