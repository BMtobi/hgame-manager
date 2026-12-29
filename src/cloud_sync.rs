//! One-way Split-Authority bridge between local `Cheat` and the Cloud Space HGame library.
//!
//! - **Export** (`export_owned_catalog` / `export_owned_catalog_serialized`): deterministically
//!   writes `sync/cheat-owned-games.csv` (exact 8-column schema, no `tags` or local paths) and
//!   matching `sync/cheat-owned-games.md`. Writes atomically only when file contents actually change.
//! - **Overlay** (`CloudPatchIndex`): strictly in-memory read-only patch-status index loaded from
//!   Cloud CSV files (`steam-adult-patch-list.csv`, `steam-dlsite-crossref*.csv`) with Markdown
//!   fallback (`steam-adult-patch-list.md`, `steam-dlsite-crossref.md`). Never persists Cloud IDs
//!   back into `game_metadata.json` and never exposes raw internal codes (`A`/`B`/`C`/`D`/`E`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::backup::{app_root, atomic_write};
use crate::error::{CheatError, CheatResult};
use crate::metadata::{
    get_game_full_info, get_game_steam_id, infer_game_source, meta_file_path, normalize_ra_code,
    normalize_release_date, normalize_steam_id, MetadataMap,
};

pub const OWNED_CSV_FILE: &str = "cheat-owned-games.csv";
pub const OWNED_MD_FILE: &str = "cheat-owned-games.md";
pub const SYNC_STATUS_FILE: &str = "sync_status.json";
pub const OWNED_CSV_HEADER: &str =
    "canonical_id,dlsite_id,steam_appid,ra_id,title,store,release_date,dlsite_url";

/// Persistent summary written to `sync/sync_status.json` after each successful owned-catalog export.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncStatusSummary {
    #[serde(default)]
    pub last_export_ts: u64,
    #[serde(default)]
    pub exported_count: usize,
    #[serde(default)]
    pub dlsite_count: usize,
    #[serde(default)]
    pub steam_count: usize,
    #[serde(default)]
    pub ra_count: usize,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub csv_path: String,
}

/// Path to `<app_root>/sync/sync_status.json`.
pub fn sync_status_path() -> PathBuf {
    sync_dir().join(SYNC_STATUS_FILE)
}

/// Load a previously persisted [`SyncStatusSummary`] from an explicit file path.
pub fn load_sync_status_from(path: &Path) -> Option<SyncStatusSummary> {
    let txt = fs::read_to_string(path).ok()?;
    serde_json::from_str::<SyncStatusSummary>(&txt).ok()
}

/// Load the latest persisted [`SyncStatusSummary`] from `sync/sync_status.json`.
#[allow(dead_code)]
pub fn load_sync_status() -> Option<SyncStatusSummary> {
    load_sync_status_from(&sync_status_path())
}

fn save_sync_status_to(summary: &SyncStatusSummary, target_dir: &Path) -> CheatResult<()> {
    let path = target_dir.join(SYNC_STATUS_FILE);
    let txt = serde_json::to_string_pretty(summary)?;
    atomic_write(&path, txt.as_bytes())
}

/// Return `<app_root>/sync`, the shared exchange directory with Cloud Agent workflows.
pub fn sync_dir() -> PathBuf {
    app_root().join("sync")
}

fn export_mutex() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn re_dlsite_id() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[^A-Za-z0-9])((?:RJ|VJ|BJ|RE)\d{6,8})(?:[^A-Za-z0-9]|$)")
            .expect("valid DLsite ID regex")
    })
}

fn re_steam_link_id() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)store\.steampowered\.com/app/(\d+)").expect("valid Steam app URL regex")
    })
}

fn re_md_link_url() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\[[^\]]*\]\((https?://[^)\s]+)\)").expect("valid Markdown link regex")
    })
}

fn re_md_link_label() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\[([^\]]+)\]\((https?://[^)\s]+)\)").expect("valid Markdown label regex")
    })
}

fn re_bare_url() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"https?://[^\s\]>；;，,]+").expect("valid URL regex"))
}

/// Extract and uppercase a DLsite product ID (`RJ`/`VJ`/`BJ`/`RE` + 6-8 digits), preserving leading zeros.
pub fn normalize_dlsite_id(s: &str) -> String {
    re_dlsite_id()
        .captures(s)
        .map(|cap| cap[1].to_ascii_uppercase())
        .unwrap_or_default()
}

/// Build the canonical DLsite store URL from a normalized or raw DLsite ID.
/// `VJ*` -> `/pro/`, `BJ*` -> `/books/`, others (`RJ*`, `RE*`) -> `/maniax/`.
pub fn dlsite_url_from_id(id: &str) -> String {
    let norm = normalize_dlsite_id(id);
    if norm.is_empty() {
        return String::new();
    }
    let section = if norm.starts_with("VJ") {
        "pro"
    } else if norm.starts_with("BJ") {
        "books"
    } else {
        "maniax"
    };
    format!("https://www.dlsite.com/{section}/work/=/product_id/{norm}.html")
}

/// Validate an external `http://` or `https://` URL before passing to `ShellExecuteW`.
/// Rejects empty hosts, whitespace, quotes, backslashes, angle brackets, backticks, and control chars.
pub fn is_safe_http_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return false;
    }
    if trimmed.chars().any(|c| {
        c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '<' | '>' | '`')
    }) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if authority.starts_with('[') {
        authority
            .split(']')
            .next()
            .map(|s| s.trim_start_matches('['))
            .unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
}

/// Extract the lowercase host portion from a validated `http://` or `https://` URL.
pub fn url_host(raw: &str) -> Option<String> {
    if !is_safe_http_url(raw) {
        return None;
    }
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority
        .split('@')
        .next_back()
        .unwrap_or(authority)
        .split(':')
        .next()
        .unwrap_or("");
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

/// Deterministic 64-bit FNV-1a hash used for opaque `local:<hash>` canonical IDs so raw folder names
/// never leak into `cheat-owned-games.csv`.
fn opaque_local_id(folder: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in folder.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("local:{hash:016x}")
}

/// Pure-Rust RFC-4180 CSV parser. Strips a leading UTF-8 BOM and supports quoted fields,
/// escaped double quotes (`""`), CRLF, LF, and embedded newlines inside quotes.
pub fn parse_csv(input: &str) -> Vec<Vec<String>> {
    let src = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    if src.is_empty() {
        return Vec::new();
    }

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = src.chars().peekable();
    let mut in_quotes = false;
    let mut field_started = false;

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }

        match c {
            '"' if !field_started => {
                in_quotes = true;
                field_started = true;
            }
            ',' => {
                row.push(std::mem::take(&mut field));
                field_started = false;
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
                field_started = false;
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
                field_started = false;
            }
            _ => {
                field.push(c);
                field_started = true;
            }
        }
    }

    if field_started || !field.is_empty() || !row.is_empty() {
        row.push(field);
        if !(row.len() == 1 && row[0].is_empty()) {
            rows.push(row);
        }
    }
    rows
}

fn csv_escape_field(val: &str) -> String {
    if val.contains([',', '"', '\r', '\n']) {
        let mut out = String::with_capacity(val.len() + 2);
        out.push('"');
        for c in val.chars() {
            if c == '"' {
                out.push('"');
            }
            out.push(c);
        }
        out.push('"');
        out
    } else {
        val.to_string()
    }
}

fn write_if_changed(path: &Path, content: &[u8]) -> CheatResult<bool> {
    match fs::read(path) {
        Ok(existing) if existing == content => return Ok(false),
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    atomic_write(path, content)?;
    Ok(true)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OwnedExportRow {
    canonical_id: String,
    dlsite_id: String,
    steam_appid: String,
    ra_id: String,
    title: String,
    store: String,
    release_date: String,
    dlsite_url: String,
}

#[derive(Debug, Clone)]
pub struct ExportReport {
    pub exported_count: usize,
    pub dlsite_count: usize,
    pub steam_count: usize,
    pub ra_count: usize,
    pub csv_path: PathBuf,
    pub md_path: PathBuf,
    pub changed: bool,
    pub warnings: Vec<String>,
}

#[allow(dead_code)]
pub type OwnedExportResult = ExportReport;

fn sanitize_fallback_title(key: &str, dlsite_id: &str, steam_appid: &str, ra_id: &str) -> String {
    const KNOWN_FILE_EXTS: &[&str] = &[
        "exe", "bat", "cmd", "lnk", "json", "csv", "md", "webp", "png", "jpg", "jpeg", "zip",
        "rar", "7z", "txt", "html", "htm", "url",
    ];
    let mut s = key.trim();
    for prefix in ["dlsite:", "steam:", "072:", "catalog:"] {
        if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
            s = &s[prefix.len()..];
            break;
        }
    }
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        s = &s[2..];
    }

    let extracted = if s.contains('\\') || s.contains('/') {
        let last_seg = s
            .split(['\\', '/'])
            .rfind(|seg| !seg.trim().is_empty())
            .unwrap_or("")
            .trim();
        if last_seg.is_empty() {
            String::new()
        } else {
            let last_path = Path::new(last_seg);
            let has_known_file_ext = last_path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    KNOWN_FILE_EXTS
                        .iter()
                        .any(|known| ext.eq_ignore_ascii_case(known))
                });
            if has_known_file_ext {
                last_path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or(last_seg)
                    .trim()
                    .to_string()
            } else {
                last_seg.to_string()
            }
        }
    } else {
        s.trim().to_string()
    };

    let cleaned: String = extracted
        .chars()
        .filter(|c| !matches!(c, ':' | '\\' | '/'))
        .collect::<String>()
        .trim()
        .to_string();

    if !cleaned.is_empty() {
        return cleaned;
    }
    if !dlsite_id.is_empty() {
        return dlsite_id.to_string();
    }
    if !steam_appid.is_empty() {
        return steam_appid.to_string();
    }
    if !ra_id.is_empty() {
        return ra_id.to_string();
    }
    "未命名遊戲".to_string()
}

