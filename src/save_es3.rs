//! Unity Easy Save 3 (.es3) & Nested JSON/GZip/Base64 Save Editor.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde_json::{json, Value};

use crate::backup::{atomic_write, create_save_backup};
use crate::error::{CheatError, CheatResult};

const MAX_SAVE_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_NEST_DEPTH: usize = 8;
const MAX_LEAF_ENTRIES: usize = 8000;

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveEncoding {
    PlainJson,
    GzipJson,
    Base64Json,
}

#[derive(Debug, Clone)]
enum PathSeg {
    ObjKey(String),
    ArrIdx(usize),
    Es3Value,
}

pub struct UnityEs3SaveEditor {
    pub save_path: PathBuf,
    pub game_name: String,
    pub data: Value,
    encoding: SaveEncoding,
    had_bom: bool,
    key_paths: HashMap<String, Vec<PathSeg>>,
}

fn decode_base64_std(input: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.len() < 4 || !clean.len().is_multiple_of(4) {
        return None;
    }
    let total_chunks = clean.len() / 4;
    let mut out = Vec::with_capacity(total_chunks * 3);
    for (ci, chunk) in clean.chunks_exact(4).enumerate() {
        let is_last = ci + 1 == total_chunks;
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for (i, &b) in chunk.iter().enumerate() {
            vals[i] = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' if is_last && i >= 2 => {
                    pad += 1;
                    0
                }
                _ => return None,
            };
        }
        // Reject malformed `AB=C` padding where chunk[2] is '=' but chunk[3] is not '='
        if chunk[2] == b'=' && chunk[3] != b'=' {
            return None;
        }
        out.push((vals[0] << 2) | (vals[1] >> 4));
        if pad < 2 {
            out.push((vals[1] << 4) | (vals[2] >> 2));
        }
        if pad == 0 {
            out.push((vals[2] << 6) | vals[3]);
        }
    }
    Some(out)
}

fn encode_base64_std(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn is_es3_wrapper(v: &Value) -> bool {
    v.as_object()
        .is_some_and(|o| o.contains_key("__type") && o.contains_key("value"))
}

/// Coerces user input while preserving the existing JSON type to avoid breaking Unity deserializers.
fn parse_typed_scalar(existing: &Value, raw_val: &str) -> Option<Value> {
    let trimmed = raw_val.trim();
    match existing {
        Value::Bool(_) => {
            if trimmed.eq_ignore_ascii_case("true") || trimmed == "1" {
                Some(json!(true))
            } else if trimmed.eq_ignore_ascii_case("false") || trimmed == "0" {
                Some(json!(false))
            } else {
                None
            }
        }
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                if let Ok(i) = trimmed.parse::<i64>() {
                    return Some(json!(i));
                }
            }
            if let Ok(f) = trimmed.parse::<f64>() {
                if f.is_finite() {
                    return Some(json!(f));
                }
            }
            None
        }
        Value::String(_) => Some(json!(raw_val)),
        Value::Null => {
            if trimmed.eq_ignore_ascii_case("null") {
                Some(Value::Null)
            } else if trimmed.eq_ignore_ascii_case("true") {
                Some(json!(true))
            } else if trimmed.eq_ignore_ascii_case("false") {
                Some(json!(false))
            } else if let Ok(i) = trimmed.parse::<i64>() {
                Some(json!(i))
            } else if let Ok(f) = trimmed.parse::<f64>() {
                if f.is_finite() {
                    Some(json!(f))
                } else {
                    Some(json!(raw_val))
                }
            } else {
                Some(json!(raw_val))
            }
        }
        _ => None,
    }
}

fn format_scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn unique_flat_key(base: &str, seen: &mut HashMap<String, usize>) -> String {
    let count = seen.entry(base.to_string()).or_insert(0);
    *count += 1;
    if *count == 1 {
        base.to_string()
    } else {
        format!("{base}#{}", *count)
    }
}

