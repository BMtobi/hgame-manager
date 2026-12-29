//! Cover Cache Manager, Clipboard Image/URL Grabber & Online Cover Downloader.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageBuffer, Rgba, RgbaImage};
use regex::Regex;

use crate::backup::{app_root, atomic_write, sanitize_name};
use crate::error::{CheatError, CheatResult};
use crate::metadata::{call_with_retry_agent, fetch_preview_image_url_by_code_opts};

pub const COVER_W: u32 = 320;
pub const COVER_H: u32 = 200;

pub fn covers_dir() -> PathBuf {
    app_root().join("covers")
}

pub fn get_cover_cache_path(game_name: &str) -> PathBuf {
    let dir = covers_dir();
    let _ = fs::create_dir_all(&dir);
    dir.join(format!("{}.webp", sanitize_name(game_name)))
}

pub fn find_existing_cover_path(game_name: &str) -> Option<PathBuf> {
    let dir = covers_dir();
    let stem = sanitize_name(game_name);
    let webp = dir.join(format!("{stem}.webp"));
    if webp.exists() {
        return Some(webp);
    }
    let jpg = dir.join(format!("{stem}.jpg"));
    if jpg.exists() {
        return Some(jpg);
    }
    None
}

/// Build an in-memory map of sanitized lowercase cover stems -> paths via a single `read_dir`.
/// Prefers `.webp` over `.jpg` if both exist for the same stem.
pub fn build_cover_index() -> HashMap<String, PathBuf> {
    let mut index = HashMap::new();
    let Ok(rd) = fs::read_dir(covers_dir()) else {
        return index;
    };
    for ent in rd.flatten() {
        let Ok(ft) = ent.file_type() else {
            continue;
        };
        let p = ent.path();
        let is_file = ft.is_file() || (ft.is_symlink() && p.is_file());
        if !is_file {
            continue;
        }
        let Some(ext) = p.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        let is_webp = ext.eq_ignore_ascii_case("webp");
        let is_jpg = !is_webp && ext.eq_ignore_ascii_case("jpg");
        if !is_webp && !is_jpg {
            continue;
        }
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let key = stem.to_ascii_lowercase();
        if is_webp {
            index.insert(key, p);
        } else {
            index.entry(key).or_insert(p);
        }
    }
    index
}

pub fn lookup_cover_in_index(index: &HashMap<String, PathBuf>, game_name: &str) -> Option<PathBuf> {
    let key = sanitize_name(game_name).to_ascii_lowercase();
    index.get(&key).cloned()
}

#[allow(dead_code)]
pub fn find_local_cover_file(game_name: &str) -> Option<PathBuf> {
    find_existing_cover_path(game_name)
}

