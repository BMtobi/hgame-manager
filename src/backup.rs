//! Portable application root resolution and automatic backup / restore manager.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;

use crate::error::{CheatError, CheatResult};

/// Resolve the portable root directory (containing `covers/`, `backups/`, `overlays/`, `game_metadata.json`).
/// Works whether executed from `hgame_manager.exe` or `target\release\hgame_manager.exe`.
pub fn app_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent().map(Path::to_path_buf);
        for _ in 0..4 {
            if let Some(dir) = cur {
                if dir.join("overlays").exists() || dir.join("covers").exists() {
                    return dir;
                }
                cur = dir.parent().map(Path::to_path_buf);
            } else {
                break;
            }
        }
        if let Some(parent) = exe.parent() {
            return parent.to_path_buf();
        }
    }
    PathBuf::from(".")
}

pub fn backup_root() -> PathBuf {
    app_root().join("backups")
}

pub fn sanitize_name(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ => c,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn create_save_backup(file_path: &Path, game_name: &str) -> CheatResult<PathBuf> {
    if !file_path.exists() {
        return Err(CheatError::SaveFormat(format!(
            "Save file not found: {}",
            file_path.display()
        )));
    }

    // 1. Local .orig.bak if not already present
    if let Some(fname) = file_path.file_name().and_then(|s| s.to_str()) {
        let orig_bak = file_path.with_file_name(format!("{fname}.orig.bak"));
        if !orig_bak.exists() {
            let _ = fs::copy(file_path, &orig_bak);
        }
    }

    // 2. Timestamped backup under <app_root>/backups/<game_name>/
    let game_dir = backup_root().join(sanitize_name(game_name));
    fs::create_dir_all(&game_dir)?;

    let ts = Local::now().format("%Y%m%d_%H%M%S");
    let stem = file_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("save");
    let ext = file_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();

    let dst = game_dir.join(format!("{stem}_{ts}{ext}"));
    fs::copy(file_path, &dst)?;
    Ok(dst)
}

pub fn restore_original_backup(file_path: &Path) -> bool {
    if let Some(fname) = file_path.file_name().and_then(|s| s.to_str()) {
        let orig_bak = file_path.with_file_name(format!("{fname}.orig.bak"));
        if orig_bak.exists() {
            return fs::copy(&orig_bak, file_path).is_ok();
        }
    }
    false
}
