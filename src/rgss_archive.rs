//! In-memory reader for RPG Maker RGSSAD v1 (.rgssad/.rgss2a) and v3 (.rgss3a) archives.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::error::CheatResult;

fn decrypt_file_data(raw: &[u8], file_key: u32) -> Vec<u8> {
    let mut out = raw.to_vec();
    let mut key = file_key;
    let full_words = out.len() / 4;
    for i in 0..full_words {
        let base = i * 4;
        let word =
            u32::from_le_bytes([out[base], out[base + 1], out[base + 2], out[base + 3]]) ^ key;
        let bytes = word.to_le_bytes();
        out[base..base + 4].copy_from_slice(&bytes);
        key = key.wrapping_mul(7).wrapping_add(3);
    }
    let rem_start = full_words * 4;
    for (idx, byte) in out[rem_start..].iter_mut().enumerate() {
        let shift = (idx % 4) * 8;
        *byte ^= ((key >> shift) & 0xFF) as u8;
    }
    out
}

fn decode_path_name(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.replace('\\', "/").to_lowercase();
    }
    let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(bytes);
    cow.replace('\\', "/").to_lowercase()
}

pub fn read_rgss_archive(
    archive_path: &Path,
    targets: Option<&HashSet<String>>,
) -> CheatResult<HashMap<String, Vec<u8>>> {
    let mut results = HashMap::new();
    if !archive_path.exists() {
        return Ok(results);
    }

    let mut f = File::open(archive_path)?;
    let mut hdr = [0u8; 8];
    if f.read_exact(&mut hdr).is_err() || &hdr[0..6] != b"RGSSAD" {
        return Ok(results);
    }
    let ver = hdr[7];

    if ver == 1 {
        let total_len = f.seek(SeekFrom::End(0))?;
        let mut pos: u64 = 8;
        let mut key: u32 = 0xDEAD_CAFE;

        while pos + 4 <= total_len {
            f.seek(SeekFrom::Start(pos))?;
            let mut buf4 = [0u8; 4];
            f.read_exact(&mut buf4)?;
            let name_len = (u32::from_le_bytes(buf4) ^ key) as usize;
            pos += 4;
            key = key.wrapping_mul(7).wrapping_add(3);
            if name_len > 1024 || pos + (name_len as u64) + 4 > total_len {
                break;
            }
            let mut name_bytes = vec![0u8; name_len];
            f.read_exact(&mut name_bytes)?;
            pos += name_len as u64;
            for b in &mut name_bytes {
                *b ^= (key & 0xFF) as u8;
                key = key.wrapping_mul(7).wrapping_add(3);
            }
            let norm = decode_path_name(&name_bytes);

            f.read_exact(&mut buf4)?;
            let file_size = (u32::from_le_bytes(buf4) ^ key) as usize;
            pos += 4;
            key = key.wrapping_mul(7).wrapping_add(3);
            if pos
                .checked_add(file_size as u64)
                .is_none_or(|end| end > total_len)
            {
                break;
            }

            let want = targets.is_none_or(|set| set.contains(&norm));
            if want {
                let mut raw = vec![0u8; file_size];
                f.read_exact(&mut raw)?;
                results.insert(norm, decrypt_file_data(&raw, key));
                if let Some(set) = targets {
                    if results.len() >= set.len() {
                        break;
                    }
                }
            }
            pos += file_size as u64;
        }
    } else if ver == 3 {
        let total_len = f.seek(SeekFrom::End(0))?;
        f.seek(SeekFrom::Start(8))?;
        let mut seed_buf = [0u8; 4];
        f.read_exact(&mut seed_buf)?;
        let seed = u32::from_le_bytes(seed_buf);
        let base_key = seed.wrapping_mul(9).wrapping_add(3);

        let mut entries: Vec<(String, u64, usize, u32)> = Vec::new();
        let mut entry_buf = [0u8; 16];
        loop {
            if f.read_exact(&mut entry_buf).is_err() {
                break;
            }
            let off = u32::from_le_bytes([entry_buf[0], entry_buf[1], entry_buf[2], entry_buf[3]])
                ^ base_key;
            let sz = u32::from_le_bytes([entry_buf[4], entry_buf[5], entry_buf[6], entry_buf[7]])
                ^ base_key;
            let fkey =
                u32::from_le_bytes([entry_buf[8], entry_buf[9], entry_buf[10], entry_buf[11]])
                    ^ base_key;
            let nlen =
                (u32::from_le_bytes([entry_buf[12], entry_buf[13], entry_buf[14], entry_buf[15]])
                    ^ base_key) as usize;

            if off == 0
                || nlen > 1024
                || (off as u64)
                    .checked_add(sz as u64)
                    .is_none_or(|end| end > total_len)
            {
                break;
            }
            let mut nbuf = vec![0u8; nlen];
            if f.read_exact(&mut nbuf).is_err() {
                break;
            }
            for (i, b) in nbuf.iter_mut().enumerate() {
                let shift = (i % 4) * 8;
                *b ^= ((base_key >> shift) & 0xFF) as u8;
            }
            let norm = decode_path_name(&nbuf);
            entries.push((norm, off as u64, sz as usize, fkey));
        }

        for (norm, off, sz, fkey) in entries {
            let want = targets.is_none_or(|set| set.contains(&norm));
            if want {
                f.seek(SeekFrom::Start(off))?;
                let mut raw = vec![0u8; sz];
                f.read_exact(&mut raw)?;
                results.insert(norm, decrypt_file_data(&raw, fkey));
            }
        }
    }

    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_rgssad_v1_huge_size_does_not_oom() {
        let dir = std::env::temp_dir().join(format!("hgame_rgss_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("corrupt.rgssad");
        // Build a v1 header + 1-byte name "a" + bogus huge file_size (0x7FFF_FFFF)
        let mut key: u32 = 0xDEAD_CAFE;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RGSSAD\x00\x01");
        bytes.extend_from_slice(&(1u32 ^ key).to_le_bytes());
        key = key.wrapping_mul(7).wrapping_add(3);
        bytes.push(b'a' ^ (key & 0xFF) as u8);
        key = key.wrapping_mul(7).wrapping_add(3);
        bytes.extend_from_slice(&(0x7FFF_FFFFu32 ^ key).to_le_bytes());
        std::fs::write(&p, &bytes).unwrap();

        let res = read_rgss_archive(&p, None).expect("must not panic or OOM");
        assert!(res.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
