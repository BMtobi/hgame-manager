//! Save editor tab, RPG Maker editor sub-tabs, and generic KV save editor.

use super::*;

impl CheatGuiApp {
    pub(super) fn save_current_save_editor(&mut self) -> Result<(), String> {
        let res = match self.save_editor.as_mut() {
            Some(ActiveSaveEditor::RmmvMz(e)) => e.save(),
            Some(ActiveSaveEditor::Rgss(e)) => e.save(),
            Some(ActiveSaveEditor::Tyrano(e)) => e.save(),
            Some(ActiveSaveEditor::Sol(e)) => e.save(),
            Some(ActiveSaveEditor::Es3(e)) => e.save(),
            Some(ActiveSaveEditor::UnityPrefs(e)) => e.save(),
            Some(ActiveSaveEditor::Unreal(e)) => e.save(),
            Some(ActiveSaveEditor::GodotText(e)) => e.save(),
            None => return Err("目前未載入任何存檔".to_string()),
        };
        match res {
            Ok(p) => {
                self.save_dirty = false;
                self.backup_history_cache = None;
                self.status_toast = format!("✅ 已備份並儲存: {}", p.display());
                Ok(())
            }
            Err(e) => {
                let msg = format!("❌ 儲存失敗: {e}");
                self.status_toast = msg.clone();
                Err(msg)
            }
        }
    }

    pub(super) fn reload_current_save(&mut self) {
        let Some(sel_key) = self.selected_meta_key.clone() else {
            return;
        };
        let Some(uentry) = self.find_unified_entry(&sel_key).cloned() else {
            return;
        };
        if let Err(e) = guard_action(&uentry, GameAction::SaveManager) {
            self.status_toast = format!("🔒 {e}");
            return;
        }
        let Some((folder, engine, data_dir, gname)) = uentry.installed.as_ref().map(|g| {
            (
                g.folder.clone(),
                g.engine.clone(),
                g.data_dir.clone(),
                g.name.clone(),
            )
        }) else {
            return;
        };
        if matches!(self.save_editor, Some(ActiveSaveEditor::UnityPrefs(_))) {
            match UnityPlayerPrefsEditor::open_for_game(&folder, &gname) {
                Ok(ed) => {
                    let cnt = ed.entries.len();
                    let subkey = ed.reg_subkey.clone();
                    self.save_dirty = false;
                    self.edit_kv_key = None;
                    self.save_editor = Some(ActiveSaveEditor::UnityPrefs(ed));
                    self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
                    self.status_toast =
                        format!("🔄 已重新載入 PlayerPrefs (HKCU\\{subkey}，共 {cnt} 個鍵值)");
                }
                Err(e) => {
                    self.status_toast = format!("⚠ 重新載入 PlayerPrefs 失敗: {e}");
                }
            }
            return;
        }
        let cur_open_path = self.save_editor_path();
        let refreshed = detect_single_game(&folder);
        let new_files = refreshed.save_files;
        let new_save_dir = refreshed.save_dir;
        let new_latest_ts = refreshed.latest_save_ts;
        let folder_norm = normalize_path_key(&folder);
        for g in &mut self.installed_games {
            if normalize_path_key(&g.folder) == folder_norm {
                g.save_files = new_files.clone();
                g.save_dir = new_save_dir.clone();
                g.latest_save_ts = new_latest_ts;
            }
        }
        self.persist_library_cache_async();
        self.rebuild_unified_library();

        let target_path = if let Some(p) = cur_open_path.filter(|p| p.exists()) {
            if let Some(pos) = new_files.iter().position(|f| f == &p) {
                self.selected_save_idx = pos;
            }
            Some(p)
        } else if !new_files.is_empty() {
            if self.selected_save_idx >= new_files.len() {
                self.selected_save_idx = 0;
            }
            Some(new_files[self.selected_save_idx].clone())
        } else {
            self.selected_save_idx = 0;
            None
        };

        if let Some(p) = target_path {
            self.load_save_file(&p, &engine, data_dir.as_deref(), &folder, &gname);
            self.status_toast = format!(
                "🔄 已重新載入存檔：{}（共偵測到 {} 個存檔）",
                p.file_name().and_then(|s| s.to_str()).unwrap_or("save"),
                new_files.len()
            );
        } else {
            self.save_editor = None;
            self.save_dirty = false;
            self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
            self.backup_history_cache = None;
            self.status_toast = "⚠ 重新掃描後仍未偵測到任何存檔檔案".to_string();
        }
    }

    pub(super) fn save_editor_path(&self) -> Option<PathBuf> {
        match self.save_editor.as_ref()? {
            ActiveSaveEditor::RmmvMz(e) => Some(e.save_path.clone()),
            ActiveSaveEditor::Rgss(e) => Some(e.save_path.clone()),
            ActiveSaveEditor::Tyrano(e) => Some(e.save_path.clone()),
            ActiveSaveEditor::Sol(e) => Some(e.sol_path.clone()),
            ActiveSaveEditor::Es3(e) => Some(e.save_path.clone()),
            ActiveSaveEditor::UnityPrefs(_) => None,
            ActiveSaveEditor::Unreal(e) => Some(e.save_path.clone()),
            ActiveSaveEditor::GodotText(e) => Some(e.save_path.clone()),
        }
    }

    pub(super) fn apply_kv_update(&mut self, key: &str, val: &str) -> bool {
        let ok = match self.save_editor.as_mut() {
            Some(ActiveSaveEditor::Sol(e)) => {
                e.set_scalar(key, val);
                true
            }
            Some(ActiveSaveEditor::Tyrano(e)) => {
                e.set_entry(key, val);
                true
            }
            Some(ActiveSaveEditor::Es3(e)) => e.set_entry(key, val),
            Some(ActiveSaveEditor::UnityPrefs(e)) => e.set_entry(key, val),
            Some(ActiveSaveEditor::Unreal(e)) => e.set_entry(key, val),
            Some(ActiveSaveEditor::GodotText(e)) => e.set_entry(key, val),
            _ => false,
        };
        if ok {
            self.mark_save_mutated();
        }
        ok
    }

    pub(super) fn kv_display_key(&self, raw_key: &str) -> String {
        match self.save_editor.as_ref() {
            Some(ActiveSaveEditor::UnityPrefs(e)) => e.display_key_for(raw_key).to_string(),
            _ => raw_key.to_string(),
        }
    }

