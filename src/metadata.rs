//! Game Display Name & RJ Code Metadata Manager (game_metadata.json).

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::backup::{
    app_root, atomic_write, backup_corrupt_file, create_metadata_backup,
    create_metadata_backup_in_dir,
};
#[allow(unused_imports)]
pub use crate::backup::{list_metadata_backups, restore_metadata_backup};
use crate::error::{CheatError, CheatResult};

const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn build_http_agent(timeout_secs: u64) -> CheatResult<ureq::Agent> {
    let tls = native_tls::TlsConnector::new()
        .map_err(|e| CheatError::Network(format!("初始化 TLS 失敗: {e}")))?;
    Ok(ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(timeout_secs))
        .tls_connector(Arc::new(tls))
        .build())
}

fn shared_http_agent() -> CheatResult<&'static ureq::Agent> {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    if let Some(a) = AGENT.get() {
        return Ok(a);
    }
    let created = build_http_agent(12)?;
    let _ = AGENT.set(created);
    AGENT
        .get()
        .ok_or_else(|| CheatError::Network("初始化共用 HTTP Agent 失敗".to_string()))
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GameMeta {
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub rj: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ra: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub steam_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub exe_path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub last_played_ts: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub release_date: String,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collections: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<u8>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub install_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub custom_cover: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub use_locale_emulator: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub launch_args: String,
}

/// Split a Windows command-line launch argument string into discrete tokens
/// with proper double-quote and backslash-quote handling (no shell execution).
#[allow(dead_code)]
pub fn parse_launch_args(raw: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut chars = raw.chars().peekable();

    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }

        let mut token = String::new();
        let mut in_quotes = false;
        let mut token_started = false;

        while let Some(&c) = chars.peek() {
            if !in_quotes && c.is_whitespace() {
                break;
            }
            if c == '\\' {
                let mut bs_count = 0usize;
                while chars.peek() == Some(&'\\') {
                    chars.next();
                    bs_count += 1;
                }
                if chars.peek() == Some(&'"') {
                    for _ in 0..(bs_count / 2) {
                        token.push('\\');
                    }
                    if bs_count % 2 == 1 {
                        token.push('"');
                        chars.next();
                    } else {
                        in_quotes = !in_quotes;
                        chars.next();
                    }
                } else {
                    for _ in 0..bs_count {
                        token.push('\\');
                    }
                }
                token_started = true;
                continue;
            }
            if c == '"' {
                chars.next();
                in_quotes = !in_quotes;
                token_started = true;
                continue;
            }
            chars.next();
            token.push(c);
            token_started = true;
        }

        if token_started {
            args.push(token);
        }
    }

    args
}

pub type MetadataMap = BTreeMap<String, GameMeta>;

pub fn meta_file_path() -> PathBuf {
    app_root().join("game_metadata.json")
}

pub fn load_metadata_checked_from(p: &Path) -> (MetadataMap, Option<String>) {
    match fs::read_to_string(p) {
        Ok(txt) => match serde_json::from_str::<MetadataMap>(&txt) {
            Ok(map) => (map, None),
            Err(e) => {
                backup_corrupt_file(p);
                (
                    BTreeMap::new(),
                    Some(format!(
                        "⚠ game_metadata.json 解析失敗（已備份為 .corrupt.bak）：{e}"
                    )),
                )
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (BTreeMap::new(), None),
        Err(e) => (
            BTreeMap::new(),
            Some(format!(
                "⚠ 讀取 game_metadata.json 失敗（已鎖定保護避免覆寫）：{e}"
            )),
        ),
    }
}

pub fn load_metadata_checked() -> (MetadataMap, Option<String>) {
    load_metadata_checked_from(&meta_file_path())
}

pub fn load_metadata() -> MetadataMap {
    load_metadata_checked().0
}

/// Bounded in-memory undo stack for [`MetadataMap`] edits.
#[derive(Debug, Clone)]
pub struct MetadataUndoStack {
    max_depth: usize,
    entries: Vec<(String, MetadataMap)>,
}

impl Default for MetadataUndoStack {
    fn default() -> Self {
        Self::new(20)
    }
}

#[allow(dead_code)]
impl MetadataUndoStack {
    pub fn new(max_depth: usize) -> Self {
        Self {
            max_depth: max_depth.max(1),
            entries: Vec::new(),
        }
    }

    pub fn push(&mut self, label: impl Into<String>, snapshot: MetadataMap) {
        if self.entries.len() >= self.max_depth {
            self.entries.remove(0);
        }
        self.entries.push((label.into(), snapshot));
    }

    pub fn undo(&mut self) -> Option<(String, MetadataMap)> {
        self.entries.pop()
    }

    pub fn can_undo(&self) -> bool {
        !self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn peek_label(&self) -> Option<&str> {
        self.entries.last().map(|(lbl, _)| lbl.as_str())
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

pub fn save_metadata_to(meta: &MetadataMap, p: &Path) -> CheatResult<()> {
    let txt = serde_json::to_string_pretty(meta)?;
    atomic_write(p, txt.as_bytes())
}

/// Snapshot existing metadata file into `backup_dir` (pruned to last 20) before overwriting `p`.
#[allow(dead_code)]
pub fn save_metadata_to_with_backup(
    meta: &MetadataMap,
    p: &Path,
    backup_dir: &Path,
) -> CheatResult<()> {
    let _ = create_metadata_backup_in_dir(p, backup_dir)?;
    save_metadata_to(meta, p)
}

pub fn save_metadata(meta: &MetadataMap) -> CheatResult<()> {
    let p = meta_file_path();
    let _ = create_metadata_backup(&p)?;
    save_metadata_to(meta, &p)
}

pub fn save_metadata_bytes_to(bytes: &[u8], p: &Path) -> CheatResult<()> {
    atomic_write(p, bytes)
}

pub fn save_metadata_bytes(bytes: &[u8]) -> CheatResult<()> {
    let p = meta_file_path();
    let _ = create_metadata_backup(&p)?;
    save_metadata_bytes_to(bytes, &p)
}

pub fn default_clean_name(folder_name: &str) -> String {
    let mut s = folder_name;
    for suf in ["_TC_ch", "_ch", "_xh", "_Data_ch"] {
        if let Some(stripped) = s.strip_suffix(suf) {
            s = stripped;
            break;
        }
    }
    s.trim().to_string()
}

pub fn get_game_display_info(folder_name: &str, meta_cache: &MetadataMap) -> (String, String) {
    let (dn, rj, ra) = get_game_full_info(folder_name, meta_cache);
    let primary_code = if !rj.is_empty() { rj } else { ra };
    (dn, primary_code)
}

/// Return `(display_name, rj_code, ra_code)`.
/// Backward-compatible: if an old entry stored an `RA...` code inside `rj`, it is mapped to `ra_code`.
pub fn get_game_full_info(folder_name: &str, meta_cache: &MetadataMap) -> (String, String, String) {
    if let Some(entry) = meta_cache.get(folder_name) {
        let dn = entry.display_name.trim();
        let display_name = if dn.is_empty() {
            default_clean_name(folder_name)
        } else {
            dn.to_string()
        };
        let raw_rj_in = entry.rj.trim();
        let raw_ra_in = entry.ra.trim();
        let raw_rj = {
            let norm = normalize_rj_code(raw_rj_in);
            if !norm.is_empty() {
                norm
            } else {
                raw_rj_in.to_ascii_uppercase()
            }
        };
        let raw_ra = {
            let norm = normalize_ra_code(raw_ra_in);
            if !norm.is_empty() {
                norm
            } else {
                raw_ra_in.to_ascii_uppercase()
            }
        };
        if raw_rj.starts_with("RA") && raw_ra.is_empty() {
            let norm_ra = normalize_ra_code(&raw_rj);
            return (
                display_name,
                String::new(),
                if norm_ra.is_empty() { raw_rj } else { norm_ra },
            );
        }
        return (display_name, raw_rj, raw_ra);
    }
    (
        default_clean_name(folder_name),
        String::new(),
        String::new(),
    )
}

fn re_rj_code() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[^A-Za-z])((?:RJ|VJ|BJ|RE)\d{4,10})(?:[^0-9]|$)")
            .expect("valid RJ regex")
    })
}

fn re_ra_code() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[^A-Za-z])(RA\d{4,12})(?:[^0-9]|$)").expect("valid RA regex")
    })
}

fn re_steam_url() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:store\.steampowered\.com/app/|steamcommunity\.com/app/|steamdb\.info/app/|steam://(?:rungameid|store)/)(\d+)",
        )
        .expect("valid Steam URL regex")
    })
}

pub fn normalize_rj_code(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(cap) = re_rj_code().captures(trimmed) {
        return cap[1].to_ascii_uppercase();
    }
    String::new()
}

pub fn normalize_ra_code(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(cap) = re_ra_code().captures(trimmed) {
        return cap[1].to_ascii_uppercase();
    }
    String::new()
}

