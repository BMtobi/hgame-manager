//! One-click Installer & Uninstaller for the In-Game Live Cheat Overlay (NW.js, RGSS & Unity Mono).
//!
//! Includes backward-compatible detection, upgrade, and clean uninstall support for previously
//! installed legacy (`mtool_*` / `MToolUnityOverlay.dll`) hook files in existing game folders.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::write::ZlibEncoder;
use flate2::Compression;
use regex::Regex;
use serde_json::{json, Value};

use walkdir::WalkDir;

use crate::backup::{app_root, atomic_write, create_save_backup, restore_original_backup};
use crate::error::{CheatError, CheatResult};
use crate::rb_marshal::{decode_ruby_bytes, MarshalDoc, RubyVal};
use crate::rgss_archive::read_rgss_archive;

const NWJS_JS_NAME: &str = "live_nwjs_overlay.js";
const HTML_TAG: &str = r#"<script src="live_nwjs_overlay.js"></script>"#;
const RGSS_HOOK_RB_NAME: &str = "live_rgss_hook.rb";
const RGSS_HOOK_START_MARKER: &str = "LIVE_RGSS_CHEAT_HOOK_START";
const RGSS_MARSHAL_NAME: &str = "Live_Cheat_Hook";
const RGSS_SCRIPTS_STEM: &str = "Scripts_live";
const UNITY_DLL_NAME: &str = "LiveUnityOverlay.dll";
const UNITY_CS_NAME: &str = "LiveUnityOverlay.cs";
const NWJS_STATE_FILE: &str = ".live_state.json";
const NWJS_CMD_PREFIX: &str = ".live_cmd_";
const RGSS_STATE_FILE: &str = ".live_rgss_state.json";
const RGSS_CMD_PREFIX: &str = ".live_rgss_cmd_";

// Backward-compatible legacy hook identifiers for detection, upgrade, and clean uninstall.
const LEGACY_NWJS_JS_NAME: &str = "mtool_nwjs_overlay.js";
const LEGACY_HTML_TAG: &str = r#"<script src="mtool_nwjs_overlay.js"></script>"#;
const LEGACY_RGSS_HOOK_START_MARKER: &str = "MTOOL_RGSS_CHEAT_HOOK_START";
const LEGACY_RGSS_MARSHAL_NAME: &str = "MTool_Cheat_Hook";
const LEGACY_RGSS_SCRIPTS_STEM: &str = "Scripts_mtool";
const LEGACY_UNITY_DLL_NAME: &str = "MToolUnityOverlay.dll";
const LEGACY_NWJS_STATE_FILE: &str = ".mtool_live_state.json";
const LEGACY_NWJS_CMD_PREFIX: &str = ".mtool_live_cmd_";
const LEGACY_RGSS_STATE_FILE: &str = ".mtool_rgss_state.json";
const LEGACY_RGSS_CMD_PREFIX: &str = ".mtool_rgss_cmd_";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RgssHookKind {
    RubyFile,
    ScriptsMarshal,
    RgssArchive,
}

fn decode_utf8_or_sjis(raw: &[u8]) -> (String, bool) {
    match std::str::from_utf8(raw) {
        Ok(s) => (s.to_string(), false),
        Err(_) => {
            let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(raw);
            (cow.into_owned(), true)
        }
    }
}

fn encode_utf8_or_sjis(text: &str, use_sjis: bool) -> Vec<u8> {
    if use_sjis {
        let (cow, _, _) = encoding_rs::SHIFT_JIS.encode(text);
        cow.into_owned()
    } else {
        text.as_bytes().to_vec()
    }
}

fn patch_game_ini_bytes(ini_raw: &[u8], ext: &str) -> Vec<u8> {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)Scripts\s*=\s*Data[\\/]+Scripts(?:_live|_mtool)?\.(rvdata2|rvdata|rxdata)")
            .expect("valid Game.ini Scripts regex")
    });
    let (ini_text, was_sjis) = decode_utf8_or_sjis(ini_raw);
    let ini_mod = re
        .replace(
            &ini_text,
            format!(r"Scripts=Data\{RGSS_SCRIPTS_STEM}.{ext}"),
        )
        .into_owned();
    encode_utf8_or_sjis(&ini_mod, was_sjis)
}

fn parse_live_state_summary(text: &str) -> String {
    let val: Value = serde_json::from_str(text).unwrap_or_else(|_| json!({}));

    let gold = val.get("gold").and_then(Value::as_i64);
    let exp_mult = val
        .get("exp_mult")
        .or_else(|| val.get("expMult"))
        .and_then(Value::as_f64);
    let gold_mult = val
        .get("gold_mult")
        .or_else(|| val.get("goldMult"))
        .and_then(Value::as_f64);
    let god_mode = val
        .get("god_mode")
        .or_else(|| val.get("godMode"))
        .and_then(Value::as_bool);
    let no_clip = val
        .get("no_clip")
        .or_else(|| val.get("noClip"))
        .and_then(Value::as_bool);
    let speed_mult = val
        .get("speed_mult")
        .or_else(|| val.get("speedMult"))
        .and_then(Value::as_f64);
    let no_encounter = val
        .get("no_encounter")
        .or_else(|| val.get("noEncounter"))
        .and_then(Value::as_bool);

    let mut parts = Vec::new();
    if let Some(g) = gold {
        parts.push(format!("金錢: {g}"));
    }
    if let Some(em) = exp_mult {
        parts.push(format!("EXP倍率: {em}x"));
    }
    if let Some(gm) = gold_mult {
        parts.push(format!("金錢倍率: {gm}x"));
    }
    if let Some(sm) = speed_mult {
        if (sm - 1.0).abs() > f64::EPSILON {
            parts.push(format!("倍速: {sm}x"));
        }
    }
    if let Some(god) = god_mode {
        parts.push(format!("無敵: {}", if god { "開" } else { "關" }));
    }
    if let Some(nc) = no_clip {
        parts.push(format!("穿牆: {}", if nc { "開" } else { "關" }));
    }
    if let Some(ne) = no_encounter {
        if ne {
            parts.push("遇敵: 關".to_string());
        }
    }
    if let Some(scene) = val.get("scene").and_then(Value::as_str) {
        if !scene.is_empty() {
            parts.push(format!("場景: {scene}"));
        }
    }
    parts.join(" | ")
}