fn lookup_cover_key_variants(index: &HashMap<String, PathBuf>, raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(hit) = lookup_cover_in_index(index, trimmed) {
        return Some(hit);
    }
    if let Some(stem) = Path::new(trimmed).file_stem().and_then(|s| s.to_str()) {
        if stem != trimmed {
            if let Some(hit) = lookup_cover_in_index(index, stem) {
                return Some(hit);
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_cover_path_in_dir(
    index: &HashMap<String, PathBuf>,
    base_covers_dir: &Path,
    meta_key: &str,
    custom_cover: &str,
    folder_name: Option<&str>,
    rj: &str,
    ra: &str,
    steam_id: &str,
) -> Option<PathBuf> {
    let custom = custom_cover.trim();
    if !custom.is_empty() {
        let direct = Path::new(custom);
        if direct.is_file() {
            return Some(direct.to_path_buf());
        }
        let in_dir = base_covers_dir.join(custom);
        if in_dir.is_file() {
            return Some(in_dir);
        }
        if let Some(hit) = lookup_cover_key_variants(index, custom) {
            return Some(hit);
        }
    }

    if let Some(fname) = folder_name {
        if let Some(hit) = lookup_cover_key_variants(index, fname) {
            return Some(hit);
        }
    }

    if let Some(hit) = lookup_cover_key_variants(index, meta_key) {
        return Some(hit);
    }

    for id in [rj.trim(), ra.trim(), steam_id.trim()] {
        if !id.is_empty() {
            if let Some(hit) = lookup_cover_key_variants(index, id) {
                return Some(hit);
            }
        }
    }
    if !steam_id.trim().is_empty() {
        let prefixed = format!("steam_{}", steam_id.trim());
        if let Some(hit) = lookup_cover_key_variants(index, &prefixed) {
            return Some(hit);
        }
    }

    None
}

pub fn lookup_cover_for_unified(
    index: &HashMap<String, PathBuf>,
    meta_key: &str,
    custom_cover: &str,
    folder_name: Option<&str>,
    rj: &str,
    ra: &str,
    steam_id: &str,
) -> Option<PathBuf> {
    resolve_cover_path_in_dir(
        index,
        &covers_dir(),
        meta_key,
        custom_cover,
        folder_name,
        rj,
        ra,
        steam_id,
    )
}

#[allow(dead_code)]
#[allow(clippy::too_many_arguments)]
pub fn resolve_cover_path_for_entry(
    index: &HashMap<String, PathBuf>,
    meta_key: &str,
    custom_cover: &str,
    folder_name: Option<&str>,
    rj: &str,
    ra: &str,
    steam_id: &str,
) -> Option<PathBuf> {
    lookup_cover_for_unified(index, meta_key, custom_cover, folder_name, rj, ra, steam_id)
}

fn contains_code_token(stem_low: &str, code_low: &str) -> bool {
    if code_low.is_empty() {
        return false;
    }
    let bytes = stem_low.as_bytes();
    let code_bytes = code_low.as_bytes();
    if bytes.len() < code_bytes.len() {
        return false;
    }
    for (idx, _) in stem_low.match_indices(code_low) {
        let left_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let right_idx = idx + code_bytes.len();
        let right_ok = right_idx == bytes.len() || !bytes[right_idx].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
    }
    false
}

/// Find cover stems in `index` that match a game's IDs (`rj`/`ra`/`steam_id`),
/// useful as offline cross-reference hints in local tag acquisition.
#[allow(dead_code)]
pub fn list_local_cover_hints(
    index: &HashMap<String, PathBuf>,
    rj: &str,
    ra: &str,
    steam_id: &str,
) -> Vec<String> {
    let mut hints = Vec::new();
    let rj_low = rj.trim().to_ascii_lowercase();
    let ra_low = ra.trim().to_ascii_lowercase();
    let steam_low = steam_id.trim().to_ascii_lowercase();
    if rj_low.is_empty() && ra_low.is_empty() && steam_low.is_empty() {
        return hints;
    }
    for (stem_low, path) in index {
        let matched = contains_code_token(stem_low, &rj_low)
            || contains_code_token(stem_low, &ra_low)
            || (!steam_low.is_empty()
                && (stem_low == &steam_low || stem_low == &format!("steam_{steam_low}")));
        if matched {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                hints.push(stem.to_string());
            }
        }
    }
    hints.sort();
    hints.dedup();
    hints
}

/// Resize/crop image nicely to 320x200 16:10 cover card and save as WebP.
pub fn save_standardized_cover(img: &DynamicImage, dst_path: &Path) -> CheatResult<PathBuf> {
    if let Some(parent) = dst_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return Err(CheatError::Other("圖片尺寸為 0，無法套用".to_string()));
    }
    let mut rgb_flat = RgbaImage::from_pixel(w, h, Rgba([18, 22, 32, 255]));
    imageops::overlay(&mut rgb_flat, &rgba, 0, 0);
    let src = DynamicImage::ImageRgba8(rgb_flat);

    let ratio = (w as f32) / (h.max(1) as f32);
    let final_img = if (0.85..=2.4).contains(&ratio) {
        src.resize_to_fill(COVER_W, COVER_H, FilterType::Lanczos3)
    } else {
        // Darkened backdrop + centered full image
        let backdrop = src
            .resize_to_fill(COVER_W, COVER_H, FilterType::Triangle)
            .to_rgba8();
        let mut canvas = ImageBuffer::from_fn(COVER_W, COVER_H, |x, y| {
            let p = backdrop.get_pixel(x, y);
            let r = ((p[0] as f32) * 0.35 + 13.0 * 0.65) as u8;
            let g = ((p[1] as f32) * 0.35 + 17.0 * 0.65) as u8;
            let b = ((p[2] as f32) * 0.35 + 23.0 * 0.65) as u8;
            Rgba([r, g, b, 255])
        });
        let thumb = src
            .resize(COVER_W - 12, COVER_H - 12, FilterType::Lanczos3)
            .to_rgba8();
        let ox = (COVER_W.saturating_sub(thumb.width()) / 2) as i64;
        let oy = (COVER_H.saturating_sub(thumb.height()) / 2) as i64;
        imageops::overlay(&mut canvas, &thumb, ox, oy);
        DynamicImage::ImageRgba8(canvas)
    };

    let rgb = final_img.to_rgb8();
    let mut encoded = Vec::new();
    let enc = image::codecs::webp::WebPEncoder::new_lossless(Cursor::new(&mut encoded));
    enc.encode(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    )
    .map_err(|e| CheatError::Other(format!("WebP 編碼失敗: {e}")))?;
    atomic_write(dst_path, &encoded)?;

    // Clean up any legacy .jpg cover for the same game
    let legacy_jpg = dst_path.with_extension("jpg");
    if legacy_jpg != dst_path && legacy_jpg.exists() {
        let _ = fs::remove_file(&legacy_jpg);
    }

    Ok(dst_path.to_path_buf())
}

pub fn set_custom_cover_from_file(game_name: &str, image_file: &Path) -> CheatResult<PathBuf> {
    let img = image::open(image_file)
        .map_err(|e| CheatError::Other(format!("無法開啟圖片 {}: {e}", image_file.display())))?;
    let dst = get_cover_cache_path(game_name);
    save_standardized_cover(&img, &dst)
}

pub fn set_custom_cover_from_image(game_name: &str, img: &DynamicImage) -> CheatResult<PathBuf> {
    let dst = get_cover_cache_path(game_name);
    save_standardized_cover(img, &dst)
}

fn host_key_for_url(url: &str) -> &'static str {
    let without_scheme = url
        .trim()
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url.trim());
    let authority = without_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if host == "072project.com" || host.ends_with(".072project.com") {
        "072project"
    } else if host.contains("steam") || host.contains("akamai") {
        "steam"
    } else if host.contains("dlsite") {
        "dlsite"
    } else {
        "external"
    }
}

