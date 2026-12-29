//! Unified Game Catalog, Curated List Parser (`game_catalog`), Reconciliation,
//! Installed/Uninstalled Isolation Guards, and 100% Offline Local Tag Engine.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::backup::app_root;
use crate::cloud_sync::{
    dlsite_url_from_id, is_safe_http_url, map_patch_status, normalize_dlsite_id, parse_csv,
    sync_dir, CloudPatchIndex, CloudPatchInfo,
};
use crate::cover_manager::{list_local_cover_hints, lookup_cover_for_unified};
use crate::error::{CheatError, CheatResult};
use crate::game_scanner::{load_catalog_path_overrides, GameEntry};
use crate::metadata::{
    default_clean_name, get_game_full_info, get_game_source_explicit, get_game_steam_id,
    materialize_meta_fields, normalize_collections, normalize_path_key, normalize_ra_code,
    normalize_rating, normalize_release_date, normalize_rj_code, normalize_steam_id,
    normalize_tags, normalize_title_key, resolve_saved_exe_path, GameMeta, MetadataMap,
};

const PLAYED_TAG: &str = "已遊玩";
const DEFAULT_CATALOG_CSV: &str = "game_catalog.csv";
const DEFAULT_CATALOG_MD: &str = "game_catalog.md";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogPaths {
    pub csv_path: Option<PathBuf>,
    pub md_path: Option<PathBuf>,
}

fn find_newest_catalog_file(dir: &Path, ext: &str) -> Option<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return None;
    };
    let mut matches: Vec<(String, PathBuf)> = Vec::new();
    let suffix = format!(".{ext}");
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

fn resolve_single_catalog_path(
    app_root_dir: &Path,
    sync_dir_path: &Path,
    override_path: Option<&Path>,
    default_filename: &str,
    ext: &str,
) -> Option<PathBuf> {
    if let Some(p) = override_path {
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    let root_exact = app_root_dir.join(default_filename);
    if root_exact.is_file() {
        return Some(root_exact);
    }
    let sync_exact = sync_dir_path.join(default_filename);
    if sync_exact.is_file() {
        return Some(sync_exact);
    }
    find_newest_catalog_file(app_root_dir, ext)
        .or_else(|| find_newest_catalog_file(sync_dir_path, ext))
}

pub fn resolve_catalog_paths(
    app_root_dir: &Path,
    sync_dir_path: &Path,
    csv_override: Option<&Path>,
    md_override: Option<&Path>,
) -> CatalogPaths {
    CatalogPaths {
        csv_path: resolve_single_catalog_path(
            app_root_dir,
            sync_dir_path,
            csv_override,
            DEFAULT_CATALOG_CSV,
            "csv",
        ),
        md_path: resolve_single_catalog_path(
            app_root_dir,
            sync_dir_path,
            md_override,
            DEFAULT_CATALOG_MD,
            "md",
        ),
    }
}

#[allow(dead_code)]
pub fn resolve_curated_catalog_paths(
    app_root_dir: &Path,
    sync_dir_path: &Path,
    csv_override: Option<&Path>,
    md_override: Option<&Path>,
) -> CatalogPaths {
    resolve_catalog_paths(app_root_dir, sync_dir_path, csv_override, md_override)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogRecord {
    pub canonical_id: String,
    pub source: String,
    pub title: String,
    pub alt_titles: Vec<String>,
    pub dlsite_id: String,
    pub steam_appid: String,
    pub ra_id: String,
    pub store_urls: Vec<(String, String)>,
    pub patch_status: String,
    pub needs_patch: bool,
    pub release_date: String,
    pub local_tags: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CatalogLoadReport {
    pub records: Vec<CatalogRecord>,
    pub csv_loaded: Option<PathBuf>,
    pub md_loaded: Option<PathBuf>,
    pub csv_rows: usize,
    pub md_rows: usize,
    pub warnings: Vec<String>,
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn opaque_catalog_slug(title: &str) -> String {
    let norm = normalize_title_key(title);
    let basis = if norm.is_empty() {
        title.trim()
    } else {
        norm.as_str()
    };
    format!("item_{:016x}", fnv1a_64(basis.as_bytes()))
}

pub fn compute_canonical_id(
    dlsite_id: &str,
    steam_appid: &str,
    ra_id: &str,
    title: &str,
) -> String {
    if !dlsite_id.is_empty() {
        format!("dlsite:{dlsite_id}")
    } else if !steam_appid.is_empty() {
        format!("steam:{steam_appid}")
    } else if !ra_id.is_empty() {
        format!("072:{ra_id}")
    } else {
        format!("catalog:{}", opaque_catalog_slug(title))
    }
}

/// Returns `true` if two sets of IDs hold conflicting non-empty DLsite IDs or Steam AppIDs.
/// Shared `ra_id` values must NEVER override distinct `rj` or `steam_id`.
pub fn ids_conflict(rj_a: &str, st_a: &str, rj_b: &str, st_b: &str) -> bool {
    (!rj_a.is_empty() && !rj_b.is_empty() && rj_a != rj_b)
        || (!st_a.is_empty() && !st_b.is_empty() && st_a != st_b)
}

fn re_md_link() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\[([^\]]+)\]\((https?://[^)\s]+)\)").expect("valid md link regex")
    })
}

fn re_steam_url_id() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)store\.steampowered\.com/app/(\d+)").expect("valid steam url id regex")
    })
}

fn re_072_url_id() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)072project\.com/.*/shop/(RA\d+)").expect("valid 072 regex"))
}

fn map_catalog_source(raw: &str, dlsite_id: &str, steam_appid: &str, ra_id: &str) -> String {
    let trimmed = raw.trim();
    let low = trimmed.to_ascii_lowercase();
    if trimmed.contains("072") {
        "072".to_string()
    } else if low.contains("dlsite") {
        "DLsite".to_string()
    } else if low.contains("steam") {
        "Steam".to_string()
    } else if !dlsite_id.is_empty() {
        "DLsite".to_string()
    } else if !steam_appid.is_empty() {
        "Steam".to_string()
    } else if !ra_id.is_empty() {
        "072".to_string()
    } else {
        "其他".to_string()
    }
}

fn is_raw_patch_code_or_status(tag: &str) -> bool {
    let t = tag.trim();
    t.eq_ignore_ascii_case("A")
        || t.eq_ignore_ascii_case("B")
        || t.eq_ignore_ascii_case("C")
        || t.eq_ignore_ascii_case("D")
        || t.eq_ignore_ascii_case("E")
        || t == PLAYED_TAG
}

fn store_url_dedup_key(url: &str) -> String {
    let trimmed = url.trim();
    let low = trimmed.to_ascii_lowercase();
    if low.contains("dlsite.com") {
        let dl = normalize_dlsite_id(trimmed);
        if !dl.is_empty() {
            return format!("dlsite:{dl}");
        }
    }
    if let Some(pos) = low.find("store.steampowered.com/app/") {
        let rest = &low[pos + "store.steampowered.com/app/".len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return format!("steam:{digits}");
        }
    }
    if low.contains("072project.com/") {
        if let Some(pos) = low.find("/shop/") {
            let rest = &low[pos + "/shop/".len()..];
            let seg: String = rest
                .chars()
                .take_while(|c| !matches!(c, '/' | '?' | '#'))
                .collect();
            if !seg.is_empty() {
                return format!("072:{seg}");
            }
        }
    }
    let without_scheme = low
        .strip_prefix("https://")
        .or_else(|| low.strip_prefix("http://"))
        .unwrap_or(&low);
    without_scheme.trim_end_matches('/').to_string()
}

fn push_store_url(urls: &mut Vec<(String, String)>, label: String, url: String) {
    let trimmed = url.trim();
    if !is_safe_http_url(trimmed) {
        return;
    }
    let new_key = store_url_dedup_key(trimmed);
    let new_label = label.trim();
    if !urls.iter().any(|(existing_lbl, existing_url)| {
        store_url_dedup_key(existing_url) == new_key
            || (!new_label.is_empty() && existing_lbl.trim().eq_ignore_ascii_case(new_label))
    }) {
        urls.push((label, trimmed.to_string()));
    }
}

fn extract_ids_and_urls_from_text(
    cell: &str,
    dlsite_id: &mut String,
    steam_appid: &mut String,
    ra_id: &mut String,
    urls: &mut Vec<(String, String)>,
) {
    for cap in re_md_link().captures_iter(cell) {
        let url = cap[2].trim();
        if dlsite_id.is_empty() {
            let dl = normalize_dlsite_id(url);
            if !dl.is_empty() {
                *dlsite_id = dl;
            } else {
                let dl_lbl = normalize_dlsite_id(&cap[1]);
                if !dl_lbl.is_empty() {
                    *dlsite_id = dl_lbl;
                }
            }
        }
        if steam_appid.is_empty() {
            if let Some(sc) = re_steam_url_id().captures(url) {
                *steam_appid = sc[1].to_string();
            }
        }
        if ra_id.is_empty() {
            if let Some(rc) = re_072_url_id().captures(url) {
                *ra_id = rc[1].to_ascii_uppercase();
            }
        }
        let label = if re_steam_url_id().is_match(url) {
            if steam_appid.is_empty() {
                "Steam".to_string()
            } else {
                format!("Steam ({steam_appid})")
            }
        } else if !normalize_dlsite_id(url).is_empty() {
            format!("DLsite ({})", normalize_dlsite_id(url))
        } else if !normalize_ra_code(url).is_empty() {
            format!("072Project ({})", normalize_ra_code(url))
        } else {
            cap[1].trim().to_string()
        };
        push_store_url(urls, label, url.to_string());
    }

    if dlsite_id.is_empty() {
        let dl = normalize_dlsite_id(cell);
        if !dl.is_empty() {
            *dlsite_id = dl;
        }
    }
    if steam_appid.is_empty() {
        if let Some(sc) = re_steam_url_id().captures(cell) {
            *steam_appid = sc[1].to_string();
        }
    }
    if ra_id.is_empty() {
        let ra = normalize_ra_code(cell);
        if !ra.is_empty() {
            *ra_id = ra;
        }
    }

    let trimmed = cell.trim();
    if is_safe_http_url(trimmed) {
        let label = if re_steam_url_id().is_match(trimmed) && !steam_appid.is_empty() {
            format!("Steam ({steam_appid})")
        } else if !dlsite_id.is_empty() && trimmed.to_ascii_lowercase().contains("dlsite") {
            format!("DLsite ({dlsite_id})")
        } else if !ra_id.is_empty() && trimmed.to_ascii_lowercase().contains("072project") {
            format!("072Project ({ra_id})")
        } else {
            "商店連結".to_string()
        };
        push_store_url(urls, label, trimmed.to_string());
    }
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

fn merge_catalog_records(records: &mut Vec<CatalogRecord>, incoming: CatalogRecord) {
    let mut match_idx: Option<usize> = None;

    if !incoming.steam_appid.is_empty() {
        match_idx = records.iter().position(|r| {
            !r.steam_appid.is_empty()
                && r.steam_appid == incoming.steam_appid
                && !ids_conflict(
                    &r.dlsite_id,
                    &r.steam_appid,
                    &incoming.dlsite_id,
                    &incoming.steam_appid,
                )
        });
    }
    if match_idx.is_none() && !incoming.dlsite_id.is_empty() {
        match_idx = records.iter().position(|r| {
            !r.dlsite_id.is_empty()
                && r.dlsite_id == incoming.dlsite_id
                && !ids_conflict(
                    &r.dlsite_id,
                    &r.steam_appid,
                    &incoming.dlsite_id,
                    &incoming.steam_appid,
                )
        });
    }
    if match_idx.is_none() && !incoming.ra_id.is_empty() {
        let ra_matches: Vec<usize> = records
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                !r.ra_id.is_empty()
                    && r.ra_id == incoming.ra_id
                    && !ids_conflict(
                        &r.dlsite_id,
                        &r.steam_appid,
                        &incoming.dlsite_id,
                        &incoming.steam_appid,
                    )
            })
            .map(|(i, _)| i)
            .collect();
        if ra_matches.len() == 1 {
            match_idx = Some(ra_matches[0]);
        }
    }

    let Some(idx) = match_idx else {
        records.push(incoming);
        return;
    };

    let existing = &mut records[idx];
    if existing.dlsite_id.is_empty() && !incoming.dlsite_id.is_empty() {
        existing.dlsite_id = incoming.dlsite_id;
    }
    if existing.steam_appid.is_empty() && !incoming.steam_appid.is_empty() {
        existing.steam_appid = incoming.steam_appid;
    }
    if existing.ra_id.is_empty() && !incoming.ra_id.is_empty() {
        existing.ra_id = incoming.ra_id;
    }
    if existing.release_date.is_empty() && !incoming.release_date.is_empty() {
        existing.release_date = incoming.release_date;
    }
    if existing.patch_status.is_empty() && !incoming.patch_status.is_empty() {
        existing.patch_status = incoming.patch_status;
        existing.needs_patch = incoming.needs_patch;
    }
    if existing.title.is_empty() && !incoming.title.is_empty() {
        existing.title = incoming.title;
    } else if !incoming.title.is_empty()
        && incoming.title != existing.title
        && !existing.alt_titles.iter().any(|t| t == &incoming.title)
    {
        existing.alt_titles.push(incoming.title);
    }
    for alt in incoming.alt_titles {
        if !alt.is_empty()
            && alt != existing.title
            && !existing.alt_titles.iter().any(|t| t == &alt)
        {
            existing.alt_titles.push(alt);
        }
    }
    for (lbl, url) in incoming.store_urls {
        push_store_url(&mut existing.store_urls, lbl, url);
    }
    if !incoming.local_tags.is_empty() {
        let mut merged_tags = existing.local_tags.clone();
        merged_tags.extend(incoming.local_tags);
        existing.local_tags = normalize_tags(merged_tags)
            .into_iter()
            .filter(|t| !is_raw_patch_code_or_status(t))
            .collect();
    }
    if existing.source == "其他" && incoming.source != "其他" {
        existing.source = incoming.source;
    }
    existing.canonical_id = compute_canonical_id(
        &existing.dlsite_id,
        &existing.steam_appid,
        &existing.ra_id,
        &existing.title,
    );
}

