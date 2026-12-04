//! One-click Installer & Uninstaller for MTool-style In-Game Live Cheat Overlay (NW.js & RGSS).

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use flate2::write::ZlibEncoder;
use flate2::Compression;
use regex::Regex;
use serde_json::{json, Value};

use walkdir::WalkDir;

use crate::backup::{app_root, create_save_backup, restore_original_backup};
use crate::error::{CheatError, CheatResult};
use crate::rb_marshal::{decode_ruby_bytes, MarshalDoc, RubyVal};
use crate::rgss_archive::read_rgss_archive;

const HTML_TAG: &str = r#"<script src="mtool_nwjs_overlay.js"></script>"#;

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
        Regex::new(r"(?i)Scripts\s*=\s*Data[\\/]+Scripts\.(rvdata2|rvdata|rxdata)")
            .expect("valid Game.ini Scripts regex")
    });
    let (ini_text, was_sjis) = decode_utf8_or_sjis(ini_raw);
    let ini_mod = re
        .replace(&ini_text, format!(r"Scripts=Data\Scripts_mtool.{ext}"))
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
    if let Some(god) = god_mode {
        parts.push(format!("無敵: {}", if god { "開" } else { "關" }));
    }
    if let Some(nc) = no_clip {
        parts.push(format!("穿牆: {}", if nc { "開" } else { "關" }));
    }
    parts.join(" | ")
}

fn overlay_js_src() -> PathBuf {
    app_root().join("overlays").join("mtool_nwjs_overlay.js")
}

fn rgss_hook_src() -> PathBuf {
    app_root().join("overlays").join("mtool_rgss_hook.rb")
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
        if entry.file_type().is_file() && entry.file_name().to_string_lossy() == "index.html" {
            return Some(entry.into_path());
        }
    }
    None
}