pub fn normalize_steam_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(cap) = re_steam_url().captures(trimmed) {
        return cap[1].to_string();
    }
    let stripped = trimmed
        .trim_start_matches("steam:")
        .trim_start_matches("STEAM:")
        .trim_start_matches("Steam:")
        .trim_start_matches("ST")
        .trim_start_matches("st")
        .trim();
    if !stripped.is_empty() && stripped.chars().all(|c| c.is_ascii_digit()) {
        return stripped.to_string();
    }
    String::new()
}

/// Extract a clean DLsite (`RJ`/`VJ`/`BJ`/`RE`), 072Project (`RA`), or Steam AppID from raw text or a store URL.
pub fn extract_any_store_code(raw: &str) -> String {
    let trimmed = raw.trim();
    if re_steam_url().is_match(trimmed) {
        let steam = normalize_steam_id(trimmed);
        if !steam.is_empty() {
            return steam;
        }
    }
    let rj = normalize_rj_code(trimmed);
    if !rj.is_empty() {
        return rj;
    }
    let ra = normalize_ra_code(trimmed);
    if !ra.is_empty() {
        return ra;
    }
    normalize_steam_id(trimmed)
}

/// Automatically populate missing `rj` and `ra` codes from a folder name without overwriting existing values.
pub fn auto_extract_codes_from_folder_name(folder_name: &str, entry: &mut GameMeta) -> bool {
    let mut changed = false;
    if entry.rj.trim().is_empty() {
        let rj = normalize_rj_code(folder_name);
        if !rj.is_empty() {
            entry.rj = rj;
            changed = true;
        }
    }
    if entry.ra.trim().is_empty() {
        let ra = normalize_ra_code(folder_name);
        if !ra.is_empty() {
            entry.ra = ra;
            changed = true;
        }
    }
    changed
}

pub fn get_game_steam_id(folder_name: &str, meta_cache: &MetadataMap) -> String {
    meta_cache
        .get(folder_name)
        .map(|e| normalize_steam_id(&e.steam_id))
        .unwrap_or_default()
}

pub fn get_game_last_played(folder_name: &str, meta_cache: &MetadataMap) -> u64 {
    meta_cache
        .get(folder_name)
        .map(|e| e.last_played_ts)
        .unwrap_or(0)
}

pub fn record_game_last_played(meta: &mut MetadataMap, folder_name: &str) -> CheatResult<u64> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let entry = meta.entry(folder_name.to_string()).or_default();
    entry.last_played_ts = now;
    save_metadata(meta)?;
    Ok(now)
}

fn month_name_to_num(m: &str) -> Option<u32> {
    match m.trim().to_ascii_lowercase().as_str() {
        "jan" | "january" => Some(1),
        "feb" | "february" => Some(2),
        "mar" | "march" => Some(3),
        "apr" | "april" => Some(4),
        "may" => Some(5),
        "jun" | "june" => Some(6),
        "jul" | "july" => Some(7),
        "aug" | "august" => Some(8),
        "sep" | "sept" | "september" => Some(9),
        "oct" | "october" => Some(10),
        "nov" | "november" => Some(11),
        "dec" | "december" => Some(12),
        _ => None,
    }
}

fn re_date_ymd() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:^|[^\d])(\d{4})[-/\.](\d{1,2})[-/\.](\d{1,2})(?:[^\d]|$)")
            .expect("valid ymd regex")
    })
}

fn re_date_mdy() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:^|[^\d])(\d{1,2})/(\d{1,2})/(\d{4})(?:[^\d]|$)").expect("valid mdy regex")
    })
}

fn re_date_cjk() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(\d{4})\s*年\s*(\d{1,2})\s*月\s*(\d{1,2})\s*日").expect("valid cjk date regex")
    })
}

fn re_date_dmy_en() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(\d{1,2})\s+([A-Za-z]+),?\s+(\d{4})").expect("valid dmy en regex")
    })
}

fn re_date_mdy_en() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)([A-Za-z]+)\s+(\d{1,2}),?\s+(\d{4})").expect("valid mdy en regex")
    })
}

fn is_valid_ymd(y: u32, m: u32, d: u32) -> bool {
    if !(1980..=2100).contains(&y) || !(1..=12).contains(&m) || d == 0 {
        return false;
    }
    let leap = (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400);
    let max_d = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => return false,
    };
    d <= max_d
}

pub fn normalize_release_date(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    // Fast path: already canonical YYYY-MM-DD (10 ASCII bytes) — zero regex work!
    let b = s.as_bytes();
    if b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
    {
        let y: u32 = s[0..4].parse().unwrap_or(0);
        let m: u32 = s[5..7].parse().unwrap_or(0);
        let d: u32 = s[8..10].parse().unwrap_or(0);
        return if is_valid_ymd(y, m, d) {
            s.to_string()
        } else {
            String::new()
        };
    }
    // 1. YYYY-MM-DD / YYYY/MM/DD / YYYY.MM.DD (DLsite "2022-08-19 00:00:00", ISO dates)
    if let Some(cap) = re_date_ymd().captures(s) {
        let y: u32 = cap[1].parse().unwrap_or(0);
        let m: u32 = cap[2].parse().unwrap_or(0);
        let d: u32 = cap[3].parse().unwrap_or(0);
        if is_valid_ymd(y, m, d) {
            return format!("{y:04}-{m:02}-{d:02}");
        }
    }
    // 2. MM/DD/YYYY (072Project "10/29/2026 10:00:00")
    if let Some(cap) = re_date_mdy().captures(s) {
        let m: u32 = cap[1].parse().unwrap_or(0);
        let d: u32 = cap[2].parse().unwrap_or(0);
        let y: u32 = cap[3].parse().unwrap_or(0);
        if is_valid_ymd(y, m, d) {
            return format!("{y:04}-{m:02}-{d:02}");
        }
    }
    // 3. CJK format "2024 年 5 月 18 日" (Steam tchinese)
    if let Some(cap) = re_date_cjk().captures(s) {
        let y: u32 = cap[1].parse().unwrap_or(0);
        let m: u32 = cap[2].parse().unwrap_or(0);
        let d: u32 = cap[3].parse().unwrap_or(0);
        if is_valid_ymd(y, m, d) {
            return format!("{y:04}-{m:02}-{d:02}");
        }
    }
    // 4. English Steam "18 May, 2024" or "May 18, 2024"
    if let Some(cap) = re_date_dmy_en().captures(s) {
        let d: u32 = cap[1].parse().unwrap_or(0);
        let m = month_name_to_num(&cap[2]).unwrap_or(0);
        let y: u32 = cap[3].parse().unwrap_or(0);
        if is_valid_ymd(y, m, d) {
            return format!("{y:04}-{m:02}-{d:02}");
        }
    }
    if let Some(cap) = re_date_mdy_en().captures(s) {
        let m = month_name_to_num(&cap[1]).unwrap_or(0);
        let d: u32 = cap[2].parse().unwrap_or(0);
        let y: u32 = cap[3].parse().unwrap_or(0);
        if is_valid_ymd(y, m, d) {
            return format!("{y:04}-{m:02}-{d:02}");
        }
    }
    String::new()
}

pub fn get_game_release_date(folder_name: &str, meta_cache: &MetadataMap) -> String {
    meta_cache
        .get(folder_name)
        .map(|e| normalize_release_date(&e.release_date))
        .unwrap_or_default()
}

/// Fetch release date (`YYYY-MM-DD`) from DLsite (`RJ`/`VJ`/`BJ`/`RE`), 072Project (`RA`), or Steam (AppID).
pub fn fetch_release_date_by_code(code: &str) -> Option<String> {
    fetch_bundle_by_single_code_opts(code, false, None)
        .ok()?
        .release_date
}

/// Fetch release date with platform priority: **DLsite (`RJ`/`VJ`/`BJ`/`RE`) > 072Project (`RA`) > Steam (`AppID`)**.
/// Returns `(yyyy_mm_dd, platform_label)`.
pub fn fetch_release_date_with_source(
    rj: &str,
    ra: &str,
    steam_id: &str,
) -> Option<(String, &'static str)> {
    let clean_rj = normalize_rj_code(rj);
    if !clean_rj.is_empty() {
        if let Some(d) = fetch_release_date_by_code(&clean_rj) {
            return Some((d, "DLsite"));
        }
    }
    let clean_ra = normalize_ra_code(ra);
    if !clean_ra.is_empty() {
        if let Some(d) = fetch_release_date_by_code(&clean_ra) {
            return Some((d, "072Project"));
        }
    }
    let clean_steam = normalize_steam_id(steam_id);
    if !clean_steam.is_empty() {
        if let Some(d) = fetch_release_date_by_code(&clean_steam) {
            return Some((d, "Steam"));
        }
    }
    None
}

#[allow(dead_code)]
pub fn fetch_release_date_for_game(rj: &str, ra: &str, steam_id: &str) -> Option<String> {
    fetch_release_date_with_source(rj, ra, steam_id).map(|(d, _)| d)
}

