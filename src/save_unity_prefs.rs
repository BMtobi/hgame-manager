//! Unity Windows Registry `PlayerPrefs` Editor (`HKCU\Software\<Company>\<Product>`).
//!
//! Strictly on-demand: only queries the Windows Registry when the user opens
//! PlayerPrefs in the Save Editor tab, adding zero idle CPU or RAM overhead.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;
use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    KEY_SET_VALUE, REG_BINARY, REG_DWORD, REG_QWORD, REG_SZ, REG_VALUE_TYPE,
};

use crate::backup::{atomic_write, backup_dir_for_game};
use crate::error::{CheatError, CheatResult};

const MAX_REG_VALUES: usize = 4096;
const MAX_VALUE_NAME_CHARS: usize = 16384;
const MAX_VALUE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum PrefValue {
    Int(i32),
    Float(f64),
    BinaryUtf8 { text: String, trailing_nul: bool },
    StringSz(String),
    RawBinary { reg_type: u32, bytes: Vec<u8> },
}

impl PrefValue {
    pub fn type_label(&self) -> &'static str {
        match self {
            Self::Int(_) => "Int",
            Self::Float(_) => "Float",
            Self::BinaryUtf8 { .. } => "String",
            Self::StringSz(_) => "REG_SZ",
            Self::RawBinary { .. } => "Binary",
        }
    }

    pub fn is_editable(&self) -> bool {
        !matches!(self, Self::RawBinary { .. })
    }

    pub fn to_display_raw(&self) -> String {
        match self {
            Self::Int(v) => v.to_string(),
            Self::Float(v) => format!("{v}"),
            Self::BinaryUtf8 { text, .. } | Self::StringSz(text) => text.clone(),
            Self::RawBinary { bytes, .. } => format!("<{} bytes>", bytes.len()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrefEntry {
    pub raw_name: String,
    pub display_name: String,
    pub is_system: bool,
    pub value: PrefValue,
    pub modified: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct PrefsBackupSnapshot {
    reg_subkey: String,
    entries: Vec<PrefEntry>,
}

pub struct UnityPlayerPrefsEditor {
    pub game_name: String,
    pub reg_subkey: String,
    pub entries: Vec<PrefEntry>,
    pub show_system_keys: bool,
    index_by_raw: HashMap<String, usize>,
}

/// Strips Unity's `_h<digits>` djb2 hash suffix for readable UI display.
pub fn strip_unity_hash_suffix(raw_name: &str) -> String {
    if let Some(pos) = raw_name.rfind("_h") {
        let suffix = &raw_name[pos + 2..];
        if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) {
            return raw_name[..pos].to_string();
        }
    }
    raw_name.to_string()
}

pub fn is_unity_system_pref(display_name: &str) -> bool {
    let low = display_name.to_ascii_lowercase();
    low.starts_with("screenmanager ")
        || low.starts_with("unitygraphicsquality")
        || low.starts_with("unityselectmonitor")
        || low.starts_with("unity.cloud_userid")
        || low.starts_with("unity.player_session")
        || low.starts_with("__cloudasset")
}

fn is_safe_reg_segment(seg: &str, is_company: bool) -> bool {
    if seg.is_empty() || seg.len() > 255 {
        return false;
    }
    if seg == "." || seg == ".." || seg.contains("..") {
        return false;
    }
    if seg.contains('\\') || seg.contains('/') || seg.contains('\0') {
        return false;
    }
    if is_company {
        let low = seg.to_ascii_lowercase();
        if matches!(
            low.as_str(),
            "microsoft" | "windows" | "classes" | "policies" | "registeredapplications"
        ) {
            return false;
        }
    }
    true
}

/// Parses Unity `app.info` (handling UTF-8 BOM and validating company/product segments).
pub fn parse_unity_app_info(app_info_path: &Path) -> Option<(String, String)> {
    let txt = fs::read_to_string(app_info_path).ok()?;
    let stripped = txt.trim_start_matches('\u{feff}');
    let lines: Vec<&str> = stripped
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() < 2 {
        return None;
    }
    let company = lines[0];
    let product = lines[1];
    if !is_safe_reg_segment(company, true) || !is_safe_reg_segment(product, false) {
        return None;
    }
    Some((company.to_string(), product.to_string()))
}

/// Locates Unity `(Company, Product)` from `*_Data/app.info` inside `game_folder`.
pub fn find_unity_app_info(game_folder: &Path) -> Option<(String, String)> {
    for entry in WalkDir::new(game_folder)
        .max_depth(3)
        .into_iter()
        .filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            let l = e.file_name().to_string_lossy().to_ascii_lowercase();
            !matches!(
                l.as_str(),
                "_orig_backup" | "monobleedingedge" | "il2cpp_data" | "managed" | "streamingassets"
            )
        })
        .flatten()
    {
        if entry.file_type().is_file()
            && entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case("app.info")
        {
            if let Some(pair) = parse_unity_app_info(entry.path()) {
                return Some(pair);
            }
        }
    }
    None
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
}

fn open_hkcu_key(subkey: &str, access: u32) -> CheatResult<RegKeyGuard> {
    let wide_sub = to_wide_null(subkey);
    let mut hkey: HKEY = std::ptr::null_mut();
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide_sub.as_ptr(), 0, access, &mut hkey) };
    if status != ERROR_SUCCESS {
        return Err(CheatError::SaveFormat(format!(
            "無法開啟登錄檔鍵 HKCU\\{subkey} (code={status})。若尚未建立，請先啟動並遊玩一次遊戲。"
        )));
    }
    Ok(RegKeyGuard(hkey))
}