fn overlay_js_src() -> PathBuf {
    app_root().join("overlays").join(NWJS_JS_NAME)
}

fn rgss_hook_src() -> PathBuf {
    app_root().join("overlays").join(RGSS_HOOK_RB_NAME)
}

fn unity_overlay_dll_src() -> PathBuf {
    app_root().join("overlays").join(UNITY_DLL_NAME)
}

/// Returns true only when `overlays/LiveUnityOverlay.dll` is present and ready to deploy.
pub fn is_unity_overlay_available() -> bool {
    unity_overlay_dll_src().is_file()
}

/// Fast Unity Mono root finder (locates directory containing `*_Data/Managed/Assembly-CSharp.dll`).
pub fn find_unity_mono_root(game_dir: &Path) -> Option<PathBuf> {
    for entry in WalkDir::new(game_dir)
        .min_depth(1)
        .max_depth(3)
        .into_iter()
        .filter_entry(|e| {
            let l = e.file_name().to_string_lossy().to_ascii_lowercase();
            !matches!(
                l.as_str(),
                "_orig_backup"
                    | "monobleedingedge"
                    | "il2cpp_data"
                    | "streamingassets"
                    | "node_modules"
            )
        })
        .flatten()
    {
        if entry.file_type().is_dir() {
            let l = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if l.ends_with("_data")
                && entry
                    .path()
                    .join("Managed")
                    .join("Assembly-CSharp.dll")
                    .is_file()
            {
                if let Some(root) = entry.path().parent() {
                    if !root.join("GameAssembly.dll").is_file() {
                        return Some(root.to_path_buf());
                    }
                }
            }
        }
    }
    None
}

/// Zero-overhead check whether the Unity Mono BepInEx overlay plugin (current or legacy) is installed in `unity_root`.
pub fn is_unity_hook_installed_in(unity_root: &Path) -> bool {
    let plugins = unity_root.join("BepInEx").join("plugins");
    plugins.join(UNITY_DLL_NAME).is_file() || plugins.join(LEGACY_UNITY_DLL_NAME).is_file()
}

fn is_legacy_unity_only_in(unity_root: &Path) -> bool {
    let plugins = unity_root.join("BepInEx").join("plugins");
    !plugins.join(UNITY_DLL_NAME).is_file() && plugins.join(LEGACY_UNITY_DLL_NAME).is_file()
}

pub fn find_nwjs_index_html(game_dir: &Path) -> Option<PathBuf> {
    // Fast path: check fixed well-known locations first without walking the directory tree
    let fixed = [
        game_dir.join("www").join("index.html"),
        game_dir.join("index.html"),
        game_dir.join("Game").join("www").join("index.html"),
        game_dir.join("GameData").join("index.html"),
        game_dir.join("data").join("www").join("index.html"),
        game_dir.join("中国版_本体").join("index.html"),
    ];
    if let Some(found) = fixed.into_iter().find(|c| c.exists()) {
        return Some(found);
    }
    for entry in WalkDir::new(game_dir)
        .max_depth(4)
        .into_iter()
        .filter_entry(|e| {
            let low = e.file_name().to_string_lossy().to_ascii_lowercase();
            !matches!(
                low.as_str(),
                "_orig_backup" | "node_modules" | "locales" | "audio" | "img" | "js" | "fonts"
            )
        })
        .flatten()
    {
        if entry.file_type().is_file()
            && entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case("index.html")
        {
            return Some(entry.into_path());
        }
    }
    None
}