#[derive(Debug, Clone, Default)]
pub struct StoreBundle {
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub cover_url: Option<String>,
    pub release_date: Option<String>,
    pub primary_source: &'static str,
    pub title_from_chinese_store: bool,
}

#[derive(Debug)]
pub(crate) enum HttpCallErr {
    RateLimited,
    Cancelled,
    ClientStatus(u16),
    Transport(String),
}

impl fmt::Display for HttpCallErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RateLimited => write!(f, "請求過於頻繁 (HTTP 429)"),
            Self::Cancelled => write!(f, "已取消"),
            Self::ClientStatus(c) => write!(f, "HTTP 狀態 {c}"),
            Self::Transport(s) => write!(f, "{s}"),
        }
    }
}

fn host_cooldowns() -> &'static Mutex<HashMap<&'static str, Instant>> {
    static COOLDOWNS: OnceLock<Mutex<HashMap<&'static str, Instant>>> = OnceLock::new();
    COOLDOWNS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn sleep_cancelable(dur: Duration, cancel: Option<&AtomicBool>) -> bool {
    let mut rem = dur;
    while !rem.is_zero() {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return false;
        }
        let step = rem.min(Duration::from_millis(100));
        std::thread::sleep(step);
        rem = rem.saturating_sub(step);
    }
    !cancel.is_some_and(|c| c.load(Ordering::Relaxed))
}

fn wait_host_cooldown(host: &'static str, cancel: Option<&AtomicBool>) -> bool {
    let until_opt = host_cooldowns()
        .lock()
        .ok()
        .and_then(|g| g.get(host).copied());
    if let Some(until) = until_opt {
        let now = Instant::now();
        if until > now {
            return sleep_cancelable(until - now, cancel);
        }
    }
    !cancel.is_some_and(|c| c.load(Ordering::Relaxed))
}

fn set_host_cooldown(host: &'static str, secs: u64) {
    let until = Instant::now() + Duration::from_secs(secs.clamp(1, 15));
    if let Ok(mut g) = host_cooldowns().lock() {
        let cur = g.entry(host).or_insert(until);
        if until > *cur {
            *cur = until;
        }
    }
}

pub(crate) fn call_with_retry_agent<F>(
    host: &'static str,
    cancel: Option<&AtomicBool>,
    mut build_req: F,
) -> Result<ureq::Response, HttpCallErr>
where
    F: FnMut(&ureq::Agent) -> ureq::Request,
{
    let agent = shared_http_agent().map_err(|e| HttpCallErr::Transport(e.to_string()))?;
    for attempt in 0..2 {
        if !wait_host_cooldown(host, cancel) {
            return Err(HttpCallErr::Cancelled);
        }
        match build_req(agent).call() {
            Ok(resp) => return Ok(resp),
            Err(ureq::Error::Status(429, resp)) => {
                let retry_secs = resp
                    .header("Retry-After")
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .unwrap_or(3)
                    .clamp(1, 15);
                set_host_cooldown(host, retry_secs);
                if attempt == 0 && retry_secs <= 4 && wait_host_cooldown(host, cancel) {
                    continue;
                }
                return Err(HttpCallErr::RateLimited);
            }
            Err(ureq::Error::Status(code, _)) if (400..500).contains(&code) => {
                return Err(HttpCallErr::ClientStatus(code));
            }
            Err(ureq::Error::Status(code, _)) => {
                if attempt == 0 && sleep_cancelable(Duration::from_millis(350), cancel) {
                    continue;
                }
                return Err(HttpCallErr::Transport(format!("HTTP {code}")));
            }
            Err(e) => {
                if attempt == 0 && sleep_cancelable(Duration::from_millis(350), cancel) {
                    continue;
                }
                return Err(HttpCallErr::Transport(e.to_string()));
            }
        }
    }
    Err(HttpCallErr::Transport("重試後仍失敗".to_string()))
}

fn fetch_dlsite_bundle(
    _agent: &ureq::Agent,
    rj_up: &str,
    cancel: Option<&AtomicBool>,
) -> Option<StoreBundle> {
    let sites: &[&str] = if rj_up.starts_with("VJ") {
        &["pro", "maniax", "home"]
    } else if rj_up.starts_with("BJ") {
        &["books", "maniax", "pro"]
    } else {
        &["maniax", "pro", "home"]
    };
    for site in sites {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return None;
        }
        let url =
            format!("https://www.dlsite.com/{site}/api/=/product.json?workno={rj_up}&locale=zh_TW");
        let resp = match call_with_retry_agent("dlsite", cancel, |agent| {
            agent
                .get(&url)
                .set("User-Agent", BROWSER_UA)
                .set("Cookie", "adultchecked=1; locale=zh_TW")
                .set("Accept-Language", "zh-TW,zh;q=0.9")
        }) {
            Ok(r) => r,
            Err(HttpCallErr::RateLimited | HttpCallErr::Cancelled) => return None,
            Err(_) => continue,
        };
        let Ok(text) = resp.into_string() else {
            continue;
        };
        let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(item) = arr.first() else {
            continue;
        };

        let title = item
            .get("work_name")
            .and_then(Value::as_str)
            .map(|s| html_unescape_basic(s.trim()))
            .filter(|s| !s.is_empty());

        let mut tags = Vec::new();
        if let Some(genres) = item.get("genres").and_then(Value::as_array) {
            for g in genres {
                let name = g
                    .get("name")
                    .and_then(Value::as_str)
                    .or_else(|| g.get("name_base").and_then(Value::as_str))
                    .unwrap_or("")
                    .trim();
                if !name.is_empty() {
                    tags.push(name.to_string());
                }
            }
        }
        let tags = normalize_tags(tags);

        let cover_url = item
            .get("image_main")
            .and_then(|m| m.get("url"))
            .and_then(Value::as_str)
            .or_else(|| {
                item.get("image_samples")
                    .and_then(Value::as_array)
                    .and_then(|s| s.first())
                    .and_then(|m| m.get("url"))
                    .and_then(Value::as_str)
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|u| {
                if u.starts_with("//") {
                    format!("https:{u}")
                } else {
                    u.to_string()
                }
            });

        let mut release_date = None;
        for key in ["regist_date", "release_date", "update_date"] {
            if let Some(raw) = item.get(key).and_then(Value::as_str) {
                let norm = normalize_release_date(raw);
                if !norm.is_empty() {
                    release_date = Some(norm);
                    break;
                }
            }
        }

        if title.is_some() || !tags.is_empty() || cover_url.is_some() || release_date.is_some() {
            return Some(StoreBundle {
                title,
                tags,
                cover_url,
                release_date,
                primary_source: "DLsite",
                title_from_chinese_store: false,
            });
        }
    }
    None
}

fn fetch_072_bundle(
    _agent: &ureq::Agent,
    ra_up: &str,
    cancel: Option<&AtomicBool>,
) -> Option<StoreBundle> {
    let url = format!("https://api.072project.com/shop/product/{ra_up}");
    let referer = format!("https://072project.com/r18/tw/shop/{ra_up}");
    let resp = call_with_retry_agent("072project", cancel, |agent| {
        agent
            .get(&url)
            .set("User-Agent", BROWSER_UA)
            .set("Origin", "https://072project.com")
            .set("Referer", &referer)
            .set("Accept", "application/json, text/plain, */*")
            .set("Accept-Language", "zh-TW,zh;q=0.9")
    })
    .ok()?;
    let text = resp.into_string().ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;

    let loc = val.get("locale");
    let title = loc
        .and_then(|l| l.get("locale_title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let locale_map = get_072_tw_locale();
    let mut tags = Vec::new();
    if let Some(arr) = val.get("tags").and_then(Value::as_array) {
        for item in arr {
            let tkey = item
                .get("name_tkey")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if tkey.is_empty() {
                continue;
            }
            let translated = locale_map.get(tkey).cloned().unwrap_or_else(|| {
                tkey.trim_start_matches("T_")
                    .trim_start_matches("T＿")
                    .trim()
                    .to_string()
            });
            if !translated.is_empty() {
                tags.push(translated);
            }
        }
    }
    let tags = normalize_tags(tags);

    let cover_url = loc
        .and_then(|l| {
            l.get("main_img")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    l.get("cover_img")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                })
                .or_else(|| {
                    l.get("screenshot_imgs")
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.first())
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                })
        })
        .map(|s| s.trim().to_string());

    let mut release_date = None;
    for key in ["published_at", "release_date", "created_at"] {
        if let Some(raw) = val.get(key).and_then(Value::as_str) {
            let norm = normalize_release_date(raw);
            if !norm.is_empty() {
                release_date = Some(norm);
                break;
            }
        }
    }

    if title.is_some() || !tags.is_empty() || cover_url.is_some() || release_date.is_some() {
        let has_title = title.is_some();
        Some(StoreBundle {
            title,
            tags,
            cover_url,
            release_date,
            primary_source: "072Project",
            title_from_chinese_store: has_title,
        })
    } else {
        None
    }
}

