//! Portable application root resolution and automatic backup / restore manager.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::Local;

use crate::error::{CheatError, CheatResult};

/// Resolve the portable root directory (containing `covers/`, `backups/`, `overlays/`, `game_metadata.json`).
/// Cached in `OnceLock` so callers pay zero repeated filesystem walks.
pub fn app_root() -> PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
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
    })
    .clone()
}

pub fn backup_root() -> PathBuf {
    app_root().join("backups")
}

pub fn backup_dir_for_game(game_name: &str) -> PathBuf {
    backup_root().join(sanitize_name(game_name))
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

/// Atomically write `bytes` to `path` via a unique same-directory temp file + `sync_all()` + `rename`.
/// Clears Windows readonly flag if needed and retries briefly on transient sharing violations.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> CheatResult<()> {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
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
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    let tmp_path = path.with_file_name(format!(".{fname}.tmp.{pid}.{nanos}.{seq}"));
    let write_res = (|| -> CheatResult<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = fs::set_permissions(path, perms);
        }
    }

    let mut last_err = None;
    for delay_ms in [0u64, 15, 45, 100] {
        if delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
        match fs::rename(&tmp_path, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                let is_transient = e.kind() == std::io::ErrorKind::PermissionDenied
                    || matches!(e.raw_os_error(), Some(5 | 32));
                last_err = Some(e);
                if !is_transient {
                    break;
                }
            }
        }
    }
    let _ = fs::remove_file(&tmp_path);
    Err(CheatError::Io(last_err.unwrap_or_else(|| {
        std::io::Error::other("atomic_write rename failed")
    })))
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

    let raw = fs::read(file_path)?;

    // 1. Local .orig.bak if not already present (written atomically to prevent partial backup corruption)
    if let Some(fname) = file_path.file_name().and_then(|s| s.to_str()) {
        let orig_bak = file_path.with_file_name(format!("{fname}.orig.bak"));
        if !orig_bak.exists() {
            atomic_write(&orig_bak, &raw)?;
        }
    }

    // 2. Timestamped backup under <app_root>/backups/<game_name>/
    let game_dir = backup_root().join(sanitize_name(game_name));
    fs::create_dir_all(&game_dir)?;

    let ts = Local::now().format("%Y%m%d_%H%M%S");
    let (stem, ext) = save_stem_and_ext(file_path);

    let mut chosen_dst = None;
    for seq in 0..1000u32 {
        let cand_name = if seq == 0 {
            format!("{stem}_{ts}{ext}")
        } else {
            format!("{stem}_{ts}_{seq:02}{ext}")
        };
        let cand_path = game_dir.join(cand_name);
        if let Ok(mut f) = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&cand_path)
        {
            if let Err(e) = f.write_all(&raw).and_then(|_| f.sync_all()) {
                let _ = fs::remove_file(&cand_path);
                return Err(CheatError::Io(e));
            }
            chosen_dst = Some(cand_path);
            break;
        }
    }
    let dst =
        chosen_dst.ok_or_else(|| CheatError::Other("建立備份檔案名稱衝突過多".to_string()))?;
    prune_old_backups(&game_dir, file_path, 15);
    Ok(dst)
}

fn save_pre_restore_snapshot(target_path: &Path) {
    if target_path.exists() {
        if let Some(fname) = target_path.file_name().and_then(|s| s.to_str()) {
            let pre_bak = target_path.with_file_name(format!("{fname}.pre_restore.bak"));
            if let Ok(raw) = fs::read(target_path) {
                let _ = atomic_write(&pre_bak, &raw);
            }
        }
    }
}

pub fn restore_original_backup(file_path: &Path) -> bool {
    if let Some(fname) = file_path.file_name().and_then(|s| s.to_str()) {
        let orig_bak = file_path.with_file_name(format!("{fname}.orig.bak"));
        if orig_bak.exists() {
            if let Ok(bytes) = fs::read(&orig_bak) {
                save_pre_restore_snapshot(file_path);
                return atomic_write(file_path, &bytes).is_ok();
            }
        }
    }
    false
}

