#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backup;
mod catalog;
mod cloud_sync;
mod cover_manager;
mod error;
mod game_scanner;
mod gui;
mod live_hook;
mod lzstring;
mod memory_bookmarks;
mod memory_scanner;
mod metadata;
mod rb_marshal;
mod rgss_archive;
mod save_es3;
mod save_godot;
mod save_rgss;
mod save_rmmv_mz;
mod save_sol;
mod save_tyrano;
mod save_unity_prefs;
mod save_unreal;

use std::env;
use std::path::PathBuf;

use anyhow::Result;

use crate::cloud_sync::export_owned_catalog_safe;
use crate::game_scanner::{find_default_hgame_root, scan_hgame_library};
use crate::live_hook::install_live_hook;
use crate::memory_scanner::{MemoryScanner, ScanComparison, ScanValueType};
use crate::metadata::{format_detail_title, load_metadata, load_metadata_checked};
use crate::save_es3::UnityEs3SaveEditor;
use crate::save_rgss::RgssSaveEditor;
use crate::save_rmmv_mz::RmmvMzSaveEditor;
use crate::save_sol::SolSaveEditor;
use crate::save_tyrano::TyranoSaveEditor;

fn run_cli_list() {
    let root = find_default_hgame_root();
    let meta = load_metadata();
    let games = scan_hgame_library(&root, true);
    println!(
        "=== HGame Library ({}) — {} games ===",
        root.display(),
        games.len()
    );
    for g in &games {
        let title = format_detail_title(&g.name, &meta);
        println!(
            "  [{:<15}] {:<52} | saves={:<2} | hook={}",
            g.engine,
            title,
            g.save_files.len(),
            if g.hook_installed {
                "INSTALLED"
            } else if g.hook_supported {
                "supported"
            } else {
                "-"
            }
        );
    }
}

fn run_cli_install_all() {
    let root = find_default_hgame_root();
    let games = scan_hgame_library(&root, false);
    let mut ok_cnt = 0;
    for g in &games {
        if g.hook_supported && !g.hook_installed {
            match install_live_hook(&g.folder, &g.name) {
                Ok((true, msg)) => {
                    println!("[OK] {} -> {msg}", g.name);
                    ok_cnt += 1;
                }
                Ok((false, msg)) => println!("[SKIP] {} -> {msg}", g.name),
                Err(e) => println!("[ERR] {} -> {e}", g.name),
            }
        }
    }
    println!("Done. Installed hooks for {ok_cnt} games.");
}

fn run_cli_export_owned() -> Result<()> {
    let (meta, err) = load_metadata_checked();
    let loaded_ok = err.is_none();
    if let Some(msg) = &err {
        eprintln!("{msg}");
    }
    let report = export_owned_catalog_safe(&meta, loaded_ok)?;
    println!(
        "=== Export Owned Catalog ===\n  exported={}\n  dlsite={} | steam={} | ra={}\n  changed={}\n  csv={}\n  md={}",
        report.exported_count,
        report.dlsite_count,
        report.steam_count,
        report.ra_count,
        report.changed,
        report.csv_path.display(),
        report.md_path.display()
    );
    for w in &report.warnings {
        println!("  [WARN] {w}");
    }
    Ok(())
}