pub fn parse_curated_csv(txt: &str) -> Vec<CatalogRecord> {
    let rows = parse_csv(txt);
    let Some((header, body)) = rows.split_first() else {
        return Vec::new();
    };
    let col_source = find_header_col(header, &["來源", "source", "store"]);
    let col_title = find_header_col(header, &["標題", "title", "name", "遊戲名稱", "遊戲"]);
    let col_dlsite = find_header_col(
        header,
        &["dlsite編號", "dlsite_id", "rj_code", "rj", "dlsite"],
    );
    let col_steam = find_header_col(
        header,
        &["steam appid", "steam_appid", "steam_id", "appid", "steam"],
    );
    let col_ra = find_header_col(header, &["ra編號", "ra_id", "ra"]);
    let col_url = find_header_col(header, &["商店連結", "store_url", "url"]);
    let col_patch = find_header_col(
        header,
        &[
            "patch分類",
            "patch_status",
            "patch_class",
            "patch",
            "結論分類",
        ],
    );
    let col_date = find_header_col(header, &["發售日", "release_date", "發售日期"]);
    let col_tags = find_header_col(header, &["tags", "標籤", "genres", "類型"]);

    let mut records = Vec::new();
    for row in body {
        let title = col_title
            .and_then(|i| row.get(i))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let mut dlsite_id = col_dlsite
            .and_then(|i| row.get(i))
            .map(|s| normalize_dlsite_id(s))
            .unwrap_or_default();
        let mut steam_appid = col_steam
            .and_then(|i| row.get(i))
            .map(|s| normalize_steam_id(s))
            .unwrap_or_default();
        let mut ra_id = col_ra
            .and_then(|i| row.get(i))
            .map(|s| normalize_ra_code(s))
            .unwrap_or_default();
        let mut store_urls = Vec::new();

        if let Some(url_cell) = col_url.and_then(|i| row.get(i)) {
            extract_ids_and_urls_from_text(
                url_cell,
                &mut dlsite_id,
                &mut steam_appid,
                &mut ra_id,
                &mut store_urls,
            );
        }
        if title.is_empty() && dlsite_id.is_empty() && steam_appid.is_empty() && ra_id.is_empty() {
            continue;
        }
        if !dlsite_id.is_empty() {
            let dl_url = dlsite_url_from_id(&dlsite_id);
            push_store_url(&mut store_urls, format!("DLsite ({dlsite_id})"), dl_url);
        }
        if !steam_appid.is_empty() {
            push_store_url(
                &mut store_urls,
                format!("Steam ({steam_appid})"),
                format!("https://store.steampowered.com/app/{steam_appid}/"),
            );
        }
        if !ra_id.is_empty() {
            push_store_url(
                &mut store_urls,
                format!("072Project ({ra_id})"),
                format!("https://072project.com/r18/tw/shop/{ra_id}"),
            );
        }

        let raw_source = col_source
            .and_then(|i| row.get(i))
            .map(String::as_str)
            .unwrap_or("");
        let source = map_catalog_source(raw_source, &dlsite_id, &steam_appid, &ra_id);

        let raw_patch = col_patch
            .and_then(|i| row.get(i))
            .map(|s| s.trim())
            .unwrap_or("");
        let (patch_status, needs_patch) = if raw_patch.is_empty() {
            (String::new(), false)
        } else {
            map_patch_status(raw_patch)
        };

        let release_date = col_date
            .and_then(|i| row.get(i))
            .map(|s| normalize_release_date(s))
            .unwrap_or_default();

        let local_tags = col_tags
            .and_then(|i| row.get(i))
            .map(|raw| {
                let split = raw
                    .split([',', ';', '、', '/', '|'])
                    .map(|s| s.trim().to_string());
                normalize_tags(split)
                    .into_iter()
                    .filter(|t| !is_raw_patch_code_or_status(t))
                    .collect()
            })
            .unwrap_or_default();

        let canonical_id = compute_canonical_id(&dlsite_id, &steam_appid, &ra_id, &title);
        merge_catalog_records(
            &mut records,
            CatalogRecord {
                canonical_id,
                source,
                title,
                alt_titles: Vec::new(),
                dlsite_id,
                steam_appid,
                ra_id,
                store_urls,
                patch_status,
                needs_patch,
                release_date,
                local_tags,
            },
        );
    }
    records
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

fn clean_md_dlsite_title(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    for note in ["（與 Steam 重複購買）", "(與 Steam 重複購買)"] {
        if let Some(stripped) = s.strip_suffix(note) {
            s = stripped.trim().to_string();
        }
    }
    s
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MdSection {
    None,
    DLsite,
    Steam,
    P072,
}

fn parse_curated_md_with_raw_count(txt: &str) -> (Vec<CatalogRecord>, usize) {
    let src = txt.strip_prefix('\u{FEFF}').unwrap_or(txt);
    let mut section = MdSection::None;
    let mut header_seen = false;
    let mut records = Vec::new();
    let mut raw_rows = 0usize;

    for line in src.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("## ") {
            let low = heading.to_ascii_lowercase();
            section = if low.contains("dlsite") {
                MdSection::DLsite
            } else if low.contains("steam") {
                MdSection::Steam
            } else if low.contains("072") {
                MdSection::P072
            } else {
                MdSection::None
            };
            header_seen = false;
            continue;
        }
        let Some(cells) = split_md_row(trimmed) else {
            continue;
        };
        if section == MdSection::None {
            continue;
        }
        if !header_seen {
            header_seen = true;
            continue;
        }

        match section {
            MdSection::DLsite => {
                if cells.len() < 2 {
                    continue;
                }
                let mut dlsite_id = String::new();
                let mut steam_appid = String::new();
                let mut ra_id = String::new();
                let mut store_urls = Vec::new();
                extract_ids_and_urls_from_text(
                    &cells[0],
                    &mut dlsite_id,
                    &mut steam_appid,
                    &mut ra_id,
                    &mut store_urls,
                );
                let title = clean_md_dlsite_title(&cells[1]);
                let release_date = cells
                    .get(2)
                    .map(|s| normalize_release_date(s))
                    .unwrap_or_default();
                if dlsite_id.is_empty() && title.is_empty() {
                    continue;
                }
                if !dlsite_id.is_empty() {
                    push_store_url(
                        &mut store_urls,
                        format!("DLsite ({dlsite_id})"),
                        dlsite_url_from_id(&dlsite_id),
                    );
                }
                raw_rows += 1;
                let canonical_id = compute_canonical_id(&dlsite_id, &steam_appid, &ra_id, &title);
                merge_catalog_records(
                    &mut records,
                    CatalogRecord {
                        canonical_id,
                        source: "DLsite".to_string(),
                        title,
                        alt_titles: Vec::new(),
                        dlsite_id,
                        steam_appid,
                        ra_id,
                        store_urls,
                        patch_status: String::new(),
                        needs_patch: false,
                        release_date,
                        local_tags: Vec::new(),
                    },
                );
            }
            MdSection::Steam => {
                if cells.len() < 3 {
                    continue;
                }
                let mut store_urls = Vec::new();
                let mut dlsite_id = String::new();
                let mut steam_appid = String::new();
                let mut ra_id = String::new();

                let title = if let Some(cap) = re_md_link().captures(&cells[0]) {
                    let t = cap[1].trim().to_string();
                    extract_ids_and_urls_from_text(
                        &cells[0],
                        &mut dlsite_id,
                        &mut steam_appid,
                        &mut ra_id,
                        &mut store_urls,
                    );
                    t
                } else {
                    cells[0].trim().to_string()
                };

                let cell_appid = normalize_steam_id(&cells[1]);
                if !cell_appid.is_empty() {
                    steam_appid = cell_appid;
                }
                if !steam_appid.is_empty() {
                    push_store_url(
                        &mut store_urls,
                        format!("Steam ({steam_appid})"),
                        format!("https://store.steampowered.com/app/{steam_appid}/"),
                    );
                }

                let raw_patch = cells[2].trim();
                let (patch_status, needs_patch) = if raw_patch.is_empty() {
                    (String::new(), false)
                } else {
                    map_patch_status(raw_patch)
                };

                if let Some(dl_cell) = cells.get(3) {
                    let dl_trimmed = dl_cell.trim();
                    if dl_trimmed != "無" && !dl_trimmed.is_empty() {
                        extract_ids_and_urls_from_text(
                            dl_trimmed,
                            &mut dlsite_id,
                            &mut steam_appid,
                            &mut ra_id,
                            &mut store_urls,
                        );
                    }
                }
                if !dlsite_id.is_empty() {
                    push_store_url(
                        &mut store_urls,
                        format!("DLsite ({dlsite_id})"),
                        dlsite_url_from_id(&dlsite_id),
                    );
                }

                if steam_appid.is_empty() && dlsite_id.is_empty() && title.is_empty() {
                    continue;
                }
                raw_rows += 1;
                let source = if !steam_appid.is_empty() {
                    "Steam".to_string()
                } else {
                    "DLsite".to_string()
                };
                let canonical_id = compute_canonical_id(&dlsite_id, &steam_appid, &ra_id, &title);
                merge_catalog_records(
                    &mut records,
                    CatalogRecord {
                        canonical_id,
                        source,
                        title,
                        alt_titles: Vec::new(),
                        dlsite_id,
                        steam_appid,
                        ra_id,
                        store_urls,
                        patch_status,
                        needs_patch,
                        release_date: String::new(),
                        local_tags: Vec::new(),
                    },
                );
            }
            MdSection::P072 => {
                if cells.len() < 2 {
                    continue;
                }
                let mut dlsite_id = String::new();
                let mut steam_appid = String::new();
                let mut ra_id = String::new();
                let mut store_urls = Vec::new();
                extract_ids_and_urls_from_text(
                    &cells[0],
                    &mut dlsite_id,
                    &mut steam_appid,
                    &mut ra_id,
                    &mut store_urls,
                );
                let title = cells[1].trim().to_string();
                let release_date = cells
                    .get(2)
                    .map(|s| normalize_release_date(s))
                    .unwrap_or_default();
                if ra_id.is_empty() && title.is_empty() {
                    continue;
                }
                raw_rows += 1;
                let canonical_id = compute_canonical_id(&dlsite_id, &steam_appid, &ra_id, &title);
                merge_catalog_records(
                    &mut records,
                    CatalogRecord {
                        canonical_id,
                        source: "072".to_string(),
                        title,
                        alt_titles: Vec::new(),
                        dlsite_id,
                        steam_appid,
                        ra_id,
                        store_urls,
                        patch_status: String::new(),
                        needs_patch: false,
                        release_date,
                        local_tags: Vec::new(),
                    },
                );
            }
            MdSection::None => {}
        }
    }
    (records, raw_rows)
}

#[allow(dead_code)]
pub fn parse_curated_md(txt: &str) -> Vec<CatalogRecord> {
    parse_curated_md_with_raw_count(txt).0
}

pub fn load_curated_catalog_from_paths(paths: &CatalogPaths) -> CatalogLoadReport {
    let mut report = CatalogLoadReport::default();

    if let Some(csv_p) = &paths.csv_path {
        match fs::read_to_string(csv_p) {
            Ok(txt) => {
                let parsed = parse_curated_csv(&txt);
                report.csv_rows = parsed.len();
                for rec in parsed {
                    merge_catalog_records(&mut report.records, rec);
                }
                report.csv_loaded = Some(csv_p.clone());
            }
            Err(e) => {
                report
                    .warnings
                    .push(format!("無法讀取清單 CSV ({}): {e}", csv_p.display()));
            }
        }
    }

    if let Some(md_p) = &paths.md_path {
        match fs::read_to_string(md_p) {
            Ok(txt) => {
                let (parsed, raw_rows) = parse_curated_md_with_raw_count(&txt);
                report.md_rows = raw_rows;
                for rec in parsed {
                    merge_catalog_records(&mut report.records, rec);
                }
                report.md_loaded = Some(md_p.clone());
            }
            Err(e) => {
                report
                    .warnings
                    .push(format!("無法讀取清單 MD ({}): {e}", md_p.display()));
            }
        }
    }

    report
}

#[allow(dead_code)]
pub fn load_curated_catalog() -> CatalogLoadReport {
    let (csv_override, md_override) = load_catalog_path_overrides();
    let paths = resolve_catalog_paths(
        &app_root(),
        &sync_dir(),
        csv_override.as_deref(),
        md_override.as_deref(),
    );
    load_curated_catalog_from_paths(&paths)
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallStatus {
    Installed,
    Uninstalled,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallFilter {
    All,
    Installed,
    Uninstalled,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct UnifiedGameEntry {
    pub meta_key: String,
    pub display_name: String,
    pub alt_titles: Vec<String>,
    pub folder_name: Option<String>,
    pub install_status: InstallStatus,
    pub source: String,
    pub rj: String,
    pub ra: String,
    pub steam_id: String,
    pub release_date: String,
    pub tags: Vec<String>,
    pub collections: Vec<String>,
    pub notes: String,
    pub rating: Option<u8>,
    pub last_played_ts: u64,
    pub added_ts: u64,
    pub latest_save_ts: u64,
    pub cover_path: Option<PathBuf>,
    pub installed: Option<GameEntry>,
    pub patch_info: Option<CloudPatchInfo>,
    pub store_urls: Vec<(String, String)>,
    pub in_curated_catalog: bool,
}

#[allow(dead_code)]
pub fn materialize_meta_from_entry<'a>(
    meta: &'a mut MetadataMap,
    entry: &UnifiedGameEntry,
) -> &'a mut GameMeta {
    let m = meta.entry(entry.meta_key.clone()).or_default();
    materialize_meta_fields(
        m,
        &entry.display_name,
        &entry.rj,
        &entry.ra,
        &entry.steam_id,
        &entry.source,
        &entry.release_date,
    );
    m
}

#[allow(dead_code)]
struct MetaIndexItem<'a> {
    key: &'a str,
    meta: &'a GameMeta,
    norm_rj: String,
    norm_ra: String,
    norm_steam: String,
    norm_install_path: String,
    norm_title: String,
    is_synthetic: bool,
    consumed: bool,
}

#[allow(dead_code)]
fn is_synthetic_key(key: &str) -> bool {
    key.starts_with("dlsite:")
        || key.starts_with("steam:")
        || key.starts_with("072:")
        || key.starts_with("catalog:")
}

#[allow(dead_code)]
fn find_catalog_match_for_ids(
    catalog: &[CatalogRecord],
    rj: &str,
    ra: &str,
    steam_id: &str,
    title_key: &str,
    consumed_catalog: Option<&[bool]>,
) -> Option<usize> {
    let is_avail = |i: usize| consumed_catalog.is_none_or(|c| !c[i]);

    // 1. Steam AppID
    if !steam_id.is_empty() {
        if let Some(idx) = catalog.iter().enumerate().position(|(i, rec)| {
            is_avail(i)
                && !rec.steam_appid.is_empty()
                && rec.steam_appid == steam_id
                && !ids_conflict(rj, steam_id, &rec.dlsite_id, &rec.steam_appid)
        }) {
            return Some(idx);
        }
    }

    // 2. DLsite ID
    if !rj.is_empty() {
        if let Some(idx) = catalog.iter().enumerate().position(|(i, rec)| {
            is_avail(i)
                && !rec.dlsite_id.is_empty()
                && rec.dlsite_id == rj
                && !ids_conflict(rj, steam_id, &rec.dlsite_id, &rec.steam_appid)
        }) {
            return Some(idx);
        }
    }

    // 3. 072 RA ID (only if non-conflicting and unique among unconsumed matches)
    if !ra.is_empty() {
        let ra_hits: Vec<usize> = catalog
            .iter()
            .enumerate()
            .filter(|(i, rec)| {
                is_avail(*i)
                    && !rec.ra_id.is_empty()
                    && rec.ra_id == ra
                    && !ids_conflict(rj, steam_id, &rec.dlsite_id, &rec.steam_appid)
                    && (rj.is_empty() || rec.dlsite_id.is_empty() || rj == rec.dlsite_id)
                    && (steam_id.is_empty()
                        || rec.steam_appid.is_empty()
                        || steam_id == rec.steam_appid)
            })
            .map(|(i, _)| i)
            .collect();
        if ra_hits.len() == 1 {
            return Some(ra_hits[0]);
        }
    }

    // 4. Normalized title key (only if !ids_conflict and no conflicting ra_id)
    if !title_key.is_empty() {
        let title_hits: Vec<usize> = catalog
            .iter()
            .enumerate()
            .filter(|(i, rec)| {
                if !is_avail(*i) || ids_conflict(rj, steam_id, &rec.dlsite_id, &rec.steam_appid) {
                    return false;
                }
                if !ra.is_empty() && !rec.ra_id.is_empty() && ra != rec.ra_id {
                    return false;
                }
                normalize_title_key(&rec.title) == title_key
                    || rec
                        .alt_titles
                        .iter()
                        .any(|alt| normalize_title_key(alt) == title_key)
            })
            .map(|(i, _)| i)
            .collect();
        if title_hits.len() == 1 {
            return Some(title_hits[0]);
        }
    }

    None
}

#[allow(dead_code)]
fn find_synthetic_meta_adoption(
    meta_items: &[MetaIndexItem<'_>],
    probe_rj: &str,
    probe_ra: &str,
    probe_steam: &str,
    probe_title: &str,
) -> Option<usize> {
    let eligible = |item: &MetaIndexItem<'_>| -> bool {
        !item.consumed
            && item.is_synthetic
            && item.meta.install_path.trim().is_empty()
            && !ids_conflict(probe_rj, probe_steam, &item.norm_rj, &item.norm_steam)
    };

    if !probe_steam.is_empty() {
        let hits: Vec<usize> = meta_items
            .iter()
            .enumerate()
            .filter(|(_, item)| eligible(item) && item.norm_steam == probe_steam)
            .map(|(i, _)| i)
            .collect();
        if hits.len() == 1 {
            return Some(hits[0]);
        }
    }

    if !probe_rj.is_empty() {
        let hits: Vec<usize> = meta_items
            .iter()
            .enumerate()
            .filter(|(_, item)| eligible(item) && item.norm_rj == probe_rj)
            .map(|(i, _)| i)
            .collect();
        if hits.len() == 1 {
            return Some(hits[0]);
        }
    }

    if !probe_ra.is_empty() {
        let hits: Vec<usize> = meta_items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                eligible(item)
                    && item.norm_ra == probe_ra
                    && ((probe_rj == item.norm_rj && probe_steam == item.norm_steam)
                        || (!probe_title.is_empty() && item.norm_title == probe_title))
            })
            .map(|(i, _)| i)
            .collect();
        if hits.len() == 1 {
            return Some(hits[0]);
        }
    }

    if !probe_title.is_empty() {
        let hits: Vec<usize> = meta_items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                eligible(item)
                    && (probe_ra.is_empty() || item.norm_ra.is_empty() || probe_ra == item.norm_ra)
                    && item.norm_title == probe_title
            })
            .map(|(i, _)| i)
            .collect();
        if hits.len() == 1 {
            return Some(hits[0]);
        }
    }

    None
}