fn build_owned_rows(meta: &MetadataMap) -> (Vec<OwnedExportRow>, Vec<String>) {
    let mut rows = Vec::with_capacity(meta.len());
    let mut warnings = Vec::new();
    let mut ra_to_dlsite: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut dlsite_to_steam: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut steam_to_dlsite: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut canonical_counts: BTreeMap<String, usize> = BTreeMap::new();

    for (folder, entry) in meta {
        // Match Detail View authoritative lookup (`get_game_full_info`), never promoting raw folder guesses directly.
        let (_, meta_rj, meta_ra) = get_game_full_info(folder, meta);
        let dlsite_id = normalize_dlsite_id(&entry.rj)
            .into_option_nonempty()
            .or_else(|| normalize_dlsite_id(&meta_rj).into_option_nonempty())
            .unwrap_or_default();
        let steam_appid = normalize_steam_id(&entry.steam_id)
            .into_option_nonempty()
            .or_else(|| normalize_steam_id(&get_game_steam_id(folder, meta)).into_option_nonempty())
            .unwrap_or_default();
        let ra_id = normalize_ra_code(&entry.ra)
            .into_option_nonempty()
            .or_else(|| normalize_ra_code(&meta_ra).into_option_nonempty())
            .unwrap_or_default();

        if !ra_id.is_empty() && !dlsite_id.is_empty() {
            ra_to_dlsite
                .entry(ra_id.clone())
                .or_default()
                .insert(dlsite_id.clone());
        }
        if !dlsite_id.is_empty() && !steam_appid.is_empty() {
            dlsite_to_steam
                .entry(dlsite_id.clone())
                .or_default()
                .insert(steam_appid.clone());
            steam_to_dlsite
                .entry(steam_appid.clone())
                .or_default()
                .insert(dlsite_id.clone());
        }

        let canonical_id = if !dlsite_id.is_empty() {
            format!("dlsite:{dlsite_id}")
        } else if !steam_appid.is_empty() {
            format!("steam:{steam_appid}")
        } else if !ra_id.is_empty() {
            format!("072:{ra_id}")
        } else {
            opaque_local_id(folder)
        };
        *canonical_counts.entry(canonical_id.clone()).or_insert(0) += 1;

        let title = {
            let dn = entry.display_name.trim();
            if dn.is_empty() {
                sanitize_fallback_title(folder, &dlsite_id, &steam_appid, &ra_id)
            } else {
                dn.to_string()
            }
        };
        let store = infer_game_source(folder, meta).to_string();
        let release_date = normalize_release_date(&entry.release_date);
        let dlsite_url = dlsite_url_from_id(&dlsite_id);

        rows.push(OwnedExportRow {
            canonical_id,
            dlsite_id,
            steam_appid,
            ra_id,
            title,
            store,
            release_date,
            dlsite_url,
        });
    }

    rows.sort_by(|a, b| {
        (
            a.dlsite_id.as_str(),
            a.steam_appid.as_str(),
            a.ra_id.as_str(),
            a.title.as_str(),
            a.canonical_id.as_str(),
        )
            .cmp(&(
                b.dlsite_id.as_str(),
                b.steam_appid.as_str(),
                b.ra_id.as_str(),
                b.title.as_str(),
                b.canonical_id.as_str(),
            ))
    });

    for (ra, dlsite_set) in &ra_to_dlsite {
        if dlsite_set.len() > 1 {
            let ids: Vec<&str> = dlsite_set.iter().map(String::as_str).collect();
            warnings.push(format!(
                "RA 編號碰撞：{ra} 同時對應多個 DLsite ID（{}），已保留獨立列且未合併",
                ids.join(", ")
            ));
        }
    }
    for (dl, steam_set) in &dlsite_to_steam {
        if steam_set.len() > 1 {
            let ids: Vec<&str> = steam_set.iter().map(String::as_str).collect();
            warnings.push(format!(
                "ID 衝突：{dl} 同時對應多個 Steam AppID（{}），請人工確認",
                ids.join(", ")
            ));
        }
    }
    for (st, dl_set) in &steam_to_dlsite {
        if dl_set.len() > 1 {
            let ids: Vec<&str> = dl_set.iter().map(String::as_str).collect();
            warnings.push(format!(
                "ID 衝突：Steam {st} 同時對應多個 DLsite ID（{}），請人工確認",
                ids.join(", ")
            ));
        }
    }
    for (cid, cnt) in &canonical_counts {
        if *cnt > 1 {
            warnings.push(format!(
                "重複識別碼：{cid} 在本地 metadata 出現 {cnt} 筆，已全部保留供人工確認"
            ));
        }
    }

    (rows, warnings)
}

fn render_owned_csv(rows: &[OwnedExportRow]) -> String {
    let mut out = String::new();
    out.push_str(OWNED_CSV_HEADER);
    out.push('\n');
    for r in rows {
        let cols = [
            r.canonical_id.as_str(),
            r.dlsite_id.as_str(),
            r.steam_appid.as_str(),
            r.ra_id.as_str(),
            r.title.as_str(),
            r.store.as_str(),
            r.release_date.as_str(),
            r.dlsite_url.as_str(),
        ];
        for (i, col) in cols.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&csv_escape_field(col));
        }
        out.push('\n');
    }
    out
}

fn md_escape_cell(s: &str) -> String {
    s.replace('|', "｜")
        .replace('`', "'")
        .replace(['\r', '\n'], " ")
}

fn render_owned_md(
    rows: &[OwnedExportRow],
    dlsite_count: usize,
    steam_count: usize,
    ra_count: usize,
    warnings: &[String],
) -> String {
    let mut out = String::new();
    out.push_str("# Cheat 本地已購買遊戲清單\n\n");
    out.push_str(
        "本檔案由 `hgame_manager.exe` 單向匯出，供雲端 Agent「已購買」彙整與每日推薦去重使用。\n",
    );
    out.push_str("不包含獨立資料夾欄、執行檔路徑、遊玩紀錄或自訂混合標籤（口味分析請只讀取 DLsite 官方標籤）。\n\n");
    out.push_str(&format!(
        "- 總筆數：{}\n- 含 DLsite ID：{dlsite_count}\n- 含 Steam AppID：{steam_count}\n- 含 072Project RA：{ra_count}\n\n",
        rows.len()
    ));

    if !warnings.is_empty() {
        out.push_str("## 資料警示\n\n");
        for w in warnings {
            out.push_str(&format!("- {w}\n"));
        }
        out.push('\n');
    }

    out.push_str("| canonical_id | DLsite | Steam | 072 RA | 標題 | 來源 | 上市日期 |\n");
    out.push_str("|---|---|---|---|---|---|---|\n");
    for r in rows {
        let dl_cell = if r.dlsite_id.is_empty() {
            "無".to_string()
        } else {
            format!("[{}]({})", r.dlsite_id, r.dlsite_url)
        };
        let st_cell = if r.steam_appid.is_empty() {
            "無".to_string()
        } else {
            format!(
                "[{}](https://store.steampowered.com/app/{}/)",
                r.steam_appid, r.steam_appid
            )
        };
        let ra_cell = if r.ra_id.is_empty() {
            "無".to_string()
        } else {
            r.ra_id.clone()
        };
        let date_cell = if r.release_date.is_empty() {
            "-".to_string()
        } else {
            r.release_date.clone()
        };
        out.push_str(&format!(
            "| `{}` | {} | {} | {} | {} | {} | {} |\n",
            md_escape_cell(&r.canonical_id),
            dl_cell,
            st_cell,
            md_escape_cell(&ra_cell),
            md_escape_cell(&r.title),
            md_escape_cell(&r.store),
            md_escape_cell(&date_cell)
        ));
    }
    out
}

fn csv_has_data_rows(csv_path: &Path) -> bool {
    match fs::read_to_string(csv_path) {
        Ok(txt) => parse_csv(&txt).len() > 1,
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(_) => true,
    }
}

fn export_owned_catalog_safe_inner(
    meta: &MetadataMap,
    metadata_loaded_ok: bool,
    target_dir: &Path,
    metadata_file: Option<&Path>,
) -> CheatResult<ExportReport> {
    if !metadata_loaded_ok {
        return Err(CheatError::Other(
            "game_metadata.json 讀取失敗，已拒絕匯出以免覆蓋 sync/cheat-owned-games.csv"
                .to_string(),
        ));
    }

    let csv_path = target_dir.join(OWNED_CSV_FILE);
    if meta.is_empty() && csv_has_data_rows(&csv_path) {
        let meta_nonempty = metadata_file
            .and_then(|p| fs::metadata(p).ok())
            .is_some_and(|m| m.len() > 4);
        let msg = if meta_nonempty {
            "本地 metadata 為空但磁碟上的 game_metadata.json 非空，已拒絕覆蓋既有的 sync/cheat-owned-games.csv"
        } else {
            "本地 metadata 為空，已拒絕覆蓋清空既有的 sync/cheat-owned-games.csv"
        };
        return Err(CheatError::Other(msg.to_string()));
    }

    export_owned_catalog_to(meta, target_dir)
}

/// Fail-safe export to `sync/cheat-owned-games.csv` and `.md`:
/// refuses to overwrite existing populated files when `game_metadata.json` failed to load
/// or when `meta` is empty over an existing populated CSV.
pub fn export_owned_catalog_safe(
    meta: &MetadataMap,
    metadata_loaded_ok: bool,
) -> CheatResult<ExportReport> {
    let _guard = export_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let mf = meta_file_path();
    export_owned_catalog_safe_inner(meta, metadata_loaded_ok, &sync_dir(), Some(&mf))
}