pub fn find_rgss_hook_target(game_dir: &Path) -> Option<(RgssHookKind, PathBuf)> {
    for sub in [
        game_dir.to_path_buf(),
        game_dir.join("Game"),
        game_dir.join("Game 簡体字"),
    ] {
        let patch_rb = sub.join("Patch").join("patch1.rb");
        if patch_rb.exists() {
            return Some((RgssHookKind::RubyFile, patch_rb));
        }
    }
    for sub in ["Data", "Game/Data", "Game 簡体字/Data"] {
        let d = game_dir.join(sub);
        for sname in ["Scripts.rxdata", "Scripts.rvdata", "Scripts.rvdata2"] {
            let sp = d.join(sname);
            if sp.exists() {
                return Some((RgssHookKind::ScriptsMarshal, sp));
            }
        }
    }
    for sub in [
        game_dir.to_path_buf(),
        game_dir.join("Game"),
        game_dir.join("Game 簡体字"),
    ] {
        for arc_name in ["Game.rgss3a", "Game.rgss2a", "Game.rgssad"] {
            let arc = sub.join(arc_name);
            if arc.exists() && sub.join("Game.ini").exists() {
                return Some((RgssHookKind::RgssArchive, arc));
            }
        }
    }
    None
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// Fast NW.js hook check scoped to a known game root (checks overlay JS existence before reading HTML).
/// Detects both current (`live_nwjs_overlay.js`) and legacy (`mtool_nwjs_overlay.js`) installations.
pub fn is_nwjs_hook_installed_in(game_root: &Path, is_mz_or_tyrano: bool) -> bool {
    let html_dir = if is_mz_or_tyrano {
        game_root.to_path_buf()
    } else {
        game_root.join("www")
    };
    let has_new = html_dir.join(NWJS_JS_NAME).exists();
    let has_legacy = html_dir.join(LEGACY_NWJS_JS_NAME).exists();
    if !has_new && !has_legacy {
        return false;
    }
    fs::read_to_string(html_dir.join("index.html"))
        .map(|txt| {
            (has_new && txt.contains(NWJS_JS_NAME))
                || (has_legacy && txt.contains(LEGACY_NWJS_JS_NAME))
        })
        .unwrap_or(false)
}

fn is_legacy_nwjs_only_in(target_dir: &Path) -> bool {
    for html_dir in [target_dir.to_path_buf(), target_dir.join("www")] {
        if html_dir.join(NWJS_JS_NAME).exists() {
            return false;
        }
        if html_dir.join(LEGACY_NWJS_JS_NAME).exists() {
            return true;
        }
    }
    false
}

/// Fast RGSS hook check scoped to a known RGSS game root (avoids NW.js walks & Ruby Marshal AST parsing).
/// Detects both current and legacy hook installations.
pub fn is_rgss_hook_installed_in(sub: &Path) -> bool {
    let patch_rb = sub.join("Patch").join("patch1.rb");
    if patch_rb.exists() {
        return fs::read_to_string(&patch_rb)
            .map(|txt| {
                txt.contains(RGSS_HOOK_START_MARKER) || txt.contains(LEGACY_RGSS_HOOK_START_MARKER)
            })
            .unwrap_or(false);
    }
    let data_dir = sub.join("Data");
    for sname in ["Scripts.rxdata", "Scripts.rvdata", "Scripts.rvdata2"] {
        let sp = data_dir.join(sname);
        if sp.exists() {
            return fs::read(&sp)
                .map(|raw| {
                    contains_subslice(&raw, RGSS_MARSHAL_NAME.as_bytes())
                        || contains_subslice(&raw, LEGACY_RGSS_MARSHAL_NAME.as_bytes())
                })
                .unwrap_or(false);
        }
    }
    for arc_name in ["Game.rgss3a", "Game.rgss2a", "Game.rgssad"] {
        if sub.join(arc_name).exists() {
            let ini = sub.join("Game.ini");
            if let Ok(raw) = fs::read(&ini) {
                let (decoded, _) = decode_utf8_or_sjis(&raw);
                return decoded.contains(RGSS_SCRIPTS_STEM)
                    || decoded.contains(LEGACY_RGSS_SCRIPTS_STEM);
            }
        }
    }
    false
}

fn is_legacy_rgss_only_in(sub: &Path) -> bool {
    let patch_rb = sub.join("Patch").join("patch1.rb");
    if patch_rb.exists() {
        if let Ok(txt) = fs::read_to_string(&patch_rb) {
            return !txt.contains(RGSS_HOOK_START_MARKER)
                && txt.contains(LEGACY_RGSS_HOOK_START_MARKER);
        }
    }
    let data_dir = sub.join("Data");
    for sname in ["Scripts.rxdata", "Scripts.rvdata", "Scripts.rvdata2"] {
        let sp = data_dir.join(sname);
        if sp.exists() {
            if let Ok(raw) = fs::read(&sp) {
                return !contains_subslice(&raw, RGSS_MARSHAL_NAME.as_bytes())
                    && contains_subslice(&raw, LEGACY_RGSS_MARSHAL_NAME.as_bytes());
            }
        }
    }
    let ini = sub.join("Game.ini");
    if let Ok(raw) = fs::read(&ini) {
        let (decoded, _) = decode_utf8_or_sjis(&raw);
        return !decoded.contains(RGSS_SCRIPTS_STEM) && decoded.contains(LEGACY_RGSS_SCRIPTS_STEM);
    }
    false
}

pub fn is_live_hook_installed(game_dir: &Path) -> bool {
    if let Some(unity_root) = find_unity_mono_root(game_dir) {
        return is_unity_hook_installed_in(&unity_root);
    }

    if let Some(idx) = find_nwjs_index_html(game_dir) {
        if let Some(parent) = idx.parent() {
            let has_new = parent.join(NWJS_JS_NAME).exists();
            let has_legacy = parent.join(LEGACY_NWJS_JS_NAME).exists();
            if has_new || has_legacy {
                if let Ok(txt) = fs::read_to_string(&idx) {
                    if (has_new && txt.contains(NWJS_JS_NAME))
                        || (has_legacy && txt.contains(LEGACY_NWJS_JS_NAME))
                    {
                        return true;
                    }
                }
            }
        }
    }

    if let Some((kind, path)) = find_rgss_hook_target(game_dir) {
        match kind {
            RgssHookKind::RubyFile => {
                if let Ok(txt) = fs::read_to_string(&path) {
                    return txt.contains(RGSS_HOOK_START_MARKER)
                        || txt.contains(LEGACY_RGSS_HOOK_START_MARKER);
                }
            }
            RgssHookKind::ScriptsMarshal => {
                if let Ok(raw) = fs::read(&path) {
                    return contains_subslice(&raw, RGSS_MARSHAL_NAME.as_bytes())
                        || contains_subslice(&raw, LEGACY_RGSS_MARSHAL_NAME.as_bytes());
                }
            }
            RgssHookKind::RgssArchive => {
                if let Some(parent) = path.parent() {
                    let ini = parent.join("Game.ini");
                    if let Ok(raw) = fs::read(&ini) {
                        let (decoded, _) = decode_utf8_or_sjis(&raw);
                        return decoded.contains(RGSS_SCRIPTS_STEM)
                            || decoded.contains(LEGACY_RGSS_SCRIPTS_STEM);
                    }
                }
            }
        }
    }
    false
}

fn inject_hook_into_scripts_bytes(
    raw_scripts_bytes: &[u8],
    hook_code: &str,
) -> CheatResult<Vec<u8>> {
    let mut doc = MarshalDoc::loads_all(raw_scripts_bytes)?;
    let Some(&root) = doc.roots.first() else {
        return Err(CheatError::SaveFormat("Scripts 檔案為空".to_string()));
    };

    let existing_entries = match doc.get(root) {
        RubyVal::Array(v) => v.clone(),
        _ => return Err(CheatError::SaveFormat("Scripts 根節點不是陣列".to_string())),
    };

    let mut filtered = Vec::with_capacity(existing_entries.len() + 1);
    for entry_id in existing_entries {
        let is_ours = match doc.get(entry_id) {
            RubyVal::Array(items) if items.len() >= 2 => match doc.get(items[1]) {
                RubyVal::String { raw, .. } => {
                    let name = decode_ruby_bytes(raw);
                    name == RGSS_MARSHAL_NAME || name == LEGACY_RGSS_MARSHAL_NAME
                }
                _ => false,
            },
            _ => false,
        };
        if !is_ours {
            filtered.push(entry_id);
        }
    }

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(hook_code.as_bytes())?;
    let zcode = encoder.finish()?;

    let mut insert_pos = filtered.len().saturating_sub(1);
    for (i, &entry_id) in filtered.iter().enumerate() {
        if let RubyVal::Array(items) = doc.get(entry_id) {
            if items.len() >= 2 {
                if let RubyVal::String { raw, .. } = doc.get(items[1]) {
                    if decode_ruby_bytes(raw).trim().eq_ignore_ascii_case("main") {
                        insert_pos = i;
                        break;
                    }
                }
            }
        }
    }

    let id_node = doc.alloc(RubyVal::Fixnum(999_999));
    let name_node = doc.alloc(RubyVal::String {
        raw: RGSS_MARSHAL_NAME.as_bytes().to_vec(),
        ivars: Vec::new(),
    });
    let code_node = doc.alloc(RubyVal::String {
        raw: zcode,
        ivars: Vec::new(),
    });
    let hook_entry = doc.alloc(RubyVal::Array(vec![id_node, name_node, code_node]));
    filtered.insert(insert_pos, hook_entry);

    if let RubyVal::Array(arr) = doc.get_mut(root) {
        *arr = filtered;
    }

    Ok(doc.dumps_all())
}

pub fn install_live_hook(game_dir: &Path, game_name: &str) -> CheatResult<(bool, String)> {
    if let Some(unity_root) = find_unity_mono_root(game_dir) {
        let src_dll = unity_overlay_dll_src();
        if !src_dll.is_file() {
            return Ok((
                false,
                format!(
                    "Unity Mono 外掛範本已就緒（overlays\\{UNITY_CS_NAME}），請先編譯出 {} 並於遊戲安裝 BepInEx 5 後即可一鍵部署",
                    src_dll.display()
                ),
            ));
        }
        let bep_plugins = unity_root.join("BepInEx").join("plugins");
        if !bep_plugins.is_dir() {
            return Ok((
                false,
                format!(
                    "尚未偵測到 BepInEx 5（找不到 {}）。請先將 BepInEx 5 解壓至遊戲資料夾後再按安裝",
                    bep_plugins.display()
                ),
            ));
        }
        let legacy_dll = bep_plugins.join(LEGACY_UNITY_DLL_NAME);
        if legacy_dll.is_file() {
            let _ = fs::remove_file(&legacy_dll);
        }
        let dst_dll = bep_plugins.join(UNITY_DLL_NAME);
        fs::copy(&src_dll, &dst_dll)?;
        return Ok((
            true,
            format!(
                "已安裝 Unity Mono 遊戲內外掛至 {}（遊戲中按 F10 呼出）",
                dst_dll.display()
            ),
        ));
    }

    if let Some(idx) = find_nwjs_index_html(game_dir) {
        let src_js = overlay_js_src();
        if !src_js.exists() {
            return Err(CheatError::NotFound(format!(
                "找不到外掛檔案: {}",
                src_js.display()
            )));
        }
        create_save_backup(&idx, game_name)?;
        if let Some(parent) = idx.parent() {
            let legacy_js = parent.join(LEGACY_NWJS_JS_NAME);
            if legacy_js.exists() {
                let _ = fs::remove_file(&legacy_js);
            }
            let js_bytes = fs::read(&src_js)?;
            atomic_write(&parent.join(NWJS_JS_NAME), &js_bytes)?;
        }
        let raw_bytes = fs::read(&idx)?;
        let mut html = String::from_utf8_lossy(&raw_bytes).replace(LEGACY_HTML_TAG, "");
        if !html.contains(NWJS_JS_NAME) {
            if html.contains("</body>") {
                html = html.replacen("</body>", &format!("    {HTML_TAG}\n</body>"), 1);
            } else if html.contains("</BODY>") {
                html = html.replacen("</BODY>", &format!("    {HTML_TAG}\n</BODY>"), 1);
            } else {
                html.push_str(&format!("\n{HTML_TAG}\n"));
            }
        }
        atomic_write(&idx, html.as_bytes())?;
        return Ok((
            true,
            format!(
                "已成功注入 NW.js 遊戲內即時修改器面板 (按 F10 或滑鼠移到右上角呼出) -> {}",
                idx.display()
            ),
        ));
    }

    if let Some((kind, path)) = find_rgss_hook_target(game_dir) {
        let hook_src = rgss_hook_src();
        if !hook_src.exists() {
            return Err(CheatError::NotFound(format!(
                "找不到 RGSS 外掛檔案: {}",
                hook_src.display()
            )));
        }
        let hook_code = fs::read_to_string(&hook_src)?;
        match kind {
            RgssHookKind::RubyFile => {
                create_save_backup(&path, game_name)?;
                let raw_bytes = fs::read(&path)?;
                let (mut txt, was_sjis) = decode_utf8_or_sjis(&raw_bytes);
                if txt.contains(RGSS_HOOK_START_MARKER)
                    || txt.contains(LEGACY_RGSS_HOOK_START_MARKER)
                {
                    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
                    let re = RE.get_or_init(|| {
                        Regex::new(
                            r"(?s)(?:# encoding: utf-8\r?\n)?# === (?:LIVE|MTOOL)_RGSS_CHEAT_HOOK_START ===.*?# === (?:LIVE|MTOOL)_RGSS_CHEAT_HOOK_END ===",
                        )
                        .expect("valid RGSS hook marker regex")
                    });
                    txt = re
                        .replace(&txt, regex::NoExpand(hook_code.trim()))
                        .into_owned();
                } else {
                    txt.push_str("\n\n");
                    txt.push_str(&hook_code);
                }
                atomic_write(&path, &encode_utf8_or_sjis(&txt, was_sjis))?;
                return Ok((
                    true,
                    format!(
                        "已成功注入 RGSS 即時作弊熱鍵與橋接 (F5加錢升級/F6穿牆/F7無敵/F8秒殺/F9倍率) -> {}",
                        path.display()
                    ),
                ));
            }
            RgssHookKind::ScriptsMarshal => {
                create_save_backup(&path, game_name)?;
                let raw = fs::read(&path)?;
                let out_bytes = inject_hook_into_scripts_bytes(&raw, &hook_code)?;
                atomic_write(&path, &out_bytes)?;
                return Ok((
                    true,
                    format!("已成功注入 RGSS Scripts 即時修改外掛 -> {}", path.display()),
                ));
            }
            RgssHookKind::RgssArchive => {
                let ext = match path
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("rgss3a") => "rvdata2",
                    Some("rgss2a") => "rvdata",
                    _ => "rxdata",
                };
                let target_key = format!("data/scripts.{ext}");
                let mut filter = HashSet::new();
                filter.insert(target_key.clone());
                let extracted = read_rgss_archive(&path, Some(&filter))?;
                if let Some(script_bytes) = extracted.get(&target_key) {
                    let out_bytes = inject_hook_into_scripts_bytes(script_bytes, &hook_code)?;
                    if let Some(parent) = path.parent() {
                        let data_dir = parent.join("Data");
                        fs::create_dir_all(&data_dir)?;
                        let legacy_scripts =
                            data_dir.join(format!("{LEGACY_RGSS_SCRIPTS_STEM}.{ext}"));
                        if legacy_scripts.exists() {
                            let _ = fs::remove_file(&legacy_scripts);
                        }
                        let hooked_scripts = data_dir.join(format!("{RGSS_SCRIPTS_STEM}.{ext}"));
                        atomic_write(&hooked_scripts, &out_bytes)?;

                        let ini_path = parent.join("Game.ini");
                        create_save_backup(&ini_path, game_name)?;
                        let ini_raw = fs::read(&ini_path)?;
                        let ini_out = patch_game_ini_bytes(&ini_raw, ext);
                        atomic_write(&ini_path, &ini_out)?;
                        return Ok((
                            true,
                            format!(
                                "已從加密封包提取並注入 RGSS 即時熱鍵外掛 (F5/F6/F7/F8) -> {}",
                                hooked_scripts.display()
                            ),
                        ));
                    }
                }
            }
        }
    }

    Ok((
        false,
        "此遊戲為封裝執行檔，請直接使用「即時記憶體掃描與鎖定器」進行即時修改".to_string(),
    ))
}

