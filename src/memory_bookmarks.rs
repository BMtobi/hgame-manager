//! Per-game Memory Address Bookmarks (`memory_bookmarks.json`), loaded strictly on-demand.
//!
//! Never loaded at app startup or polled in the background — zero idle CPU or RAM overhead.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::backup::{app_root, atomic_write, backup_corrupt_file};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryBookmark {
    pub label: String,
    pub address: usize,
    pub value_type: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct BookmarkStore {
    #[serde(default)]
    games: BTreeMap<String, Vec<MemoryBookmark>>,
}

fn bookmarks_file() -> PathBuf {
    app_root().join("memory_bookmarks.json")
}

fn load_store() -> Result<BookmarkStore, String> {
    let p = bookmarks_file();
    match fs::read_to_string(&p) {
        Ok(txt) => match serde_json::from_str::<BookmarkStore>(&txt) {
            Ok(s) => Ok(s),
            Err(_) => {
                backup_corrupt_file(&p);
                Ok(BookmarkStore::default())
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BookmarkStore::default()),
        Err(e) => Err(format!("讀取 memory_bookmarks.json 失敗: {e}")),
    }
}

fn save_store(store: &BookmarkStore) -> Result<(), String> {
    let txt = serde_json::to_string_pretty(store).map_err(|e| format!("序列化書籤失敗: {e}"))?;
    atomic_write(&bookmarks_file(), txt.as_bytes())
        .map_err(|e| format!("寫入 memory_bookmarks.json 失敗: {e}"))
}

pub fn load_game_bookmarks(game_name: &str) -> Vec<MemoryBookmark> {
    load_store()
        .ok()
        .and_then(|store| store.games.get(game_name).cloned())
        .unwrap_or_default()
}

pub fn save_game_bookmarks(game_name: &str, list: &[MemoryBookmark]) -> Result<(), String> {
    let mut store = load_store()?;
    if list.is_empty() {
        store.games.remove(game_name);
    } else {
        store.games.insert(game_name.to_string(), list.to_vec());
    }
    save_store(&store)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmark_struct_serializes_cleanly() {
        let bm = MemoryBookmark {
            label: "HP".to_string(),
            address: 0x1234_5678,
            value_type: "int32".to_string(),
        };
        let s = serde_json::to_string(&bm).unwrap();
        let back: MemoryBookmark = serde_json::from_str(&s).unwrap();
        assert_eq!(back, bm);
    }
}