#[derive(Debug, Clone)]
pub struct BackupEntry {
    pub path: PathBuf,
    pub file_name: String,
    pub modified_ts: u64,
    pub size_bytes: u64,
    sort_stamp: (u64, u64),
}

fn save_stem_and_ext(save_path: &Path) -> (String, String) {
    let stem = save_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("save")
        .to_string();
    let ext = save_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    (stem, ext)
}

/// Strictly match `YYYYMMDD_HHMMSS` optionally followed by `_\d+` so `file` never collides with `file_1`.
fn parse_backup_stamp(mid: &str) -> Option<(u64, u64)> {
    let b = mid.as_bytes();
    if b.len() < 15 || b[8] != b'_' {
        return None;
    }
    if !b[0..8].iter().all(u8::is_ascii_digit) || !b[9..15].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let ymd = mid[0..8].parse::<u64>().ok()?;
    let hms = mid[9..15].parse::<u64>().ok()?;
    let seq = if b.len() == 15 {
        0
    } else if b[15] == b'_' && b.len() > 16 && b[16..].iter().all(u8::is_ascii_digit) {
        mid[16..].parse::<u64>().ok()?
    } else {
        return None;
    };
    Some((ymd * 1_000_000 + hms, seq))
}

pub fn list_save_backups(game_name: &str, save_path: &Path) -> Vec<BackupEntry> {
    let game_dir = backup_root().join(sanitize_name(game_name));
    list_save_backups_in_dir(&game_dir, save_path)
}