#[allow(clippy::too_many_arguments)]
fn flatten_json(
    val: &Value,
    prefix: &str,
    path: &mut Vec<PathSeg>,
    depth: usize,
    emitted: &mut usize,
    seen: &mut HashMap<String, usize>,
    mut out: Option<&mut Vec<(String, String, String, bool)>>,
    mut key_paths: Option<&mut HashMap<String, Vec<PathSeg>>>,
) {
    if *emitted >= MAX_LEAF_ENTRIES {
        return;
    }

    if is_es3_wrapper(val) {
        let obj = val.as_object().expect("checked es3 wrapper");
        let t = obj
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or("Object");
        let inner = obj.get("value").expect("checked es3 value");
        if !inner.is_object() && !inner.is_array() {
            let key = unique_flat_key(prefix, seen);
            *emitted += 1;
            if let Some(kp) = key_paths.as_deref_mut() {
                path.push(PathSeg::Es3Value);
                kp.insert(key.clone(), path.clone());
                path.pop();
            }
            if let Some(list) = out.as_deref_mut() {
                list.push((key, t.to_string(), format_scalar(inner), true));
            }
            return;
        }
        if depth < MAX_NEST_DEPTH {
            path.push(PathSeg::Es3Value);
            flatten_json(
                inner,
                prefix,
                path,
                depth + 1,
                emitted,
                seen,
                out,
                key_paths,
            );
            path.pop();
        } else if let Some(list) = out.as_deref_mut() {
            let key = unique_flat_key(prefix, seen);
            *emitted += 1;
            list.push((key, t.to_string(), format_scalar(inner), false));
        }
        return;
    }

    match val {
        Value::Object(map) => {
            if depth >= MAX_NEST_DEPTH {
                if !prefix.is_empty() {
                    if let Some(list) = out.as_deref_mut() {
                        let key = unique_flat_key(prefix, seen);
                        *emitted += 1;
                        list.push((
                            key,
                            "Object".into(),
                            format!("{{{} keys}}", map.len()),
                            false,
                        ));
                    }
                }
                return;
            }
            for (k, v) in map {
                if *emitted >= MAX_LEAF_ENTRIES {
                    break;
                }
                let next_prefix = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                path.push(PathSeg::ObjKey(k.clone()));
                flatten_json(
                    v,
                    &next_prefix,
                    path,
                    depth + 1,
                    emitted,
                    seen,
                    out.as_deref_mut(),
                    key_paths.as_deref_mut(),
                );
                path.pop();
            }
        }
        Value::Array(arr) => {
            if depth >= MAX_NEST_DEPTH {
                if let Some(list) = out.as_deref_mut() {
                    let key = unique_flat_key(prefix, seen);
                    *emitted += 1;
                    list.push((key, "Array".into(), format!("[{} items]", arr.len()), false));
                }
                return;
            }
            for (i, v) in arr.iter().enumerate() {
                if *emitted >= MAX_LEAF_ENTRIES {
                    break;
                }
                let next_prefix = format!("{prefix}[{i}]");
                path.push(PathSeg::ArrIdx(i));
                flatten_json(
                    v,
                    &next_prefix,
                    path,
                    depth + 1,
                    emitted,
                    seen,
                    out.as_deref_mut(),
                    key_paths.as_deref_mut(),
                );
                path.pop();
            }
        }
        _ => {
            let key = unique_flat_key(prefix, seen);
            *emitted += 1;
            let t = match val {
                Value::Bool(_) => "Bool",
                Value::Number(_) => "Number",
                Value::String(_) => "String",
                Value::Null => "Null",
                _ => "Value",
            };
            if let Some(kp) = key_paths {
                kp.insert(key.clone(), path.clone());
            }
            if let Some(list) = out {
                list.push((key, t.into(), format_scalar(val), true));
            }
        }
    }
}