fn download_bytes_opts(
    url: &str,
    referer: &str,
    cancel: Option<&AtomicBool>,
) -> CheatResult<(String, Vec<u8>)> {
    let host_key = host_key_for_url(url);
    let resp = call_with_retry_agent(host_key, cancel, |agent| {
        let mut req = agent
            .get(url)
            .set(
                "User-Agent",
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            )
            .set("Referer", referer);
        if host_key == "dlsite" {
            req = req.set("Cookie", "adultchecked=1; locale=zh-tw");
        }
        req
    })
    .map_err(|e| CheatError::Network(format!("下載失敗 ({url}): {e}")))?;

    let ctype = resp
        .header("Content-Type")
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut buf = Vec::new();
    resp.into_reader()
        .take(20 * 1024 * 1024)
        .read_to_end(&mut buf)?;
    Ok((ctype, buf))
}

fn download_image_opts(url: &str, cancel: Option<&AtomicBool>) -> CheatResult<DynamicImage> {
    let url_low = url.to_ascii_lowercase();
    let referer = if url_low.contains("072project.com") {
        "https://072project.com/"
    } else if url_low.contains("dlsite") {
        "https://www.dlsite.com/"
    } else if url_low.contains("steam") {
        "https://store.steampowered.com/"
    } else {
        url
    };
    let (_, raw) = download_bytes_opts(url, referer, cancel)?;
    image::load_from_memory(&raw)
        .map_err(|e| CheatError::Other(format!("解析圖片失敗 ({url}): {e}")))
}

