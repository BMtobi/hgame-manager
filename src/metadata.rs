//! Game Display Name & RJ Code Metadata Manager (game_metadata.json).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::backup::app_root;
use crate::error::{CheatError, CheatResult};

const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub fn build_http_agent(timeout_secs: u64) -> CheatResult<ureq::Agent> {
    let tls = native_tls::TlsConnector::new()
        .map_err(|e| CheatError::Network(format!("初始化 TLS 失敗: {e}")))?;
    Ok(ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(timeout_secs))
        .tls_connector(Arc::new(tls))
        .build())
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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
}

pub type MetadataMap = BTreeMap<String, GameMeta>;

pub fn meta_file_path() -> PathBuf {
    app_root().join("game_metadata.json")
}

pub fn load_metadata() -> MetadataMap {
    let p = meta_file_path();
    if let Ok(txt) = fs::read_to_string(&p) {
        if let Ok(map) = serde_json::from_str::<MetadataMap>(&txt) {
            return map;
        }
    }
    BTreeMap::new()
}

pub fn save_metadata(meta: &MetadataMap) -> CheatResult<()> {
    let p = meta_file_path();
    let txt = serde_json::to_string_pretty(meta)?;
    fs::write(&p, txt.as_bytes())?;
    Ok(())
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
    let rj = normalize_rj_code(raw);
    if !rj.is_empty() {
        return rj;
    }
    let ra = normalize_ra_code(raw);
    if !ra.is_empty() {
        return ra;
    }
    normalize_steam_id(raw)
}

pub fn get_game_steam_id(folder_name: &str, meta_cache: &MetadataMap) -> String {
    meta_cache
        .get(folder_name)
        .map(|e| normalize_steam_id(&e.steam_id))
        .unwrap_or_default()
}

