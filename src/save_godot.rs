//! Godot Text Resource / ConfigFile (`.tres` / `.cfg` / `.ini`) Save Editor.
//!
//! Line-preserving parser/writer: preserves `[gd_resource]`, `[ext_resource]`,
//! comments, multiline values, UTF-8 BOM, and complex Godot expressions verbatim
//! while allowing safe editing of single-line scalar bool/int/float/string fields.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::backup::{atomic_write, create_save_backup};
use crate::error::{CheatError, CheatResult};

const MAX_GODOT_TEXT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_LINES: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScalarKind {
    Bool,
    Int,
    Float,
    QuotedString,
    BareValue,
    ReadOnlyExpr,
}

#[derive(Debug, Clone)]
struct GodotField {
    line_idx: usize,
    raw_key: String,
    display_key: String,
    kind: ScalarKind,
    value: String,
}

pub struct GodotTextSaveEditor {
    pub save_path: PathBuf,
    pub game_name: String,
    lines: Vec<String>,
    line_ending: &'static str,
    had_bom: bool,
    fields: Vec<GodotField>,
    index_by_key: HashMap<String, usize>,
}

/// Parses a single properly-terminated Godot double-quoted string literal and unescapes it.
fn parse_godot_quoted_string(t: &str) -> Option<String> {
    let mut chars = t.chars();
    if chars.next()? != '"' {
        return None;
    }
    let mut out = String::with_capacity(t.len());
    let mut closed = false;
    while let Some(c) = chars.next() {
        if c == '"' {
            closed = true;
            break;
        }
        if c == '\\' {
            match chars.next()? {
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
        } else {
            out.push(c);
        }
    }
    if closed && chars.next().is_none() {
        Some(out)
    } else {
        None
    }
}

/// Tracks open quote & bracket/brace/paren nesting across lines to avoid corrupting multiline values.
fn update_multiline_state(s: &str, in_quote: &mut bool, depth: &mut i32) {
    let mut escaped = false;
    for c in s.chars() {
        if *in_quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                *in_quote = false;
            }
        } else {
            match c {
                '"' => *in_quote = true,
                '[' | '{' | '(' => *depth += 1,
                ']' | '}' | ')' => *depth = (*depth - 1).max(0),
                _ => {}
            }
        }
    }
}

fn classify_value(raw_val: &str, is_multiline: bool) -> (ScalarKind, String) {
    let t = raw_val.trim();
    if is_multiline || t == "null" {
        return (ScalarKind::ReadOnlyExpr, t.to_string());
    }
    if t == "true" || t == "false" {
        return (ScalarKind::Bool, t.to_string());
    }
    if t.starts_with('"') {
        if let Some(unescaped) = parse_godot_quoted_string(t) {
            return (ScalarKind::QuotedString, unescaped);
        }
        return (ScalarKind::ReadOnlyExpr, t.to_string());
    }
    if t.parse::<i64>().is_ok() {
        return (ScalarKind::Int, t.to_string());
    }
    if t.parse::<f64>().is_ok_and(|f| f.is_finite()) {
        return (ScalarKind::Float, t.to_string());
    }
    if t.starts_with('[')
        || t.starts_with('{')
        || t.contains('(')
        || t.starts_with('&')
        || t.starts_with('^')
    {
        return (ScalarKind::ReadOnlyExpr, t.to_string());
    }
    (ScalarKind::BareValue, t.to_string())
}

fn escape_godot_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