fn normalize_cover_url(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.starts_with("http://") || t.starts_with("https://") {
        Some(t.to_string())
    } else if t.starts_with("//") {
        Some(format!("https:{t}"))
    } else {
        None
    }
}

fn extract_steam_cover_url(data: &Value) -> Option<String> {
    for key in ["header_image", "capsule_imagev5", "capsule_image"] {
        if let Some(u) = data
            .get(key)
            .and_then(Value::as_str)
            .and_then(normalize_cover_url)
        {
            return Some(u);
        }
    }
    data.get("screenshots")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|s| s.get("path_thumbnail").or_else(|| s.get("path_full")))
        .and_then(Value::as_str)
        .and_then(normalize_cover_url)
}

fn fetch_steam_bundle_opts(
    agent: &ureq::Agent,
    appid: &str,
    include_tags: bool,
    cancel: Option<&AtomicBool>,
) -> Option<StoreBundle> {
    let mut title = None;
    let mut release_date = None;
    let mut cover_url = None;
    let mut fallback_genres = Vec::new();

    // Single appdetails request for title, release date, cover URL, and fallback genres
    let api_url =
        format!("https://store.steampowered.com/api/appdetails?appids={appid}&l=tchinese");
    let mut aborted = false;
    match call_with_retry_agent("steam", cancel, |ag| {
        ag.get(&api_url)
            .set("User-Agent", BROWSER_UA)
            .set("Cookie", STEAM_COOKIE)
            .set("Accept-Language", "zh-TW,zh;q=0.9")
    }) {
        Ok(resp) => {
            if let Ok(text) = resp.into_string() {
                if let Ok(val) = serde_json::from_str::<Value>(&text) {
                    if let Some(data) = val.get(appid).and_then(|x| x.get("data")) {
                        title = data
                            .get("name")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned);
                        release_date = data
                            .get("release_date")
                            .and_then(|r| r.get("date"))
                            .and_then(Value::as_str)
                            .map(normalize_release_date)
                            .filter(|s| !s.is_empty());
                        cover_url = extract_steam_cover_url(data);
                        if let Some(genres) = data.get("genres").and_then(Value::as_array) {
                            for g in genres {
                                if let Some(desc) = g.get("description").and_then(Value::as_str) {
                                    let clean = desc.trim();
                                    if !clean.is_empty() {
                                        fallback_genres.push(clean.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Err(HttpCallErr::RateLimited | HttpCallErr::Cancelled) => {
            aborted = true;
        }
        Err(_) => {}
    }

    if aborted {
        return None;
    }

    let tags = if include_tags && !cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        let t = fetch_steam_user_tags(agent, appid, cancel);
        if t.is_empty() {
            normalize_tags(fallback_genres)
        } else {
            t
        }
    } else {
        Vec::new()
    };

    if title.is_some() || !tags.is_empty() || release_date.is_some() || cover_url.is_some() {
        let has_title = title.is_some();
        Some(StoreBundle {
            title,
            tags,
            cover_url,
            release_date,
            primary_source: "Steam",
            title_from_chinese_store: has_title,
        })
    } else {
        None
    }
}

fn fetch_steam_user_tags(
    _agent: &ureq::Agent,
    appid: &str,
    cancel: Option<&AtomicBool>,
) -> Vec<String> {
    static RE_APP_TAG: OnceLock<Regex> = OnceLock::new();
    let re = RE_APP_TAG.get_or_init(|| {
        Regex::new(r#"(?s)class="app_tag"[^>]*>([^<]+)</a>"#).expect("valid Steam app_tag regex")
    });
    let page_url = format!("https://store.steampowered.com/app/{appid}/?l=tchinese");
    let mut tags = Vec::new();
    if let Ok(resp) = call_with_retry_agent("steam", cancel, |ag| {
        ag.get(&page_url)
            .set("User-Agent", BROWSER_UA)
            .set("Cookie", STEAM_COOKIE)
            .set("Accept-Language", "zh-TW,zh;q=0.9")
    }) {
        if let Ok(html) = resp.into_string() {
            for cap in re.captures_iter(&html).take(12) {
                let t = html_unescape_basic(cap[1].trim());
                if !t.is_empty() && t != "+" {
                    tags.push(t);
                }
            }
        }
    }
    normalize_tags(tags)
}

fn fetch_bundle_by_single_code_opts(
    code: &str,
    include_tags: bool,
    cancel: Option<&AtomicBool>,
) -> CheatResult<StoreBundle> {
    let extracted = extract_any_store_code(code);
    let code_up = if !extracted.is_empty() {
        extracted
    } else {
        code.trim().to_ascii_uppercase()
    };
    if code_up.is_empty() {
        return Err(CheatError::Other(
            "請先輸入 RJ / VJ / RA / Steam ID 或貼上商店網址".to_string(),
        ));
    }
    let agent = shared_http_agent()?;
    if code_up.starts_with("RJ")
        || code_up.starts_with("VJ")
        || code_up.starts_with("BJ")
        || code_up.starts_with("RE")
    {
        return fetch_dlsite_bundle(agent, &code_up, cancel).ok_or_else(|| {
            CheatError::Network(format!(
                "無法從 DLsite 取得 {code_up} 的資料（請確認編號正確或已開啟日本 VPN）"
            ))
        });
    }
    if code_up.starts_with("RA") {
        return fetch_072_bundle(agent, &code_up, cancel)
            .ok_or_else(|| CheatError::Network(format!("072Project 無法取得 {code_up} 的資料")));
    }
    let steam_id = normalize_steam_id(&code_up);
    if !steam_id.is_empty() {
        return fetch_steam_bundle_opts(agent, &steam_id, include_tags, cancel).ok_or_else(|| {
            CheatError::Network(format!(
                "無法從 Steam 取得 AppID {steam_id} 的資料（可能已鎖區或編號不存在）"
            ))
        });
    }
    Err(CheatError::Other(format!(
        "不支援的編號格式：{code_up}（支援 RJ / VJ / BJ / RA 或 Steam AppID）"
    )))
}

fn fetch_bundle_by_single_code(code: &str) -> CheatResult<StoreBundle> {
    fetch_bundle_by_single_code_opts(code, true, None)
}

impl StoreBundle {
    fn merge_missing(&mut self, other: StoreBundle) {
        if self.primary_source.is_empty() {
            self.primary_source = other.primary_source;
        }
        if self.title.is_none() {
            self.title = other.title;
            self.title_from_chinese_store = other.title_from_chinese_store;
        }
        if self.tags.is_empty() {
            self.tags = other.tags;
        }
        if self.cover_url.is_none() {
            self.cover_url = other.cover_url;
        }
        if self.release_date.is_none() {
            self.release_date = other.release_date;
        }
    }

    /// Merges a Chinese-store bundle (072Project / Steam) into `self` for one-click fetch:
    /// - Tags are NEVER taken from 072Project/Steam (DLsite-only tags rule).
    /// - Title overrides DLsite's title if `self` does not already have a Chinese-store title.
    /// - Cover & release date only fill in missing fields (preserving DLsite priority).
    fn merge_chinese_store_one_click(&mut self, mut other: StoreBundle) {
        other.tags.clear();
        let has_useful =
            other.title.is_some() || other.cover_url.is_some() || other.release_date.is_some();
        if !has_useful {
            return;
        }
        if self.primary_source.is_empty() {
            self.primary_source = other.primary_source;
        }
        if let Some(cn_title) = other.title.take() {
            if !self.title_from_chinese_store {
                self.title = Some(cn_title);
                self.title_from_chinese_store = true;
            }
        }
        if self.cover_url.is_none() {
            self.cover_url = other.cover_url;
        }
        if self.release_date.is_none() {
            self.release_date = other.release_date;
        }
    }

    fn has_any_field(&self) -> bool {
        self.title.is_some()
            || !self.tags.is_empty()
            || self.cover_url.is_some()
            || self.release_date.is_some()
    }

    fn needs_chinese_store(&self, prefer_cn_title: bool) -> bool {
        (prefer_cn_title && !self.title_from_chinese_store)
            || self.title.is_none()
            || self.cover_url.is_none()
            || self.release_date.is_none()
    }
}

/// One-click fetch title, tags, cover URL, and release date.
/// Rules:
/// - **Tags**: DLsite (`RJ`/`VJ`/`BJ`/`RE`) ONLY (072Project / Steam tags are not fetched).
/// - **Title**: If `RA` (072Project) or `Steam` AppID is present, prioritize Chinese store title (`072 > Steam > DLsite`).
/// - **Cover & Release Date**: `DLsite > 072Project > Steam`.
pub fn fetch_all_store_info_opts(
    rj: &str,
    ra: &str,
    steam_id: &str,
    include_tags: bool,
    cancel: Option<&AtomicBool>,
) -> CheatResult<StoreBundle> {
    let clean_rj = normalize_rj_code(rj);
    let clean_ra = normalize_ra_code(ra);
    let clean_steam = normalize_steam_id(steam_id);
    if clean_rj.is_empty() && clean_ra.is_empty() && clean_steam.is_empty() {
        return Err(CheatError::Other(
            "請先填寫 RJ / RA / Steam 編號（或直接貼上商店網址）".to_string(),
        ));
    }

    let agent = shared_http_agent()?;
    let mut merged = StoreBundle::default();
    let prefer_cn_title = !clean_ra.is_empty() || !clean_steam.is_empty();

    if !clean_rj.is_empty() && !cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        if let Some(mut b) = fetch_dlsite_bundle(agent, &clean_rj, cancel) {
            if !include_tags {
                b.tags.clear();
            }
            merged.merge_missing(b);
        }
    }
    if merged.needs_chinese_store(prefer_cn_title)
        && !clean_ra.is_empty()
        && !cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    {
        if let Some(b) = fetch_072_bundle(agent, &clean_ra, cancel) {
            merged.merge_chinese_store_one_click(b);
        }
    }
    if merged.needs_chinese_store(prefer_cn_title)
        && !clean_steam.is_empty()
        && !cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    {
        // One-click tag fetch is DLsite-only; skip Steam tag scraping HTTP call
        if let Some(b) = fetch_steam_bundle_opts(agent, &clean_steam, false, cancel) {
            merged.merge_chinese_store_one_click(b);
        }
    }

    if merged.primary_source.is_empty() || !merged.has_any_field() {
        return Err(CheatError::Network(
            "無法從商店抓回資料（請確認編號正確或網路／VPN 連線正常）".to_string(),
        ));
    }
    Ok(merged)
}

/// Format detail view title as: `命名 [資料夾名][RJ編號][RA編號][Steam:AppID]`
pub fn format_detail_title(folder_name: &str, meta_cache: &MetadataMap) -> String {
    let (display_name, rj_code, ra_code) = get_game_full_info(folder_name, meta_cache);
    let steam_id = get_game_steam_id(folder_name, meta_cache);
    let mut out = format!("{display_name} [{folder_name}]");
    if !rj_code.is_empty() {
        out.push_str(&format!("[{rj_code}]"));
    }
    if !ra_code.is_empty() {
        out.push_str(&format!("[{ra_code}]"));
    }
    if !steam_id.is_empty() {
        out.push_str(&format!("[Steam:{steam_id}]"));
    }
    out
}

pub fn get_game_source_explicit(folder_name: &str, meta_cache: &MetadataMap) -> String {
    meta_cache
        .get(folder_name)
        .map(|e| e.source.trim().to_string())
        .unwrap_or_default()
}

/// Resolve a game's platform source: `"DLsite"`, `"Steam"`, `"072"`, or `"其他"`.
/// Explicit `entry.source` always takes priority. Never guesses Steam from game titles or tags.
pub fn infer_game_source(folder_name: &str, meta_cache: &MetadataMap) -> &'static str {
    if let Some(entry) = meta_cache.get(folder_name) {
        match entry.source.trim() {
            "DLsite" => return "DLsite",
            "Steam" => return "Steam",
            "072" => return "072",
            "其他" => return "其他",
            _ => {}
        }
    }
    let (_, rj, ra) = get_game_full_info(folder_name, meta_cache);
    let steam_id = get_game_steam_id(folder_name, meta_cache);
    let low = folder_name.to_ascii_lowercase();
    if !steam_id.is_empty() {
        return "Steam";
    }
    if !ra.is_empty() || low.contains("072") {
        return "072";
    }
    if !rj.is_empty() || low.contains("dlsite") {
        return "DLsite";
    }
    "其他"
}

pub fn url_encode_query_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push('+'),
            _ => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

/// Resolve store page URL(s) for a game as `(label, url)` pairs (DLsite / 072Project / Steam).
pub fn get_game_store_urls(folder_name: &str, meta_cache: &MetadataMap) -> Vec<(String, String)> {
    let (dn, rj, ra) = get_game_full_info(folder_name, meta_cache);
    let steam_id = get_game_steam_id(folder_name, meta_cache);
    let mut urls = Vec::new();

    if !rj.is_empty() {
        let site = if rj.starts_with("VJ") {
            "pro"
        } else if rj.starts_with("BJ") {
            "books"
        } else {
            "maniax"
        };
        urls.push((
            format!("DLsite ({rj})"),
            format!("https://www.dlsite.com/{site}/work/=/product_id/{rj}.html"),
        ));
    }

    if !ra.is_empty() {
        urls.push((
            format!("072Project ({ra})"),
            format!("https://072project.com/r18/tw/shop/{ra}"),
        ));
    }

    if !steam_id.is_empty() {
        urls.push((
            format!("Steam ({steam_id})"),
            format!("https://store.steampowered.com/app/{steam_id}"),
        ));
    } else if urls.is_empty() && infer_game_source(folder_name, meta_cache) == "Steam" {
        let q = url_encode_query_component(&dn);
        urls.push((
            "Steam 搜尋".to_string(),
            format!("https://store.steampowered.com/search/?term={q}"),
        ));
    }

    urls
}

pub fn set_game_exe_path_in_memory(entry_meta: &mut GameMeta, game_folder: &Path, exe_path: &Path) {
    let stored = match exe_path.strip_prefix(game_folder) {
        Ok(rel) => rel.to_string_lossy().into_owned(),
        Err(_) => exe_path.to_string_lossy().into_owned(),
    };
    entry_meta.exe_path = stored;
}

pub fn set_game_exe_path(
    meta: &mut MetadataMap,
    meta_key: &str,
    game_folder: &Path,
    exe_path: &Path,
) -> CheatResult<()> {
    let entry = meta.entry(meta_key.to_string()).or_default();
    set_game_exe_path_in_memory(entry, game_folder, exe_path);
    save_metadata(meta)
}

fn resolve_exe_from_entry(entry: &GameMeta, game_folder: &Path) -> Option<PathBuf> {
    let raw = entry.exe_path.trim();
    if raw.is_empty() {
        return None;
    }
    let p = PathBuf::from(raw);
    let resolved = if p.is_absolute() {
        p
    } else {
        game_folder.join(p)
    };
    resolved.exists().then_some(resolved)
}

pub fn resolve_saved_exe_path(
    key_or_folder: &str,
    game_folder: &Path,
    meta: &MetadataMap,
) -> Option<PathBuf> {
    if let Some(entry) = meta.get(key_or_folder) {
        if let Some(found) = resolve_exe_from_entry(entry, game_folder) {
            return Some(found);
        }
    }
    let target_norm = normalize_path_key(game_folder);
    if target_norm.is_empty() {
        return None;
    }
    for entry in meta.values() {
        let inst = entry.install_path.trim();
        if inst.is_empty() {
            continue;
        }
        if normalize_path_key(Path::new(inst)) == target_norm {
            if let Some(found) = resolve_exe_from_entry(entry, game_folder) {
                return Some(found);
            }
        }
    }
    None
}

pub fn normalize_rating(raw: Option<u8>) -> Option<u8> {
    match raw {
        Some(0) | None => None,
        Some(v) => Some(v.clamp(1, 5)),
    }
}

#[allow(dead_code)]
pub fn normalize_collections(cols: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in cols {
        let c = raw.trim();
        if c.is_empty() {
            continue;
        }
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(c))
        {
            out.push(c.to_string());
        }
    }
    out
}

#[allow(dead_code)]
pub fn collect_all_collections(meta: &MetadataMap) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for entry in meta.values() {
        for c in &entry.collections {
            let clean = c.trim();
            if !clean.is_empty() {
                *counts.entry(clean.to_string()).or_insert(0) += 1;
            }
        }
    }
    let mut list: Vec<(String, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list
}

#[allow(dead_code)]
pub fn get_game_collections(key: &str, meta: &MetadataMap) -> Vec<String> {
    meta.get(key)
        .map(|e| e.collections.clone())
        .unwrap_or_default()
}

#[allow(dead_code)]
pub fn get_game_notes(key: &str, meta: &MetadataMap) -> String {
    meta.get(key).map(|e| e.notes.clone()).unwrap_or_default()
}

#[allow(dead_code)]
pub fn get_game_rating(key: &str, meta: &MetadataMap) -> Option<u8> {
    meta.get(key).and_then(|e| normalize_rating(e.rating))
}

pub fn normalize_path_key(path: &Path) -> String {
    let raw = path.as_os_str().to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut s = resolved.to_string_lossy().replace('/', "\\");
    if let Some(unc) = s.strip_prefix("\\\\?\\UNC\\") {
        s = format!("\\\\{unc}");
    } else if let Some(rest) = s.strip_prefix("\\\\?\\") {
        s = rest.to_string();
    }

    // Lexical resolution of `.` and `..` components while preserving Windows drive/UNC prefix
    let mut prefix = String::new();
    let mut rest_str = s.as_str();
    if let Some(unc_rest) = rest_str.strip_prefix("\\\\") {
        prefix.push_str("\\\\");
        rest_str = unc_rest;
    } else {
        let bytes = rest_str.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            prefix.push_str(&rest_str[..2]);
            rest_str = &rest_str[2..];
            if rest_str.starts_with('\\') {
                prefix.push('\\');
                rest_str = &rest_str[1..];
            }
        } else if rest_str.starts_with('\\') {
            prefix.push('\\');
            rest_str = &rest_str[1..];
        }
    }

    let mut stack: Vec<&str> = Vec::new();
    for seg in rest_str.split('\\') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            _ => stack.push(seg),
        }
    }

    let mut out = prefix;
    for (i, seg) in stack.iter().enumerate() {
        if i > 0 && !out.ends_with('\\') {
            out.push('\\');
        }
        out.push_str(seg);
    }
    if out.ends_with('\\') && out.len() > 3 {
        while out.ends_with('\\') && out.len() > 3 {
            out.pop();
        }
    }
    out.to_ascii_lowercase()
}

fn re_bracket_version() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)[\(\[【（]\s*v(?:er\.?)?\s*[\d\.a-z_]+\s*[\)\]】）]")
            .expect("valid bracket version regex")
    })
}