pub fn uninstall_live_hook(game_dir: &Path) -> CheatResult<(bool, String)> {
    if let Some(unity_root) = find_unity_mono_root(game_dir) {
        let plugins = unity_root.join("BepInEx").join("plugins");
        let mut removed = Vec::new();
        for dll_name in [UNITY_DLL_NAME, LEGACY_UNITY_DLL_NAME] {
            let dst_dll = plugins.join(dll_name);
            if dst_dll.is_file() {
                fs::remove_file(&dst_dll)?;
                removed.push(dst_dll.display().to_string());
            }
        }
        if !removed.is_empty() {
            return Ok((
                true,
                format!("已移除 Unity Mono 外掛: {}", removed.join(", ")),
            ));
        }
        return Ok((false, "未偵測到已安裝的 Unity Mono 外掛".to_string()));
    }

    if let Some(idx) = find_nwjs_index_html(game_dir) {
        if let Some(parent) = idx.parent() {
            for js_name in [NWJS_JS_NAME, LEGACY_NWJS_JS_NAME] {
                let dst_js = parent.join(js_name);
                if dst_js.exists() {
                    let _ = fs::remove_file(&dst_js);
                }
            }
        }
        if restore_original_backup(&idx) {
            return Ok((
                true,
                format!("已還原原始 index.html 並移除外掛: {}", idx.display()),
            ));
        }
        let raw_bytes = fs::read(&idx)?;
        let html = String::from_utf8_lossy(&raw_bytes)
            .replace(HTML_TAG, "")
            .replace(LEGACY_HTML_TAG, "");
        atomic_write(&idx, html.as_bytes())?;
        return Ok((
            true,
            format!("已從 index.html 移除外掛標籤: {}", idx.display()),
        ));
    }

    if let Some((kind, path)) = find_rgss_hook_target(game_dir) {
        let installed = is_live_hook_installed(game_dir);
        match kind {
            RgssHookKind::RubyFile | RgssHookKind::ScriptsMarshal => {
                if restore_original_backup(&path) {
                    return Ok((true, format!("已還原原始腳本備份: {}", path.display())));
                }
                if installed {
                    return Err(CheatError::NotFound(format!(
                        "偵測到已安裝外掛但找不到原始備份 ({}.orig.bak)，無法自動還原",
                        path.display()
                    )));
                }
            }
            RgssHookKind::RgssArchive => {
                if let Some(parent) = path.parent() {
                    let ini_path = parent.join("Game.ini");
                    let ini_restored = restore_original_backup(&ini_path);
                    let data_dir = parent.join("Data");
                    if let Ok(rd) = fs::read_dir(&data_dir) {
                        for entry in rd.flatten() {
                            if let Some(name) = entry.file_name().to_str() {
                                if name.starts_with(&format!("{RGSS_SCRIPTS_STEM}."))
                                    || name.starts_with(&format!("{LEGACY_RGSS_SCRIPTS_STEM}."))
                                {
                                    let _ = fs::remove_file(entry.path());
                                }
                            }
                        }
                    }
                    if !ini_restored && installed {
                        return Err(CheatError::NotFound(format!(
                            "已移除注入腳本，但找不到 {} 的原始備份，請手動檢查 Game.ini",
                            ini_path.display()
                        )));
                    }
                    return Ok((
                        true,
                        format!("已還原 Game.ini 並移除 RGSS 外掛: {}", ini_path.display()),
                    ));
                }
            }
        }
    }

    Ok((false, "未偵測到已安裝的腳本外掛".to_string()))
}

