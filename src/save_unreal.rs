//! Unreal Engine GVAS (`.sav`) Save Editor (UE4 / UE5.0-5.3 standard uncompressed GVAS).
//!
//! Preserves header, unknown/complex properties, and trailing bytes verbatim for
//! lossless write-back while allowing safe editing of scalar FProperties.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::backup::{atomic_write, create_save_backup};
use crate::error::{CheatError, CheatResult};

const MAX_GVAS_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PROPERTIES: usize = 8000;
const MAX_STRING_LEN: usize = 1024 * 1024;

#[derive(Debug, Clone)]
enum GvasScalar {
    Bool(bool),
    Int32(i32),
    UInt32(u32),
    Int64(i64),
    UInt64(u64),
    Float(f32),
    Double(f64),
    Str { text: String, utf16: bool },
}

#[derive(Debug, Clone)]
enum GvasPropBody {
    Scalar {
        array_index: i32,
        guid_header: Vec<u8>,
        val: GvasScalar,
    },
    Opaque {
        /// Exact raw bytes starting immediately after `prop_type` FString (size + array_index + tag header + payload)
        raw_after_type: Vec<u8>,
        summary: String,
    },
}

#[derive(Debug, Clone)]
struct GvasProperty {
    name: String,
    prop_type: String,
    display_key: String,
    body: GvasPropBody,
}

