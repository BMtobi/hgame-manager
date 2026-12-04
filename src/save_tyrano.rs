//! TyranoScript (.sav) Save & System CG Unlocker.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::{json, Value};
use walkdir::WalkDir;

use crate::backup::{atomic_write, create_save_backup, sanitize_name};
use crate::error::{CheatError, CheatResult};

pub fn js_unescape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 5 < bytes.len() && bytes[i + 1] == b'u' {
                if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 6]) {
                    if let Ok(code) = u32::from_str_radix(hex, 16) {
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                            i += 6;
                            continue;
                        }
                    }
                }
            } else if i + 2 < bytes.len() {
                if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                    if let Ok(code) = u32::from_str_radix(hex, 16) {
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                            i += 3;
                            continue;
                        }
                    }
                }
            }
        }
        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

pub fn js_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for ch in input.chars() {
        let is_safe =
            ch.is_ascii_alphanumeric() || matches!(ch, '@' | '*' | '_' | '+' | '-' | '.' | '/');
        if is_safe {
            out.push(ch);
        } else {
            let code = ch as u32;
            if code < 256 {
                out.push_str(&format!("%{code:02X}"));
            } else {
                out.push_str(&format!("%u{code:04X}"));
            }
        }
    }
    out
}

pub struct TyranoSaveEditor {
    pub save_path: PathBuf,
    pub game_name: String,
    pub data: Value,
    pub is_plain_json: bool,
}

impl TyranoSaveEditor {
    pub fn open(save_path: &Path, game_name: &str) -> CheatResult<Self> {
        let raw = fs::read_to_string(save_path)?;
        let trimmed = raw.trim();
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            let data: Value = serde_json::from_str(trimmed)?;
            Ok(Self {
                save_path: save_path.to_path_buf(),
                game_name: game_name.to_string(),
                data,
                is_plain_json: true,
            })
        } else {
            let unesc = js_unescape(trimmed);
            let data: Value = serde_json::from_str(&unesc)
                .map_err(|e| CheatError::SaveFormat(format!("Tyrano .sav decode failed: {e}")))?;
            Ok(Self {
                save_path: save_path.to_path_buf(),
                game_name: game_name.to_string(),
                data,
                is_plain_json: false,
            })
        }
    }

    pub fn get_entries(&self) -> Vec<(String, String)> {
        let map_opt = if let Some(slots) = self.data.get("data").and_then(Value::as_array) {
            slots
                .first()
                .and_then(|s| s.get("stat"))
                .and_then(|st| st.get("f"))
                .and_then(Value::as_object)
        } else if let Some(f) = self
            .data
            .get("stat")
            .and_then(|st| st.get("f"))
            .and_then(Value::as_object)
        {
            Some(f)
        } else {
            self.data.as_object()
        };

        let mut res = Vec::new();
        if let Some(m) = map_opt {
            for (k, v) in m {
                let raw = match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                res.push((k.clone(), raw));
            }
        }
        res
    }

    pub fn get_editable_entries(&self) -> Vec<(String, String, bool)> {
        let map_opt = if let Some(slots) = self.data.get("data").and_then(Value::as_array) {
            slots
                .first()
                .and_then(|s| s.get("stat"))
                .and_then(|st| st.get("f"))
                .and_then(Value::as_object)
        } else if let Some(f) = self
            .data
            .get("stat")
            .and_then(|st| st.get("f"))
            .and_then(Value::as_object)
        {
            Some(f)
        } else {
            self.data.as_object()
        };

        let mut res = Vec::new();
        if let Some(m) = map_opt {
            for (k, v) in m {
                let raw = match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                let is_scalar = !v.is_array() && !v.is_object();
                res.push((k.clone(), raw, is_scalar));
            }
        }
        res
    }

    pub fn set_entry(&mut self, key: &str, raw_val: &str) {
        let trimmed = raw_val.trim();
        let parsed = if trimmed.eq_ignore_ascii_case("true") {
            json!(true)
        } else if trimmed.eq_ignore_ascii_case("false") {
            json!(false)
        } else if let Ok(i) = trimmed.parse::<i64>() {
            json!(i)
        } else if let Ok(f) = trimmed.parse::<f64>() {
            if f.is_finite() {
                json!(f)
            } else {
                json!(raw_val)
            }
        } else {
            json!(raw_val)
        };

        if let Some(slots) = self.data.get_mut("data").and_then(Value::as_array_mut) {
            if let Some(f) = slots
                .first_mut()
                .and_then(|s| s.get_mut("stat"))
                .and_then(|st| st.get_mut("f"))
                .and_then(Value::as_object_mut)
            {
                f.insert(key.to_string(), parsed);
                return;
            }
        }
        if let Some(f) = self
            .data
            .get_mut("stat")
            .and_then(|st| st.get_mut("f"))
            .and_then(Value::as_object_mut)
        {
            f.insert(key.to_string(), parsed);
            return;
        }
        if let Some(m) = self.data.as_object_mut() {
            m.insert(key.to_string(), parsed);
        }
    }

    pub fn apply_max_cheats(&mut self) -> usize {
        let presets = [
            ("money", "9999999"),
            ("spendmoney", "500000"),
            ("love", "9999"),
            ("stamp", "99"),
            ("act", "0"),
            ("level", "10"),
            ("nanalv", "3"),
            ("h_level", "3"),
            ("patched", "1"),
            ("chaosmodeflg", "1"),
        ];
        for (k, v) in presets {
            self.set_entry(k, v);
        }
        presets.len()
    }

    pub fn save(&self) -> CheatResult<PathBuf> {
        if self.save_path.exists() {
            create_save_backup(&self.save_path, &self.game_name)?;
        }
        let json_str = serde_json::to_string(&self.data)?;
        let out = if self.is_plain_json {
            json_str
        } else {
            js_escape(&json_str)
        };
        atomic_write(&self.save_path, out.as_bytes())?;
        Ok(self.save_path.clone())
    }
}

