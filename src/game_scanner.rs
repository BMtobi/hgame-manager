//! Automatic Game Library Scanner & Multi-Engine Detector.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::backup::{app_root, atomic_write, backup_corrupt_file};
use crate::cover_manager::find_existing_cover_path;
use crate::live_hook::is_live_hook_installed;
use crate::save_sol::find_lostlife_sol_files;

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
}

pub fn load_sort_pref() -> (String, Option<bool>) {
    let cfg = load_config();
    (cfg.sort_by, cfg.sort_asc)
}

pub fn save_sort_pref(sort_by: &str, sort_asc: bool) {
    let mut cfg = load_config();
    cfg.sort_by = sort_by.to_string();
    cfg.sort_asc = Some(sort_asc);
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

pub fn find_default_hgame_root() -> PathBuf {
    let cfg = load_config();
    if !cfg.hgame_root.is_empty() {
        let saved = PathBuf::from(&cfg.hgame_root);
        if saved.exists() && saved.is_dir() {
            return saved;
        }
    }
    let fallback = app_root()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(app_root);
    if fallback.exists() && fallback.is_dir() {
        return fallback;
    }
    app_root()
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

#[derive(Debug, Clone)]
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

fn system_time_to_unix(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn folder_added_ts(folder: &Path) -> u64 {
    let Ok(meta) = fs::metadata(folder) else {
        return 0;
    };
    meta.created()
        .or_else(|_| meta.modified())
        .map(system_time_to_unix)
        .unwrap_or(0)
}

fn latest_files_mtime(files: &[PathBuf]) -> u64 {
    files
        .iter()
        .filter_map(|p| fs::metadata(p).ok()?.modified().ok())
        .map(system_time_to_unix)
        .max()
        .unwrap_or(0)
}

fn list_files_with_ext(dir: &Path, ext_no_dot: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
                    if ext.eq_ignore_ascii_case(ext_no_dot) {
                        out.push(p);
                    }
                }
            }
        }
    }
    out.sort();
    out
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

fn find_best_exe(primary_dir: &Path, fallback_dir: &Path) -> Option<PathBuf> {
    for dir in [primary_dir, fallback_dir] {
        let game_exe = dir.join("Game.exe");
        if game_exe.exists() {
            return Some(game_exe);
        }
        let game_lower = dir.join("game.exe");
        if game_lower.exists() {
            return Some(game_lower);
        }
    }
    for dir in [primary_dir, fallback_dir] {
        let mut exes: Vec<PathBuf> = list_files_with_ext(dir, "exe")
            .into_iter()
            .filter(|p| {
                let low = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                !is_helper_exe(&low)
            })
            .collect();
        if !exes.is_empty() {
            exes.sort_by_key(|p| {
                let low = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if low == "nw.exe" {
                    1
                } else {
                    0
                }
            });
            return exes.into_iter().next();
        }
    }
    // Depth-4 search inside fallback_dir
    for entry in WalkDir::new(fallback_dir)
        .max_depth(4)
        .into_iter()
        .filter_entry(|e| {
            let n = e.file_name().to_string_lossy();
            n != "_orig_backup" && n != "node_modules"
        })
        .flatten()
    {
        let p = entry.path();
        if p.is_file() {
            if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
                if ext.eq_ignore_ascii_case("exe") {
                    let low = p
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if !is_helper_exe(&low) {
                        return Some(p.to_path_buf());
                    }
                }
            }
        }
    }
    None
}

fn collect_nested_game_roots(folder: &Path) -> Vec<PathBuf> {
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
        "swiftshader",
        "www",
        "save",
        "tyrano",
    ];
    let mut dirs = Vec::new();
    for entry in WalkDir::new(folder)
        .max_depth(3)
        .into_iter()
        .filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            if !e.file_type().is_dir() {
                return false;
            }
            let low = e.file_name().to_string_lossy().to_ascii_lowercase();
            !SKIP_SUBDIRS.contains(&low.as_str())
        })
        .flatten()
    {
        if entry.file_type().is_dir() {
            dirs.push(entry.into_path());
        }
    }
    dirs
}