fn decode_reg_value(vtype: REG_VALUE_TYPE, data: &[u8]) -> PrefValue {
    match vtype {
        REG_DWORD if data.len() == 4 => {
            let v = i32::from_le_bytes([data[0], data[1], data[2], data[3]]);
            PrefValue::Int(v)
        }
        REG_QWORD if data.len() == 8 => {
            let bits = u64::from_le_bytes([
                data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7],
            ]);
            let f = f64::from_bits(bits);
            if f.is_finite() {
                PrefValue::Float(f)
            } else {
                PrefValue::RawBinary {
                    reg_type: vtype,
                    bytes: data.to_vec(),
                }
            }
        }
        REG_BINARY => {
            let trailing_nul = data.last() == Some(&0);
            let trimmed = if trailing_nul {
                &data[..data.len() - 1]
            } else {
                data
            };
            if let Ok(s) = std::str::from_utf8(trimmed) {
                if !s.bytes().any(|b| b < 0x09 || (b > 0x0d && b < 0x20)) {
                    return PrefValue::BinaryUtf8 {
                        text: s.to_string(),
                        trailing_nul,
                    };
                }
            }
            PrefValue::RawBinary {
                reg_type: vtype,
                bytes: data.to_vec(),
            }
        }
        REG_SZ => {
            let u16s: Vec<u16> = data
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&c| c != 0)
                .collect();
            PrefValue::StringSz(String::from_utf16_lossy(&u16s))
        }
        _ => PrefValue::RawBinary {
            reg_type: vtype,
            bytes: data.to_vec(),
        },
    }
}

fn read_all_entries_from_hkey(hkey: HKEY) -> Vec<PrefEntry> {
    let mut entries = Vec::new();
    let mut name_buf = vec![0u16; 512];
    let mut data_buf = vec![0u8; 4096];

    for idx in 0..MAX_REG_VALUES as u32 {
        let mut rc;
        let mut name_len;
        let mut data_len;
        let mut vtype: REG_VALUE_TYPE = 0;

        loop {
            name_len = name_buf.len() as u32;
            data_len = data_buf.len() as u32;
            rc = unsafe {
                RegEnumValueW(
                    hkey,
                    idx,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    std::ptr::null_mut(),
                    &mut vtype,
                    data_buf.as_mut_ptr(),
                    &mut data_len,
                )
            };

            if rc != ERROR_MORE_DATA {
                break;
            }

            let mut grew = false;
            if (data_len as usize) > data_buf.len() {
                if (data_len as usize) > MAX_VALUE_BYTES {
                    break;
                }
                data_buf.resize(data_len as usize, 0);
                grew = true;
            } else if name_buf.len() < MAX_VALUE_NAME_CHARS {
                let next_len = (name_buf.len() * 2).min(MAX_VALUE_NAME_CHARS);
                name_buf.resize(next_len, 0);
                grew = true;
            }
            if !grew {
                break;
            }
        }

        if rc == ERROR_NO_MORE_ITEMS {
            break;
        }
        if rc != ERROR_SUCCESS {
            continue;
        }

        let safe_name_len = (name_len as usize).min(name_buf.len());
        let safe_data_len = (data_len as usize).min(data_buf.len());
        let raw_name = String::from_utf16_lossy(&name_buf[..safe_name_len]);
        let display_name = strip_unity_hash_suffix(&raw_name);
        let is_system = is_unity_system_pref(&display_name);
        let value = decode_reg_value(vtype, &data_buf[..safe_data_len]);

        entries.push(PrefEntry {
            raw_name,
            display_name,
            is_system,
            value,
            modified: false,
        });
    }

    entries.sort_by(|a, b| {
        a.is_system.cmp(&b.is_system).then_with(|| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
        })
    });
    entries
}

