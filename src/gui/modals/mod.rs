//! Modal dialogs split by domain: core confirmations/pickers, metadata/tag/cover/batch,
//! health check, catalog import/backup/sync status, and library manager.

mod health;
mod library;
mod meta;
mod sync_import;

pub(super) use super::*;

#[derive(Clone, Default)]
pub(super) struct BatchEditDraft {
    add_tags: String,
    remove_tags: String,
    add_collection: String,
    rating_mode: u8, // 0=unchanged, 1..=5=set, 6=clear
    played_mode: u8, // 0=unchanged, 1=mark played, 2=unmark played
}

impl CheatGuiApp {
    pub(super) fn execute_pending_dirty_action(&mut self, action: PendingDirtyAction) {
        match action {
            PendingDirtyAction::SelectGame {
                meta_key,
                prefer_cheat_tab,
            } => {
                self.teardown_active_game_session();
                self.apply_selected_entry(&meta_key, prefer_cheat_tab);
            }
            PendingDirtyAction::SelectSave(i) => {
                if let Some((uentry, p, engine, data_dir, folder, gname)) = self
                    .selected_meta_key
                    .as_deref()
                    .and_then(|k| self.find_unified_entry(k))
                    .and_then(|u| {
                        u.installed.as_ref().and_then(|g| {
                            g.save_files.get(i).map(|p| {
                                (
                                    u.clone(),
                                    p.clone(),
                                    g.engine.clone(),
                                    g.data_dir.clone(),
                                    g.folder.clone(),
                                    g.name.clone(),
                                )
                            })
                        })
                    })
                {
                    if let Err(e) = guard_action(&uentry, GameAction::SaveManager) {
                        self.status_toast = format!("🔒 {e}");
                        return;
                    }
                    self.selected_save_idx = i;
                    self.load_save_file(&p, &engine, data_dir.as_deref(), &folder, &gname);
                }
            }
            PendingDirtyAction::ManualOpenSave(path) => {
                if let Some((uentry, engine, data_dir, folder, gname)) = self
                    .selected_meta_key
                    .as_deref()
                    .and_then(|k| self.find_unified_entry(k))
                    .and_then(|u| {
                        u.installed.as_ref().map(|g| {
                            (
                                u.clone(),
                                g.engine.clone(),
                                g.data_dir.clone(),
                                g.folder.clone(),
                                g.name.clone(),
                            )
                        })
                    })
                {
                    if let Err(e) = guard_action(&uentry, GameAction::SaveManager) {
                        self.status_toast = format!("🔒 {e}");
                        return;
                    }
                    self.load_save_file(&path, &engine, data_dir.as_deref(), &folder, &gname);
                }
            }
            PendingDirtyAction::ReloadSave => {
                self.reload_current_save();
            }
            PendingDirtyAction::RestoreOriginal => {
                if let Some(ActiveSaveEditor::UnityPrefs(e)) = self.save_editor.as_mut() {
                    match e.restore_original() {
                        Ok(n) => {
                            self.save_dirty = false;
                            self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
                            self.status_toast =
                                format!("♻ 已還原 {n} 項原始 PlayerPrefs 登錄檔鍵值！");
                        }
                        Err(err) => {
                            self.status_toast = format!("⚠ 還原 PlayerPrefs 失敗: {err}");
                        }
                    }
                    return;
                }
                if let (Some(save_path), Some((uentry, engine, data_dir, folder, gname))) = (
                    self.save_editor_path(),
                    self.selected_meta_key
                        .as_deref()
                        .and_then(|k| self.find_unified_entry(k))
                        .and_then(|u| {
                            u.installed.as_ref().map(|g| {
                                (
                                    u.clone(),
                                    g.engine.clone(),
                                    g.data_dir.clone(),
                                    g.folder.clone(),
                                    g.name.clone(),
                                )
                            })
                        }),
                ) {
                    if let Err(e) = guard_action(&uentry, GameAction::SaveManager) {
                        self.status_toast = format!("🔒 {e}");
                        return;
                    }
                    if restore_original_backup(&save_path) {
                        self.load_save_file(
                            &save_path,
                            &engine,
                            data_dir.as_deref(),
                            &folder,
                            &gname,
                        );
                        self.status_toast = "♻ 已還原至首次修改前的原始存檔！".to_string();
                    } else {
                        self.status_toast = "⚠ 找不到此存檔的原始備份".to_string();
                    }
                }
            }
            PendingDirtyAction::RestoreBackup(bak_p) => {
                if let (Some(save_path), Some((uentry, engine, data_dir, folder, gname))) = (
                    self.save_editor_path(),
                    self.selected_meta_key
                        .as_deref()
                        .and_then(|k| self.find_unified_entry(k))
                        .and_then(|u| {
                            u.installed.as_ref().map(|g| {
                                (
                                    u.clone(),
                                    g.engine.clone(),
                                    g.data_dir.clone(),
                                    g.folder.clone(),
                                    g.name.clone(),
                                )
                            })
                        }),
                ) {
                    if let Err(e) = guard_action(&uentry, GameAction::SaveManager) {
                        self.status_toast = format!("🔒 {e}");
                        return;
                    }
                    match restore_backup_file(&bak_p, &save_path) {
                        Ok(()) => {
                            self.load_save_file(
                                &save_path,
                                &engine,
                                data_dir.as_deref(),
                                &folder,
                                &gname,
                            );
                            self.status_toast = format!(
                                "♻ 已從備份還原：{}",
                                bak_p
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("backup")
                            );
                        }
                        Err(e) => self.status_toast = format!("❌ 還原備份失敗: {e}"),
                    }
                }
            }
            PendingDirtyAction::OpenUnityPrefs => {
                if let Some((uentry, folder, gname)) = self
                    .selected_meta_key
                    .as_deref()
                    .and_then(|k| self.find_unified_entry(k))
                    .and_then(|u| {
                        u.installed
                            .as_ref()
                            .map(|g| (u.clone(), g.folder.clone(), g.name.clone()))
                    })
                {
                    if let Err(e) = guard_action(&uentry, GameAction::SaveManager) {
                        self.status_toast = format!("🔒 {e}");
                        return;
                    }
                    match UnityPlayerPrefsEditor::open_for_game(&folder, &gname) {
                        Ok(ed) => {
                            let cnt = ed.entries.len();
                            let subkey = ed.reg_subkey.clone();
                            self.save_dirty = false;
                            self.backup_history_cache = None;
                            self.edit_kv_key = None;
                            self.save_editor = Some(ActiveSaveEditor::UnityPrefs(ed));
                            self.save_edit_rev = self.save_edit_rev.wrapping_add(1);
                            self.status_toast =
                                format!("✅ 已載入 PlayerPrefs (HKCU\\{subkey}，共 {cnt} 個鍵值)");
                        }
                        Err(e) => {
                            self.status_toast = format!("⚠ {e}");
                        }
                    }
                }
            }
        }
    }

