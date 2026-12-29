//! Library header, filter bar, presets, keyboard navigation, dual-pane sidebar/list,
//! onboarding card, context menu, and cover gallery view.

use super::*;

fn format_sync_hm(ts: u64) -> String {
    if ts == 0 {
        return "尚未同步".to_string();
    }
    Local
        .timestamp_opt(ts as i64, 0)
        .single()
        .map(|dt| dt.format("%H:%M").to_string())
        .unwrap_or_else(|| "已同步".to_string())
}

fn install_filter_to_key(f: InstallFilter) -> &'static str {
    match f {
        InstallFilter::All => "all",
        InstallFilter::Installed => "installed",
        InstallFilter::Uninstalled => "uninstalled",
    }
}

fn install_filter_from_key(k: &str) -> InstallFilter {
    match k {
        "installed" => InstallFilter::Installed,
        "uninstalled" => InstallFilter::Uninstalled,
        _ => InstallFilter::All,
    }
}

fn source_filter_to_key(f: SourceFilter) -> &'static str {
    match f {
        SourceFilter::All => "all",
        SourceFilter::DLsite => "dlsite",
        SourceFilter::Steam => "steam",
        SourceFilter::P072 => "072",
        SourceFilter::Other => "other",
    }
}

fn source_filter_from_key(k: &str) -> SourceFilter {
    match k {
        "dlsite" => SourceFilter::DLsite,
        "steam" => SourceFilter::Steam,
        "072" => SourceFilter::P072,
        "other" => SourceFilter::Other,
        _ => SourceFilter::All,
    }
}

fn collection_filter_to_key(f: &CollectionFilter) -> String {
    match f {
        CollectionFilter::All => "all".to_string(),
        CollectionFilter::Uncategorized => "uncategorized".to_string(),
        CollectionFilter::Named(n) => format!("named:{n}"),
    }
}

fn collection_filter_from_key(k: &str) -> CollectionFilter {
    if k == "uncategorized" {
        CollectionFilter::Uncategorized
    } else if let Some(name) = k.strip_prefix("named:") {
        if name.trim().is_empty() {
            CollectionFilter::All
        } else {
            CollectionFilter::Named(name.to_string())
        }
    } else {
        CollectionFilter::All
    }
}

fn rating_filter_to_key(f: RatingFilter) -> &'static str {
    match f {
        RatingFilter::All => "all",
        RatingFilter::RatedOnly => "rated",
        RatingFilter::AtLeast(4) => "4+",
        RatingFilter::AtLeast(5) => "5+",
        RatingFilter::AtLeast(_) => "rated",
    }
}

fn rating_filter_from_key(k: &str) -> RatingFilter {
    match k {
        "rated" => RatingFilter::RatedOnly,
        "4+" => RatingFilter::AtLeast(4),
        "5+" => RatingFilter::AtLeast(5),
        _ => RatingFilter::All,
    }
}

fn played_filter_to_key(f: PlayedFilter) -> &'static str {
    match f {
        PlayedFilter::All => "all",
        PlayedFilter::Unplayed => "unplayed",
        PlayedFilter::Played => "played",
    }
}

fn played_filter_from_key(k: &str) -> PlayedFilter {
    match k {
        "unplayed" => PlayedFilter::Unplayed,
        "played" => PlayedFilter::Played,
        _ => PlayedFilter::All,
    }
}

fn engine_filter_to_key(f: EngineFilter) -> &'static str {
    match f {
        EngineFilter::All => "all",
        EngineFilter::Unity => "unity",
        EngineFilter::UnrealGodot => "unreal_godot",
        EngineFilter::RmmvMz => "rmmv_mz",
        EngineFilter::Rgss => "rgss",
        EngineFilter::Tyrano => "tyrano",
        EngineFilter::FlashEs3 => "flash_es3",
        EngineFilter::Win32Wolf => "win32_wolf",
    }
}

fn engine_filter_from_key(k: &str) -> EngineFilter {
    match k {
        "unity" => EngineFilter::Unity,
        "unreal_godot" => EngineFilter::UnrealGodot,
        "rmmv_mz" => EngineFilter::RmmvMz,
        "rgss" => EngineFilter::Rgss,
        "tyrano" => EngineFilter::Tyrano,
        "flash_es3" => EngineFilter::FlashEs3,
        "win32_wolf" => EngineFilter::Win32Wolf,
        _ => EngineFilter::All,
    }
}

impl CheatGuiApp {
    pub(super) fn has_active_filters(&self) -> bool {
        !self.search_query.trim().is_empty()
            || self.install_filter != InstallFilter::All
            || self.engine_filter != EngineFilter::All
            || self.source_filter != SourceFilter::All
            || self.collection_filter != CollectionFilter::All
            || self.rating_filter != RatingFilter::All
            || self.played_filter != PlayedFilter::All
            || self.selected_library_filter.is_some()
            || !self.selected_tags.is_empty()
    }

    pub(super) fn active_advanced_filter_count(&self) -> usize {
        usize::from(self.rating_filter != RatingFilter::All)
            + usize::from(self.engine_filter != EngineFilter::All)
            + usize::from(self.selected_library_filter.is_some())
            + usize::from(self.install_filter != InstallFilter::All)
    }

    pub(super) fn clear_all_filters(&mut self) {
        self.search_query.clear();
        self.install_filter = InstallFilter::All;
        self.engine_filter = EngineFilter::All;
        self.source_filter = SourceFilter::All;
        self.collection_filter = CollectionFilter::All;
        self.rating_filter = RatingFilter::All;
        self.played_filter = PlayedFilter::All;
        self.selected_library_filter = None;
        self.selected_tags.clear();
    }

    pub(super) fn current_filter_preset(&self, name: String) -> SavedFilterPreset {
        SavedFilterPreset {
            name,
            install_filter: install_filter_to_key(self.install_filter).to_string(),
            source_filter: source_filter_to_key(self.source_filter).to_string(),
            collection_filter: collection_filter_to_key(&self.collection_filter),
            rating_filter: rating_filter_to_key(self.rating_filter).to_string(),
            played_filter: played_filter_to_key(self.played_filter).to_string(),
            engine_filter: engine_filter_to_key(self.engine_filter).to_string(),
            tags: self.selected_tags.iter().cloned().collect(),
            search_query: self.search_query.clone(),
        }
    }

    pub(super) fn apply_filter_preset(&mut self, preset: &SavedFilterPreset) {
        self.install_filter = install_filter_from_key(&preset.install_filter);
        self.source_filter = source_filter_from_key(&preset.source_filter);
        self.collection_filter = collection_filter_from_key(&preset.collection_filter);
        self.rating_filter = rating_filter_from_key(&preset.rating_filter);
        self.played_filter = played_filter_from_key(&preset.played_filter);
        self.engine_filter = engine_filter_from_key(&preset.engine_filter);
        self.selected_tags = preset.tags.iter().cloned().collect();
        self.search_query = preset.search_query.clone();
        self.status_toast = format!("已套用智慧收藏：{}", preset.name);
    }

    pub(super) fn open_health_check_modal(&mut self) {
        self.health_issues = run_health_check(&self.unified_games, &self.metadata);
        self.health_selected.clear();
        self.health_modal_open = true;
    }

    pub(super) fn open_import_preview_modal(&mut self) {
        self.import_preview_state = Some(CatalogImportModalState {
            csv_path: None,
            preview: None,
            report: None,
            status_msg: String::new(),
        });
    }

    pub(super) fn handle_library_shortcuts(&mut self, ctx: &egui::Context, any_modal_open: bool) {
        let (ctrl_f, ctrl_z, esc, arrow_up, arrow_down, enter) = ctx.input(|i| {
            let ctrl = i.modifiers.ctrl || i.modifiers.mac_cmd;
            (
                ctrl && i.key_pressed(egui::Key::F),
                ctrl && !i.modifiers.shift && i.key_pressed(egui::Key::Z),
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::Enter),
            )
        });

        if any_modal_open {
            if esc {
                self.cover_modal = None;
                self.meta_modal = None;
                self.tag_modal = None;
                self.actor_modal = None;
                self.lucky_modal = None;
                self.library_modal_open = false;
                self.store_picker_modal = None;
                self.pending_dirty_action = None;
                self.sync_detail_open = false;
                self.health_modal_open = false;
                self.import_preview_state = None;
                self.metadata_backup_modal_open = false;
                self.metadata_backups_cache = None;
                self.batch_edit_modal_open = false;
            }
            return;
        }

        if ctrl_f {
            self.search_focus_requested = true;
        }

        if esc {
            if !self.search_query.is_empty() {
                self.search_query.clear();
                return;
            }
            if !self.selected_keys.is_empty() {
                self.selected_keys.clear();
                self.last_clicked_idx = None;
                return;
            }
        }

        let typing = ctx.wants_keyboard_input();
        if typing {
            return;
        }

        if ctrl_z && self.undo_stack.can_undo() {
            self.undo_last_metadata();
            return;
        }

        if (arrow_up || arrow_down) && !self.cached_filtered_indices.is_empty() {
            let len = self.cached_filtered_indices.len();
            let cur_pos = self.selected_meta_key.as_deref().and_then(|k| {
                self.cached_filtered_indices
                    .iter()
                    .position(|&idx| self.unified_games[idx].meta_key == k)
            });
            let next_pos = match cur_pos {
                Some(p) if arrow_down => (p + 1).min(len - 1),
                Some(p) => p.saturating_sub(1),
                None => 0,
            };
            let next_key = self.unified_games[self.cached_filtered_indices[next_pos]]
                .meta_key
                .clone();
            self.selected_keys.clear();
            self.last_clicked_idx = Some(next_pos);
            self.switch_to_game(&next_key, false);
            return;
        }

