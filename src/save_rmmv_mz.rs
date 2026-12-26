//! RPG Maker MV (.rpgsave) and MZ (.rmmzsave) Save & Database Editor.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use serde_json::{json, Value};

use crate::backup::{atomic_write, create_save_backup};
use crate::error::{CheatError, CheatResult};
use crate::lzstring::{compress_to_base64, decompress_from_base64};

#[derive(Debug, Clone)]
pub struct ActorInfo {
    pub id: usize,
    pub name: String,
    pub level: i64,
    pub hp: i64,
    pub mhp: Option<i64>,
    pub mp: i64,
    pub mmp: Option<i64>,
    pub exp: i64,
    pub param_plus: [i64; 8],
}

#[derive(Debug, Clone)]
pub struct VarInfo {
    pub id: usize,
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct SwitchInfo {
    pub id: usize,
    pub name: String,
    pub value: bool,
}

#[derive(Debug, Clone)]
pub struct ItemInfo {
    pub id: usize,
    pub name: String,
    pub count: i64,
    pub description: String,
}

#[derive(Debug, Clone, Default)]
pub struct RmmvMzDatabase {
    pub variables: Vec<String>,
    pub switches: Vec<String>,
    pub actors: BTreeMap<usize, Value>,
    pub classes: BTreeMap<usize, Value>,
    pub items: BTreeMap<usize, Value>,
    pub weapons: BTreeMap<usize, Value>,
    pub armors: BTreeMap<usize, Value>,
}

impl RmmvMzDatabase {
    pub fn load(data_dir: Option<&Path>) -> Self {
        let mut db = Self::default();
        let Some(dir) = data_dir else {
            return db;
        };
        if !dir.exists() {
            return db;
        }
        let read_json = |fname: &str| -> Option<Value> {
            let raw = fs::read_to_string(dir.join(fname)).ok()?;
            let stripped = raw.trim_start_matches('\u{feff}');
            serde_json::from_str(stripped).ok()
        };

        if let Some(Value::Object(sys)) = read_json("System.json") {
            if let Some(Value::Array(arr)) = sys.get("variables") {
                db.variables = arr
                    .iter()
                    .map(|v| v.as_str().unwrap_or("").to_string())
                    .collect();
            }
            if let Some(Value::Array(arr)) = sys.get("switches") {
                db.switches = arr
                    .iter()
                    .map(|v| v.as_str().unwrap_or("").to_string())
                    .collect();
            }
        }

        let load_table = |fname: &str, target: &mut BTreeMap<usize, Value>| {
            if let Some(Value::Array(arr)) = read_json(fname) {
                for entry in arr {
                    if let Some(id) = entry.get("id").and_then(Value::as_u64) {
                        if id > 0 {
                            target.insert(id as usize, entry);
                        }
                    }
                }
            }
        };

        load_table("Actors.json", &mut db.actors);
        load_table("Classes.json", &mut db.classes);
        load_table("Items.json", &mut db.items);
        load_table("Weapons.json", &mut db.weapons);
        load_table("Armors.json", &mut db.armors);
        db
    }

    pub fn get_base_mhp_mmp(&self, class_id: usize, level: i64) -> (Option<i64>, Option<i64>) {
        let Some(cls) = self.classes.get(&class_id) else {
            return (None, None);
        };
        let Some(params) = cls.get("params").and_then(Value::as_array) else {
            return (None, None);
        };
        if params.len() < 2 {
            return (None, None);
        }
        let lv = level.max(1) as usize;
        let mhp = params[0]
            .as_array()
            .and_then(|a| a.get(lv.min(a.len().saturating_sub(1))))
            .and_then(Value::as_i64);
        let mmp = params[1]
            .as_array()
            .and_then(|a| a.get(lv.min(a.len().saturating_sub(1))))
            .and_then(Value::as_i64);
        (mhp, mmp)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RmSaveFormat {
    Rmmz,
    RmmzRaw,
    Rmmv,
    Json,
}

fn unwrap_list(node: Option<&Value>) -> &[Value] {
    match node {
        Some(Value::Array(a)) => a.as_slice(),
        Some(Value::Object(m)) => m
            .get("@a")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]),
        _ => &[],
    }
}

fn unwrap_list_mut(node: &mut Value) -> Option<&mut Vec<Value>> {
    match node {
        Value::Array(a) => Some(a),
        Value::Object(m) => m.get_mut("@a").and_then(Value::as_array_mut),
        _ => None,
    }
}

pub fn load_rm_save_file(save_path: &Path) -> CheatResult<(Value, RmSaveFormat)> {
    let raw = fs::read(save_path)?;
    let is_mz_ext = save_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("rmmzsave"));

