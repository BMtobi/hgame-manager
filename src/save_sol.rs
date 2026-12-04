//! Flash / Adobe AIR Local Shared Object (.sol AMF3) Save Editor (for LostLife_1.52_ch).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

use crate::backup::{atomic_write, create_save_backup};
use crate::error::{CheatError, CheatResult};

#[derive(Debug, Clone)]
pub enum Amf3Val {
    Null,
    Bool(bool),
    Int(i32),
    Double(f64),
    String(String),
    Date(f64),
    Array {
        dense: Vec<Amf3Val>,
        assoc: BTreeMap<String, Amf3Val>,
    },
    Object(BTreeMap<String, Amf3Val>),
}

impl Amf3Val {
    pub fn is_scalar(&self) -> bool {
        matches!(
            self,
            Amf3Val::Null
                | Amf3Val::Bool(_)
                | Amf3Val::Int(_)
                | Amf3Val::Double(_)
                | Amf3Val::String(_)
        )
    }

    pub fn display_compact(&self) -> String {
        match self {
            Amf3Val::Null => "null".into(),
            Amf3Val::Bool(b) => b.to_string(),
            Amf3Val::Int(i) => i.to_string(),
            Amf3Val::Double(d) => format!("{d}"),
            Amf3Val::String(s) => s.clone(),
            Amf3Val::Date(ms) => format!("Date({ms})"),
            Amf3Val::Array { dense, .. } => format!("[Array len={}]", dense.len()),
            Amf3Val::Object(m) => {
                let pairs: Vec<String> = m
                    .iter()
                    .take(6)
                    .map(|(k, v)| format!("{k}:{}", v.display_compact()))
                    .collect();
                format!("{{{}}}", pairs.join(", "))
            }
        }
    }
}

struct Amf3Trait {
    dynamic: bool,
    sealed: Vec<String>,
}

struct Amf3Reader<'a> {
    data: &'a [u8],
    pos: usize,
    strings: Vec<String>,
    objects: Vec<Amf3Val>,
    traits: Vec<Amf3Trait>,
}