#[allow(dead_code)]
fn build_store_urls_for_entry(
    rj: &str,
    ra: &str,
    steam_id: &str,
    source: &str,
    display_name: &str,
    catalog_urls: &[(String, String)],
) -> Vec<(String, String)> {
    let mut urls = Vec::new();
    if !rj.is_empty() {
        push_store_url(&mut urls, format!("DLsite ({rj})"), dlsite_url_from_id(rj));
    }
    if !ra.is_empty() {
        push_store_url(
            &mut urls,
            format!("072Project ({ra})"),
            format!("https://072project.com/r18/tw/shop/{ra}"),
        );
    }
    if !steam_id.is_empty() {
        push_store_url(
            &mut urls,
            format!("Steam ({steam_id})"),
            format!("https://store.steampowered.com/app/{steam_id}/"),
        );
    }
    for (lbl, u) in catalog_urls {
        push_store_url(&mut urls, lbl.clone(), u.clone());
    }
    if urls.is_empty() && source == "Steam" && !display_name.trim().is_empty() {
        let q = crate::metadata::url_encode_query_component(display_name.trim());
        push_store_url(
            &mut urls,
            "Steam 搜尋".to_string(),
            format!("https://store.steampowered.com/search/?term={q}"),
        );
    }
    urls
}

#[allow(dead_code)]
fn resolve_patch_info_for_entry(
    patch_index: &CloudPatchIndex,
    steam_id: &str,
    rj: &str,
    display_name: &str,
    catalog_rec: Option<&CatalogRecord>,
) -> Option<CloudPatchInfo> {
    if let Some(cloud_info) = patch_index.lookup(steam_id, rj) {
        let mut cloned = cloud_info.clone();
        if cloned.patch_status.is_empty() {
            if let Some(rec) = catalog_rec {
                if !rec.patch_status.is_empty() {
                    cloned.patch_status = rec.patch_status.clone();
                    cloned.needs_patch = rec.needs_patch;
                }
            }
        }
        return Some(cloned);
    }
    if let Some(rec) = catalog_rec {
        if !rec.patch_status.is_empty() {
            return Some(CloudPatchInfo {
                steam_appid: steam_id.to_string(),
                dlsite_id: rj.to_string(),
                title: display_name.to_string(),
                patch_status: rec.patch_status.clone(),
                needs_patch: rec.needs_patch,
                patch_urls: Vec::new(),
                version_notes: String::new(),
            });
        }
    }
    None
}

#[allow(dead_code)]
fn infer_source_str(
    explicit: &str,
    folder_name: Option<&str>,
    rj: &str,
    ra: &str,
    steam_id: &str,
    catalog_source: Option<&str>,
) -> String {
    match explicit.trim() {
        "DLsite" => return "DLsite".to_string(),
        "Steam" => return "Steam".to_string(),
        "072" => return "072".to_string(),
        "其他" => return "其他".to_string(),
        _ => {}
    }
    if let Some(cs) = catalog_source {
        if matches!(cs, "DLsite" | "Steam" | "072") {
            return cs.to_string();
        }
    }
    let low = folder_name.unwrap_or("").to_ascii_lowercase();
    if !steam_id.is_empty() {
        return "Steam".to_string();
    }
    if !ra.is_empty() || low.contains("072") {
        return "072".to_string();
    }
    if !rj.is_empty() || low.contains("dlsite") {
        return "DLsite".to_string();
    }
    "其他".to_string()
}