pub fn set_game_steam_id(
    meta: &mut MetadataMap,
    folder_name: &str,
    steam_id: &str,
) -> CheatResult<()> {
    let entry = meta.entry(folder_name.to_string()).or_default();
    entry.steam_id = normalize_steam_id(steam_id);
    save_metadata(meta)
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
        return s.to_string();
    }
    // 1. YYYY-MM-DD / YYYY/MM/DD / YYYY.MM.DD (DLsite "2022-08-19 00:00:00", ISO dates)
    if let Some(cap) = re_date_ymd().captures(s) {
        let y: u32 = cap[1].parse().unwrap_or(0);
        let m: u32 = cap[2].parse().unwrap_or(0);
        let d: u32 = cap[3].parse().unwrap_or(0);
        if (1980..=2100).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) {
            return format!("{y:04}-{m:02}-{d:02}");
        }
    }
    // 2. MM/DD/YYYY (072Project "10/29/2026 10:00:00")
    if let Some(cap) = re_date_mdy().captures(s) {
        let m: u32 = cap[1].parse().unwrap_or(0);
        let d: u32 = cap[2].parse().unwrap_or(0);
        let y: u32 = cap[3].parse().unwrap_or(0);
        if (1980..=2100).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) {
            return format!("{y:04}-{m:02}-{d:02}");
        }
    }
    // 3. CJK format "2024 年 5 月 18 日" (Steam tchinese)
    if let Some(cap) = re_date_cjk().captures(s) {
        let y: u32 = cap[1].parse().unwrap_or(0);
        let m: u32 = cap[2].parse().unwrap_or(0);
        let d: u32 = cap[3].parse().unwrap_or(0);
        if (1980..=2100).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) {
            return format!("{y:04}-{m:02}-{d:02}");
        }
    }
    // 4. English Steam "18 May, 2024" or "May 18, 2024"
    if let Some(cap) = re_date_dmy_en().captures(s) {
        let d: u32 = cap[1].parse().unwrap_or(0);
        let m = month_name_to_num(&cap[2]).unwrap_or(0);
        let y: u32 = cap[3].parse().unwrap_or(0);
        if (1980..=2100).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) {
            return format!("{y:04}-{m:02}-{d:02}");
        }
    }
    if let Some(cap) = re_date_mdy_en().captures(s) {
        let m = month_name_to_num(&cap[1]).unwrap_or(0);
        let d: u32 = cap[2].parse().unwrap_or(0);
        let y: u32 = cap[3].parse().unwrap_or(0);
        if (1980..=2100).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) {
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

pub fn set_game_release_date(
    meta: &mut MetadataMap,
    folder_name: &str,
    release_date: &str,
) -> CheatResult<()> {
    let entry = meta.entry(folder_name.to_string()).or_default();
    entry.release_date = normalize_release_date(release_date);
    save_metadata(meta)
}

/// Fetch release date (`YYYY-MM-DD`) from DLsite (`RJ`/`VJ`/`BJ`/`RE`), 072Project (`RA`), or Steam (AppID).
pub fn fetch_release_date_by_code(code: &str) -> Option<String> {
    let extracted = extract_any_store_code(code);
    let code_up = if !extracted.is_empty() {
        extracted
    } else {
        code.trim().to_ascii_uppercase()
    };
    if code_up.is_empty() {
        return None;
    }
    let agent = build_http_agent(10).ok()?;

    if code_up.starts_with("RJ")
        || code_up.starts_with("VJ")
        || code_up.starts_with("BJ")
        || code_up.starts_with("RE")
    {
        let sites: &[&str] = if code_up.starts_with("VJ") {
            &["pro", "maniax", "home"]
        } else if code_up.starts_with("BJ") {
            &["books", "maniax", "pro"]
        } else {
            &["maniax", "pro", "home"]
        };
        for site in sites {
            let url = format!(
                "https://www.dlsite.com/{site}/api/=/product.json?workno={code_up}&locale=zh_TW"
            );
            if let Ok(resp) = agent
                .get(&url)
                .set("User-Agent", BROWSER_UA)
                .set("Cookie", "adultchecked=1; locale=zh_TW")
                .set("Accept-Language", "zh-TW,zh;q=0.9")
                .call()
            {
                if let Ok(text) = resp.into_string() {
                    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&text) {
                        if let Some(item) = arr.first() {
                            for key in ["regist_date", "release_date", "update_date"] {
                                if let Some(raw) = item.get(key).and_then(Value::as_str) {
                                    let norm = normalize_release_date(raw);
                                    if !norm.is_empty() {
                                        return Some(norm);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        return None;
    }

    if code_up.starts_with("RA") {
        let url = format!("https://api.072project.com/shop/product/{code_up}");
        let referer = format!("https://072project.com/r18/tw/shop/{code_up}");
        let resp = agent
            .get(&url)
            .set("User-Agent", BROWSER_UA)
            .set("Origin", "https://072project.com")
            .set("Referer", &referer)
            .set("Accept", "application/json, text/plain, */*")
            .set("Accept-Language", "zh-TW,zh;q=0.9")
            .call()
            .ok()?;
        let text = resp.into_string().ok()?;
        let val: Value = serde_json::from_str(&text).ok()?;
        for key in ["published_at", "release_date", "created_at"] {
            if let Some(raw) = val.get(key).and_then(Value::as_str) {
                let norm = normalize_release_date(raw);
                if !norm.is_empty() {
                    return Some(norm);
                }
            }
        }
        return None;
    }

    let appid = normalize_steam_id(&code_up);
    if !appid.is_empty() {
        let url =
            format!("https://store.steampowered.com/api/appdetails?appids={appid}&l=tchinese");
        let resp = agent
            .get(&url)
            .set("User-Agent", BROWSER_UA)
            .set("Cookie", STEAM_COOKIE)
            .set("Accept-Language", "zh-TW,zh;q=0.9")
            .call()
            .ok()?;
        let text = resp.into_string().ok()?;
        let val: Value = serde_json::from_str(&text).ok()?;
        let raw = val
            .get(&appid)?
            .get("data")?
            .get("release_date")?
            .get("date")?
            .as_str()?;
        let norm = normalize_release_date(raw);
        if !norm.is_empty() {
            return Some(norm);
        }
    }
    None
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
}

fn fetch_dlsite_bundle(agent: &ureq::Agent, rj_up: &str) -> Option<StoreBundle> {
    let sites: &[&str] = if rj_up.starts_with("VJ") {
        &["pro", "maniax", "home"]
    } else if rj_up.starts_with("BJ") {
        &["books", "maniax", "pro"]
    } else {
        &["maniax", "pro", "home"]
    };
    for site in sites {
        let url =
            format!("https://www.dlsite.com/{site}/api/=/product.json?workno={rj_up}&locale=zh_TW");
        let Ok(resp) = agent
            .get(&url)
            .set("User-Agent", BROWSER_UA)
            .set("Cookie", "adultchecked=1; locale=zh_TW")
            .set("Accept-Language", "zh-TW,zh;q=0.9")
            .call()
        else {
            continue;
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
            });
        }
    }
    None
}

fn fetch_072_bundle(agent: &ureq::Agent, ra_up: &str) -> Option<StoreBundle> {
    let url = format!("https://api.072project.com/shop/product/{ra_up}");
    let referer = format!("https://072project.com/r18/tw/shop/{ra_up}");
    let resp = agent
        .get(&url)
        .set("User-Agent", BROWSER_UA)
        .set("Origin", "https://072project.com")
        .set("Referer", &referer)
        .set("Accept", "application/json, text/plain, */*")
        .set("Accept-Language", "zh-TW,zh;q=0.9")
        .call()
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
        Some(StoreBundle {
            title,
            tags,
            cover_url,
            release_date,
            primary_source: "072Project",
        })
    } else {
        None
    }
}

fn fetch_steam_bundle(appid: &str) -> Option<StoreBundle> {
    let title = fetch_steam_title_by_id(appid);
    let tags = fetch_steam_tags_by_id(appid).unwrap_or_default();
    let release_date = fetch_release_date_by_code(appid);
    let cover_url = Some(format!(
        "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{appid}/header.jpg"
    ));
    if title.is_some() || !tags.is_empty() || release_date.is_some() {
        Some(StoreBundle {
            title,
            tags,
            cover_url,
            release_date,
            primary_source: "Steam",
        })
    } else {
        None
    }
}

impl StoreBundle {
    fn merge_missing(&mut self, other: StoreBundle) {
        if self.primary_source.is_empty() {
            self.primary_source = other.primary_source;
        }
        if self.title.is_none() {
            self.title = other.title;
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

    fn is_complete(&self) -> bool {
        self.title.is_some()
            && !self.tags.is_empty()
            && self.cover_url.is_some()
            && self.release_date.is_some()
    }
}

/// One-click fetch title, tags, cover URL, and release date.
/// Priority: **DLsite (`RJ`/`VJ`/`BJ`/`RE`) > 072Project (`RA`) > Steam (`AppID`)**.
/// Missing fields fall back to secondary platforms without overwriting DLsite data.
pub fn fetch_all_store_info(rj: &str, ra: &str, steam_id: &str) -> CheatResult<StoreBundle> {
    let clean_rj = normalize_rj_code(rj);
    let clean_ra = normalize_ra_code(ra);
    let clean_steam = normalize_steam_id(steam_id);
    if clean_rj.is_empty() && clean_ra.is_empty() && clean_steam.is_empty() {
        return Err(CheatError::Other(
            "請先填寫 RJ / RA / Steam 編號（或直接貼上商店網址）".to_string(),
        ));
    }

    let agent = build_http_agent(12)?;
    let mut merged = StoreBundle::default();

    if !clean_rj.is_empty() {
        if let Some(b) = fetch_dlsite_bundle(&agent, &clean_rj) {
            merged.merge_missing(b);
        }
    }
    if !merged.is_complete() && !clean_ra.is_empty() {
        if let Some(b) = fetch_072_bundle(&agent, &clean_ra) {
            merged.merge_missing(b);
        }
    }
    if !merged.is_complete() && !clean_steam.is_empty() {
        if let Some(b) = fetch_steam_bundle(&clean_steam) {
            merged.merge_missing(b);
        }
    }

    if merged.primary_source.is_empty() {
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

pub fn set_game_metadata(
    meta: &mut MetadataMap,
    folder_name: &str,
    display_name: &str,
    rj_code: &str,
    ra_code: &str,
) -> CheatResult<()> {
    let entry = meta.entry(folder_name.to_string()).or_default();
    entry.display_name = display_name.trim().to_string();
    let clean_rj = normalize_rj_code(rj_code);
    entry.rj = if !clean_rj.is_empty() {
        clean_rj
    } else if rj_code.contains("://") {
        String::new()
    } else {
        rj_code.trim().to_ascii_uppercase()
    };
    let clean_ra = normalize_ra_code(ra_code);
    entry.ra = if !clean_ra.is_empty() {
        clean_ra
    } else if ra_code.contains("://") {
        String::new()
    } else {
        ra_code.trim().to_ascii_uppercase()
    };
    save_metadata(meta)
}

pub fn set_game_source(meta: &mut MetadataMap, folder_name: &str, source: &str) -> CheatResult<()> {
    let entry = meta.entry(folder_name.to_string()).or_default();
    let trimmed = source.trim();
    entry.source = if trimmed == "自動" {
        String::new()
    } else {
        trimmed.to_string()
    };
    save_metadata(meta)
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
        let q = dn.replace(' ', "+");
        urls.push((
            "Steam 搜尋".to_string(),
            format!("https://store.steampowered.com/search/?term={q}"),
        ));
    }

    urls
}

pub fn set_game_exe_path(
    meta: &mut MetadataMap,
    folder_name: &str,
    game_folder: &Path,
    exe_path: &Path,
) -> CheatResult<()> {
    let stored = match exe_path.strip_prefix(game_folder) {
        Ok(rel) => rel.to_string_lossy().into_owned(),
        Err(_) => exe_path.to_string_lossy().into_owned(),
    };
    let entry = meta.entry(folder_name.to_string()).or_default();
    entry.exe_path = stored;
    save_metadata(meta)
}

pub fn resolve_saved_exe_path(
    folder_name: &str,
    game_folder: &Path,
    meta: &MetadataMap,
) -> Option<PathBuf> {
    let raw = meta.get(folder_name)?.exe_path.trim();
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

pub fn fetch_steam_title_by_id(steam_id: &str) -> Option<String> {
    let appid = normalize_steam_id(steam_id);
    if appid.is_empty() {
        return None;
    }
    let agent = build_http_agent(12).ok()?;
    let url = format!("https://store.steampowered.com/api/appdetails?appids={appid}&l=tchinese");
    let resp = agent
        .get(&url)
        .set("User-Agent", BROWSER_UA)
        .set("Cookie", STEAM_COOKIE)
        .set("Accept-Language", "zh-TW,zh;q=0.9")
        .call()
        .ok()?;
    let text = resp.into_string().ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;
    let name = val.get(&appid)?.get("data")?.get("name")?.as_str()?.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// Fetch official Traditional Chinese tags from Steam store page (user tags + genres fallback).
pub fn fetch_steam_tags_by_id(steam_id: &str) -> CheatResult<Vec<String>> {
    let appid = normalize_steam_id(steam_id);
    if appid.is_empty() {
        return Err(CheatError::Other(
            "請輸入有效的 Steam AppID（純數字）或 Steam 商店網址".to_string(),
        ));
    }
    let agent = build_http_agent(12)?;
    let page_url = format!("https://store.steampowered.com/app/{appid}/?l=tchinese");
    let mut tags = Vec::new();
    if let Ok(resp) = agent
        .get(&page_url)
        .set("User-Agent", BROWSER_UA)
        .set("Cookie", STEAM_COOKIE)
        .set("Accept-Language", "zh-TW,zh;q=0.9")
        .call()
    {
        if let Ok(html) = resp.into_string() {
            if let Ok(re) = Regex::new(r#"(?s)class="app_tag"[^>]*>([^<]+)</a>"#) {
                for cap in re.captures_iter(&html).take(12) {
                    let t = html_unescape_basic(cap[1].trim());
                    if !t.is_empty() && t != "+" {
                        tags.push(t);
                    }
                }
            }
        }
    }

    if tags.is_empty() {
        let api_url =
            format!("https://store.steampowered.com/api/appdetails?appids={appid}&l=tchinese");
        if let Ok(resp) = agent
            .get(&api_url)
            .set("User-Agent", BROWSER_UA)
            .set("Cookie", STEAM_COOKIE)
            .call()
        {
            if let Ok(text) = resp.into_string() {
                if let Ok(val) = serde_json::from_str::<Value>(&text) {
                    if let Some(genres) = val
                        .get(&appid)
                        .and_then(|x| x.get("data"))
                        .and_then(|d| d.get("genres"))
                        .and_then(Value::as_array)
                    {
                        for g in genres {
                            if let Some(desc) = g.get("description").and_then(Value::as_str) {
                                let clean = desc.trim();
                                if !clean.is_empty() {
                                    tags.push(clean.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let clean = normalize_tags(tags);
    if !clean.is_empty() {
        return Ok(clean);
    }
    Err(CheatError::Network(format!(
        "無法從 Steam 取得 AppID {appid} 的標籤（可能已鎖區或編號不存在）"
    )))
}

pub fn fetch_dlsite_title_by_rj(rj: &str) -> Option<String> {
    let rj_up = normalize_rj_code(rj);
    if rj_up.is_empty() {
        return None;
    }
    let agent = build_http_agent(10).ok()?;
    let re_h1 = Regex::new(r#"(?s)<h1[^>]*id="work_name"[^>]*>(.*?)</h1>"#).ok()?;
    let re_tags = Regex::new(r"<[^>]+>").ok()?;

    let sites: &[&str] = if rj_up.starts_with("VJ") {
        &["pro", "maniax", "home"]
    } else if rj_up.starts_with("BJ") {
        &["books", "maniax", "pro"]
    } else {
        &["maniax", "pro", "home"]
    };

    for site in sites {
        let url = format!("https://www.dlsite.com/{site}/work/=/product_id/{rj_up}.html");
        let req = agent
            .get(&url)
            .set("User-Agent", BROWSER_UA)
            .set("Cookie", "adultchecked=1; locale=zh-tw");
        if let Ok(resp) = req.call() {
            if let Ok(html) = resp.into_string() {
                if let Some(cap) = re_h1.captures(&html) {
                    let raw = re_tags.replace_all(&cap[1], "");
                    let clean = html_unescape_basic(raw.trim());
                    if !clean.is_empty() {
                        return Some(clean);
                    }
                }
            }
        }
    }
    None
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

fn get_072_tw_locale() -> &'static HashMap<String, String> {
    static LOCALE_CACHE: OnceLock<HashMap<String, String>> = OnceLock::new();
    LOCALE_CACHE.get_or_init(|| {
        let mut map = HashMap::new();
        let Ok(agent) = build_http_agent(12) else {
            return map;
        };
        if let Ok(resp) = agent
            .get("https://storage.072project.com/locale/tw.json")
            .set("User-Agent", BROWSER_UA)
            .set("Origin", "https://072project.com")
            .set("Referer", "https://072project.com/")
            .call()
        {
            if let Ok(text) = resp.into_string() {
                if let Ok(val) = serde_json::from_str::<Value>(&text) {
                    flatten_json_strings(&val, &mut map);
                }
            }
        }
        map
    })
}

/// Fetch official Traditional Chinese tags from DLsite (`RJ...`), 072Project (`RA...`), or Steam (AppID / URL).
pub fn fetch_tags_by_code(code: &str) -> CheatResult<Vec<String>> {
    let extracted = extract_any_store_code(code);
    let code_up = if !extracted.is_empty() {
        extracted
    } else {
        code.trim().to_ascii_uppercase()
    };
    if code_up.is_empty() {
        return Err(CheatError::Other(
            "請先輸入 RJ / RA / Steam ID 或貼上商店網址".to_string(),
        ));
    }

    let agent = build_http_agent(12)?;

    if code_up.starts_with("RJ")
        || code_up.starts_with("VJ")
        || code_up.starts_with("BJ")
        || code_up.starts_with("RE")
    {
        let sites: &[&str] = if code_up.starts_with("VJ") {
            &["pro", "maniax", "home"]
        } else if code_up.starts_with("BJ") {
            &["books", "maniax", "pro"]
        } else {
            &["maniax", "pro", "home"]
        };
        for site in sites {
            let url = format!(
                "https://www.dlsite.com/{site}/api/=/product.json?workno={code_up}&locale=zh_TW"
            );
            let req = agent
                .get(&url)
                .set("User-Agent", BROWSER_UA)
                .set("Cookie", "adultchecked=1; locale=zh_TW")
                .set("Accept-Language", "zh-TW,zh;q=0.9");
            if let Ok(resp) = req.call() {
                if let Ok(text) = resp.into_string() {
                    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&text) {
                        if let Some(genres) = arr
                            .first()
                            .and_then(|item| item.get("genres"))
                            .and_then(Value::as_array)
                        {
                            let mut tags = Vec::new();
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
                            let clean = normalize_tags(tags);
                            if !clean.is_empty() {
                                return Ok(clean);
                            }
                        }
                    }
                }
            }
        }
        return Err(CheatError::Network(format!(
            "無法從 DLsite 抓回 {code_up} 的標籤（請確認編號正確或已開啟日本 VPN）"
        )));
    }

    if code_up.starts_with("RA") {
        let url = format!("https://api.072project.com/shop/product/{code_up}");
        let referer = format!("https://072project.com/r18/tw/shop/{code_up}");
        let resp = agent
            .get(&url)
            .set("User-Agent", BROWSER_UA)
            .set("Origin", "https://072project.com")
            .set("Referer", &referer)
            .set("Accept", "application/json, text/plain, */*")
            .set("Accept-Language", "zh-TW,zh;q=0.9")
            .call()
            .map_err(|e| CheatError::Network(format!("072Project 連線失敗 ({code_up}): {e}")))?;

        let text = resp
            .into_string()
            .map_err(|e| CheatError::Network(format!("讀取 072Project 回應失敗: {e}")))?;
        let val: Value = serde_json::from_str(&text)?;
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
        let clean = normalize_tags(tags);
        if !clean.is_empty() {
            return Ok(clean);
        }
        return Err(CheatError::Network(format!(
            "072Project {code_up} 頁面查無標籤"
        )));
    }

    let steam_id = normalize_steam_id(&code_up);
    if !steam_id.is_empty() {
        return fetch_steam_tags_by_id(&steam_id);
    }

    Err(CheatError::Other(format!(
        "不支援的編號格式：{code_up}（支援 RJ / VJ / BJ / RA 或 Steam AppID）"
    )))
}

/// Fetch the first preview / main cover image URL from DLsite (`RJ`/`VJ`/`BJ`/`RE`), 072Project (`RA`), or Steam.
pub fn fetch_preview_image_url_by_code(code: &str) -> CheatResult<String> {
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

    let agent = build_http_agent(12)?;

    if code_up.starts_with("RJ")
        || code_up.starts_with("VJ")
        || code_up.starts_with("BJ")
        || code_up.starts_with("RE")
    {
        let sites: &[&str] = if code_up.starts_with("VJ") {
            &["pro", "maniax", "home"]
        } else if code_up.starts_with("BJ") {
            &["books", "maniax", "pro"]
        } else {
            &["maniax", "pro", "home"]
        };
        for site in sites {
            let url = format!(
                "https://www.dlsite.com/{site}/api/=/product.json?workno={code_up}&locale=zh_TW"
            );
            let req = agent
                .get(&url)
                .set("User-Agent", BROWSER_UA)
                .set("Cookie", "adultchecked=1; locale=zh_TW")
                .set("Accept-Language", "zh-TW,zh;q=0.9");
            if let Ok(resp) = req.call() {
                if let Ok(text) = resp.into_string() {
                    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&text) {
                        if let Some(item) = arr.first() {
                            let img_url = item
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
                                .unwrap_or("")
                                .trim();
                            if !img_url.is_empty() {
                                return Ok(if img_url.starts_with("//") {
                                    format!("https:{img_url}")
                                } else {
                                    img_url.to_string()
                                });
                            }
                        }
                    }
                }
            }
        }
        return Err(CheatError::Network(format!(
            "無法從 DLsite 取得 {code_up} 的預覽圖（請確認編號正確或已開啟日本 VPN）"
        )));
    }

    if code_up.starts_with("RA") {
        let url = format!("https://api.072project.com/shop/product/{code_up}");
        let referer = format!("https://072project.com/r18/tw/shop/{code_up}");
        let resp = agent
            .get(&url)
            .set("User-Agent", BROWSER_UA)
            .set("Origin", "https://072project.com")
            .set("Referer", &referer)
            .set("Accept", "application/json, text/plain, */*")
            .set("Accept-Language", "zh-TW,zh;q=0.9")
            .call()
            .map_err(|e| CheatError::Network(format!("072Project 連線失敗 ({code_up}): {e}")))?;

        let text = resp
            .into_string()
            .map_err(|e| CheatError::Network(format!("讀取 072Project 回應失敗: {e}")))?;
        let val: Value = serde_json::from_str(&text)?;
        if let Some(loc) = val.get("locale") {
            let img_url = loc
                .get("main_img")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    loc.get("cover_img")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                })
                .or_else(|| {
                    loc.get("screenshot_imgs")
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.first())
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                })
                .unwrap_or("")
                .trim();
            if !img_url.is_empty() {
                return Ok(img_url.to_string());
            }
        }
        return Err(CheatError::Network(format!(
            "072Project {code_up} 頁面查無預覽圖"
        )));
    }

    let steam_id = normalize_steam_id(&code_up);
    if !steam_id.is_empty() {
        return Ok(format!(
            "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{steam_id}/header.jpg"
        ));
    }

    Err(CheatError::Other(format!(
        "不支援的編號格式：{code_up}（支援 RJ / VJ / BJ / RA 或 Steam AppID）"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_codes_from_store_urls() {
        assert_eq!(
            normalize_ra_code("https://072project.com/r18/tw/shop/RA12345678"),
            "RA12345678"
        );
        assert_eq!(
            normalize_rj_code("https://www.dlsite.com/maniax/work/=/product_id/RJ123456.html"),
            "RJ123456"
        );
        assert_eq!(
            normalize_steam_id("https://store.steampowered.com/app/123456/EXAMPLE_GAME/"),
            "123456"
        );
        assert_eq!(
            extract_any_store_code("https://072project.com/r18/tw/shop/RA12345678"),
            "RA12345678"
        );
        assert_eq!(
            extract_any_store_code("https://www.dlsite.com/maniax/work/=/product_id/RJ123456.html"),
            "RJ123456"
        );
        assert_eq!(
            extract_any_store_code("https://store.steampowered.com/app/123456/EXAMPLE_GAME/"),
            "123456"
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
    }
}