pub fn fetch_cover_image_by_code_opts(
    code: &str,
    cancel: Option<&AtomicBool>,
) -> CheatResult<DynamicImage> {
    let img_url = fetch_preview_image_url_by_code_opts(code, cancel)?;
    download_image_opts(&img_url, cancel)
}

pub fn fetch_cover_image_by_code(code: &str) -> CheatResult<DynamicImage> {
    fetch_cover_image_by_code_opts(code, None)
}

pub fn fetch_cover_image_from_url(url: &str) -> CheatResult<DynamicImage> {
    fetch_cover_image_from_url_opts(url, None)
}

/// Download cover image from direct image URL, DLsite work page, Steam store page, or og:image page.
pub fn fetch_cover_image_from_url_opts(
    url: &str,
    cancel: Option<&AtomicBool>,
) -> CheatResult<DynamicImage> {
    let url = url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(CheatError::Other(
            "請輸入有效的 http:// 或 https:// 網址".to_string(),
        ));
    }

    // 1. Steam store page URL -> appdetails header_image (supports hashed modern CDN paths), then legacy header.jpg fallback
    if let Ok(re_steam) = Regex::new(r"(?i)store\.steampowered\.com/app/(\d+)") {
        if let Some(cap) = re_steam.captures(url) {
            let appid = &cap[1];
            if let Ok(im) = fetch_cover_image_by_code_opts(appid, cancel) {
                return Ok(im);
            }
            for legacy_url in [
                format!(
                    "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{appid}/header.jpg"
                ),
                format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{appid}/header.jpg"),
            ] {
                if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
                    return Err(CheatError::Other("已取消".to_string()));
                }
                if let Ok(im) = download_image_opts(&legacy_url, cancel) {
                    return Ok(im);
                }
            }
        }
    }

    // 1.5. 072Project product page URL -> API main_img
    if let Ok(re_072) = Regex::new(r"(?i)072project\.com/.*/shop/(RA\d+)") {
        if let Some(cap) = re_072.captures(url) {
            if let Ok(im) = fetch_cover_image_by_code_opts(&cap[1], cancel) {
                return Ok(im);
            }
        }
    }

    // 2. Direct download
    let (ctype, raw) = download_bytes_opts(url, url, cancel)?;
    let looks_like_image = ctype.contains("image/")
        || raw.starts_with(b"\x89PNG")
        || raw.starts_with(b"\xff\xd8\xff")
        || raw.starts_with(b"RIFF")
        || raw.starts_with(b"GIF8");

    if looks_like_image {
        return image::load_from_memory(&raw)
            .map_err(|e| CheatError::Other(format!("無法解析下載的圖片: {e}")));
    }

    // 3. Parse HTML for DLsite _img_main or og:image
    let html = String::from_utf8_lossy(&raw);
    if let Ok(re_dl) = Regex::new(
        r#"(?:https?:)?//img\.dlsite\.jp/(?:modpub|resize)/images2/work/(?:doujin|professional)/[A-Z]+\d+/[A-Z]+\d+_img_main[^"'\s>]*\.(?:jpg|webp|png)"#,
    ) {
        if let Some(m) = re_dl.find(&html) {
            let u = m.as_str();
            let full_u = if u.starts_with("//") {
                format!("https:{u}")
            } else {
                u.to_string()
            };
            if let Ok(im) = download_image_opts(&full_u, cancel) {
                return Ok(im);
            }
        }
    }

    for pat in [
        r#"(?i)<meta[^>]+property=["']og:image["'][^>]+content=["']([^"']+)["']"#,
        r#"(?i)<meta[^>]+content=["']([^"']+)["'][^>]+property=["']og:image["']"#,
    ] {
        if let Ok(re_og) = Regex::new(pat) {
            if let Some(cap) = re_og.captures(&html) {
                let mut og_url = cap[1].trim().to_string();
                if og_url.starts_with("//") {
                    og_url = format!("https:{og_url}");
                }
                if let Ok(im) = download_image_opts(&og_url, cancel) {
                    return Ok(im);
                }
            }
        }
    }

    Err(CheatError::Other(
        "無法從此網址解析出圖片，請確認是否為圖片直連網址、DLsite 或 Steam 商品頁面".to_string(),
    ))
}