#[allow(dead_code)]
pub fn reconcile_library(
    installed_games: &[GameEntry],
    catalog: &[CatalogRecord],
    metadata: &MetadataMap,
    cover_index: &HashMap<String, PathBuf>,
    patch_index: &CloudPatchIndex,
) -> Vec<UnifiedGameEntry> {
    let mut meta_items: Vec<MetaIndexItem<'_>> = metadata
        .iter()
        .map(|(k, m)| {
            let (dn, rj_full, ra_full) = get_game_full_info(k, metadata);
            let norm_rj = normalize_rj_code(&rj_full);
            let norm_ra = normalize_ra_code(&ra_full);
            let norm_steam = get_game_steam_id(k, metadata);
            let norm_install_path = normalize_path_key(Path::new(&m.install_path));
            let norm_title = normalize_title_key(&dn);
            MetaIndexItem {
                key: k.as_str(),
                meta: m,
                norm_rj,
                norm_ra,
                norm_steam,
                norm_install_path,
                norm_title,
                is_synthetic: is_synthetic_key(k),
                consumed: false,
            }
        })
        .collect();

    let mut consumed_catalog = vec![false; catalog.len()];
    let mut unified = Vec::with_capacity(installed_games.len() + catalog.len());
    let mut installed_ids_for_suppression: Vec<(String, String)> = Vec::new();

    // First pass for installed games: match explicit `install_path` FIRST so a stale key equal to
    // `game.name` cannot hijack a directory explicitly bound under a canonical key (e.g. `steam:3711590`).
    let mut claimed_meta_indices: Vec<Option<usize>> = vec![None; installed_games.len()];
    for (gi, game) in installed_games.iter().enumerate() {
        let game_norm_path = normalize_path_key(&game.folder);
        if !game_norm_path.is_empty() {
            if let Some(mi) = meta_items.iter().position(|item| {
                !item.consumed
                    && !item.norm_install_path.is_empty()
                    && item.norm_install_path == game_norm_path
            }) {
                meta_items[mi].consumed = true;
                claimed_meta_indices[gi] = Some(mi);
            }
        }
    }
    for (gi, game) in installed_games.iter().enumerate() {
        if claimed_meta_indices[gi].is_some() {
            continue;
        }
        let game_norm_path = normalize_path_key(&game.folder);
        if let Some(mi) = meta_items.iter().position(|item| {
            !item.consumed
                && item.key == game.name
                && (item.norm_install_path.is_empty() || item.norm_install_path == game_norm_path)
        }) {
            meta_items[mi].consumed = true;
            claimed_meta_indices[gi] = Some(mi);
        }
    }

    // Second pass for installed games: synthetic meta_key adoption & catalog matching
    for (gi, game) in installed_games.iter().enumerate() {
        let mut mi_opt = claimed_meta_indices[gi];

        if mi_opt.is_none() {
            let folder_rj = normalize_rj_code(&game.name);
            let folder_ra = normalize_ra_code(&game.name);
            let folder_title = normalize_title_key(&default_clean_name(&game.name));
            let probe_cat = find_catalog_match_for_ids(
                catalog,
                &folder_rj,
                &folder_ra,
                "",
                &folder_title,
                None,
            );
            let (probe_rj, probe_ra, probe_steam) = if let Some(ci) = probe_cat {
                let rec = &catalog[ci];
                (
                    if folder_rj.is_empty() {
                        rec.dlsite_id.clone()
                    } else {
                        folder_rj
                    },
                    if folder_ra.is_empty() {
                        rec.ra_id.clone()
                    } else {
                        folder_ra
                    },
                    rec.steam_appid.clone(),
                )
            } else {
                (folder_rj, folder_ra, String::new())
            };

            if let Some(adopted_mi) = find_synthetic_meta_adoption(
                &meta_items,
                &probe_rj,
                &probe_ra,
                &probe_steam,
                &folder_title,
            ) {
                meta_items[adopted_mi].consumed = true;
                mi_opt = Some(adopted_mi);
            }
        }

        let (meta_key, meta_ref, mut rj, mut ra, mut steam_id, mut display_name) =
            if let Some(mi) = mi_opt {
                let item = &meta_items[mi];
                let explicit_dn = item.meta.display_name.trim().to_string();
                let mut rj_val = item.norm_rj.clone();
                if rj_val.is_empty() {
                    rj_val = normalize_rj_code(&game.name);
                }
                let mut ra_val = item.norm_ra.clone();
                if ra_val.is_empty() {
                    ra_val = normalize_ra_code(&game.name);
                }
                (
                    item.key.to_string(),
                    Some(item.meta),
                    rj_val,
                    ra_val,
                    item.norm_steam.clone(),
                    explicit_dn,
                )
            } else {
                (
                    game.name.clone(),
                    None,
                    normalize_rj_code(&game.name),
                    normalize_ra_code(&game.name),
                    String::new(),
                    String::new(),
                )
            };

        let title_probe = if !display_name.is_empty() {
            normalize_title_key(&display_name)
        } else {
            normalize_title_key(&default_clean_name(&game.name))
        };

        // Match unconsumed catalog record first; fall back to any matching catalog record for shared variants
        let cat_idx = find_catalog_match_for_ids(
            catalog,
            &rj,
            &ra,
            &steam_id,
            &title_probe,
            Some(&consumed_catalog),
        )
        .or_else(|| find_catalog_match_for_ids(catalog, &rj, &ra, &steam_id, &title_probe, None));

        let cat_rec = cat_idx.map(|ci| {
            consumed_catalog[ci] = true;
            &catalog[ci]
        });

        if let Some(rec) = cat_rec {
            if rj.is_empty() && !rec.dlsite_id.is_empty() {
                rj = rec.dlsite_id.clone();
            }
            if ra.is_empty() && !rec.ra_id.is_empty() {
                ra = rec.ra_id.clone();
            }
            if steam_id.is_empty() && !rec.steam_appid.is_empty() {
                steam_id = rec.steam_appid.clone();
            }
        }

        if display_name.is_empty() {
            if let Some(rec) = cat_rec {
                if !rec.title.is_empty() {
                    display_name = rec.title.clone();
                }
            }
            if display_name.is_empty() {
                display_name = default_clean_name(&game.name);
            }
        }

        let mut alt_titles = Vec::new();
        if let Some(rec) = cat_rec {
            if !rec.title.is_empty() && rec.title != display_name {
                alt_titles.push(rec.title.clone());
            }
            for alt in &rec.alt_titles {
                if !alt.is_empty() && alt != &display_name && !alt_titles.contains(alt) {
                    alt_titles.push(alt.clone());
                }
            }
        }

        let explicit_source = meta_ref.map(|m| m.source.trim()).unwrap_or("");
        let source = infer_source_str(
            explicit_source,
            Some(&game.name),
            &rj,
            &ra,
            &steam_id,
            cat_rec.map(|r| r.source.as_str()),
        );

        let release_date = meta_ref
            .map(|m| normalize_release_date(&m.release_date))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                cat_rec
                    .map(|r| r.release_date.clone())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default();

        let tags = meta_ref
            .map(|m| normalize_tags(m.tags.clone()))
            .unwrap_or_default();
        let collections = meta_ref
            .map(|m| normalize_collections(m.collections.clone()))
            .unwrap_or_default();
        let notes = meta_ref.map(|m| m.notes.clone()).unwrap_or_default();
        let rating = meta_ref.and_then(|m| normalize_rating(m.rating));
        let last_played_ts = meta_ref.map(|m| m.last_played_ts).unwrap_or(0);
        let custom_cover = meta_ref.map(|m| m.custom_cover.as_str()).unwrap_or("");

        let mut installed_entry = game.clone();
        if let Some(saved_exe) = resolve_saved_exe_path(&meta_key, &game.folder, metadata) {
            installed_entry.exe_path = Some(saved_exe);
        }

        let cover_path = lookup_cover_for_unified(
            cover_index,
            &meta_key,
            custom_cover,
            Some(&game.name),
            &rj,
            &ra,
            &steam_id,
        )
        .or_else(|| game.cover_path.clone());

        let store_urls = build_store_urls_for_entry(
            &rj,
            &ra,
            &steam_id,
            &source,
            &display_name,
            cat_rec.map(|r| r.store_urls.as_slice()).unwrap_or(&[]),
        );
        let patch_info =
            resolve_patch_info_for_entry(patch_index, &steam_id, &rj, &display_name, cat_rec);

        if !rj.is_empty() || !steam_id.is_empty() {
            installed_ids_for_suppression.push((rj.clone(), steam_id.clone()));
        }

        unified.push(UnifiedGameEntry {
            meta_key,
            display_name,
            alt_titles,
            folder_name: Some(game.name.clone()),
            install_status: InstallStatus::Installed,
            source,
            rj,
            ra,
            steam_id,
            release_date,
            tags,
            collections,
            notes,
            rating,
            last_played_ts,
            added_ts: game.added_ts,
            latest_save_ts: game.latest_save_ts,
            cover_path,
            installed: Some(installed_entry),
            patch_info,
            store_urls,
            in_curated_catalog: cat_rec.is_some(),
        });
    }

    // Suppress stale unconsumed metadata entries ONLY if they match an installed entry on `rj` or `steam_id`
    // without conflict (NEVER suppress by `ra_id` alone so shared RA00001001 siblings remain visible!).
    for item in &mut meta_items {
        if item.consumed {
            continue;
        }
        let matches_installed = installed_ids_for_suppression
            .iter()
            .any(|(inst_rj, inst_st)| {
                if ids_conflict(inst_rj, inst_st, &item.norm_rj, &item.norm_steam) {
                    return false;
                }
                (!inst_rj.is_empty() && !item.norm_rj.is_empty() && inst_rj == &item.norm_rj)
                    || (!inst_st.is_empty()
                        && !item.norm_steam.is_empty()
                        && inst_st == &item.norm_steam)
            });
        if matches_installed {
            item.consumed = true;
        }
    }

    // Step 3: Remaining unconsumed catalog records -> Uninstalled entries
    for (ci, rec) in catalog.iter().enumerate() {
        if consumed_catalog[ci] {
            continue;
        }

        // Look up unconsumed metadata matching canonical_id, steam_id, rj, or unique ra
        let mi_opt = meta_items
            .iter()
            .position(|item| !item.consumed && item.key == rec.canonical_id)
            .or_else(|| {
                if rec.steam_appid.is_empty() {
                    None
                } else {
                    meta_items.iter().position(|item| {
                        !item.consumed
                            && !item.norm_steam.is_empty()
                            && item.norm_steam == rec.steam_appid
                            && !ids_conflict(
                                &rec.dlsite_id,
                                &rec.steam_appid,
                                &item.norm_rj,
                                &item.norm_steam,
                            )
                    })
                }
            })
            .or_else(|| {
                if rec.dlsite_id.is_empty() {
                    None
                } else {
                    meta_items.iter().position(|item| {
                        !item.consumed
                            && !item.norm_rj.is_empty()
                            && item.norm_rj == rec.dlsite_id
                            && !ids_conflict(
                                &rec.dlsite_id,
                                &rec.steam_appid,
                                &item.norm_rj,
                                &item.norm_steam,
                            )
                    })
                }
            })
            .or_else(|| {
                if rec.ra_id.is_empty() {
                    None
                } else {
                    let hits: Vec<usize> = meta_items
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| {
                            !item.consumed
                                && !item.norm_ra.is_empty()
                                && item.norm_ra == rec.ra_id
                                && !ids_conflict(
                                    &rec.dlsite_id,
                                    &rec.steam_appid,
                                    &item.norm_rj,
                                    &item.norm_steam,
                                )
                                && (rec.dlsite_id.is_empty() || item.norm_rj.is_empty())
                                && (rec.steam_appid.is_empty() || item.norm_steam.is_empty())
                        })
                        .map(|(i, _)| i)
                        .collect();
                    (hits.len() == 1).then(|| hits[0])
                }
            });

        let (meta_key, meta_ref) = if let Some(mi) = mi_opt {
            meta_items[mi].consumed = true;
            (meta_items[mi].key.to_string(), Some(meta_items[mi].meta))
        } else {
            (rec.canonical_id.clone(), None)
        };

        let display_name = meta_ref
            .map(|m| m.display_name.trim())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| rec.title.clone());

        let mut alt_titles = Vec::new();
        if !rec.title.is_empty() && rec.title != display_name {
            alt_titles.push(rec.title.clone());
        }
        for alt in &rec.alt_titles {
            if !alt.is_empty() && alt != &display_name && !alt_titles.contains(alt) {
                alt_titles.push(alt.clone());
            }
        }

        let rj = meta_ref
            .map(|m| normalize_rj_code(&m.rj))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| rec.dlsite_id.clone());
        let ra = meta_ref
            .map(|m| normalize_ra_code(&m.ra))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| rec.ra_id.clone());
        let steam_id = meta_ref
            .map(|m| normalize_steam_id(&m.steam_id))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| rec.steam_appid.clone());

        let explicit_source = meta_ref.map(|m| m.source.trim()).unwrap_or("");
        let source = infer_source_str(
            explicit_source,
            None,
            &rj,
            &ra,
            &steam_id,
            Some(rec.source.as_str()),
        );
        let release_date = meta_ref
            .map(|m| normalize_release_date(&m.release_date))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| rec.release_date.clone());

        let tags = meta_ref
            .map(|m| normalize_tags(m.tags.clone()))
            .unwrap_or_default();
        let collections = meta_ref
            .map(|m| normalize_collections(m.collections.clone()))
            .unwrap_or_default();
        let notes = meta_ref.map(|m| m.notes.clone()).unwrap_or_default();
        let rating = meta_ref.and_then(|m| normalize_rating(m.rating));
        let last_played_ts = meta_ref.map(|m| m.last_played_ts).unwrap_or(0);
        let custom_cover = meta_ref.map(|m| m.custom_cover.as_str()).unwrap_or("");

        let cover_path = lookup_cover_for_unified(
            cover_index,
            &meta_key,
            custom_cover,
            None,
            &rj,
            &ra,
            &steam_id,
        );
        let store_urls = build_store_urls_for_entry(
            &rj,
            &ra,
            &steam_id,
            &source,
            &display_name,
            &rec.store_urls,
        );
        let patch_info =
            resolve_patch_info_for_entry(patch_index, &steam_id, &rj, &display_name, Some(rec));

        unified.push(UnifiedGameEntry {
            meta_key,
            display_name,
            alt_titles,
            folder_name: None,
            install_status: InstallStatus::Uninstalled,
            source,
            rj,
            ra,
            steam_id,
            release_date,
            tags,
            collections,
            notes,
            rating,
            last_played_ts,
            added_ts: 0,
            latest_save_ts: 0,
            cover_path,
            installed: None,
            patch_info,
            store_urls,
            in_curated_catalog: true,
        });
    }

    // Step 4: Remaining unconsumed metadata entries (not on disk and not in catalog)
    for item in meta_items {
        if item.consumed {
            continue;
        }
        let display_name = {
            let dn = item.meta.display_name.trim();
            if dn.is_empty() {
                default_clean_name(item.key)
            } else {
                dn.to_string()
            }
        };
        let explicit_source = get_game_source_explicit(item.key, metadata);
        let source = infer_source_str(
            &explicit_source,
            Some(item.key),
            &item.norm_rj,
            &item.norm_ra,
            &item.norm_steam,
            None,
        );
        let release_date = normalize_release_date(&item.meta.release_date);
        let tags = normalize_tags(item.meta.tags.clone());
        let collections = normalize_collections(item.meta.collections.clone());
        let notes = item.meta.notes.clone();
        let rating = normalize_rating(item.meta.rating);
        let last_played_ts = item.meta.last_played_ts;
        let cover_path = lookup_cover_for_unified(
            cover_index,
            item.key,
            &item.meta.custom_cover,
            None,
            &item.norm_rj,
            &item.norm_ra,
            &item.norm_steam,
        );
        let store_urls = build_store_urls_for_entry(
            &item.norm_rj,
            &item.norm_ra,
            &item.norm_steam,
            &source,
            &display_name,
            &[],
        );
        let patch_info = resolve_patch_info_for_entry(
            patch_index,
            &item.norm_steam,
            &item.norm_rj,
            &display_name,
            None,
        );

        unified.push(UnifiedGameEntry {
            meta_key: item.key.to_string(),
            display_name,
            alt_titles: Vec::new(),
            folder_name: None,
            install_status: InstallStatus::Uninstalled,
            source,
            rj: item.norm_rj,
            ra: item.norm_ra,
            steam_id: item.norm_steam,
            release_date,
            tags,
            collections,
            notes,
            rating,
            last_played_ts,
            added_ts: 0,
            latest_save_ts: 0,
            cover_path,
            installed: None,
            patch_info,
            store_urls,
            in_curated_catalog: false,
        });
    }

    unified
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameAction {
    ViewDatabaseInfo,
    EditMetadata,
    EditTags,
    AcquireLocalTags,
    OpenStoreLink,
    BindLocalInstall,
    LaunchGame,
    OpenGameFolder,
    LiveHookCheat,
    SaveManager,
    MemoryScanner,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameCapabilities {
    pub is_installed: bool,
    pub can_view_db_info: bool,
    pub can_edit_metadata: bool,
    pub can_edit_tags: bool,
    pub can_acquire_local_tags: bool,
    pub can_open_store_link: bool,
    pub can_bind_install: bool,
    pub can_launch: bool,
    pub can_open_folder: bool,
    pub can_live_hook: bool,
    pub can_manage_saves: bool,
    pub can_memory_scan: bool,
}

#[allow(dead_code)]
pub fn capabilities_for(entry: &UnifiedGameEntry) -> GameCapabilities {
    let is_installed = entry.install_status == InstallStatus::Installed
        && entry.installed.as_ref().is_some_and(|g| g.folder.is_dir());
    GameCapabilities {
        is_installed,
        can_view_db_info: true,
        can_edit_metadata: true,
        can_edit_tags: true,
        can_acquire_local_tags: true,
        can_open_store_link: !entry.store_urls.is_empty(),
        can_bind_install: true,
        can_launch: is_installed,
        can_open_folder: is_installed,
        can_live_hook: is_installed,
        can_manage_saves: is_installed,
        can_memory_scan: is_installed,
    }
}

#[allow(dead_code)]
pub fn can_perform_action(entry: &UnifiedGameEntry, action: GameAction) -> bool {
    let caps = capabilities_for(entry);
    match action {
        GameAction::ViewDatabaseInfo => caps.can_view_db_info,
        GameAction::EditMetadata => caps.can_edit_metadata,
        GameAction::EditTags => caps.can_edit_tags,
        GameAction::AcquireLocalTags => caps.can_acquire_local_tags,
        GameAction::OpenStoreLink => caps.can_open_store_link,
        GameAction::BindLocalInstall => caps.can_bind_install,
        GameAction::LaunchGame => caps.can_launch,
        GameAction::OpenGameFolder => caps.can_open_folder,
        GameAction::LiveHookCheat => caps.can_live_hook,
        GameAction::SaveManager => caps.can_manage_saves,
        GameAction::MemoryScanner => caps.can_memory_scan,
    }
}

#[allow(dead_code)]
pub fn guard_action(entry: &UnifiedGameEntry, action: GameAction) -> CheatResult<()> {
    if can_perform_action(entry, action) {
        return Ok(());
    }
    match action {
        GameAction::OpenStoreLink => Err(CheatError::Other("此條目沒有可用的商店連結".to_string())),
        GameAction::LaunchGame
        | GameAction::OpenGameFolder
        | GameAction::LiveHookCheat
        | GameAction::SaveManager
        | GameAction::MemoryScanner => Err(CheatError::Other(
            "此遊戲尚未安裝於本機，請先綁定本地資料夾後再執行此操作".to_string(),
        )),
        _ => Err(CheatError::Other("目前狀態不允許執行此操作".to_string())),
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalTagAcquisitionResult {
    pub added_tags: Vec<String>,
    pub matched_sources: Vec<String>,
    pub resolved_rj: Option<String>,
    pub resolved_ra: Option<String>,
    pub resolved_steam_id: Option<String>,
}

#[allow(dead_code)]
fn contains_ascii_word_ci(haystack: &str, token: &str) -> bool {
    let h = haystack.as_bytes();
    let t = token.as_bytes();
    if t.is_empty() || h.len() < t.len() {
        return false;
    }
    for i in 0..=(h.len() - t.len()) {
        if !h[i..i + t.len()].eq_ignore_ascii_case(t) {
            continue;
        }
        let left_ok = i == 0 || !h[i - 1].is_ascii_alphanumeric();
        let right_ok = i + t.len() == h.len() || !h[i + t.len()].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
    }
    false
}

#[allow(dead_code)]
fn is_path_like_tag(tag: &str) -> bool {
    let t = tag.trim();
    t.contains('\\')
        || t.starts_with('/')
        || t.starts_with("./")
        || t.starts_with("../")
        || (t.len() >= 2 && t.as_bytes()[0].is_ascii_alphabetic() && t.as_bytes()[1] == b':')
}

#[allow(dead_code)]
fn record_source(sources: &mut Vec<String>, label: &str) {
    if !sources.iter().any(|s| s == label) {
        sources.push(label.to_string());
    }
}

/// 100% offline local tag acquisition engine.
/// Aggregates tags ONLY from `game_metadata.json`, `game_catalog`, `CloudPatchIndex`,
/// `cover_manager`, and safe title/folder tokens (never `GameEntry.notes` and never network requests).
#[allow(dead_code)]
pub fn acquire_local_tags(
    entry: &UnifiedGameEntry,
    catalog: &[CatalogRecord],
    metadata: &MetadataMap,
    cover_index: &HashMap<String, PathBuf>,
    patch_index: &CloudPatchIndex,
) -> LocalTagAcquisitionResult {
    let mut eff_rj = normalize_rj_code(&entry.rj);
    let mut eff_ra = normalize_ra_code(&entry.ra);
    let mut eff_steam = normalize_steam_id(&entry.steam_id);
    let mut matched_sources = Vec::new();
    let mut candidate_tags: Vec<String> = Vec::new();

    // 1. Cross-reference local IDs from catalog, CloudPatchIndex, and cover_index
    let norm_entry_title = normalize_title_key(&entry.display_name);
    let matched_catalog = find_catalog_match_for_ids(
        catalog,
        &eff_rj,
        &eff_ra,
        &eff_steam,
        &norm_entry_title,
        None,
    )
    .map(|ci| &catalog[ci]);

    if let Some(rec) = matched_catalog {
        if !ids_conflict(&eff_rj, &eff_steam, &rec.dlsite_id, &rec.steam_appid) {
            if eff_rj.is_empty() && !rec.dlsite_id.is_empty() {
                eff_rj = rec.dlsite_id.clone();
            }
            if eff_ra.is_empty() && !rec.ra_id.is_empty() {
                eff_ra = rec.ra_id.clone();
            }
            if eff_steam.is_empty() && !rec.steam_appid.is_empty() {
                eff_steam = rec.steam_appid.clone();
            }
            if !rec.local_tags.is_empty() {
                candidate_tags.extend(rec.local_tags.iter().cloned());
                record_source(&mut matched_sources, "game_catalog");
            }
        }
    }

    if let Some(pinfo) = patch_index.lookup(&eff_steam, &eff_rj) {
        if !ids_conflict(&eff_rj, &eff_steam, &pinfo.dlsite_id, &pinfo.steam_appid) {
            if eff_rj.is_empty() && !pinfo.dlsite_id.is_empty() {
                eff_rj = pinfo.dlsite_id.clone();
            }
            if eff_steam.is_empty() && !pinfo.steam_appid.is_empty() {
                eff_steam = pinfo.steam_appid.clone();
            }
        }
    }

    // Count distinct RJ/Steam owners per RA code from BOTH metadata and catalog so shared RA codes
    // (e.g. RA00001001) never leak tags or cover hints across distinct works.
    let mut ra_distinct_owners: HashMap<String, HashSet<(String, String)>> = HashMap::new();
    for k in metadata.keys() {
        let (_, rj_k, ra_k) = get_game_full_info(k, metadata);
        let st_k = get_game_steam_id(k, metadata);
        let nrj = normalize_rj_code(&rj_k);
        let nra = normalize_ra_code(&ra_k);
        if !nra.is_empty() && (!nrj.is_empty() || !st_k.is_empty()) {
            ra_distinct_owners
                .entry(nra)
                .or_default()
                .insert((nrj, st_k));
        }
    }
    for rec in catalog {
        let nra = normalize_ra_code(&rec.ra_id);
        let nrj = normalize_rj_code(&rec.dlsite_id);
        let nst = normalize_steam_id(&rec.steam_appid);
        if !nra.is_empty() && (!nrj.is_empty() || !nst.is_empty()) {
            ra_distinct_owners
                .entry(nra)
                .or_default()
                .insert((nrj, nst));
        }
    }

    let raw_cover_hints = list_local_cover_hints(cover_index, &eff_rj, &eff_ra, &eff_steam);
    let mut cover_hints: Vec<String> = Vec::new();
    let ra_is_ambiguous =
        !eff_ra.is_empty() && ra_distinct_owners.get(&eff_ra).is_some_and(|o| o.len() > 1);
    for stem in raw_cover_hints {
        let stem_rj = normalize_rj_code(&stem);
        let stem_ra = normalize_ra_code(&stem);
        if ids_conflict(&eff_rj, &eff_steam, &stem_rj, "") {
            continue;
        }
        let stem_low = stem.to_ascii_lowercase();
        let matched_by_rj = !eff_rj.is_empty() && stem_rj == eff_rj;
        let matched_by_steam = !eff_steam.is_empty()
            && (stem_low == eff_steam || stem_low == format!("steam_{eff_steam}"));
        let matched_by_ra_only =
            !matched_by_rj && !matched_by_steam && !eff_ra.is_empty() && stem_ra == eff_ra;

        if matched_by_ra_only && ra_is_ambiguous {
            continue;
        }
        if !matched_by_ra_only || !ra_is_ambiguous {
            if eff_rj.is_empty() && !stem_rj.is_empty() {
                eff_rj = stem_rj;
            }
            if eff_ra.is_empty() && !stem_ra.is_empty() {
                eff_ra = stem_ra;
            }
        }
        cover_hints.push(stem);
    }

    // 2. Sibling tag harvest from game_metadata.json
    let mut harvested_from_meta = false;
    for (k, m) in metadata {
        if k == &entry.meta_key {
            continue;
        }
        let (dn_k, rj_k, ra_k) = get_game_full_info(k, metadata);
        let st_k = get_game_steam_id(k, metadata);
        let m_rj = normalize_rj_code(&rj_k);
        let m_ra = normalize_ra_code(&ra_k);

        if ids_conflict(&eff_rj, &eff_steam, &m_rj, &st_k) {
            continue;
        }

        let rj_match = !eff_rj.is_empty() && !m_rj.is_empty() && eff_rj == m_rj;
        let steam_match = !eff_steam.is_empty() && !st_k.is_empty() && eff_steam == st_k;
        let ra_safe_match = !eff_ra.is_empty()
            && !m_ra.is_empty()
            && eff_ra == m_ra
            && (eff_rj.is_empty() || m_rj.is_empty())
            && (eff_steam.is_empty() || st_k.is_empty())
            && ra_distinct_owners
                .get(&eff_ra)
                .is_none_or(|owners| owners.len() <= 1);
        let title_match = !norm_entry_title.is_empty()
            && normalize_title_key(&dn_k) == norm_entry_title
            && (eff_ra.is_empty() || m_ra.is_empty() || eff_ra == m_ra);

        if rj_match || steam_match || ra_safe_match || title_match {
            if eff_rj.is_empty() && !m_rj.is_empty() {
                eff_rj = m_rj;
            }
            if eff_ra.is_empty() && !m_ra.is_empty() {
                eff_ra = m_ra;
            }
            if eff_steam.is_empty() && !st_k.is_empty() {
                eff_steam = st_k;
            }
            let usable: Vec<String> = m
                .tags
                .iter()
                .filter(|t| !is_raw_patch_code_or_status(t) && !is_path_like_tag(t))
                .cloned()
                .collect();
            if !usable.is_empty() {
                candidate_tags.extend(usable);
                harvested_from_meta = true;
            }
        }
    }
    if harvested_from_meta {
        record_source(&mut matched_sources, "game_metadata.json 同作品條目");
    }

    // 3. Keyword extraction strictly on display_name, alt_titles, folder_name, and cover hints
    // (explicitly EXCLUDING GameEntry.notes engine boilerplate!).
    let mut text_surfaces: Vec<&str> = Vec::new();
    text_surfaces.push(&entry.display_name);
    for alt in &entry.alt_titles {
        text_surfaces.push(alt);
    }
    if let Some(fname) = &entry.folder_name {
        text_surfaces.push(fname);
    }
    for hint in &cover_hints {
        text_surfaces.push(hint);
    }

    const ASCII_BOUNDARY_TOKENS: &[&str] = &["RPG", "SLG", "ACT", "ADV", "AVG", "3D", "NTR"];
    const CJK_TOKENS: &[&str] = &[
        "Live2D",
        "調教",
        "純愛",
        "觸手",
        "正太",
        "巨乳",
        "爆乳",
        "催眠",
        "時間停止",
        "人妻",
        "精靈",
        "吸血鬼",
        "女僕",
        "護士",
    ];

    let has_bust_combo = candidate_tags
        .iter()
        .chain(entry.tags.iter())
        .any(|t| t == "巨乳/爆乳");

    let mut extracted_keyword_tag = false;
    for surface in &text_surfaces {
        for tok in ASCII_BOUNDARY_TOKENS {
            if contains_ascii_word_ci(surface, tok) {
                candidate_tags.push((*tok).to_string());
                extracted_keyword_tag = true;
            }
        }
        let surface_low = surface.to_ascii_lowercase();
        for tok in CJK_TOKENS {
            if (*tok == "巨乳" || *tok == "爆乳") && has_bust_combo {
                continue;
            }
            if tok.is_ascii() {
                if surface_low.contains(&tok.to_ascii_lowercase()) {
                    candidate_tags.push((*tok).to_string());
                    extracted_keyword_tag = true;
                }
            } else if surface.contains(tok) {
                candidate_tags.push((*tok).to_string());
                extracted_keyword_tag = true;
            }
        }
    }
    if extracted_keyword_tag {
        if !cover_hints.is_empty() {
            record_source(&mut matched_sources, "本地封面索引");
        }
        record_source(&mut matched_sources, "作品標題關鍵字");
    }

    let existing_norm: HashSet<String> = entry
        .tags
        .iter()
        .map(|t| t.trim().to_ascii_lowercase())
        .collect();

    let added_tags: Vec<String> = normalize_tags(candidate_tags)
        .into_iter()
        .filter(|t| {
            !is_raw_patch_code_or_status(t)
                && !is_path_like_tag(t)
                && !existing_norm.contains(&t.to_ascii_lowercase())
        })
        .collect();

    let orig_rj = normalize_rj_code(&entry.rj);
    let orig_ra = normalize_ra_code(&entry.ra);
    let orig_steam = normalize_steam_id(&entry.steam_id);

    LocalTagAcquisitionResult {
        added_tags,
        matched_sources,
        resolved_rj: (!eff_rj.is_empty() && eff_rj != orig_rj).then_some(eff_rj),
        resolved_ra: (!eff_ra.is_empty() && eff_ra != orig_ra).then_some(eff_ra),
        resolved_steam_id: (!eff_steam.is_empty() && eff_steam != orig_steam).then_some(eff_steam),
    }
}

/// Helper used by reconciliation/tests to get quick summary counts by install status.
#[allow(dead_code)]
pub fn count_by_install_status(entries: &[UnifiedGameEntry]) -> (usize, usize, usize) {
    let installed = entries
        .iter()
        .filter(|e| e.install_status == InstallStatus::Installed)
        .count();
    let uninstalled = entries.len().saturating_sub(installed);
    (entries.len(), installed, uninstalled)
}

// ---------------------------------------------------------------------------
// #8 Library Health Check Engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum HealthIssueKind {
    BrokenPath,
    MissingExe,
    DuplicateId,
    MissingCover,
    MissingTags,
    UnboundEntry,
}

#[allow(dead_code)]
impl HealthIssueKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::BrokenPath => "路徑失效",
            Self::MissingExe => "缺少執行檔",
            Self::DuplicateId => "重複識別碼",
            Self::MissingCover => "缺少封面",
            Self::MissingTags => "缺少標籤",
            Self::UnboundEntry => "未綁定本地",
        }
    }

    pub fn severity(self) -> u8 {
        match self {
            Self::BrokenPath | Self::DuplicateId => 3,
            Self::MissingExe => 2,
            Self::UnboundEntry | Self::MissingCover | Self::MissingTags => 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthIssue {
    pub kind: HealthIssueKind,
    pub meta_key: String,
    pub display_name: String,
    pub detail: String,
}

/// Inspect unified library entries and raw metadata for broken paths, missing executables,
/// duplicate DLsite/Steam IDs, missing covers, missing tags, and unbound (uninstalled) entries.
///
/// Note: shared 072Project `RA` bundle codes are intentionally NOT flagged as `DuplicateId`.
#[allow(dead_code)]
pub fn run_health_check(entries: &[UnifiedGameEntry], metadata: &MetadataMap) -> Vec<HealthIssue> {
    let mut issues = Vec::new();
    let mut broken_reported: HashSet<String> = HashSet::new();
    let mut name_by_key: HashMap<&str, &str> = HashMap::with_capacity(entries.len());

    for e in entries {
        name_by_key.insert(e.meta_key.as_str(), e.display_name.as_str());
    }

    // 1. Broken install_path recorded in metadata (catches orphaned entries too).
    for (key, m) in metadata {
        let raw_inst = m.install_path.trim();
        if !raw_inst.is_empty() && !Path::new(raw_inst).is_dir() {
            let display_name = name_by_key
                .get(key.as_str())
                .copied()
                .or_else(|| {
                    let dn = m.display_name.trim();
                    (!dn.is_empty()).then_some(dn)
                })
                .unwrap_or(key.as_str())
                .to_string();
            broken_reported.insert(key.clone());
            issues.push(HealthIssue {
                kind: HealthIssueKind::BrokenPath,
                meta_key: key.clone(),
                display_name,
                detail: format!("install_path 不存在：{raw_inst}"),
            });
        }
    }

    // 2. Per-entry checks + ID grouping for DuplicateId.
    let mut rj_groups: HashMap<String, Vec<(&str, &str)>> = HashMap::new();
    let mut steam_groups: HashMap<String, Vec<(&str, &str)>> = HashMap::new();

    for entry in entries {
        let rj = normalize_rj_code(&entry.rj);
        if !rj.is_empty() {
            rj_groups
                .entry(rj)
                .or_default()
                .push((entry.meta_key.as_str(), entry.display_name.as_str()));
        }
        let st = normalize_steam_id(&entry.steam_id);
        if !st.is_empty() {
            steam_groups
                .entry(st)
                .or_default()
                .push((entry.meta_key.as_str(), entry.display_name.as_str()));
        }

        match entry.install_status {
            InstallStatus::Installed => {
                if let Some(game) = &entry.installed {
                    if !game.folder.is_dir() {
                        if broken_reported.insert(entry.meta_key.clone()) {
                            issues.push(HealthIssue {
                                kind: HealthIssueKind::BrokenPath,
                                meta_key: entry.meta_key.clone(),
                                display_name: entry.display_name.clone(),
                                detail: format!("遊戲資料夾不存在：{}", game.folder.display()),
                            });
                        }
                    } else if game.exe_path.as_ref().is_none_or(|p| !p.is_file()) {
                        let detail = match &game.exe_path {
                            Some(p) => format!("指定的執行檔不存在：{}", p.display()),
                            None => "未偵測到可啟動的執行檔 (.exe)".to_string(),
                        };
                        issues.push(HealthIssue {
                            kind: HealthIssueKind::MissingExe,
                            meta_key: entry.meta_key.clone(),
                            display_name: entry.display_name.clone(),
                            detail,
                        });
                    }
                } else if broken_reported.insert(entry.meta_key.clone()) {
                    issues.push(HealthIssue {
                        kind: HealthIssueKind::BrokenPath,
                        meta_key: entry.meta_key.clone(),
                        display_name: entry.display_name.clone(),
                        detail: "已安裝狀態缺少本地資料夾資訊".to_string(),
                    });
                }
            }
            InstallStatus::Uninstalled => {
                issues.push(HealthIssue {
                    kind: HealthIssueKind::UnboundEntry,
                    meta_key: entry.meta_key.clone(),
                    display_name: entry.display_name.clone(),
                    detail: "尚未綁定本地安裝資料夾".to_string(),
                });
            }
        }

        if entry.cover_path.as_ref().is_none_or(|p| !p.is_file()) {
            let detail = match &entry.cover_path {
                Some(p) => format!("封面檔案遺失：{}", p.display()),
                None => "尚未設定封面圖片".to_string(),
            };
            issues.push(HealthIssue {
                kind: HealthIssueKind::MissingCover,
                meta_key: entry.meta_key.clone(),
                display_name: entry.display_name.clone(),
                detail,
            });
        }

        if entry.tags.iter().all(|t| t.trim().is_empty()) {
            issues.push(HealthIssue {
                kind: HealthIssueKind::MissingTags,
                meta_key: entry.meta_key.clone(),
                display_name: entry.display_name.clone(),
                detail: "尚未標記任何標籤".to_string(),
            });
        }
    }

    for (label, groups) in [("DLsite", rj_groups), ("Steam", steam_groups)] {
        for (id_val, members) in groups {
            if members.len() > 1 {
                let keys: Vec<&str> = members.iter().map(|(k, _)| *k).collect();
                let (first_key, first_name) = members[0];
                issues.push(HealthIssue {
                    kind: HealthIssueKind::DuplicateId,
                    meta_key: first_key.to_string(),
                    display_name: first_name.to_string(),
                    detail: format!(
                        "{label} {id_val} 重複出現於 {} 個條目：{}",
                        members.len(),
                        keys.join(", ")
                    ),
                });
            }
        }
    }

    issues.sort_by(|a, b| {
        b.kind
            .severity()
            .cmp(&a.kind.severity())
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| {
                a.display_name
                    .to_ascii_lowercase()
                    .cmp(&b.display_name.to_ascii_lowercase())
            })
            .then_with(|| a.meta_key.cmp(&b.meta_key))
    });
    issues
}

// ---------------------------------------------------------------------------
// #9 Catalog Import Preview & Report
// ---------------------------------------------------------------------------

const MAX_PREVIEW_SAMPLES: usize = 25;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSampleItem {
    pub line_number: usize,
    pub canonical_id: String,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportPreview {
    pub total_rows: usize,
    pub new_count: usize,
    pub overwrite_count: usize,
    pub conflict_count: usize,
    pub skipped_count: usize,
    pub parse_error_count: usize,
    pub new_entries: Vec<ImportSampleItem>,
    pub conflicts: Vec<ImportSampleItem>,
    pub overwrites: Vec<ImportSampleItem>,
    pub parse_errors: Vec<(usize, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub imported: usize,
    pub skipped: usize,
    pub errors: Vec<(usize, String)>,
}

/// RFC-4180 CSV parser tracking the 1-based starting line number of each non-empty row.
fn parse_csv_with_line_numbers(input: &str) -> (Vec<(usize, Vec<String>)>, Option<usize>) {
    let src = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    if src.is_empty() {
        return (Vec::new(), None);
    }

    let mut rows: Vec<(usize, Vec<String>)> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = src.chars().peekable();
    let mut in_quotes = false;
    let mut field_started = false;
    let mut cur_line = 1usize;
    let mut row_start_line = 1usize;
    let mut quote_start_line = 1usize;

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
                if c == '\r' {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                        field.push('\r');
                        field.push('\n');
                    } else {
                        field.push('\r');
                    }
                    cur_line += 1;
                } else if c == '\n' {
                    field.push('\n');
                    cur_line += 1;
                } else {
                    field.push(c);
                }
            }
            continue;
        }

        match c {
            '"' if !field_started => {
                in_quotes = true;
                field_started = true;
                quote_start_line = cur_line;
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
                    rows.push((row_start_line, std::mem::take(&mut row)));
                } else {
                    row.clear();
                }
                cur_line += 1;
                row_start_line = cur_line;
                field_started = false;
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push((row_start_line, std::mem::take(&mut row)));
                } else {
                    row.clear();
                }
                cur_line += 1;
                row_start_line = cur_line;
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
            rows.push((row_start_line, row));
        }
    }

    let unclosed = in_quotes.then_some(quote_start_line);
    (rows, unclosed)
}