impl GodotTextSaveEditor {
    pub fn open(save_path: &Path, game_name: &str) -> CheatResult<Self> {
        let meta = fs::metadata(save_path)?;
        if meta.len() > MAX_GODOT_TEXT_BYTES {
            return Err(CheatError::SaveFormat(format!(
                "Godot 存檔過大 ({} MB)，超過 16 MB 安全上限",
                meta.len() / (1024 * 1024)
            )));
        }
        let raw_bytes = fs::read(save_path)?;
        let raw_text_full = std::str::from_utf8(&raw_bytes).map_err(|_| {
            CheatError::SaveFormat(
                "此 Godot 存檔為二進位或已加密格式，請改用記憶體掃描器".to_string(),
            )
        })?;
        let had_bom = raw_text_full.starts_with('\u{feff}');
        let raw_text = raw_text_full.trim_start_matches('\u{feff}');
        let line_ending = if raw_text.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let lines: Vec<String> = raw_text
            .lines()
            .take(MAX_LINES + 1)
            .map(String::from)
            .collect();
        if lines.len() > MAX_LINES {
            return Err(CheatError::SaveFormat(format!(
                "Godot 存檔行數超過 {MAX_LINES} 行安全上限，為避免截斷存檔已拒絕開啟"
            )));
        }

        let mut fields = Vec::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut cur_section = String::new();
        let mut in_quote = false;
        let mut nest_depth = 0i32;

        for (idx, line) in lines.iter().enumerate() {
            if in_quote || nest_depth > 0 {
                update_multiline_state(line, &mut in_quote, &mut nest_depth);
                continue;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
                continue;
            }
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                let inner = &trimmed[1..trimmed.len() - 1];
                if inner.starts_with("gd_resource")
                    || inner.starts_with("ext_resource")
                    || inner.starts_with("sub_resource")
                {
                    cur_section = inner.split_whitespace().next().unwrap_or("").to_string();
                } else {
                    cur_section = inner.trim().to_string();
                }
                continue;
            }
            if matches!(
                cur_section.as_str(),
                "gd_resource" | "ext_resource" | "sub_resource"
            ) {
                continue;
            }
            let Some((lhs, rhs)) = line.split_once('=') else {
                continue;
            };
            let raw_key = lhs.trim().to_string();
            if raw_key.is_empty() || raw_key == "script" {
                continue;
            }
            update_multiline_state(rhs, &mut in_quote, &mut nest_depth);
            let is_multiline = in_quote || nest_depth > 0;
            let (kind, value) = classify_value(rhs, is_multiline);
            let base_key = if cur_section.is_empty() || cur_section == "resource" {
                raw_key.clone()
            } else {
                format!("{cur_section}.{raw_key}")
            };
            let cnt = seen.entry(base_key.clone()).or_insert(0);
            *cnt += 1;
            let display_key = if *cnt == 1 {
                base_key
            } else {
                format!("{base_key}#{}", *cnt)
            };
            fields.push(GodotField {
                line_idx: idx,
                raw_key,
                display_key,
                kind,
                value,
            });
        }

        if fields.is_empty() {
            return Err(CheatError::SaveFormat(
                "未在此檔案中解析出可編輯的 Godot .tres / .cfg / .ini 欄位".to_string(),
            ));
        }

        let index_by_key: HashMap<String, usize> = fields
            .iter()
            .enumerate()
            .map(|(i, f)| (f.display_key.clone(), i))
            .collect();