pub fn resolve_bridge_dir(game_dir: &Path, engine: &str) -> Option<(PathBuf, bool)> {
    if matches!(engine, "RMMV" | "RMMZ" | "TyranoScript") {
        let target_dir = if let Some(idx) = find_nwjs_index_html(game_dir) {
            match idx.parent() {
                Some(p)
                    if p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| s.eq_ignore_ascii_case("www")) =>
                {
                    p.parent().unwrap_or(p).to_path_buf()
                }
                Some(p) => p.to_path_buf(),
                None => game_dir.to_path_buf(),
            }
        } else {
            game_dir.to_path_buf()
        };
        return Some((target_dir, true));
    }
    if engine.starts_with("RGSS") {
        if let Some((kind, target_path)) = find_rgss_hook_target(game_dir) {
            let dir = match kind {
                RgssHookKind::ScriptsMarshal | RgssHookKind::RubyFile => target_path
                    .parent()
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf),
                RgssHookKind::RgssArchive => target_path.parent().map(Path::to_path_buf),
            };
            if let Some(d) = dir {
                return Some((d, false));
            }
        }
        for sub in [
            game_dir.to_path_buf(),
            game_dir.join("Game"),
            game_dir.join("Game 簡体字"),
        ] {
            if sub.join("Game.exe").exists() {
                return Some((sub, false));
            }
        }
        return Some((game_dir.to_path_buf(), false));
    }
    if engine == "Unity_Mono" {
        if let Some(root) = find_unity_mono_root(game_dir) {
            if is_unity_hook_installed_in(&root) {
                return Some((root, true));
            }
        }
        return None;
    }
    None
}