pub fn detect_single_game(folder: &Path) -> GameEntry {
    let mut entry = detect_single_game_inner(folder);
    entry.added_ts = folder_added_ts(folder);
    entry.latest_save_ts = latest_files_mtime(&entry.save_files);
    entry
}

fn detect_single_game_inner(folder: &Path) -> GameEntry {
    let name = folder
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown")
        .to_string();
    let cached_cover = find_existing_cover_path(&name);

    // 1. TyranoScript
    for cand in [folder.to_path_buf(), folder.join("中国版_本体")] {
        if cand.join("tyrano").exists() && cand.join("data").join("scenario").exists() {
            let exe = find_best_exe(&cand, folder);
            let savs = list_files_with_ext(&cand, "sav");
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
                hook_installed: is_live_hook_installed(folder),
                memory_scan_mode: "double".to_string(),
                notes: "支援 F10 遊戲內即時修改器面板 + .sav 存檔變數/CG全開修改".to_string(),
                cover_path: cached_cover,
                is_extra: false,
                library_root: PathBuf::new(),
                library_name: String::new(),
                added_ts: 0,
                latest_save_ts: 0,
            };
        }
    }

    // 2. RPG Maker MV / MZ
    for sub in collect_nested_game_roots(folder) {
        let www_data = sub.join("www").join("data").join("System.json");
        let mz_data = sub.join("data").join("System.json");
        if mz_data.exists() || www_data.exists() {
            let is_mz = mz_data.exists() && !sub.join("www").exists();
            let data_dir = if is_mz {
                mz_data.parent().map(Path::to_path_buf)
            } else {
                www_data.parent().map(Path::to_path_buf)
            };
            let save_dir = if is_mz {
                sub.join("save")
            } else {
                sub.join("www").join("save")
            };
            let ext = if is_mz { "rmmzsave" } else { "rpgsave" };
            let savs = if save_dir.exists() {
                list_files_with_ext(&save_dir, ext)
            } else {
                Vec::new()
            };
            let exe = find_best_exe(&sub, folder);
            return GameEntry {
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
                data_dir,
                save_dir: Some(save_dir),
                save_files: savs,
                hook_supported: true,
                hook_installed: is_live_hook_installed(folder),
                memory_scan_mode: "double".to_string(),
                notes: "支援 F10 遊戲內懸浮修改器 (金錢/穿牆/無敵/變速/道具/變數/開關) + 存檔修改"
                    .to_string(),
                cover_path: cached_cover,
                is_extra: false,
                library_root: PathBuf::new(),
                library_name: String::new(),
                added_ts: 0,
                latest_save_ts: 0,
            };
        }
    }

    // 3. RPG Maker XP / VX / VX Ace (RGSS)
    for sub in [
        folder.to_path_buf(),
        folder.join("Game"),
        folder.join("Game 簡体字"),
    ] {
        let has_rgss1 = sub.join("RGSS103J.dll").exists()
            || sub.join("Data").join("System.rxdata").exists()
            || sub.join("Game.rgssad").exists();
        let has_rgss3 = sub.join("System").join("RGSS301.dll").exists()
            || sub.join("System").join("RGSS300.dll").exists()
            || sub.join("Game.rgss3a").exists();
        if has_rgss1 || has_rgss3 {
            let eng = if has_rgss1 { "RGSS1" } else { "RGSS3" };
            let label = if has_rgss1 {
                "RPG Maker XP (RGSS1)"
            } else {
                "RPG Maker VX Ace (RGSS3)"
            };
            let save_ext = if has_rgss1 { "rxdata" } else { "rvdata2" };
            let save_dir = if sub.join("Save").exists() {
                sub.join("Save")
            } else {
                sub.clone()
            };
            let savs: Vec<PathBuf> = list_files_with_ext(&save_dir, save_ext)
                .into_iter()
                .filter(|p| {
                    p.file_stem()
                        .and_then(|s| s.to_str())
                        .map(|s| s.to_ascii_lowercase().starts_with("save"))
                        .unwrap_or(false)
                })
                .collect();
            let exe = find_best_exe(&sub, folder);
            let hook_ok = sub.join("Patch").join("patch1.rb").exists()
                || sub.join("Data").join("Scripts.rxdata").exists()
                || sub.join("Data").join("Scripts.rvdata2").exists()
                || sub.join("Game.rgss3a").exists()
                || sub.join("Game.rgssad").exists();
            let data_dir = if sub.join("Data").exists() {
                sub.join("Data")
            } else {
                sub.clone()
            };
            let notes = if hook_ok {
                "支援存檔讀寫 (含加密包內變數/道具名解析) + RGSS Fixnum (2x+1) 即時記憶體修改 + 遊戲內熱鍵外掛"
            } else {
                "支援存檔讀寫 (含加密包內變數/道具名解析) + RGSS Fixnum (2x+1) 即時記憶體修改"
            };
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
                hook_installed: is_live_hook_installed(folder),
                memory_scan_mode: "rgss_fixnum".to_string(),
                notes: notes.to_string(),
                cover_path: cached_cover,
                is_extra: false,
                library_root: PathBuf::new(),
                library_name: String::new(),
                added_ts: 0,
                latest_save_ts: 0,
            };
        }
    }

    // 4. Wolf RPG Editor
    if folder.join("Data").join("BasicData").exists() || folder.join("GuruguruSMF4.dll").exists() {
        let save_dir = if folder.join("Save").exists() {
            folder.join("Save")
        } else {
            folder.join("Data").join("Save")
        };
        let savs = if save_dir.exists() {
            list_files_with_ext(&save_dir, "sav")
        } else {
            Vec::new()
        };
        let exe = folder.join("Game.exe");
        return GameEntry {
            name,
            folder: folder.to_path_buf(),
            engine: "WolfRPG".to_string(),
            engine_label: "Wolf RPG Editor".to_string(),
            exe_path: exe.exists().then_some(exe),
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
            added_ts: 0,
            latest_save_ts: 0,
        };
    }

    // 5. Flash / Adobe AIR (LostLife)
    if folder.join("LostLife_1.52.swf").exists() || folder.join("LostLife_1.52.exe").exists() {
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
        let exe = folder.join("LostLife_1.52.exe");
        return GameEntry {
            name,
            folder: folder.to_path_buf(),
            engine: "Flash_SOL".to_string(),
            engine_label: "Adobe AIR / Flash (.sol)".to_string(),
            exe_path: exe.exists().then_some(exe),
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
            added_ts: 0,
            latest_save_ts: 0,
        };
    }

    // 6. Unity / Unity EasySave3
    let mut has_unity = name.ends_with("_Data_ch");
    if !has_unity {
        if let Ok(rd) = fs::read_dir(folder) {
            for entry in rd.flatten() {
                let fname = entry.file_name().to_string_lossy().to_string();
                if fname.ends_with("_Data") || fname.eq_ignore_ascii_case("UnityPlayer.dll") {
                    has_unity = true;
                    break;
                }
            }
        }
    }
    if !has_unity {
        for entry in WalkDir::new(folder).max_depth(3).into_iter().flatten() {
            let fname = entry.file_name().to_string_lossy();
            if fname.eq_ignore_ascii_case("UnityPlayer.dll")
                || (entry.depth() <= 2 && entry.file_type().is_dir() && fname.ends_with("_Data"))
            {
                has_unity = true;
                break;
            }
        }
    }

    if has_unity {
        let mut es3_files = Vec::new();
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let locallow = PathBuf::from(profile).join("AppData").join("LocalLow");
            for entry in WalkDir::new(folder).max_depth(4).into_iter().flatten() {
                if entry.file_name().to_string_lossy() == "app.info" {
                    if let Ok(txt) = fs::read_to_string(entry.path()) {
                        let lines: Vec<&str> = txt
                            .lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .collect();
                        if lines.len() >= 2 {
                            let ll_dir = locallow.join(lines[0]).join(lines[1]);
                            if ll_dir.exists() {
                                for f in WalkDir::new(&ll_dir).max_depth(3).into_iter().flatten() {
                                    if f.file_type().is_file() {
                                        if let Some(ext) =
                                            f.path().extension().and_then(|s| s.to_str())
                                        {
                                            if ext.eq_ignore_ascii_case("es3")
                                                || ext.eq_ignore_ascii_case("json")
                                            {
                                                es3_files.push(f.path().to_path_buf());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let exe_path = find_best_exe(folder, folder);

        if !es3_files.is_empty() {
            let save_dir = es3_files[0].parent().map(Path::to_path_buf);
            return GameEntry {
                name,
                folder: folder.to_path_buf(),
                engine: "Unity_ES3".to_string(),
                engine_label: "Unity (EasySave3 可改存檔)".to_string(),
                exe_path,
                data_dir: Some(folder.to_path_buf()),
                save_dir,
                save_files: es3_files,
                hook_supported: false,
                hook_installed: false,
                memory_scan_mode: "int32".to_string(),
                notes: "偵測到明文 EasySave3 (.es3) 存檔，可直接修改數值與一鍵解鎖全 CG 旗標"
                    .to_string(),
                cover_path: cached_cover,
                is_extra: false,
                library_root: PathBuf::new(),
                library_name: String::new(),
                added_ts: 0,
                latest_save_ts: 0,
            };
        }
        return GameEntry {
            name,
            folder: folder.to_path_buf(),
            engine: "Unity".to_string(),
            engine_label: "Unity (略過/僅即時記憶體)".to_string(),
            exe_path,
            data_dir: Some(folder.to_path_buf()),
            save_dir: None,
            save_files: Vec::new(),
            hook_supported: false,
            hook_installed: false,
            memory_scan_mode: "int32".to_string(),
            notes: "Unity 遊戲 (依需求預設略過複雜注入，仍可使用通用記憶體掃描器)".to_string(),
            cover_path: cached_cover,
            is_extra: false,
            library_root: PathBuf::new(),
            library_name: String::new(),
            added_ts: 0,
            latest_save_ts: 0,
        };
    }

    // 7. Clickteam Fusion / Win32 Standalone
    let exe_path = find_best_exe(folder, folder);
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
        added_ts: 0,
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

/// Scan only the direct subfolders of a single library database root.
pub fn scan_single_library(root_dir: &Path, include_unity: bool) -> Vec<GameEntry> {
    let skip_names = [
        "cheat",
        "tool",
        "othertool",
        "backups",
        "core",
        "overlays",
        "__pycache__",
    ];
    let lib_name = library_display_name(root_dir);
    let mut dirs = Vec::new();
    if root_dir.exists() {
        if let Ok(rd) = fs::read_dir(root_dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    let low = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if !skip_names.contains(&low.as_str()) {
                        dirs.push(p);
                    }
                }
            }
        }
    }
    dirs.sort();

    let mut entries = Vec::new();
    for sub in dirs {
        let mut entry = detect_single_game(&sub);
        if entry.engine == "Unknown" {
            continue;
        }
        if !include_unity && entry.engine == "Unity" {
            continue;
        }
        entry.library_root = root_dir.to_path_buf();
        entry.library_name = lib_name.clone();
        entries.push(entry);
    }
    sort_game_entries(&mut entries);
    entries
}

/// Scan all configured library database roots plus standalone extra game folders.
pub fn scan_multiple_libraries(roots: &[PathBuf], include_unity: bool) -> Vec<GameEntry> {
    let mut entries = Vec::new();
    let mut seen_paths = std::collections::HashSet::new();

    for root in roots {
        for entry in scan_single_library(root, include_unity) {
            let key = entry.folder.to_string_lossy().to_ascii_lowercase();
            if seen_paths.insert(key) {
                entries.push(entry);
            }
        }
    }

    // Also load manually added standalone game folders
    let cfg = load_config();
    for raw_extra in cfg.extra_game_folders {
        let p = PathBuf::from(&raw_extra);
        if !p.exists() || !p.is_dir() {
            continue;
        }
        let key = p.to_string_lossy().to_ascii_lowercase();
        if !seen_paths.insert(key) {
            continue;
        }
        let mut entry = detect_single_game(&p);
        entry.is_extra = true;
        entry.library_root = p.clone();
        entry.library_name = "單獨加入".to_string();
        if entry.engine == "Unknown" {
            entry.engine = "Clickteam_Win32".to_string();
            entry.engine_label = "手動加入遊戲 (可指定啟動檔 / 記憶體修改)".to_string();
        }
        entries.push(entry);
    }

    sort_game_entries(&mut entries);
    entries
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