impl UnityPlayerPrefsEditor {
    pub fn open_for_game(game_folder: &Path, game_name: &str) -> CheatResult<Self> {
        let (company, product) = find_unity_app_info(game_folder).ok_or_else(|| {
            CheatError::SaveFormat(
                "找不到有效的 Unity app.info，無法定位 HKCU\\Software\\<Company>\\<Product>"
                    .to_string(),
            )
        })?;
        Self::open_subkey(&company, &product, game_name)
    }

    pub fn open_subkey(company: &str, product: &str, game_name: &str) -> CheatResult<Self> {
        if !is_safe_reg_segment(company, true) || !is_safe_reg_segment(product, false) {
            return Err(CheatError::SaveFormat(
                "app.info 的公司或產品名稱不合法，已拒絕存取登錄檔".to_string(),
            ));
        }
        let reg_subkey = format!(r"Software\{company}\{product}");
        let guard = open_hkcu_key(&reg_subkey, KEY_READ)?;
        let entries = read_all_entries_from_hkey(guard.0);
        let index_by_raw: HashMap<String, usize> = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.raw_name.clone(), i))
            .collect();

        Ok(Self {
            game_name: game_name.to_string(),
            reg_subkey,
            entries,
            show_system_keys: false,
            index_by_raw,
        })
    }

    /// Returns `(raw_name, display_label, editable_raw_value, is_editable)`.
    pub fn get_entries(&self) -> Vec<(String, String, String, bool)> {
        self.entries
            .iter()
            .filter(|e| self.show_system_keys || !e.is_system)
            .map(|e| {
                let raw_val = e.value.to_display_raw();
                let disp = format!("[{}] {}", e.value.type_label(), raw_val);
                (e.raw_name.clone(), disp, raw_val, e.value.is_editable())
            })
            .collect()
    }

    pub fn display_key_for<'a>(&'a self, raw_name: &'a str) -> &'a str {
        self.index_by_raw
            .get(raw_name)
            .and_then(|&i| self.entries.get(i))
            .map(|e| e.display_name.as_str())
            .unwrap_or(raw_name)
    }

    pub fn set_entry(&mut self, raw_name: &str, new_val: &str) -> bool {
        let Some(&idx) = self.index_by_raw.get(raw_name) else {
            return false;
        };
        let Some(entry) = self.entries.get_mut(idx) else {
            return false;
        };
        let trimmed = new_val.trim();
        let updated = match &mut entry.value {
            PrefValue::Int(v) => {
                if let Ok(n) = trimmed.parse::<i32>() {
                    *v = n;
                    true
                } else if trimmed.eq_ignore_ascii_case("true") {
                    *v = 1;
                    true
                } else if trimmed.eq_ignore_ascii_case("false") {
                    *v = 0;
                    true
                } else {
                    false
                }
            }
            PrefValue::Float(v) => {
                if let Ok(f) = trimmed.parse::<f64>() {
                    if f.is_finite() {
                        *v = f;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            PrefValue::BinaryUtf8 { text, .. } | PrefValue::StringSz(text) => {
                *text = new_val.to_string();
                true
            }
            PrefValue::RawBinary { .. } => false,
        };
        if updated {
            entry.modified = true;
        }
        updated
    }

    pub fn unlock_all_flags(&mut self) -> usize {
        const KEYS: &[&str] = &[
            "flg", "flag", "unlock", "clear", "open", "cg", "fin", "gallery", "scene", "ending",
        ];
        let mut count = 0;
        for entry in &mut self.entries {
            if entry.is_system {
                continue;
            }
            let low = entry.display_name.to_ascii_lowercase();
            if !KEYS.iter().any(|kw| low.contains(kw)) {
                continue;
            }
            if let PrefValue::Int(v) = &mut entry.value {
                if *v == 0 {
                    *v = 1;
                    entry.modified = true;
                    count += 1;
                }
            }
        }
        count
    }

    fn orig_backup_path(&self) -> PathBuf {
        backup_dir_for_game(&self.game_name).join("playerprefs_orig.json")
    }

    pub fn save(&mut self) -> CheatResult<PathBuf> {
        let orig = self.orig_backup_path();
        let guard = open_hkcu_key(&self.reg_subkey, KEY_READ | KEY_SET_VALUE)?;

        // Write true pre-modification original snapshot once before mutating Registry
        if !orig.exists() {
            let dir = backup_dir_for_game(&self.game_name);
            fs::create_dir_all(&dir)?;
            let pre_entries = read_all_entries_from_hkey(guard.0);
            let orig_snap = PrefsBackupSnapshot {
                reg_subkey: self.reg_subkey.clone(),
                entries: pre_entries,
            };
            let orig_bytes = serde_json::to_vec_pretty(&orig_snap)?;
            atomic_write(&orig, &orig_bytes)?;
        }

        for entry in &mut self.entries {
            if !entry.modified {
                continue;
            }
            write_single_reg_value(guard.0, &entry.raw_name, &entry.value)?;
            entry.modified = false;
        }
        Ok(orig)
    }

    pub fn restore_original(&mut self) -> CheatResult<usize> {
        let orig = self.orig_backup_path();
        if !orig.is_file() {
            return Err(CheatError::SaveFormat(
                "找不到 PlayerPrefs 的原始備份檔".to_string(),
            ));
        }
        let raw = fs::read_to_string(&orig)?;
        let snap: PrefsBackupSnapshot = serde_json::from_str(&raw)?;
        let guard = open_hkcu_key(&self.reg_subkey, KEY_READ | KEY_SET_VALUE)?;

        let mut restored = 0;
        for e in &snap.entries {
            write_single_reg_value(guard.0, &e.raw_name, &e.value)?;
            restored += 1;
        }
        self.entries = read_all_entries_from_hkey(guard.0);
        self.index_by_raw = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.raw_name.clone(), i))
            .collect();
        Ok(restored)
    }
}