/// Testable fail-safe export to an explicit `sync_dir` path.
#[allow(dead_code)]
pub fn export_owned_catalog_safe_to(
    meta: &MetadataMap,
    metadata_loaded_ok: bool,
    target_dir: &Path,
) -> CheatResult<ExportReport> {
    export_owned_catalog_safe_inner(meta, metadata_loaded_ok, target_dir, None)
}

/// Testable fail-safe export to an explicit `sync_dir` and `metadata_file` path.
#[allow(dead_code)]
pub fn export_owned_catalog_safe_with_meta(
    meta: &MetadataMap,
    metadata_loaded_ok: bool,
    target_dir: &Path,
    metadata_file: &Path,
) -> CheatResult<ExportReport> {
    export_owned_catalog_safe_inner(meta, metadata_loaded_ok, target_dir, Some(metadata_file))
}

/// Export owned catalog deterministically to `sync/cheat-owned-games.csv` and `.md`.
/// Serialized with an internal mutex so background writers never contend on temp/rename.
#[allow(dead_code)]
pub fn export_owned_catalog(meta: &MetadataMap) -> CheatResult<ExportReport> {
    let _guard = export_mutex().lock().unwrap_or_else(|e| e.into_inner());
    export_owned_catalog_to(meta, &sync_dir())
}

/// Export owned catalog to an explicit target directory (used by unit tests).
pub fn export_owned_catalog_to(meta: &MetadataMap, target_dir: &Path) -> CheatResult<ExportReport> {
    let (rows, warnings) = build_owned_rows(meta);
    let dlsite_count = rows.iter().filter(|r| !r.dlsite_id.is_empty()).count();
    let steam_count = rows.iter().filter(|r| !r.steam_appid.is_empty()).count();
    let ra_count = rows.iter().filter(|r| !r.ra_id.is_empty()).count();

    let csv_path = target_dir.join(OWNED_CSV_FILE);
    let md_path = target_dir.join(OWNED_MD_FILE);
    let csv_content = render_owned_csv(&rows);
    let md_content = render_owned_md(&rows, dlsite_count, steam_count, ra_count, &warnings);

    // CSV is the authoritative machine-readable contract; write it first.
    let csv_changed = write_if_changed(&csv_path, csv_content.as_bytes())?;
    let md_changed = write_if_changed(&md_path, md_content.as_bytes())?;

    let status = SyncStatusSummary {
        last_export_ts: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        exported_count: rows.len(),
        dlsite_count,
        steam_count,
        ra_count,
        warnings: warnings.clone(),
        csv_path: csv_path.to_string_lossy().into_owned(),
    };
    save_sync_status_to(&status, target_dir)?;

    Ok(ExportReport {
        exported_count: rows.len(),
        dlsite_count,
        steam_count,
        ra_count,
        csv_path,
        md_path,
        changed: csv_changed || md_changed,
        warnings,
    })
}

trait NonEmptyExt {
    fn into_option_nonempty(self) -> Option<String>;
}

impl NonEmptyExt for String {
    fn into_option_nonempty(self) -> Option<String> {
        if self.is_empty() {
            None
        } else {
            Some(self)
        }
    }
}

/// Read-only overlay record describing Cloud patch verification status for a Steam/DLsite work.
/// `patch_status` is strictly human-readable and NEVER contains raw internal codes (`A`/`B`/`C`/`D`/`E`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloudPatchInfo {
    pub steam_appid: String,
    pub dlsite_id: String,
    pub title: String,
    pub patch_status: String,
    pub needs_patch: bool,
    pub patch_urls: Vec<String>,
    pub version_notes: String,
}

/// Convert raw Cloud classification text (`A`/`B`/`C`/`D`/`E` or descriptive Chinese label)
/// into `(human_label, needs_patch)` without ever exposing raw internal grade letters.
pub fn map_patch_status(raw: &str) -> (String, bool) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ("待判定".to_string(), false);
    }
    let first_tok = trimmed
        .split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '：' | ':' | '｜' | '/' | '（' | '(' | '、' | '.' | '-' | '，' | '|'
                )
        })
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    match first_tok.as_str() {
        "A" => ("不需補丁".to_string(), false),
        "B" => ("官方補丁".to_string(), true),
        "C" => ("社群補丁（未驗證）".to_string(), true),
        "D" => ("需要補丁（無可靠來源）".to_string(), true),
        "E" => ("待判定".to_string(), false),
        _ => {
            if trimmed.contains("不需")
                || trimmed.contains("無需")
                || trimmed.contains("無須")
                || trimmed.contains("免補丁")
                || trimmed.contains("已完整")
            {
                ("不需補丁".to_string(), false)
            } else if trimmed.contains("社群") {
                // Check community before official so "官方已下架，社群還原patch" maps accurately.
                ("社群補丁（未驗證）".to_string(), true)
            } else if trimmed.contains("官方") {
                ("官方補丁".to_string(), true)
            } else if trimmed.contains("無可靠") || trimmed.contains("找不到") {
                ("需要補丁（無可靠來源）".to_string(), true)
            } else {
                ("待判定".to_string(), false)
            }
        }
    }
}

fn extract_http_urls(cell: &str) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    let trimmed = cell.trim();
    if trimmed.is_empty()
        || trimmed == "無"
        || trimmed.starts_with("無（")
        || trimmed.starts_with("無(")
    {
        return urls;
    }

    for part in trimmed.split(['；', ';', '\n']) {
        let p = part.trim();
        if p.is_empty() || p.starts_with("無") {
            continue;
        }
        let mut found_md = false;
        for cap in re_md_link_url().captures_iter(p) {
            let u = sanitize_url(&cap[1]);
            if !u.is_empty() && !urls.contains(&u) {
                urls.push(u);
                found_md = true;
            }
        }
        if !found_md {
            for m in re_bare_url().find_iter(p) {
                let u = sanitize_url(m.as_str());
                if !u.is_empty() && !urls.contains(&u) {
                    urls.push(u);
                }
            }
        }
    }
    urls
}

fn sanitize_url(raw: &str) -> String {
    let mut s = raw.trim().trim_end_matches(['。', '，', '、', '.', ';']);
    // Strip unbalanced trailing closing parentheses (preserving balanced wiki URLs like `_(PC)`).
    while s.ends_with(')') {
        let opens = s.matches('(').count();
        let closes = s.matches(')').count();
        if closes > opens {
            s = &s[..s.len() - 1];
        } else {
            break;
        }
    }
    s = s.trim_end_matches('）');
    if is_safe_http_url(s) {
        s.to_string()
    } else {
        String::new()
    }
}

fn extract_steam_id_from_cell(cell: &str) -> String {
    if let Some(cap) = re_steam_link_id().captures(cell) {
        return cap[1].to_string();
    }
    for cap in re_md_link_label().captures_iter(cell) {
        let norm = normalize_steam_id(&cap[1]);
        if !norm.is_empty() {
            return norm;
        }
    }
    normalize_steam_id(cell)
}

fn split_md_row(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if !trimmed.starts_with('|') {
        return None;
    }
    let body = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let body = body.strip_suffix('|').unwrap_or(body);
    let cells: Vec<String> = body.split('|').map(|c| c.trim().to_string()).collect();
    if cells.is_empty() {
        return None;
    }
    let is_sep = cells
        .iter()
        .all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')));
    if is_sep {
        return None;
    }
    Some(cells)
}

/// Strictly in-memory read-only overlay index of Cloud patch statuses and Steam↔DLsite crossrefs.
#[derive(Debug, Default, Clone)]
pub struct CloudPatchIndex {
    entries: Vec<CloudPatchInfo>,
    by_steam: HashMap<String, usize>,
    by_dlsite: HashMap<String, usize>,
    ambiguous_steam: HashSet<String>,
    ambiguous_dlsite: HashSet<String>,
    resolved_status: HashSet<usize>,
}

impl CloudPatchIndex {
    /// Load from `sync/` first, falling back to `app_root()`, preferring CSV over Markdown within each directory.
    pub fn load() -> Self {
        let sync = sync_dir();
        let root = app_root();
        Self::load_from_dirs(&[sync, root])
    }

    /// Load from ordered search directories (earlier directories take full snapshot precedence).
    pub fn load_from_dirs(dirs: &[PathBuf]) -> Self {
        let mut index = Self::default();

        // Outer loop over directories avoids split-brain mixing across `sync/` and `app_root()`,
        // and prevents a stale CSV in `app_root/` from overriding a newer MD in `sync/`.
        let mut loaded_patch = false;
        let mut loaded_crossref = false;

        for dir in dirs {
            if !loaded_patch {
                let mut before = index.len();
                let csv_path = dir.join("steam-adult-patch-list.csv");
                if csv_path.is_file() {
                    if let Ok(txt) = fs::read_to_string(&csv_path) {
                        index.ingest_patch_csv(&txt);
                        if index.len() > before {
                            loaded_patch = true;
                        }
                    }
                }
                if !loaded_patch {
                    before = index.len();
                    let md_path = dir.join("steam-adult-patch-list.md");
                    if md_path.is_file() {
                        if let Ok(txt) = fs::read_to_string(&md_path) {
                            index.ingest_patch_md(&txt);
                            if index.len() > before {
                                loaded_patch = true;
                            }
                        }
                    }
                }
            }

            if !loaded_crossref {
                for name in [
                    "steam-dlsite-crossref-detailed.csv",
                    "steam-dlsite-crossref.csv",
                ] {
                    let p = dir.join(name);
                    if p.is_file() {
                        if let Ok(txt) = fs::read_to_string(&p) {
                            let parsed = index.ingest_crossref_csv(&txt);
                            if parsed > 0 {
                                loaded_crossref = true;
                                break;
                            }
                        }
                    }
                }
                if !loaded_crossref {
                    let md_path = dir.join("steam-dlsite-crossref.md");
                    if md_path.is_file() {
                        if let Ok(txt) = fs::read_to_string(&md_path) {
                            let parsed = index.ingest_crossref_md(&txt);
                            if parsed > 0 {
                                loaded_crossref = true;
                            }
                        }
                    }
                }
            }

            // Once the highest-priority directory yields a valid patch snapshot, avoid mixing stale files from lower dirs.
            if loaded_patch && loaded_crossref {
                break;
            }
        }

        // Fallback/supplement from curated `game_catalog*.csv` / `.md` without ever overriding
        // `steam-adult-patch-list.*` status, URLs, or notes.
        let mut loaded_curated_csv = false;
        let mut loaded_curated_md = false;
        for dir in dirs {
            if !loaded_curated_csv {
                if let Some(csv_path) = find_curated_catalog_file(dir, "game_catalog.csv", "csv") {
                    if let Ok(txt) = fs::read_to_string(&csv_path) {
                        let parsed = crate::catalog::parse_curated_csv(&txt);
                        if !parsed.is_empty() {
                            index.ingest_curated_records(parsed);
                            loaded_curated_csv = true;
                        }
                    }
                }
            }
            if !loaded_curated_md {
                if let Some(md_path) = find_curated_catalog_file(dir, "game_catalog.md", "md") {
                    if let Ok(txt) = fs::read_to_string(&md_path) {
                        let parsed = crate::catalog::parse_curated_md(&txt);
                        if !parsed.is_empty() {
                            index.ingest_curated_records(parsed);
                            loaded_curated_md = true;
                        }
                    }
                }
            }
            if loaded_curated_csv && loaded_curated_md {
                break;
            }
        }

        index
    }