pub fn find_rgss_hook_target(game_dir: &Path) -> Option<(RgssHookKind, PathBuf)> {
    let patch_rb = game_dir.join("Patch").join("patch1.rb");
    if patch_rb.exists() {
        return Some((RgssHookKind::RubyFile, patch_rb));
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

pub fn is_live_hook_installed(game_dir: &Path) -> bool {
    if let Some(idx) = find_nwjs_index_html(game_dir) {
        if let Ok(txt) = fs::read_to_string(&idx) {
            if txt.contains("mtool_nwjs_overlay.js")
                && idx
                    .parent()
                    .map(|p| p.join("mtool_nwjs_overlay.js").exists())
                    .unwrap_or(false)
            {
                return true;
            }
        }
    }

    if let Some((kind, path)) = find_rgss_hook_target(game_dir) {
        match kind {
            RgssHookKind::RubyFile => {
                if let Ok(txt) = fs::read_to_string(&path) {
                    return txt.contains("MTOOL_RGSS_CHEAT_HOOK_START");
                }
            }
            RgssHookKind::ScriptsMarshal => {
                if let Ok(raw) = fs::read(&path) {
                    if let Ok(doc) = MarshalDoc::loads_all(&raw) {
                        if let Some(&root) = doc.roots.first() {
                            if let RubyVal::Array(entries) = doc.get(root) {
                                for &entry_id in entries {
                                    if let RubyVal::Array(items) = doc.get(entry_id) {
                                        if items.len() >= 2 {
                                            if let RubyVal::String { raw: name_raw, .. } =
                                                doc.get(items[1])
                                            {
                                                if decode_ruby_bytes(name_raw) == "MTool_Cheat_Hook"
                                                {
                                                    return true;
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
            RgssHookKind::RgssArchive => {
                if let Some(parent) = path.parent() {
                    let ini = parent.join("Game.ini");
                    if let Ok(raw) = fs::read(&ini) {
                        let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(&raw);
                        return cow.contains("Scripts_mtool");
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
                RubyVal::String { raw, .. } => decode_ruby_bytes(raw) == "MTool_Cheat_Hook",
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
        raw: b"MTool_Cheat_Hook".to_vec(),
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
            fs::copy(&src_js, parent.join("mtool_nwjs_overlay.js"))?;
        }
        let raw_bytes = fs::read(&idx)?;
        let mut html = String::from_utf8_lossy(&raw_bytes).into_owned();
        if !html.contains("mtool_nwjs_overlay.js") {
            if html.contains("</body>") {
                html = html.replacen("</body>", &format!("    {HTML_TAG}\n</body>"), 1);
            } else if html.contains("</BODY>") {
                html = html.replacen("</BODY>", &format!("    {HTML_TAG}\n</BODY>"), 1);
            } else {
                html.push_str(&format!("\n{HTML_TAG}\n"));
            }
            fs::write(&idx, html.as_bytes())?;
        }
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
                if txt.contains("MTOOL_RGSS_CHEAT_HOOK_START") {
                    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
                    let re = RE.get_or_init(|| {
                        Regex::new(
                            r"(?s)# === MTOOL_RGSS_CHEAT_HOOK_START ===.*?# === MTOOL_RGSS_CHEAT_HOOK_END ===",
                        )
                        .expect("valid RGSS hook marker regex")
                    });
                    txt = re.replace(&txt, hook_code.trim()).into_owned();
                } else {
                    txt.push_str("\n\n");
                    txt.push_str(&hook_code);
                }
                fs::write(&path, encode_utf8_or_sjis(&txt, was_sjis))?;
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
                fs::write(&path, out_bytes)?;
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
                        let hooked_scripts = data_dir.join(format!("Scripts_mtool.{ext}"));
                        fs::write(&hooked_scripts, out_bytes)?;

                        let ini_path = parent.join("Game.ini");
                        create_save_backup(&ini_path, game_name)?;
                        let ini_raw = fs::read(&ini_path)?;
                        let ini_out = patch_game_ini_bytes(&ini_raw, ext);
                        fs::write(&ini_path, ini_out)?;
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
    if let Some(idx) = find_nwjs_index_html(game_dir) {
        if let Some(parent) = idx.parent() {
            let dst_js = parent.join("mtool_nwjs_overlay.js");
            if dst_js.exists() {
                let _ = fs::remove_file(&dst_js);
            }
        }
        if restore_original_backup(&idx) {
            return Ok((
                true,
                format!("已還原原始 index.html 並移除外掛: {}", idx.display()),
            ));
        }
        let raw_bytes = fs::read(&idx)?;
        let html = String::from_utf8_lossy(&raw_bytes).replace(HTML_TAG, "");
        fs::write(&idx, html.as_bytes())?;
        return Ok((
            true,
            format!("已從 index.html 移除外掛標籤: {}", idx.display()),
        ));
    }

    if let Some((kind, path)) = find_rgss_hook_target(game_dir) {
        match kind {
            RgssHookKind::RubyFile | RgssHookKind::ScriptsMarshal => {
                if restore_original_backup(&path) {
                    return Ok((true, format!("已還原原始腳本備份: {}", path.display())));
                }
            }
            RgssHookKind::RgssArchive => {
                if let Some(parent) = path.parent() {
                    let ini_path = parent.join("Game.ini");
                    let _ = restore_original_backup(&ini_path);
                    let data_dir = parent.join("Data");
                    if let Ok(rd) = fs::read_dir(&data_dir) {
                        for entry in rd.flatten() {
                            if let Some(name) = entry.file_name().to_str() {
                                if name.starts_with("Scripts_mtool.") {
                                    let _ = fs::remove_file(entry.path());
                                }
                            }
                        }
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

fn resolve_bridge_dir(game_dir: &Path, engine: &str) -> Option<(PathBuf, bool)> {
    if matches!(engine, "RMMV" | "RMMZ" | "TyranoScript") {
        let target_dir = if let Some(idx) = find_nwjs_index_html(game_dir) {
            match idx.parent() {
                Some(p) if p.file_name().and_then(|s| s.to_str()) == Some("www") => {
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
    None
}

pub fn send_live_command(game_dir: &Path, engine: &str, cmd: &Value) -> CheatResult<bool> {
    let Some((target_dir, is_nwjs)) = resolve_bridge_dir(game_dir, engine) else {
        return Ok(false);
    };

    if is_nwjs {
        let cmd_file = target_dir.join(".mtool_live_cmd.json");
        let text = serde_json::to_string(cmd)?;
        fs::write(&cmd_file, text.as_bytes())?;
        return Ok(true);
    }

    let cmd_file = target_dir.join(".mtool_rgss_cmd.txt");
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
        _ => String::new(),
    };

    if !line.is_empty() {
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&cmd_file)?;
        f.write_all(line.as_bytes())?;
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

pub fn read_live_state(game_dir: &Path, engine: &str) -> Option<LiveState> {
    let (target_dir, is_nwjs) = resolve_bridge_dir(game_dir, engine)?;
    let (state_file, cmd_file) = if is_nwjs {
        (
            target_dir.join(".mtool_live_state.json"),
            target_dir.join(".mtool_live_cmd.json"),
        )
    } else {
        (
            target_dir.join(".mtool_rgss_state.json"),
            target_dir.join(".mtool_rgss_cmd.txt"),
        )
    };

    let pending = cmd_file.exists();
    if !state_file.exists() {
        return Some(LiveState {
            connected: false,
            pending,
            ..Default::default()
        });
    }

    let meta = fs::metadata(&state_file).ok()?;
    let mtime = meta.modified().ok()?;
    let age = SystemTime::now()
        .duration_since(mtime)
        .map(|d| d.as_secs_f64())
        .unwrap_or(999.0);

    let text = fs::read_to_string(&state_file).unwrap_or_default();
    let raw_summary = parse_live_state_summary(&text);

    Some(LiveState {
        connected: age < 3.5,
        pending,
        age_sec: (age * 10.0).round() / 10.0,
        raw_summary,
    })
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
        assert!(decoded.contains("Scripts=Data\\Scripts_mtool.rvdata2"));
        assert!(decoded.contains("Title=日本語テスト"));
    }
}
