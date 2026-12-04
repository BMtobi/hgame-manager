//! Portable application root resolution and automatic backup / restore manager.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Local;

use crate::error::{CheatError, CheatResult};

/// Resolve the portable root directory (containing `covers/`, `backups/`, `overlays/`, `game_metadata.json`).
/// Works whether executed from the portable root (`hgame_manager.exe`) or `target\release\hgame_manager.exe`.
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
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            _ => c,
        })
        .collect();
    let trimmed_pre = cleaned.trim().trim_end_matches(['.', ' ']);
    let collapsed = trimmed_pre.replace("..", "_");
    let trimmed = collapsed.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        return "_".to_string();
    }
    let upper = trimmed.to_ascii_uppercase();
    let base = upper.split('.').next().unwrap_or("");
    let is_reserved = matches!(
        base,
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_reserved {
        format!("_{trimmed}")
    } else {
        trimmed.to_string()
    }
}

/// Atomically write `bytes` to `path` via a same-directory temp file + `sync_all()` + `rename`.
/// Prevents truncated/corrupted JSON or save files on crash or cloud-drive sync interruption.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> CheatResult<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    let tmp_path = path.with_file_name(format!(".{fname}.tmp.{pid}.{nanos}"));
    let write_res = (|| -> CheatResult<()> {
        let mut f = File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(CheatError::Io(e));
    }
    Ok(())
}

/// Preserve a corrupt config/metadata file before falling back to defaults so user data is not lost.
pub fn backup_corrupt_file(path: &Path) {
    if !path.exists() {
        return;
    }
    let ts = Local::now().format("%Y%m%d_%H%M%S");
    if let Some(fname) = path.file_name().and_then(|s| s.to_str()) {
        let bak = path.with_file_name(format!("{fname}.corrupt.{ts}.bak"));
        if !bak.exists() {
            let _ = fs::copy(path, bak);
        }
    }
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
            fs::copy(file_path, &orig_bak)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_name_blocks_traversal_and_reserved() {
        assert_eq!(sanitize_name(".."), "_");
        assert_eq!(sanitize_name("CON"), "_CON");
        assert_eq!(sanitize_name("nul.txt"), "_nul.txt");
        assert_eq!(sanitize_name("game: 1/2... "), "game_ 1_2");
    }

    #[test]
    fn atomic_write_creates_and_replaces_cleanly() {
        let dir = std::env::temp_dir().join(format!("hgame_atomic_test_{}", std::process::id()));
        let target = dir.join("test.json");
        atomic_write(&target, b"{\"v\":1}").expect("first atomic_write");
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"v\":1}");
        atomic_write(&target, b"{\"v\":2}").expect("second atomic_write");
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"v\":2}");
        let _ = fs::remove_dir_all(&dir);
    }
}