    fn ingest_curated_records(&mut self, records: Vec<crate::catalog::CatalogRecord>) {
        for rec in records {
            if rec.steam_appid.is_empty() && rec.dlsite_id.is_empty() {
                continue;
            }
            let has_resolved_status = !rec.patch_status.trim().is_empty();
            // Do not insert empty-status single-platform rows (e.g. DLsite-only rows with no Steam crossref).
            if !has_resolved_status && (rec.steam_appid.is_empty() || rec.dlsite_id.is_empty()) {
                continue;
            }
            let (patch_status, needs_patch) = if has_resolved_status {
                map_patch_status(&rec.patch_status)
            } else {
                (String::new(), false)
            };
            self.insert_or_merge(
                CloudPatchInfo {
                    steam_appid: rec.steam_appid,
                    dlsite_id: rec.dlsite_id,
                    title: rec.title,
                    patch_status,
                    needs_patch,
                    patch_urls: Vec::new(),
                    version_notes: String::new(),
                },
                has_resolved_status,
            );
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn merge_fields(&mut self, idx: usize, incoming: CloudPatchInfo, has_resolved_status: bool) {
        let existing = &mut self.entries[idx];
        if existing.title.is_empty() && !incoming.title.is_empty() {
            existing.title = incoming.title;
        }
        if has_resolved_status && !self.resolved_status.contains(&idx) {
            existing.patch_status = incoming.patch_status;
            existing.needs_patch = incoming.needs_patch;
            self.resolved_status.insert(idx);
        } else if existing.patch_status.is_empty() && !incoming.patch_status.is_empty() {
            existing.patch_status = incoming.patch_status;
            existing.needs_patch = incoming.needs_patch;
        }
        if existing.patch_urls.is_empty() && !incoming.patch_urls.is_empty() {
            existing.patch_urls = incoming.patch_urls;
        }
        if existing.version_notes.is_empty() && !incoming.version_notes.is_empty() {
            existing.version_notes = incoming.version_notes;
        }
    }

    fn push_entry(&mut self, incoming: CloudPatchInfo, has_resolved_status: bool) -> usize {
        let idx = self.entries.len();
        if !incoming.steam_appid.is_empty() {
            self.by_steam
                .entry(incoming.steam_appid.clone())
                .or_insert(idx);
        }
        if !incoming.dlsite_id.is_empty() {
            self.by_dlsite
                .entry(incoming.dlsite_id.clone())
                .or_insert(idx);
        }
        if has_resolved_status {
            self.resolved_status.insert(idx);
        }
        self.entries.push(incoming);
        idx
    }

    fn insert_or_merge(&mut self, incoming: CloudPatchInfo, has_resolved_status: bool) {
        if incoming.steam_appid.is_empty() && incoming.dlsite_id.is_empty() {
            return;
        }

        // Branch 1: match by authoritative Steam AppID
        if !incoming.steam_appid.is_empty() {
            if let Some(&idx) = self.by_steam.get(&incoming.steam_appid) {
                let existing_dl = self.entries[idx].dlsite_id.clone();
                if !incoming.dlsite_id.is_empty() {
                    if existing_dl.is_empty() {
                        // Refuse cross-binding if this dlsite_id already belongs to a different steam_appid.
                        let dlsite_conflict =
                            self.by_dlsite
                                .get(&incoming.dlsite_id)
                                .is_some_and(|&other_idx| {
                                    let other_st = &self.entries[other_idx].steam_appid;
                                    !other_st.is_empty() && other_st != &incoming.steam_appid
                                });
                        if dlsite_conflict {
                            self.ambiguous_dlsite.insert(incoming.dlsite_id.clone());
                            self.ambiguous_steam.insert(incoming.steam_appid.clone());
                            self.push_entry(incoming, has_resolved_status);
                            return;
                        }
                        self.entries[idx].dlsite_id = incoming.dlsite_id.clone();
                        self.by_dlsite
                            .entry(incoming.dlsite_id.clone())
                            .or_insert(idx);
                    } else if existing_dl != incoming.dlsite_id {
                        self.ambiguous_steam.insert(incoming.steam_appid.clone());
                        self.ambiguous_dlsite.insert(existing_dl);
                        self.ambiguous_dlsite.insert(incoming.dlsite_id.clone());
                        self.push_entry(incoming, has_resolved_status);
                        return;
                    }
                }
                self.merge_fields(idx, incoming, has_resolved_status);
                return;
            }
        }

        // Branch 2: match by DLsite ID (rejecting conflicting Steam AppIDs)
        if !incoming.dlsite_id.is_empty() {
            if let Some(&idx) = self.by_dlsite.get(&incoming.dlsite_id) {
                let existing_st = self.entries[idx].steam_appid.clone();
                if !incoming.steam_appid.is_empty() {
                    if !existing_st.is_empty() && existing_st != incoming.steam_appid {
                        self.ambiguous_dlsite.insert(incoming.dlsite_id.clone());
                        self.ambiguous_steam.insert(existing_st);
                        self.ambiguous_steam.insert(incoming.steam_appid.clone());
                        self.push_entry(incoming, has_resolved_status);
                        return;
                    }
                    if existing_st.is_empty() {
                        self.entries[idx].steam_appid = incoming.steam_appid.clone();
                        self.by_steam
                            .entry(incoming.steam_appid.clone())
                            .or_insert(idx);
                    }
                }
                self.merge_fields(idx, incoming, has_resolved_status);
                return;
            }
        }

        self.push_entry(incoming, has_resolved_status);
    }

    fn ingest_patch_csv(&mut self, txt: &str) {
        let rows = parse_csv(txt);
        let Some((header, body)) = rows.split_first() else {
            return;
        };
        let col_steam = find_header_col(header, &["steam_appid", "steam_id", "appid", "steam"]);
        let col_dlsite = find_header_col(
            header,
            &["dlsite_id", "rj_code", "rj", "dlsite_url", "dlsite"],
        );
        if col_steam.is_none() && col_dlsite.is_none() {
            return;
        }
        let col_title = find_header_col(header, &["title", "name", "遊戲", "遊戲名稱", "標題"]);
        let col_status = find_header_col(
            header,
            &[
                "patch_class",
                "patch_grade",
                "category",
                "class",
                "conclusion",
                "patch_status",
                "結論分類",
                "status",
            ],
        );
        let col_url = find_header_col(
            header,
            &[
                "patch_urls",
                "patch_url",
                "patch_source",
                "patch_links",
                "patch來源連結",
                "來源連結",
            ],
        );
        let col_notes = find_header_col(
            header,
            &["version_notes", "version_note", "版本注意事項", "notes"],
        );

        for row in body {
            let steam_appid = col_steam
                .and_then(|i| row.get(i))
                .map(|s| extract_steam_id_from_cell(s))
                .unwrap_or_default();
            let dlsite_id = col_dlsite
                .and_then(|i| row.get(i))
                .map(|s| normalize_dlsite_id(s))
                .unwrap_or_default();
            if steam_appid.is_empty() && dlsite_id.is_empty() {
                continue;
            }
            let title = col_title
                .and_then(|i| row.get(i))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let raw_status = col_status
                .and_then(|i| row.get(i))
                .map(String::as_str)
                .unwrap_or("");
            let has_resolved_status = !raw_status.trim().is_empty();
            let (patch_status, needs_patch) = map_patch_status(raw_status);
            let patch_urls = col_url
                .and_then(|i| row.get(i))
                .map(|s| extract_http_urls(s))
                .unwrap_or_default();
            let version_notes = col_notes
                .and_then(|i| row.get(i))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();

            self.insert_or_merge(
                CloudPatchInfo {
                    steam_appid,
                    dlsite_id,
                    title,
                    patch_status,
                    needs_patch,
                    patch_urls,
                    version_notes,
                },
                has_resolved_status,
            );
        }
    }

    fn ingest_patch_md(&mut self, txt: &str) {
        type PatchMdCols = (
            Option<usize>,
            Option<usize>,
            Option<usize>,
            Option<usize>,
            Option<usize>,
            Option<usize>,
        );
        let src = txt.strip_prefix('\u{FEFF}').unwrap_or(txt);
        let mut header_map: Option<PatchMdCols> = None;

        for line in src.lines() {
            let Some(cells) = split_md_row(line) else {
                if line.trim_start().starts_with("## ") {
                    header_map = None;
                }
                continue;
            };
            if cells.iter().any(|c| c == "結論分類") && cells.iter().any(|c| c == "Steam") {
                header_map = Some((
                    find_header_col(&cells, &["steam"]),
                    find_header_col(&cells, &["dlsite"]),
                    find_header_col(&cells, &["遊戲", "標題"]),
                    find_header_col(&cells, &["結論分類"]),
                    find_header_col(&cells, &["patch來源連結", "來源連結"]),
                    find_header_col(&cells, &["版本注意事項"]),
                ));
                continue;
            }
            let Some((col_steam, col_dlsite, col_title, col_status, col_url, col_notes)) =
                header_map
            else {
                continue;
            };

            let steam_appid = col_steam
                .and_then(|i| cells.get(i))
                .map(|s| extract_steam_id_from_cell(s))
                .unwrap_or_default();
            let dlsite_id = col_dlsite
                .and_then(|i| cells.get(i))
                .map(|s| normalize_dlsite_id(s))
                .unwrap_or_default();
            if steam_appid.is_empty() && dlsite_id.is_empty() {
                continue;
            }
            let title = col_title
                .and_then(|i| cells.get(i))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let raw_status = col_status
                .and_then(|i| cells.get(i))
                .map(String::as_str)
                .unwrap_or("");
            let has_resolved_status = !raw_status.trim().is_empty();
            let (patch_status, needs_patch) = map_patch_status(raw_status);
            let patch_urls = col_url
                .and_then(|i| cells.get(i))
                .map(|s| extract_http_urls(s))
                .unwrap_or_default();
            let version_notes = col_notes
                .and_then(|i| cells.get(i))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();

            self.insert_or_merge(
                CloudPatchInfo {
                    steam_appid,
                    dlsite_id,
                    title,
                    patch_status,
                    needs_patch,
                    patch_urls,
                    version_notes,
                },
                has_resolved_status,
            );
        }
    }

    fn ingest_crossref_csv(&mut self, txt: &str) -> usize {
        let rows = parse_csv(txt);
        let Some((header, body)) = rows.split_first() else {
            return 0;
        };
        let col_steam = find_header_col(header, &["steam_appid", "steam_id", "appid", "steam"]);
        let col_dlsite = find_header_col(
            header,
            &["dlsite_id", "rj_code", "rj", "dlsite_url", "dlsite"],
        );
        if col_steam.is_none() && col_dlsite.is_none() {
            return 0;
        }
        let col_title = find_header_col(header, &["title", "name", "標題", "遊戲", "遊戲名稱"]);

        let mut parsed = 0usize;
        for row in body {
            let steam_appid = col_steam
                .and_then(|i| row.get(i))
                .map(|s| extract_steam_id_from_cell(s))
                .unwrap_or_default();
            let dlsite_id = col_dlsite
                .and_then(|i| row.get(i))
                .map(|s| normalize_dlsite_id(s))
                .unwrap_or_default();
            if steam_appid.is_empty() && dlsite_id.is_empty() {
                continue;
            }
            let title = col_title
                .and_then(|i| row.get(i))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            self.insert_or_merge(
                CloudPatchInfo {
                    steam_appid,
                    dlsite_id,
                    title,
                    patch_status: String::new(),
                    needs_patch: false,
                    patch_urls: Vec::new(),
                    version_notes: String::new(),
                },
                false,
            );
            parsed += 1;
        }
        parsed
    }

    fn ingest_crossref_md(&mut self, txt: &str) -> usize {
        let src = txt.strip_prefix('\u{FEFF}').unwrap_or(txt);
        let mut in_table = false;
        let mut col_title_steam: Option<usize> = None;
        let mut col_dlsite: Option<usize> = None;
        let mut parsed = 0usize;

        for line in src.lines() {
            let Some(cells) = split_md_row(line) else {
                if line.trim_start().starts_with("## ") {
                    in_table = false;
                }
                continue;
            };
            if cells.iter().any(|c| c.contains("Steam")) && cells.iter().any(|c| c == "DLsite") {
                col_title_steam = cells.iter().position(|c| c.contains("Steam"));
                col_dlsite = cells.iter().position(|c| c == "DLsite");
                in_table = true;
                continue;
            }
            if !in_table {
                continue;
            }
            let Some(ts_idx) = col_title_steam else {
                continue;
            };
            let Some(dl_idx) = col_dlsite else {
                continue;
            };
            let Some(ts_cell) = cells.get(ts_idx) else {
                continue;
            };
            let Some(dl_cell) = cells.get(dl_idx) else {
                continue;
            };
            let steam_appid = extract_steam_id_from_cell(ts_cell);
            let dlsite_id = normalize_dlsite_id(dl_cell);
            if steam_appid.is_empty() && dlsite_id.is_empty() {
                continue;
            }
            let title = ts_cell
                .split(['（', '('])
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            self.insert_or_merge(
                CloudPatchInfo {
                    steam_appid,
                    dlsite_id,
                    title,
                    patch_status: String::new(),
                    needs_patch: false,
                    patch_urls: Vec::new(),
                    version_notes: String::new(),
                },
                false,
            );
            parsed += 1;
        }
        parsed
    }

    /// Hierarchical lookup: `steam_appid` first, then `dlsite_id`.
    /// Rejects any candidate when both sides hold conflicting non-empty higher-priority IDs
    /// or when querying an ambiguous ID without a confirming second ID.
    pub fn lookup(&self, steam_id: &str, dlsite_id: &str) -> Option<&CloudPatchInfo> {
        let norm_steam = normalize_steam_id(steam_id);
        let norm_dlsite = normalize_dlsite_id(dlsite_id);

        if !norm_steam.is_empty() {
            if norm_dlsite.is_empty() && self.ambiguous_steam.contains(&norm_steam) {
                return None;
            }
            if let Some(&idx) = self.by_steam.get(&norm_steam) {
                let info = &self.entries[idx];
                if !norm_dlsite.is_empty()
                    && !info.dlsite_id.is_empty()
                    && info.dlsite_id != norm_dlsite
                {
                    return None;
                }
                if !norm_dlsite.is_empty()
                    && info.dlsite_id.is_empty()
                    && self.ambiguous_steam.contains(&norm_steam)
                {
                    return None;
                }
                return Some(info);
            }
        }

        if !norm_dlsite.is_empty() {
            if norm_steam.is_empty() && self.ambiguous_dlsite.contains(&norm_dlsite) {
                return None;
            }
            if let Some(&idx) = self.by_dlsite.get(&norm_dlsite) {
                let info = &self.entries[idx];
                if !norm_steam.is_empty()
                    && !info.steam_appid.is_empty()
                    && info.steam_appid != norm_steam
                {
                    return None;
                }
                if !norm_steam.is_empty()
                    && info.steam_appid.is_empty()
                    && self.ambiguous_dlsite.contains(&norm_dlsite)
                {
                    return None;
                }
                return Some(info);
            }
        }

        None
    }
}

fn find_curated_catalog_file(dir: &Path, default_name: &str, ext: &str) -> Option<PathBuf> {
    let exact = dir.join(default_name);
    if exact.is_file() {
        return Some(exact);
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return None;
    };
    let suffix = format!(".{ext}");
    let mut matches: Vec<(String, PathBuf)> = Vec::new();
    for ent in rd.flatten() {
        let p = ent.path();
        if !p.is_file() {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if fname.starts_with("game_catalog") && fname.to_ascii_lowercase().ends_with(&suffix) {
            matches.push((fname.to_string(), p));
        }
    }
    matches.sort_by(|a, b| b.0.cmp(&a.0));
    matches.into_iter().next().map(|(_, p)| p)
}

fn find_header_col(header: &[String], candidates: &[&str]) -> Option<usize> {
    for cand in candidates {
        let cand_low = cand.trim().to_ascii_lowercase();
        if let Some(pos) = header.iter().position(|h| {
            let hl = h.trim().trim_start_matches('\u{FEFF}').to_ascii_lowercase();
            hl == cand_low
        }) {
            return Some(pos);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::GameMeta;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "hgame_manager_cloud_sync_{tag}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("create temp dir");
        p
    }

    #[test]
    fn csv_parser_handles_bom_quotes_and_newlines() {
        let raw = "\u{FEFF}a,b,c\r\n\"hello, \"\"world\"\"\",\"line1\nline2\",plain\n";
        let rows = parse_csv(raw);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], vec!["a", "b", "c"]);
        assert_eq!(rows[1], vec!["hello, \"world\"", "line1\nline2", "plain"]);
    }

    #[test]
    fn normalize_dlsite_id_and_url_preserve_prefixes_and_sections() {
        assert_eq!(
            normalize_dlsite_id("https://www.dlsite.com/pro/work/=/product_id/vj015151.html"),
            "VJ015151"
        );
        assert_eq!(normalize_dlsite_id("foo_RJ01181208_ch"), "RJ01181208");
        assert_eq!(normalize_dlsite_id("bj000123"), "BJ000123");
        assert_eq!(normalize_dlsite_id("re204577"), "RE204577");
        assert_eq!(normalize_dlsite_id("RJ123456789"), "");
        assert_eq!(
            dlsite_url_from_id("VJ015151"),
            "https://www.dlsite.com/pro/work/=/product_id/VJ015151.html"
        );
        assert_eq!(
            dlsite_url_from_id("BJ000123"),
            "https://www.dlsite.com/books/work/=/product_id/BJ000123.html"
        );
        assert_eq!(
            dlsite_url_from_id("RJ01043101"),
            "https://www.dlsite.com/maniax/work/=/product_id/RJ01043101.html"
        );
    }

    #[test]
    fn safe_http_url_and_patch_status_mapping() {
        assert!(is_safe_http_url("https://example.com/wiki/Foo_(PC)"));
        assert!(!is_safe_http_url("https://"));
        assert!(!is_safe_http_url("https://example.com/a b"));
        assert!(!is_safe_http_url("https://example.com/\"evil\""));
        assert!(!is_safe_http_url("file:///C:/Windows/System32/cmd.exe"));
        assert_eq!(
            url_host("https://www.dlsite.com/maniax/"),
            Some("www.dlsite.com".to_string())
        );

        assert_eq!(
            map_patch_status("無需補丁"),
            ("不需補丁".to_string(), false)
        );
        assert_eq!(
            map_patch_status("A、無需補丁"),
            ("不需補丁".to_string(), false)
        );
        assert_eq!(
            map_patch_status("官方已下架，社群還原patch"),
            ("社群補丁（未驗證）".to_string(), true)
        );
        assert_eq!(
            map_patch_status("B 有官方patch"),
            ("官方補丁".to_string(), true)
        );
    }

    #[test]
    fn export_is_deterministic_idempotent_omits_tags_and_warns_ra_collision() {
        let dir = temp_test_dir("export");
        let mut meta = MetadataMap::new();
        meta.insert(
            "secret_folder_a".to_string(),
            GameMeta {
                display_name: "Alpha, \"Game\"".to_string(),
                rj: "RJ00001002".to_string(),
                ra: "RA00001001".to_string(),
                source: "072".to_string(),
                tags: vec!["巨乳".to_string(), "已遊玩".to_string()],
                release_date: "2025-01-02".to_string(),
                ..Default::default()
            },
        );
        meta.insert(
            "secret_folder_b".to_string(),
            GameMeta {
                display_name: "Beta Game".to_string(),
                rj: "RJ00001003".to_string(),
                ra: "RA00001001".to_string(),
                source: "072".to_string(),
                tags: vec!["RPG".to_string()],
                release_date: "TBA".to_string(),
                ..Default::default()
            },
        );
        meta.insert(
            "private_local_only".to_string(),
            GameMeta {
                display_name: "Local Only".to_string(),
                ..Default::default()
            },
        );

        let r1 = export_owned_catalog_to(&meta, &dir).expect("first export");
        assert_eq!(r1.exported_count, 3);
        assert_eq!(r1.dlsite_count, 2);
        assert_eq!(r1.ra_count, 2);
        assert!(r1.changed);
        assert!(r1.warnings.iter().any(|w| w.contains("RA00001001")));

        let csv_txt = fs::read_to_string(&r1.csv_path).expect("read csv");
        let rows = parse_csv(&csv_txt);
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows[0],
            vec![
                "canonical_id",
                "dlsite_id",
                "steam_appid",
                "ra_id",
                "title",
                "store",
                "release_date",
                "dlsite_url",
            ]
        );
        assert!(!csv_txt.contains("已遊玩"));
        assert!(!csv_txt.contains("secret_folder_a"));
        assert!(!csv_txt.contains("private_local_only"));
        assert!(rows[1][0].starts_with("local:"));
        assert_eq!(rows[2][1], "RJ00001002");
        assert_eq!(rows[2][4], "Alpha, \"Game\"");
        assert_eq!(rows[3][1], "RJ00001003");
        assert_eq!(rows[3][6], ""); // Invalid "TBA" cleared per spec

        let r2 = export_owned_catalog_to(&meta, &dir).expect("second export");
        assert!(!r2.changed);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn md_fallback_and_hierarchical_conflict_rejection() {
        let dir = temp_test_dir("md_fallback");
        let patch_md = "\u{FEFF}\
## 優先序 1：需要補丁（有來源）
| 優先序 | 遊戲 | Steam | DLsite | 原節別 | 開發商／發行商 | 結論分類 | patch來源連結 | 版本注意事項 | 備註 |
|---|---|---|---|---|---|---|---|---|---|
| 1 | 催眠學習 | [1788100](https://store.steampowered.com/app/1788100/) | [VJ015151](https://www.dlsite.com/pro/work/=/product_id/VJ015151.html) | 成人 | Shiravune | B 有官方patch | https://shiravune.com/archives/728 ；https://example.com/mirror | 勿混用 GOG 版 | 備註 |
| 1 | Super Star | [503300](https://store.steampowered.com/app/503300/) | 無 | 成人 | Dream Works | C 社群patch | https://www.uncensorpat.ch/game/503300 ；https://www.pcgamingwiki.com/wiki/Super_Star | 舊版 | 備註 |
| 1 | 撿到貓女僕 | [1117630](https://store.steampowered.com/app/1117630/) | [RJ233564](https://www.dlsite.com/maniax/work/=/product_id/RJ233564.html) | 成人 |  | B 有官方免費DLC | 無（未取得 DLC 獨立官方 URL） | 地區限制 | 備註 |
";
        let crossref_md = "\u{FEFF}\
## 有（2 款）
| 標題（Steam ID） | DLsite |
|---|---|
| 凍堂英霞（[3439840](https://store.steampowered.com/app/3439840/)） | [RJ01181208](https://www.dlsite.com/maniax/work/=/product_id/RJ01181208.html) |
| 29歲人妻（[3571750](https://store.steampowered.com/app/3571750/)） | 有 [https://dlaf.jp/maniax/dlaf/=/t/n/link/work/aid/sura/id/RJ01673537](https://dlaf.jp/maniax/dlaf/=/t/n/link/work/aid/sura/id/RJ01673537) |
";
        fs::write(dir.join("steam-adult-patch-list.md"), patch_md).expect("write patch md");
        fs::write(dir.join("steam-dlsite-crossref.md"), crossref_md).expect("write crossref md");

        let idx = CloudPatchIndex::load_from_dirs(std::slice::from_ref(&dir));
        assert!(idx.len() >= 5);

        let vj = idx.lookup("", "VJ015151").expect("lookup VJ");
        assert_eq!(vj.patch_status, "官方補丁");
        assert!(vj.needs_patch);
        assert_eq!(vj.patch_urls.len(), 2);

        let bare = idx.lookup("3439840", "").expect("lookup bare crossref");
        assert_eq!(bare.dlsite_id, "RJ01181208");

        let dlaf = idx.lookup("", "RJ01673537").expect("lookup dlaf crossref");
        assert_eq!(dlaf.steam_appid, "3571750");

        let no_url = idx.lookup("1117630", "RJ233564").expect("lookup prose無");
        assert!(no_url.patch_urls.is_empty());

        assert!(!vj.patch_status.contains('B'));
        let ss = idx.lookup("503300", "").expect("lookup C");
        assert_eq!(ss.patch_status, "社群補丁（未驗證）");
        assert!(!ss.patch_status.contains('C'));

        assert!(idx.lookup("1788100", "RJ999999").is_none());
        assert!(idx.lookup("999999", "VJ015151").is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dir_precedence_and_empty_csv_fallback_and_ambiguous_collision() {
        let sync_d = temp_test_dir("dir_sync");
        let root_d = temp_test_dir("dir_root");

        // Bad/empty CSV in sync_d falls back to MD in sync_d, beating CSV in root_d.
        fs::write(
            sync_d.join("steam-adult-patch-list.csv"),
            "wrong,cols\n1,2\n",
        )
        .unwrap();
        let sync_md = "\
| 優先序 | 遊戲 | Steam | DLsite | 原節別 | 開發商／發行商 | 結論分類 | patch來源連結 | 版本注意事項 | 備註 |
|---|---|---|---|---|---|---|---|---|---|
| 4 | New | [100](https://store.steampowered.com/app/100/) | [RJ01000001](https://www.dlsite.com/maniax/work/=/product_id/RJ01000001.html) | 成人 |  | A 不需patch | 無 | ok |  |
| 1 | DupA | [200](https://store.steampowered.com/app/200/) | [RJ02000002](https://www.dlsite.com/maniax/work/=/product_id/RJ02000002.html) | 成人 |  | B 官方 | 無 | a |  |
| 1 | DupB | [201](https://store.steampowered.com/app/201/) | [RJ02000002](https://www.dlsite.com/maniax/work/=/product_id/RJ02000002.html) | 成人 |  | C 社群 | 無 | b |  |
";
        fs::write(sync_d.join("steam-adult-patch-list.md"), sync_md).unwrap();
        fs::write(
            root_d.join("steam-adult-patch-list.csv"),
            "steam_appid,dlsite_id,title,patch_class,patch_urls,version_notes\n100,RJ01000001,Old,B,https://old.example,old\n",
        )
        .unwrap();

        let idx = CloudPatchIndex::load_from_dirs(&[sync_d.clone(), root_d.clone()]);
        let info = idx.lookup("100", "RJ01000001").expect("sync md wins");
        assert_eq!(info.patch_status, "不需補丁");
        // Ambiguous dlsite_id shared by two distinct steam_appids must return None when queried alone.
        assert!(idx.lookup("", "RJ02000002").is_none());

        let _ = fs::remove_dir_all(&sync_d);
        let _ = fs::remove_dir_all(&root_d);
    }

    #[test]
    fn empty_status_does_not_block_resolved_status() {
        let mut idx = CloudPatchIndex::default();
        idx.insert_or_merge(
            CloudPatchInfo {
                steam_appid: "300".to_string(),
                dlsite_id: String::new(),
                title: "Test".to_string(),
                patch_status: "待判定".to_string(),
                needs_patch: false,
                patch_urls: Vec::new(),
                version_notes: String::new(),
            },
            false,
        );
        idx.insert_or_merge(
            CloudPatchInfo {
                steam_appid: "300".to_string(),
                dlsite_id: "RJ03000003".to_string(),
                title: "Test".to_string(),
                patch_status: "官方補丁".to_string(),
                needs_patch: true,
                patch_urls: vec!["https://example.com/patch".to_string()],
                version_notes: String::new(),
            },
            true,
        );
        let info = idx.lookup("300", "RJ03000003").expect("merged");
        assert_eq!(info.patch_status, "官方補丁");
        assert!(info.needs_patch);
        assert_eq!(info.patch_urls.len(), 1);
    }

    #[test]
    fn safe_export_cleanliness_and_empty_title_sanitization() {
        let dir = temp_test_dir("safe_clean");
        let mut meta = MetadataMap::new();
        meta.insert(
            "dlsite:RJ01673537".to_string(),
            GameMeta {
                display_name: "29歲人妻".to_string(),
                rj: "RJ01673537".to_string(),
                steam_id: "3571750".to_string(),
                source: "Steam".to_string(),
                tags: vec![
                    "已遊玩".to_string(),
                    "純愛".to_string(),
                    "測試混雜標籤".to_string(),
                ],
                collections: vec!["私密收藏".to_string()],
                notes: "不可匯出的個人筆記".to_string(),
                rating: Some(5),
                install_path: r"C:\Secret\Local\Games\Wife29".to_string(),
                exe_path: r"C:\Secret\Local\Games\Wife29\Game.exe".to_string(),
                custom_cover: "secret_cover_file.webp".to_string(),
                release_date: "2025-02-01".to_string(),
                ..Default::default()
            },
        );
        // Empty display_name cases with synthetic prefixes & path-like keys
        meta.insert(
            "steam:3711590".to_string(),
            GameMeta {
                steam_id: "3711590".to_string(),
                ..Default::default()
            },
        );
        meta.insert(
            "dlsite:RJ01006720".to_string(),
            GameMeta {
                rj: "RJ01006720".to_string(),
                ..Default::default()
            },
        );
        meta.insert(
            "072:RA25069898".to_string(),
            GameMeta {
                ra: "RA25069898".to_string(),
                ..Default::default()
            },
        );
        meta.insert("catalog:item_abcdef12".to_string(), GameMeta::default());
        meta.insert(
            r"D:\SecretGames\HiddenTitle\LaunchGame.exe".to_string(),
            GameMeta::default(),
        );

        let report = export_owned_catalog_safe_to(&meta, true, &dir).expect("safe export");
        assert_eq!(report.exported_count, 6);

        let csv_txt = fs::read_to_string(&report.csv_path).expect("read csv");
        let md_txt = fs::read_to_string(&report.md_path).expect("read md");

        // Verify strict 8-column schema and absence of private/local fields
        let rows = parse_csv(&csv_txt);
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[0].len(), 8);
        for forbidden in [
            "已遊玩",
            "純愛",
            "測試混雜標籤",
            "私密收藏",
            "不可匯出的個人筆記",
            r"C:\Secret",
            r"D:\SecretGames",
            "Game.exe",
            "LaunchGame.exe",
            "secret_cover_file.webp",
            "collections",
            "notes",
            "rating",
            "install_path",
            "exe_path",
            "custom_cover",
        ] {
            assert!(
                !csv_txt.contains(forbidden),
                "CSV leaked forbidden token `{forbidden}`"
            );
            assert!(
                !md_txt.contains(forbidden),
                "MD leaked forbidden token `{forbidden}`"
            );
        }

        // Empty-title sanitization checks
        let titles: Vec<&str> = rows[1..].iter().map(|r| r[4].as_str()).collect();
        assert!(titles.contains(&"3711590"), "titles={titles:?}");
        assert!(titles.contains(&"RJ01006720"), "titles={titles:?}");
        assert!(titles.contains(&"RA25069898"), "titles={titles:?}");
        assert!(titles.contains(&"item_abcdef12"), "titles={titles:?}");
        assert!(titles.contains(&"LaunchGame"), "titles={titles:?}");
        for t in &titles {
            assert!(!t.trim().is_empty());
            assert!(!t.contains('\\') && !t.contains('/') && !t.contains(':'));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_edit_materialized_uninstalled_entry_exports_valid_row() {
        let dir = temp_test_dir("materialized_export");
        let uninstalled = crate::catalog::UnifiedGameEntry {
            meta_key: "steam:3711590".to_string(),
            display_name: "45號電車".to_string(),
            alt_titles: Vec::new(),
            folder_name: None,
            install_status: crate::catalog::InstallStatus::Uninstalled,
            source: "Steam".to_string(),
            rj: String::new(),
            ra: String::new(),
            steam_id: "3711590".to_string(),
            release_date: "2025-05-01".to_string(),
            tags: Vec::new(),
            collections: Vec::new(),
            notes: String::new(),
            rating: None,
            last_played_ts: 0,
            added_ts: 0,
            latest_save_ts: 0,
            cover_path: None,
            installed: None,
            patch_info: None,
            store_urls: Vec::new(),
            in_curated_catalog: true,
        };

        let mut meta = MetadataMap::new();
        let entry_meta = crate::catalog::materialize_meta_from_entry(&mut meta, &uninstalled);
        entry_meta.rating = Some(4);
        entry_meta.notes = "雲端應忽略此筆記".to_string();

        let report = export_owned_catalog_safe_to(&meta, true, &dir).expect("export materialized");
        assert_eq!(report.exported_count, 1);
        assert_eq!(report.steam_count, 1);

        let csv_txt = fs::read_to_string(&report.csv_path).unwrap();
        let rows = parse_csv(&csv_txt);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][0], "steam:3711590");
        assert_eq!(rows[1][2], "3711590");
        assert_eq!(rows[1][4], "45號電車");
        assert_eq!(rows[1][5], "Steam");
        assert_eq!(rows[1][6], "2025-05-01");
        assert!(!rows[1][0].starts_with("local:"));
        assert!(!csv_txt.contains("雲端應忽略此筆記"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fail_safe_export_blocks_corrupt_metadata_and_empty_wipe() {
        let dir = temp_test_dir("fail_safe");
        let sync_sub = dir.join("sync");
        fs::create_dir_all(&sync_sub).unwrap();

        let mut populated = MetadataMap::new();
        populated.insert(
            "dlsite:RJ01673537".to_string(),
            GameMeta {
                display_name: "29歲人妻".to_string(),
                rj: "RJ01673537".to_string(),
                steam_id: "3571750".to_string(),
                source: "Steam".to_string(),
                ..Default::default()
            },
        );
        let first = export_owned_catalog_safe_to(&populated, true, &sync_sub).expect("seed export");
        let original_csv = fs::read_to_string(&first.csv_path).unwrap();
        let original_md = fs::read_to_string(&first.md_path).unwrap();

        // Case 1: Corrupt game_metadata.json -> load_metadata_checked_from returns error -> refused!
        let corrupt_meta_path = dir.join("game_metadata.json");
        fs::write(&corrupt_meta_path, b"{corrupt json").unwrap();
        let (loaded_map, err) = crate::metadata::load_metadata_checked_from(&corrupt_meta_path);
        assert!(err.is_some());
        let res_corrupt = export_owned_catalog_safe_with_meta(
            &loaded_map,
            err.is_none(),
            &sync_sub,
            &corrupt_meta_path,
        );
        assert!(res_corrupt.is_err());
        assert_eq!(fs::read_to_string(&first.csv_path).unwrap(), original_csv);
        assert_eq!(fs::read_to_string(&first.md_path).unwrap(), original_md);

        // Case 2: metadata_loaded_ok = false directly -> refused!
        let res_blocked = export_owned_catalog_safe_to(&populated, false, &sync_sub);
        assert!(res_blocked.is_err());
        assert_eq!(fs::read_to_string(&first.csv_path).unwrap(), original_csv);

        // Case 3: meta.is_empty() even with metadata_loaded_ok = true over populated CSV -> refused!
        let empty = MetadataMap::new();
        let res_empty_wipe = export_owned_catalog_safe_to(&empty, true, &sync_sub);
        assert!(res_empty_wipe.is_err());
        assert_eq!(fs::read_to_string(&first.csv_path).unwrap(), original_csv);
        assert_eq!(fs::read_to_string(&first.md_path).unwrap(), original_md);

        // Empty map into a fresh empty directory is allowed (nothing populated to wipe)
        let fresh_dir = dir.join("fresh_sync");
        fs::create_dir_all(&fresh_dir).unwrap();
        let res_fresh = export_owned_catalog_safe_to(&empty, true, &fresh_dir);
        assert!(res_fresh.is_ok());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn curated_catalog_fallback_supplements_patch_index_without_overriding_cloud_list() {
        let sync_d = temp_test_dir("curated_fallback_sync");
        let root_d = temp_test_dir("curated_fallback_root");

        // Primary Cloud patch list defines 1788100 (B + URL + notes) and 9990001 (E)
        let patch_csv = "\
steam_appid,dlsite_id,title,patch_class,patch_urls,version_notes
1788100,VJ015151,催眠學習,B,https://shiravune.com/archives/728,勿混用 GOG 版
9990001,,測試E級,E,,維持待判定
";
        fs::write(sync_d.join("steam-adult-patch-list.csv"), patch_csv).unwrap();

        // Curated list in root_d tries to list 1788100 as A (must NOT override B!) and 9990001 as B (must NOT override E!)
        // and adds 3711590 (A), 4328680 (D), plus RJ337973 -> 2409130 (A) via MD
        let curated_csv = "\
來源,標題,DLsite編號,Steam AppID,商店連結,patch分類,發售日
DLsite購買,Room2.0.5_zh-TW,RJ01006720,,https://www.dlsite.com/maniax/work/=/product_id/RJ01006720.html,,2023-04-08
Steam購買,催眠學習,VJ015151,1788100,https://store.steampowered.com/app/1788100/,A,
Steam購買,測試E級,,9990001,https://store.steampowered.com/app/9990001/,B,
Steam購買,45號電車,,3711590,https://store.steampowered.com/app/3711590/,A,
Steam購買,朋友巨乳媽媽,RJ01376875,4328680,https://store.steampowered.com/app/4328680/,D,
";
        let curated_md = "\
## Steam購買（2）

| 標題 | AppID | patch | DLsite對照 |
|---|---|---|---|
| [Heavenly Badonkers](https://store.steampowered.com/app/2409130/) | 2409130 | A | [RJ337973](https://www.dlsite.com/maniax/work/=/product_id/RJ337973.html) |
| [Dark Elf](https://store.steampowered.com/app/665180/) | 665180 | C | [RJ173356](http://www.dlsite.com/maniax/work/=/product_id/RJ173356.html) |
";
        fs::write(root_d.join("game_catalog.csv"), curated_csv).unwrap();
        fs::write(root_d.join("game_catalog.md"), curated_md).unwrap();

        let idx = CloudPatchIndex::load_from_dirs(&[sync_d.clone(), root_d.clone()]);

        // Primary Cloud list retains precedence
        let p_178 = idx.lookup("1788100", "VJ015151").expect("1788100");
        assert_eq!(p_178.patch_status, "官方補丁");
        assert_eq!(p_178.patch_urls, vec!["https://shiravune.com/archives/728"]);
        assert_eq!(p_178.version_notes, "勿混用 GOG 版");

        let p_e = idx.lookup("9990001", "").expect("9990001");
        assert_eq!(p_e.patch_status, "待判定");
        assert!(!p_e.needs_patch);

        // Curated fallback entries resolved cleanly with empty patch_urls and human-readable Traditional Chinese labels
        let p_371 = idx.lookup("3711590", "").expect("3711590");
        assert_eq!(p_371.patch_status, "不需補丁");
        assert!(!p_371.needs_patch);
        assert!(p_371.patch_urls.is_empty());

        let p_432 = idx.lookup("4328680", "RJ01376875").expect("4328680");
        assert_eq!(p_432.patch_status, "需要補丁（無可靠來源）");
        assert!(p_432.needs_patch);
        assert!(p_432.patch_urls.is_empty());

        let p_rj337 = idx.lookup("2409130", "RJ337973").expect("RJ337973");
        assert_eq!(p_rj337.patch_status, "不需補丁");
        assert!(p_rj337.patch_urls.is_empty());

        let p_665 = idx.lookup("665180", "RJ173356").expect("665180");
        assert_eq!(p_665.patch_status, "社群補丁（未驗證）");
        assert!(p_665.needs_patch);
        assert!(p_665.patch_urls.is_empty());

        // DLsite-only row without Steam crossref or patch status shouldn't pollute CloudPatchIndex
        assert!(idx.lookup("", "RJ01006720").is_none());

        // Assert no raw single-letter A/B/C/D/E appears in mapped patch statuses
        for code in ["A", "B", "C", "D", "E"] {
            let (mapped, _) = map_patch_status(code);
            assert!(!matches!(mapped.as_str(), "A" | "B" | "C" | "D" | "E"));
            assert!(!mapped.contains(code));
        }

        let _ = fs::remove_dir_all(&sync_d);
        let _ = fs::remove_dir_all(&root_d);
    }

    #[test]
    fn sanitize_fallback_title_preserves_dotted_folders_and_strips_unc_paths() {
        let dir = temp_test_dir("dotted_and_unc");
        let mut meta = MetadataMap::new();
        meta.insert(
            r"D:\Games\1room_v1.2.3a_ch".to_string(),
            GameMeta {
                rj: "RJ228027".to_string(),
                ..Default::default()
            },
        );
        meta.insert(
            r"\\Server\Share\SecretGame\Game.exe".to_string(),
            GameMeta::default(),
        );

        let report = export_owned_catalog_safe_to(&meta, true, &dir).expect("export");
        let csv_txt = fs::read_to_string(&report.csv_path).expect("read csv");
        let rows = parse_csv(&csv_txt);
        assert_eq!(rows.len(), 3);

        let titles: Vec<&str> = rows[1..].iter().map(|r| r[4].as_str()).collect();
        assert!(
            titles.contains(&"1room_v1.2.3a_ch"),
            "dotted folder version should be preserved: {titles:?}"
        );
        assert!(
            titles.contains(&"Game"),
            "UNC exe path should yield filename stem: {titles:?}"
        );
        for forbidden in [r"D:\Games", r"\\Server", "Share", "SecretGame", "Game.exe"] {
            assert!(
                !csv_txt.contains(forbidden),
                "CSV leaked path segment `{forbidden}`: {csv_txt}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fail_safe_export_preserves_malformed_csv_when_metadata_load_fails() {
        let dir = temp_test_dir("malformed_existing_csv");
        let csv_path = dir.join(OWNED_CSV_FILE);
        let malformed_bytes = b"not,a,valid,\"unclosed_quote\n\xff\xfejunk_data";
        fs::write(&csv_path, malformed_bytes).unwrap();

        let mut meta = MetadataMap::new();
        meta.insert(
            "steam:3711590".to_string(),
            GameMeta {
                display_name: "45號電車".to_string(),
                steam_id: "3711590".to_string(),
                ..Default::default()
            },
        );

        let res = export_owned_catalog_safe_to(&meta, false, &dir);
        assert!(res.is_err());
        assert_eq!(fs::read(&csv_path).unwrap(), malformed_bytes);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn curated_exact_header_schema_fallback_without_cloud_patch_list() {
        let root_d = temp_test_dir("curated_exact_schema");
        let curated_csv = "\u{FEFF}\
來源,標題,DLsite編號,Steam AppID,商店連結,patch分類,發售日
DLsite購買＋Steam購買（重複購買）,爆乳天国エンジェルビッチーズ,RJ337973,,https://www.dlsite.com/maniax/work/=/product_id/RJ337973.html,,2021-08-07
Steam購買,29歲人妻,RJ01673537,3571750,https://store.steampowered.com/app/3571750/,A,
Steam購買,催眠學習,VJ015151,1788100,https://store.steampowered.com/app/1788100/,B,
Steam購買,Dark Elf,RJ173356,665180,https://store.steampowered.com/app/665180/,C,
Steam購買,朋友巨乳媽媽,RJ01376875,4328680,https://store.steampowered.com/app/4328680/,D,
Steam購買,待判定範例,,9998881,https://store.steampowered.com/app/9998881/,E,
";
        let curated_md = "\
## DLsite購買（1）

| 編號 | 標題 | 發售日 |
|---|---|---|
| [RJ337973](https://www.dlsite.com/maniax/work/=/product_id/RJ337973.html) | 爆乳天国エンジェルビッチーズ（與 Steam 重複購買） | 2021-08-07 |

## Steam購買（2）

| 標題 | AppID | patch | DLsite對照 |
|---|---|---|---|
| [Heavenly Badonkers](https://store.steampowered.com/app/2409130/) | 2409130 | A | [RJ337973](https://www.dlsite.com/maniax/work/=/product_id/RJ337973.html) |
| [45號電車](https://store.steampowered.com/app/3711590/) | 3711590 | A | 無 |
";
        fs::write(root_d.join("game_catalog.csv"), curated_csv).unwrap();
        fs::write(root_d.join("game_catalog.md"), curated_md).unwrap();

        let idx = CloudPatchIndex::load_from_dirs(std::slice::from_ref(&root_d));

        let wife = idx.lookup("3571750", "RJ01673537").expect("3571750");
        assert_eq!(wife.patch_status, "不需補丁");
        assert!(!wife.needs_patch);
        assert!(wife.patch_urls.is_empty());

        let hypno = idx.lookup("1788100", "VJ015151").expect("1788100");
        assert_eq!(hypno.patch_status, "官方補丁");
        assert!(hypno.needs_patch);
        assert!(hypno.patch_urls.is_empty());

        let elf = idx.lookup("665180", "RJ173356").expect("665180");
        assert_eq!(elf.patch_status, "社群補丁（未驗證）");
        assert!(elf.needs_patch);

        let mom = idx.lookup("4328680", "RJ01376875").expect("4328680");
        assert_eq!(mom.patch_status, "需要補丁（無可靠來源）");
        assert!(mom.needs_patch);

        let pending = idx.lookup("9998881", "").expect("9998881");
        assert_eq!(pending.patch_status, "待判定");
        assert!(!pending.needs_patch);

        let train = idx.lookup("3711590", "").expect("3711590");
        assert_eq!(train.patch_status, "不需補丁");

        let dup = idx.lookup("2409130", "RJ337973").expect("RJ337973");
        assert_eq!(dup.patch_status, "不需補丁");
        assert!(dup.patch_urls.is_empty());

        let _ = fs::remove_dir_all(&root_d);
    }

    #[test]
    fn sync_status_persists_on_success_and_stays_unchanged_on_blocked_export() {
        let dir = temp_test_dir("sync_status");
        let status_path = dir.join(SYNC_STATUS_FILE);
        assert!(load_sync_status_from(&status_path).is_none());

        let mut meta = MetadataMap::new();
        meta.insert(
            "dlsite:RJ00001002".to_string(),
            GameMeta {
                display_name: "Test Game".to_string(),
                rj: "RJ00001002".to_string(),
                ra: "RA00001001".to_string(),
                steam_id: "3571750".to_string(),
                source: "Steam".to_string(),
                ..Default::default()
            },
        );

        let report = export_owned_catalog_safe_to(&meta, true, &dir).expect("export");
        let loaded = load_sync_status_from(&status_path).expect("sync_status.json written");
        assert!(loaded.last_export_ts > 0);
        assert_eq!(loaded.exported_count, report.exported_count);
        assert_eq!(loaded.dlsite_count, 1);
        assert_eq!(loaded.steam_count, 1);
        assert_eq!(loaded.ra_count, 1);
        assert_eq!(loaded.warnings, report.warnings);
        assert_eq!(loaded.csv_path, report.csv_path.to_string_lossy());

        // Blocked export (metadata_loaded_ok = false) must NOT overwrite sync_status.json
        let blocked = export_owned_catalog_safe_to(&MetadataMap::new(), false, &dir);
        assert!(blocked.is_err());
        let after_blocked = load_sync_status_from(&status_path).expect("status preserved");
        assert_eq!(after_blocked, loaded);

        // Corrupt sync_status.json returns None gracefully
        fs::write(&status_path, b"{bad json").unwrap();
        assert!(load_sync_status_from(&status_path).is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