pub fn send_live_command(game_dir: &Path, engine: &str, cmd: &Value) -> CheatResult<bool> {
    static CMD_SEQ: AtomicU64 = AtomicU64::new(0);
    let Some((target_dir, is_nwjs)) = resolve_bridge_dir(game_dir, engine) else {
        return Ok(false);
    };
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = CMD_SEQ.fetch_add(1, Ordering::Relaxed);

    if is_nwjs {
        let prefix = if is_legacy_nwjs_only_in(&target_dir) || is_legacy_unity_only_in(&target_dir)
        {
            LEGACY_NWJS_CMD_PREFIX
        } else {
            NWJS_CMD_PREFIX
        };
        let cmd_file = target_dir.join(format!("{prefix}{ts_ms}_{seq:012}.json"));
        let text = serde_json::to_string(cmd)?;
        atomic_write(&cmd_file, text.as_bytes())?;
        return Ok(true);
    }

    let prefix = if is_legacy_rgss_only_in(&target_dir) {
        LEGACY_RGSS_CMD_PREFIX
    } else {
        RGSS_CMD_PREFIX
    };
    let cmd_file = target_dir.join(format!("{prefix}{ts_ms}_{seq:012}.txt"));
    let act = cmd.get("action").and_then(Value::as_str).unwrap_or("");
    let line = match act {
        "set_gold" => format!(
            "GOLD:{}\n",
            cmd.get("value").and_then(Value::as_i64).unwrap_or(0)
        ),
        "set_exp_mult" => format!(
            "EXPMULT:{}\n",
            cmd.get("value").and_then(Value::as_f64).unwrap_or(1.0)
        ),
        "set_gold_mult" => format!(
            "GOLDMULT:{}\n",
            cmd.get("value").and_then(Value::as_f64).unwrap_or(1.0)
        ),
        "god_mode" => format!(
            "GOD:{}\n",
            if cmd.get("value").and_then(Value::as_bool).unwrap_or(false) {
                1
            } else {
                0
            }
        ),
        "no_clip" => format!(
            "NOCLIP:{}\n",
            if cmd.get("value").and_then(Value::as_bool).unwrap_or(false) {
                1
            } else {
                0
            }
        ),
        "set_var" => format!(
            "VAR:{}:{}\n",
            cmd.get("id").and_then(Value::as_i64).unwrap_or(1),
            cmd.get("value").and_then(Value::as_i64).unwrap_or(0)
        ),
        "set_switch" => format!(
            "SW:{}:{}\n",
            cmd.get("id").and_then(Value::as_i64).unwrap_or(1),
            if cmd.get("value").and_then(Value::as_bool).unwrap_or(false) {
                1
            } else {
                0
            }
        ),
        "all_items" => format!(
            "ALLITEMS:{}\n",
            cmd.get("value").and_then(Value::as_i64).unwrap_or(99)
        ),
        "no_encounter" => format!(
            "NOENC:{}\n",
            if cmd.get("value").and_then(Value::as_bool).unwrap_or(false) {
                1
            } else {
                0
            }
        ),
        "heal_all" => "HEALALL:1\n".to_string(),
        _ => String::new(),
    };

    if !line.is_empty() {
        atomic_write(&cmd_file, line.as_bytes())?;
        return Ok(true);
    }
    Ok(false)
}