impl<'a> Amf3Reader<'a> {
    fn read_u8(&mut self) -> CheatResult<u8> {
        if self.pos >= self.data.len() {
            return Err(CheatError::Amf3("Unexpected EOF".into()));
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn read_bytes(&mut self, n: usize) -> CheatResult<&'a [u8]> {
        if self.pos + n > self.data.len() {
            return Err(CheatError::Amf3("Unexpected EOF reading bytes".into()));
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn read_u29(&mut self) -> CheatResult<u32> {
        let mut acc: u32 = 0;
        for i in 0..4 {
            let b = self.read_u8()? as u32;
            if i < 3 {
                acc = (acc << 7) | (b & 0x7F);
                if (b & 0x80) == 0 {
                    return Ok(acc);
                }
            } else {
                acc = (acc << 8) | b;
                return Ok(acc);
            }
        }
        Ok(acc)
    }

    fn read_string(&mut self) -> CheatResult<String> {
        let u = self.read_u29()?;
        if (u & 1) == 0 {
            let idx = (u >> 1) as usize;
            return self
                .strings
                .get(idx)
                .cloned()
                .ok_or_else(|| CheatError::Amf3(format!("Invalid string ref {idx}")));
        }
        let len = (u >> 1) as usize;
        if len == 0 {
            return Ok(String::new());
        }
        let raw = self.read_bytes(len)?;
        let s = String::from_utf8_lossy(raw).into_owned();
        self.strings.push(s.clone());
        Ok(s)
    }

    fn read_value(&mut self) -> CheatResult<Amf3Val> {
        let marker = self.read_u8()?;
        match marker {
            0x00 | 0x01 => Ok(Amf3Val::Null),
            0x02 => Ok(Amf3Val::Bool(false)),
            0x03 => Ok(Amf3Val::Bool(true)),
            0x04 => {
                let u = self.read_u29()?;
                let val = if (u & 0x1000_0000) != 0 {
                    (u as i32) - 0x2000_0000
                } else {
                    u as i32
                };
                Ok(Amf3Val::Int(val))
            }
            0x05 => {
                let b = self.read_bytes(8)?;
                Ok(Amf3Val::Double(f64::from_be_bytes([
                    b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
                ])))
            }
            0x06 => Ok(Amf3Val::String(self.read_string()?)),
            0x08 => {
                let u = self.read_u29()?;
                if (u & 1) == 0 {
                    let idx = (u >> 1) as usize;
                    return self
                        .objects
                        .get(idx)
                        .cloned()
                        .ok_or_else(|| CheatError::Amf3(format!("Invalid date ref {idx}")));
                }
                let b = self.read_bytes(8)?;
                let dt = Amf3Val::Date(f64::from_be_bytes([
                    b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
                ]));
                self.objects.push(dt.clone());
                Ok(dt)
            }
            0x09 => {
                let u = self.read_u29()?;
                if (u & 1) == 0 {
                    let idx = (u >> 1) as usize;
                    return self
                        .objects
                        .get(idx)
                        .cloned()
                        .ok_or_else(|| CheatError::Amf3(format!("Invalid array ref {idx}")));
                }
                let dense_count = (u >> 1) as usize;
                let obj_idx = self.objects.len();
                self.objects.push(Amf3Val::Null);
                let mut assoc = BTreeMap::new();
                loop {
                    let k = self.read_string()?;
                    if k.is_empty() {
                        break;
                    }
                    let v = self.read_value()?;
                    assoc.insert(k, v);
                }
                let mut dense = Vec::with_capacity(dense_count);
                for _ in 0..dense_count {
                    dense.push(self.read_value()?);
                }
                let arr = Amf3Val::Array { dense, assoc };
                self.objects[obj_idx] = arr.clone();
                Ok(arr)
            }
            0x0A => {
                let u = self.read_u29()?;
                if (u & 1) == 0 {
                    let idx = (u >> 1) as usize;
                    return self
                        .objects
                        .get(idx)
                        .cloned()
                        .ok_or_else(|| CheatError::Amf3(format!("Invalid object ref {idx}")));
                }
                let trait_idx = if (u & 2) == 0 {
                    (u >> 2) as usize
                } else {
                    let dynamic = (u & 8) != 0;
                    let sealed_count = (u >> 4) as usize;
                    let _cls_name = self.read_string()?;
                    let mut sealed = Vec::with_capacity(sealed_count);
                    for _ in 0..sealed_count {
                        sealed.push(self.read_string()?);
                    }
                    self.traits.push(Amf3Trait { dynamic, sealed });
                    self.traits.len() - 1
                };
                let (dynamic, sealed_names) = {
                    let tr = self
                        .traits
                        .get(trait_idx)
                        .ok_or_else(|| CheatError::Amf3(format!("Invalid trait {trait_idx}")))?;
                    (tr.dynamic, tr.sealed.clone())
                };
                let obj_idx = self.objects.len();
                self.objects.push(Amf3Val::Null);
                let mut map = BTreeMap::new();
                for sname in sealed_names {
                    let v = self.read_value()?;
                    map.insert(sname, v);
                }
                if dynamic {
                    loop {
                        let k = self.read_string()?;
                        if k.is_empty() {
                            break;
                        }
                        let v = self.read_value()?;
                        map.insert(k, v);
                    }
                }
                let obj = Amf3Val::Object(map);
                self.objects[obj_idx] = obj.clone();
                Ok(obj)
            }
            _ => Err(CheatError::Amf3(format!(
                "Unsupported AMF3 marker 0x{marker:02X}"
            ))),
        }
    }
}

struct Amf3Writer {
    buf: Vec<u8>,
    strings: HashMap<String, usize>,
}

impl Amf3Writer {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            strings: HashMap::new(),
        }
    }

    fn write_u29(&mut self, v: u32) {
        let v = v & 0x1FFF_FFFF;
        if v < 0x80 {
            self.buf.push(v as u8);
        } else if v < 0x4000 {
            self.buf.push((((v >> 7) & 0x7F) | 0x80) as u8);
            self.buf.push((v & 0x7F) as u8);
        } else if v < 0x20_0000 {
            self.buf.push((((v >> 14) & 0x7F) | 0x80) as u8);
            self.buf.push((((v >> 7) & 0x7F) | 0x80) as u8);
            self.buf.push((v & 0x7F) as u8);
        } else {
            self.buf.push((((v >> 22) & 0x7F) | 0x80) as u8);
            self.buf.push((((v >> 15) & 0x7F) | 0x80) as u8);
            self.buf.push((((v >> 8) & 0x7F) | 0x80) as u8);
            self.buf.push((v & 0xFF) as u8);
        }
    }

    fn write_string(&mut self, s: &str) {
        if s.is_empty() {
            self.write_u29(1);
            return;
        }
        if let Some(&idx) = self.strings.get(s) {
            self.write_u29((idx as u32) << 1);
            return;
        }
        let idx = self.strings.len();
        self.strings.insert(s.to_string(), idx);
        let raw = s.as_bytes();
        self.write_u29(((raw.len() as u32) << 1) | 1);
        self.buf.extend_from_slice(raw);
    }

    fn write_value(&mut self, val: &Amf3Val) {
        match val {
            Amf3Val::Null => self.buf.push(0x01),
            Amf3Val::Bool(false) => self.buf.push(0x02),
            Amf3Val::Bool(true) => self.buf.push(0x03),
            Amf3Val::Int(i) => {
                if *i >= -0x1000_0000 && *i <= 0x0FFF_FFFF {
                    self.buf.push(0x04);
                    self.write_u29((*i as u32) & 0x1FFF_FFFF);
                } else {
                    self.buf.push(0x05);
                    self.buf.extend_from_slice(&(*i as f64).to_be_bytes());
                }
            }
            Amf3Val::Double(d) => {
                self.buf.push(0x05);
                self.buf.extend_from_slice(&d.to_be_bytes());
            }
            Amf3Val::String(s) => {
                self.buf.push(0x06);
                self.write_string(s);
            }
            Amf3Val::Date(ms) => {
                self.buf.push(0x08);
                self.write_u29(1);
                self.buf.extend_from_slice(&ms.to_be_bytes());
            }
            Amf3Val::Array { dense, assoc } => {
                self.buf.push(0x09);
                self.write_u29(((dense.len() as u32) << 1) | 1);
                for (k, v) in assoc {
                    self.write_string(k);
                    self.write_value(v);
                }
                self.write_string("");
                for item in dense {
                    self.write_value(item);
                }
            }
            Amf3Val::Object(map) => {
                self.buf.push(0x0A);
                self.write_u29(0x0B);
                self.write_string("");
                for (k, v) in map {
                    self.write_string(k);
                    self.write_value(v);
                }
                self.write_string("");
            }
        }
    }
}

pub fn find_lostlife_sol_files() -> Vec<PathBuf> {
    let Ok(appdata) = std::env::var("APPDATA") else {
        return Vec::new();
    };
    let root = PathBuf::from(appdata).join("Macromedia/Flash Player/#SharedObjects");
    if !root.exists() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for entry in WalkDir::new(root).into_iter().flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) == Some("sol") {
            let low = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();
            if low.contains("hlb") || low.contains("lost") {
                found.push(p.to_path_buf());
            }
        }
    }
    found.sort();
    found
}