fn re_trailing_version() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[\s_])v\d+(?:\.\d+)*[a-z]*$").expect("valid trailing version regex")
    })
}

pub fn normalize_title_key(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        return String::new();
    }
    loop {
        let low = s.to_ascii_lowercase();
        let mut stripped = None;
        for suf in ["_tc_ch", "_data_ch", "_ch", "_xh"] {
            if low.ends_with(suf) {
                stripped = Some(s[..s.len() - suf.len()].trim().to_string());
                break;
            }
        }
        if let Some(next) = stripped {
            s = next;
        } else {
            break;
        }
    }
    s = re_bracket_version().replace_all(&s, " ").into_owned();
    s = re_trailing_version().replace_all(&s, "").into_owned();
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[allow(dead_code)]
pub fn materialize_meta_fields(
    entry_meta: &mut GameMeta,
    display_name: &str,
    rj: &str,
    ra: &str,
    steam_id: &str,
    source: &str,
    release_date: &str,
) {
    if entry_meta.display_name.trim().is_empty() {
        let dn = display_name.trim();
        if !dn.is_empty() {
            entry_meta.display_name = dn.to_string();
        }
    }
    if entry_meta.rj.trim().is_empty() {
        let norm_rj = normalize_rj_code(rj);
        if !norm_rj.is_empty() {
            entry_meta.rj = norm_rj;
        }
    }
    if entry_meta.ra.trim().is_empty() {
        let norm_ra = normalize_ra_code(ra);
        if !norm_ra.is_empty() {
            entry_meta.ra = norm_ra;
        }
    }
    if entry_meta.steam_id.trim().is_empty() {
        let norm_st = normalize_steam_id(steam_id);
        if !norm_st.is_empty() {
            entry_meta.steam_id = norm_st;
        }
    }
    if entry_meta.source.trim().is_empty() {
        let src = source.trim();
        if !src.is_empty() && src != "其他" {
            entry_meta.source = src.to_string();
        }
    }
    if entry_meta.release_date.trim().is_empty() {
        let rd = normalize_release_date(release_date);
        if !rd.is_empty() {
            entry_meta.release_date = rd;
        }
    }
}