        Ok(Self {
            save_path: save_path.to_path_buf(),
            game_name: game_name.to_string(),
            lines,
            line_ending,
            had_bom,
            fields,
            index_by_key,
        })
    }

    pub fn get_entries(&self) -> Vec<(String, String, String, bool)> {
        self.fields
            .iter()
            .map(|f| {
                let t = match f.kind {
                    ScalarKind::Bool => "Bool",
                    ScalarKind::Int => "Int",
                    ScalarKind::Float => "Float",
                    ScalarKind::QuotedString => "String",
                    ScalarKind::BareValue => "Value",
                    ScalarKind::ReadOnlyExpr => "Expr",
                };
                let editable = f.kind != ScalarKind::ReadOnlyExpr;
                (
                    f.display_key.clone(),
                    format!("[{t}] {}", f.value),
                    f.value.clone(),
                    editable,
                )
            })
            .collect()
    }

    pub fn set_entry(&mut self, key: &str, raw_val: &str) -> bool {
        let Some(&idx) = self.index_by_key.get(key) else {
            return false;
        };
        let Some(field) = self.fields.get_mut(idx) else {
            return false;
        };
        let trimmed = raw_val.trim();
        let formatted_rhs = match field.kind {
            ScalarKind::Bool => {
                if trimmed.eq_ignore_ascii_case("true") || trimmed == "1" {
                    field.value = "true".to_string();
                    "true".to_string()
                } else if trimmed.eq_ignore_ascii_case("false") || trimmed == "0" {
                    field.value = "false".to_string();
                    "false".to_string()
                } else {
                    return false;
                }
            }
            ScalarKind::Int => {
                let Ok(n) = trimmed.parse::<i64>() else {
                    return false;
                };
                field.value = n.to_string();
                field.value.clone()
            }
            ScalarKind::Float => {
                let Ok(f) = trimmed.parse::<f64>() else {
                    return false;
                };
                if !f.is_finite() {
                    return false;
                }
                let s = if f.fract() == 0.0 {
                    format!("{f:.1}")
                } else {
                    format!("{f}")
                };
                field.value = s.clone();
                s
            }
            ScalarKind::QuotedString => {
                field.value = raw_val.to_string();
                format!("\"{}\"", escape_godot_string(raw_val))
            }
            ScalarKind::BareValue => {
                if trimmed.contains('\n') || trimmed.contains('\r') {
                    return false;
                }
                field.value = trimmed.to_string();
                trimmed.to_string()
            }
            ScalarKind::ReadOnlyExpr => return false,
        };

        if let Some(line) = self.lines.get_mut(field.line_idx) {
            *line = format!("{} = {}", field.raw_key, formatted_rhs);
        }
        true
    }

    pub fn unlock_all_flags(&mut self) -> usize {
        const KEYS: &[&str] = &[
            "flg", "flag", "unlock", "clear", "open", "cg", "fin", "gallery", "scene", "ending",
        ];
        let mut count = 0;
        let targets: Vec<(String, &'static str)> = self
            .fields
            .iter()
            .filter_map(|f| {
                let low = f.raw_key.to_ascii_lowercase();
                if !KEYS.iter().any(|kw| low.contains(kw)) {
                    return None;
                }
                match f.kind {
                    ScalarKind::Bool if f.value == "false" => Some((f.display_key.clone(), "true")),
                    ScalarKind::Int if f.value == "0" => Some((f.display_key.clone(), "1")),
                    _ => None,
                }
            })
            .collect();
        for (k, v) in targets {
            if self.set_entry(&k, v) {
                count += 1;
            }
        }
        count
    }

    pub fn save(&self) -> CheatResult<PathBuf> {
        if self.save_path.exists() {
            create_save_backup(&self.save_path, &self.game_name)?;
        }
        let mut out = self.lines.join(self.line_ending);
        out.push_str(self.line_ending);
        if self.had_bom {
            out.insert(0, '\u{feff}');
        }
        atomic_write(&self.save_path, out.as_bytes())?;
        Ok(self.save_path.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn godot_tres_edit_preserves_headers_escapes_and_multiline() {
        let dir = std::env::temp_dir().join("hgame_manager_test_godot");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("Slot_0.tres");
        let content = "\u{feff}[gd_resource type=\"Resource\" script_class=\"SaveData\" load_steps=2 format=3]\n\
[ext_resource type=\"Script\" path=\"res://save.gd\" id=\"1\"]\n\n\
[resource]\n\
script = ExtResource(\"1\")\n\
gold = 120\n\
cg_unlocked = false\n\
player_name = \"He\\\"ro\"\n\
nullable = null\n\
notes = \"line1\n\
fake_key = 123\n\
line3\"\n\
items = [\"sword\", \"potion\"]\n";
        fs::write(&path, content).unwrap();

        let mut ed = GodotTextSaveEditor::open(&path, "TestGodot").unwrap();
        let entries = ed.get_entries();
        assert!(entries
            .iter()
            .any(|(k, _, v, ok)| k == "gold" && v == "120" && *ok));
        assert!(entries
            .iter()
            .any(|(k, _, v, ok)| k == "player_name" && v == "He\"ro" && *ok));
        assert!(entries.iter().any(|(k, _, _, ok)| k == "nullable" && !*ok));
        assert!(entries.iter().any(|(k, _, _, ok)| k == "notes" && !*ok));
        assert!(!entries.iter().any(|(k, _, _, _)| k == "fake_key"));
        assert!(entries.iter().any(|(k, _, _, ok)| k == "items" && !*ok));

        assert!(ed.set_entry("gold", "9999"));
        assert!(!ed.set_entry("gold", "oops"));
        assert!(ed.set_entry("player_name", "A\"B"));
        assert_eq!(ed.unlock_all_flags(), 1);
        ed.save().unwrap();

        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.starts_with('\u{feff}'));
        assert!(saved.contains("[gd_resource type=\"Resource\""));
        assert!(saved.contains("gold = 9999"));
        assert!(saved.contains("cg_unlocked = true"));
        assert!(saved.contains("player_name = \"A\\\"B\""));
        assert!(saved.contains("fake_key = 123"));

        let _ = fs::remove_dir_all(&dir);
    }
}