fn write_single_reg_value(hkey: HKEY, raw_name: &str, val: &PrefValue) -> CheatResult<()> {
    let wname = to_wide_null(raw_name);
    let (vtype, bytes): (REG_VALUE_TYPE, Vec<u8>) = match val {
        PrefValue::Int(v) => (REG_DWORD, v.to_le_bytes().to_vec()),
        PrefValue::Float(v) => (REG_QWORD, v.to_bits().to_le_bytes().to_vec()),
        PrefValue::BinaryUtf8 { text, trailing_nul } => {
            let mut b = text.as_bytes().to_vec();
            if *trailing_nul {
                b.push(0);
            }
            (REG_BINARY, b)
        }
        PrefValue::StringSz(s) => {
            let w = to_wide_null(s);
            let mut b = Vec::with_capacity(w.len() * 2);
            for u in w {
                b.extend_from_slice(&u.to_le_bytes());
            }
            (REG_SZ, b)
        }
        PrefValue::RawBinary { reg_type, bytes } => (*reg_type, bytes.clone()),
    };

    let rc = unsafe {
        RegSetValueExW(
            hkey,
            wname.as_ptr(),
            0,
            vtype,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(CheatError::SaveFormat(format!(
            "寫入登錄檔鍵值 {raw_name} 失敗 (code={rc})"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_unity_hash_works() {
        assert_eq!(strip_unity_hash_suffix("Gold_h123456789"), "Gold");
        assert_eq!(
            strip_unity_hash_suffix("Screenmanager Resolution Width_h182942802"),
            "Screenmanager Resolution Width"
        );
        assert_eq!(strip_unity_hash_suffix("plain_key"), "plain_key");
        assert_eq!(strip_unity_hash_suffix("weird_h12a"), "weird_h12a");
    }

    #[test]
    fn system_pref_detection() {
        assert!(is_unity_system_pref("Screenmanager Fullscreen mode"));
        assert!(is_unity_system_pref("UnityGraphicsQuality"));
        assert!(is_unity_system_pref("unity.cloud_userid"));
        assert!(!is_unity_system_pref("PlayerGold"));
        assert!(!is_unity_system_pref("CG_Unlock_01"));
    }

    #[test]
    fn safe_reg_segment_blocks_injection() {
        assert!(is_safe_reg_segment("GoldenBoy", true));
        assert!(!is_safe_reg_segment("Microsoft", true));
        assert!(!is_safe_reg_segment("Windows", true));
        assert!(!is_safe_reg_segment(r"Foo\Bar", true));
        assert!(!is_safe_reg_segment("..", false));
    }

    #[test]
    fn decode_reg_values_correctly() {
        assert_eq!(
            decode_reg_value(REG_DWORD, &12345i32.to_le_bytes()),
            PrefValue::Int(12345)
        );
        assert_eq!(
            decode_reg_value(REG_QWORD, &3.5f64.to_bits().to_le_bytes()),
            PrefValue::Float(3.5)
        );
        assert_eq!(
            decode_reg_value(REG_BINARY, b"hello\0"),
            PrefValue::BinaryUtf8 {
                text: "hello".to_string(),
                trailing_nul: true
            }
        );
        assert_eq!(
            decode_reg_value(REG_BINARY, b"raw"),
            PrefValue::BinaryUtf8 {
                text: "raw".to_string(),
                trailing_nul: false
            }
        );
    }
}