pub type ParsedCatalogCsv = (Vec<(usize, CatalogRecord)>, Vec<(usize, String)>);

/// Parse a curated catalog CSV while recording line-numbered parse and validation errors
/// instead of silently discarding malformed rows.
pub fn parse_curated_csv_with_errors(txt: &str) -> ParsedCatalogCsv {
    let mut errors = Vec::new();
    let (rows, unclosed_quote_line) = parse_csv_with_line_numbers(txt);
    if let Some(ln) = unclosed_quote_line {
        errors.push((ln, "CSV 引號未閉合".to_string()));
    }
    let Some(((_, header), body)) = rows.split_first() else {
        return (Vec::new(), errors);
    };

    let col_source = find_header_col(header, &["來源", "source", "store"]);
    let col_title = find_header_col(header, &["標題", "title", "name", "遊戲名稱", "遊戲"]);
    let col_dlsite = find_header_col(
        header,
        &["dlsite編號", "dlsite_id", "rj_code", "rj", "dlsite"],
    );
    let col_steam = find_header_col(
        header,
        &["steam appid", "steam_appid", "steam_id", "appid", "steam"],
    );
    let col_ra = find_header_col(header, &["ra編號", "ra_id", "ra"]);
    let col_url = find_header_col(header, &["商店連結", "store_url", "url"]);
    let col_patch = find_header_col(
        header,
        &[
            "patch分類",
            "patch_status",
            "patch_class",
            "patch",
            "結論分類",
        ],
    );
    let col_date = find_header_col(header, &["發售日", "release_date", "發售日期"]);
    let col_tags = find_header_col(header, &["tags", "標籤", "genres", "類型"]);

    if col_title.is_none() && col_dlsite.is_none() && col_steam.is_none() && col_ra.is_none() {
        errors.push((
            1,
            "缺少必要的標題或識別碼欄位（標題 / DLsite編號 / Steam AppID / RA編號）".to_string(),
        ));
        return (Vec::new(), errors);
    }

    let mut records = Vec::new();
    for (line_no, row) in body {
        let title = col_title
            .and_then(|i| row.get(i))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();

        let raw_dl = col_dlsite
            .and_then(|i| row.get(i))
            .map(|s| s.trim())
            .unwrap_or("");
        let mut dlsite_id = normalize_dlsite_id(raw_dl);
        let mut row_has_invalid_id = false;
        if !raw_dl.is_empty() && raw_dl != "無" && dlsite_id.is_empty() {
            errors.push((*line_no, format!("無效的 DLsite 編號：{raw_dl}")));
            row_has_invalid_id = true;
        }

        let raw_st = col_steam
            .and_then(|i| row.get(i))
            .map(|s| s.trim())
            .unwrap_or("");
        let mut steam_appid = normalize_steam_id(raw_st);
        if !raw_st.is_empty() && raw_st != "無" && steam_appid.is_empty() {
            errors.push((*line_no, format!("無效的 Steam AppID：{raw_st}")));
            row_has_invalid_id = true;
        }

        let raw_ra = col_ra
            .and_then(|i| row.get(i))
            .map(|s| s.trim())
            .unwrap_or("");
        let mut ra_id = normalize_ra_code(raw_ra);
        if !raw_ra.is_empty() && raw_ra != "無" && ra_id.is_empty() {
            errors.push((*line_no, format!("無效的 RA 編號：{raw_ra}")));
            row_has_invalid_id = true;
        }

        let mut store_urls = Vec::new();
        if let Some(url_cell) = col_url.and_then(|i| row.get(i)) {
            extract_ids_and_urls_from_text(
                url_cell,
                &mut dlsite_id,
                &mut steam_appid,
                &mut ra_id,
                &mut store_urls,
            );
        }

        let raw_date = col_date
            .and_then(|i| row.get(i))
            .map(|s| s.trim())
            .unwrap_or("");
        let release_date = normalize_release_date(raw_date);
        if !raw_date.is_empty() && raw_date != "-" && raw_date != "無" && release_date.is_empty() {
            errors.push((*line_no, format!("無法解析發售日：{raw_date}")));
        }

        if row_has_invalid_id {
            continue;
        }

        if title.is_empty() && dlsite_id.is_empty() && steam_appid.is_empty() && ra_id.is_empty() {
            errors.push((*line_no, "缺少標題與有效識別碼，已略過".to_string()));
            continue;
        }

        if !dlsite_id.is_empty() {
            push_store_url(
                &mut store_urls,
                format!("DLsite ({dlsite_id})"),
                dlsite_url_from_id(&dlsite_id),
            );
        }
        if !steam_appid.is_empty() {
            push_store_url(
                &mut store_urls,
                format!("Steam ({steam_appid})"),
                format!("https://store.steampowered.com/app/{steam_appid}/"),
            );
        }
        if !ra_id.is_empty() {
            push_store_url(
                &mut store_urls,
                format!("072Project ({ra_id})"),
                format!("https://072project.com/r18/tw/shop/{ra_id}"),
            );
        }

        let raw_source = col_source
            .and_then(|i| row.get(i))
            .map(String::as_str)
            .unwrap_or("");
        let source = map_catalog_source(raw_source, &dlsite_id, &steam_appid, &ra_id);

        let raw_patch = col_patch
            .and_then(|i| row.get(i))
            .map(|s| s.trim())
            .unwrap_or("");
        let (patch_status, needs_patch) = if raw_patch.is_empty() {
            (String::new(), false)
        } else {
            map_patch_status(raw_patch)
        };

        let local_tags = col_tags
            .and_then(|i| row.get(i))
            .map(|raw| {
                let split = raw
                    .split([',', ';', '、', '/', '|'])
                    .map(|s| s.trim().to_string());
                normalize_tags(split)
                    .into_iter()
                    .filter(|t| !is_raw_patch_code_or_status(t))
                    .collect()
            })
            .unwrap_or_default();

        let canonical_id = compute_canonical_id(&dlsite_id, &steam_appid, &ra_id, &title);
        records.push((
            *line_no,
            CatalogRecord {
                canonical_id,
                source,
                title,
                alt_titles: Vec::new(),
                dlsite_id,
                steam_appid,
                ra_id,
                store_urls,
                patch_status,
                needs_patch,
                release_date,
                local_tags,
            },
        ));
    }

    (records, errors)
}