/// Grab an image directly from the Windows clipboard (image bitmap, copied URL, or local file path).
pub fn grab_image_from_clipboard() -> CheatResult<(DynamicImage, String)> {
    let mut clip =
        arboard::Clipboard::new().map_err(|e| CheatError::Other(format!("無法存取剪貼簿: {e}")))?;

    if let Ok(img_data) = clip.get_image() {
        let rgba = RgbaImage::from_raw(
            img_data.width as u32,
            img_data.height as u32,
            img_data.bytes.into_owned(),
        )
        .ok_or_else(|| CheatError::Other("剪貼簿圖片像素資料無效".to_string()))?;
        return Ok((DynamicImage::ImageRgba8(rgba), "剪貼簿圖片".to_string()));
    }

    if let Ok(text) = clip.get_text() {
        let t = text.trim().trim_matches('"');
        if t.starts_with("http://") || t.starts_with("https://") {
            let im = fetch_cover_image_from_url(t)?;
            return Ok((im, format!("剪貼簿網址 ({t})")));
        }
        let p = PathBuf::from(t);
        if p.exists() && p.is_file() {
            let im = image::open(&p)
                .map_err(|e| CheatError::Other(format!("無法開啟剪貼簿路徑圖片: {e}")))?;
            return Ok((im, format!("剪貼簿檔案 ({})", p.display())));
        }
    }

    Err(CheatError::Other(
        "剪貼簿中沒有圖片、圖片網址或圖片檔案路徑。\n提示：在瀏覽器右鍵「複製圖片」或 Win+Shift+S 截圖後再貼上。".to_string(),
    ))
}

// ---------------------------------------------------------------------------
// Safe Orphan Cover Cleaner
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrphanCoverScan {
    pub files: Vec<(PathBuf, u64)>,
    pub total_bytes: u64,
}

fn is_cover_image_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "webp" | "jpg" | "jpeg" | "png" | "bmp" | "gif"
    )
}

fn insert_live_cover_ref(refs: &mut HashSet<String>, raw: &str) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    refs.insert(trimmed.to_ascii_lowercase());
    refs.insert(sanitize_name(trimmed).to_ascii_lowercase());

    let p = Path::new(trimmed);
    if let Some(fname) = p.file_name().and_then(|s| s.to_str()) {
        if !fname.is_empty() {
            refs.insert(fname.to_ascii_lowercase());
            refs.insert(sanitize_name(fname).to_ascii_lowercase());
        }
    }
    if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
        if !stem.is_empty() {
            refs.insert(stem.to_ascii_lowercase());
            refs.insert(sanitize_name(stem).to_ascii_lowercase());
        }
    }
}