fn list_save_backups_in_dir(game_dir: &Path, save_path: &Path) -> Vec<BackupEntry> {
    let (stem, ext) = save_stem_and_ext(save_path);
    let prefix = format!("{stem}_");
    let mut entries = Vec::new();
    let Ok(rd) = fs::read_dir(game_dir) else {
        return entries;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if !p.is_file() {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let file_name = fname.to_string();
        let Some(after_prefix) = file_name.strip_prefix(&prefix) else {
            continue;
        };
        let Some(mid) = after_prefix.strip_suffix(&ext) else {
            continue;
        };
        let Some(sort_stamp) = parse_backup_stamp(mid) else {
            continue;
        };
        let Ok(meta) = fs::metadata(&p) else {
            continue;
        };
        let modified_ts = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        entries.push(BackupEntry {
            path: p,
            file_name,
            modified_ts,
            size_bytes: meta.len(),
            sort_stamp,
        });
    }
    entries.sort_by(|a, b| {
        b.sort_stamp
            .cmp(&a.sort_stamp)
            .then_with(|| b.modified_ts.cmp(&a.modified_ts))
    });
    entries
}

pub fn restore_backup_file(backup_path: &Path, target_path: &Path) -> CheatResult<()> {
    if !backup_path.exists() {
        return Err(CheatError::NotFound(format!(
            "找不到備份檔案: {}",
            backup_path.display()
        )));
    }
    let bytes = fs::read(backup_path)?;
    save_pre_restore_snapshot(target_path);
    atomic_write(target_path, &bytes)
}

fn prune_old_backups(game_dir: &Path, save_path: &Path, keep: usize) {
    let entries = list_save_backups_in_dir(game_dir, save_path);
    for old in entries.into_iter().skip(keep) {
        let _ = fs::remove_file(old.path);
    }
}

pub const METADATA_BACKUP_KEEP: usize = 20;

pub fn metadata_backup_dir() -> PathBuf {
    backup_root().join("_metadata")
}

/// Compute the next free sequence suffix for a given `YYYYMMDD_HHMMSS` timestamp so
/// rapid back-to-back backups in the same second never reuse a pruned `seq = 0` slot.
fn next_backup_seq_for_ts(backup_dir: &Path, target_path: &Path, ts: &str) -> u32 {
    let (stem, ext) = save_stem_and_ext(target_path);
    let prefix = format!("{stem}_{ts}");
    let mut next_seq = 0u32;
    let Ok(rd) = fs::read_dir(backup_dir) else {
        return 0;
    };
    for ent in rd.flatten() {
        let fname = ent.file_name().to_string_lossy().into_owned();
        let Some(after_prefix) = fname.strip_prefix(&prefix) else {
            continue;
        };
        let Some(mid) = after_prefix.strip_suffix(&ext) else {
            continue;
        };
        if mid.is_empty() {
            next_seq = next_seq.max(1);
        } else if let Some(digits) = mid.strip_prefix('_') {
            if let Ok(n) = digits.parse::<u32>() {
                next_seq = next_seq.max(n.saturating_add(1));
            }
        }
    }
    next_seq
}

/// Save a timestamped snapshot of `meta_path` into `backup_dir`, pruning to `METADATA_BACKUP_KEEP`.
/// Returns `Ok(None)` when `meta_path` does not exist yet.
pub fn create_metadata_backup_in_dir(
    meta_path: &Path,
    backup_dir: &Path,
) -> CheatResult<Option<PathBuf>> {
    if !meta_path.exists() {
        return Ok(None);
    }
    let raw = fs::read(meta_path)?;
    fs::create_dir_all(backup_dir)?;

    let ts = Local::now().format("%Y%m%d_%H%M%S").to_string();
    let (stem, ext) = save_stem_and_ext(meta_path);
    let start_seq = next_backup_seq_for_ts(backup_dir, meta_path, &ts);

    let mut chosen_dst = None;
    for offset in 0..1000u32 {
        let seq = start_seq.saturating_add(offset);
        let cand_name = if seq == 0 {
            format!("{stem}_{ts}{ext}")
        } else {
            format!("{stem}_{ts}_{seq:02}{ext}")
        };
        let cand_path = backup_dir.join(cand_name);
        if let Ok(mut f) = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&cand_path)
        {
            if let Err(e) = f.write_all(&raw).and_then(|_| f.sync_all()) {
                let _ = fs::remove_file(&cand_path);
                return Err(CheatError::Io(e));
            }
            chosen_dst = Some(cand_path);
            break;
        }
    }
    let dst = chosen_dst
        .ok_or_else(|| CheatError::Other("建立 metadata 備份檔案名稱衝突過多".to_string()))?;
    prune_old_backups(backup_dir, meta_path, METADATA_BACKUP_KEEP);
    Ok(Some(dst))
}

/// Save a timestamped snapshot of `game_metadata.json` in `backups/_metadata/` (pruned to last 20).
pub fn create_metadata_backup(meta_path: &Path) -> CheatResult<Option<PathBuf>> {
    create_metadata_backup_in_dir(meta_path, &metadata_backup_dir())
}

/// List metadata backup snapshots in an explicit directory (newest first).
pub fn list_metadata_backups_in_dir(backup_dir: &Path, meta_path: &Path) -> Vec<BackupEntry> {
    list_save_backups_in_dir(backup_dir, meta_path)
}

/// List metadata backup snapshots stored under `backups/_metadata/` (newest first).
#[allow(dead_code)]
pub fn list_metadata_backups() -> Vec<BackupEntry> {
    list_metadata_backups_in_dir(&metadata_backup_dir(), &crate::metadata::meta_file_path())
}

/// Validate JSON and restore a metadata backup snapshot into `target_meta_path`,
/// saving a `.pre_restore.bak` snapshot of the current file first.
pub fn restore_metadata_backup_to(backup_path: &Path, target_meta_path: &Path) -> CheatResult<()> {
    if !backup_path.exists() {
        return Err(CheatError::NotFound(format!(
            "找不到 metadata 備份檔案: {}",
            backup_path.display()
        )));
    }
    let bytes = fs::read(backup_path)?;
    let _parsed: serde_json::Value = serde_json::from_slice(&bytes)?;
    save_pre_restore_snapshot(target_meta_path);
    atomic_write(target_meta_path, &bytes)
}