enum ImportMatch {
    New,
    Overwrite { key: String, diff_summary: String },
    Conflict { reason: String },
}

fn classify_import_record(rec: &CatalogRecord, existing_meta: &MetadataMap) -> ImportMatch {
    let mut matched_key: Option<(&str, &GameMeta)> = None;

    for (k, m) in existing_meta {
        let m_rj = normalize_rj_code(&m.rj);
        let m_st = normalize_steam_id(&m.steam_id);

        let same_canonical = k == &rec.canonical_id;
        let same_steam = !rec.steam_appid.is_empty() && !m_st.is_empty() && m_st == rec.steam_appid;
        let same_rj = !rec.dlsite_id.is_empty() && !m_rj.is_empty() && m_rj == rec.dlsite_id;

        if same_canonical || same_steam || same_rj {
            if ids_conflict(&m_rj, &m_st, &rec.dlsite_id, &rec.steam_appid) {
                return ImportMatch::Conflict {
                    reason: format!(
                        "與既有條目 `{k}` 識別碼衝突（既有 RJ={m_rj}/Steam={m_st} vs 匯入 RJ={}/Steam={}）",
                        rec.dlsite_id, rec.steam_appid
                    ),
                };
            }
            if matched_key.is_none() || same_canonical {
                matched_key = Some((k.as_str(), m));
            }
        }
    }

    let Some((key, existing)) = matched_key else {
        return ImportMatch::New;
    };

    let mut diffs = Vec::new();
    if !rec.title.is_empty() && existing.display_name.trim() != rec.title.trim() {
        diffs.push("標題");
    }
    if !rec.dlsite_id.is_empty() && normalize_rj_code(&existing.rj) != rec.dlsite_id {
        diffs.push("RJ");
    }
    if !rec.steam_appid.is_empty() && normalize_steam_id(&existing.steam_id) != rec.steam_appid {
        diffs.push("Steam");
    }
    if !rec.ra_id.is_empty() && normalize_ra_code(&existing.ra) != rec.ra_id {
        diffs.push("RA");
    }
    if !rec.release_date.is_empty()
        && normalize_release_date(&existing.release_date) != rec.release_date
    {
        diffs.push("發售日");
    }
    let has_new_tag = rec
        .local_tags
        .iter()
        .any(|t| !existing.tags.iter().any(|et| et.eq_ignore_ascii_case(t)));
    if has_new_tag {
        diffs.push("標籤");
    }

    let diff_summary = if diffs.is_empty() {
        format!("與 `{key}` 完全相同（將略過無變更）")
    } else {
        format!("將更新 `{key}`：{}", diffs.join("、"))
    };

    ImportMatch::Overwrite {
        key: key.to_string(),
        diff_summary,
    }
}

/// Preview what importing a curated catalog CSV string will add, overwrite, conflict on, or fail to parse.
#[allow(dead_code)]
pub fn preview_catalog_import_csv(txt: &str, existing_meta: &MetadataMap) -> ImportPreview {
    let (records, parse_errors) = parse_curated_csv_with_errors(txt);
    let mut preview = ImportPreview {
        total_rows: records.len() + parse_errors.len(),
        parse_error_count: parse_errors.len(),
        parse_errors,
        ..Default::default()
    };

    for (line_no, rec) in &records {
        match classify_import_record(rec, existing_meta) {
            ImportMatch::New => {
                preview.new_count += 1;
                if preview.new_entries.len() < MAX_PREVIEW_SAMPLES {
                    preview.new_entries.push(ImportSampleItem {
                        line_number: *line_no,
                        canonical_id: rec.canonical_id.clone(),
                        title: rec.title.clone(),
                        detail: format!("來源：{}", rec.source),
                    });
                }
            }
            ImportMatch::Overwrite { diff_summary, .. } => {
                preview.overwrite_count += 1;
                if preview.overwrites.len() < MAX_PREVIEW_SAMPLES {
                    preview.overwrites.push(ImportSampleItem {
                        line_number: *line_no,
                        canonical_id: rec.canonical_id.clone(),
                        title: rec.title.clone(),
                        detail: diff_summary,
                    });
                }
            }
            ImportMatch::Conflict { reason } => {
                preview.conflict_count += 1;
                if preview.conflicts.len() < MAX_PREVIEW_SAMPLES {
                    preview.conflicts.push(ImportSampleItem {
                        line_number: *line_no,
                        canonical_id: rec.canonical_id.clone(),
                        title: rec.title.clone(),
                        detail: reason,
                    });
                }
            }
        }
    }

    preview.skipped_count = preview.conflict_count + preview.parse_error_count;
    preview
}

/// Preview importing a curated catalog CSV file from disk.
#[allow(dead_code)]
pub fn preview_catalog_import_file(
    path: &Path,
    existing_meta: &MetadataMap,
) -> CheatResult<ImportPreview> {
    let txt = fs::read_to_string(path)?;
    Ok(preview_catalog_import_csv(&txt, existing_meta))
}

/// Apply a curated catalog CSV import into `meta`, reporting exact imported, skipped, and error counts.
#[allow(dead_code)]
pub fn apply_catalog_import_csv(
    txt: &str,
    meta: &mut MetadataMap,
    overwrite_existing: bool,
) -> ImportReport {
    let (records, parse_errors) = parse_curated_csv_with_errors(txt);
    let mut report = ImportReport {
        imported: 0,
        skipped: parse_errors.len(),
        errors: parse_errors,
    };

    for (line_no, rec) in records {
        let classification = {
            match classify_import_record(&rec, meta) {
                ImportMatch::New => (0u8, String::new(), String::new()),
                ImportMatch::Overwrite { key, .. } => (1u8, key, String::new()),
                ImportMatch::Conflict { reason } => (2u8, String::new(), reason),
            }
        };

        match classification.0 {
            0 => {
                let mut entry = GameMeta::default();
                materialize_meta_fields(
                    &mut entry,
                    &rec.title,
                    &rec.dlsite_id,
                    &rec.ra_id,
                    &rec.steam_appid,
                    &rec.source,
                    &rec.release_date,
                );
                if !rec.local_tags.is_empty() {
                    entry.tags = normalize_tags(rec.local_tags);
                }
                meta.insert(rec.canonical_id, entry);
                report.imported += 1;
            }
            1 => {
                if !overwrite_existing {
                    report.skipped += 1;
                    continue;
                }
                let entry = meta.entry(classification.1).or_default();
                if !rec.title.is_empty() {
                    entry.display_name = rec.title;
                }
                if !rec.dlsite_id.is_empty() {
                    entry.rj = rec.dlsite_id;
                }
                if !rec.steam_appid.is_empty() {
                    entry.steam_id = rec.steam_appid;
                }
                if !rec.ra_id.is_empty() {
                    entry.ra = rec.ra_id;
                }
                if !rec.source.is_empty() && rec.source != "其他" {
                    entry.source = rec.source;
                }
                if !rec.release_date.is_empty() {
                    entry.release_date = rec.release_date;
                }
                if !rec.local_tags.is_empty() {
                    let mut merged = entry.tags.clone();
                    merged.extend(rec.local_tags);
                    entry.tags = normalize_tags(merged);
                }
                report.imported += 1;
            }
            _ => {
                report.skipped += 1;
                report.errors.push((line_no, classification.2));
            }
        }
    }

    report
}