/// Scan `covers_dir` (non-recursive) for image files not referenced by any installed/uninstalled
/// entry or metadata record. Never touches `.orig`, `.bak`, subdirectories, or files outside `covers_dir`.
#[allow(dead_code)]
pub fn scan_orphan_covers_in_dir(
    covers_dir: &Path,
    entries: &[crate::catalog::UnifiedGameEntry],
    metadata: &crate::metadata::MetadataMap,
) -> OrphanCoverScan {
    let mut live_refs: HashSet<String> = HashSet::new();

    for entry in entries {
        if let Some(cp) = entry.cover_path.as_deref() {
            if let Some(fname) = cp.file_name().and_then(|s| s.to_str()) {
                insert_live_cover_ref(&mut live_refs, fname);
            }
            if let Some(stem) = cp.file_stem().and_then(|s| s.to_str()) {
                insert_live_cover_ref(&mut live_refs, stem);
            }
        }
        insert_live_cover_ref(&mut live_refs, &entry.meta_key);
        if let Some(fname) = entry.folder_name.as_deref() {
            insert_live_cover_ref(&mut live_refs, fname);
        }
        insert_live_cover_ref(&mut live_refs, &entry.rj);
        insert_live_cover_ref(&mut live_refs, &entry.ra);
        let st = entry.steam_id.trim();
        if !st.is_empty() {
            insert_live_cover_ref(&mut live_refs, st);
            insert_live_cover_ref(&mut live_refs, &format!("steam_{st}"));
        }
    }

    for (key, meta) in metadata {
        insert_live_cover_ref(&mut live_refs, key);
        insert_live_cover_ref(&mut live_refs, &meta.rj);
        insert_live_cover_ref(&mut live_refs, &meta.ra);
        let st = meta.steam_id.trim();
        if !st.is_empty() {
            insert_live_cover_ref(&mut live_refs, st);
            insert_live_cover_ref(&mut live_refs, &format!("steam_{st}"));
        }
        insert_live_cover_ref(&mut live_refs, &meta.custom_cover);
    }

    let Ok(rd) = fs::read_dir(covers_dir) else {
        return OrphanCoverScan::default();
    };

    let mut files = Vec::new();
    for ent in rd.flatten() {
        let Ok(ft) = ent.file_type() else {
            continue;
        };
        if !ft.is_file() {
            continue;
        }
        let p = ent.path();
        let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let fname_low = fname.to_ascii_lowercase();
        if fname_low.contains(".orig") || fname_low.ends_with(".bak") {
            continue;
        }
        let Some(ext) = p.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        if !is_cover_image_ext(ext) {
            continue;
        }
        let stem_low = p
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let stem_sanitized = sanitize_name(&stem_low).to_ascii_lowercase();

        if live_refs.contains(&fname_low)
            || live_refs.contains(&stem_low)
            || live_refs.contains(&stem_sanitized)
        {
            continue;
        }

        let size = ent.metadata().map(|m| m.len()).unwrap_or(0);
        files.push((p, size));
    }

    files.sort_by(|a, b| {
        let an =
            a.0.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
        let bn =
            b.0.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
        an.cmp(&bn).then_with(|| a.0.cmp(&b.0))
    });
    let total_bytes = files.iter().map(|(_, sz)| *sz).sum();
    OrphanCoverScan { files, total_bytes }
}

/// Scan the active `<app_root>/covers` directory for unreferenced cover images.
#[allow(dead_code)]
pub fn scan_orphan_covers(
    entries: &[crate::catalog::UnifiedGameEntry],
    metadata: &crate::metadata::MetadataMap,
) -> OrphanCoverScan {
    scan_orphan_covers_in_dir(&covers_dir(), entries, metadata)
}

