//! RPG Maker XP (.rxdata), VX (.rvdata), and VX Ace (.rvdata2) Save & Database Editor.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

use crate::backup::{atomic_write, create_save_backup};
use crate::error::{CheatError, CheatResult};
use crate::rb_marshal::{MarshalDoc, NodeId, RubyVal};
use crate::rgss_archive::read_rgss_archive;
use crate::save_rmmv_mz::{ActorInfo, ItemInfo, SwitchInfo, VarInfo};

#[derive(Debug, Clone)]
pub struct RgssDbItem {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Default)]
pub struct RgssDatabase {
    pub variables: Vec<String>,
    pub switches: Vec<String>,
    pub actors: BTreeMap<usize, RgssDbItem>,
    pub items: BTreeMap<usize, RgssDbItem>,
    pub weapons: BTreeMap<usize, RgssDbItem>,
    pub armors: BTreeMap<usize, RgssDbItem>,
    actor_params_doc: Option<(MarshalDoc, BTreeMap<usize, NodeId>)>,
    class_params_doc: Option<(MarshalDoc, BTreeMap<usize, NodeId>)>,
}

impl RgssDatabase {
    pub fn load(game_dir: &Path) -> Self {
        let mut db = Self::default();
        let mut raw_blobs: HashMap<String, Vec<u8>> = HashMap::new();

        for sub in ["Patch", "Data", "Game/Data", "Game 簡体字/Data"] {
            let d = game_dir.join(sub);
            if let Ok(rd) = fs::read_dir(&d) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                        if matches!(ext.to_lowercase().as_str(), "rxdata" | "rvdata" | "rvdata2") {
                            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                                let low = stem.to_lowercase();
                                if matches!(
                                    low.as_str(),
                                    "system"
                                        | "actors"
                                        | "classes"
                                        | "items"
                                        | "weapons"
                                        | "armors"
                                ) && !raw_blobs.contains_key(&low)
                                {
                                    if let Ok(bytes) = fs::read(&p) {
                                        raw_blobs.insert(low, bytes);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Fallback: encrypted .rgssad / .rgss3a archive
        if !raw_blobs.contains_key("system") {
            let targets: HashSet<String> =
                ["system", "actors", "classes", "items", "weapons", "armors"]
                    .iter()
                    .flat_map(|n| {
                        ["rxdata", "rvdata", "rvdata2"]
                            .iter()
                            .map(move |e| format!("data/{n}.{e}"))
                    })
                    .collect();

            for entry in WalkDir::new(game_dir).max_depth(3).into_iter().flatten() {
                let p = entry.path();
                if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                    if matches!(ext.to_lowercase().as_str(), "rgssad" | "rgss2a" | "rgss3a") {
                        if let Ok(extracted) = read_rgss_archive(p, Some(&targets)) {
                            for (k, v) in extracted {
                                if let Some(stem) =
                                    Path::new(&k).file_stem().and_then(|s| s.to_str())
                                {
                                    raw_blobs.entry(stem.to_lowercase()).or_insert(v);
                                }
                            }
                            if raw_blobs.contains_key("system") {
                                break;
                            }
                        }
                    }
                }
            }
        }

        if let Some(sys_raw) = raw_blobs.get("system") {
            if let Ok(doc) = MarshalDoc::loads_all(sys_raw) {
                if let Some(&root) = doc.roots.first() {
                    if let Some(vid) = doc.obj_ivar(root, "variables") {
                        if let RubyVal::Array(arr) = doc.get(vid) {
                            db.variables = arr.iter().map(|&id| doc.as_string(id)).collect();
                        }
                    }
                    if let Some(sid) = doc.obj_ivar(root, "switches") {
                        if let RubyVal::Array(arr) = doc.get(sid) {
                            db.switches = arr.iter().map(|&id| doc.as_string(id)).collect();
                        }
                    }
                }
            }
        }

        let parse_items = |blob: &[u8]| -> BTreeMap<usize, RgssDbItem> {
            let mut map = BTreeMap::new();
            if let Ok(doc) = MarshalDoc::loads_all(blob) {
                if let Some(&root) = doc.roots.first() {
                    if let RubyVal::Array(arr) = doc.get(root) {
                        for (idx, &nid) in arr.iter().enumerate() {
                            if idx == 0 {
                                continue;
                            }
                            if let Some(name_id) = doc.obj_ivar(nid, "name") {
                                let name = doc.as_string(name_id);
                                let desc = doc
                                    .obj_ivar(nid, "description")
                                    .map(|d| doc.as_string(d))
                                    .unwrap_or_default();
                                map.insert(
                                    idx,
                                    RgssDbItem {
                                        name,
                                        description: desc,
                                    },
                                );
                            }
                        }
                    }
                }
            }
            map
        };

        if let Some(b) = raw_blobs.get("actors") {
            db.actors = parse_items(b);
            if let Ok(doc) = MarshalDoc::loads_all(b) {
                let mut tbls = BTreeMap::new();
                if let Some(&root) = doc.roots.first() {
                    if let RubyVal::Array(arr) = doc.get(root) {
                        for (idx, &nid) in arr.iter().enumerate() {
                            if idx > 0 {
                                if let Some(pid) = doc.obj_ivar(nid, "parameters") {
                                    tbls.insert(idx, pid);
                                }
                            }
                        }
                    }
                }
                if !tbls.is_empty() {
                    db.actor_params_doc = Some((doc, tbls));
                }
            }
        }
        if let Some(b) = raw_blobs.get("classes") {
            if let Ok(doc) = MarshalDoc::loads_all(b) {
                let mut tbls = BTreeMap::new();
                if let Some(&root) = doc.roots.first() {
                    if let RubyVal::Array(arr) = doc.get(root) {
                        for (idx, &nid) in arr.iter().enumerate() {
                            if idx > 0 {
                                if let Some(pid) = doc.obj_ivar(nid, "params") {
                                    tbls.insert(idx, pid);
                                }
                            }
                        }
                    }
                }
                if !tbls.is_empty() {
                    db.class_params_doc = Some((doc, tbls));
                }
            }
        }
        if let Some(b) = raw_blobs.get("items") {
            db.items = parse_items(b);
        }
        if let Some(b) = raw_blobs.get("weapons") {
            db.weapons = parse_items(b);
        }
        if let Some(b) = raw_blobs.get("armors") {
            db.armors = parse_items(b);
        }

        db
    }

    pub fn get_base_mhp_mmp(
        &self,
        actor_id: usize,
        class_id: usize,
        level: i64,
    ) -> (Option<i64>, Option<i64>) {
        let lv = level.max(1) as usize;
        if let Some((doc, tbls)) = &self.class_params_doc {
            if let Some(&tid) = tbls.get(&class_id) {
                let mhp = doc.table_read_2d(tid, 0, lv).map(i64::from);
                let mmp = doc.table_read_2d(tid, 1, lv).map(i64::from);
                if mhp.is_some() && mmp.is_some() {
                    return (mhp, mmp);
                }
            }
        }
        if let Some((doc, tbls)) = &self.actor_params_doc {
            if let Some(&tid) = tbls.get(&actor_id) {
                let mhp = doc.table_read_2d(tid, 0, lv).map(i64::from);
                let msp = doc.table_read_2d(tid, 1, lv).map(i64::from);
                if mhp.is_some() && msp.is_some() {
                    return (mhp, msp);
                }
            }
        }
        (None, None)
    }
}

pub struct RgssSaveEditor {
    pub save_path: PathBuf,
    pub game_name: String,
    pub doc: MarshalDoc,
    pub db: RgssDatabase,
    party_id: Option<NodeId>,
    actors_id: Option<NodeId>,
    vars_id: Option<NodeId>,
    switches_id: Option<NodeId>,
}

impl RgssSaveEditor {
    pub fn open(save_path: &Path, game_dir: &Path, game_name: &str) -> CheatResult<Self> {
        let raw = fs::read(save_path)?;
        let doc = MarshalDoc::loads_all(&raw)?;
        if doc.roots.is_empty() {
            return Err(CheatError::SaveFormat(
                "RGSS 存檔不包含有效的 Ruby Marshal 根物件".to_string(),
            ));
        }
        let db = RgssDatabase::load(game_dir);

        let mut party_id = None;
        let mut actors_id = None;
        let mut vars_id = None;
        let mut switches_id = None;

        for &r in &doc.roots {
            if let Some(cname) = doc.obj_class(r) {
                match cname.as_str() {
                    "Game_Party" => party_id = Some(r),
                    "Game_Actors" => actors_id = Some(r),
                    "Game_Variables" => vars_id = Some(r),
                    "Game_Switches" => switches_id = Some(r),
                    _ => {}
                }
            } else if let RubyVal::Hash { pairs, .. } = doc.get(r) {
                for &(k, v) in pairs {
                    let kname = doc.as_string(k);
                    let cname = doc.obj_class(v).unwrap_or_default();
                    if kname == "party" || cname == "Game_Party" {
                        party_id = Some(v);
                    } else if kname == "actors" || cname == "Game_Actors" {
                        actors_id = Some(v);
                    } else if kname == "variables" || cname == "Game_Variables" {
                        vars_id = Some(v);
                    } else if kname == "switches" || cname == "Game_Switches" {
                        switches_id = Some(v);
                    }
                }
            }
        }
        if party_id.is_none() && actors_id.is_none() && vars_id.is_none() && switches_id.is_none() {
            return Err(CheatError::SaveFormat(
                "RGSS 存檔缺少核心 Game_Party / Game_Actors / Game_Variables / Game_Switches 物件"
                    .to_string(),
            ));
        }

        Ok(Self {
            save_path: save_path.to_path_buf(),
            game_name: game_name.to_string(),
            doc,
            db,
            party_id,
            actors_id,
            vars_id,
            switches_id,
        })
    }

    pub fn get_gold(&self) -> i64 {
        self.party_id
            .and_then(|p| self.doc.obj_ivar(p, "gold"))
            .and_then(|v| self.doc.as_i64(v))
            .unwrap_or(0)
    }

    pub fn set_gold(&mut self, val: i64) {
        if let Some(pid) = self.party_id {
            let v = self.doc.alloc(RubyVal::Fixnum(val.max(0)));
            self.doc.obj_set_ivar(pid, "gold", v);
        }
    }

    fn read_actor_bonuses(&self, act_id: NodeId) -> [i64; 8] {
        let mut out = [0i64; 8];
        if let Some(pp_id) = self.doc.obj_ivar(act_id, "param_plus") {
            match self.doc.get(pp_id) {
                RubyVal::Userdef { .. } => {
                    let vals = self.doc.table_unpack_1d(pp_id);
                    for (i, &v) in vals.iter().take(8).enumerate() {
                        out[i] = i64::from(v);
                    }
                    return out;
                }
                RubyVal::Array(arr) => {
                    for (i, &nid) in arr.iter().take(8).enumerate() {
                        out[i] = self.doc.as_i64(nid).unwrap_or(0);
                    }
                    return out;
                }
                _ => {}
            }
        }
        let xp_fields = [
            "maxhp_plus",
            "maxsp_plus",
            "str_plus",
            "dex_plus",
            "agi_plus",
            "int_plus",
        ];
        for (i, field) in xp_fields.iter().enumerate() {
            out[i] = self
                .doc
                .obj_ivar(act_id, field)
                .and_then(|v| self.doc.as_i64(v))
                .unwrap_or(0);
        }
        out
    }

    fn write_actor_bonuses(&mut self, act_id: NodeId, bonuses: [i64; 8]) {
        if let Some(pp_id) = self.doc.obj_ivar(act_id, "param_plus") {
            match self.doc.get(pp_id).clone() {
                RubyVal::Userdef { .. } => {
                    let ints: Vec<i32> = bonuses
                        .iter()
                        .map(|&v| v.clamp(i16::MIN as i64, i16::MAX as i64) as i32)
                        .collect();
                    self.doc.table_pack_1d(pp_id, &ints);
                    return;
                }
                RubyVal::Array(_) => {
                    let new_ids: Vec<NodeId> = bonuses
                        .iter()
                        .map(|&v| self.doc.alloc(RubyVal::Fixnum(v)))
                        .collect();
                    *self.doc.get_mut(pp_id) = RubyVal::Array(new_ids);
                    return;
                }
                _ => {}
            }
        }
        let xp_fields = [
            "maxhp_plus",
            "maxsp_plus",
            "str_plus",
            "dex_plus",
            "agi_plus",
            "int_plus",
        ];
        for (i, field) in xp_fields.iter().enumerate() {
            let nid = self.doc.alloc(RubyVal::Fixnum(bonuses[i]));
            self.doc.obj_set_ivar(act_id, field, nid);
        }
    }

    pub fn get_actors(&self) -> Vec<ActorInfo> {
        let Some(aid) = self.actors_id else {
            return Vec::new();
        };
        let Some(data_id) = self.doc.obj_ivar(aid, "data") else {
            return Vec::new();
        };
        let RubyVal::Array(arr) = self.doc.get(data_id) else {
            return Vec::new();
        };

        let mut res = Vec::new();
        for (idx, &act_id) in arr.iter().enumerate() {
            if idx == 0 || !matches!(self.doc.get(act_id), RubyVal::Object { .. }) {
                continue;
            }
            let raw_name = self
                .doc
                .obj_ivar(act_id, "name")
                .map(|n| self.doc.as_string(n))
                .unwrap_or_default();
            let name = if !raw_name.is_empty() {
                raw_name
            } else {
                self.db
                    .actors
                    .get(&idx)
                    .map(|a| a.name.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("Actor #{idx}"))
            };
            let level = self
                .doc
                .obj_ivar(act_id, "level")
                .and_then(|v| self.doc.as_i64(v))
                .unwrap_or(1);
            let class_id = self
                .doc
                .obj_ivar(act_id, "class_id")
                .and_then(|v| self.doc.as_i64(v))
                .unwrap_or(1) as usize;
            let hp = self
                .doc
                .obj_ivar(act_id, "hp")
                .and_then(|v| self.doc.as_i64(v))
                .unwrap_or(0);
            let mp = self
                .doc
                .obj_ivar(act_id, "sp")
                .or_else(|| self.doc.obj_ivar(act_id, "mp"))
                .and_then(|v| self.doc.as_i64(v))
                .unwrap_or(0);

            let exp = self
                .doc
                .obj_ivar(act_id, "exp")
                .map(|eid| match self.doc.get(eid) {
                    RubyVal::Hash { pairs, .. } => pairs
                        .iter()
                        .find(|(k, _)| self.doc.as_i64(*k) == Some(class_id as i64))
                        .and_then(|(_, v)| self.doc.as_i64(*v))
                        .unwrap_or(0),
                    _ => self.doc.as_i64(eid).unwrap_or(0),
                })
                .unwrap_or(0);

            let bonuses = self.read_actor_bonuses(act_id);
            let (bmhp, bmmp) = self.db.get_base_mhp_mmp(idx, class_id, level);

            res.push(ActorInfo {
                id: idx,
                name,
                level,
                hp,
                mhp: bmhp.map(|b| b + bonuses[0]),
                mp,
                mmp: bmmp.map(|b| b + bonuses[1]),
                exp,
                param_plus: bonuses,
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
        let act_id = {
            let Some(aid) = self.actors_id else {
                return false;
            };
            let Some(data_id) = self.doc.obj_ivar(aid, "data") else {
                return false;
            };
            let RubyVal::Array(arr) = self.doc.get(data_id) else {
                return false;
            };
            match arr.get(actor_id).copied() {
                Some(id) if matches!(self.doc.get(id), RubyVal::Object { .. }) => id,
                _ => return false,
            }
        };

        let old_hp = self
            .doc
            .obj_ivar(act_id, "hp")
            .and_then(|v| self.doc.as_i64(v))
            .unwrap_or(0);
        let has_sp = self.doc.obj_ivar(act_id, "sp").is_some();
        let old_mp = self
            .doc
            .obj_ivar(act_id, if has_sp { "sp" } else { "mp" })
            .and_then(|v| self.doc.as_i64(v))
            .unwrap_or(0);

        let mut cur_bonuses = self.read_actor_bonuses(act_id);
        if let Some(pp) = param_plus {
            cur_bonuses = pp;
        }

        if let Some(lv) = level {
            let v = self.doc.alloc(RubyVal::Fixnum(lv.max(1)));
            self.doc.obj_set_ivar(act_id, "level", v);
        }
        let new_lv = self
            .doc
            .obj_ivar(act_id, "level")
            .and_then(|v| self.doc.as_i64(v))
            .unwrap_or(1);
        let class_id = self
            .doc
            .obj_ivar(act_id, "class_id")
            .and_then(|v| self.doc.as_i64(v))
            .unwrap_or(1) as usize;
        let (bmhp, bmmp) = self.db.get_base_mhp_mmp(actor_id, class_id, new_lv);

        if let Some(target_mhp) = mhp {
            if let Some(b) = bmhp {
                cur_bonuses[0] = target_mhp.saturating_sub(b);
            } else {
                cur_bonuses[0] = cur_bonuses[0].saturating_add(target_mhp.saturating_sub(old_hp));
            }
        } else if sync_max {
            if let Some(new_hp) = hp {
                if let Some(b) = bmhp {
                    if new_hp > b.saturating_add(cur_bonuses[0]) || param_plus.is_none() {
                        cur_bonuses[0] = new_hp.saturating_sub(b);
                    }
                } else if new_hp > old_hp {
                    cur_bonuses[0] = cur_bonuses[0].saturating_add(new_hp.saturating_sub(old_hp));
                }
            }
        }

        if let Some(target_mmp) = mmp {
            if let Some(b) = bmmp {
                cur_bonuses[1] = target_mmp.saturating_sub(b);
            } else {
                cur_bonuses[1] = cur_bonuses[1].saturating_add(target_mmp.saturating_sub(old_mp));
            }
        } else if sync_max {
            if let Some(new_mp) = mp {
                if let Some(b) = bmmp {
                    if new_mp > b.saturating_add(cur_bonuses[1]) || param_plus.is_none() {
                        cur_bonuses[1] = new_mp.saturating_sub(b);
                    }
                } else if new_mp > old_mp {
                    cur_bonuses[1] = cur_bonuses[1].saturating_add(new_mp.saturating_sub(old_mp));
                }
            }
        }

        if let Some(v) = hp {
            let nid = self.doc.alloc(RubyVal::Fixnum(v.max(1)));
            self.doc.obj_set_ivar(act_id, "hp", nid);
        }
        if let Some(v) = mp {
            let nid = self.doc.alloc(RubyVal::Fixnum(v.max(0)));
            self.doc
                .obj_set_ivar(act_id, if has_sp { "sp" } else { "mp" }, nid);
        }
        if let Some(v) = exp {
            let new_exp_node = self.doc.alloc(RubyVal::Fixnum(v.max(0)));
            if let Some(eid) = self.doc.obj_ivar(act_id, "exp") {
                if matches!(self.doc.get(eid), RubyVal::Hash { .. }) {
                    let cid_val = class_id as i64;
                    let existing_idx = if let RubyVal::Hash { pairs, .. } = self.doc.get(eid) {
                        pairs
                            .iter()
                            .position(|(k, _)| self.doc.as_i64(*k) == Some(cid_val))
                    } else {
                        None
                    };
                    if let Some(idx) = existing_idx {
                        if let RubyVal::Hash { pairs, .. } = self.doc.get_mut(eid) {
                            pairs[idx].1 = new_exp_node;
                        }
                    } else {
                        let k_node = self.doc.alloc(RubyVal::Fixnum(cid_val));
                        if let RubyVal::Hash { pairs, .. } = self.doc.get_mut(eid) {
                            pairs.push((k_node, new_exp_node));
                        }
                    }
                } else {
                    self.doc.obj_set_ivar(act_id, "exp", new_exp_node);
                }
            }
        }

        self.write_actor_bonuses(act_id, cur_bonuses);
        true
    }

    pub fn max_all_actors(&mut self, level: i64, bonus: i64) -> usize {
        let ids: Vec<usize> = self.get_actors().into_iter().map(|a| a.id).collect();
        for id in &ids {
            self.update_actor(
                *id,
                Some(level),
                Some(9999),
                Some(9999),
                Some(999_999),
                Some([bonus; 8]),
                None,
                None,
                true,
            );
        }
        ids.len()
    }

    pub fn get_variables(&self) -> Vec<VarInfo> {
        let arr_ids: Vec<NodeId> = self
            .vars_id
            .and_then(|v| self.doc.obj_ivar(v, "data"))
            .and_then(|d| match self.doc.get(d) {
                RubyVal::Array(a) => Some(a.clone()),
                _ => None,
            })
            .unwrap_or_default();

        let max_len = arr_ids.len().max(self.db.variables.len());
        let mut res = Vec::new();
        for i in 1..max_len {
            let name = self.db.variables.get(i).cloned().unwrap_or_default();
            let val_opt = arr_ids.get(i).copied();
            let is_nonzero = val_opt
                .is_some_and(|nid| !matches!(self.doc.get(nid), RubyVal::Nil | RubyVal::Fixnum(0)));
            if !name.is_empty() || is_nonzero {
                let val_str = val_opt
                    .map(|nid| match self.doc.get(nid) {
                        RubyVal::Nil => "0".into(),
                        _ => self.doc.as_string(nid),
                    })
                    .unwrap_or_else(|| "0".into());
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
        let Some(vid) = self.vars_id else {
            return;
        };
        let Some(data_id) = self.doc.obj_ivar(vid, "data") else {
            return;
        };
        let new_node = if let Ok(i) = raw_val.trim().parse::<i64>() {
            self.doc.alloc(RubyVal::Fixnum(i))
        } else {
            self.doc.alloc(RubyVal::String {
                raw: raw_val.as_bytes().to_vec(),
                ivars: Vec::new(),
            })
        };
        let zero = self.doc.alloc(RubyVal::Fixnum(0));
        if let RubyVal::Array(arr) = self.doc.get_mut(data_id) {
            while arr.len() <= var_id {
                arr.push(zero);
            }
            arr[var_id] = new_node;
        }
    }

    pub fn get_switches(&self) -> Vec<SwitchInfo> {
        let arr_ids: Vec<NodeId> = self
            .switches_id
            .and_then(|v| self.doc.obj_ivar(v, "data"))
            .and_then(|d| match self.doc.get(d) {
                RubyVal::Array(a) => Some(a.clone()),
                _ => None,
            })
            .unwrap_or_default();

        let max_len = arr_ids.len().max(self.db.switches.len());
        let mut res = Vec::new();
        for i in 1..max_len {
            let name = self.db.switches.get(i).cloned().unwrap_or_default();
            let val = arr_ids
                .get(i)
                .copied()
                .is_some_and(|nid| self.doc.as_bool(nid));
            if !name.is_empty() || val {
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
        let Some(sid) = self.switches_id else {
            return;
        };
        let Some(data_id) = self.doc.obj_ivar(sid, "data") else {
            return;
        };
        let b_node = self.doc.alloc(RubyVal::Bool(value));
        let f_node = self.doc.alloc(RubyVal::Bool(false));
        if let RubyVal::Array(arr) = self.doc.get_mut(data_id) {
            while arr.len() <= switch_id {
                arr.push(f_node);
            }
            arr[switch_id] = b_node;
        }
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
            "hシーン",
            "ev",
            "open",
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
        let catalog = match category {
            "weapons" => &self.db.weapons,
            "armors" => &self.db.armors,
            _ => &self.db.items,
        };
        let mut bag: BTreeMap<usize, i64> = BTreeMap::new();
        if let Some(hid) = self.party_id.and_then(|p| self.doc.obj_ivar(p, category)) {
            if let RubyVal::Hash { pairs, .. } = self.doc.get(hid) {
                for &(k, v) in pairs {
                    if let (Some(ki), Some(vi)) = (self.doc.as_i64(k), self.doc.as_i64(v)) {
                        if ki > 0 {
                            bag.insert(ki as usize, vi);
                        }
                    }
                }
            }
        }

        let all_ids: BTreeSet<usize> = catalog.keys().chain(bag.keys()).copied().collect();
        let mut res = Vec::new();
        for iid in all_ids {
            let info = catalog.get(&iid);
            let name = info.map(|i| i.name.as_str()).unwrap_or("");
            let desc = info.map(|i| i.description.as_str()).unwrap_or("");
            let count = bag.get(&iid).copied().unwrap_or(0);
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
        let Some(pid) = self.party_id else {
            return;
        };
        let hid = match self.doc.obj_ivar(pid, category) {
            Some(h) if matches!(self.doc.get(h), RubyVal::Hash { .. }) => h,
            _ => {
                let h = self.doc.alloc(RubyVal::Hash {
                    pairs: Vec::new(),
                    default_val: None,
                });
                self.doc.obj_set_ivar(pid, category, h);
                h
            }
        };

        let existing_idx = if let RubyVal::Hash { pairs, .. } = self.doc.get(hid) {
            pairs
                .iter()
                .position(|(k, _)| self.doc.as_i64(*k) == Some(item_id as i64))
        } else {
            None
        };

        if count <= 0 {
            if let Some(idx) = existing_idx {
                if let RubyVal::Hash { pairs, .. } = self.doc.get_mut(hid) {
                    pairs.remove(idx);
                }
            }
        } else {
            let v_node = self.doc.alloc(RubyVal::Fixnum(count));
            if let Some(idx) = existing_idx {
                if let RubyVal::Hash { pairs, .. } = self.doc.get_mut(hid) {
                    pairs[idx].1 = v_node;
                }
            } else {
                let k_node = self.doc.alloc(RubyVal::Fixnum(item_id as i64));
                if let RubyVal::Hash { pairs, .. } = self.doc.get_mut(hid) {
                    pairs.push((k_node, v_node));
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
                let name = info.name.trim();
                if !name.is_empty() && !name.starts_with('-') {
                    self.set_item_count(cat, id, count);
                    added += 1;
                }
            }
        }
        added
    }

    pub fn save(&self) -> CheatResult<PathBuf> {
        if self.save_path.exists() {
            create_save_backup(&self.save_path, &self.game_name)?;
        }
        let raw = self.doc.dumps_all();
        atomic_write(&self.save_path, &raw)?;
        Ok(self.save_path.clone())
    }
}