pub struct UnrealGvasSaveEditor {
    pub save_path: PathBuf,
    pub game_name: String,
    raw_header: Vec<u8>,
    properties: Vec<GvasProperty>,
    trailing_bytes: Vec<u8>,
    index_by_key: HashMap<String, usize>,
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_bytes(&mut self, n: usize) -> CheatResult<&'a [u8]> {
        if self.remaining() < n {
            return Err(CheatError::SaveFormat(
                "GVAS 存檔截斷或格式不符".to_string(),
            ));
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn read_u8(&mut self) -> CheatResult<u8> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_u16(&mut self) -> CheatResult<u16> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_i32(&mut self) -> CheatResult<i32> {
        let b = self.read_bytes(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u32(&mut self) -> CheatResult<u32> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_i64(&mut self) -> CheatResult<i64> {
        let b = self.read_bytes(8)?;
        Ok(i64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_u64(&mut self) -> CheatResult<u64> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_f32(&mut self) -> CheatResult<f32> {
        let b = self.read_bytes(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_f64(&mut self) -> CheatResult<f64> {
        let b = self.read_bytes(8)?;
        Ok(f64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_fstring(&mut self) -> CheatResult<(String, bool)> {
        let len = self.read_i32()?;
        if len == 0 {
            return Ok((String::new(), false));
        }
        if len > 0 {
            let n = len as usize;
            if n > MAX_STRING_LEN {
                return Err(CheatError::SaveFormat("GVAS 字串長度異常".to_string()));
            }
            let bytes = self.read_bytes(n)?;
            let trimmed = bytes.strip_suffix(&[0]).unwrap_or(bytes);
            Ok((String::from_utf8_lossy(trimmed).into_owned(), false))
        } else {
            let chars = len.unsigned_abs() as usize;
            if chars > MAX_STRING_LEN {
                return Err(CheatError::SaveFormat(
                    "GVAS UTF-16 字串長度異常".to_string(),
                ));
            }
            let bytes = self.read_bytes(chars.saturating_mul(2))?;
            let mut u16s: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            if u16s.last() == Some(&0) {
                u16s.pop();
            }
            Ok((String::from_utf16_lossy(&u16s), true))
        }
    }
}

fn write_fstring(out: &mut Vec<u8>, s: &str, prefer_utf16: bool) {
    if s.is_empty() {
        out.extend_from_slice(&0i32.to_le_bytes());
        return;
    }
    let use_utf16 = prefer_utf16 || !s.is_ascii();
    if use_utf16 {
        let u16s: Vec<u16> = s.encode_utf16().chain(Some(0)).collect();
        let neg_len = -(u16s.len() as i32);
        out.extend_from_slice(&neg_len.to_le_bytes());
        for u in u16s {
            out.extend_from_slice(&u.to_le_bytes());
        }
    } else {
        let bytes = s.as_bytes();
        let len = (bytes.len() + 1) as i32;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(bytes);
        out.push(0);
    }
}

fn read_guid_header(cur: &mut Cursor<'_>) -> CheatResult<Vec<u8>> {
    let has_guid = cur.read_u8()?;
    if has_guid > 1 {
        return Err(CheatError::SaveFormat(format!(
            "GVAS 屬性 GUID 旗標異常 ({has_guid})"
        )));
    }
    let mut hdr = Vec::with_capacity(if has_guid != 0 { 17 } else { 1 });
    hdr.push(has_guid);
    if has_guid != 0 {
        hdr.extend_from_slice(cur.read_bytes(16)?);
    }
    Ok(hdr)
}

impl UnrealGvasSaveEditor {
    pub fn open(save_path: &Path, game_name: &str) -> CheatResult<Self> {
        let meta = fs::metadata(save_path)?;
        if meta.len() > MAX_GVAS_BYTES {
            return Err(CheatError::SaveFormat(format!(
                "Unreal 存檔過大 ({} MB)，超過 16 MB 安全上限",
                meta.len() / (1024 * 1024)
            )));
        }
        let raw = fs::read(save_path)?;
        if raw.len() < 24 || &raw[0..4] != b"GVAS" {
            return Err(CheatError::SaveFormat(
                "此 .sav 檔案不是標準未加密的 Unreal GVAS 格式（可能已壓縮或加密），請改用記憶體掃描器"
                    .to_string(),
            ));
        }

        let mut cur = Cursor::new(&raw);
        let _magic = cur.read_bytes(4)?;
        let save_game_ver = cur.read_u32()?;
        if !(2..=3).contains(&save_game_ver) {
            return Err(CheatError::SaveFormat(format!(
                "不支援的 GVAS 版本 (save_game_ver={save_game_ver})，僅支援 v2/v3 標準格式"
            )));
        }
        let _pkg_ver_ue4 = cur.read_u32()?;
        let pkg_ver_ue5 = if save_game_ver >= 3 {
            cur.read_u32()?
        } else {
            0
        };
        if pkg_ver_ue5 >= 1012 {
            return Err(CheatError::SaveFormat(format!(
                "此存檔為 UE5.4+ 新版 GVAS (pkg_ver_ue5={pkg_ver_ue5})，目前暫不支援自動解析，請改用記憶體掃描器"
            )));
        }
        let _eng_major = cur.read_u16()?;
        let _eng_minor = cur.read_u16()?;
        let _eng_patch = cur.read_u16()?;
        let _eng_build = cur.read_u32()?;
        let (_branch, _) = cur.read_fstring()?;
        let _custom_fmt = cur.read_u32()?;
        let custom_cnt = cur.read_u32()? as usize;
        if custom_cnt > 4096 {
            return Err(CheatError::SaveFormat(
                "GVAS CustomVersion 數量異常".to_string(),
            ));
        }
        cur.read_bytes(custom_cnt.saturating_mul(20))?;
        let (_save_class, _) = cur.read_fstring()?;
        let raw_header = raw[..cur.pos].to_vec();

        let mut properties = Vec::new();
        let mut seen_names: HashMap<String, usize> = HashMap::new();
        let mut saw_none = false;

        for _ in 0..MAX_PROPERTIES {
            if cur.remaining() < 4 {
                break;
            }
            let (name, _) = cur.read_fstring()?;
            if name == "None" {
                saw_none = true;
                break;
            }
            let (prop_type, _) = cur.read_fstring()?;
            let after_type_pos = cur.pos;
            let size = cur.read_i32()?;
            if size < 0 {
                return Err(CheatError::SaveFormat("GVAS 屬性大小為負值".to_string()));
            }
            let size_usize = size as usize;
            let array_index = cur.read_i32()?;

            let base_key = if array_index > 0 {
                format!("{name}[{array_index}]")
            } else {
                name.clone()
            };
            let cnt = seen_names.entry(base_key.clone()).or_insert(0);
            *cnt += 1;
            let display_key = if *cnt == 1 {
                base_key
            } else {
                format!("{base_key}#{}", *cnt)
            };

            let body = match prop_type.as_str() {
                "BoolProperty" => {
                    let b = cur.read_u8()? != 0;
                    let guid_header = read_guid_header(&mut cur)?;
                    if size_usize == 0 {
                        GvasPropBody::Scalar {
                            array_index,
                            guid_header,
                            val: GvasScalar::Bool(b),
                        }
                    } else {
                        cur.read_bytes(size_usize)?;
                        GvasPropBody::Opaque {
                            raw_after_type: raw[after_type_pos..cur.pos].to_vec(),
                            summary: format!("<BoolProperty {size_usize}B>"),
                        }
                    }
                }
                "IntProperty" if size_usize == 4 => {
                    let guid_header = read_guid_header(&mut cur)?;
                    let v = cur.read_i32()?;
                    GvasPropBody::Scalar {
                        array_index,
                        guid_header,
                        val: GvasScalar::Int32(v),
                    }
                }
                "UInt32Property" if size_usize == 4 => {
                    let guid_header = read_guid_header(&mut cur)?;
                    let v = cur.read_u32()?;
                    GvasPropBody::Scalar {
                        array_index,
                        guid_header,
                        val: GvasScalar::UInt32(v),
                    }
                }
                "Int64Property" if size_usize == 8 => {
                    let guid_header = read_guid_header(&mut cur)?;
                    let v = cur.read_i64()?;
                    GvasPropBody::Scalar {
                        array_index,
                        guid_header,
                        val: GvasScalar::Int64(v),
                    }
                }
                "UInt64Property" if size_usize == 8 => {
                    let guid_header = read_guid_header(&mut cur)?;
                    let v = cur.read_u64()?;
                    GvasPropBody::Scalar {
                        array_index,
                        guid_header,
                        val: GvasScalar::UInt64(v),
                    }
                }
                "FloatProperty" if size_usize == 4 => {
                    let guid_header = read_guid_header(&mut cur)?;
                    let v = cur.read_f32()?;
                    GvasPropBody::Scalar {
                        array_index,
                        guid_header,
                        val: GvasScalar::Float(v),
                    }
                }
                "DoubleProperty" if size_usize == 8 => {
                    let guid_header = read_guid_header(&mut cur)?;
                    let v = cur.read_f64()?;
                    GvasPropBody::Scalar {
                        array_index,
                        guid_header,
                        val: GvasScalar::Double(v),
                    }
                }
                "StrProperty" => {
                    let guid_header = read_guid_header(&mut cur)?;
                    let payload = cur.read_bytes(size_usize)?;
                    let parsed_str = if size_usize >= 4 {
                        let mut sub = Cursor::new(payload);
                        sub.read_fstring().ok().filter(|_| sub.remaining() == 0)
                    } else {
                        None
                    };
                    if let Some((text, utf16)) = parsed_str {
                        GvasPropBody::Scalar {
                            array_index,
                            guid_header,
                            val: GvasScalar::Str { text, utf16 },
                        }
                    } else {
                        GvasPropBody::Opaque {
                            raw_after_type: raw[after_type_pos..cur.pos].to_vec(),
                            summary: format!("<StrProperty {size_usize}B>"),
                        }
                    }
                }
                "StructProperty" => {
                    let (struct_name, _) = cur.read_fstring()?;
                    cur.read_bytes(16)?; // struct guid
                    let _ = read_guid_header(&mut cur)?;
                    cur.read_bytes(size_usize)?;
                    GvasPropBody::Opaque {
                        raw_after_type: raw[after_type_pos..cur.pos].to_vec(),
                        summary: format!("<Struct:{struct_name} {size_usize}B>"),
                    }
                }
                "ByteProperty" | "EnumProperty" => {
                    let (enum_name, _) = cur.read_fstring()?;
                    let _ = read_guid_header(&mut cur)?;
                    cur.read_bytes(size_usize)?;
                    GvasPropBody::Opaque {
                        raw_after_type: raw[after_type_pos..cur.pos].to_vec(),
                        summary: format!("<Enum:{enum_name} {size_usize}B>"),
                    }
                }
                "ArrayProperty" | "SetProperty" => {
                    let (inner_type, _) = cur.read_fstring()?;
                    let _ = read_guid_header(&mut cur)?;
                    cur.read_bytes(size_usize)?;
                    GvasPropBody::Opaque {
                        raw_after_type: raw[after_type_pos..cur.pos].to_vec(),
                        summary: format!("<Array:{inner_type} {size_usize}B>"),
                    }
                }
                "MapProperty" => {
                    let (kt, _) = cur.read_fstring()?;
                    let (vt, _) = cur.read_fstring()?;
                    let _ = read_guid_header(&mut cur)?;
                    cur.read_bytes(size_usize)?;
                    GvasPropBody::Opaque {
                        raw_after_type: raw[after_type_pos..cur.pos].to_vec(),
                        summary: format!("<Map:{kt}->{vt} {size_usize}B>"),
                    }
                }
                other => {
                    let _ = read_guid_header(&mut cur)?;
                    cur.read_bytes(size_usize)?;
                    GvasPropBody::Opaque {
                        raw_after_type: raw[after_type_pos..cur.pos].to_vec(),
                        summary: format!("<{other} {size_usize}B>"),
                    }
                }
            };

            properties.push(GvasProperty {
                name,
                prop_type,
                display_key,
                body,
            });
        }

        if !saw_none {
            return Err(CheatError::SaveFormat(
                "GVAS 屬性數量超過上限或缺少 None 結尾標記，為避免損毀存檔已拒絕開啟".to_string(),
            ));
        }

        let trailing_bytes = raw[cur.pos..].to_vec();
        let index_by_key: HashMap<String, usize> = properties
            .iter()
            .enumerate()
            .map(|(i, p)| (p.display_key.clone(), i))
            .collect();

        Ok(Self {
            save_path: save_path.to_path_buf(),
            game_name: game_name.to_string(),
            raw_header,
            properties,
            trailing_bytes,
            index_by_key,
        })
    }

    pub fn get_entries(&self) -> Vec<(String, String, String, bool)> {
        self.properties
            .iter()
            .map(|p| match &p.body {
                GvasPropBody::Scalar { val, .. } => {
                    let (t, raw) = match val {
                        GvasScalar::Bool(b) => ("Bool", b.to_string()),
                        GvasScalar::Int32(v) => ("Int32", v.to_string()),
                        GvasScalar::UInt32(v) => ("UInt32", v.to_string()),
                        GvasScalar::Int64(v) => ("Int64", v.to_string()),
                        GvasScalar::UInt64(v) => ("UInt64", v.to_string()),
                        GvasScalar::Float(v) => ("Float", format!("{v}")),
                        GvasScalar::Double(v) => ("Double", format!("{v}")),
                        GvasScalar::Str { text, .. } => ("String", text.clone()),
                    };
                    (p.display_key.clone(), format!("[{t}] {raw}"), raw, true)
                }
                GvasPropBody::Opaque { summary, .. } => (
                    p.display_key.clone(),
                    summary.clone(),
                    summary.clone(),
                    false,
                ),
            })
            .collect()
    }

    pub fn set_entry(&mut self, key: &str, raw_val: &str) -> bool {
        let Some(&idx) = self.index_by_key.get(key) else {
            return false;
        };
        let Some(prop) = self.properties.get_mut(idx) else {
            return false;
        };
        let GvasPropBody::Scalar { val, .. } = &mut prop.body else {
            return false;
        };
        let trimmed = raw_val.trim();
        match val {
            GvasScalar::Bool(b) => {
                if trimmed.eq_ignore_ascii_case("true") || trimmed == "1" {
                    *b = true;
                    true
                } else if trimmed.eq_ignore_ascii_case("false") || trimmed == "0" {
                    *b = false;
                    true
                } else {
                    false
                }
            }
            GvasScalar::Int32(v) => trimmed.parse::<i32>().map(|n| *v = n).is_ok(),
            GvasScalar::UInt32(v) => trimmed.parse::<u32>().map(|n| *v = n).is_ok(),
            GvasScalar::Int64(v) => trimmed.parse::<i64>().map(|n| *v = n).is_ok(),
            GvasScalar::UInt64(v) => trimmed.parse::<u64>().map(|n| *v = n).is_ok(),
            GvasScalar::Float(v) => trimmed
                .parse::<f32>()
                .ok()
                .filter(|f| f.is_finite())
                .map(|f| *v = f)
                .is_some(),
            GvasScalar::Double(v) => trimmed
                .parse::<f64>()
                .ok()
                .filter(|f| f.is_finite())
                .map(|f| *v = f)
                .is_some(),
            GvasScalar::Str { text, .. } => {
                *text = raw_val.to_string();
                true
            }
        }
    }

    pub fn unlock_all_flags(&mut self) -> usize {
        const KEYS: &[&str] = &[
            "flg", "flag", "unlock", "clear", "open", "cg", "fin", "gallery", "scene", "ending",
        ];
        let mut count = 0;
        for prop in &mut self.properties {
            let low = prop.name.to_ascii_lowercase();
            if !KEYS.iter().any(|kw| low.contains(kw)) {
                continue;
            }
            if let GvasPropBody::Scalar { val, .. } = &mut prop.body {
                match val {
                    GvasScalar::Bool(b) if !*b => {
                        *b = true;
                        count += 1;
                    }
                    GvasScalar::Int32(v) if *v == 0 => {
                        *v = 1;
                        count += 1;
                    }
                    _ => {}
                }
            }
        }
        count
    }

    pub fn serialize(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.raw_header.len() + 256);
        out.extend_from_slice(&self.raw_header);

        for prop in &self.properties {
            write_fstring(&mut out, &prop.name, false);
            write_fstring(&mut out, &prop.prop_type, false);
            match &prop.body {
                GvasPropBody::Opaque { raw_after_type, .. } => {
                    out.extend_from_slice(raw_after_type);
                }
                GvasPropBody::Scalar {
                    array_index,
                    guid_header,
                    val,
                } => match val {
                    GvasScalar::Bool(b) => {
                        out.extend_from_slice(&0i32.to_le_bytes());
                        out.extend_from_slice(&array_index.to_le_bytes());
                        out.push(if *b { 1 } else { 0 });
                        out.extend_from_slice(guid_header);
                    }
                    GvasScalar::Int32(v) => {
                        out.extend_from_slice(&4i32.to_le_bytes());
                        out.extend_from_slice(&array_index.to_le_bytes());
                        out.extend_from_slice(guid_header);
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                    GvasScalar::UInt32(v) => {
                        out.extend_from_slice(&4i32.to_le_bytes());
                        out.extend_from_slice(&array_index.to_le_bytes());
                        out.extend_from_slice(guid_header);
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                    GvasScalar::Int64(v) => {
                        out.extend_from_slice(&8i32.to_le_bytes());
                        out.extend_from_slice(&array_index.to_le_bytes());
                        out.extend_from_slice(guid_header);
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                    GvasScalar::UInt64(v) => {
                        out.extend_from_slice(&8i32.to_le_bytes());
                        out.extend_from_slice(&array_index.to_le_bytes());
                        out.extend_from_slice(guid_header);
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                    GvasScalar::Float(v) => {
                        out.extend_from_slice(&4i32.to_le_bytes());
                        out.extend_from_slice(&array_index.to_le_bytes());
                        out.extend_from_slice(guid_header);
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                    GvasScalar::Double(v) => {
                        out.extend_from_slice(&8i32.to_le_bytes());
                        out.extend_from_slice(&array_index.to_le_bytes());
                        out.extend_from_slice(guid_header);
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                    GvasScalar::Str { text, utf16 } => {
                        let mut str_payload = Vec::new();
                        write_fstring(&mut str_payload, text, *utf16);
                        out.extend_from_slice(&(str_payload.len() as i32).to_le_bytes());
                        out.extend_from_slice(&array_index.to_le_bytes());
                        out.extend_from_slice(guid_header);
                        out.extend_from_slice(&str_payload);
                    }
                },
            }
        }

        write_fstring(&mut out, "None", false);
        out.extend_from_slice(&self.trailing_bytes);
        out
    }

    pub fn save(&self) -> CheatResult<PathBuf> {
        if self.save_path.exists() {
            create_save_backup(&self.save_path, &self.game_name)?;
        }
        let bytes = self.serialize();
        atomic_write(&self.save_path, &bytes)?;
        Ok(self.save_path.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_synthetic_gvas() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"GVAS");
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&522u32.to_le_bytes());
        b.extend_from_slice(&1008u32.to_le_bytes());
        b.extend_from_slice(&5u16.to_le_bytes());
        b.extend_from_slice(&3u16.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        write_fstring(&mut b, "++UE5+Release-5.3", false);
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        write_fstring(&mut b, "/Game/BP_SaveGame.BP_SaveGame_C", false);

        write_fstring(&mut b, "Gold", false);
        write_fstring(&mut b, "IntProperty", false);
        b.extend_from_slice(&4i32.to_le_bytes());
        b.extend_from_slice(&0i32.to_le_bytes());
        b.push(0);
        b.extend_from_slice(&500i32.to_le_bytes());

        write_fstring(&mut b, "CG_Unlock", false);
        write_fstring(&mut b, "BoolProperty", false);
        b.extend_from_slice(&0i32.to_le_bytes());
        b.extend_from_slice(&0i32.to_le_bytes());
        b.push(0);
        b.push(0);

        write_fstring(&mut b, "PlayerName", false);
        write_fstring(&mut b, "StrProperty", false);
        let mut sp = Vec::new();
        write_fstring(&mut sp, "Hero", false);
        b.extend_from_slice(&(sp.len() as i32).to_le_bytes());
        b.extend_from_slice(&0i32.to_le_bytes());
        b.push(0);
        b.extend_from_slice(&sp);

        write_fstring(&mut b, "None", false);
        b.extend_from_slice(&0u32.to_le_bytes());
        b
    }

    #[test]
    fn gvas_roundtrip_edit_and_unlock() {
        let dir = std::env::temp_dir().join("hgame_manager_test_gvas");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("test.sav");
        let orig = build_synthetic_gvas();
        fs::write(&path, &orig).unwrap();

        let mut ed = UnrealGvasSaveEditor::open(&path, "TestUE").unwrap();
        assert_eq!(ed.serialize(), orig);

        assert!(ed.set_entry("Gold", "99999"));
        assert!(!ed.set_entry("Gold", "abc"));
        assert!(ed.set_entry("PlayerName", "NewHero"));
        assert_eq!(ed.unlock_all_flags(), 1);

        let bytes2 = ed.serialize();
        fs::write(&path, &bytes2).unwrap();
        let ed2 = UnrealGvasSaveEditor::open(&path, "TestUE").unwrap();
        let entries = ed2.get_entries();
        assert!(entries
            .iter()
            .any(|(k, _, v, _)| k == "Gold" && v == "99999"));
        assert!(entries
            .iter()
            .any(|(k, _, v, _)| k == "CG_Unlock" && v == "true"));
        assert!(entries
            .iter()
            .any(|(k, _, v, _)| k == "PlayerName" && v == "NewHero"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gvas_rejects_missing_none_terminator() {
        let dir = std::env::temp_dir().join("hgame_manager_test_gvas_trunc");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("trunc.sav");
        let mut orig = build_synthetic_gvas();
        orig.truncate(orig.len() - 13); // cut off None terminator
        fs::write(&path, &orig).unwrap();
        assert!(UnrealGvasSaveEditor::open(&path, "TestUE").is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