    pub(super) fn render_save_editor_tab(&mut self, ui: &mut egui::Ui, game: &GameEntry) {
        if !is_save_supported(&game.engine) {
            Frame::none()
                .fill(DISABLED_BG)
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::same(20.0))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("🔒 此遊戲引擎不支援直接解析修改存檔")
                            .size(16.0)
                            .strong()
                            .color(DISABLED_TEXT),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "目前引擎為「{}」，請切換至「🧠 記憶體掃描」於遊戲執行中修改數值。",
                            game.engine_label
                        ))
                        .color(DISABLED_TEXT),
                    );
                });
            return;
        }
        // Structured 2-row Save Toolbar Card
        Frame::none()
            .fill(BG_PANEL)
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::symmetric(12.0, 10.0))
            .show(ui, |ui| {
                // Row 1: Save Source & Engine-specific Loaders
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("存檔來源").size(12.5).strong().color(STEAM_BLUE));
                    let current_label = game
                        .save_files
                        .get(self.selected_save_idx)
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("(無偵測到存檔)");

                    let mut newly_selected: Option<usize> = None;
                    egui::ComboBox::from_id_salt("save_file_combo")
                        .selected_text(current_label)
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            for (i, p) in game.save_files.iter().enumerate() {
                                let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("save");
                                if ui
                                    .selectable_label(self.selected_save_idx == i, fname)
                                    .clicked()
                                {
                                    newly_selected = Some(i);
                                }
                            }
                        });

                    if let Some(i) = newly_selected {
                        if self.save_dirty {
                            self.pending_dirty_action = Some(PendingDirtyAction::SelectSave(i));
                        } else {
                            self.execute_pending_dirty_action(PendingDirtyAction::SelectSave(i));
                        }
                    }

                    if ui.button("📂 開啟檔案").clicked() {
                        let mut dlg = rfd::FileDialog::new().set_title("選擇存檔檔案");
                        if let Some(dir) = &game.save_dir {
                            if dir.exists() {
                                dlg = dlg.set_directory(dir);
                            }
                        }
                        if let Some(path) = dlg.pick_file() {
                            if self.save_dirty {
                                self.pending_dirty_action =
                                    Some(PendingDirtyAction::ManualOpenSave(path));
                            } else {
                                self.load_save_file(
                                    &path,
                                    &game.engine,
                                    game.data_dir.as_deref(),
                                    &game.folder,
                                    &game.name,
                                );
                            }
                        }
                    }

                    if ui
                        .button("🔄 重載")
                        .on_hover_text("重新掃描存檔資料夾並從硬碟／登錄檔重讀目前存檔")
                        .clicked()
                    {
                        if self.save_dirty {
                            self.pending_dirty_action = Some(PendingDirtyAction::ReloadSave);
                        } else {
                            self.reload_current_save();
                        }
                    }

                    if ui
                        .button("📁 存檔位置")
                        .on_hover_text("開啟此遊戲的存檔所在資料夾")
                        .clicked()
                    {
                        let target_dir = game.save_dir.as_deref().unwrap_or(&game.folder);
                        self.status_toast = Self::open_game_folder(target_dir);
                    }

                    if game.engine == "TyranoScript"
                        && ui.button("✨ 生成 Tyrano 全 CG 檔").clicked()
                    {
                        match unlock_tyrano_system_cg(&game.folder) {
                            Ok((p, cnt)) => {
                                self.status_toast = format!(
                                    "✅ 已解鎖 {cnt} 個 Tyrano 系統變數並寫入 {}",
                                    p.display()
                                );
                            }
                            Err(e) => self.status_toast = format!("❌ 失敗: {e}"),
                        }
                    }

                    if game.engine.starts_with("Unity")
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("🔑 PlayerPrefs (登錄檔)")
                                        .color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(37, 99, 235)),
                            )
                            .on_hover_text(
                                "即時讀取 HKCU\\Software\\<Company>\\<Product> 登錄檔（不佔用背景資源）",
                            )
                            .clicked()
                    {
                        if self.save_dirty {
                            self.pending_dirty_action = Some(PendingDirtyAction::OpenUnityPrefs);
                        } else {
                            self.execute_pending_dirty_action(PendingDirtyAction::OpenUnityPrefs);
                        }
                    }
                });

                // Row 2: Active Save Write & Backup Controls
                if self.save_editor.is_some() {
                    let cur_save_path = self.save_editor_path();
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let (save_lbl, save_fill) = if self.save_dirty {
                            ("💾 寫入存檔 ● 未儲存", Color32::from_rgb(217, 119, 6))
                        } else {
                            ("💾 寫入存檔 (自動備份)", Color32::from_rgb(22, 163, 74))
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(save_lbl).strong().color(Color32::WHITE),
                                )
                                .fill(save_fill)
                                .rounding(Rounding::same(5.0)),
                            )
                            .clicked()
                        {
                            let _ = self.save_current_save_editor();
                        }

                        if ui.button("♻ 還原原始備份").clicked() {
                            if self.save_dirty {
                                self.pending_dirty_action =
                                    Some(PendingDirtyAction::RestoreOriginal);
                            } else {
                                self.execute_pending_dirty_action(
                                    PendingDirtyAction::RestoreOriginal,
                                );
                            }
                        }

                        if let Some(save_path) = cur_save_path.as_ref() {
                            let mut chosen_bak: Option<PathBuf> = None;
                            ui.menu_button("📜 備份歷史", |ui| {
                                let cache_stale = self
                                    .backup_history_cache
                                    .as_ref()
                                    .is_none_or(|(p, _)| p != save_path);
                                if cache_stale {
                                    self.backup_history_cache = Some((
                                        save_path.clone(),
                                        list_save_backups(&game.name, save_path),
                                    ));
                                }
                                let baks = self
                                    .backup_history_cache
                                    .as_ref()
                                    .map(|(_, list)| list.as_slice())
                                    .unwrap_or(&[]);
                                if baks.is_empty() {
                                    ui.label(
                                        RichText::new("（尚無時間戳備份紀錄）")
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new("點擊項目立即還原該次存檔備份：")
                                            .size(11.5)
                                            .color(TEXT_MUTED),
                                    );
                                    ui.separator();
                                    ScrollArea::vertical()
                                        .id_salt("bak_hist_scroll")
                                        .max_height(240.0)
                                        .show(ui, |ui| {
                                            for b in baks {
                                                let dt_str = Local
                                                    .timestamp_opt(b.modified_ts as i64, 0)
                                                    .single()
                                                    .map(|dt| {
                                                        dt.format("%Y-%m-%d %H:%M:%S").to_string()
                                                    })
                                                    .unwrap_or_else(|| b.file_name.clone());
                                                let kb = (b.size_bytes as f64 / 1024.0).max(0.1);
                                                if ui
                                                    .button(format!("{dt_str} ({kb:.1} KB)"))
                                                    .on_hover_text(&b.file_name)
                                                    .clicked()
                                                {
                                                    chosen_bak = Some(b.path.clone());
                                                    ui.close_menu();
                                                }
                                            }
                                        });
                                }
                            });
                            if let Some(bak_p) = chosen_bak {
                                if self.save_dirty {
                                    self.pending_dirty_action =
                                        Some(PendingDirtyAction::RestoreBackup(bak_p));
                                } else {
                                    self.execute_pending_dirty_action(
                                        PendingDirtyAction::RestoreBackup(bak_p),
                                    );
                                }
                            }
                        }

                        // Active editing target indicator
                        let target_badge = match self.save_editor.as_ref() {
                            Some(ActiveSaveEditor::UnityPrefs(e)) => {
                                format!("登錄檔：HKCU\\{}", e.reg_subkey)
                            }
                            _ => cur_save_path
                                .as_ref()
                                .and_then(|p| {
                                    p.file_name().and_then(|s| s.to_str()).map(String::from)
                                })
                                .map(|n| format!("目前檔案：{n}"))
                                .unwrap_or_default(),
                        };
                        if !target_badge.is_empty() {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(truncate_chars(&target_badge, 42))
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                )
                                .on_hover_text(&target_badge);
                            });
                        }
                    });
                }
            });

        ui.add_space(8.0);

        if self.save_editor.is_none() {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new("請選擇存檔檔案或點擊「📂 開啟檔案」")
                        .size(15.0)
                        .color(TEXT_MUTED),
                );
            });
            return;
        }

        // Branch by editor kind
        let is_rpg = matches!(
            self.save_editor,
            Some(ActiveSaveEditor::RmmvMz(_) | ActiveSaveEditor::Rgss(_))
        );

        if is_rpg {
            self.render_rpg_save_editor(ui);
        } else {
            self.render_kv_save_editor(ui);
        }
    }

    pub(super) fn render_rpg_save_editor(&mut self, ui: &mut egui::Ui) {
        // 1-Click Cheats Bar
        ui.horizontal_wrapped(|ui| {
            if ui.button("💰 金錢 9,999,999").clicked() {
                match self.save_editor.as_mut() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.set_gold(9_999_999),
                    Some(ActiveSaveEditor::Rgss(e)) => e.set_gold(9_999_999),
                    _ => {}
                }
                self.save_gold_input = "9999999".to_string();
                self.mark_save_mutated();
                self.status_toast = "已設定金錢 = 9,999,999 (記得點擊「寫入存檔」)".to_string();
            }
            if ui.button("💪 全員 Lv99 滿屬性").clicked() {
                let n = match self.save_editor.as_mut() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.max_all_actors(99, 500),
                    Some(ActiveSaveEditor::Rgss(e)) => e.max_all_actors(99, 500),
                    _ => 0,
                };
                if n > 0 {
                    self.mark_save_mutated();
                }
                self.status_toast = format!("已強化 {n} 位角色至 Lv99 + 屬性滿值");
            }
            if ui.button("🎒 全道具/裝備 x99").clicked() {
                let n = match self.save_editor.as_mut() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.give_all_items(99),
                    Some(ActiveSaveEditor::Rgss(e)) => e.give_all_items(99),
                    _ => 0,
                };
                if n > 0 {
                    self.mark_save_mutated();
                }
                self.status_toast = format!("已給予 {n} 項道具/裝備 x99");
            }
            if ui.button("🖼 解鎖 CG/回想開關").clicked() {
                let n = match self.save_editor.as_mut() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.unlock_cg_switches(false),
                    Some(ActiveSaveEditor::Rgss(e)) => e.unlock_cg_switches(false),
                    _ => 0,
                };
                if n > 0 {
                    self.mark_save_mutated();
                }
                self.status_toast = format!("已開啟 {n} 個 CG/回想相關開關");
            }
        });

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            for (st, label) in [
                (SaveSubTab::ActorsGold, "👤 金錢與角色"),
                (SaveSubTab::Variables, "🔢 變數 (Variables)"),
                (SaveSubTab::Switches, "🔘 開關 (Switches)"),
                (SaveSubTab::Inventory, "🎒 道具/武器/防具"),
            ] {
                let active = self.save_sub_tab == st;
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).color(if active {
                            Color32::WHITE
                        } else {
                            TEXT_MUTED
                        }))
                        .fill(if active { ACCENT_BLUE } else { BG_CARD }),
                    )
                    .clicked()
                {
                    self.save_sub_tab = st;
                }
            }
        });
        ui.add_space(6.0);

        match self.save_sub_tab {
            SaveSubTab::ActorsGold => {
                ui.horizontal(|ui| {
                    ui.label("目前持有金錢：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.save_gold_input).desired_width(140.0),
                    );
                    if ui.button("套用金錢").clicked() {
                        if let Ok(v) = self.save_gold_input.trim().parse::<i64>() {
                            match self.save_editor.as_mut() {
                                Some(ActiveSaveEditor::RmmvMz(e)) => e.set_gold(v),
                                Some(ActiveSaveEditor::Rgss(e)) => e.set_gold(v),
                                _ => {}
                            }
                            self.mark_save_mutated();
                            self.status_toast = format!("已更新金錢為 {v}");
                        } else {
                            self.status_toast = "⚠ 金錢需為有效整數".to_string();
                        }
                    }
                });
                ui.add_space(8.0);

                let actors: Vec<ActorInfo> = match self.save_editor.as_ref() {
                    Some(ActiveSaveEditor::RmmvMz(e)) => e.get_actors(),
                    Some(ActiveSaveEditor::Rgss(e)) => e.get_actors(),
                    _ => Vec::new(),
                };

                ScrollArea::vertical().show(ui, |ui| {
                    egui::Grid::new("actors_grid")
                        .striped(true)
                        .min_col_width(70.0)
                        .show(ui, |ui| {
                            for h in [
                                "ID",
                                "名稱",
                                "Lv",
                                "HP / MaxHP",
                                "MP / MaxMP",
                                "EXP",
                                "操作",
                            ] {
                                ui.label(RichText::new(h).strong().color(STEAM_BLUE));
                            }
                            ui.end_row();

                            for a in &actors {
                                ui.label(a.id.to_string());
                                ui.label(&a.name);
                                ui.label(a.level.to_string());
                                let hp_txt = match a.mhp {
                                    Some(m) => format!("{} / {}", a.hp, m),
                                    None => a.hp.to_string(),
                                };
                                let mp_txt = match a.mmp {
                                    Some(m) => format!("{} / {}", a.mp, m),
                                    None => a.mp.to_string(),
                                };
                                ui.label(hp_txt);
                                ui.label(mp_txt);
                                ui.label(a.exp.to_string());
                                if ui.button("✏ 編輯").clicked() {
                                    self.actor_modal = Some(ActorModalState {
                                        actor_id: a.id,
                                        actor_name: a.name.clone(),
                                        level: a.level.to_string(),
                                        hp: a.hp.to_string(),
                                        mhp: a.mhp.map(|v| v.to_string()).unwrap_or_default(),
                                        mp: a.mp.to_string(),
                                        mmp: a.mmp.map(|v| v.to_string()).unwrap_or_default(),
                                        orig_mhp: a.mhp,
                                        orig_mmp: a.mmp,
                                        exp: a.exp.to_string(),
                                        param_plus: std::array::from_fn(|i| {
                                            a.param_plus[i].to_string()
                                        }),
                                    });
                                }
                                ui.end_row();
                            }
                        });
                });
            }
            SaveSubTab::Variables => {
                ui.horizontal_wrapped(|ui| {
                    ui.label("🔍 搜尋變數：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.save_var_search)
                            .hint_text("輸入 ID、名稱或數值...")
                            .desired_width(180.0),
                    );
                    if !self.save_var_search.is_empty() && ui.small_button("✕").clicked() {
                        self.save_var_search.clear();
                    }
                    ui.separator();
                    ui.label(RichText::new("步進值:").size(12.0).color(TEXT_MUTED));
                    for step in [1_i64, 10, 100, 1000] {
                        let active = self.save_var_step == step;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("±{step}"))
                                        .size(12.0)
                                        .color(if active { Color32::WHITE } else { TEXT_MUTED }),
                                )
                                .fill(if active {
                                    ACCENT_BLUE
                                } else {
                                    BG_CARD
                                }),
                            )
                            .on_hover_text("點擊設定 ▲/▼ 與滑鼠滾輪調整幅度（按住 Shift 為 10 倍）")
                            .clicked()
                        {
                            self.save_var_step = step;
                        }
                    }
                    if let Some(vid) = self.edit_var_id {
                        ui.separator();
                        ui.label(format!("文字編輯 #{vid}:"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.edit_var_val).desired_width(120.0),
                        );
                        if ui.button("套用").clicked() {
                            match self.save_editor.as_mut() {
                                Some(ActiveSaveEditor::RmmvMz(e)) => {
                                    e.set_variable(vid, &self.edit_var_val);
                                }
                                Some(ActiveSaveEditor::Rgss(e)) => {
                                    e.set_variable(vid, &self.edit_var_val);
                                }
                                _ => {}
                            }
                            self.mark_save_mutated();
                            self.status_toast =
                                format!("已修改變數 #{vid} = {}", self.edit_var_val);
                        }
                    }
                });
                ui.add_space(4.0);

                let q = self.save_var_search.trim().to_lowercase();
                let var_key = (self.save_edit_rev, q.clone());
                if self.cached_var_key.as_ref() != Some(&var_key) {
                    let vars = match self.save_editor.as_ref() {
                        Some(ActiveSaveEditor::RmmvMz(e)) => e.get_variables(),
                        Some(ActiveSaveEditor::Rgss(e)) => e.get_variables(),
                        _ => Vec::new(),
                    };
                    self.cached_vars_total = vars.len();
                    self.cached_var_rows = vars
                        .into_iter()
                        .filter(|v| {
                            q.is_empty()
                                || v.name.to_lowercase().contains(&q)
                                || v.id.to_string().contains(&q)
                                || v.value.to_lowercase().contains(&q)
                        })
                        .collect();
                    self.cached_var_key = Some(var_key);
                }
                let total_vars = self.cached_vars_total;
                let shown_vars = self.cached_var_rows.len();
                ui.label(
                    RichText::new(format!(
                        "共 {total_vars} 個變數（目前顯示 {shown_vars} 個｜可在數值框上使用滑鼠滾輪或 ▲/▼ 按鈕調整）"
                    ))
                    .size(11.5)
                    .color(TEXT_MUTED),
                );
                ui.add_space(4.0);

                let mut var_update: Option<(usize, String)> = None;
                let mut open_var_edit: Option<(usize, String)> = None;
                let shift_held = ui.input(|i| i.modifiers.shift);
                let eff_step = if shift_held {
                    self.save_var_step.saturating_mul(10)
                } else {
                    self.save_var_step
                };
                let row_h = 28.0;
                ScrollArea::vertical()
                    .id_salt("vars_scroll")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, shown_vars, |ui, row_range| {
                        for idx in row_range {
                            let v = &self.cached_var_rows[idx];
                            ui.push_id(v.id, |ui| {
                                let bg = if idx % 2 == 0 {
                                    Color32::from_rgb(24, 31, 40)
                                } else {
                                    Color32::from_rgb(29, 37, 48)
                                };
                                Frame::none()
                                    .fill(bg)
                                    .inner_margin(Margin::symmetric(8.0, 3.0))
                                    .show(ui, |ui| {
                                        ui.set_min_height(row_h - 6.0);
                                        ui.horizontal(|ui| {
                                            ui.add_sized(
                                                [54.0, 22.0],
                                                egui::Label::new(
                                                    RichText::new(format!("#{}", v.id))
                                                        .monospace()
                                                        .size(12.5)
                                                        .color(STEAM_BLUE),
                                                ),
                                            );
                                            let name_w = (ui.available_width() - 210.0).max(120.0);
                                            ui.add_sized(
                                                [name_w, 22.0],
                                                egui::Label::new(
                                                    RichText::new(&v.name)
                                                        .size(13.5)
                                                        .color(TEXT_MAIN),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&v.name);

                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if let Some(new_val) =
                                                        render_numeric_stepper_str(
                                                            ui, &v.value, eff_step,
                                                        )
                                                    {
                                                        var_update = Some((v.id, new_val));
                                                    } else {
                                                        if ui.button("編輯").clicked() {
                                                            open_var_edit =
                                                                Some((v.id, v.value.clone()));
                                                        }
                                                        ui.label(
                                                            RichText::new(truncate_chars(
                                                                &v.value, 22,
                                                            ))
                                                            .size(12.5)
                                                            .color(TEXT_MUTED),
                                                        )
                                                        .on_hover_text(&v.value);
                                                    }
                                                },
                                            );
                                        });
                                    });
                            });
                        }
                    });

                if let Some((vid, val)) = open_var_edit {
                    self.edit_var_id = Some(vid);
                    self.edit_var_val = val;
                }
                if let Some((vid, new_val)) = var_update {
                    match self.save_editor.as_mut() {
                        Some(ActiveSaveEditor::RmmvMz(e)) => e.set_variable(vid, &new_val),
                        Some(ActiveSaveEditor::Rgss(e)) => e.set_variable(vid, &new_val),
                        _ => {}
                    }
                    self.mark_save_mutated();
                    self.status_toast = format!("已調整變數 #{vid} = {new_val}");
                }
            }
            SaveSubTab::Switches => {
                ui.horizontal_wrapped(|ui| {
                    ui.label("🔍 搜尋開關：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.save_sw_search)
                            .hint_text("輸入 ID 或開關名稱...")
                            .desired_width(180.0),
                    );
                    if !self.save_sw_search.is_empty() && ui.small_button("✕").clicked() {
                        self.save_sw_search.clear();
                    }
                    ui.separator();
                    for mode in [
                        SwitchSortMode::ById,
                        SwitchSortMode::OnFirst,
                        SwitchSortMode::OffFirst,
                        SwitchSortMode::OnlyOn,
                        SwitchSortMode::OnlyOff,
                    ] {
                        let active = self.save_sw_mode == mode;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(mode.label()).size(12.0).color(if active {
                                        Color32::WHITE
                                    } else {
                                        TEXT_MUTED
                                    }),
                                )
                                .fill(if active {
                                    ACCENT_BLUE
                                } else {
                                    BG_CARD
                                }),
                            )
                            .clicked()
                        {
                            self.save_sw_mode = mode;
                        }
                    }
                });
                ui.add_space(4.0);

                let q = self.save_sw_search.trim().to_lowercase();
                let sw_key = (self.save_edit_rev, q.clone(), self.save_sw_mode);
                if self.cached_sw_key.as_ref() != Some(&sw_key) {
                    let switches = match self.save_editor.as_ref() {
                        Some(ActiveSaveEditor::RmmvMz(e)) => e.get_switches(),
                        Some(ActiveSaveEditor::Rgss(e)) => e.get_switches(),
                        _ => Vec::new(),
                    };
                    self.cached_sw_total = switches.len();
                    self.cached_sw_on = switches.iter().filter(|s| s.value).count();
                    let mode = self.save_sw_mode;
                    let mut filtered: Vec<_> = switches
                        .into_iter()
                        .filter(|s| {
                            let match_q = q.is_empty()
                                || s.name.to_lowercase().contains(&q)
                                || s.id.to_string().contains(&q);
                            let match_mode = match mode {
                                SwitchSortMode::OnlyOn => s.value,
                                SwitchSortMode::OnlyOff => !s.value,
                                _ => true,
                            };
                            match_q && match_mode
                        })
                        .collect();
                    match mode {
                        SwitchSortMode::OnFirst => {
                            filtered.sort_by(|a, b| b.value.cmp(&a.value).then(a.id.cmp(&b.id)));
                        }
                        SwitchSortMode::OffFirst => {
                            filtered.sort_by(|a, b| a.value.cmp(&b.value).then(a.id.cmp(&b.id)));
                        }
                        _ => {}
                    }
                    self.cached_sw_rows = filtered;
                    self.cached_sw_key = Some(sw_key);
                }
                let total_sw = self.cached_sw_total;
                let on_cnt = self.cached_sw_on;
                let shown_sw = self.cached_sw_rows.len();
                ui.label(
                    RichText::new(format!(
                        "共 {total_sw} 個開關｜已開啟 (ON)：{on_cnt} 個｜目前顯示 {shown_sw} 個"
                    ))
                    .size(11.5)
                    .color(TEXT_MUTED),
                );
                ui.add_space(4.0);

                let mut toggle_cmd: Option<(usize, bool)> = None;
                let row_h = 28.0;
                ScrollArea::vertical()
                    .id_salt("sw_scroll")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, shown_sw, |ui, row_range| {
                        for idx in row_range {
                            let s = &self.cached_sw_rows[idx];
                            ui.push_id(s.id, |ui| {
                                let bg = if idx % 2 == 0 {
                                    Color32::from_rgb(24, 31, 40)
                                } else {
                                    Color32::from_rgb(29, 37, 48)
                                };
                                Frame::none()
                                    .fill(bg)
                                    .inner_margin(Margin::symmetric(8.0, 3.0))
                                    .show(ui, |ui| {
                                        ui.set_min_height(row_h - 6.0);
                                        ui.horizontal(|ui| {
                                            ui.add_sized(
                                                [54.0, 22.0],
                                                egui::Label::new(
                                                    RichText::new(format!("#{}", s.id))
                                                        .monospace()
                                                        .size(12.5)
                                                        .color(STEAM_BLUE),
                                                ),
                                            );
                                            let name_w = (ui.available_width() - 100.0).max(120.0);
                                            ui.add_sized(
                                                [name_w, 22.0],
                                                egui::Label::new(
                                                    RichText::new(&s.name)
                                                        .size(13.5)
                                                        .color(TEXT_MAIN),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&s.name);

                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let (lbl, fill, txt_col) = if s.value {
                                                        (
                                                            "● ON",
                                                            Color32::from_rgb(22, 163, 74),
                                                            Color32::WHITE,
                                                        )
                                                    } else {
                                                        (
                                                            "○ OFF",
                                                            Color32::from_rgb(40, 51, 68),
                                                            Color32::from_rgb(203, 213, 225),
                                                        )
                                                    };
                                                    if ui
                                                        .add(
                                                            egui::Button::new(
                                                                RichText::new(lbl)
                                                                    .size(12.5)
                                                                    .strong()
                                                                    .color(txt_col),
                                                            )
                                                            .fill(fill)
                                                            .min_size(Vec2::new(76.0, 22.0)),
                                                        )
                                                        .clicked()
                                                    {
                                                        toggle_cmd = Some((s.id, !s.value));
                                                    }
                                                },
                                            );
                                        });
                                    });
                            });
                        }
                    });

                if let Some((sid, val)) = toggle_cmd {
                    match self.save_editor.as_mut() {
                        Some(ActiveSaveEditor::RmmvMz(e)) => e.set_switch(sid, val),
                        Some(ActiveSaveEditor::Rgss(e)) => e.set_switch(sid, val),
                        _ => {}
                    }
                    self.mark_save_mutated();
                    self.status_toast =
                        format!("已切換開關 #{sid} -> {}", if val { "ON" } else { "OFF" });
                }
            }
            SaveSubTab::Inventory => {
                ui.horizontal(|ui| {
                    for (cat, label) in [("items", "道具"), ("weapons", "武器"), ("armors", "防具")]
                    {
                        let active = self.save_inv_category == cat;
                        if ui
                            .add(egui::Button::new(label).fill(if active {
                                ACCENT_BLUE
                            } else {
                                BG_CARD
                            }))
                            .clicked()
                        {
                            self.save_inv_category = cat.to_string();
                            self.edit_item_id = None;
                        }
                    }
                    ui.add(
                        egui::TextEdit::singleline(&mut self.save_inv_search)
                            .hint_text("🔍 搜尋道具...")
                            .desired_width(180.0),
                    );
                    if let Some(iid) = self.edit_item_id {
                        ui.separator();
                        ui.label(format!("#{iid} 數量:"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.edit_item_count)
                                .desired_width(70.0),
                        );
                        if ui.button("套用").clicked() {
                            if let Ok(cnt) = self.edit_item_count.trim().parse::<i64>() {
                                match self.save_editor.as_mut() {
                                    Some(ActiveSaveEditor::RmmvMz(e)) => {
                                        e.set_item_count(&self.save_inv_category, iid, cnt);
                                    }
                                    Some(ActiveSaveEditor::Rgss(e)) => {
                                        e.set_item_count(&self.save_inv_category, iid, cnt);
                                    }
                                    _ => {}
                                }
                                self.mark_save_mutated();
                                self.status_toast = format!("已設定道具 #{iid} 數量 = {cnt}");
                            } else {
                                self.status_toast = "⚠ 道具數量需為有效整數".to_string();
                            }
                        }
                    }
                });
                ui.add_space(6.0);

                let q = self.save_inv_search.trim().to_lowercase();
                let inv_key = (
                    self.save_edit_rev,
                    self.save_inv_category.clone(),
                    q.clone(),
                );
                if self.cached_inv_key.as_ref() != Some(&inv_key) {
                    let items = match self.save_editor.as_ref() {
                        Some(ActiveSaveEditor::RmmvMz(e)) => {
                            e.get_inventory(&self.save_inv_category)
                        }
                        Some(ActiveSaveEditor::Rgss(e)) => e.get_inventory(&self.save_inv_category),
                        _ => Vec::new(),
                    };
                    self.cached_inv_rows = items
                        .into_iter()
                        .filter(|it| {
                            q.is_empty()
                                || it.name.to_lowercase().contains(&q)
                                || it.id.to_string().contains(&q)
                        })
                        .collect();
                    self.cached_inv_key = Some(inv_key);
                }

                let shown_inv = self.cached_inv_rows.len();
                let mut open_item_edit: Option<(usize, String)> = None;
                let row_h = 28.0;
                ScrollArea::vertical()
                    .id_salt("inv_scroll")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, shown_inv, |ui, row_range| {
                        for idx in row_range {
                            let it = &self.cached_inv_rows[idx];
                            ui.push_id(it.id, |ui| {
                                let bg = if idx % 2 == 0 {
                                    Color32::from_rgb(24, 31, 40)
                                } else {
                                    Color32::from_rgb(29, 37, 48)
                                };
                                Frame::none()
                                    .fill(bg)
                                    .inner_margin(Margin::symmetric(8.0, 3.0))
                                    .show(ui, |ui| {
                                        ui.set_min_height(row_h - 6.0);
                                        ui.horizontal(|ui| {
                                            ui.add_sized(
                                                [52.0, 22.0],
                                                egui::Label::new(
                                                    RichText::new(format!("#{}", it.id))
                                                        .monospace()
                                                        .size(12.5)
                                                        .color(STEAM_BLUE),
                                                ),
                                            );
                                            let name_w =
                                                (ui.available_width() * 0.28).clamp(110.0, 230.0);
                                            ui.add_sized(
                                                [name_w, 22.0],
                                                egui::Label::new(
                                                    RichText::new(&it.name)
                                                        .size(13.0)
                                                        .color(TEXT_MAIN),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&it.name);

                                            let desc_w = (ui.available_width() - 135.0).max(80.0);
                                            ui.add_sized(
                                                [desc_w, 22.0],
                                                egui::Label::new(
                                                    RichText::new(truncate_chars(
                                                        &it.description,
                                                        42,
                                                    ))
                                                    .size(12.0)
                                                    .color(TEXT_MUTED),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&it.description);

                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if ui.button("修改").clicked() {
                                                        open_item_edit =
                                                            Some((it.id, it.count.to_string()));
                                                    }
                                                    ui.label(
                                                        RichText::new(format!("x{}", it.count))
                                                            .monospace()
                                                            .size(12.5)
                                                            .color(STEAM_BLUE),
                                                    );
                                                },
                                            );
                                        });
                                    });
                            });
                        }
                    });
                if let Some((iid, cnt_str)) = open_item_edit {
                    self.edit_item_id = Some(iid);
                    self.edit_item_count = cnt_str;
                }
            }
        }
    }

    pub(super) fn render_kv_save_editor(&mut self, ui: &mut egui::Ui) {
        Frame::none()
            .fill(BG_PANEL)
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::symmetric(12.0, 8.0))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    match self.save_editor.as_mut() {
                        Some(ActiveSaveEditor::Sol(e))
                            if ui
                                .button("✨ LostLife 一鍵全解鎖 (滿好感/全服裝/全體位)")
                                .clicked() =>
                        {
                            let n = e.unlock_all_lostlife();
                            if n > 0 {
                                self.mark_save_mutated();
                            }
                            self.status_toast =
                                format!("✅ 已解鎖 {n} 項 LostLife 欄位 (記得寫入存檔)");
                        }
                        Some(ActiveSaveEditor::Tyrano(e))
                            if ui.button("✨ 一鍵滿金錢 / 好感 / 等級").clicked() =>
                        {
                            let n = e.apply_max_cheats();
                            if n > 0 {
                                self.mark_save_mutated();
                            }
                            self.status_toast = format!("✅ 已套用 {n} 項 Tyrano 預設強化");
                        }
                        Some(ActiveSaveEditor::Es3(e))
                            if ui.button("✨ 一鍵解鎖全部 CG / 旗標").clicked() =>
                        {
                            let n = e.unlock_all_flags();
                            if n > 0 {
                                self.mark_save_mutated();
                            }
                            self.status_toast = format!("✅ 已解鎖 {n} 個 EasySave3 / JSON 旗標");
                        }
                        Some(ActiveSaveEditor::UnityPrefs(e)) => {
                            let mut unlocked_prefs: Option<usize> = None;
                            let mut toggled_sys = false;
                            if ui.button("✨ 一鍵解鎖全部 CG / 旗標").clicked() {
                                unlocked_prefs = Some(e.unlock_all_flags());
                            }
                            if ui
                                .checkbox(&mut e.show_system_keys, "顯示 Unity 系統鍵")
                                .changed()
                            {
                                toggled_sys = true;
                            }
                            if let Some(n) = unlocked_prefs {
                                if n > 0 {
                                    self.mark_save_mutated();
                                }
                                self.status_toast = format!("✅ 已解鎖 {n} 個 PlayerPrefs 旗標");
                            }
                            if toggled_sys {
                                self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
                            }
                        }
                        Some(ActiveSaveEditor::Unreal(e))
                            if ui.button("✨ 一鍵解鎖全部 CG / 旗標").clicked() =>
                        {
                            let n = e.unlock_all_flags();
                            if n > 0 {
                                self.mark_save_mutated();
                            }
                            self.status_toast = format!("✅ 已解鎖 {n} 個 Unreal GVAS 旗標");
                        }
                        Some(ActiveSaveEditor::GodotText(e))
                            if ui.button("✨ 一鍵解鎖全部 CG / 旗標").clicked() =>
                        {
                            let n = e.unlock_all_flags();
                            if n > 0 {
                                self.mark_save_mutated();
                            }
                            self.status_toast = format!("✅ 已解鎖 {n} 個 Godot 旗標");
                        }
                        _ => {}
                    }

                    let has_action = matches!(
                        self.save_editor,
                        Some(
                            ActiveSaveEditor::Sol(_)
                                | ActiveSaveEditor::Tyrano(_)
                                | ActiveSaveEditor::Es3(_)
                                | ActiveSaveEditor::UnityPrefs(_)
                                | ActiveSaveEditor::Unreal(_)
                                | ActiveSaveEditor::GodotText(_)
                        )
                    );
                    if has_action {
                        ui.add_space(6.0);
                    }
                    ui.label("🔍 搜尋：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.save_kv_search)
                            .hint_text("鍵名或數值關鍵字...")
                            .desired_width(200.0),
                    );
                    if !self.save_kv_search.is_empty() && ui.small_button("✕").clicked() {
                        self.save_kv_search.clear();
                    }
                });
            });

        if let Some(key) = self.edit_kv_key.clone() {
            ui.add_space(6.0);
            let disp_key = self.kv_display_key(&key);
            let mut close_edit = false;
            Frame::none()
                .fill(BG_CARD)
                .stroke(Stroke::new(1.0_f32, ACCENT_BLUE))
                .rounding(Rounding::same(6.0))
                .inner_margin(Margin::symmetric(10.0, 6.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("✏ 編輯 [{disp_key}]"))
                                .strong()
                                .color(STEAM_BLUE),
                        );
                        let edit_resp = ui.add(
                            egui::TextEdit::singleline(&mut self.edit_kv_val).desired_width(220.0),
                        );
                        let enter_submit =
                            edit_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let esc_cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
                        if enter_submit
                            || ui
                                .add(
                                    egui::Button::new(RichText::new("套用").color(Color32::WHITE))
                                        .fill(ACCENT_BLUE),
                                )
                                .clicked()
                        {
                            let val = self.edit_kv_val.clone();
                            if self.apply_kv_update(&key, &val) {
                                self.status_toast =
                                    format!("✅ 已更新 {disp_key} = {val}（記得按寫入存檔）");
                                close_edit = true;
                            } else {
                                self.status_toast =
                                    format!("⚠ 數值格式與欄位「{disp_key}」的型別不符，未套用");
                            }
                        }
                        if esc_cancel || ui.button("✕ 取消").clicked() {
                            close_edit = true;
                        }
                    });
                });
            if close_edit {
                self.edit_kv_key = None;
            }
        }

        ui.add_space(6.0);
        let kv_trimmed = self.save_kv_search.trim();
        let cache_hit = self
            .cached_kv_key
            .as_ref()
            .is_some_and(|(rev, q)| *rev == self.save_edit_rev && q.as_str() == kv_trimmed);
        if !cache_hit {
            let kv_q = kv_trimmed.to_lowercase();
            let kv_key = (self.save_edit_rev, kv_trimmed.to_string());
            // (key, display_value, editable_raw_value, is_scalar_editable)
            let entries: Vec<(String, String, String, bool)> = match self.save_editor.as_ref() {
                Some(ActiveSaveEditor::Sol(e)) => e
                    .data
                    .iter()
                    .map(|(k, v)| {
                        let s = v.display_compact();
                        (k.clone(), s.clone(), s, v.is_scalar())
                    })
                    .filter(|(k, d, _, _)| {
                        kv_q.is_empty()
                            || k.to_lowercase().contains(&kv_q)
                            || d.to_lowercase().contains(&kv_q)
                    })
                    .collect(),
                Some(ActiveSaveEditor::Tyrano(e)) => e
                    .get_editable_entries()
                    .into_iter()
                    .map(|(k, raw, editable)| (k, raw.clone(), raw, editable))
                    .filter(|(k, d, _, _)| {
                        kv_q.is_empty()
                            || k.to_lowercase().contains(&kv_q)
                            || d.to_lowercase().contains(&kv_q)
                    })
                    .collect(),
                Some(ActiveSaveEditor::Es3(e)) => e
                    .get_entries()
                    .into_iter()
                    .map(|(k, t, raw, editable)| (k, format!("[{t}] {raw}"), raw, editable))
                    .filter(|(k, d, _, _)| {
                        kv_q.is_empty()
                            || k.to_lowercase().contains(&kv_q)
                            || d.to_lowercase().contains(&kv_q)
                    })
                    .collect(),
                Some(ActiveSaveEditor::UnityPrefs(e)) => e
                    .get_entries()
                    .into_iter()
                    .filter(|(k, d, _, _)| {
                        kv_q.is_empty()
                            || e.display_key_for(k).to_lowercase().contains(&kv_q)
                            || k.to_lowercase().contains(&kv_q)
                            || d.to_lowercase().contains(&kv_q)
                    })
                    .collect(),
                Some(ActiveSaveEditor::Unreal(e)) => e
                    .get_entries()
                    .into_iter()
                    .filter(|(k, d, _, _)| {
                        kv_q.is_empty()
                            || k.to_lowercase().contains(&kv_q)
                            || d.to_lowercase().contains(&kv_q)
                    })
                    .collect(),
                Some(ActiveSaveEditor::GodotText(e)) => e
                    .get_entries()
                    .into_iter()
                    .filter(|(k, d, _, _)| {
                        kv_q.is_empty()
                            || k.to_lowercase().contains(&kv_q)
                            || d.to_lowercase().contains(&kv_q)
                    })
                    .collect(),
                _ => Vec::new(),
            };
            self.cached_kv_rows = entries;
            self.cached_kv_key = Some(kv_key);
        }

        let shown_kv = self.cached_kv_rows.len();
        ui.label(
            RichText::new(format!(
                "共 {shown_kv} 個欄位（支援直接切換布林或滾輪/按鈕調數值）"
            ))
            .size(11.5)
            .color(TEXT_MUTED),
        );
        ui.add_space(4.0);

        let mut kv_inline_update: Option<(String, String)> = None;
        let mut open_kv_edit: Option<(String, String)> = None;
        let shift_held = ui.input(|i| i.modifiers.shift);
        let eff_step = if shift_held { 10 } else { 1 };
        let row_h = 28.0;
        ScrollArea::vertical()
            .id_salt("kv_scroll")
            .auto_shrink([false, false])
            .show_rows(ui, row_h, shown_kv, |ui, row_range| {
                for idx in row_range {
                    let (k, display_v, raw_v, editable) = &self.cached_kv_rows[idx];
                    ui.push_id(k.as_str(), |ui| {
                        let bg = if idx % 2 == 0 {
                            Color32::from_rgb(24, 31, 40)
                        } else {
                            Color32::from_rgb(29, 37, 48)
                        };
                        Frame::none()
                            .fill(bg)
                            .inner_margin(Margin::symmetric(8.0, 3.0))
                            .show(ui, |ui| {
                                ui.set_min_height(row_h - 6.0);
                                ui.horizontal(|ui| {
                                    let key_w = (ui.available_width() * 0.36).clamp(110.0, 260.0);
                                    let shown_key = match self.save_editor.as_ref() {
                                        Some(ActiveSaveEditor::UnityPrefs(e)) => {
                                            e.display_key_for(k)
                                        }
                                        _ => k.as_str(),
                                    };
                                    ui.add_sized(
                                        [key_w, 22.0],
                                        egui::Label::new(
                                            RichText::new(shown_key).size(13.0).color(STEAM_BLUE),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(k);

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if !*editable {
                                            ui.add_enabled(false, egui::Button::new("🔒 結構唯讀"))
                                                .on_disabled_hover_text(
                                                    "陣列或物件結構不支援純字串覆寫，以避免損毀存檔",
                                                );
                                            ui.label(
                                                RichText::new(truncate_chars(display_v, 36))
                                                    .size(12.0)
                                                    .color(TEXT_MUTED),
                                            )
                                            .on_hover_text(display_v);
                                        } else if raw_v.eq_ignore_ascii_case("true")
                                            || raw_v.eq_ignore_ascii_case("false")
                                        {
                                            let is_on = raw_v.eq_ignore_ascii_case("true");
                                            let (lbl, fill, txt_col) = if is_on {
                                                ("● TRUE", Color32::from_rgb(22, 163, 74), Color32::WHITE)
                                            } else {
                                                (
                                                    "○ FALSE",
                                                    Color32::from_rgb(40, 51, 68),
                                                    Color32::from_rgb(203, 213, 225),
                                                )
                                            };
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(lbl)
                                                            .size(12.0)
                                                            .strong()
                                                            .color(txt_col),
                                                    )
                                                    .fill(fill)
                                                    .min_size(Vec2::new(78.0, 22.0)),
                                                )
                                                .clicked()
                                            {
                                                kv_inline_update = Some((
                                                    k.clone(),
                                                    if is_on { "false" } else { "true" }.to_string(),
                                                ));
                                            }
                                        } else if let Some(new_val) =
                                            render_numeric_stepper_str(ui, raw_v, eff_step)
                                        {
                                            kv_inline_update = Some((k.clone(), new_val));
                                        } else {
                                            if ui.button("編輯").clicked() {
                                                open_kv_edit = Some((k.clone(), raw_v.clone()));
                                            }
                                            ui.label(
                                                RichText::new(truncate_chars(display_v, 36))
                                                    .size(12.5)
                                                    .color(TEXT_MAIN),
                                            )
                                            .on_hover_text(display_v);
                                        }
                                    });
                                });
                            });
                    });
                }
            });

        if let Some((k, v)) = open_kv_edit {
            self.edit_kv_key = Some(k);
            self.edit_kv_val = v;
        }
        if let Some((k, new_val)) = kv_inline_update {
            let disp_k = self.kv_display_key(&k);
            if self.apply_kv_update(&k, &new_val) {
                self.status_toast = format!("✅ 已更新 {disp_k} = {new_val}（記得按寫入存檔）");
            } else {
                self.status_toast = format!("⚠ 數值格式與欄位「{disp_k}」的型別不符，未套用");
            }
        }
    }
}