fn unlock_flags_recursive(val: &mut Value, key_hint: &str, depth: usize, count: &mut usize) {
    const KEYS: &[&str] = &[
        "flg", "flag", "unlock", "clear", "open", "cg", "fin", "gallery", "scene",
    ];
    if depth > MAX_NEST_DEPTH {
        return;
    }
    if is_es3_wrapper(val) {
        if let Some(inner) = val.as_object_mut().and_then(|o| o.get_mut("value")) {
            unlock_flags_recursive(inner, key_hint, depth + 1, count);
        }
        return;
    }
    match val {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                unlock_flags_recursive(v, k, depth + 1, count);
            }
        }
        Value::Array(arr) => {
            let low = key_hint.to_ascii_lowercase();
            let parent_is_flag = KEYS.iter().any(|kw| low.contains(kw));
            for item in arr.iter_mut() {
                if parent_is_flag {
                    if item.is_boolean() && item.as_bool() == Some(false) {
                        *item = json!(true);
                        *count += 1;
                    } else if item.as_i64() == Some(0) {
                        *item = json!(1);
                        *count += 1;
                    } else if item.is_object() || item.is_array() {
                        unlock_flags_recursive(item, key_hint, depth + 1, count);
                    }
                } else {
                    unlock_flags_recursive(item, "", depth + 1, count);
                }
            }
        }
        _ => {
            let low = key_hint.to_ascii_lowercase();
            if !low.is_empty() && KEYS.iter().any(|kw| low.contains(kw)) {
                if val.is_boolean() && val.as_bool() == Some(false) {
                    *val = json!(true);
                    *count += 1;
                } else if val.as_i64() == Some(0) {
                    *val = json!(1);
                    *count += 1;
                }
            }
        }
    }
}

impl UnityEs3SaveEditor {
    pub fn open(save_path: &Path, game_name: &str) -> CheatResult<Self> {
        let meta = fs::metadata(save_path)?;
        if meta.len() > MAX_SAVE_FILE_BYTES {
            return Err(CheatError::SaveFormat(format!(
                "存檔檔案過大 ({} MB)，超過 16 MB 安全上限",
                meta.len() / (1024 * 1024)
            )));
        }
        let raw_bytes = fs::read(save_path)?;
        let (encoding, had_bom, data) = if raw_bytes.len() >= 2
            && raw_bytes[0] == 0x1f
            && raw_bytes[1] == 0x8b
        {
            let mut dec = GzDecoder::new(raw_bytes.as_slice()).take(MAX_SAVE_FILE_BYTES + 1);
            let mut decompressed = Vec::new();
            dec.read_to_end(&mut decompressed).map_err(|e| {
                CheatError::SaveFormat(format!("GZip 存檔解壓失敗（可能已加密）: {e}"))
            })?;
            if decompressed.len() as u64 > MAX_SAVE_FILE_BYTES {
                return Err(CheatError::SaveFormat(
                    "GZip 存檔解壓後超過 16 MB 安全上限，已中止讀取".to_string(),
                ));
            }
            let s = String::from_utf8(decompressed).map_err(|_| {
                CheatError::SaveFormat("GZip 存檔解壓內容非 UTF-8 JSON".to_string())
            })?;
            let had_bom = s.starts_with('\u{feff}');
            let stripped = s.trim_start_matches('\u{feff}');
            let v: Value = serde_json::from_str(stripped)
                .map_err(|e| CheatError::SaveFormat(format!("GZip 內容非有效 JSON: {e}")))?;
            (SaveEncoding::GzipJson, had_bom, v)
        } else if let Ok(txt) = std::str::from_utf8(&raw_bytes) {
            let had_bom = txt.starts_with('\u{feff}');
            let stripped = txt.trim_start_matches('\u{feff}').trim();
            if let Ok(v) = serde_json::from_str::<Value>(stripped) {
                (SaveEncoding::PlainJson, had_bom, v)
            } else if let Some(decoded) = decode_base64_std(stripped) {
                let decoded_str = std::str::from_utf8(&decoded).map_err(|_| {
                    CheatError::SaveFormat(
                        "此 Unity 存檔為二進位或已加密格式，無法直接文字編輯（請改用「🔑 PlayerPrefs」或「🧠 記憶體掃描器」）"
                            .to_string(),
                    )
                })?;
                let inner_bom = decoded_str.starts_with('\u{feff}');
                let v: Value = serde_json::from_str(decoded_str.trim_start_matches('\u{feff}'))
                    .map_err(|_| {
                        CheatError::SaveFormat(
                            "此 Unity 存檔非明文 JSON/ES3（可能已加密），請改用「🔑 PlayerPrefs」或「🧠 記憶體掃描器」"
                                .to_string(),
                        )
                    })?;
                (SaveEncoding::Base64Json, inner_bom, v)
            } else {
                return Err(CheatError::SaveFormat(
                    "此 Unity 存檔非明文 JSON/ES3（可能已加密或自訂格式），請改用「🔑 PlayerPrefs」或「🧠 記憶體掃描器」"
                        .to_string(),
                ));
            }
        } else {
            return Err(CheatError::SaveFormat(
                "此 Unity 存檔為二進位或加密格式（如加密 ES3 / BinaryFormatter），請改用「🔑 PlayerPrefs」或「🧠 記憶體掃描器」"
                    .to_string(),
            ));
        };

        let mut ed = Self {
            save_path: save_path.to_path_buf(),
            game_name: game_name.to_string(),
            data,
            encoding,
            had_bom,
            key_paths: HashMap::new(),
        };
        ed.rebuild_index();
        Ok(ed)
    }