#[allow(dead_code)]
pub fn resolve_saved_install_path(key: &str, meta: &MetadataMap) -> Option<PathBuf> {
    let raw = meta.get(key)?.install_path.trim();
    if raw.is_empty() {
        return None;
    }
    let p = PathBuf::from(raw);
    p.is_dir().then_some(p)
}

#[allow(dead_code)]
pub fn collect_bound_install_paths(meta: &MetadataMap) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in meta.values() {
        let raw = entry.install_path.trim();
        if raw.is_empty() {
            continue;
        }
        let p = PathBuf::from(raw);
        if p.is_dir() {
            out.push(p);
        }
    }
    out
}

pub fn apply_install_binding_fields(
    entry_meta: &mut GameMeta,
    install_folder: &Path,
    exe_path: Option<&Path>,
) {
    entry_meta.install_path = install_folder.to_string_lossy().into_owned();
    if let Some(exe) = exe_path {
        set_game_exe_path_in_memory(entry_meta, install_folder, exe);
    }
}

pub fn clear_install_binding_fields(entry_meta: &mut GameMeta) {
    entry_meta.install_path.clear();
    entry_meta.exe_path.clear();
}

#[allow(dead_code)]
pub fn set_game_install_binding(
    meta: &mut MetadataMap,
    meta_key: &str,
    install_folder: &Path,
    exe_path: Option<&Path>,
) -> CheatResult<()> {
    let entry = meta.entry(meta_key.to_string()).or_default();
    apply_install_binding_fields(entry, install_folder, exe_path);
    save_metadata(meta)
}

#[allow(dead_code)]
pub fn clear_game_install_binding(meta: &mut MetadataMap, meta_key: &str) -> CheatResult<()> {
    if let Some(entry) = meta.get_mut(meta_key) {
        clear_install_binding_fields(entry);
    }
    save_metadata(meta)
}

pub fn get_game_tags_slice<'a>(folder_name: &str, meta_cache: &'a MetadataMap) -> &'a [String] {
    meta_cache
        .get(folder_name)
        .map(|e| e.tags.as_slice())
        .unwrap_or(&[])
}

pub fn get_game_tags(folder_name: &str, meta_cache: &MetadataMap) -> Vec<String> {
    get_game_tags_slice(folder_name, meta_cache).to_vec()
}

pub fn normalize_tags(tags: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in tags {
        let t = raw.trim().trim_start_matches('#').trim();
        if t.is_empty() {
            continue;
        }
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(t))
        {
            out.push(t.to_string());
        }
    }
    out
}

pub fn set_game_tags(
    meta: &mut MetadataMap,
    folder_name: &str,
    tags: Vec<String>,
) -> CheatResult<()> {
    let clean = normalize_tags(tags);
    let entry = meta.entry(folder_name.to_string()).or_default();
    entry.tags = clean;
    save_metadata(meta)
}

pub fn collect_all_tags(meta: &MetadataMap) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for entry in meta.values() {
        for t in &entry.tags {
            let clean = t.trim();
            if !clean.is_empty() {
                *counts.entry(clean.to_string()).or_insert(0) += 1;
            }
        }
    }
    let mut list: Vec<(String, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list
}

const STEAM_COOKIE: &str =
    "birthtime=568022401; lastagecheckage=1-0-1988; wants_mature_content=1; Steam_Language=tchinese";

pub fn fetch_steam_title_release_by_id(steam_id: &str) -> Option<(Option<String>, Option<String>)> {
    let appid = normalize_steam_id(steam_id);
    if appid.is_empty() {
        return None;
    }
    let agent = shared_http_agent().ok()?;
    let b = fetch_steam_bundle_opts(agent, &appid, false, None)?;
    Some((b.title, b.release_date))
}

pub fn fetch_dlsite_title_release_by_rj(rj: &str) -> Option<(Option<String>, Option<String>)> {
    let rj_up = normalize_rj_code(rj);
    if rj_up.is_empty() {
        return None;
    }
    let agent = shared_http_agent().ok()?;
    let b = fetch_dlsite_bundle(agent, &rj_up, None)?;
    Some((b.title, b.release_date))
}

#[allow(dead_code)]
pub fn fetch_steam_title_by_id(steam_id: &str) -> Option<String> {
    fetch_steam_title_release_by_id(steam_id).and_then(|(t, _)| t)
}

#[allow(dead_code)]
pub fn fetch_dlsite_title_by_rj(rj: &str) -> Option<String> {
    fetch_dlsite_title_release_by_rj(rj).and_then(|(t, _)| t)
}

fn html_unescape_basic(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

fn flatten_json_strings(val: &Value, out: &mut HashMap<String, String>) {
    if let Some(obj) = val.as_object() {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                out.insert(k.clone(), s.to_string());
            } else {
                flatten_json_strings(v, out);
            }
        }
    }
}

type LocaleMapCache = OnceLock<Mutex<Option<Arc<HashMap<String, String>>>>>;

fn get_072_tw_locale() -> Arc<HashMap<String, String>> {
    static LOCALE_CACHE: LocaleMapCache = OnceLock::new();
    static FETCH_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    let cache_lock = LOCALE_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache_lock.lock() {
        if let Some(ref cached) = *guard {
            return Arc::clone(cached);
        }
    }

    let _fetch_guard = FETCH_LOCK.get_or_init(|| Mutex::new(())).lock();
    if let Ok(guard) = cache_lock.lock() {
        if let Some(ref cached) = *guard {
            return Arc::clone(cached);
        }
    }

    let mut map = HashMap::new();
    if let Ok(resp) = call_with_retry_agent("072project", None, |agent| {
        agent
            .get("https://storage.072project.com/locale/tw.json")
            .set("User-Agent", BROWSER_UA)
            .set("Origin", "https://072project.com")
            .set("Referer", "https://072project.com/")
    }) {
        if let Ok(text) = resp.into_string() {
            if let Ok(val) = serde_json::from_str::<Value>(&text) {
                flatten_json_strings(&val, &mut map);
            }
        }
    }
    let arc_map = Arc::new(map);
    if !arc_map.is_empty() {
        if let Ok(mut guard) = cache_lock.lock() {
            *guard = Some(Arc::clone(&arc_map));
        }
    }
    arc_map
}

