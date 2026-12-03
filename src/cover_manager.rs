//! Cover Cache Manager, Clipboard Image/URL Grabber & Online Cover Downloader.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageBuffer, Rgba, RgbaImage};
use regex::Regex;

use crate::backup::{app_root, sanitize_name};
use crate::error::{CheatError, CheatResult};
use crate::metadata::{build_http_agent, fetch_preview_image_url_by_code};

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
    let mut out_file = fs::File::create(dst_path)?;
    let enc = image::codecs::webp::WebPEncoder::new_lossless(&mut out_file);
    enc.encode(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    )
    .map_err(|e| CheatError::Other(format!("WebP 編碼失敗: {e}")))?;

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

fn download_bytes(url: &str, referer: &str) -> CheatResult<(String, Vec<u8>)> {
    let agent = build_http_agent(12)?;
    let resp = agent
        .get(url)
        .set(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        )
        .set("Referer", referer)
        .set("Cookie", "adultchecked=1; locale=zh-tw")
        .call()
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

pub fn download_image(url: &str) -> CheatResult<DynamicImage> {
    let referer = if url.contains("072project.com") {
        "https://072project.com/"
    } else {
        "https://www.dlsite.com/"
    };
    let (_, raw) = download_bytes(url, referer)?;
    image::load_from_memory(&raw)
        .map_err(|e| CheatError::Other(format!("解析圖片失敗 ({url}): {e}")))
}

pub fn fetch_cover_image_by_code(code: &str) -> CheatResult<DynamicImage> {
    let img_url = fetch_preview_image_url_by_code(code)?;
    download_image(&img_url)
}

/// Download cover image from direct image URL, DLsite work page, Steam store page, or og:image page.
pub fn fetch_cover_image_from_url(url: &str) -> CheatResult<DynamicImage> {
    let url = url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(CheatError::Other(
            "請輸入有效的 http:// 或 https:// 網址".to_string(),
        ));
    }

    // 1. Steam store page URL -> direct header.jpg
    if let Ok(re_steam) = Regex::new(r"(?i)store\.steampowered\.com/app/(\d+)") {
        if let Some(cap) = re_steam.captures(url) {
            let appid = &cap[1];
            let steam_img = format!(
                "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{appid}/header.jpg"
            );
            if let Ok(im) = download_image(&steam_img) {
                return Ok(im);
            }
        }
    }

    // 1.5. 072Project product page URL -> API main_img
    if let Ok(re_072) = Regex::new(r"(?i)072project\.com/.*/shop/(RA\d+)") {
        if let Some(cap) = re_072.captures(url) {
            if let Ok(im) = fetch_cover_image_by_code(&cap[1]) {
                return Ok(im);
            }
        }
    }

    // 2. Direct download
    let (ctype, raw) = download_bytes(url, url)?;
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
            if let Ok(im) = download_image(&full_u) {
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
                if let Ok(im) = download_image(&og_url) {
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