    fn rebuild_index(&mut self) {
        self.key_paths.clear();
        let mut path = Vec::new();
        let mut emitted = 0;
        let mut seen = HashMap::new();
        flatten_json(
            &self.data,
            "",
            &mut path,
            0,
            &mut emitted,
            &mut seen,
            None,
            Some(&mut self.key_paths),
        );
    }

    /// Returns `(key, type_label, raw_value_str, is_scalar)` including nested fields.
    pub fn get_entries(&self) -> Vec<(String, String, String, bool)> {
        let mut res = Vec::new();
        let mut path = Vec::new();
        let mut emitted = 0;
        let mut seen = HashMap::new();
        flatten_json(
            &self.data,
            "",
            &mut path,
            0,
            &mut emitted,
            &mut seen,
            Some(&mut res),
            None,
        );
        res
    }

    pub fn set_entry(&mut self, key: &str, raw_val: &str) -> bool {
        let Some(segs) = self.key_paths.get(key) else {
            return false;
        };
        let mut cur = &mut self.data;
        for seg in segs {
            match seg {
                PathSeg::ObjKey(k) => {
                    let Some(next) = cur.as_object_mut().and_then(|m| m.get_mut(k)) else {
                        return false;
                    };
                    cur = next;
                }
                PathSeg::ArrIdx(i) => {
                    let Some(next) = cur.as_array_mut().and_then(|a| a.get_mut(*i)) else {
                        return false;
                    };
                    cur = next;
                }
                PathSeg::Es3Value => {
                    let Some(next) = cur.as_object_mut().and_then(|m| m.get_mut("value")) else {
                        return false;
                    };
                    cur = next;
                }
            }
        }
        let Some(parsed) = parse_typed_scalar(cur, raw_val) else {
            return false;
        };
        *cur = parsed;
        true
    }

    pub fn unlock_all_flags(&mut self) -> usize {
        let mut count = 0;
        unlock_flags_recursive(&mut self.data, "", 0, &mut count);
        count
    }