    pub(super) fn render_actor_modal(&mut self, ctx: &egui::Context) {
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut apply_actor = false;

        if let Some(modal) = self.actor_modal.as_mut() {
            egui::Window::new(format!(
                "編輯角色 #{} — {}",
                modal.actor_id,
                truncate_chars(&modal.actor_name, 20)
            ))
            .id(egui::Id::new("actor_modal_win"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(360.0);
                ui.label(
                    RichText::new("提示：修改 HP / MP 時會自動同步更新最大值 (MaxHP / MaxMP)")
                        .size(12.0)
                        .color(STEAM_BLUE),
                );
                ui.add_space(6.0);
                egui::Grid::new("actor_edit_grid").show(ui, |ui| {
                    ui.label("等級 (Level):");
                    ui.text_edit_singleline(&mut modal.level);
                    ui.end_row();
                    ui.label("目前 HP:");
                    ui.text_edit_singleline(&mut modal.hp);
                    ui.end_row();
                    ui.label("最大 HP (留空自動同步):");
                    ui.text_edit_singleline(&mut modal.mhp);
                    ui.end_row();
                    ui.label("目前 MP / SP:");
                    ui.text_edit_singleline(&mut modal.mp);
                    ui.end_row();
                    ui.label("最大 MP (留空自動同步):");
                    ui.text_edit_singleline(&mut modal.mmp);
                    ui.end_row();
                    ui.label("經驗值 (EXP):");
                    ui.text_edit_singleline(&mut modal.exp);
                    ui.end_row();
                });

                ui.separator();
                ui.label(RichText::new("額外屬性加成 (ParamPlus，保留原值不預設999)").size(12.0));
                let pnames = [
                    "MHP+", "MMP+", "ATK+", "DEF+", "MAT+", "MDF+", "AGI+", "LUK+",
                ];
                egui::Grid::new("actor_pp_grid").show(ui, |ui| {
                    for i in (0..8).step_by(2) {
                        ui.label(pnames[i]);
                        ui.add(
                            egui::TextEdit::singleline(&mut modal.param_plus[i])
                                .desired_width(70.0),
                        );
                        ui.label(pnames[i + 1]);
                        ui.add(
                            egui::TextEdit::singleline(&mut modal.param_plus[i + 1])
                                .desired_width(70.0),
                        );
                        ui.end_row();
                    }
                });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("套用修改").color(Color32::WHITE))
                                .fill(ACCENT_BLUE),
                        )
                        .clicked()
                    {
                        apply_actor = true;
                        close_modal = true;
                    }
                    if ui.button("取消").clicked() {
                        close_modal = true;
                    }
                });
            });
        }

        if apply_actor {
            let parsed_req = self.actor_modal.as_ref().map(|m| {
                let parse_opt_i64 = |s: &str| -> Result<Option<i64>, ()> {
                    let t = s.trim();
                    if t.is_empty() {
                        Ok(None)
                    } else {
                        t.parse::<i64>().map(Some).map_err(|_| ())
                    }
                };
                let parsed_all = (|| -> Result<_, ()> {
                    let lv = parse_opt_i64(&m.level)?;
                    let hp = parse_opt_i64(&m.hp)?;
                    let mhp = parse_opt_i64(&m.mhp)?;
                    let mp = parse_opt_i64(&m.mp)?;
                    let mmp = parse_opt_i64(&m.mmp)?;
                    let exp = parse_opt_i64(&m.exp)?;
                    let mut pp = [0i64; 8];
                    for (i, s) in m.param_plus.iter().enumerate() {
                        pp[i] = parse_opt_i64(s)?.unwrap_or(0);
                    }
                    Ok((lv, hp, mhp, mp, mmp, exp, pp))
                })();
                (
                    m.actor_id,
                    m.actor_name.clone(),
                    m.orig_mhp,
                    m.orig_mmp,
                    parsed_all,
                )
            });

            if let Some((actor_id, actor_name, orig_mhp, orig_mmp, parsed_all)) = parsed_req {
                match parsed_all {
                    Ok((lv, hp, mhp, mp, mmp, exp, pp)) => {
                        let mhp_arg = if mhp == orig_mhp { None } else { mhp };
                        let mmp_arg = if mmp == orig_mmp { None } else { mmp };
                        match self.save_editor.as_mut() {
                            Some(ActiveSaveEditor::RmmvMz(e)) => {
                                e.update_actor(
                                    actor_id,
                                    lv,
                                    hp,
                                    mp,
                                    exp,
                                    Some(pp),
                                    mhp_arg,
                                    mmp_arg,
                                    true,
                                );
                            }
                            Some(ActiveSaveEditor::Rgss(e)) => {
                                e.update_actor(
                                    actor_id,
                                    lv,
                                    hp,
                                    mp,
                                    exp,
                                    Some(pp),
                                    mhp_arg,
                                    mmp_arg,
                                    true,
                                );
                            }
                            _ => {}
                        }
                        self.mark_save_mutated();
                        self.status_toast =
                            format!("✅ 已更新角色「{}」，記得點擊「寫入存檔」", actor_name);
                    }
                    Err(()) => {
                        self.status_toast =
                            "❌ 角色數值格式錯誤：所有欄位必須為有效整數（未套用變更）".to_string();
                        close_modal = false;
                    }
                }
            }
        }
        if close_modal {
            self.actor_modal = None;
        }
    }

    pub(super) fn render_lucky_modal(&mut self, ctx: &egui::Context) {
        let Some(key) = self.lucky_modal.clone() else {
            return;
        };
        let Some(entry) = self.find_unified_entry(&key).cloned() else {
            self.lucky_modal = None;
            return;
        };
        if entry.install_status != InstallStatus::Installed {
            self.lucky_modal = None;
            return;
        }

        let caps = capabilities_for(&entry);
        let detail_title = format_unified_detail_title(&entry);
        let unplayed_total = self.cached_unplayed_count;
        let tex = self.get_or_load_cover(ctx, &entry.meta_key, entry.cover_path.as_deref());

        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut do_reroll = false;
        let mut do_launch = false;
        let mut do_detail = false;
        let mut do_open_folder = false;
        let mut do_mark_played = false;

        egui::Window::new("隨機抽選（未標記已遊玩）")
            .id(egui::Id::new("lucky_modal_win"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(460.0);
                ui.vertical_centered(|ui| {
                    let cover_sz = Vec2::new(352.0, 220.0);
                    if let Some(t) = &tex {
                        let uv = aspect_cover_uv(t.size_vec2(), cover_sz);
                        ui.add(
                            egui::Image::new((t.id(), cover_sz))
                                .uv(uv)
                                .rounding(Rounding::same(8.0)),
                        );
                    } else {
                        let (rect, _) = ui.allocate_exact_size(cover_sz, Sense::hover());
                        ui.painter().rect_filled(
                            rect,
                            Rounding::same(8.0),
                            Color32::from_rgb(20, 27, 36),
                        );
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            if entry.cover_path.is_some() {
                                "⏳ 載入封面中..."
                            } else {
                                "尚無封面圖片"
                            },
                            egui::FontId::proportional(13.0),
                            TEXT_MUTED,
                        );
                    }
                    ui.add_space(8.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(&detail_title)
                                .size(16.0)
                                .strong()
                                .color(TEXT_MAIN),
                        )
                        .wrap(),
                    );
                    ui.add_space(4.0);
                    let eng_disp = entry
                        .installed
                        .as_ref()
                        .map(|g| g.engine_label.as_str())
                        .unwrap_or("未安裝");
                    ui.label(
                        RichText::new(format!(
                            "引擎：{eng_disp} | 剩餘未遊玩遊戲：{unplayed_total} 款"
                        ))
                        .size(12.0)
                        .color(TEXT_MUTED),
                    );
                });

                if !entry.tags.is_empty() {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        for t in entry.tags.iter().take(10) {
                            ui.add(
                                egui::Button::new(
                                    RichText::new(format!("#{t}"))
                                        .size(11.5)
                                        .color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(13, 148, 136))
                                .rounding(Rounding::same(10.0))
                                .sense(Sense::hover()),
                            );
                        }
                    });
                }

                ui.add_space(12.0);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            caps.can_launch,
                            egui::Button::new(
                                RichText::new("直接啟動").strong().color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(22, 163, 74))
                            .min_size(Vec2::new(112.0, 32.0)),
                        )
                        .clicked()
                    {
                        do_launch = true;
                    }
                    if ui
                        .add_enabled(
                            caps.can_live_hook || caps.can_manage_saves || caps.can_memory_scan,
                            egui::Button::new(RichText::new("進入修改器").color(Color32::WHITE))
                                .fill(ACCENT_BLUE)
                                .min_size(Vec2::new(96.0, 32.0)),
                        )
                        .clicked()
                    {
                        do_detail = true;
                        close_modal = true;
                    }
                    if ui
                        .add_enabled(
                            caps.can_open_folder,
                            egui::Button::new("開啟資料夾").min_size(Vec2::new(92.0, 32.0)),
                        )
                        .clicked()
                    {
                        do_open_folder = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new("再抽一次").color(Color32::WHITE))
                                .fill(Color32::from_rgb(147, 51, 234))
                                .min_size(Vec2::new(88.0, 32.0)),
                        )
                        .clicked()
                    {
                        do_reroll = true;
                    }
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("標記已遊玩並再抽").clicked() {
                        do_mark_played = true;
                        do_reroll = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("關閉").clicked() {
                            close_modal = true;
                        }
                    });
                });
            });

        if do_launch {
            self.launch_game_at(&key);
        }
        if do_open_folder {
            self.open_game_folder_for_entry(&key);
        }
        if do_detail {
            self.open_game_detail_by_key(&key);
        }
        if do_mark_played {
            self.toggle_played_tag(&key);
        }
        if close_modal {
            self.lucky_modal = None;
        } else if do_reroll {
            self.roll_lucky_game(Some(&key));
        }
    }

    pub(super) fn render_store_picker_modal(&mut self, ctx: &egui::Context) {
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut open_urls: Vec<String> = Vec::new();

        if let Some(modal) = self.store_picker_modal.as_ref() {
            let short_title = truncate_chars(&modal.game_title, 26);
            egui::Window::new(format!("開啟商店頁面 — {short_title}"))
                .id(egui::Id::new("store_picker_modal_win"))
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(380.0);
                    ui.label(
                        RichText::new("此遊戲設定了多個商店編號，請選擇要開啟哪一個商店頁面：")
                            .size(12.5)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(10.0);
                    let btn_w = ui.available_width().max(320.0);
                    for (lbl, url) in &modal.urls {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("開啟 {lbl}"))
                                        .size(14.0)
                                        .color(Color32::WHITE),
                                )
                                .fill(ACCENT_BLUE)
                                .min_size(Vec2::new(btn_w, 32.0)),
                            )
                            .on_hover_text(url)
                            .clicked()
                        {
                            open_urls.push(url.clone());
                            close_modal = true;
                        }
                        ui.add_space(6.0);
                    }

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("全部一起開啟").clicked() {
                            open_urls.extend(modal.urls.iter().map(|(_, u)| u.clone()));
                            close_modal = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("取消").clicked() {
                                close_modal = true;
                            }
                        });
                    });
                });
        }

        for url in open_urls {
            self.status_toast = Self::open_store_url(&url);
        }
        if close_modal {
            self.store_picker_modal = None;
        }
    }

    pub(super) fn render_dirty_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending_dirty_action.clone() else {
            return;
        };
        let mut choice: Option<u8> = if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            Some(0)
        } else {
            None
        };

        egui::Window::new("尚未儲存的存檔變更")
            .id(egui::Id::new("dirty_confirm_modal_win"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(400.0);
                ui.label(
                    RichText::new("目前存檔仍有尚未寫入磁碟的修改，確定要繼續此操作嗎？")
                        .size(13.5)
                        .color(TEXT_MAIN),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("建議先點擊「寫入存檔並繼續」，避免修改內容遺失。")
                        .size(12.0)
                        .color(TEXT_MUTED),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("寫入存檔並繼續").color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(22, 163, 74)),
                        )
                        .clicked()
                    {
                        choice = Some(1);
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("捨棄修改並繼續").color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(185, 28, 28)),
                        )
                        .clicked()
                    {
                        choice = Some(2);
                    }
                    if ui.button("取消").clicked() {
                        choice = Some(0);
                    }
                });
            });

        match choice {
            Some(1) => {
                self.pending_dirty_action = None;
                if self.save_current_save_editor().is_ok() {
                    self.execute_pending_dirty_action(action);
                }
            }
            Some(2) => {
                self.pending_dirty_action = None;
                self.save_dirty = false;
                self.execute_pending_dirty_action(action);
            }
            Some(0) => {
                self.pending_dirty_action = None;
            }
            _ => {}
        }
    }

    // -----------------------------------------------------------------------
    // #7 Batch Edit Modal
    // -----------------------------------------------------------------------
}