        if enter {
            if let Some(sel_key) = self.selected_meta_key.clone() {
                if let Some(entry) = self.find_unified_entry(&sel_key) {
                    if entry.install_status == InstallStatus::Installed {
                        self.launch_game_at(&sel_key);
                    } else {
                        self.bind_install_folder_for_entry(&sel_key);
                    }
                }
            }
        }
    }

    fn render_header_action_buttons(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        left_to_right: bool,
    ) {
        let btn_h = if left_to_right { 26.0 } else { 28.0 };
        let order: &[u8] = if left_to_right {
            &[6, 5, 4, 3, 2, 1, 0]
        } else {
            &[0, 1, 2, 3, 4, 5, 6]
        };
        for &slot in order {
            match slot {
                0 => {
                    let rescan_label = if self.is_scanning {
                        "掃描中..."
                    } else if self.selected_library_filter.is_some() {
                        "重掃此庫"
                    } else {
                        "重掃"
                    };
                    if ui
                        .add_enabled(
                            !self.is_scanning,
                            egui::Button::new(rescan_label).min_size(Vec2::new(0.0, btn_h)),
                        )
                        .on_hover_text("重新掃描遊戲庫資料夾並匯入整理清單")
                        .clicked()
                    {
                        let target = self.selected_library_filter.clone();
                        self.start_async_rescan(ctx, target);
                    }
                }
                1 => {
                    // Sync Status Pill (#12)
                    let (sync_pill_txt, sync_pill_col, sync_warn_cnt) =
                        if let Some(ref st) = self.sync_status {
                            let warn_cnt = st.warnings.len();
                            let base = format!(
                                "{} · {} 款",
                                format_sync_hm(st.last_export_ts),
                                st.exported_count
                            );
                            if warn_cnt > 0 {
                                (
                                    format!("{base} · {warn_cnt} 警示"),
                                    Color32::from_rgb(251, 191, 36),
                                    warn_cnt,
                                )
                            } else {
                                (base, TEXT_MUTED, 0)
                            }
                        } else {
                            ("尚未同步".to_string(), TEXT_MUTED, 0)
                        };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(sync_pill_txt).size(11.0).color(sync_pill_col),
                            )
                            .fill(BG_CARD)
                            .stroke(Stroke::new(
                                1.0,
                                if sync_warn_cnt > 0 {
                                    Color32::from_rgb(180, 120, 24)
                                } else {
                                    BORDER_SUBTLE
                                },
                            ))
                            .rounding(Rounding::same(5.0))
                            .min_size(Vec2::new(0.0, (btn_h - 2.0).max(24.0))),
                        )
                        .on_hover_text("檢視同步狀態與警示明細")
                        .clicked()
                    {
                        self.sync_detail_open = true;
                    }
                }
                2 => {
                    if ui
                        .add(egui::Button::new("同步雲端").min_size(Vec2::new(0.0, btn_h)))
                        .on_hover_text("匯出本地已購買清單至 sync/ 並更新狀態")
                        .clicked()
                    {
                        let tx = self.bg_tx.clone();
                        let repaint_ctx = ctx.clone();
                        let meta_snapshot = self.metadata.clone();
                        let loaded_ok = !self.metadata_load_blocked;
                        if self.metadata_load_blocked {
                            self.status_toast =
                                "啟動時讀取 game_metadata.json 失敗，已鎖定雲端匯出".to_string();
                        } else {
                            self.status_toast = "正在背景同步雲端清單...".to_string();
                        }
                        thread::spawn(move || {
                            let result = export_owned_catalog_safe(&meta_snapshot, loaded_ok)
                                .map_err(|e| e.to_string());
                            let _ = tx.send(BgEvent::CloudExportFinished {
                                result,
                                open_folder: loaded_ok,
                            });
                            repaint_ctx.request_repaint();
                        });
                    }
                }
                3 => {
                    if ui
                        .add(egui::Button::new("資料庫").min_size(Vec2::new(0.0, btn_h)))
                        .on_hover_text("管理多個遊戲資料庫根目錄")
                        .clicked()
                    {
                        self.library_modal_open = true;
                    }
                }
                4 => {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("+ 加入").color(Color32::WHITE))
                                .fill(ACCENT_BLUE)
                                .stroke(Stroke::NONE)
                                .min_size(Vec2::new(0.0, btn_h)),
                        )
                        .on_hover_text("手動加入單一獨立遊戲資料夾")
                        .clicked()
                    {
                        if let Some(dir) = rfd::FileDialog::new()
                            .set_title("選擇要加入的單獨遊戲資料夾")
                            .pick_folder()
                        {
                            let added = add_extra_game_folder(&dir);
                            self.start_async_rescan(ctx, None);
                            if added {
                                self.status_toast =
                                    format!("已加入單獨遊戲資料夾: {}", dir.display());
                            } else {
                                self.status_toast =
                                    format!("此資料夾已在清單中: {}", dir.display());
                            }
                        }
                    }
                }
                5 => {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("隨機抽選").color(TEXT_MAIN))
                                .min_size(Vec2::new(0.0, btn_h)),
                        )
                        .on_hover_text("從「已安裝」且未標記「已遊玩」的遊戲中隨機抽選")
                        .clicked()
                    {
                        self.roll_lucky_game(None);
                    }
                }
                _ => {
                    let (view_lbl, next_mode) = match self.view_mode {
                        LibraryViewMode::SteamDualPane => ("封面牆", LibraryViewMode::CoverGallery),
                        LibraryViewMode::CoverGallery => ("雙欄", LibraryViewMode::SteamDualPane),
                    };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(view_lbl).color(TEXT_MAIN))
                                .min_size(Vec2::new(0.0, btn_h)),
                        )
                        .on_hover_text("切換雙欄工作區 / 16:10 封面牆")
                        .clicked()
                    {
                        self.view_mode = next_mode;
                    }
                }
            }
        }
    }

    pub(super) fn render_library_header(&mut self, ctx: &egui::Context) {
        self.ensure_gallery_cache();
        let shown_cnt = self.cached_filtered_indices.len();
        let (total_cnt, _inst_cnt, _uninst_cnt) = self.cached_counts;
        let filters_active = self.has_active_filters();
        let adv_active_cnt = self.active_advanced_filter_count();

        egui::TopBottomPanel::top("library_header")
            .frame(
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0, Color32::from_rgb(35, 45, 59)))
                    .inner_margin(Margin::symmetric(14.0, 9.0)),
            )
            .show(ctx, |ui| {
                // Non-destructive Metadata Load Failure Banner
                if self.metadata_load_blocked {
                    Frame::none()
                        .fill(Color32::from_rgb(127, 29, 29))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(248, 113, 113)))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(Margin::symmetric(10.0, 6.0))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(
                                        "警告：啟動時讀取 game_metadata.json 失敗，已鎖定自動寫入與匯出（原檔已備份為 .corrupt.bak）。",
                                    )
                                    .size(12.0)
                                    .strong()
                                    .color(Color32::WHITE),
                                );
                                if let Some(ref err_txt) = self.metadata_load_error {
                                    ui.label(
                                        RichText::new(err_txt)
                                            .size(11.5)
                                            .color(Color32::from_rgb(254, 202, 202)),
                                    );
                                }
                            });
                        });
                    ui.add_space(6.0);
                }

                // Row 1: Title + Responsive Search + View Mode Toggle + Primary Actions
                let header_w = ui.available_width();
                let compact_header = header_w < 960.0;
                if compact_header {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().interact_size.y = 28.0;
                        ui.label(
                            RichText::new("遊戲庫與修改器")
                                .size(18.0)
                                .strong()
                                .color(STEAM_BLUE),
                        );
                        ui.add_space(6.0);
                        let count_txt = if shown_cnt == total_cnt {
                            format!("{total_cnt} 款")
                        } else {
                            format!("{shown_cnt} / {total_cnt} 款")
                        };
                        let search_w = (ui.available_width() - 108.0).clamp(160.0, 420.0);
                        let search_resp = ui.add_sized(
                            [search_w, 28.0],
                            egui::TextEdit::singleline(&mut self.search_query)
                                .hint_text("搜尋名稱、RJ/RA/Steam、#標籤...")
                                .vertical_align(Align::Center),
                        );
                        if self.search_focus_requested {
                            search_resp.request_focus();
                            self.search_focus_requested = false;
                        }
                        if !self.search_query.is_empty()
                            && ui
                                .add(egui::Button::new("×").min_size(Vec2::new(26.0, 28.0)))
                                .on_hover_text("清除搜尋關鍵字 (Esc)")
                                .clicked()
                        {
                            self.search_query.clear();
                        }
                        ui.label(RichText::new(count_txt).size(12.0).color(if filters_active {
                            STEAM_BLUE
                        } else {
                            TEXT_MUTED
                        }));
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().interact_size.y = 26.0;
                        self.render_header_action_buttons(ui, ctx, true);
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().interact_size.y = 28.0;
                        ui.label(
                            RichText::new("遊戲庫與修改器")
                                .size(18.0)
                                .strong()
                                .color(STEAM_BLUE),
                        );
                        ui.add_space(6.0);
                        let search_w = (ui.available_width() - 720.0).clamp(140.0, 290.0);
                        let search_resp = ui.add_sized(
                            [search_w, 28.0],
                            egui::TextEdit::singleline(&mut self.search_query)
                                .hint_text("搜尋名稱、RJ/RA/Steam、#標籤...")
                                .vertical_align(Align::Center),
                        );
                        if self.search_focus_requested {
                            search_resp.request_focus();
                            self.search_focus_requested = false;
                        }
                        if !self.search_query.is_empty()
                            && ui
                                .add(egui::Button::new("×").min_size(Vec2::new(26.0, 28.0)))
                                .on_hover_text("清除搜尋關鍵字 (Esc)")
                                .clicked()
                        {
                            self.search_query.clear();
                        }
                        let count_txt = if shown_cnt == total_cnt {
                            format!("{total_cnt} 款")
                        } else {
                            format!("{shown_cnt} / {total_cnt} 款")
                        };
                        ui.label(RichText::new(count_txt).size(12.0).color(if filters_active {
                            STEAM_BLUE
                        } else {
                            TEXT_MUTED
                        }));

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            self.render_header_action_buttons(ui, ctx, false);
                        });
                    });
                }

                // Row 2 (#2): ONLY 3 common filters + toggles for Advanced & Tags + Undo/Reset
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().interact_size.y = 26.0;

                    // Source ComboBox
                    egui::ComboBox::from_id_salt("filter_source_cb")
                        .selected_text(self.source_filter.label())
                        .width(92.0)
                        .show_ui(ui, |ui| {
                            for sf in [
                                SourceFilter::All,
                                SourceFilter::DLsite,
                                SourceFilter::Steam,
                                SourceFilter::P072,
                                SourceFilter::Other,
                            ] {
                                ui.selectable_value(&mut self.source_filter, sf, sf.label());
                            }
                        });

                    // Collection ComboBox
                    let collections_snap = self.cached_all_collections.clone();
                    egui::ComboBox::from_id_salt("filter_collection_cb")
                        .selected_text(self.collection_filter.label())
                        .width(102.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.collection_filter,
                                CollectionFilter::All,
                                "全部收藏",
                            );
                            ui.selectable_value(
                                &mut self.collection_filter,
                                CollectionFilter::Uncategorized,
                                "未分類",
                            );
                            for (cname, cnt) in collections_snap {
                                ui.selectable_value(
                                    &mut self.collection_filter,
                                    CollectionFilter::Named(cname.clone()),
                                    format!("{cname} ({cnt})"),
                                );
                            }
                        });

                    // Progress ComboBox
                    egui::ComboBox::from_id_salt("filter_played_cb")
                        .selected_text(self.played_filter.label())
                        .width(88.0)
                        .show_ui(ui, |ui| {
                            for pf in [
                                PlayedFilter::All,
                                PlayedFilter::Unplayed,
                                PlayedFilter::Played,
                            ] {
                                ui.selectable_value(&mut self.played_filter, pf, pf.label());
                            }
                        });

                    ui.separator();

                    // Advanced Filters & Tools toggle
                    let adv_lbl = if adv_active_cnt > 0 {
                        format!("進階篩選 ({adv_active_cnt})")
                    } else {
                        "進階篩選".to_string()
                    };
                    let adv_fill = if self.advanced_filters_open || adv_active_cnt > 0 {
                        ACCENT_BLUE
                    } else {
                        BTN_SEC_BG
                    };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(adv_lbl).size(12.0).color(
                                if self.advanced_filters_open || adv_active_cnt > 0 {
                                    Color32::WHITE
                                } else {
                                    TEXT_MAIN
                                },
                            ))
                            .fill(adv_fill)
                            .min_size(Vec2::new(0.0, 26.0)),
                        )
                        .on_hover_text("展開評分、引擎、資料庫、排序、智慧收藏、補抓缺漏與工具")
                        .clicked()
                    {
                        self.advanced_filters_open = !self.advanced_filters_open;
                    }

                    // Tag Bar toggle
                    let tag_cnt = self.selected_tags.len();
                    let tag_lbl = if tag_cnt > 0 {
                        format!("標籤 ({tag_cnt})")
                    } else {
                        "標籤".to_string()
                    };
                    let tag_active = self.tag_bar_open || tag_cnt > 0;
                    if ui
                        .add(
                            egui::Button::new(RichText::new(tag_lbl).size(12.0).color(
                                if tag_active {
                                    Color32::WHITE
                                } else {
                                    TEXT_MAIN
                                },
                            ))
                            .fill(if tag_active { ACCENT_BLUE } else { BTN_SEC_BG })
                            .min_size(Vec2::new(0.0, 26.0)),
                        )
                        .on_hover_text("展開或收合標籤篩選列")
                        .clicked()
                    {
                        self.tag_bar_open = !self.tag_bar_open;
                    }

                    // Undo button (#10)
                    let undo_tip = self
                        .undo_stack
                        .peek_label()
                        .map(|l| format!("復原 (Ctrl+Z)：{l}"))
                        .unwrap_or_else(|| "復原上一次編輯 (Ctrl+Z)".to_string());
                    if ui
                        .add_enabled(
                            self.undo_stack.can_undo(),
                            egui::Button::new(RichText::new("復原").size(12.0))
                                .min_size(Vec2::new(0.0, 26.0)),
                        )
                        .on_hover_text(undo_tip)
                        .clicked()
                    {
                        self.undo_last_metadata();
                    }

                    if let Some(ref bf) = self.batch_backfill {
                        ui.separator();
                        ui.spinner();
                        let bf_label = if bf.mode == BatchMode::DatesOnly {
                            format!("補抓上市日 ({}/{})", bf.done, bf.total)
                        } else {
                            format!("補抓資料 ({}/{})", bf.done, bf.total)
                        };
                        ui.label(RichText::new(bf_label).size(12.0).color(STEAM_BLUE));
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("停止").size(12.0).color(Color32::WHITE),
                                )
                                .fill(BTN_DANGER_RED)
                                .stroke(Stroke::NONE)
                                .min_size(Vec2::new(0.0, 26.0)),
                            )
                            .clicked()
                        {
                            bf.cancel.store(true, Ordering::Relaxed);
                        }
                    }

                    if filters_active
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("重設篩選").size(12.0).color(TEXT_MUTED),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .min_size(Vec2::new(0.0, 26.0)),
                            )
                            .on_hover_text("清除搜尋與全部篩選條件")
                            .clicked()
                    {
                        self.clear_all_filters();
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui_help_hint(
                            ui,
                            "快捷鍵：Ctrl+F 搜尋｜上下鍵切換遊戲｜Enter 啟動或綁定｜Ctrl+Z 復原｜Esc 清除",
                        );
                    });
                });

                // Collapsible Advanced Filters, Tools & Smart Collections (#2, #8, #9, #10, #13)
                if self.advanced_filters_open {
                    ui.add_space(6.0);
                    Frame::none()
                        .fill(Color32::from_rgb(17, 23, 32))
                        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(Margin::symmetric(10.0, 8.0))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().interact_size.y = 24.0;

                                // Rating ComboBox
                                egui::ComboBox::from_id_salt("filter_rating_cb")
                                    .selected_text(self.rating_filter.label())
                                    .width(92.0)
                                    .show_ui(ui, |ui| {
                                        for rf in [
                                            RatingFilter::All,
                                            RatingFilter::RatedOnly,
                                            RatingFilter::AtLeast(4),
                                            RatingFilter::AtLeast(5),
                                        ] {
                                            ui.selectable_value(
                                                &mut self.rating_filter,
                                                rf,
                                                rf.label(),
                                            );
                                        }
                                    });

                                // Engine ComboBox
                                egui::ComboBox::from_id_salt("filter_engine_cb")
                                    .selected_text(self.engine_filter.label())
                                    .width(106.0)
                                    .show_ui(ui, |ui| {
                                        for f in [
                                            EngineFilter::All,
                                            EngineFilter::Unity,
                                            EngineFilter::UnrealGodot,
                                            EngineFilter::RmmvMz,
                                            EngineFilter::Rgss,
                                            EngineFilter::Tyrano,
                                            EngineFilter::FlashEs3,
                                            EngineFilter::Win32Wolf,
                                        ] {
                                            ui.selectable_value(
                                                &mut self.engine_filter,
                                                f,
                                                f.label(),
                                            );
                                        }
                                    });

                                // Library ComboBox (only when >= 2 databases exist)
                                if self.library_roots.len() > 1 {
                                    let cur_lib_lbl = self
                                        .selected_library_filter
                                        .as_ref()
                                        .map(|p| library_display_name(p))
                                        .unwrap_or_else(|| "全部資料庫".to_string());
                                    let roots_clone = self.library_roots.clone();
                                    egui::ComboBox::from_id_salt("filter_library_cb")
                                        .selected_text(cur_lib_lbl)
                                        .width(114.0)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.selected_library_filter,
                                                None,
                                                "全部資料庫",
                                            );
                                            for root in roots_clone {
                                                let lbl = library_display_name(&root);
                                                ui.selectable_value(
                                                    &mut self.selected_library_filter,
                                                    Some(root),
                                                    lbl,
                                                );
                                            }
                                        });
                                }

                                ui.separator();

                                // Sort ComboBox + Direction Toggle
                                let prev_sort = self.sort_by;
                                egui::ComboBox::from_id_salt("sort_by_cb")
                                    .selected_text(self.sort_by.label())
                                    .width(106.0)
                                    .show_ui(ui, |ui| {
                                        for sb in [
                                            GameSortBy::Name,
                                            GameSortBy::InstallStatus,
                                            GameSortBy::ReleaseDate,
                                            GameSortBy::Rating,
                                            GameSortBy::LastPlayed,
                                            GameSortBy::DateAdded,
                                        ] {
                                            ui.selectable_value(&mut self.sort_by, sb, sb.label());
                                        }
                                    });
                                if self.sort_by != prev_sort {
                                    self.sort_asc = self.sort_by.default_asc();
                                    save_sort_pref(self.sort_by.as_key(), self.sort_asc);
                                }

                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(self.sort_by.dir_label(self.sort_asc))
                                                .size(11.5)
                                                .color(TEXT_MAIN),
                                        )
                                        .min_size(Vec2::new(0.0, 24.0)),
                                    )
                                    .on_hover_text("切換升冪 / 降冪排列方向")
                                    .clicked()
                                {
                                    self.sort_asc = !self.sort_asc;
                                    save_sort_pref(self.sort_by.as_key(), self.sort_asc);
                                }

                                ui.separator();

                                // Backfill & Management Tools
                                if self.batch_backfill.is_none() {
                                    if self.sort_by == GameSortBy::ReleaseDate
                                        && self.cached_missing_release_cnt > 0
                                        && ui
                                            .add_enabled(
                                                !self.is_full_fetching,
                                                egui::Button::new(
                                                    RichText::new(format!(
                                                        "補抓上市日 ({})",
                                                        self.cached_missing_release_cnt
                                                    ))
                                                    .size(11.5),
                                                )
                                                .min_size(Vec2::new(0.0, 24.0)),
                                            )
                                            .clicked()
                                    {
                                        self.start_batch_backfill(ctx, BatchMode::DatesOnly);
                                    }
                                    if ui
                                        .add_enabled(
                                            !self.is_full_fetching,
                                            egui::Button::new(
                                                RichText::new("補抓缺漏").size(11.5),
                                            )
                                            .min_size(Vec2::new(0.0, 24.0)),
                                        )
                                        .on_hover_text(
                                            "背景補齊缺漏的標題、標籤、上市日與封面（不覆寫既有欄位）",
                                        )
                                        .clicked()
                                    {
                                        self.start_batch_backfill(ctx, BatchMode::Full);
                                    }
                                }
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new("健康檢查").size(11.5))
                                            .min_size(Vec2::new(0.0, 24.0)),
                                    )
                                    .on_hover_text("檢查失效路徑、缺少執行檔、重複編號、缺封面與缺標籤")
                                    .clicked()
                                {
                                    self.open_health_check_modal();
                                }
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new("匯入清單").size(11.5))
                                            .min_size(Vec2::new(0.0, 24.0)),
                                    )
                                    .on_hover_text("預覽並匯入 CSV 整理清單")
                                    .clicked()
                                {
                                    self.open_import_preview_modal();
                                }
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new("備份紀錄").size(11.5))
                                            .min_size(Vec2::new(0.0, 24.0)),
                                    )
                                    .on_hover_text("檢視並還原 game_metadata.json 歷史快照")
                                    .clicked()
                                {
                                    self.metadata_backup_modal_open = true;
                                }
                            });

                            // Smart Collections / Saved Filter Presets (#13)
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().interact_size.y = 22.0;
                                ui.label(RichText::new("智慧收藏").size(11.5).color(TEXT_MUTED));
                                ui.add_sized(
                                    [128.0, 22.0],
                                    egui::TextEdit::singleline(&mut self.preset_name_input)
                                        .hint_text("輸入篩選名稱..."),
                                );
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("儲存目前篩選").size(11.0),
                                        )
                                        .min_size(Vec2::new(0.0, 22.0)),
                                    )
                                    .clicked()
                                {
                                    let name = self.preset_name_input.trim().to_string();
                                    if name.is_empty() {
                                        self.status_toast = "請先輸入智慧收藏名稱".to_string();
                                    } else {
                                        let preset = self.current_filter_preset(name.clone());
                                        if let Some(existing) = self
                                            .saved_presets
                                            .iter_mut()
                                            .find(|p| p.name.eq_ignore_ascii_case(&name))
                                        {
                                            *existing = preset;
                                        } else {
                                            self.saved_presets.push(preset);
                                        }
                                        save_filter_presets(&self.saved_presets);
                                        self.preset_name_input.clear();
                                        self.status_toast = format!("已儲存智慧收藏：{name}");
                                    }
                                }

                                let presets_snap = self.saved_presets.clone();
                                let mut apply_idx: Option<usize> = None;
                                let mut remove_idx: Option<usize> = None;
                                for (i, preset) in presets_snap.iter().enumerate() {
                                    ui.push_id(("preset", i, &preset.name), |ui| {
                                        let chip_resp = ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(&preset.name)
                                                        .size(11.0)
                                                        .color(STEAM_BLUE),
                                                )
                                                .fill(BG_CARD)
                                                .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                                                .rounding(Rounding::same(5.0))
                                                .min_size(Vec2::new(0.0, 22.0)),
                                            )
                                            .on_hover_text("左鍵：套用篩選\n右鍵：刪除此智慧收藏");
                                        if chip_resp.clicked() {
                                            apply_idx = Some(i);
                                        } else if chip_resp.secondary_clicked() {
                                            remove_idx = Some(i);
                                        }
                                    });
                                }
                                if let Some(i) = apply_idx {
                                    if let Some(p) = presets_snap.get(i) {
                                        self.apply_filter_preset(p);
                                    }
                                }
                                if let Some(i) = remove_idx {
                                    if i < self.saved_presets.len() {
                                        let removed = self.saved_presets.remove(i);
                                        save_filter_presets(&self.saved_presets);
                                        self.status_toast =
                                            format!("已刪除智慧收藏：{}", removed.name);
                                    }
                                }
                            });
                        });
                }

                // Row 3 (#2): Tag filter bar collapsed by default unless tag_bar_open OR tags selected
                if self.tag_bar_open {
                    let visible_tags: Vec<(&str, usize)> = self
                        .cached_all_tags
                        .iter()
                        .filter(|(t, _)| !t.eq_ignore_ascii_case(PLAYED_TAG))
                        .map(|(t, c)| (t.as_str(), *c))
                        .collect();
                    if !visible_tags.is_empty() {
                        ui.add_space(5.0);
                        let selected_tags = &mut self.selected_tags;
                        let tag_bar_open = &mut self.tag_bar_open;
                        ScrollArea::vertical()
                            .id_salt("expanded_tags_scroll")
                            .max_height(88.0)
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new("標籤").size(11.5).color(TEXT_MUTED));
                                    let all_active = selected_tags.is_empty();
                                    if ui
                                        .add(
                                            egui::Button::new(RichText::new("全部").size(11.5).color(
                                                if all_active {
                                                    Color32::WHITE
                                                } else {
                                                    TEXT_MUTED
                                                },
                                            ))
                                            .fill(if all_active {
                                                ACCENT_BLUE
                                            } else {
                                                BTN_SEC_BG
                                            })
                                            .rounding(Rounding::same(5.0)),
                                        )
                                        .clicked()
                                    {
                                        selected_tags.clear();
                                    }
                                    for &(tag, count) in &visible_tags {
                                        let active = selected_tags.contains(tag);
                                        let fill_col = if active {
                                            ACCENT_BLUE
                                        } else {
                                            Color32::from_rgb(30, 41, 54)
                                        };
                                        let txt_col = if active {
                                            Color32::WHITE
                                        } else {
                                            Color32::from_rgb(192, 212, 232)
                                        };
                                        let resp = ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(format!("#{tag} ({count})"))
                                                        .size(11.5)
                                                        .color(txt_col),
                                                )
                                                .fill(fill_col)
                                                .stroke(if active {
                                                    Stroke::NONE
                                                } else {
                                                    Stroke::new(1.0_f32, BTN_SEC_BORDER)
                                                })
                                                .rounding(Rounding::same(5.0)),
                                            )
                                            .on_hover_text(
                                                "左鍵：複選／取消篩選\n右鍵：切換為單一標籤",
                                            );
                                        if resp.secondary_clicked() {
                                            selected_tags.clear();
                                            selected_tags.insert(tag.to_string());
                                        } else if resp.clicked() {
                                            if active {
                                                selected_tags.remove(tag);
                                            } else {
                                                selected_tags.insert(tag.to_string());
                                            }
                                        }
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("收合").size(11.5).color(STEAM_BLUE),
                                            )
                                            .fill(BG_CARD)
                                            .rounding(Rounding::same(5.0)),
                                        )
                                        .clicked()
                                    {
                                        *tag_bar_open = false;
                                    }
                                });
                            });
                    }
                } else if !self.selected_tags.is_empty() {
                    ui.add_space(5.0);
                    let mut remove_tag: Option<String> = None;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("已選標籤").size(11.5).color(TEXT_MUTED));
                        for tag in &self.selected_tags {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!("#{tag} ×"))
                                            .size(11.0)
                                            .color(Color32::WHITE),
                                    )
                                    .fill(ACCENT_BLUE)
                                    .stroke(Stroke::NONE)
                                    .rounding(Rounding::same(5.0)),
                                )
                                .on_hover_text("點擊移除此標籤篩選")
                                .clicked()
                            {
                                remove_tag = Some(tag.clone());
                            }
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("展開更多標籤").size(11.0).color(STEAM_BLUE),
                                )
                                .fill(BG_CARD)
                                .rounding(Rounding::same(5.0)),
                            )
                            .clicked()
                        {
                            self.tag_bar_open = true;
                        }
                    });
                    if let Some(t) = remove_tag {
                        self.selected_tags.remove(&t);
                    }
                }
            });
    }

    fn render_onboarding_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.16).max(24.0));
            Frame::none()
                .fill(BG_PANEL)
                .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                .rounding(Rounding::same(10.0))
                .inner_margin(Margin::same(24.0))
                .show(ui, |ui| {
                    ui.set_max_width(520.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("歡迎使用遊戲庫與修改器")
                                .size(20.0)
                                .strong()
                                .color(STEAM_BLUE),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("依照以下三個步驟快速建立本地遊戲庫")
                                .size(13.0)
                                .color(TEXT_MUTED),
                        );
                    });
                    ui.add_space(16.0);

                    // Step 1
                    Frame::none()
                        .fill(BG_CARD)
                        .rounding(Rounding::same(8.0))
                        .inner_margin(Margin::same(12.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new("1. 加入遊戲資料夾")
                                            .size(14.0)
                                            .strong()
                                            .color(TEXT_MAIN),
                                    );
                                    ui.label(
                                        RichText::new("選擇存放遊戲的根目錄以自動掃描安裝項目")
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("選擇資料夾").color(Color32::WHITE),
                                            )
                                            .fill(ACCENT_BLUE)
                                            .stroke(Stroke::NONE)
                                            .min_size(Vec2::new(108.0, 30.0)),
                                        )
                                        .clicked()
                                    {
                                        if let Some(dir) = rfd::FileDialog::new()
                                            .set_title("選擇遊戲資料庫根目錄")
                                            .pick_folder()
                                        {
                                            add_library_root(&dir);
                                            self.library_roots = load_library_roots();
                                            self.start_async_rescan(ctx, Some(dir));
                                        }
                                    }
                                });
                            });
                        });
                    ui.add_space(8.0);

                    // Step 2
                    Frame::none()
                        .fill(BG_CARD)
                        .rounding(Rounding::same(8.0))
                        .inner_margin(Margin::same(12.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new("2. 匯入整理清單")
                                            .size(14.0)
                                            .strong()
                                            .color(TEXT_MAIN),
                                    );
                                    ui.label(
                                        RichText::new("從既有 CSV 清單預覽並匯入已購買作品")
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new("匯入清單")
                                                .min_size(Vec2::new(108.0, 30.0)),
                                        )
                                        .clicked()
                                    {
                                        self.open_import_preview_modal();
                                    }
                                });
                            });
                        });
                    ui.add_space(8.0);

                    // Step 3
                    Frame::none()
                        .fill(BG_CARD)
                        .rounding(Rounding::same(8.0))
                        .inner_margin(Margin::same(12.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new("3. 補抓本地標籤")
                                            .size(14.0)
                                            .strong()
                                            .color(TEXT_MAIN),
                                    );
                                    ui.label(
                                        RichText::new("批次補齊缺漏的標題、標籤、上市日與封面")
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add_enabled(
                                            !self.unified_games.is_empty(),
                                            egui::Button::new("開始補抓")
                                                .min_size(Vec2::new(108.0, 30.0)),
                                        )
                                        .on_hover_text("完成步驟 1 或 2 後即可執行")
                                        .clicked()
                                    {
                                        self.start_batch_backfill(ctx, BatchMode::Full);
                                    }
                                });
                            });
                        });
                });
        });
    }

    pub(super) fn render_context_menu_for_entry(
        ui: &mut egui::Ui,
        entry: &UnifiedGameEntry,
        can_unbind: bool,
        pending_action: &mut Option<SidebarAction>,
    ) {
        let caps = capabilities_for(entry);
        let key = entry.meta_key.clone();
        let is_played = Self::entry_has_played_tag(entry);

        if caps.is_installed {
            if ui.button("開啟修改器").clicked() {
                *pending_action = Some(SidebarAction::OpenCheat(key.clone()));
                ui.close_menu();
            }
            if ui.button("啟動遊戲").clicked() {
                *pending_action = Some(SidebarAction::Launch(key.clone()));
                ui.close_menu();
            }
            if ui.button("開啟遊戲資料夾").clicked() {
                *pending_action = Some(SidebarAction::OpenFolder(key.clone()));
                ui.close_menu();
            }
            if caps.can_open_store_link {
                if ui.button("開啟商店頁面").clicked() {
                    *pending_action = Some(SidebarAction::OpenStore(key.clone()));
                    ui.close_menu();
                }
            } else {
                ui.add_enabled(false, egui::Button::new("開啟商店頁面 (無編號)"));
            }
            if ui.button("指定啟動檔 (.exe)...").clicked() {
                *pending_action = Some(SidebarAction::PickExe(key.clone()));
                ui.close_menu();
            }
            if can_unbind && ui.button("解除本地綁定").clicked() {
                *pending_action = Some(SidebarAction::UnbindInstall(key.clone()));
                ui.close_menu();
            }
        } else {
            if ui.button("檢視資料庫資訊").clicked() {
                *pending_action = Some(SidebarAction::SwitchGame(key.clone()));
                ui.close_menu();
            }
            if ui.button("綁定本地資料夾...").clicked() {
                *pending_action = Some(SidebarAction::BindInstall(key.clone()));
                ui.close_menu();
            }
            if caps.can_open_store_link {
                if ui.button("開啟商店頁面").clicked() {
                    *pending_action = Some(SidebarAction::OpenStore(key.clone()));
                    ui.close_menu();
                }
            } else {
                ui.add_enabled(false, egui::Button::new("開啟商店頁面 (無編號)"));
            }
        }

        ui.separator();
        if ui.button("取得標籤 (本地)").clicked() {
            *pending_action = Some(SidebarAction::AcquireLocalTags(key.clone()));
            ui.close_menu();
        }
        if ui.button("編輯標籤...").clicked() {
            *pending_action = Some(SidebarAction::OpenTagModal(key.clone()));
            ui.close_menu();
        }
        if ui.button("編輯資訊...").clicked() {
            *pending_action = Some(SidebarAction::OpenMetaModal(key.clone()));
            ui.close_menu();
        }
        if ui.button("更換封面...").clicked() {
            *pending_action = Some(SidebarAction::OpenCoverModal(key.clone()));
            ui.close_menu();
        }
        if ui.button("貼上剪貼簿圖片為封面").clicked() {
            *pending_action = Some(SidebarAction::PasteCover(key.clone()));
            ui.close_menu();
        }
        let played_btn = if is_played {
            "取消「已遊玩」標記"
        } else {
            "標記為「已遊玩」"
        };
        if ui.button(played_btn).clicked() {
            *pending_action = Some(SidebarAction::TogglePlayed(key.clone()));
            ui.close_menu();
        }
        if caps.can_open_store_link
            && (!entry.rj.is_empty() || !entry.ra.is_empty() || !entry.steam_id.is_empty())
            && ui
                .button("一鍵抓全部 (標題+標籤+封面)")
                .on_hover_text("優先以 DLsite 為主，缺漏欄位補抓 072 / Steam")
                .clicked()
        {
            *pending_action = Some(SidebarAction::FullFetch(key.clone()));
            ui.close_menu();
        }
        if let Some(inst) = entry.installed.as_ref() {
            if inst.is_extra {
                ui.separator();
                if ui.button("從清單移除 (不刪檔案)").clicked() {
                    *pending_action = Some(SidebarAction::RemoveExtra(inst.folder.clone()));
                    ui.close_menu();
                }
            }
        }
    }

    pub(super) fn apply_sidebar_action(&mut self, ctx: &egui::Context, action: SidebarAction) {
        match action {
            SidebarAction::SwitchGame(k) => {
                self.view_mode = LibraryViewMode::SteamDualPane;
                self.switch_to_game(&k, false);
            }
            SidebarAction::OpenCheat(k) => self.open_game_detail_by_key(&k),
            SidebarAction::Launch(k) => self.launch_game_at(&k),
            SidebarAction::OpenFolder(k) => self.open_game_folder_for_entry(&k),
            SidebarAction::OpenStore(k) => self.trigger_open_store(&k),
            SidebarAction::PickExe(k) => {
                self.pick_exe_for_game(&k);
            }
            SidebarAction::BindInstall(k) => self.bind_install_folder_for_entry(&k),
            SidebarAction::UnbindInstall(k) => {
                if let Err(e) = self.unbind_install_folder_for_entry(&k) {
                    self.status_toast = format!("警告：{e}");
                }
            }
            SidebarAction::AcquireLocalTags(k) => {
                let _ = self.acquire_local_tags_for_entry(&k);
            }
            SidebarAction::TogglePlayed(k) => self.toggle_played_tag(&k),
            SidebarAction::PasteCover(k) => self.quick_paste_clipboard_cover(ctx, &k),
            SidebarAction::OpenCoverModal(k) => self.open_cover_modal(k),
            SidebarAction::OpenMetaModal(k) => self.open_meta_modal(k),
            SidebarAction::OpenTagModal(k) => self.open_tag_modal(k),
            SidebarAction::FullFetch(k) => {
                if let Some(entry) = self.find_unified_entry(&k).cloned() {
                    self.start_full_store_fetch(ctx, k, entry.rj, entry.ra, entry.steam_id);
                }
            }
            SidebarAction::RemoveExtra(folder) => {
                if remove_extra_game_folder(&folder) {
                    self.start_async_rescan(ctx, None);
                    self.status_toast = format!("已從清單移除: {}", folder.display());
                } else {
                    self.status_toast = format!("無法移除或項目已不在清單中: {}", folder.display());
                }
            }
        }
    }

    pub(super) fn render_dual_pane_view(&mut self, ctx: &egui::Context) {
        self.ensure_gallery_cache();

        // Auto-select first visible game if nothing is selected (and don't disrupt dirty saves)
        let current_valid = self
            .selected_meta_key
            .as_deref()
            .is_some_and(|k| self.find_unified_entry(k).is_some());
        if !current_valid && !self.save_dirty {
            if let Some(first_idx) = self.cached_filtered_indices.first().copied() {
                if let Some(first_key) = self
                    .unified_games
                    .get(first_idx)
                    .map(|e| e.meta_key.clone())
                {
                    self.apply_selected_entry(&first_key, false);
                }
            } else {
                self.selected_meta_key = None;
            }
        }

        let mut sidebar_action: Option<SidebarAction> = None;
        let shown_cnt = self.cached_filtered_indices.len();

        // Steam-Style Persistent Resizable Left Sidebar (250-440px, default 320px)
        egui::SidePanel::left("steam_library_sidebar")
            .resizable(true)
            .default_width(320.0)
            .width_range(250.0..=440.0)
            .frame(
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0, Color32::from_rgb(35, 45, 59)))
                    .inner_margin(Margin::symmetric(6.0, 8.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("遊戲清單 ({shown_cnt})"))
                            .size(12.5)
                            .strong()
                            .color(STEAM_BLUE),
                    );
                    ui_help_hint(
                        ui,
                        "Ctrl+點擊：複選｜Shift+點擊：範圍選取｜雙擊：啟動或綁定",
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let only_inst = self.install_filter == InstallFilter::Installed;
                        let (lbl, fill, txt_col) = if only_inst {
                            (
                                "僅已安裝",
                                Color32::from_rgb(22, 101, 52),
                                Color32::from_rgb(187, 247, 208),
                            )
                        } else {
                            ("含未安裝", BG_CARD, TEXT_MUTED)
                        };
                        if ui
                            .add(
                                egui::Button::new(RichText::new(lbl).size(11.0).color(txt_col))
                                    .fill(fill)
                                    .rounding(Rounding::same(5.0))
                                    .min_size(Vec2::new(0.0, 22.0)),
                            )
                            .on_hover_text("切換是否顯示未安裝的遊戲")
                            .clicked()
                        {
                            self.install_filter = if only_inst {
                                InstallFilter::All
                            } else {
                                InstallFilter::Installed
                            };
                        }
                    });
                });

                // Multi-Select Batch Action Bar (#7)
                if self.selected_keys.len() > 1 {
                    ui.add_space(5.0);
                    Frame::none()
                        .fill(Color32::from_rgb(24, 52, 92))
                        .stroke(Stroke::new(1.0, STEAM_BLUE))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(Margin::symmetric(8.0, 5.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("已選 {} 款", self.selected_keys.len()))
                                        .size(11.5)
                                        .strong()
                                        .color(Color32::WHITE),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("清除選取")
                                                    .size(11.0)
                                                    .color(TEXT_MAIN),
                                            )
                                            .fill(BTN_SEC_BG)
                                            .min_size(Vec2::new(0.0, 22.0)),
                                        )
                                        .clicked()
                                    {
                                        self.selected_keys.clear();
                                        self.last_clicked_idx = None;
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("批次編輯")
                                                    .size(11.0)
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(ACCENT_BLUE)
                                            .stroke(Stroke::NONE)
                                            .min_size(Vec2::new(0.0, 22.0)),
                                        )
                                        .clicked()
                                    {
                                        self.batch_edit_modal_open = true;
                                    }
                                });
                            });
                        });
                }

                ui.add_space(4.0);

                if shown_cnt == 0 {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("沒有符合條件的遊戲")
                                .size(13.0)
                                .color(TEXT_MUTED),
                        );
                        if self.has_active_filters() {
                            ui.add_space(6.0);
                            if ui.button("重設篩選").clicked() {
                                self.clear_all_filters();
                            }
                        }
                    });
                    return;
                }

                let row_h = 34.0;
                let selected_key = self.selected_meta_key.clone();
                let mut click_event: Option<(usize, String, bool, bool, bool)> = None;

                ScrollArea::vertical()
                    .id_salt("steam_sidebar_scroll")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, shown_cnt, |ui, row_range| {
                        let avail_w = ui.available_width();
                        for pos in row_range {
                            let idx = self.cached_filtered_indices[pos];
                            let mkey = self.unified_games[idx].meta_key.clone();
                            let cpath = self.unified_games[idx].cover_path.clone();

                            ui.push_id((pos, &mkey), |ui| {
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(avail_w, row_h - 2.0),
                                    Sense::click(),
                                );
                                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                let hovered = resp.hovered();

                                let tex = self.get_or_load_cover(ctx, &mkey, cpath.as_deref());
                                let entry = &self.unified_games[idx];
                                let is_selected = selected_key.as_deref() == Some(mkey.as_str());
                                let is_multi = self.selected_keys.contains(&mkey);
                                let is_inst = entry.install_status == InstallStatus::Installed;
                                let painter = ui.painter_at(rect);

                                let bg = if is_multi {
                                    Color32::from_rgb(32, 64, 102)
                                } else if is_selected {
                                    Color32::from_rgb(38, 56, 80)
                                } else if hovered {
                                    Color32::from_rgb(28, 38, 52)
                                } else {
                                    Color32::TRANSPARENT
                                };
                                if bg != Color32::TRANSPARENT {
                                    painter.rect_filled(rect, Rounding::same(4.0), bg);
                                }
                                if is_selected || is_multi {
                                    let bar = egui::Rect::from_min_max(
                                        rect.min,
                                        egui::pos2(rect.left() + 3.0, rect.bottom()),
                                    );
                                    painter.rect_filled(
                                        bar,
                                        Rounding::same(2.0),
                                        if is_multi {
                                            Color32::from_rgb(96, 165, 250)
                                        } else {
                                            STEAM_BLUE
                                        },
                                    );
                                }

                                // 32x20 cover thumbnail (#3)
                                let thumb_rect = egui::Rect::from_min_size(
                                    egui::pos2(rect.left() + 7.0, rect.center().y - 10.0),
                                    Vec2::new(32.0, 20.0),
                                );
                                painter.rect_filled(thumb_rect, Rounding::same(3.0), BG_CARD);
                                if let Some(t) = &tex {
                                    let uv = aspect_cover_uv(t.size_vec2(), thumb_rect.size());
                                    let tint = if is_inst {
                                        Color32::WHITE
                                    } else {
                                        Color32::from_rgb(150, 160, 175)
                                    };
                                    painter.image(t.id(), thumb_rect, uv, tint);
                                }

                                // Crisp install status badge (#3)
                                let (badge_txt, badge_bg, badge_fg) = if is_inst {
                                    (
                                        "已安裝",
                                        Color32::from_rgba_unmultiplied(20, 83, 45, 210),
                                        Color32::from_rgb(134, 239, 172),
                                    )
                                } else {
                                    (
                                        "未安裝",
                                        Color32::from_rgba_unmultiplied(42, 52, 66, 200),
                                        Color32::from_rgb(148, 163, 184),
                                    )
                                };
                                let bgal = painter.layout_no_wrap(
                                    badge_txt.to_string(),
                                    egui::FontId::proportional(9.5),
                                    badge_fg,
                                );
                                let bw = bgal.size().x + 8.0;
                                let brect = egui::Rect::from_min_size(
                                    egui::pos2(rect.right() - bw - 6.0, rect.center().y - 8.0),
                                    Vec2::new(bw, 16.0),
                                );
                                painter.rect_filled(brect, Rounding::same(3.0), badge_bg);
                                painter.galley(
                                    egui::pos2(
                                        brect.center().x - bgal.size().x * 0.5,
                                        brect.center().y - bgal.size().y * 0.5,
                                    ),
                                    bgal,
                                    badge_fg,
                                );

                                // Game title
                                let title_col = if is_selected || is_multi {
                                    Color32::WHITE
                                } else if is_inst {
                                    TEXT_MAIN
                                } else {
                                    Color32::from_rgb(132, 146, 166)
                                };
                                let title_left = thumb_rect.right() + 7.0;
                                let title_max_w = (brect.left() - title_left - 6.0).max(50.0);
                                let mut tjob = egui::text::LayoutJob::simple_singleline(
                                    entry.display_name.clone(),
                                    egui::FontId::proportional(12.2),
                                    title_col,
                                );
                                tjob.wrap.max_width = title_max_w;
                                tjob.wrap.max_rows = 1;
                                tjob.wrap.break_anywhere = true;
                                let tgal = painter.layout_job(tjob);
                                painter.galley(
                                    egui::pos2(title_left, rect.center().y - tgal.size().y * 0.5),
                                    tgal,
                                    title_col,
                                );

                                if resp.double_clicked() {
                                    click_event = Some((pos, mkey.clone(), false, false, true));
                                } else if resp.clicked() {
                                    let (ctrl, shift) = ui.input(|i| {
                                        (i.modifiers.ctrl || i.modifiers.mac_cmd, i.modifiers.shift)
                                    });
                                    click_event = Some((pos, mkey.clone(), ctrl, shift, false));
                                }
                                resp.context_menu(|ui| {
                                    let can_unbind = self.can_unbind_entry(entry).is_ok();
                                    Self::render_context_menu_for_entry(
                                        ui,
                                        entry,
                                        can_unbind,
                                        &mut sidebar_action,
                                    );
                                });
                            });
                        }
                    });

                if let Some((pos, key, ctrl, shift, is_double)) = click_event {
                    if is_double {
                        if let Some(entry) = self.find_unified_entry(&key) {
                            if entry.install_status == InstallStatus::Installed {
                                sidebar_action = Some(SidebarAction::Launch(key));
                            } else {
                                sidebar_action = Some(SidebarAction::BindInstall(key));
                            }
                        }
                    } else if shift {
                        let anchor = self.last_clicked_idx.unwrap_or(pos);
                        let (lo, hi) = if anchor <= pos {
                            (anchor, pos)
                        } else {
                            (pos, anchor)
                        };
                        for p in lo..=hi {
                            if let Some(&gi) = self.cached_filtered_indices.get(p) {
                                self.selected_keys
                                    .insert(self.unified_games[gi].meta_key.clone());
                            }
                        }
                        self.last_clicked_idx = Some(pos);
                    } else if ctrl {
                        if !self.selected_keys.remove(&key) {
                            self.selected_keys.insert(key.clone());
                        }
                        self.last_clicked_idx = Some(pos);
                    } else {
                        self.selected_keys.clear();
                        self.last_clicked_idx = Some(pos);
                        sidebar_action = Some(SidebarAction::SwitchGame(key));
                    }
                }
            });

        if let Some(act) = sidebar_action {
            self.apply_sidebar_action(ctx, act);
        }

        // Main Workspace (CentralPanel)
        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG_DARK).inner_margin(Margin::same(14.0)))
            .show(ctx, |ui| {
                // First-run onboarding card (#11)
                if self.library_roots.is_empty() && self.unified_games.is_empty() {
                    self.render_onboarding_card(ui, ctx);
                    return;
                }

                let Some(sel_key) = self.selected_meta_key.clone() else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.35);
                        if self.is_scanning && self.unified_games.is_empty() {
                            ui.spinner();
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("正在載入遊戲庫與整理清單...")
                                    .size(15.0)
                                    .color(TEXT_MUTED),
                            );
                        } else {
                            ui.label(
                                RichText::new("請從左側清單選擇一款遊戲")
                                    .size(16.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                    });
                    return;
                };
                let Some(entry) = self.find_unified_entry(&sel_key).cloned() else {
                    return;
                };
                self.sync_overview_editor_fields(&entry);
                let caps = capabilities_for(&entry);
                if !caps.is_installed && self.detail_tab != DetailTab::Overview {
                    self.detail_tab = DetailTab::Overview;
                }

                // Steam-Style Hero Banner
                self.render_hero_header(ui, ctx, &entry);
                ui.add_space(10.0);

                // Sub-Navigation Tabs (clean plain labels, #5)
                let tab_bar_w = ui.available_width();
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::symmetric(10.0, 8.0))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let overview_active = self.detail_tab == DetailTab::Overview;
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("總覽").size(13.0).strong().color(
                                            if overview_active {
                                                Color32::WHITE
                                            } else {
                                                TEXT_MUTED
                                            },
                                        ),
                                    )
                                    .fill(if overview_active { ACCENT_BLUE } else { BG_CARD })
                                    .rounding(Rounding::same(6.0))
                                    .min_size(Vec2::new(0.0, 30.0)),
                                )
                                .clicked()
                            {
                                self.detail_tab = DetailTab::Overview;
                            }

                            if caps.is_installed {
                                if let Some(game) = entry.installed.as_ref() {
                                    let save_supported = is_save_supported(&game.engine);
                                    let cheat_tabs = [
                                        (
                                            DetailTab::LiveHook,
                                            if game.hook_supported {
                                                "即時修改 (F10)"
                                            } else {
                                                "即時修改 (不支援)"
                                            },
                                            game.hook_supported,
                                        ),
                                        (
                                            DetailTab::SaveEditor,
                                            if save_supported {
                                                if self.save_dirty {
                                                    "存檔編輯 *"
                                                } else {
                                                    "存檔編輯"
                                                }
                                            } else {
                                                "存檔編輯 (不支援)"
                                            },
                                            save_supported,
                                        ),
                                        (DetailTab::MemoryScanner, "記憶體掃描", true),
                                    ];
                                    for (tab, label, supported) in cheat_tabs {
                                        let active = self.detail_tab == tab;
                                        let (fill, text_col) = if !supported {
                                            (
                                                if active {
                                                    Color32::from_rgb(51, 65, 85)
                                                } else {
                                                    DISABLED_BG
                                                },
                                                DISABLED_TEXT,
                                            )
                                        } else if active {
                                            (ACCENT_BLUE, Color32::WHITE)
                                        } else {
                                            (BG_CARD, TEXT_MUTED)
                                        };
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(label)
                                                        .size(13.0)
                                                        .strong()
                                                        .color(text_col),
                                                )
                                                .fill(fill)
                                                .rounding(Rounding::same(6.0))
                                                .min_size(Vec2::new(0.0, 30.0)),
                                            )
                                            .clicked()
                                        {
                                            self.detail_tab = tab;
                                        }
                                    }
                                    if tab_bar_w >= 500.0 {
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            Frame::none()
                                                .fill(BG_CARD)
                                                .rounding(Rounding::same(6.0))
                                                .inner_margin(Margin::symmetric(8.0, 4.0))
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        RichText::new(&game.engine_label)
                                                            .size(11.5)
                                                            .color(STEAM_BLUE),
                                                    );
                                                });
                                        });
                                    }
                                }
                            } else {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui_help_hint(
                                        ui,
                                        "未安裝條目：即時修改 / 存檔 / 記憶體功能已隔離，請先綁定本地資料夾",
                                    );
                                    ui.label(
                                        RichText::new("未安裝（已隔離修改功能）")
                                            .size(11.5)
                                            .color(TEXT_MUTED),
                                    );
                                });
                            }
                        });
                    });
                ui.add_space(10.0);

                match self.detail_tab {
                    DetailTab::Overview => self.render_overview_tab(ui, &entry),
                    DetailTab::LiveHook => {
                        if let Err(e) = guard_action(&entry, GameAction::LiveHookCheat) {
                            self.detail_tab = DetailTab::Overview;
                            self.status_toast = format!("{e}");
                        } else if let Some(game) = entry.installed.as_ref() {
                            self.render_live_hook_tab(ui, &entry.meta_key, game);
                        }
                    }
                    DetailTab::SaveEditor => {
                        if let Err(e) = guard_action(&entry, GameAction::SaveManager) {
                            self.detail_tab = DetailTab::Overview;
                            self.status_toast = format!("{e}");
                        } else if let Some(game) = entry.installed.as_ref() {
                            self.render_save_editor_tab(ui, game);
                        }
                    }
                    DetailTab::MemoryScanner => {
                        if let Err(e) = guard_action(&entry, GameAction::MemoryScanner) {
                            self.detail_tab = DetailTab::Overview;
                            self.status_toast = format!("{e}");
                        } else if let Some(game) = entry.installed.as_ref() {
                            if self.processes.is_empty() {
                                self.refresh_processes_and_auto_select(Some(game));
                            }
                            self.render_memory_scanner_tab(ui, Some(game));
                        }
                    }
                }
            });
    }

    pub(super) fn render_gallery_view(&mut self, ctx: &egui::Context) {
        self.ensure_gallery_cache();
        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG_DARK).inner_margin(Margin::same(14.0)))
            .show(ctx, |ui| {
                // First-run onboarding card (#11)
                if self.library_roots.is_empty() && self.unified_games.is_empty() {
                    self.render_onboarding_card(ui, ctx);
                    return;
                }

                if self.cached_filtered_indices.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.35);
                        if self.is_scanning && self.unified_games.is_empty() {
                            ui.spinner();
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("正在背景掃描遊戲資料庫，請稍候...")
                                    .size(15.0)
                                    .color(TEXT_MUTED),
                            );
                        } else {
                            ui.label(
                                RichText::new("找不到符合條件的遊戲")
                                    .size(16.0)
                                    .color(TEXT_MUTED),
                            );
                            if self.has_active_filters() {
                                ui.add_space(8.0);
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("清除全部篩選").color(Color32::WHITE),
                                        )
                                        .fill(ACCENT_BLUE),
                                    )
                                    .clicked()
                                {
                                    self.clear_all_filters();
                                }
                            }
                        }
                    });
                    return;
                }

                let avail_w = (ui.available_width() - 18.0).max(300.0);
                let gap = 14.0;
                let cols = ((avail_w + gap) / (272.0 + gap)).floor().max(1.0) as usize;
                let card_w =
                    ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).clamp(210.0, 320.0);
                let card_h = card_w * (10.0 / 16.0);
                let total_rows = self.cached_filtered_indices.len().div_ceil(cols);

                let mut card_action: Option<SidebarAction> = None;

                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = gap;
                    ScrollArea::vertical()
                        .id_salt("gallery_cards_scroll")
                        .auto_shrink([false, false])
                        .show_rows(ui, card_h, total_rows, |ui, row_range| {
                            for row_idx in row_range {
                                ui.push_id(row_idx, |ui| {
                                    let start = row_idx * cols;
                                    let end =
                                        (start + cols).min(self.cached_filtered_indices.len());
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = gap;
                                        for pos in start..end {
                                            let idx = self.cached_filtered_indices[pos];
                                            let mkey = self.unified_games[idx].meta_key.clone();
                                            ui.push_id((pos, &mkey), |ui| {
                                                let (rect, resp) = ui.allocate_exact_size(
                                                    Vec2::new(card_w, card_h),
                                                    Sense::click(),
                                                );
                                                let resp = resp.on_hover_cursor(
                                                    egui::CursorIcon::PointingHand,
                                                );
                                                let tex = {
                                                    let e = &self.unified_games[idx];
                                                    let cpath = e.cover_path.clone();
                                                    self.get_or_load_cover(
                                                        ctx,
                                                        &mkey,
                                                        cpath.as_deref(),
                                                    )
                                                };
                                                let entry = &self.unified_games[idx];
                                                let caps = capabilities_for(entry);
                                                let is_played = Self::entry_has_played_tag(entry);
                                                let save_cnt = entry
                                                    .installed
                                                    .as_ref()
                                                    .map(|g| g.save_files.len())
                                                    .unwrap_or(0);
                                                let ptr_in_card = ui.input(|i| {
                                                    i.pointer
                                                        .hover_pos()
                                                        .is_some_and(|p| rect.contains(p))
                                                });
                                                let hovered = resp.hovered() || ptr_in_card;
                                                let painter = ui.painter_at(rect);

                                                // Background card
                                                painter.rect_filled(
                                                    rect,
                                                    Rounding::same(8.0),
                                                    BG_CARD,
                                                );

                                                // Cover image (dimmed/desaturated tint for uninstalled, #16)
                                                if let Some(t) = &tex {
                                                    let uv =
                                                        aspect_cover_uv(t.size_vec2(), rect.size());
                                                    let tint = if !caps.is_installed {
                                                        Color32::from_rgb(132, 142, 158)
                                                    } else if is_played {
                                                        Color32::from_rgb(185, 192, 204)
                                                    } else {
                                                        Color32::WHITE
                                                    };
                                                    painter.image(t.id(), rect, uv, tint);
                                                } else {
                                                    let mut job = egui::text::LayoutJob::simple(
                                                        entry.display_name.clone(),
                                                        egui::FontId::proportional(13.5),
                                                        TEXT_MUTED,
                                                        card_w - 24.0,
                                                    );
                                                    job.wrap.max_rows = 2;
                                                    let galley = painter.layout_job(job);
                                                    let text_pos = egui::pos2(
                                                        rect.center().x - galley.size().x * 0.5,
                                                        rect.center().y
                                                            - galley.size().y * 0.5
                                                            - 12.0,
                                                    );
                                                    painter.galley(text_pos, galley, TEXT_MUTED);
                                                }

                                                // Extra dimming overlay for uninstalled cards (#16)
                                                if !caps.is_installed {
                                                    painter.rect_filled(
                                                        rect,
                                                        Rounding::same(8.0),
                                                        Color32::from_rgba_unmultiplied(
                                                            10, 14, 22, 85,
                                                        ),
                                                    );
                                                }

                                                // Bottom gradient scrim
                                                let scrim_rect = egui::Rect::from_min_max(
                                                    egui::pos2(rect.left(), rect.bottom() - 40.0),
                                                    rect.max,
                                                );
                                                painter.rect_filled(
                                                    scrim_rect,
                                                    Rounding {
                                                        nw: 0.0,
                                                        ne: 0.0,
                                                        sw: 8.0,
                                                        se: 8.0,
                                                    },
                                                    Color32::from_rgba_unmultiplied(
                                                        11, 15, 22, 220,
                                                    ),
                                                );

                                                let save_reserved =
                                                    if caps.is_installed && save_cnt > 0 {
                                                        let stxt = format!("存檔 {save_cnt}");
                                                        let sgalley = painter.layout_no_wrap(
                                                            stxt,
                                                            egui::FontId::proportional(10.5),
                                                            STEAM_BLUE,
                                                        );
                                                        let sw = sgalley.size().x;
                                                        let spos = egui::pos2(
                                                            rect.right() - sw - 10.0,
                                                            scrim_rect.center().y
                                                                - sgalley.size().y * 0.5,
                                                        );
                                                        painter.galley(spos, sgalley, STEAM_BLUE);
                                                        sw + 16.0
                                                    } else {
                                                        0.0
                                                    };

                                                let title_max_w =
                                                    (card_w - 20.0 - save_reserved).max(80.0);
                                                let mut title_job =
                                                    egui::text::LayoutJob::simple_singleline(
                                                        entry.display_name.clone(),
                                                        egui::FontId::proportional(13.0),
                                                        TEXT_MAIN,
                                                    );
                                                title_job.wrap.max_width = title_max_w;
                                                title_job.wrap.max_rows = 1;
                                                title_job.wrap.break_anywhere = true;
                                                let title_galley = painter.layout_job(title_job);
                                                painter.galley(
                                                    egui::pos2(
                                                        rect.left() + 10.0,
                                                        scrim_rect.center().y
                                                            - title_galley.size().y * 0.5,
                                                    ),
                                                    title_galley,
                                                    TEXT_MAIN,
                                                );

                                                // Top-right badge: engine+F10 when installed, 未安裝 badge when uninstalled
                                                let (badge_text, badge_bg) =
                                                    if let Some(inst) = entry.installed.as_ref() {
                                                        let short_eng =
                                                            short_engine_label(&inst.engine);
                                                        if inst.hook_installed {
                                                            (
                                                                format!("{short_eng} · F10"),
                                                                Color32::from_rgba_unmultiplied(
                                                                    22, 163, 74, 225,
                                                                ),
                                                            )
                                                        } else {
                                                            (
                                                                short_eng.to_string(),
                                                                Color32::from_rgba_unmultiplied(
                                                                    15, 23, 42, 210,
                                                                ),
                                                            )
                                                        }
                                                    } else {
                                                        (
                                                            format!("未安裝 · {}", entry.source),
                                                            Color32::from_rgba_unmultiplied(
                                                                30, 41, 59, 235,
                                                            ),
                                                        )
                                                    };
                                                let badge_galley = painter.layout_no_wrap(
                                                    badge_text,
                                                    egui::FontId::proportional(10.5),
                                                    Color32::WHITE,
                                                );
                                                let badge_w = badge_galley.size().x + 12.0;
                                                let badge_rect = egui::Rect::from_min_size(
                                                    egui::pos2(
                                                        rect.right() - badge_w - 8.0,
                                                        rect.top() + 8.0,
                                                    ),
                                                    Vec2::new(badge_w, 19.0),
                                                );
                                                painter.rect_filled(
                                                    badge_rect,
                                                    Rounding::same(4.0),
                                                    badge_bg,
                                                );
                                                painter.galley(
                                                    egui::pos2(
                                                        badge_rect.center().x
                                                            - badge_galley.size().x * 0.5,
                                                        badge_rect.center().y
                                                            - badge_galley.size().y * 0.5,
                                                    ),
                                                    badge_galley,
                                                    Color32::WHITE,
                                                );

                                                // Top-left badge: Played gold or Installed green pill
                                                if is_played {
                                                    let pgalley = painter.layout_no_wrap(
                                                        "已遊玩".to_string(),
                                                        egui::FontId::proportional(10.5),
                                                        Color32::WHITE,
                                                    );
                                                    let pw = pgalley.size().x + 12.0;
                                                    let prect = egui::Rect::from_min_size(
                                                        egui::pos2(
                                                            rect.left() + 8.0,
                                                            rect.top() + 8.0,
                                                        ),
                                                        Vec2::new(pw, 19.0),
                                                    );
                                                    painter.rect_filled(
                                                        prect,
                                                        Rounding::same(5.0),
                                                        Color32::from_rgba_unmultiplied(
                                                            217, 119, 6, 240,
                                                        ),
                                                    );
                                                    painter.rect_stroke(
                                                        prect,
                                                        Rounding::same(5.0),
                                                        Stroke::new(
                                                            1.0,
                                                            Color32::from_rgb(253, 224, 71),
                                                        ),
                                                    );
                                                    painter.galley(
                                                        egui::pos2(
                                                            prect.center().x
                                                                - pgalley.size().x * 0.5,
                                                            prect.center().y
                                                                - pgalley.size().y * 0.5,
                                                        ),
                                                        pgalley,
                                                        Color32::WHITE,
                                                    );
                                                } else if caps.is_installed {
                                                    let igalley = painter.layout_no_wrap(
                                                        "已安裝".to_string(),
                                                        egui::FontId::proportional(10.0),
                                                        Color32::from_rgb(134, 239, 172),
                                                    );
                                                    let iw = igalley.size().x + 10.0;
                                                    let irect = egui::Rect::from_min_size(
                                                        egui::pos2(
                                                            rect.left() + 8.0,
                                                            rect.top() + 8.0,
                                                        ),
                                                        Vec2::new(iw, 18.0),
                                                    );
                                                    painter.rect_filled(
                                                        irect,
                                                        Rounding::same(4.0),
                                                        Color32::from_rgba_unmultiplied(
                                                            20, 83, 45, 220,
                                                        ),
                                                    );
                                                    painter.galley(
                                                        egui::pos2(
                                                            irect.center().x
                                                                - igalley.size().x * 0.5,
                                                            irect.center().y
                                                                - igalley.size().y * 0.5,
                                                        ),
                                                        igalley,
                                                        Color32::from_rgb(134, 239, 172),
                                                    );
                                                }

                                                // Tag pills above bottom scrim
                                                let regular_tags: Vec<&String> = entry
                                                    .tags
                                                    .iter()
                                                    .filter(|t| !t.eq_ignore_ascii_case(PLAYED_TAG))
                                                    .take(3)
                                                    .collect();
                                                if !regular_tags.is_empty() && !hovered {
                                                    let mut tx = rect.left() + 8.0;
                                                    let ty = rect.bottom() - 62.0;
                                                    for tag in regular_tags {
                                                        let pill_txt =
                                                            format!("#{}", truncate_chars(tag, 8));
                                                        let tgalley = painter.layout_no_wrap(
                                                            pill_txt,
                                                            egui::FontId::proportional(10.0),
                                                            Color32::WHITE,
                                                        );
                                                        let pw = tgalley.size().x + 10.0;
                                                        if tx + pw > rect.right() - 8.0 {
                                                            break;
                                                        }
                                                        let prect = egui::Rect::from_min_size(
                                                            egui::pos2(tx, ty),
                                                            Vec2::new(pw, 17.0),
                                                        );
                                                        painter.rect_filled(
                                                            prect,
                                                            Rounding::same(8.0),
                                                            Color32::from_rgba_unmultiplied(
                                                                15, 23, 42, 215,
                                                            ),
                                                        );
                                                        painter.rect_stroke(
                                                            prect,
                                                            Rounding::same(8.0),
                                                            Stroke::new(
                                                                0.8,
                                                                Color32::from_rgba_unmultiplied(
                                                                    102, 192, 244, 150,
                                                                ),
                                                            ),
                                                        );
                                                        painter.galley(
                                                            egui::pos2(
                                                                prect.center().x
                                                                    - tgalley.size().x * 0.5,
                                                                prect.center().y
                                                                    - tgalley.size().y * 0.5,
                                                            ),
                                                            tgalley,
                                                            Color32::WHITE,
                                                        );
                                                        tx += pw + 4.0;
                                                    }
                                                }

                                                // Hover quick-action overlay (#16): 啟動 / 綁定
                                                let mut quick_clicked = false;
                                                if hovered {
                                                    let (btn_lbl, btn_bg) = if caps.is_installed {
                                                        ("啟動", BTN_PRIMARY_GREEN)
                                                    } else {
                                                        ("綁定", ACCENT_BLUE)
                                                    };
                                                    let btn_rect = egui::Rect::from_center_size(
                                                        egui::pos2(
                                                            rect.center().x,
                                                            rect.center().y + 4.0,
                                                        ),
                                                        Vec2::new(78.0, 28.0),
                                                    );
                                                    let btn_resp = ui
                                                        .interact(
                                                            btn_rect,
                                                            ui.id().with("gallery_quick_btn"),
                                                            Sense::click(),
                                                        )
                                                        .on_hover_cursor(
                                                            egui::CursorIcon::PointingHand,
                                                        );
                                                    let fill = if btn_resp.hovered() {
                                                        btn_bg.linear_multiply(1.15)
                                                    } else {
                                                        btn_bg
                                                    };
                                                    painter.rect_filled(
                                                        btn_rect,
                                                        Rounding::same(6.0),
                                                        fill,
                                                    );
                                                    let lgal = painter.layout_no_wrap(
                                                        btn_lbl.to_string(),
                                                        egui::FontId::proportional(12.5),
                                                        Color32::WHITE,
                                                    );
                                                    painter.galley(
                                                        egui::pos2(
                                                            btn_rect.center().x
                                                                - lgal.size().x * 0.5,
                                                            btn_rect.center().y
                                                                - lgal.size().y * 0.5,
                                                        ),
                                                        lgal,
                                                        Color32::WHITE,
                                                    );
                                                    if btn_resp.clicked() {
                                                        quick_clicked = true;
                                                        card_action = Some(if caps.is_installed {
                                                            SidebarAction::Launch(
                                                                entry.meta_key.clone(),
                                                            )
                                                        } else {
                                                            SidebarAction::BindInstall(
                                                                entry.meta_key.clone(),
                                                            )
                                                        });
                                                    }
                                                }

                                                // Border stroke
                                                let stroke = if hovered {
                                                    Stroke::new(2.5, STEAM_BLUE)
                                                } else if is_played {
                                                    Stroke::new(2.0, PLAYED_GOLD)
                                                } else if caps.is_installed {
                                                    Stroke::new(1.0, Color32::from_rgb(48, 60, 77))
                                                } else {
                                                    Stroke::new(1.0, Color32::from_rgb(38, 46, 58))
                                                };
                                                painter.rect_stroke(
                                                    rect,
                                                    Rounding::same(8.0),
                                                    stroke,
                                                );

                                                let resp = resp.on_hover_ui(|ui| {
                                                    ui.label(
                                                        RichText::new(&entry.display_name)
                                                            .strong()
                                                            .color(Color32::WHITE),
                                                    );
                                                    let st_lbl = if caps.is_installed {
                                                        format!(
                                                            "已安裝｜{}｜存檔 {save_cnt}",
                                                            entry
                                                                .installed
                                                                .as_ref()
                                                                .map(|g| g.engine_label.as_str())
                                                                .unwrap_or("")
                                                        )
                                                    } else {
                                                        format!(
                                                            "未安裝（資料庫條目）｜{}",
                                                            entry.source
                                                        )
                                                    };
                                                    ui.label(
                                                        RichText::new(st_lbl)
                                                            .size(11.5)
                                                            .color(STEAM_BLUE),
                                                    );
                                                    if !entry.tags.is_empty() {
                                                        ui.label(
                                                            RichText::new(
                                                                entry
                                                                    .tags
                                                                    .iter()
                                                                    .take(8)
                                                                    .map(|t| format!("#{t}"))
                                                                    .collect::<Vec<_>>()
                                                                    .join(" "),
                                                            )
                                                            .size(11.0)
                                                            .color(TEXT_MUTED),
                                                        );
                                                    }
                                                });

                                                if !quick_clicked && resp.clicked() {
                                                    card_action = Some(if caps.is_installed {
                                                        SidebarAction::OpenCheat(
                                                            entry.meta_key.clone(),
                                                        )
                                                    } else {
                                                        SidebarAction::SwitchGame(
                                                            entry.meta_key.clone(),
                                                        )
                                                    });
                                                }
                                                resp.context_menu(|ui| {
                                                    let can_unbind =
                                                        self.can_unbind_entry(entry).is_ok();
                                                    Self::render_context_menu_for_entry(
                                                        ui,
                                                        entry,
                                                        can_unbind,
                                                        &mut card_action,
                                                    );
                                                });
                                            });
                                        }
                                    });
                                });
                            }
                        });
                });

                if let Some(act) = card_action {
                    self.apply_sidebar_action(ctx, act);
                }
            });
    }
}