fn run_cli_self_test() -> Result<()> {
    let root = find_default_hgame_root();
    let games = scan_hgame_library(&root, true);
    println!(
        "[1] Library scan: {} games found in {}",
        games.len(),
        root.display()
    );

    let mut tested_rmmz = false;
    let mut tested_rmmv = false;
    let mut tested_rgss1 = false;
    let mut tested_rgss3 = false;
    let mut tested_sol = false;
    let mut tested_es3 = false;
    let mut tested_tyrano = false;

    for g in &games {
        if g.save_files.is_empty() {
            continue;
        }
        // Prefer actual save slots over global/config
        let target_save = g
            .save_files
            .iter()
            .find(|p| {
                let s = p
                    .file_name()
                    .and_then(|x| x.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                !s.starts_with("global") && !s.starts_with("config")
            })
            .unwrap_or(&g.save_files[0]);

        match g.engine.as_str() {
            "RMMZ" if !tested_rmmz => {
                let mut ed = RmmvMzSaveEditor::open(target_save, g.data_dir.as_deref(), &g.name)?;
                let actors = ed.get_actors();
                let gold_before = ed.get_gold();
                ed.set_gold(9_999_999);
                assert_eq!(ed.get_gold(), 9_999_999);
                println!(
                    "[OK] RMMZ ({} / {}): gold={gold_before}->9999999, actors={}, vars={}, switches={}",
                    g.name,
                    target_save.file_name().and_then(|s| s.to_str()).unwrap_or(""),
                    actors.len(),
                    ed.get_variables().len(),
                    ed.get_switches().len()
                );
                tested_rmmz = true;
            }
            "RMMV" if !tested_rmmv || g.name.to_lowercase().contains("meltys") => {
                let ed = RmmvMzSaveEditor::open(target_save, g.data_dir.as_deref(), &g.name)?;
                let actors = ed.get_actors();
                println!(
                    "[OK] RMMV ({} / {}): gold={}, actors={}, vars={}, switches={}",
                    g.name,
                    target_save
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(""),
                    ed.get_gold(),
                    actors.len(),
                    ed.get_variables().len(),
                    ed.get_switches().len()
                );
                tested_rmmv = true;
            }
            "RGSS1" if !tested_rgss1 => {
                let ed = RgssSaveEditor::open(target_save, &g.folder, &g.name)?;
                let dumped = ed.doc.dumps_all();
                assert!(!dumped.is_empty());
                println!(
                    "[OK] RGSS1 ({} / {}): gold={}, actors={}, vars={}, marshal_bytes={}",
                    g.name,
                    target_save
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(""),
                    ed.get_gold(),
                    ed.get_actors().len(),
                    ed.get_variables().len(),
                    dumped.len()
                );
                tested_rgss1 = true;
            }
            "RGSS3" if !tested_rgss3 || g.name.to_lowercase().contains("elvis") => {
                let ed = RgssSaveEditor::open(target_save, &g.folder, &g.name)?;
                let dumped = ed.doc.dumps_all();
                assert!(!dumped.is_empty());
                println!(
                    "[OK] RGSS3 ({} / {}): gold={}, actors={}, vars={}, marshal_bytes={}",
                    g.name,
                    target_save
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(""),
                    ed.get_gold(),
                    ed.get_actors().len(),
                    ed.get_variables().len(),
                    dumped.len()
                );
                tested_rgss3 = true;
            }
            "Flash_SOL" if !tested_sol => {
                let mut ed = SolSaveEditor::open(target_save, &g.name)?;
                let before = ed.data.len();
                let unlocked = ed.unlock_all_lostlife();
                println!(
                    "[OK] Flash_SOL ({} / {}): keys={before}, unlocked={unlocked}",
                    g.name,
                    target_save
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                );
                tested_sol = true;
            }
            "Unity_ES3" if !tested_es3 => {
                let mut ed = UnityEs3SaveEditor::open(target_save, &g.name)?;
                let entries = ed.get_entries().len();
                let unlocked = ed.unlock_all_flags();
                println!(
                    "[OK] Unity_ES3 ({} / {}): entries={entries}, unlocked={unlocked}",
                    g.name,
                    target_save
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                );
                tested_es3 = true;
            }
            "TyranoScript" if !tested_tyrano => {
                let ed = TyranoSaveEditor::open(target_save, &g.name)?;
                println!(
                    "[OK] TyranoScript ({} / {}): entries={}",
                    g.name,
                    target_save
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(""),
                    ed.get_entries().len()
                );
                tested_tyrano = true;
            }
            _ => {}
        }
    }

    // Live Win32 Memory Scanner self-test on own process
    let mut mem_target: i32 = 77_665_544;
    let ptr = &mut mem_target as *mut i32 as usize;
    let mut scanner = MemoryScanner::new(std::process::id(), ScanValueType::Int32);
    let n1 = scanner.first_scan(77_665_544.0, None, true, 50_000)?;
    unsafe {
        std::ptr::write_volatile(&mut mem_target, 88_776_655);
    }
    let n2 = scanner.next_scan(Some(88_776_655.0), ScanComparison::Exact)?;
    let wrote = scanner.write_value(ptr, 12_345_678.0, None);
    let read_back = unsafe { std::ptr::read_volatile(&mem_target) };
    println!(
        "[OK] Win32 MemoryScanner: first={n1}, next={n2}, write={wrote}, read_back={read_back}"
    );
    assert!(wrote && read_back == 12_345_678);

    // Verify covers directory
    let cover_dir: PathBuf = cover_manager::covers_dir();
    let cover_cnt = std::fs::read_dir(&cover_dir)
        .map(|rd| rd.flatten().count())
        .unwrap_or(0);
    println!(
        "[OK] Covers cache: {cover_cnt} files in {}",
        cover_dir.display()
    );
    println!("=== ALL REAL-WORLD SELF-TESTS PASSED ===");
    Ok(())
}

fn main() -> Result<()> {
    std::panic::set_hook(Box::new(|info| {
        let log_path = backup::app_root().join("crash.log");
        let msg = format!(
            "[{}] PANIC: {info}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
        );
        let _ = std::fs::write(&log_path, msg.as_bytes());
    }));

    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--list") {
        run_cli_list();
        return Ok(());
    }
    if args.iter().any(|a| a == "--install-all-hooks") {
        run_cli_install_all();
        return Ok(());
    }
    if args.iter().any(|a| a == "--export-owned") {
        return run_cli_export_owned();
    }
    if args.iter().any(|a| a == "--test") {
        return run_cli_self_test();
    }
    let force_glow = args.iter().any(|a| a == "--glow");
    if let Err(e) = gui::run_gui(force_glow) {
        let log_path = backup::app_root().join("crash.log");
        let msg = format!(
            "[{}] ERROR: {e:?}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
        );
        let _ = std::fs::write(&log_path, msg.as_bytes());
        return Err(e);
    }
    Ok(())
}