/// Safely delete specified orphan cover files inside `covers_dir`.
/// Strictly rejects any path whose canonical parent directory is not `covers_dir`,
/// as well as symlinks or non-files. Returns `(deleted_count, freed_bytes, errors)`.
#[allow(dead_code)]
pub fn delete_orphan_covers_in_dir(
    covers_dir: &Path,
    paths: &[PathBuf],
) -> (usize, u64, Vec<String>) {
    let mut deleted = 0usize;
    let mut freed = 0u64;
    let mut errors = Vec::new();

    let canon_dir = match fs::canonicalize(covers_dir) {
        Ok(d) => d,
        Err(e) => {
            if !paths.is_empty() {
                errors.push(format!("無法存取封面目錄 {}: {e}", covers_dir.display()));
            }
            return (0, 0, errors);
        }
    };

    for p in paths {
        let meta = match fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(e) => {
                errors.push(format!("找不到檔案 {}: {e}", p.display()));
                continue;
            }
        };
        if !meta.file_type().is_file() {
            errors.push(format!("已略過非一般檔案（拒絕刪除）: {}", p.display()));
            continue;
        }
        let canon_p = match fs::canonicalize(p) {
            Ok(cp) => cp,
            Err(e) => {
                errors.push(format!("無法解析路徑 {}: {e}", p.display()));
                continue;
            }
        };
        if canon_p.parent() != Some(canon_dir.as_path()) {
            errors.push(format!("已拒絕刪除 covers 目錄外的檔案: {}", p.display()));
            continue;
        }
        let sz = meta.len();
        match fs::remove_file(&canon_p) {
            Ok(()) => {
                deleted += 1;
                freed = freed.saturating_add(sz);
            }
            Err(e) => {
                errors.push(format!("刪除失敗 {}: {e}", p.display()));
            }
        }
    }

    (deleted, freed, errors)
}