/// Restore a metadata backup snapshot into the active `game_metadata.json`.
#[allow(dead_code)]
pub fn restore_metadata_backup(backup_path: &Path) -> CheatResult<()> {
    restore_metadata_backup_to(backup_path, &crate::metadata::meta_file_path())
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

    #[test]
    fn backup_list_restore_and_prune() {
        let dir = std::env::temp_dir().join(format!("hgame_backup_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let save_path = dir.join("file1.rpgsave");
        atomic_write(&save_path, b"latest").unwrap();

        let bak_dir = dir.join("baks");
        fs::create_dir_all(&bak_dir).unwrap();
        for i in 0..5 {
            let p = bak_dir.join(format!("file1_2026120{i}_120000.rpgsave"));
            fs::write(&p, format!("snap_{i}")).unwrap();
        }
        // Unrelated files (different stem or prefix collision like file1_extra) must not be listed or pruned
        let other = bak_dir.join("file2_20261201_120000.rpgsave");
        fs::write(&other, b"other").unwrap();
        let prefix_col = bak_dir.join("file1_auto_20261201_120000.rpgsave");
        fs::write(&prefix_col, b"prefix_col").unwrap();

        let list = list_save_backups_in_dir(&bak_dir, &save_path);
        assert_eq!(list.len(), 5);
        assert_eq!(list[0].file_name, "file1_20261204_120000.rpgsave");
        prune_old_backups(&bak_dir, &save_path, 2);
        let after = list_save_backups_in_dir(&bak_dir, &save_path);
        assert_eq!(after.len(), 2);
        assert!(other.exists());
        assert!(prefix_col.exists());

        restore_backup_file(&after[0].path, &save_path).unwrap();
        assert_eq!(fs::read_to_string(&save_path).unwrap(), "snap_4");
        assert!(dir.join("file1.rpgsave.pre_restore.bak").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn metadata_backup_creates_prunes_to_20_and_restores_safely() {
        let dir =
            std::env::temp_dir().join(format!("hgame_meta_backup_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let meta_path = dir.join("game_metadata.json");
        let bak_dir = dir.join("_metadata");

        // Missing file returns Ok(None)
        assert!(create_metadata_backup_in_dir(&meta_path, &bak_dir)
            .unwrap()
            .is_none());

        // Create 23 snapshots -> pruned to last 20
        for i in 0..23u32 {
            let payload = format!(r#"{{"game_{i}":{{"display_name":"Game {i}"}}}}"#);
            atomic_write(&meta_path, payload.as_bytes()).unwrap();
            let snap = create_metadata_backup_in_dir(&meta_path, &bak_dir)
                .unwrap()
                .expect("snapshot created");
            assert!(snap.exists());
        }
        let snaps = list_metadata_backups_in_dir(&bak_dir, &meta_path);
        assert_eq!(snaps.len(), METADATA_BACKUP_KEEP);
        assert!(fs::read_to_string(&snaps[0].path)
            .unwrap()
            .contains("Game 22"));

        // Invalid JSON backup must be rejected without clobbering active metadata
        let bad_snap = bak_dir.join("game_metadata_20261201_000000.json");
        fs::write(&bad_snap, b"{broken").unwrap();
        assert!(restore_metadata_backup_to(&bad_snap, &meta_path).is_err());
        assert!(fs::read_to_string(&meta_path).unwrap().contains("Game 22"));

        // Restore oldest retained snapshot succeeds and writes .pre_restore.bak
        let oldest = snaps.last().expect("oldest retained snapshot");
        let expected = fs::read_to_string(&oldest.path).unwrap();
        restore_metadata_backup_to(&oldest.path, &meta_path).unwrap();
        assert_eq!(fs::read_to_string(&meta_path).unwrap(), expected);
        assert!(dir.join("game_metadata.json.pre_restore.bak").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