#[derive(Debug, Clone, Default)]
pub struct LiveState {
    pub connected: bool,
    pub pending: bool,
    pub age_sec: f64,
    pub raw_summary: String,
}

fn has_pending_cmd(target_dir: &Path, prefix: &str, ext: &str) -> bool {
    let Ok(rd) = fs::read_dir(target_dir) else {
        return false;
    };
    rd.flatten().any(|e| {
        e.file_name()
            .to_str()
            .is_some_and(|n| n.starts_with(prefix) && n.ends_with(ext))
    })
}

pub fn read_live_state_from_bridge(target_dir: &Path, is_nwjs: bool) -> LiveState {
    let (new_state, legacy_state, new_prefix, legacy_prefix, ext) = if is_nwjs {
        (
            target_dir.join(NWJS_STATE_FILE),
            target_dir.join(LEGACY_NWJS_STATE_FILE),
            NWJS_CMD_PREFIX,
            LEGACY_NWJS_CMD_PREFIX,
            ".json",
        )
    } else {
        (
            target_dir.join(RGSS_STATE_FILE),
            target_dir.join(LEGACY_RGSS_STATE_FILE),
            RGSS_CMD_PREFIX,
            LEGACY_RGSS_CMD_PREFIX,
            ".txt",
        )
    };

    let state_file = if new_state.exists() || !legacy_state.exists() {
        new_state
    } else {
        legacy_state
    };

    let pending = has_pending_cmd(target_dir, new_prefix, ext)
        || has_pending_cmd(target_dir, legacy_prefix, ext);
    if !state_file.exists() {
        return LiveState {
            connected: false,
            pending,
            ..Default::default()
        };
    }

    let Ok(meta) = fs::metadata(&state_file) else {
        return LiveState {
            connected: false,
            pending,
            ..Default::default()
        };
    };
    let mtime = match meta.modified() {
        Ok(t) => t,
        Err(_) => {
            return LiveState {
                connected: false,
                pending,
                ..Default::default()
            };
        }
    };
    let file_len = meta.len();
    let age = SystemTime::now()
        .duration_since(mtime)
        .map(|d| d.as_secs_f64())
        .unwrap_or(999.0);

    type LiveStateCache = HashMap<PathBuf, (SystemTime, u64, String)>;
    static LIVE_STATE_CACHE: OnceLock<Mutex<LiveStateCache>> = OnceLock::new();
    let cache = LIVE_STATE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let cached_summary = cache.lock().ok().and_then(|map| {
        map.get(&state_file)
            .filter(|(t, l, _)| *t == mtime && *l == file_len)
            .map(|(_, _, s)| s.clone())
    });
    let raw_summary = match cached_summary {
        Some(s) => s,
        None => match fs::read_to_string(&state_file) {
            Ok(text) => {
                let s = parse_live_state_summary(&text);
                if let Ok(mut map) = cache.lock() {
                    if map.len() >= 16 && !map.contains_key(&state_file) {
                        map.clear();
                    }
                    map.insert(state_file, (mtime, file_len, s.clone()));
                }
                s
            }
            Err(_) => String::new(),
        },
    };

    LiveState {
        connected: age < 3.5,
        pending,
        age_sec: (age * 10.0).round() / 10.0,
        raw_summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_state_parses_camelcase_and_snakecase() {
        let camel = r#"{"gold":99999,"godMode":true,"noClip":false,"expMult":5,"goldMult":10}"#;
        let s1 = parse_live_state_summary(camel);
        assert!(s1.contains("金錢: 99999"));
        assert!(s1.contains("EXP倍率: 5x"));
        assert!(s1.contains("金錢倍率: 10x"));
        assert!(s1.contains("無敵: 開"));
        assert!(s1.contains("穿牆: 關"));

        let snake = r#"{"gold":123,"god_mode":false,"no_clip":true,"exp_mult":2.5,"gold_mult":3}"#;
        let s2 = parse_live_state_summary(snake);
        assert!(s2.contains("金錢: 123"));
        assert!(s2.contains("EXP倍率: 2.5x"));
        assert!(s2.contains("金錢倍率: 3x"));
        assert!(s2.contains("無敵: 關"));
        assert!(s2.contains("穿牆: 開"));
    }

    #[test]
    fn patch_game_ini_preserves_shift_jis_title() {
        let orig = "[Game]\r\nLibrary=RGSS301.dll\r\nScripts=Data\\Scripts.rvdata2\r\nTitle=日本語テスト\r\n";
        let (sjis_bytes, _, _) = encoding_rs::SHIFT_JIS.encode(orig);
        let patched = patch_game_ini_bytes(&sjis_bytes, "rvdata2");
        let (decoded, _, had_err) = encoding_rs::SHIFT_JIS.decode(&patched);
        assert!(!had_err);
        assert!(decoded.contains("Scripts=Data\\Scripts_live.rvdata2"));
        assert!(decoded.contains("Title=日本語テスト"));

        // Upgrading a legacy Scripts_mtool.rvdata2 Game.ini also repoints to Scripts_live.rvdata2
        let legacy_ini = "[Game]\r\nLibrary=RGSS301.dll\r\nScripts=Data\\Scripts_mtool.rvdata2\r\nTitle=日本語テスト\r\n";
        let (legacy_sjis, _, _) = encoding_rs::SHIFT_JIS.encode(legacy_ini);
        let upgraded = patch_game_ini_bytes(&legacy_sjis, "rvdata2");
        let (up_decoded, _, up_err) = encoding_rs::SHIFT_JIS.decode(&upgraded);
        assert!(!up_err);
        assert!(up_decoded.contains("Scripts=Data\\Scripts_live.rvdata2"));
    }

    #[test]
    fn legacy_nwjs_and_unity_hooks_detected_and_uninstalled_cleanly() {
        let dir = std::env::temp_dir().join(format!("hgame_legacy_hook_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        // Legacy NW.js game
        let nwjs_dir = dir.join("nwjs_game");
        let www_dir = nwjs_dir.join("www");
        fs::create_dir_all(&www_dir).unwrap();
        let legacy_js = www_dir.join(LEGACY_NWJS_JS_NAME);
        fs::write(&legacy_js, b"// legacy").unwrap();
        let idx = www_dir.join("index.html");
        fs::write(&idx, format!("<html><body>{LEGACY_HTML_TAG}</body></html>")).unwrap();

        assert!(is_nwjs_hook_installed_in(&nwjs_dir, false));
        assert!(is_live_hook_installed(&nwjs_dir));
        let (ok, _) = uninstall_live_hook(&nwjs_dir).unwrap();
        assert!(ok);
        assert!(!legacy_js.exists());
        assert!(!fs::read_to_string(&idx)
            .unwrap()
            .contains(LEGACY_NWJS_JS_NAME));
        assert!(!is_nwjs_hook_installed_in(&nwjs_dir, false));

        // Legacy Unity Mono plugin
        let unity_dir = dir.join("unity_game");
        fs::create_dir_all(unity_dir.join("Test_Data").join("Managed")).unwrap();
        fs::write(
            unity_dir
                .join("Test_Data")
                .join("Managed")
                .join("Assembly-CSharp.dll"),
            b"stub",
        )
        .unwrap();
        let plugins_dir = unity_dir.join("BepInEx").join("plugins");
        fs::create_dir_all(&plugins_dir).unwrap();
        let legacy_dll = plugins_dir.join(LEGACY_UNITY_DLL_NAME);
        fs::write(&legacy_dll, b"dll").unwrap();
        assert!(is_unity_hook_installed_in(&unity_dir));
        let (uok, _) = uninstall_live_hook(&unity_dir).unwrap();
        assert!(uok);
        assert!(!legacy_dll.exists());
        assert!(!is_unity_hook_installed_in(&unity_dir));

        let _ = fs::remove_dir_all(&dir);
    }
}