    if is_mz_ext || raw.first() == Some(&b'x') {
        // RMMZ: UTF-8 encoded Latin-1 string of zlib stream
        if let Ok(utf8_str) = std::str::from_utf8(&raw) {
            let latin1: Vec<u8> = utf8_str.chars().map(|c| (c as u32 & 0xFF) as u8).collect();
            let mut dec = ZlibDecoder::new(latin1.as_slice());
            let mut out = String::new();
            if dec.read_to_string(&mut out).is_ok() {
                if let Ok(val) = serde_json::from_str::<Value>(&out) {
                    return Ok((val, RmSaveFormat::Rmmz));
                }
            }
        }
        // Raw zlib fallback
        let mut dec = ZlibDecoder::new(raw.as_slice());
        let mut out = String::new();
        if dec.read_to_string(&mut out).is_ok() {
            if let Ok(val) = serde_json::from_str::<Value>(&out) {
                return Ok((val, RmSaveFormat::RmmzRaw));
            }
        }
    }

    let text = String::from_utf8_lossy(&raw)
        .trim_start_matches('\u{feff}')
        .trim()
        .to_string();
    if text.starts_with('{') || text.starts_with('[') {
        if let Ok(val) = serde_json::from_str::<Value>(&text) {
            return Ok((val, RmSaveFormat::Json));
        }
    }

    if let Some(dec_str) = decompress_from_base64(&text) {
        if dec_str.starts_with('{') || dec_str.starts_with('[') {
            let val: Value = serde_json::from_str(&dec_str)?;
            return Ok((val, RmSaveFormat::Rmmv));
        }
    }

    Err(CheatError::SaveFormat(format!(
        "無法解析 RPG Maker 存檔格式: {}",
        save_path.display()
    )))
}

pub fn save_rm_save_file(
    save_path: &Path,
    data: &Value,
    fmt: RmSaveFormat,
    game_name: &str,
) -> CheatResult<PathBuf> {
    if save_path.exists() {
        create_save_backup(save_path, game_name)?;
    }
    let json_str = serde_json::to_string(data)?;
    match fmt {
        RmSaveFormat::Rmmz => {
            let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
            enc.write_all(json_str.as_bytes())?;
            let comp = enc.finish()?;
            let utf8_latin1: String = comp.into_iter().map(|b| b as char).collect();
            atomic_write(save_path, utf8_latin1.as_bytes())?;
        }
        RmSaveFormat::RmmzRaw => {
            let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
            enc.write_all(json_str.as_bytes())?;
            let comp = enc.finish()?;
            atomic_write(save_path, &comp)?;
        }
        RmSaveFormat::Json => {
            atomic_write(save_path, json_str.as_bytes())?;
        }
        RmSaveFormat::Rmmv => {
            let b64 = compress_to_base64(&json_str);
            atomic_write(save_path, b64.as_bytes())?;
        }
    }
    Ok(save_path.to_path_buf())
}

pub struct RmmvMzSaveEditor {
    pub save_path: PathBuf,
    pub game_name: String,
    pub data: Value,
    pub fmt: RmSaveFormat,
    pub db: RmmvMzDatabase,
}

impl RmmvMzSaveEditor {
    pub fn open(save_path: &Path, data_dir: Option<&Path>, game_name: &str) -> CheatResult<Self> {
        let (data, fmt) = load_rm_save_file(save_path)?;
        let db = RmmvMzDatabase::load(data_dir);
        Ok(Self {
            save_path: save_path.to_path_buf(),
            game_name: game_name.to_string(),
            data,
            fmt,
            db,
        })
    }