    pub fn save(&self) -> CheatResult<PathBuf> {
        if self.save_path.exists() {
            create_save_backup(&self.save_path, &self.game_name)?;
        }
        let mut json_str = serde_json::to_string_pretty(&self.data)?;
        if self.had_bom {
            json_str.insert(0, '\u{feff}');
        }
        let out_bytes = match self.encoding {
            SaveEncoding::PlainJson => json_str.into_bytes(),
            SaveEncoding::GzipJson => {
                let mut enc = GzEncoder::new(Vec::new(), Compression::default());
                enc.write_all(json_str.as_bytes())?;
                enc.finish()?
            }
            SaveEncoding::Base64Json => encode_base64_std(json_str.as_bytes()).into_bytes(),
        };
        atomic_write(&self.save_path, &out_bytes)?;
        Ok(self.save_path.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_es3_and_plain_json_edit_roundtrip() {
        let dir = std::env::temp_dir().join("hgame_manager_test_es3");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("test_nested.es3");
        let sample = json!({
            "gold": { "__type": "int", "value": 100 },
            "heroName": { "__type": "string", "value": "Alice" },
            "player": {
                "__type": "PlayerData",
                "value": {
                    "hp": 50,
                    "cgFlags": [false, true, false]
                }
            },
            "meta.ver": 1
        });
        fs::write(&path, serde_json::to_string_pretty(&sample).unwrap()).unwrap();

        let mut ed = UnityEs3SaveEditor::open(&path, "TestGame").unwrap();
        let entries = ed.get_entries();
        assert!(entries
            .iter()
            .any(|(k, _, v, ok)| k == "gold" && v == "100" && *ok));
        assert!(entries
            .iter()
            .any(|(k, _, v, ok)| k == "player.hp" && v == "50" && *ok));
        assert!(entries
            .iter()
            .any(|(k, _, v, ok)| k == "player.cgFlags[0]" && v == "false" && *ok));
        assert!(entries
            .iter()
            .any(|(k, _, v, ok)| k == "meta.ver" && v == "1" && *ok));

        assert!(ed.set_entry("player.hp", "999"));
        assert!(!ed.set_entry("player.hp", "not_a_number"));
        assert!(ed.set_entry("heroName", "123"));
        assert_eq!(ed.data["heroName"]["value"], json!("123")); // preserves String type
        assert!(ed.set_entry("meta.ver", "2"));
        assert_eq!(ed.data["player"]["value"]["hp"], json!(999));
        assert_eq!(ed.data["meta.ver"], json!(2));

        let unlocked = ed.unlock_all_flags();
        assert_eq!(unlocked, 2);
        assert_eq!(
            ed.data["player"]["value"]["cgFlags"],
            json!([true, true, true])
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gzip_and_base64_json_roundtrip_and_padding() {
        assert!(decode_base64_std("AB=C").is_none());
        assert!(decode_base64_std("AAAA==AA").is_none());

        let dir = std::env::temp_dir().join("hgame_manager_test_enc");
        let _ = fs::create_dir_all(&dir);

        let gz_path = dir.join("save.dat");
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(br#"{"money":50}"#).unwrap();
        fs::write(&gz_path, enc.finish().unwrap()).unwrap();
        let mut ed = UnityEs3SaveEditor::open(&gz_path, "TestGz").unwrap();
        assert_eq!(ed.encoding, SaveEncoding::GzipJson);
        assert!(ed.set_entry("money", "9999"));
        assert_eq!(ed.data["money"], json!(9999));

        let b64_path = dir.join("save_b64.sav");
        let b64 = encode_base64_std(br#"{"score":10}"#);
        fs::write(&b64_path, b64).unwrap();
        let mut ed2 = UnityEs3SaveEditor::open(&b64_path, "TestB64").unwrap();
        assert_eq!(ed2.encoding, SaveEncoding::Base64Json);
        assert!(ed2.set_entry("score", "777"));
        assert_eq!(ed2.data["score"], json!(777));

        let _ = fs::remove_dir_all(&dir);
    }
}
