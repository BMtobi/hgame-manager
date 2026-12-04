//! Unity Easy Save 3 (.es3) & JSON Save Editor.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::backup::{atomic_write, create_save_backup};
use crate::error::CheatResult;

pub struct UnityEs3SaveEditor {
    pub save_path: PathBuf,
    pub game_name: String,
    pub data: Value,
}

impl UnityEs3SaveEditor {
    pub fn open(save_path: &Path, game_name: &str) -> CheatResult<Self> {
        let raw = fs::read_to_string(save_path)?;
        let stripped = raw.trim_start_matches('\u{feff}');
        let data: Value = serde_json::from_str(stripped)?;
        Ok(Self {
            save_path: save_path.to_path_buf(),
            game_name: game_name.to_string(),
            data,
        })
    }

    /// Returns `(key, type_label, raw_value_str, is_scalar)` so UI displays `[type] value`
    /// while editing only the raw value without corrupting types.
    pub fn get_entries(&self) -> Vec<(String, String, String, bool)> {
        let mut res = Vec::new();
        if let Some(map) = self.data.as_object() {
            for (k, v) in map {
                if let Some(obj) = v.as_object() {
                    if let (Some(t), Some(val)) = (obj.get("__type"), obj.get("value")) {
                        let raw = match val {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        let is_scalar = !val.is_array() && !val.is_object();
                        res.push((
                            k.clone(),
                            t.as_str().unwrap_or("Object").to_string(),
                            raw,
                            is_scalar,
                        ));
                        continue;
                    }
                }
                let raw = match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                let is_scalar = !v.is_array() && !v.is_object();
                res.push((k.clone(), "Value".into(), raw, is_scalar));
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

        if let Some(map) = self.data.as_object_mut() {
            if let Some(cur) = map.get_mut(key) {
                if let Some(obj) = cur.as_object_mut() {
                    if obj.contains_key("value") {
                        obj.insert("value".into(), parsed);
                        return;
                    }
                }
                *cur = parsed;
            }
        }
    }

    pub fn unlock_all_flags(&mut self) -> usize {
        const KEYS: &[&str] = &["flg", "flag", "unlock", "clear", "open", "cg", "fin"];
        let mut count = 0;
        if let Some(map) = self.data.as_object_mut() {
            for (k, v) in map.iter_mut() {
                let low = k.to_lowercase();
                if KEYS.iter().any(|kw| low.contains(kw)) {
                    if let Some(obj) = v.as_object_mut() {
                        if let Some(val) = obj.get_mut("value") {
                            if val.is_boolean() {
                                *val = json!(true);
                                count += 1;
                            } else if val.as_i64() == Some(0) {
                                *val = json!(1);
                                count += 1;
                            }
                        }
                    }
                }
            }
        }
        count
    }

    pub fn save(&self) -> CheatResult<PathBuf> {
        if self.save_path.exists() {
            create_save_backup(&self.save_path, &self.game_name)?;
        }
        let out = serde_json::to_string_pretty(&self.data)?;
        atomic_write(&self.save_path, out.as_bytes())?;
        Ok(self.save_path.clone())
    }
}