    pub fn get_gold(&self) -> i64 {
        self.data
            .get("party")
            .and_then(|p| p.get("_gold"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
    }

    pub fn set_gold(&mut self, val: i64) {
        if let Some(party) = self.data.get_mut("party").and_then(Value::as_object_mut) {
            party.insert("_gold".into(), json!(val.max(0)));
        }
    }

    pub fn get_actors(&self) -> Vec<ActorInfo> {
        let arr = unwrap_list(self.data.get("actors").and_then(|a| a.get("_data")));
        let mut res = Vec::new();
        for (idx, act) in arr.iter().enumerate() {
            if idx == 0 || !act.is_object() {
                continue;
            }
            let db_name = self
                .db
                .actors
                .get(&idx)
                .and_then(|a| a.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let name = act
                .get("_name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(db_name);
            let name = if name.is_empty() {
                format!("Actor #{idx}")
            } else {
                name.to_string()
            };

            let level = act.get("_level").and_then(Value::as_i64).unwrap_or(1);
            let class_id = act.get("_classId").and_then(Value::as_u64).unwrap_or(1) as usize;
            let hp = act.get("_hp").and_then(Value::as_i64).unwrap_or(100);
            let mp = act.get("_mp").and_then(Value::as_i64).unwrap_or(0);
            let exp = act
                .get("_exp")
                .and_then(|e| e.get(class_id.to_string()))
                .and_then(Value::as_i64)
                .unwrap_or(0);

            let pplus_slice = unwrap_list(act.get("_paramPlus"));
            let mut param_plus = [0i64; 8];
            for (i, slot) in param_plus.iter_mut().enumerate() {
                *slot = pplus_slice.get(i).and_then(Value::as_i64).unwrap_or(0);
            }
            let (bmhp, bmmp) = self.db.get_base_mhp_mmp(class_id, level);

            res.push(ActorInfo {
                id: idx,
                name,
                level,
                hp,
                mhp: bmhp.map(|b| b + param_plus[0]),
                mp,
                mmp: bmmp.map(|b| b + param_plus[1]),
                exp,
                param_plus,
            });
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_actor(
        &mut self,
        actor_id: usize,
        level: Option<i64>,
        hp: Option<i64>,
        mp: Option<i64>,
        exp: Option<i64>,
        param_plus: Option<[i64; 8]>,
        mhp: Option<i64>,
        mmp: Option<i64>,
        sync_max: bool,
    ) -> bool {
        let Some(actors_node) = self.data.get_mut("actors").and_then(|a| a.get_mut("_data")) else {
            return false;
        };
        let Some(arr) = unwrap_list_mut(actors_node) else {
            return false;
        };
        let Some(act) = arr.get_mut(actor_id) else {
            return false;
        };
        if !act.is_object() {
            return false;
        }

        let old_hp = act.get("_hp").and_then(Value::as_i64).unwrap_or(0);
        let old_mp = act.get("_mp").and_then(Value::as_i64).unwrap_or(0);
        let mut cur_pp = [0i64; 8];
        {
            let slice = unwrap_list(act.get("_paramPlus"));
            for (i, slot) in cur_pp.iter_mut().enumerate() {
                *slot = slice.get(i).and_then(Value::as_i64).unwrap_or(0);
            }
        }
        if let Some(pp) = param_plus {
            cur_pp = pp;
        }

        if let Some(lv) = level {
            act["_level"] = json!(lv.max(1));
        }
        let new_lv = act.get("_level").and_then(Value::as_i64).unwrap_or(1);
        let class_id = act.get("_classId").and_then(Value::as_u64).unwrap_or(1) as usize;
        let (bmhp, bmmp) = self.db.get_base_mhp_mmp(class_id, new_lv);

        if let Some(target_mhp) = mhp {
            if let Some(b) = bmhp {
                cur_pp[0] = target_mhp.saturating_sub(b);
            } else {
                cur_pp[0] = cur_pp[0].saturating_add(target_mhp.saturating_sub(old_hp));
            }
        } else if sync_max {
            if let Some(new_hp) = hp {
                if let Some(b) = bmhp {
                    if new_hp > b.saturating_add(cur_pp[0]) || param_plus.is_none() {
                        cur_pp[0] = new_hp.saturating_sub(b);
                    }
                } else if new_hp > old_hp {
                    cur_pp[0] = cur_pp[0].saturating_add(new_hp.saturating_sub(old_hp));
                }
            }
        }

        if let Some(target_mmp) = mmp {
            if let Some(b) = bmmp {
                cur_pp[1] = target_mmp.saturating_sub(b);
            } else {
                cur_pp[1] = cur_pp[1].saturating_add(target_mmp.saturating_sub(old_mp));
            }
        } else if sync_max {
            if let Some(new_mp) = mp {
                if let Some(b) = bmmp {
                    if new_mp > b.saturating_add(cur_pp[1]) || param_plus.is_none() {
                        cur_pp[1] = new_mp.saturating_sub(b);
                    }
                } else if new_mp > old_mp {
                    cur_pp[1] = cur_pp[1].saturating_add(new_mp.saturating_sub(old_mp));
                }
            }
        }

        if let Some(v) = hp {
            act["_hp"] = json!(v.max(1));
        }
        if let Some(v) = mp {
            act["_mp"] = json!(v.max(0));
        }
        if let Some(v) = exp {
            if let Some(exp_map) = act.get_mut("_exp").and_then(Value::as_object_mut) {
                exp_map.insert(class_id.to_string(), json!(v.max(0)));
            }
        }

        let pp_vec: Vec<Value> = cur_pp.iter().map(|&x| json!(x)).collect();
        if let Some(node) = act.get_mut("_paramPlus") {
            if let Some(a) = unwrap_list_mut(node) {
                *a = pp_vec;
            } else {
                *node = Value::Array(pp_vec);
            }
        } else {
            act["_paramPlus"] = Value::Array(pp_vec);
        }
        true
    }

    pub fn max_all_actors(&mut self, level: i64, bonus: i64) -> usize {
        let ids: Vec<usize> = self.get_actors().into_iter().map(|a| a.id).collect();
        for id in &ids {
            self.update_actor(
                *id,
                Some(level),
                Some(99999),
                Some(99999),
                Some(9_999_999),
                Some([bonus; 8]),
                None,
                None,
                true,
            );
        }
        ids.len()
    }

    pub fn get_variables(&self) -> Vec<VarInfo> {
        let raw = unwrap_list(self.data.get("variables").and_then(|v| v.get("_data")));
        let max_len = raw.len().max(self.db.variables.len());
        let mut res = Vec::new();
        for i in 1..max_len {
            let name = self.db.variables.get(i).cloned().unwrap_or_default();
            let val = raw.get(i).filter(|v| !v.is_null());
            if !name.is_empty() || val.is_some() {
                let val_str = match val {
                    Some(Value::String(s)) => s.clone(),
                    Some(v) => v.to_string(),
                    None => "0".into(),
                };
                res.push(VarInfo {
                    id: i,
                    name: if name.is_empty() {
                        format!("變數 #{i}")
                    } else {
                        name
                    },
                    value: val_str,
                });
            }
        }
        res
    }

    pub fn set_variable(&mut self, var_id: usize, raw_val: &str) {
        let Some(vnode) = self
            .data
            .get_mut("variables")
            .and_then(|v| v.get_mut("_data"))
        else {
            return;
        };
        let Some(arr) = unwrap_list_mut(vnode) else {
            return;
        };
        while arr.len() <= var_id {
            arr.push(Value::Null);
        }
        let parsed = if let Ok(i) = raw_val.trim().parse::<i64>() {
            json!(i)
        } else if let Ok(f) = raw_val.trim().parse::<f64>() {
            if f.is_finite() {
                json!(f)
            } else {
                json!(raw_val)
            }
        } else {
            json!(raw_val)
        };
        arr[var_id] = parsed;
    }

    pub fn get_switches(&self) -> Vec<SwitchInfo> {
        let raw = unwrap_list(self.data.get("switches").and_then(|v| v.get("_data")));
        let max_len = raw.len().max(self.db.switches.len());
        let mut res = Vec::new();
        for i in 1..max_len {
            let name = self.db.switches.get(i).cloned().unwrap_or_default();
            let raw_v = raw.get(i);
            let val = raw_v.and_then(Value::as_bool).unwrap_or(false);
            if !name.is_empty() || raw_v.is_some_and(|v| !v.is_null()) {
                res.push(SwitchInfo {
                    id: i,
                    name: if name.is_empty() {
                        format!("開關 #{i}")
                    } else {
                        name
                    },
                    value: val,
                });
            }
        }
        res
    }

    pub fn set_switch(&mut self, switch_id: usize, value: bool) {
        let Some(snode) = self
            .data
            .get_mut("switches")
            .and_then(|v| v.get_mut("_data"))
        else {
            return;
        };
        let Some(arr) = unwrap_list_mut(snode) else {
            return;
        };
        while arr.len() <= switch_id {
            arr.push(Value::Null);
        }
        arr[switch_id] = json!(value);
    }

    pub fn unlock_cg_switches(&mut self, unlock_all: bool) -> usize {
        const KEYWORDS: &[&str] = &[
            "cg",
            "回想",
            "全開",
            "クリア",
            "clear",
            "解放",
            "回憶",
            "回忆",
            "scene",
            "h_",
            "ev",
            "open",
            "gallery",
        ];
        let switches = self.get_switches();
        let mut count = 0;
        for sw in switches {
            let low = sw.name.to_lowercase();
            if unlock_all || KEYWORDS.iter().any(|k| low.contains(k)) {
                self.set_switch(sw.id, true);
                count += 1;
            }
        }
        count
    }

    pub fn get_inventory(&self, category: &str) -> Vec<ItemInfo> {
        let (field, catalog) = match category {
            "weapons" => ("_weapons", &self.db.weapons),
            "armors" => ("_armors", &self.db.armors),
            _ => ("_items", &self.db.items),
        };
        let bag = self
            .data
            .get("party")
            .and_then(|p| p.get(field))
            .and_then(Value::as_object);

        let mut all_ids: BTreeSet<usize> = catalog.keys().copied().collect();
        if let Some(map) = bag {
            for k in map.keys() {
                if let Ok(id) = k.parse::<usize>() {
                    all_ids.insert(id);
                }
            }
        }

        let mut res = Vec::new();
        for iid in all_ids {
            let info = catalog.get(&iid);
            let name = info
                .and_then(|v| v.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let desc = info
                .and_then(|v| v.get("description"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let count = bag
                .and_then(|m| m.get(&iid.to_string()))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            if !name.is_empty() || count > 0 {
                res.push(ItemInfo {
                    id: iid,
                    name: if name.is_empty() {
                        format!("{category} #{iid}")
                    } else {
                        name.to_string()
                    },
                    count,
                    description: desc.replace('\n', " "),
                });
            }
        }
        res
    }

    pub fn set_item_count(&mut self, category: &str, item_id: usize, count: i64) {
        let field = match category {
            "weapons" => "_weapons",
            "armors" => "_armors",
            _ => "_items",
        };
        if let Some(party) = self.data.get_mut("party").and_then(Value::as_object_mut) {
            let bag = party.entry(field).or_insert_with(|| json!({}));
            if let Some(map) = bag.as_object_mut() {
                if count <= 0 {
                    map.remove(&item_id.to_string());
                } else {
                    map.insert(item_id.to_string(), json!(count));
                }
            }
        }
    }

    pub fn give_all_items(&mut self, count: i64) -> usize {
        let mut added = 0;
        for (cat, catalog) in [
            ("items", self.db.items.clone()),
            ("weapons", self.db.weapons.clone()),
            ("armors", self.db.armors.clone()),
        ] {
            for (id, info) in catalog {
                let name = info
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if !name.is_empty() && !name.starts_with('-') {
                    self.set_item_count(cat, id, count);
                    added += 1;
                }
            }
        }
        added
    }

    pub fn save(&self) -> CheatResult<PathBuf> {
        save_rm_save_file(&self.save_path, &self.data, self.fmt, &self.game_name)
    }
}