pub fn unlock_tyrano_system_cg(game_dir: &Path) -> CheatResult<(PathBuf, usize)> {
    let mut root = game_dir.to_path_buf();
    if !root.join("tyrano").exists() {
        if let Ok(rd) = fs::read_dir(game_dir) {
            for e in rd.flatten() {
                if e.path().join("tyrano").exists() {
                    root = e.path();
                    break;
                }
            }
        }
    }

    let mut project_id = "tyrano".to_string();
    let cfg = root.join("data/system/Config.tjs");
    if let Ok(txt) = fs::read_to_string(&cfg) {
        if let Ok(re) = Regex::new(r";projectID\s*=\s*([^;\r\n]+)") {
            if let Some(c) = re.captures(&txt) {
                let candidate = sanitize_name(c[1].trim());
                if !candidate.is_empty() && candidate != "_" {
                    project_id = candidate;
                }
            }
        }
    }

    let mut sf_vars = BTreeSet::new();
    let scen_dir = root.join("data/scenario");
    if let Ok(re) = Regex::new(r"\bsf\.([a-zA-Z0-9_]+)") {
        for entry in WalkDir::new(&scen_dir).into_iter().flatten() {
            if entry.path().extension().and_then(|e| e.to_str()) == Some("ks") {
                if let Ok(txt) = fs::read_to_string(entry.path()) {
                    for cap in re.captures_iter(&txt) {
                        sf_vars.insert(cap[1].to_string());
                    }
                }
            }
        }
    }

    let sf_file = root.join(format!("{project_id}_sf.sav"));
    let mut map = serde_json::Map::new();
    if sf_file.exists() {
        if let Ok(ed) = TyranoSaveEditor::open(&sf_file, "Tyrano") {
            if let Some(m) = ed.data.as_object() {
                map = m.clone();
            }
        }
    }

    let skip = [
        "bgm_volume",
        "se_volume",
        "voice_volume",
        "message_speed",
        "auto_speed",
        "window_opacity",
        "fullscreened",
    ];
    for var in sf_vars {
        if !skip.contains(&var.as_str()) {
            map.insert(var, json!(1));
        }
    }
    map.entry("bgm_volume").or_insert_with(|| json!(40));
    map.entry("se_volume").or_insert_with(|| json!(50));
    map.entry("voice_volume").or_insert_with(|| json!(50));
    map.insert("cg_view".into(), json!(1));

    let count = map.len();
    let json_str = serde_json::to_string(&Value::Object(map))?;
    if sf_file.exists() {
        create_save_backup(&sf_file, &project_id)?;
    }
    atomic_write(&sf_file, js_escape(&json_str).as_bytes())?;
    Ok((sf_file, count))
}