/// Safely delete specified orphan cover files inside the active `<app_root>/covers` directory.
#[allow(dead_code)]
pub fn delete_orphan_covers(paths: &[PathBuf]) -> (usize, u64, Vec<String>) {
    delete_orphan_covers_in_dir(&covers_dir(), paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_cover_lookup_precedence_and_fallbacks() {
        let dir = std::env::temp_dir().join(format!("hgame_cover_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let custom_p = dir.join("my_custom.webp");
        let folder_p = dir.join("folder_a.webp");
        let meta_p = dir.join("dlsite_rj01000001.webp");
        let rj_p = dir.join("rj01000001.webp");
        let ra_p = dir.join("ra25000001.webp");
        let steam_p = dir.join("steam_3711590.webp");
        for p in [&custom_p, &folder_p, &meta_p, &rj_p, &ra_p, &steam_p] {
            fs::write(p, b"webp").unwrap();
        }

        let mut idx = HashMap::new();
        idx.insert("folder_a".to_string(), folder_p.clone());
        idx.insert("dlsite_rj01000001".to_string(), meta_p.clone());
        idx.insert("rj01000001".to_string(), rj_p.clone());
        idx.insert("ra25000001".to_string(), ra_p.clone());
        idx.insert("steam_3711590".to_string(), steam_p.clone());

        // 1. custom_cover wins over folder_name / meta_key / IDs
        assert_eq!(
            resolve_cover_path_in_dir(
                &idx,
                &dir,
                "dlsite:RJ01000001",
                "my_custom.webp",
                Some("folder_a"),
                "RJ01000001",
                "RA25000001",
                "3711590",
            ),
            Some(custom_p)
        );
        // 2. folder_name wins over meta_key
        assert_eq!(
            resolve_cover_path_in_dir(
                &idx,
                &dir,
                "dlsite:RJ01000001",
                "",
                Some("folder_a"),
                "RJ01000001",
                "RA25000001",
                "3711590",
            ),
            Some(folder_p)
        );
        // 3. meta_key wins over raw IDs
        assert_eq!(
            resolve_cover_path_in_dir(
                &idx,
                &dir,
                "dlsite:RJ01000001",
                "",
                None,
                "RJ01000001",
                "RA25000001",
                "3711590",
            ),
            Some(meta_p)
        );
        // 4. RJ -> RA -> steam_<id>
        assert_eq!(
            resolve_cover_path_in_dir(
                &idx,
                &dir,
                "other",
                "",
                None,
                "RJ01000001",
                "RA25000001",
                "3711590"
            ),
            Some(rj_p)
        );
        assert_eq!(
            resolve_cover_path_in_dir(&idx, &dir, "other", "", None, "", "RA25000001", "3711590"),
            Some(ra_p)
        );
        assert_eq!(
            resolve_cover_path_in_dir(&idx, &dir, "other", "", None, "", "", "3711590"),
            Some(steam_p)
        );

        let hints = list_local_cover_hints(&idx, "RJ01000001", "", "3711590");
        assert!(hints.iter().any(|h| h == "rj01000001"));
        assert!(hints.iter().any(|h| h == "steam_3711590"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn orphan_cover_scan_and_safe_delete() {
        use crate::catalog::{InstallStatus, UnifiedGameEntry};
        use crate::metadata::{GameMeta, MetadataMap};

        let root = std::env::temp_dir().join(format!("hgame_orphan_cover_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let cdir = root.join("covers");
        let outside_dir = root.join("outside");
        fs::create_dir_all(&cdir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();

        let installed_cov = cdir.join("installed_game.webp");
        let uninstalled_cov = cdir.join("rj990111.webp");
        let custom_cov = cdir.join("special_custom.png");
        let orphan_a = cdir.join("stale_old_game.webp");
        let orphan_b = cdir.join("removed_thumb.jpg");
        let orig_bak = cdir.join("keep.webp.orig.bak");
        let outside_file = outside_dir.join("do_not_delete.webp");

        fs::write(&installed_cov, vec![1u8; 100]).unwrap();
        fs::write(&uninstalled_cov, vec![2u8; 120]).unwrap();
        fs::write(&custom_cov, vec![3u8; 140]).unwrap();
        fs::write(&orphan_a, vec![4u8; 200]).unwrap();
        fs::write(&orphan_b, vec![5u8; 300]).unwrap();
        fs::write(&orig_bak, vec![6u8; 50]).unwrap();
        fs::write(&outside_file, vec![7u8; 80]).unwrap();

        let entries = vec![
            UnifiedGameEntry {
                meta_key: "installed_game".to_string(),
                display_name: "Installed".to_string(),
                alt_titles: Vec::new(),
                folder_name: Some("installed_game".to_string()),
                install_status: InstallStatus::Installed,
                source: "DLsite".to_string(),
                rj: String::new(),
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
                cover_path: Some(installed_cov.clone()),
                installed: None,
                patch_info: None,
                store_urls: Vec::new(),
                in_curated_catalog: false,
            },
            UnifiedGameEntry {
                meta_key: "dlsite:RJ990111".to_string(),
                display_name: "Catalog Only".to_string(),
                alt_titles: Vec::new(),
                folder_name: None,
                install_status: InstallStatus::Uninstalled,
                source: "DLsite".to_string(),
                rj: "RJ990111".to_string(),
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
                in_curated_catalog: true,
            },
        ];

        let mut meta = MetadataMap::new();
        meta.insert(
            "steam:424242".to_string(),
            GameMeta {
                custom_cover: "special_custom.png".to_string(),
                ..Default::default()
            },
        );

        let scan = scan_orphan_covers_in_dir(&cdir, &entries, &meta);
        assert_eq!(scan.files.len(), 2);
        assert_eq!(scan.total_bytes, 500);
        let found_names: Vec<&str> = scan
            .files
            .iter()
            .filter_map(|(p, _)| p.file_name().and_then(|s| s.to_str()))
            .collect();
        assert_eq!(
            found_names,
            vec!["removed_thumb.jpg", "stale_old_game.webp"]
        );

        // Attempt deleting both orphans plus an outside path (must reject outside path!)
        let mut to_delete: Vec<PathBuf> = scan.files.iter().map(|(p, _)| p.clone()).collect();
        to_delete.push(outside_file.clone());
        let (deleted, freed, errors) = delete_orphan_covers_in_dir(&cdir, &to_delete);
        assert_eq!(deleted, 2);
        assert_eq!(freed, 500);
        assert_eq!(errors.len(), 1);
        assert!(!orphan_a.exists());
        assert!(!orphan_b.exists());
        assert!(installed_cov.exists());
        assert!(uninstalled_cov.exists());
        assert!(custom_cov.exists());
        assert!(orig_bak.exists());
        assert!(outside_file.exists());

        let _ = fs::remove_dir_all(&root);
    }
}