pub struct SolSaveEditor {
    pub sol_path: PathBuf,
    pub game_name: String,
    pub sol_name: String,
    pub amf_version: u32,
    pub data: BTreeMap<String, Amf3Val>,
}

impl SolSaveEditor {
    pub fn open(sol_path: &Path, game_name: &str) -> CheatResult<Self> {
        let raw = fs::read(sol_path)?;
        if raw.len() < 22 || &raw[6..10] != b"TCSO" {
            return Err(CheatError::Amf3(format!(
                "Invalid Flash .sol file: {}",
                sol_path.display()
            )));
        }
        let name_len = u16::from_be_bytes([raw[16], raw[17]]) as usize;
        let pos = 18usize
            .checked_add(name_len)
            .ok_or_else(|| CheatError::Amf3("Corrupt .sol name length".into()))?;
        let data_start = pos
            .checked_add(4)
            .ok_or_else(|| CheatError::Amf3("Corrupt .sol header offset".into()))?;
        if data_start > raw.len() {
            return Err(CheatError::Amf3(format!(
                "Truncated Flash .sol header (need {data_start} bytes, got {})",
                raw.len()
            )));
        }
        let sol_name = String::from_utf8_lossy(&raw[18..pos]).into_owned();
        let amf_version = u32::from_be_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]]);
        if amf_version != 3 {
            return Err(CheatError::Amf3(format!(
                "Unsupported Flash .sol AMF version {amf_version} (only AMF3 is supported)"
            )));
        }

        let mut reader = Amf3Reader {
            data: &raw,
            pos: pos + 4,
            strings: Vec::new(),
            objects: Vec::new(),
            traits: Vec::new(),
        };
        let mut data = BTreeMap::new();
        while reader.pos < raw.len() {
            let key = reader.read_string()?;
            let val = reader.read_value()?;
            if reader.pos < raw.len() && raw[reader.pos] == 0 {
                reader.pos += 1;
            }
            data.insert(key, val);
        }

        Ok(Self {
            sol_path: sol_path.to_path_buf(),
            game_name: game_name.to_string(),
            sol_name,
            amf_version,
            data,
        })
    }

    pub fn set_scalar(&mut self, key: &str, raw_val: &str) {
        let trimmed = raw_val.trim();
        let val = if trimmed.eq_ignore_ascii_case("true") {
            Amf3Val::Bool(true)
        } else if trimmed.eq_ignore_ascii_case("false") {
            Amf3Val::Bool(false)
        } else if let Ok(i) = trimmed.parse::<i32>() {
            Amf3Val::Int(i)
        } else if let Ok(d) = trimmed.parse::<f64>() {
            if d.is_finite() {
                Amf3Val::Double(d)
            } else {
                Amf3Val::String(raw_val.to_string())
            }
        } else {
            Amf3Val::String(raw_val.to_string())
        };
        self.data.insert(key.to_string(), val);
    }

    pub fn unlock_all_lostlife(&mut self) -> usize {
        self.data.insert("DayHeart".into(), Amf3Val::Double(999.0));
        self.data.insert("Horny".into(), Amf3Val::Int(100));
        self.data.insert("DAYS".into(), Amf3Val::Int(30));
        self.data.insert("TopDays".into(), Amf3Val::Int(30));
        let mut cnt = 4;

        fn unlock_rec(v: &mut Amf3Val) -> usize {
            match v {
                Amf3Val::Int(i) => {
                    if *i < 1 {
                        *i = 1;
                    }
                    1
                }
                Amf3Val::Array { dense, assoc } => {
                    let mut c = 0;
                    for item in dense {
                        c += unlock_rec(item);
                    }
                    for val in assoc.values_mut() {
                        c += unlock_rec(val);
                    }
                    c
                }
                Amf3Val::Object(map) => {
                    let mut c = 0;
                    for val in map.values_mut() {
                        c += unlock_rec(val);
                    }
                    c
                }
                _ => 0,
            }
        }

        for (k, v) in &mut self.data {
            if k.starts_with("Lock") {
                cnt += unlock_rec(v);
            }
        }
        cnt
    }

    pub fn save(&self) -> CheatResult<PathBuf> {
        if self.sol_path.exists() {
            create_save_backup(&self.sol_path, &self.game_name)?;
        }
        let mut writer = Amf3Writer::new();
        for (k, v) in &self.data {
            writer.write_string(k);
            writer.write_value(v);
            writer.buf.push(0x00);
        }

        let name_bytes = self.sol_name.as_bytes();
        let mut body = Vec::new();
        body.extend_from_slice(b"TCSO\x00\x04\x00\x00\x00\x00");
        body.extend_from_slice(&(name_bytes.len() as u16).to_be_bytes());
        body.extend_from_slice(name_bytes);
        body.extend_from_slice(&self.amf_version.to_be_bytes());
        body.extend_from_slice(&writer.buf);

        let mut out = Vec::with_capacity(6 + body.len());
        out.extend_from_slice(&0x00BFu16.to_be_bytes());
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);

        atomic_write(&self.sol_path, &out)?;
        Ok(self.sol_path.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sol_open_rejects_truncated_name_length_without_panic() {
        let dir = std::env::temp_dir().join(format!("hgame_sol_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let bad = dir.join("truncated.sol");
        // Valid TCSO magic at 6..10, but name_len = 5000 exceeds total length 22
        let mut bytes = vec![0u8; 22];
        bytes[6..10].copy_from_slice(b"TCSO");
        bytes[16..18].copy_from_slice(&5000u16.to_be_bytes());
        fs::write(&bad, &bytes).unwrap();
        let err = SolSaveEditor::open(&bad, "test").err();
        assert!(err.is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sol_open_rejects_non_amf3_version() {
        let dir = std::env::temp_dir().join(format!("hgame_sol_amf0_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let bad = dir.join("amf0.sol");
        let mut bytes = vec![0u8; 24];
        bytes[6..10].copy_from_slice(b"TCSO");
        bytes[16..18].copy_from_slice(&1u16.to_be_bytes());
        bytes[18] = b'a';
        // AMF version = 0 (AMF0)
        bytes[19..23].copy_from_slice(&0u32.to_be_bytes());
        fs::write(&bad, &bytes).unwrap();
        let err = SolSaveEditor::open(&bad, "test").err();
        assert!(err.is_some());
        let _ = fs::remove_dir_all(&dir);
    }
}