/// Fetch official Traditional Chinese tags from DLsite (`RJ...`), 072Project (`RA...`), or Steam (AppID / URL).
pub fn fetch_tags_by_code(code: &str) -> CheatResult<Vec<String>> {
    let bundle = fetch_bundle_by_single_code(code)?;
    if bundle.tags.is_empty() {
        return Err(CheatError::Network(format!(
            "{} 頁面查無標籤",
            bundle.primary_source
        )));
    }
    Ok(bundle.tags)
}

/// Fetch the first preview / main cover image URL from DLsite (`RJ`/`VJ`/`BJ`/`RE`), 072Project (`RA`), or Steam.
pub fn fetch_preview_image_url_by_code_opts(
    code: &str,
    cancel: Option<&AtomicBool>,
) -> CheatResult<String> {
    let bundle = fetch_bundle_by_single_code_opts(code, false, cancel)?;
    bundle
        .cover_url
        .ok_or_else(|| CheatError::Network(format!("{} 頁面查無預覽圖", bundle.primary_source)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_codes_from_store_urls() {
        assert_eq!(
            normalize_ra_code("https://072project.com/r18/tw/shop/RA25069898"),
            "RA25069898"
        );
        assert_eq!(
            normalize_rj_code("https://www.dlsite.com/maniax/work/=/product_id/RJ399541.html"),
            "RJ399541"
        );
        assert_eq!(
            normalize_steam_id(
                "https://store.steampowered.com/app/4150720/PUKEY_GODDESS_SHOT_TRICK/"
            ),
            "4150720"
        );
        assert_eq!(
            extract_any_store_code("https://072project.com/r18/tw/shop/RA25069898"),
            "RA25069898"
        );
        assert_eq!(
            extract_any_store_code("https://www.dlsite.com/maniax/work/=/product_id/RJ399541.html"),
            "RJ399541"
        );
        assert_eq!(
            extract_any_store_code(
                "https://store.steampowered.com/app/4150720/PUKEY_GODDESS_SHOT_TRICK/"
            ),
            "4150720"
        );
        assert_eq!(normalize_rj_code("[vj0123456] 測試遊戲"), "VJ0123456");
    }

    #[test]
    fn normalize_release_date_formats() {
        assert_eq!(normalize_release_date("2022-08-19 00:00:00"), "2022-08-19");
        assert_eq!(normalize_release_date("10/29/2026 10:00:00"), "2026-10-29");
        assert_eq!(normalize_release_date("2024 年 5 月 18 日"), "2024-05-18");
        assert_eq!(normalize_release_date("18 May, 2024"), "2024-05-18");
        assert_eq!(normalize_release_date("Dec 3, 2025"), "2025-12-03");
        assert_eq!(normalize_release_date("2024/5/8"), "2024-05-08");
        assert_eq!(normalize_release_date("9999-99-99"), "");
        assert_eq!(normalize_release_date("2024-02-31"), "");
        assert_eq!(normalize_release_date("2024-02-29"), "2024-02-29");
        assert_eq!(normalize_release_date("2023-02-29"), "");
    }

    #[test]
    fn url_encode_prevents_cmd_metacharacters() {
        let encoded = url_encode_query_component("A & B | calc.exe");
        assert!(!encoded.contains('&'));
        assert!(!encoded.contains('|'));
        assert_eq!(encoded, "A+%26+B+%7C+calc.exe");
    }

    #[test]
    fn auto_extract_codes_only_fills_empty_fields() {
        let mut meta = GameMeta::default();
        assert!(auto_extract_codes_from_folder_name(
            "[RJ399541] Some Game [RA25069898]_ch",
            &mut meta
        ));
        assert_eq!(meta.rj, "RJ399541");
        assert_eq!(meta.ra, "RA25069898");

        // Must never overwrite already-populated IDs
        let mut existing = GameMeta {
            rj: "VJ0123456".to_string(),
            ra: "RA999999".to_string(),
            ..Default::default()
        };
        assert!(!auto_extract_codes_from_folder_name(
            "[RJ399541] [RA25069898]",
            &mut existing
        ));
        assert_eq!(existing.rj, "VJ0123456");
        assert_eq!(existing.ra, "RA999999");

        // Arbitrary numbers in folder names must never guess steam_id
        let mut num_only = GameMeta::default();
        assert!(!auto_extract_codes_from_folder_name(
            "MyGame_2025_v123456",
            &mut num_only
        ));
        assert!(num_only.steam_id.is_empty());
    }

    #[test]
    fn one_click_merge_uses_dlsite_tags_only_and_chinese_title_priority() {
        let mut merged = StoreBundle::default();
        merged.merge_missing(StoreBundle {
            title: Some("日本語タイトル".to_string()),
            tags: vec!["RPG".to_string(), "純愛".to_string()],
            cover_url: Some("https://dlsite/cover.jpg".to_string()),
            release_date: Some("2025-01-01".to_string()),
            primary_source: "DLsite",
            title_from_chinese_store: false,
        });
        assert!(merged.needs_chinese_store(true));
        merged.merge_chinese_store_one_click(StoreBundle {
            title: Some("官方中文名稱".to_string()),
            tags: vec!["072TagShouldBeIgnored".to_string()],
            cover_url: Some("https://072/cover.jpg".to_string()),
            release_date: Some("2025-06-01".to_string()),
            primary_source: "072Project",
            title_from_chinese_store: true,
        });
        assert_eq!(merged.title.as_deref(), Some("官方中文名稱"));
        assert!(merged.title_from_chinese_store);
        assert_eq!(merged.tags, vec!["RPG".to_string(), "純愛".to_string()]);
        assert_eq!(
            merged.cover_url.as_deref(),
            Some("https://dlsite/cover.jpg")
        );
        assert_eq!(merged.release_date.as_deref(), Some("2025-01-01"));
        assert!(!merged.needs_chinese_store(true));
    }

    #[test]
    fn legacy_metadata_deserializes_and_new_fields_roundtrip() {
        let legacy_json = r#"{
          "072 Project_InminAPP_ch": {
            "display_name": "淫眠App",
            "rj": "RJ01276936",
            "ra": "RA25069898",
            "source": "072",
            "tags": ["催眠", "NTR"],
            "release_date": "2024-12-12"
          },
          "1room_v1.2.3a_ch": {
            "display_name": "1room",
            "rj": "RJ228027",
            "last_played_ts": 1700000000
          }
        }"#;
        let parsed: MetadataMap = serde_json::from_str(legacy_json).expect("legacy parse");
        assert_eq!(parsed.len(), 2);
        let inmin = &parsed["072 Project_InminAPP_ch"];
        assert!(inmin.collections.is_empty());
        assert!(inmin.notes.is_empty());
        assert_eq!(inmin.rating, None);
        assert!(inmin.install_path.is_empty());
        assert!(inmin.custom_cover.is_empty());

        // Roundtrip new fields via atomic temp file
        let dir = std::env::temp_dir().join(format!("hgame_meta_roundtrip_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("game_metadata.json");

        let mut map = MetadataMap::new();
        map.insert(
            "steam:3711590".to_string(),
            GameMeta {
                display_name: "45號電車".to_string(),
                steam_id: "3711590".to_string(),
                source: "Steam".to_string(),
                collections: normalize_collections(vec![
                    " 精選 ".to_string(),
                    "精選".to_string(),
                    "待補丁".to_string(),
                ]),
                notes: "第一行筆記\n第二行筆記".to_string(),
                rating: normalize_rating(Some(9)),
                install_path: r"D:\Games\Train45".to_string(),
                exe_path: "Game.exe".to_string(),
                custom_cover: "steam_3711590.webp".to_string(),
                ..Default::default()
            },
        );
        save_metadata_to(&map, &path).expect("save_metadata_to");
        let (reloaded, err) = load_metadata_checked_from(&path);
        assert!(err.is_none());
        let entry = &reloaded["steam:3711590"];
        assert_eq!(entry.collections, vec!["精選", "待補丁"]);
        assert_eq!(entry.notes, "第一行筆記\n第二行筆記");
        assert_eq!(entry.rating, Some(5));
        assert_eq!(entry.install_path, r"D:\Games\Train45");
        assert_eq!(entry.custom_cover, "steam_3711590.webp");
        assert_eq!(normalize_rating(Some(0)), None);
        assert_eq!(normalize_rating(None), None);
        assert_eq!(
            get_game_collections("steam:3711590", &reloaded),
            vec!["精選", "待補丁"]
        );
        assert_eq!(
            get_game_notes("steam:3711590", &reloaded),
            "第一行筆記\n第二行筆記"
        );
        assert_eq!(get_game_rating("steam:3711590", &reloaded), Some(5));
        assert_eq!(collect_all_collections(&reloaded).len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_metadata_triggers_backup_and_error() {
        let dir = std::env::temp_dir().join(format!("hgame_meta_corrupt_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("game_metadata.json");
        fs::write(&path, b"{ not valid json").unwrap();

        let (map, err) = load_metadata_checked_from(&path);
        assert!(map.is_empty());
        assert!(err.is_some());
        let has_bak = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains(".corrupt."));
        assert!(has_bak);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_path_and_title_and_materialize_and_exe_fallback() {
        assert_eq!(
            normalize_path_key(Path::new("C:/Games/MyGame/")),
            r"c:\games\mygame"
        );
        assert_eq!(
            normalize_path_key(Path::new(r"C:\Games\Foo\..\MyGame\.")),
            r"c:\games\mygame"
        );
        assert_eq!(normalize_path_key(Path::new(r"C:\")), r"c:\");

        assert_eq!(
            normalize_title_key("1room_v1.2.3a_ch"),
            normalize_title_key("1room")
        );
        assert_eq!(
            normalize_title_key("Life with tribe (v 1.00)"),
            normalize_title_key("Life with tribe")
        );

        let mut meta = GameMeta {
            display_name: "使用者自訂標題".to_string(),
            ..Default::default()
        };
        materialize_meta_fields(
            &mut meta,
            "官方標題",
            "RJ01673537",
            "",
            "3571750",
            "Steam",
            "2025-05-01",
        );
        assert_eq!(meta.display_name, "使用者自訂標題");
        assert_eq!(meta.rj, "RJ01673537");
        assert_eq!(meta.steam_id, "3571750");
        assert_eq!(meta.source, "Steam");
        assert_eq!(meta.release_date, "2025-05-01");

        // resolve_saved_exe_path matches both meta_key and install_path
        let dir = std::env::temp_dir().join(format!("hgame_meta_exe_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let game_dir = dir.join("BoundFolder");
        fs::create_dir_all(&game_dir).unwrap();
        let exe = game_dir.join("Launch.exe");
        fs::write(&exe, b"MZ").unwrap();

        let mut map = MetadataMap::new();
        let entry = map.entry("steam:999999".to_string()).or_default();
        apply_install_binding_fields(entry, &game_dir, Some(&exe));
        assert_eq!(
            resolve_saved_exe_path("steam:999999", &game_dir, &map),
            Some(exe.clone())
        );
        assert_eq!(
            resolve_saved_exe_path("BoundFolder", &game_dir, &map),
            Some(exe)
        );
        clear_install_binding_fields(map.get_mut("steam:999999").unwrap());
        assert!(resolve_saved_exe_path("steam:999999", &game_dir, &map).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_steam_cover_prefers_hashed_header_image_and_normalizes_scheme() {
        let data = serde_json::json!({
            "header_image": "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/3711590/abc123/header_tchinese.jpg?t=1",
            "capsule_imagev5": "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/3711590/capsule.jpg"
        });
        assert_eq!(
            extract_steam_cover_url(&data).as_deref(),
            Some("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/3711590/abc123/header_tchinese.jpg?t=1")
        );
        let proto_rel = serde_json::json!({
            "capsule_image": "//shared.akamai.steamstatic.com/store_item_assets/steam/apps/12345/capsule.jpg"
        });
        assert_eq!(
            extract_steam_cover_url(&proto_rel).as_deref(),
            Some("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/12345/capsule.jpg")
        );
        let empty = serde_json::json!({});
        assert_eq!(extract_steam_cover_url(&empty), None);
    }

    #[test]
    fn metadata_undo_stack_push_undo_and_bounded_depth() {
        let mut stack = MetadataUndoStack::new(2);
        assert!(!stack.can_undo());
        assert!(stack.is_empty());
        assert_eq!(stack.undo(), None);

        let mut s1 = MetadataMap::new();
        s1.insert(
            "g1".to_string(),
            GameMeta {
                display_name: "First".to_string(),
                ..Default::default()
            },
        );
        let mut s2 = MetadataMap::new();
        s2.insert(
            "g2".to_string(),
            GameMeta {
                display_name: "Second".to_string(),
                ..Default::default()
            },
        );
        let mut s3 = MetadataMap::new();
        s3.insert(
            "g3".to_string(),
            GameMeta {
                display_name: "Third".to_string(),
                ..Default::default()
            },
        );

        stack.push("edit 1", s1);
        stack.push("edit 2", s2.clone());
        stack.push("edit 3", s3.clone()); // evicts "edit 1"
        assert!(stack.can_undo());
        assert_eq!(stack.len(), 2);
        assert_eq!(stack.peek_label(), Some("edit 3"));

        assert_eq!(stack.undo(), Some(("edit 3".to_string(), s3)));
        assert_eq!(stack.undo(), Some(("edit 2".to_string(), s2)));
        assert!(!stack.can_undo());
        assert_eq!(stack.undo(), None);
    }

    #[test]
    fn save_metadata_to_with_backup_snapshots_previous_version() {
        let dir =
            std::env::temp_dir().join(format!("hgame_meta_save_bak_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let meta_path = dir.join("game_metadata.json");
        let bak_dir = dir.join("_metadata");

        let mut v1 = MetadataMap::new();
        v1.insert(
            "g1".to_string(),
            GameMeta {
                display_name: "V1".to_string(),
                ..Default::default()
            },
        );
        save_metadata_to_with_backup(&v1, &meta_path, &bak_dir).unwrap();
        assert!(crate::backup::list_metadata_backups_in_dir(&bak_dir, &meta_path).is_empty());

        let mut v2 = v1.clone();
        v2.get_mut("g1").unwrap().display_name = "V2".to_string();
        save_metadata_to_with_backup(&v2, &meta_path, &bak_dir).unwrap();

        let snaps = crate::backup::list_metadata_backups_in_dir(&bak_dir, &meta_path);
        assert_eq!(snaps.len(), 1);
        let (bak_map, err) = load_metadata_checked_from(&snaps[0].path);
        assert!(err.is_none());
        assert_eq!(bak_map["g1"].display_name, "V1");

        crate::backup::restore_metadata_backup_to(&snaps[0].path, &meta_path).unwrap();
        let (restored, r_err) = load_metadata_checked_from(&meta_path);
        assert!(r_err.is_none());
        assert_eq!(restored["g1"].display_name, "V1");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_launch_args_handles_quotes_backslashes_and_empty() {
        assert!(parse_launch_args("").is_empty());
        assert!(parse_launch_args("   \t  ").is_empty());
        assert_eq!(
            parse_launch_args("--fullscreen --lang=ja"),
            vec!["--fullscreen", "--lang=ja"]
        );
        assert_eq!(
            parse_launch_args(r#"--save-dir "C:\My Games\Test" --debug"#),
            vec!["--save-dir", r"C:\My Games\Test", "--debug"]
        );
        assert_eq!(
            parse_launch_args(r#"--title "Say \"Hello\"""#),
            vec!["--title", r#"Say "Hello""#]
        );
        assert_eq!(
            parse_launch_args(r#""C:\Games\Dir\\" arg2"#),
            vec![r"C:\Games\Dir\", "arg2"]
        );
        assert_eq!(
            parse_launch_args(r#"foo"bar baz"qux"#),
            vec!["foobar bazqux"]
        );
        assert_eq!(parse_launch_args(r#""""#), vec![""]);
    }

    #[test]
    fn game_meta_launch_fields_backward_compat_and_roundtrip() {
        let legacy_json = r#"{
            "legacy_game": {
                "display_name": "Legacy",
                "rj": "RJ123456"
            }
        }"#;
        let parsed: MetadataMap = serde_json::from_str(legacy_json).expect("legacy parse");
        let entry = &parsed["legacy_game"];
        assert!(!entry.use_locale_emulator);
        assert!(entry.launch_args.is_empty());

        let serialized_legacy = serde_json::to_string(&parsed).expect("serialize legacy");
        assert!(!serialized_legacy.contains("use_locale_emulator"));
        assert!(!serialized_legacy.contains("launch_args"));

        let mut updated = parsed;
        let m = updated.get_mut("legacy_game").unwrap();
        m.use_locale_emulator = true;
        m.launch_args = r#"--windowed "C:\Path With Spaces\cfg.ini""#.to_string();

        let encoded = serde_json::to_string_pretty(&updated).expect("serialize updated");
        let decoded: MetadataMap = serde_json::from_str(&encoded).expect("deserialize updated");
        let d = &decoded["legacy_game"];
        assert!(d.use_locale_emulator);
        assert_eq!(d.launch_args, r#"--windowed "C:\Path With Spaces\cfg.ini""#);
    }
}