/// Apply a curated catalog CSV file import into `meta`.
#[allow(dead_code)]
pub fn apply_catalog_import_file(
    path: &Path,
    meta: &mut MetadataMap,
    overwrite_existing: bool,
) -> CheatResult<ImportReport> {
    let txt = fs::read_to_string(path)?;
    Ok(apply_catalog_import_csv(&txt, meta, overwrite_existing))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{apply_install_binding_fields, set_game_exe_path_in_memory};
    use std::path::PathBuf;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let p =
            std::env::temp_dir().join(format!("hgame_catalog_test_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn make_installed_entry(name: &str, folder: PathBuf) -> GameEntry {
        GameEntry {
            name: name.to_string(),
            folder,
            engine: "RMMZ".to_string(),
            engine_label: "RPG Maker MZ".to_string(),
            exe_path: None,
            data_dir: None,
            save_dir: None,
            save_files: Vec::new(),
            hook_supported: true,
            hook_installed: false,
            memory_scan_mode: "double".to_string(),
            notes: "日式 ADV 封包引擎：支援即時記憶體掃描".to_string(),
            cover_path: None,
            is_extra: false,
            library_root: PathBuf::new(),
            library_name: "Root".to_string(),
            added_ts: 100,
            latest_save_ts: 0,
        }
    }

    #[test]
    fn parse_curated_csv_and_md_deduplicates_rj337973_and_maps_patch_codes() {
        let csv_sample = "\
來源,標題,DLsite編號,Steam AppID,商店連結,patch分類,發售日
DLsite購買＋Steam購買（重複購買）,爆乳天国エンジェルビッチーズ,RJ337973,,https://www.dlsite.com/maniax/work/=/product_id/RJ337973.html,,2021-08-07
Steam購買,29歲人妻,RJ01673537,3571750,https://store.steampowered.com/app/3571750/,A,
Steam購買,45號電車,,3711590,https://store.steampowered.com/app/3711590/,A,
Steam購買,催眠學習,VJ015151,1788100,https://store.steampowered.com/app/1788100/,B,
Steam購買,Dark Elf,RJ173356,665180,https://store.steampowered.com/app/665180/,C,
Steam購買,朋友巨乳媽媽,RJ01376875,4328680,https://store.steampowered.com/app/4328680/,D,
Steam購買,待查遊戲,,9999991,https://store.steampowered.com/app/9999991/,E,
";
        let md_sample = "\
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

        let dir = temp_test_dir("curated_parse");
        let csv_path = dir.join("game_catalog.csv");
        let md_path = dir.join("game_catalog.md");
        fs::write(&csv_path, csv_sample).unwrap();
        fs::write(&md_path, md_sample).unwrap();

        let paths = resolve_curated_catalog_paths(&dir, &dir, None, None);
        assert_eq!(paths.csv_path.as_ref(), Some(&csv_path));
        assert_eq!(paths.md_path.as_ref(), Some(&md_path));

        let md_only = parse_curated_md(md_sample);
        assert_eq!(md_only.len(), 2);

        let report = load_curated_catalog_from_paths(&paths);
        assert_eq!(report.records.len(), 7);

        let rj337 = report
            .records
            .iter()
            .find(|r| r.dlsite_id == "RJ337973")
            .expect("RJ337973 present");
        assert_eq!(rj337.canonical_id, "dlsite:RJ337973");
        assert_eq!(rj337.steam_appid, "2409130");
        assert_eq!(rj337.patch_status, "不需補丁");
        assert!(!rj337.needs_patch);
        assert!(rj337.alt_titles.contains(&"Heavenly Badonkers".to_string()));
        assert_eq!(rj337.release_date, "2021-08-07");

        // Canonical precedence & Chinese patch labels (never raw A/B/C/D/E)
        let r29 = report
            .records
            .iter()
            .find(|r| r.steam_appid == "3571750")
            .unwrap();
        assert_eq!(r29.canonical_id, "dlsite:RJ01673537");
        assert_eq!(r29.patch_status, "不需補丁");

        let r45 = report
            .records
            .iter()
            .find(|r| r.steam_appid == "3711590")
            .unwrap();
        assert_eq!(r45.canonical_id, "steam:3711590");

        let b_rec = report
            .records
            .iter()
            .find(|r| r.steam_appid == "1788100")
            .unwrap();
        assert_eq!(b_rec.patch_status, "官方補丁");
        let c_rec = report
            .records
            .iter()
            .find(|r| r.steam_appid == "665180")
            .unwrap();
        assert_eq!(c_rec.patch_status, "社群補丁（未驗證）");
        let d_rec = report
            .records
            .iter()
            .find(|r| r.steam_appid == "4328680")
            .unwrap();
        assert_eq!(d_rec.patch_status, "需要補丁（無可靠來源）");
        let e_rec = report
            .records
            .iter()
            .find(|r| r.steam_appid == "9999991")
            .unwrap();
        assert_eq!(e_rec.patch_status, "待判定");

        for rec in &report.records {
            assert!(!matches!(
                rec.patch_status.as_str(),
                "A" | "B" | "C" | "D" | "E"
            ));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconcile_shared_bundle_ra_isolation_and_synthetic_adoption() {
        let dir = temp_test_dir("reconcile");
        let folder_busty = dir.join("072 Project_Busty Elven Babe_ch");
        let folder_29 = dir.join("29歲人妻");
        fs::create_dir_all(&folder_busty).unwrap();
        fs::create_dir_all(&folder_29).unwrap();
        let exe_29 = folder_29.join("Game.exe");
        fs::write(&exe_29, b"MZ").unwrap();

        let catalog = vec![
            CatalogRecord {
                canonical_id: "dlsite:RJ00001002".to_string(),
                source: "DLsite".to_string(),
                title: "正太被巨乳精靈大姐姐用乳交抓住了！".to_string(),
                dlsite_id: "RJ00001002".to_string(),
                ra_id: "RA00001001".to_string(),
                ..Default::default()
            },
            CatalogRecord {
                canonical_id: "dlsite:RJ00001003".to_string(),
                source: "DLsite".to_string(),
                title: "早洩改善訓練～護士大姐姐的強制射精手交".to_string(),
                dlsite_id: "RJ00001003".to_string(),
                ra_id: "RA00001001".to_string(),
                ..Default::default()
            },
            CatalogRecord {
                canonical_id: "dlsite:RJ00001004".to_string(),
                source: "DLsite".to_string(),
                title: "口淫風俗店～巨乳大姐姐的口交榨精".to_string(),
                dlsite_id: "RJ00001004".to_string(),
                ra_id: "RA00001001".to_string(),
                ..Default::default()
            },
            CatalogRecord {
                canonical_id: "dlsite:RJ01673537".to_string(),
                source: "Steam".to_string(),
                title: "29歲人妻".to_string(),
                dlsite_id: "RJ01673537".to_string(),
                steam_appid: "3571750".to_string(),
                patch_status: "不需補丁".to_string(),
                ..Default::default()
            },
        ];

        let mut metadata = MetadataMap::new();
        metadata.insert(
            "072 Project_Busty Elven Babe_ch".to_string(),
            GameMeta {
                display_name: "正太被巨乳精靈大姐姐用乳交抓住了！".to_string(),
                rj: "RJ00001002".to_string(),
                ra: "RA00001001".to_string(),
                source: "072".to_string(),
                tags: vec!["精靈".to_string()],
                ..Default::default()
            },
        );
        // Uninstalled sibling metadata sharing RA00001001 must NOT be suppressed!
        metadata.insert(
            "stale_nurse_folder".to_string(),
            GameMeta {
                display_name: "早洩改善訓練".to_string(),
                rj: "RJ00001003".to_string(),
                ra: "RA00001001".to_string(),
                source: "072".to_string(),
                tags: vec!["護士".to_string()],
                ..Default::default()
            },
        );
        // Synthetic uninstalled metadata for 29歲人妻 should be adopted when folder appears in library_roots
        let mut meta_29 = GameMeta {
            display_name: "29歲人妻".to_string(),
            rj: "RJ01673537".to_string(),
            steam_id: "3571750".to_string(),
            source: "Steam".to_string(),
            collections: vec!["精選".to_string()],
            notes: "已預先評分".to_string(),
            rating: Some(5),
            ..Default::default()
        };
        set_game_exe_path_in_memory(&mut meta_29, &folder_29, &exe_29);
        metadata.insert("dlsite:RJ01673537".to_string(), meta_29);

        let installed = vec![
            make_installed_entry("072 Project_Busty Elven Babe_ch", folder_busty),
            make_installed_entry("29歲人妻", folder_29),
        ];

        let unified = reconcile_library(
            &installed,
            &catalog,
            &metadata,
            &HashMap::new(),
            &CloudPatchIndex::default(),
        );
        // Expect 4 distinct games: Busty Elven (installed), 29歲人妻 (installed, adopted synthetic key),
        // 早洩改善訓練 (uninstalled), 口淫風俗店 (uninstalled)
        assert_eq!(count_by_install_status(&unified), (4, 2, 2));

        let u29 = unified
            .iter()
            .find(|u| u.rj == "RJ01673537")
            .expect("29歲人妻");
        assert_eq!(u29.meta_key, "dlsite:RJ01673537");
        assert_eq!(u29.install_status, InstallStatus::Installed);
        assert_eq!(u29.rating, Some(5));
        assert_eq!(u29.notes, "已預先評分");
        assert_eq!(u29.collections, vec!["精選"]);
        assert_eq!(
            u29.installed.as_ref().and_then(|g| g.exe_path.as_ref()),
            Some(&exe_29)
        );

        assert!(unified
            .iter()
            .any(|u| u.rj == "RJ00001003" && u.install_status == InstallStatus::Uninstalled));
        assert!(unified
            .iter()
            .any(|u| u.rj == "RJ00001004" && u.install_status == InstallStatus::Uninstalled));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn capabilities_and_guard_enforce_installed_vs_uninstalled_isolation() {
        let dir = temp_test_dir("isolation");
        let existing_dir = dir.join("InstalledGame");
        fs::create_dir_all(&existing_dir).unwrap();

        let uninstalled = UnifiedGameEntry {
            meta_key: "steam:3711590".to_string(),
            display_name: "45號電車".to_string(),
            alt_titles: Vec::new(),
            folder_name: None,
            install_status: InstallStatus::Uninstalled,
            source: "Steam".to_string(),
            rj: String::new(),
            ra: String::new(),
            steam_id: "3711590".to_string(),
            release_date: String::new(),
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
            store_urls: vec![(
                "Steam (3711590)".to_string(),
                "https://store.steampowered.com/app/3711590/".to_string(),
            )],
            in_curated_catalog: true,
        };

        let caps_u = capabilities_for(&uninstalled);
        assert!(!caps_u.is_installed);
        assert!(!caps_u.can_launch);
        assert!(!caps_u.can_open_folder);
        assert!(!caps_u.can_live_hook);
        assert!(!caps_u.can_manage_saves);
        assert!(!caps_u.can_memory_scan);
        assert!(caps_u.can_view_db_info);
        assert!(caps_u.can_edit_metadata);
        assert!(caps_u.can_edit_tags);
        assert!(caps_u.can_acquire_local_tags);
        assert!(caps_u.can_open_store_link);
        assert!(caps_u.can_bind_install);

        for blocked in [
            GameAction::LaunchGame,
            GameAction::OpenGameFolder,
            GameAction::LiveHookCheat,
            GameAction::SaveManager,
            GameAction::MemoryScanner,
        ] {
            assert!(guard_action(&uninstalled, blocked).is_err());
        }
        for allowed in [
            GameAction::ViewDatabaseInfo,
            GameAction::EditMetadata,
            GameAction::EditTags,
            GameAction::AcquireLocalTags,
            GameAction::OpenStoreLink,
            GameAction::BindLocalInstall,
        ] {
            assert!(guard_action(&uninstalled, allowed).is_ok());
        }

        // Materialize & bind install flips to Installed
        let mut meta = MetadataMap::new();
        let m = materialize_meta_from_entry(&mut meta, &uninstalled);
        assert_eq!(m.display_name, "45號電車");
        assert_eq!(m.steam_id, "3711590");
        apply_install_binding_fields(m, &existing_dir, None);

        let installed_entry = UnifiedGameEntry {
            install_status: InstallStatus::Installed,
            folder_name: Some("InstalledGame".to_string()),
            installed: Some(make_installed_entry("InstalledGame", existing_dir.clone())),
            ..uninstalled
        };
        let caps_i = capabilities_for(&installed_entry);
        assert!(caps_i.is_installed);
        assert!(caps_i.can_launch);
        assert!(caps_i.can_open_folder);
        assert!(caps_i.can_live_hook);
        assert!(caps_i.can_manage_saves);
        assert!(caps_i.can_memory_scan);
        assert!(guard_action(&installed_entry, GameAction::LaunchGame).is_ok());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn offline_local_tag_acquisition_respects_ra_isolation_and_word_boundaries() {
        let dir = temp_test_dir("local_tags");
        let folder = dir.join("072 Project_Human Farm - Practice Section_TC_ch");
        fs::create_dir_all(&folder).unwrap();

        let mut metadata = MetadataMap::new();
        // Sibling sharing RJ228027
        metadata.insert(
            "1room_v1.2.3a_xh".to_string(),
            GameMeta {
                display_name: "1room".to_string(),
                rj: "RJ228027".to_string(),
                tags: vec![
                    "純愛".to_string(),
                    "SLG".to_string(),
                    PLAYED_TAG.to_string(),
                ],
                ..Default::default()
            },
        );
        // RA00001001 siblings with distinct RJs
        metadata.insert(
            "busty_elf".to_string(),
            GameMeta {
                display_name: "正太被巨乳精靈大姐姐用乳交抓住了！".to_string(),
                rj: "RJ00001002".to_string(),
                ra: "RA00001001".to_string(),
                tags: vec!["精靈/妖精".to_string(), "乳交".to_string()],
                ..Default::default()
            },
        );
        metadata.insert(
            "nurse_training".to_string(),
            GameMeta {
                display_name: "早洩改善訓練".to_string(),
                rj: "RJ00001003".to_string(),
                ra: "RA00001001".to_string(),
                tags: vec!["護士".to_string()],
                ..Default::default()
            },
        );
        // Crossref DLsite metadata for Steam 3571750 -> RJ01673537
        metadata.insert(
            "dlsite_wife29".to_string(),
            GameMeta {
                display_name: "29歳人妻".to_string(),
                rj: "RJ01673537".to_string(),
                tags: vec!["人妻".to_string(), "巨乳/爆乳".to_string()],
                ..Default::default()
            },
        );

        let catalog = vec![CatalogRecord {
            canonical_id: "dlsite:RJ01673537".to_string(),
            source: "Steam".to_string(),
            title: "29歲人妻".to_string(),
            dlsite_id: "RJ01673537".to_string(),
            steam_appid: "3571750".to_string(),
            ..Default::default()
        }];

        // Case A: Sibling RJ tag harvest excludes PLAYED_TAG ("已遊玩")
        let entry_1room = UnifiedGameEntry {
            meta_key: "1room_v1.2.3a_ch".to_string(),
            display_name: "1room".to_string(),
            alt_titles: Vec::new(),
            folder_name: Some("1room_v1.2.3a_ch".to_string()),
            install_status: InstallStatus::Installed,
            source: "DLsite".to_string(),
            rj: "RJ228027".to_string(),
            ra: String::new(),
            steam_id: String::new(),
            release_date: String::new(),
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
            in_curated_catalog: false,
        };
        let res_1room = acquire_local_tags(
            &entry_1room,
            &catalog,
            &metadata,
            &HashMap::new(),
            &CloudPatchIndex::default(),
        );
        assert!(res_1room.added_tags.contains(&"純愛".to_string()));
        assert!(res_1room.added_tags.contains(&"SLG".to_string()));
        assert!(!res_1room.added_tags.contains(&PLAYED_TAG.to_string()));

        // Case B: Steam 3571750 resolves RJ01673537 via catalog and pulls DLsite sibling tags
        let entry_wife = UnifiedGameEntry {
            meta_key: "steam:3571750".to_string(),
            display_name: "29歲人妻".to_string(),
            steam_id: "3571750".to_string(),
            rj: String::new(),
            folder_name: None,
            ..entry_1room.clone()
        };
        let res_wife = acquire_local_tags(
            &entry_wife,
            &catalog,
            &metadata,
            &HashMap::new(),
            &CloudPatchIndex::default(),
        );
        assert_eq!(res_wife.resolved_rj.as_deref(), Some("RJ01673537"));
        assert!(res_wife.added_tags.contains(&"人妻".to_string()));
        assert!(res_wife.added_tags.contains(&"巨乳/爆乳".to_string()));

        // Case C: Shared RA00001001 MUST NOT leak tags from RJ00001002 to RJ00001003
        let entry_nurse = UnifiedGameEntry {
            meta_key: "dlsite:RJ00001003".to_string(),
            display_name: "早洩改善訓練".to_string(),
            rj: "RJ00001003".to_string(),
            ra: "RA00001001".to_string(),
            steam_id: String::new(),
            folder_name: None,
            ..entry_1room.clone()
        };
        let res_nurse = acquire_local_tags(
            &entry_nurse,
            &catalog,
            &metadata,
            &HashMap::new(),
            &CloudPatchIndex::default(),
        );
        assert!(!res_nurse.added_tags.contains(&"精靈/妖精".to_string()));
        assert!(!res_nurse.added_tags.contains(&"乳交".to_string()));

        // Case D: "Practice" must NOT match "ACT", and GameEntry.notes ("日式 ADV 封包引擎") must NOT match "ADV"
        let entry_practice = UnifiedGameEntry {
            meta_key: "072 Project_Human Farm - Practice Section_TC_ch".to_string(),
            display_name: "人間牧場〜實習篇〜".to_string(),
            folder_name: Some("072 Project_Human Farm - Practice Section_TC_ch".to_string()),
            rj: "RJ01032394".to_string(),
            ra: "RA24053939".to_string(),
            steam_id: String::new(),
            installed: Some(make_installed_entry(
                "072 Project_Human Farm - Practice Section_TC_ch",
                folder,
            )),
            ..entry_1room
        };
        let res_practice = acquire_local_tags(
            &entry_practice,
            &catalog,
            &metadata,
            &HashMap::new(),
            &CloudPatchIndex::default(),
        );
        assert!(!res_practice.added_tags.contains(&"ACT".to_string()));
        assert!(!res_practice.added_tags.contains(&"ADV".to_string()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_ra_synthetic_adoption_and_cover_hints_and_install_path_precedence_regressions() {
        let dir = temp_test_dir("gate2_regressions");

        // 1. Folder carrying shared RA00001001 without matching RJ/title must NOT adopt dlsite:RJ00001003
        let folder_ra_only = dir.join("MysteryGame [RA00001001]");
        fs::create_dir_all(&folder_ra_only).unwrap();
        let mut meta_adopt = MetadataMap::new();
        meta_adopt.insert(
            "dlsite:RJ00001003".to_string(),
            GameMeta {
                display_name: "早洩改善訓練".to_string(),
                rj: "RJ00001003".to_string(),
                ra: "RA00001001".to_string(),
                rating: Some(5),
                ..Default::default()
            },
        );
        let unified_adopt = reconcile_library(
            &[make_installed_entry(
                "MysteryGame [RA00001001]",
                folder_ra_only,
            )],
            &[],
            &meta_adopt,
            &HashMap::new(),
            &CloudPatchIndex::default(),
        );
        assert_eq!(unified_adopt.len(), 2);
        let mystery = unified_adopt
            .iter()
            .find(|u| u.folder_name.as_deref() == Some("MysteryGame [RA00001001]"))
            .unwrap();
        assert_eq!(mystery.meta_key, "MysteryGame [RA00001001]");
        assert_eq!(mystery.rating, None);

        // 2. Pass 1 precedence: explicit install_path under steam:3711590 beats stale "45號電車" key
        let bound_45 = dir.join("45號電車");
        fs::create_dir_all(&bound_45).unwrap();
        let mut meta_pass1 = MetadataMap::new();
        meta_pass1.insert(
            "45號電車".to_string(),
            GameMeta {
                display_name: "舊版無效條目".to_string(),
                install_path: dir.join("OldMissing").to_string_lossy().into_owned(),
                ..Default::default()
            },
        );
        meta_pass1.insert(
            "steam:3711590".to_string(),
            GameMeta {
                display_name: "45號電車".to_string(),
                steam_id: "3711590".to_string(),
                install_path: bound_45.to_string_lossy().into_owned(),
                collections: vec![" 精選 ".to_string(), "精選".to_string()],
                rating: Some(4),
                ..Default::default()
            },
        );
        let unified_pass1 = reconcile_library(
            &[make_installed_entry("45號電車", bound_45)],
            &[],
            &meta_pass1,
            &HashMap::new(),
            &CloudPatchIndex::default(),
        );
        let installed_45 = unified_pass1
            .iter()
            .find(|u| u.install_status == InstallStatus::Installed)
            .expect("45號電車 installed");
        assert_eq!(installed_45.meta_key, "steam:3711590");
        assert_eq!(installed_45.rating, Some(4));
        assert_eq!(installed_45.collections, vec!["精選"]);

        // 3. Shared-RA cover_hints isolation: sibling cover 072_護士_RA00001001_RJ00001003.webp
        // must NOT leak "護士" onto RJ00001002 or onto an RA-only entry when catalog has multiple owners
        let mut cover_idx = HashMap::new();
        cover_idx.insert(
            "072_護士_ra00001001_rj00001003".to_string(),
            dir.join("072_護士_RA00001001_RJ00001003.webp"),
        );
        let catalog_ra = vec![
            CatalogRecord {
                canonical_id: "dlsite:RJ00001002".to_string(),
                dlsite_id: "RJ00001002".to_string(),
                ra_id: "RA00001001".to_string(),
                title: "正太被巨乳精靈大姐姐用乳交抓住了！".to_string(),
                ..Default::default()
            },
            CatalogRecord {
                canonical_id: "dlsite:RJ00001003".to_string(),
                dlsite_id: "RJ00001003".to_string(),
                ra_id: "RA00001001".to_string(),
                title: "早洩改善訓練".to_string(),
                ..Default::default()
            },
        ];
        let elf_entry = UnifiedGameEntry {
            meta_key: "dlsite:RJ00001002".to_string(),
            display_name: "爆乳精靈".to_string(),
            alt_titles: Vec::new(),
            folder_name: None,
            install_status: InstallStatus::Uninstalled,
            source: "072".to_string(),
            rj: "RJ00001002".to_string(),
            ra: "RA00001001".to_string(),
            steam_id: String::new(),
            release_date: String::new(),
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
        let res_elf = acquire_local_tags(
            &elf_entry,
            &catalog_ra,
            &MetadataMap::new(),
            &cover_idx,
            &CloudPatchIndex::default(),
        );
        assert!(!res_elf.added_tags.contains(&"護士".to_string()));
        assert!(res_elf.added_tags.contains(&"爆乳".to_string()));

        let ra_only_entry = UnifiedGameEntry {
            meta_key: "072:RA00001001".to_string(),
            display_name: "未知作品".to_string(),
            rj: String::new(),
            ..elf_entry
        };
        let res_ra_only = acquire_local_tags(
            &ra_only_entry,
            &catalog_ra,
            &MetadataMap::new(),
            &cover_idx,
            &CloudPatchIndex::default(),
        );
        assert!(!res_ra_only.added_tags.contains(&"護士".to_string()));
        assert_eq!(res_ra_only.resolved_rj, None);

        // 4. Fixture coverage: 1room_v1.2.3a_xh, VJ008906..VJ009891, Sample Installed Game, RA00001001 x3, RJ337973
        let folder_1room_ch = dir.join("1room_v1.2.3a_ch");
        let folder_1room_xh = dir.join("1room_v1.2.3a_xh");
        let folder_tail = dir.join("Sample Installed Game");
        fs::create_dir_all(&folder_1room_ch).unwrap();
        fs::create_dir_all(&folder_1room_xh).unwrap();
        fs::create_dir_all(&folder_tail).unwrap();

        let catalog_fixture = vec![
            CatalogRecord {
                canonical_id: "dlsite:RJ228027".to_string(),
                source: "DLsite".to_string(),
                title: "1room -离家出走的少女-".to_string(),
                dlsite_id: "RJ228027".to_string(),
                ..Default::default()
            },
            CatalogRecord {
                canonical_id: "dlsite:VJ008906".to_string(),
                source: "DLsite".to_string(),
                title: "逆転魔女裁判".to_string(),
                dlsite_id: "VJ008906".to_string(),
                ..Default::default()
            },
            CatalogRecord {
                canonical_id: "dlsite:VJ009525".to_string(),
                source: "DLsite".to_string(),
                title: "逆転魔女裁判2".to_string(),
                dlsite_id: "VJ009525".to_string(),
                ..Default::default()
            },
            CatalogRecord {
                canonical_id: "dlsite:VJ009891".to_string(),
                source: "DLsite".to_string(),
                title: "巨乳大魔王".to_string(),
                dlsite_id: "VJ009891".to_string(),
                ..Default::default()
            },
            CatalogRecord {
                canonical_id: "dlsite:RJ337973".to_string(),
                source: "DLsite".to_string(),
                title: "爆乳天国エンジェルビッチーズ".to_string(),
                alt_titles: vec!["Heavenly Badonkers".to_string()],
                dlsite_id: "RJ337973".to_string(),
                steam_appid: "2409130".to_string(),
                patch_status: "不需補丁".to_string(),
                ..Default::default()
            },
            CatalogRecord {
                canonical_id: "dlsite:RJ00001004".to_string(),
                source: "DLsite".to_string(),
                title: "口淫風俗店".to_string(),
                dlsite_id: "RJ00001004".to_string(),
                ra_id: "RA00001001".to_string(),
                ..Default::default()
            },
        ];
        let mut meta_fixture = MetadataMap::new();
        meta_fixture.insert(
            "1room_v1.2.3a_ch".to_string(),
            GameMeta {
                rj: "RJ228027".to_string(),
                tags: vec!["純愛".to_string()],
                ..Default::default()
            },
        );
        meta_fixture.insert(
            "1room_v1.2.3a_xh".to_string(),
            GameMeta {
                rj: "RJ228027".to_string(),
                ..Default::default()
            },
        );
        meta_fixture.insert(
            "Sample Installed Game".to_string(),
            GameMeta {
                display_name: "Sample Installed Game".to_string(),
                ..Default::default()
            },
        );
        let unified_fixture = reconcile_library(
            &[
                make_installed_entry("1room_v1.2.3a_ch", folder_1room_ch),
                make_installed_entry("1room_v1.2.3a_xh", folder_1room_xh),
                make_installed_entry("Sample Installed Game", folder_tail),
            ],
            &catalog_fixture,
            &meta_fixture,
            &HashMap::new(),
            &CloudPatchIndex::default(),
        );
        // Both 1room variants remain separate installed entries, Sample Installed Game installed, VJ008906..VJ009891 + RJ337973 + RJ00001004 uninstalled
        assert_eq!(count_by_install_status(&unified_fixture), (8, 3, 5));
        let u_1room_xh = unified_fixture
            .iter()
            .find(|u| u.meta_key == "1room_v1.2.3a_xh")
            .unwrap();
        let res_xh = acquire_local_tags(
            u_1room_xh,
            &catalog_fixture,
            &meta_fixture,
            &HashMap::new(),
            &CloudPatchIndex::default(),
        );
        assert!(res_xh.added_tags.contains(&"純愛".to_string()));
        assert!(unified_fixture
            .iter()
            .any(|u| u.rj == "RJ337973" && u.steam_id == "2409130"));
        assert!(unified_fixture.iter().any(|u| u.rj == "VJ008906"));
        assert!(unified_fixture.iter().any(|u| u.rj == "VJ009525"));
        assert!(unified_fixture.iter().any(|u| u.rj == "VJ009891"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn health_check_detects_all_issue_kinds_and_ignores_shared_ra() {
        let dir = temp_test_dir("health_check");
        let valid_dir = dir.join("ValidGame");
        fs::create_dir_all(&valid_dir).unwrap();
        let valid_exe = valid_dir.join("Game.exe");
        fs::write(&valid_exe, b"MZ").unwrap();
        let valid_cover = dir.join("cover.webp");
        fs::write(&valid_cover, b"RIFF").unwrap();

        let no_exe_dir = dir.join("NoExeGame");
        fs::create_dir_all(&no_exe_dir).unwrap();

        let mut g_ok = make_installed_entry("ValidGame", valid_dir);
        g_ok.exe_path = Some(valid_exe);

        let g_no_exe = make_installed_entry("NoExeGame", no_exe_dir);

        let entries = vec![
            // Healthy entry sharing RA00001001 with entry #2 -> NO DuplicateId for RA!
            UnifiedGameEntry {
                meta_key: "valid_game".to_string(),
                display_name: "健康遊戲".to_string(),
                alt_titles: Vec::new(),
                folder_name: Some("ValidGame".to_string()),
                install_status: InstallStatus::Installed,
                source: "072".to_string(),
                rj: "RJ00001002".to_string(),
                ra: "RA00001001".to_string(),
                steam_id: String::new(),
                release_date: "2025-01-01".to_string(),
                tags: vec!["RPG".to_string()],
                collections: Vec::new(),
                notes: String::new(),
                rating: None,
                last_played_ts: 0,
                added_ts: 0,
                latest_save_ts: 0,
                cover_path: Some(valid_cover.clone()),
                installed: Some(g_ok),
                patch_info: None,
                store_urls: Vec::new(),
                in_curated_catalog: true,
            },
            // Missing exe + missing cover + missing tags + shares RA00001001
            UnifiedGameEntry {
                meta_key: "no_exe_game".to_string(),
                display_name: "缺執行檔遊戲".to_string(),
                alt_titles: Vec::new(),
                folder_name: Some("NoExeGame".to_string()),
                install_status: InstallStatus::Installed,
                source: "072".to_string(),
                rj: "RJ00001003".to_string(),
                ra: "RA00001001".to_string(),
                steam_id: String::new(),
                release_date: String::new(),
                tags: Vec::new(),
                collections: Vec::new(),
                notes: String::new(),
                rating: None,
                last_played_ts: 0,
                added_ts: 0,
                latest_save_ts: 0,
                cover_path: None,
                installed: Some(g_no_exe),
                patch_info: None,
                store_urls: Vec::new(),
                in_curated_catalog: false,
            },
            // Unbound entry duplicating RJ00001002
            UnifiedGameEntry {
                meta_key: "dup_unbound".to_string(),
                display_name: "重複未安裝".to_string(),
                alt_titles: Vec::new(),
                folder_name: None,
                install_status: InstallStatus::Uninstalled,
                source: "DLsite".to_string(),
                rj: "RJ00001002".to_string(),
                ra: String::new(),
                steam_id: String::new(),
                release_date: String::new(),
                tags: vec!["純愛".to_string()],
                collections: Vec::new(),
                notes: String::new(),
                rating: None,
                last_played_ts: 0,
                added_ts: 0,
                latest_save_ts: 0,
                cover_path: Some(valid_cover),
                installed: None,
                patch_info: None,
                store_urls: Vec::new(),
                in_curated_catalog: true,
            },
        ];

        let mut metadata = MetadataMap::new();
        metadata.insert(
            "broken_orphan".to_string(),
            GameMeta {
                display_name: "壞路徑遊戲".to_string(),
                install_path: dir.join("DoesNotExist").to_string_lossy().into_owned(),
                ..Default::default()
            },
        );

        let issues = run_health_check(&entries, &metadata);
        let has = |kind: HealthIssueKind, key: &str| {
            issues.iter().any(|i| i.kind == kind && i.meta_key == key)
        };
        assert!(has(HealthIssueKind::BrokenPath, "broken_orphan"));
        assert!(has(HealthIssueKind::MissingExe, "no_exe_game"));
        assert!(has(HealthIssueKind::MissingCover, "no_exe_game"));
        assert!(has(HealthIssueKind::MissingTags, "no_exe_game"));
        assert!(has(HealthIssueKind::UnboundEntry, "dup_unbound"));

        // DuplicateId should trigger once for RJ00001002, NOT for shared RA00001001
        let dup_issues: Vec<&HealthIssue> = issues
            .iter()
            .filter(|i| i.kind == HealthIssueKind::DuplicateId)
            .collect();
        assert_eq!(dup_issues.len(), 1);
        assert!(dup_issues[0].detail.contains("RJ00001002"));
        assert!(!dup_issues[0].detail.contains("RA00001001"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn catalog_import_preview_and_apply_report_exact_counts_and_errors() {
        let mut meta = MetadataMap::new();
        meta.insert(
            "dlsite:RJ01000001".to_string(),
            GameMeta {
                display_name: "舊名稱".to_string(),
                rj: "RJ01000001".to_string(),
                steam_id: "111111".to_string(),
                source: "Steam".to_string(),
                tags: vec!["RPG".to_string()],
                ..Default::default()
            },
        );

        let csv_data = "\
來源,標題,DLsite編號,Steam AppID,商店連結,patch分類,發售日,標籤
Steam,新名稱,RJ01000001,111111,,A,2025-02-01,純愛
DLsite,全新遊戲,RJ02000002,,,A,2024-12-10,SLG
Steam,衝突遊戲,RJ01000001,999999,,A,,
DLsite,壞資料,NOT_AN_ID,BAD_STEAM,,A,bad-date,
DLsite,, , ,, , ,
";

        let preview = preview_catalog_import_csv(csv_data, &meta);
        assert_eq!(preview.new_count, 1);
        assert_eq!(preview.overwrite_count, 1);
        assert_eq!(preview.conflict_count, 1);
        assert!(preview.parse_error_count >= 3);
        assert_eq!(preview.new_entries[0].line_number, 3);
        assert_eq!(preview.overwrites[0].line_number, 2);
        assert_eq!(preview.conflicts[0].line_number, 4);
        assert!(preview
            .parse_errors
            .iter()
            .any(|(ln, msg)| *ln == 5 && msg.contains("DLsite")));
        assert!(preview
            .parse_errors
            .iter()
            .any(|(ln, msg)| *ln == 5 && msg.contains("Steam")));
        assert!(preview
            .parse_errors
            .iter()
            .any(|(ln, msg)| *ln == 5 && msg.contains("發售日")));
        assert!(preview.parse_errors.iter().any(|(ln, _)| *ln == 6));

        // Apply with overwrite_existing = false keeps existing entry untouched
        let mut meta_no_overwrite = meta.clone();
        let rep_skip = apply_catalog_import_csv(csv_data, &mut meta_no_overwrite, false);
        assert_eq!(rep_skip.imported, 1);
        assert_eq!(
            meta_no_overwrite["dlsite:RJ01000001"].display_name,
            "舊名稱"
        );
        assert!(meta_no_overwrite.contains_key("dlsite:RJ02000002"));
        assert!(!rep_skip.errors.is_empty());

        // Apply with overwrite_existing = true updates matching entry & merges tags
        let mut meta_overwrite = meta;
        let rep_ow = apply_catalog_import_csv(csv_data, &mut meta_overwrite, true);
        assert_eq!(rep_ow.imported, 2);
        let updated = &meta_overwrite["dlsite:RJ01000001"];
        assert_eq!(updated.display_name, "新名稱");
        assert_eq!(updated.release_date, "2025-02-01");
        assert!(updated.tags.contains(&"RPG".to_string()));
        assert!(updated.tags.contains(&"純愛".to_string()));
        assert!(rep_ow
            .errors
            .iter()
            .any(|(ln, msg)| *ln == 4 && msg.contains("衝突")));
    }
}
