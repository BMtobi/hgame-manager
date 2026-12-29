//! Catalog CSV import preview/report, metadata backup history, and sync status detail modals.

use super::*;
use crate::backup::{list_metadata_backups, restore_metadata_backup};
use crate::catalog::{apply_catalog_import_file, preview_catalog_import_file};
use crate::metadata::load_metadata_checked;

impl CheatGuiApp {
    pub(in crate::gui) fn render_import_preview_modal(&mut self, ctx: &egui::Context) {
        if self.import_preview_state.is_none() {
            return;
        }
        let ow_id = egui::Id::new("catalog_import_overwrite_existing");
        let mut overwrite_existing = ctx.data(|d| d.get_temp::<bool>(ow_id)).unwrap_or(false);
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut pick_file_req = false;
        let mut apply_req = false;

        if let Some(state) = self.import_preview_state.as_ref() {
            egui::Window::new("匯入整理清單（預覽與結果）")
                .id(egui::Id::new("import_preview_modal_win"))
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(true)
                .default_size(Vec2::new(660.0, 480.0))
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("選擇 CSV 檔案...").color(Color32::WHITE),
                                )
                                .fill(ACCENT_BLUE),
                            )
                            .clicked()
                        {
                            pick_file_req = true;
                        }
                        if let Some(ref p) = state.csv_path {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(p.display().to_string())
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                )
                                .truncate(),
                            );
                        }
                    });

                    if !state.status_msg.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&state.status_msg)
                                .size(12.0)
                                .color(toast_color(&state.status_msg)),
                        );
                    }

                    if let Some(ref rep) = state.report {
                        ui.add_space(8.0);
                        Frame::none()
                            .fill(BG_CARD)
                            .rounding(Rounding::same(6.0))
                            .inner_margin(Margin::same(10.0))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "匯入完成：成功 {} 筆｜跳過 {} 筆｜錯誤 {} 筆",
                                        rep.imported,
                                        rep.skipped,
                                        rep.errors.len()
                                    ))
                                    .strong()
                                    .color(
                                        if rep.errors.is_empty() {
                                            Color32::from_rgb(74, 222, 128)
                                        } else {
                                            Color32::from_rgb(251, 191, 36)
                                        },
                                    ),
                                );
                                if !rep.errors.is_empty() {
                                    ui.add_space(6.0);
                                    ScrollArea::vertical()
                                        .id_salt("import_report_errors_scroll")
                                        .max_height(180.0)
                                        .show(ui, |ui| {
                                            for (ln, msg) in &rep.errors {
                                                ui.label(
                                                    RichText::new(format!("第 {ln} 行：{msg}"))
                                                        .size(11.5)
                                                        .color(Color32::from_rgb(248, 113, 113)),
                                                );
                                            }
                                        });
                                }
                            });
                    } else if let Some(ref pv) = state.preview {
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("總列數：{}", pv.total_rows))
                                    .size(12.5)
                                    .color(TEXT_MAIN),
                            );
                            ui.label(
                                RichText::new(format!("新增：{}", pv.new_count))
                                    .size(12.5)
                                    .color(Color32::from_rgb(74, 222, 128)),
                            );
                            ui.label(
                                RichText::new(format!("將覆寫：{}", pv.overwrite_count))
                                    .size(12.5)
                                    .color(STEAM_BLUE),
                            );
                            ui.label(
                                RichText::new(format!("衝突：{}", pv.conflict_count))
                                    .size(12.5)
                                    .color(Color32::from_rgb(251, 191, 36)),
                            );
                            ui.label(
                                RichText::new(format!("解析錯誤：{}", pv.parse_error_count))
                                    .size(12.5)
                                    .color(Color32::from_rgb(248, 113, 113)),
                            );
                        });
                        ui.add_space(4.0);
                        ui.checkbox(
                            &mut overwrite_existing,
                            "覆寫既有條目（合併標籤、保留未提供的欄位）",
                        );

                        ui.add_space(6.0);
                        ScrollArea::vertical()
                            .id_salt("import_preview_scroll")
                            .max_height(260.0)
                            .show(ui, |ui| {
                                if !pv.parse_errors.is_empty() {
                                    ui.label(
                                        RichText::new("解析錯誤（含行號）")
                                            .size(12.0)
                                            .strong()
                                            .color(Color32::from_rgb(248, 113, 113)),
                                    );
                                    for (ln, msg) in &pv.parse_errors {
                                        ui.label(
                                            RichText::new(format!("  第 {ln} 行：{msg}"))
                                                .size(11.5)
                                                .color(Color32::from_rgb(248, 113, 113)),
                                        );
                                    }
                                    ui.add_space(6.0);
                                }
                                if !pv.conflicts.is_empty() {
                                    ui.label(
                                        RichText::new("識別碼衝突（將跳過）")
                                            .size(12.0)
                                            .strong()
                                            .color(Color32::from_rgb(251, 191, 36)),
                                    );
                                    for item in &pv.conflicts {
                                        ui.label(
                                            RichText::new(format!(
                                                "  第 {} 行 {} — {}",
                                                item.line_number, item.title, item.detail
                                            ))
                                            .size(11.5)
                                            .color(Color32::from_rgb(251, 191, 36)),
                                        );
                                    }
                                    ui.add_space(6.0);
                                }
                                if !pv.overwrites.is_empty() {
                                    ui.label(
                                        RichText::new("既有條目比對")
                                            .size(12.0)
                                            .strong()
                                            .color(STEAM_BLUE),
                                    );
                                    for item in &pv.overwrites {
                                        ui.label(
                                            RichText::new(format!(
                                                "  第 {} 行 {} — {}",
                                                item.line_number, item.title, item.detail
                                            ))
                                            .size(11.5)
                                            .color(TEXT_MUTED),
                                        );
                                    }
                                    ui.add_space(6.0);
                                }
                                if !pv.new_entries.is_empty() {
                                    ui.label(
                                        RichText::new("新增條目預覽")
                                            .size(12.0)
                                            .strong()
                                            .color(Color32::from_rgb(74, 222, 128)),
                                    );
                                    for item in &pv.new_entries {
                                        ui.label(
                                            RichText::new(format!(
                                                "  第 {} 行 [{}] {}（{}）",
                                                item.line_number,
                                                item.canonical_id,
                                                item.title,
                                                item.detail
                                            ))
                                            .size(11.5)
                                            .color(TEXT_MAIN),
                                        );
                                    }
                                }
                            });
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let can_apply = state.csv_path.is_some()
                            && state.preview.is_some()
                            && state.report.is_none()
                            && !self.metadata_load_blocked;
                        if ui
                            .add_enabled(
                                can_apply,
                                egui::Button::new(RichText::new("確認匯入").color(Color32::WHITE))
                                    .fill(BTN_PRIMARY_GREEN),
                            )
                            .clicked()
                        {
                            apply_req = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("關閉").clicked() {
                                close_modal = true;
                            }
                        });
                    });
                });
        }

        if pick_file_req {
            if let Some(p) = rfd::FileDialog::new()
                .set_title("選擇整理清單 CSV")
                .add_filter("CSV", &["csv"])
                .pick_file()
            {
                match preview_catalog_import_file(&p, &self.metadata) {
                    Ok(pv) => {
                        if let Some(st) = self.import_preview_state.as_mut() {
                            st.csv_path = Some(p);
                            st.preview = Some(pv);
                            st.report = None;
                            st.status_msg = "預覽完成，請確認無誤後點擊「確認匯入」".to_string();
                        }
                    }
                    Err(e) => {
                        if let Some(st) = self.import_preview_state.as_mut() {
                            st.status_msg = format!("讀取失敗: {e}");
                        }
                    }
                }
            }
        }

        if apply_req {
            let csv_path_opt = self
                .import_preview_state
                .as_ref()
                .and_then(|s| s.csv_path.clone());
            if let Some(path) = csv_path_opt {
                if !self.metadata_load_blocked {
                    self.push_metadata_undo("匯入整理清單");
                    match apply_catalog_import_file(&path, &mut self.metadata, overwrite_existing) {
                        Ok(rep) => {
                            let summary = format!(
                                "匯入完成：成功 {} 筆、跳過 {} 筆、錯誤 {} 筆",
                                rep.imported,
                                rep.skipped,
                                rep.errors.len()
                            );
                            if let Err(e) = self.persist_metadata() {
                                if let Some(st) = self.import_preview_state.as_mut() {
                                    st.status_msg = format!("{summary}（寫入磁碟失敗: {e}）");
                                    st.report = Some(rep);
                                }
                            } else {
                                self.rebuild_unified_library();
                                if let Some(st) = self.import_preview_state.as_mut() {
                                    st.status_msg = summary.clone();
                                    st.report = Some(rep);
                                }
                                self.status_toast = summary;
                            }
                        }
                        Err(e) => {
                            if let Some(st) = self.import_preview_state.as_mut() {
                                st.status_msg = format!("匯入失敗: {e}");
                            }
                        }
                    }
                }
            }
        }

        if close_modal {
            self.import_preview_state = None;
            ctx.data_mut(|d| d.remove::<bool>(ow_id));
        } else {
            ctx.data_mut(|d| d.insert_temp(ow_id, overwrite_existing));
        }
    }

    // -----------------------------------------------------------------------
    // #10 Metadata Undo & Backup History Modal
    // -----------------------------------------------------------------------

    pub(in crate::gui) fn render_metadata_backup_modal(&mut self, ctx: &egui::Context) {
        if !self.metadata_backup_modal_open {
            return;
        }
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut do_undo = false;
        let mut do_refresh = false;
        let mut restore_path: Option<PathBuf> = None;
        if self.metadata_backups_cache.is_none() {
            self.metadata_backups_cache = Some(list_metadata_backups());
        }
        let backups: Vec<BackupEntry> = self
            .metadata_backups_cache
            .as_deref()
            .unwrap_or(&[])
            .to_vec();

        egui::Window::new("Metadata 復原與備份紀錄")
            .id(egui::Id::new("metadata_backup_modal_win"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(true)
            .default_size(Vec2::new(560.0, 420.0))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let can_undo = self.undo_stack.can_undo();
                    let undo_lbl = match self.undo_stack.peek_label() {
                        Some(lbl) => format!("復原上一次編輯：{lbl}"),
                        None => "復原上一次編輯（無紀錄）".to_string(),
                    };
                    if ui
                        .add_enabled(
                            can_undo && !self.metadata_load_blocked,
                            egui::Button::new(undo_lbl),
                        )
                        .clicked()
                    {
                        do_undo = true;
                    }
                    if ui.button("重新整理").clicked() {
                        do_refresh = true;
                    }
                    ui_help_hint(
                        ui,
                        "每次寫入 game_metadata.json 前都會自動備份至 backups/_metadata/，保留最新 20 份",
                    );
                });

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("磁碟備份快照（共 {} 份）", backups.len()))
                        .size(12.0)
                        .strong()
                        .color(TEXT_MUTED),
                );
                ui.add_space(4.0);

                ScrollArea::vertical()
                    .id_salt("meta_backup_scroll")
                    .max_height(280.0)
                    .show(ui, |ui| {
                        if backups.is_empty() {
                            ui.label(RichText::new("尚無備份快照").color(TEXT_MUTED));
                        }
                        for bak in &backups {
                            let dt_str = Local
                                .timestamp_opt(bak.modified_ts as i64, 0)
                                .single()
                                .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
                                .unwrap_or_else(|| bak.modified_ts.to_string());
                            let kb = (bak.size_bytes as f64 / 1024.0).max(0.1);
                            Frame::none()
                                .fill(BG_CARD)
                                .rounding(Rounding::same(5.0))
                                .inner_margin(Margin::symmetric(8.0, 6.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.label(
                                                RichText::new(&bak.file_name)
                                                    .size(12.0)
                                                    .monospace()
                                                    .color(TEXT_MAIN),
                                            );
                                            ui.label(
                                                RichText::new(format!("{dt_str} · {kb:.1} KB"))
                                                    .size(11.0)
                                                    .color(TEXT_MUTED),
                                            );
                                        });
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new("還原此版本")
                                                                .color(Color32::WHITE),
                                                        )
                                                        .fill(Color32::from_rgb(180, 83, 9)),
                                                    )
                                                    .clicked()
                                                {
                                                    restore_path = Some(bak.path.clone());
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(4.0);
                        }
                    });

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("關閉").clicked() {
                            close_modal = true;
                        }
                    });
                });
            });

        if do_undo {
            self.undo_last_metadata();
            self.metadata_backups_cache = None;
        }
        if do_refresh {
            self.metadata_backups_cache = Some(list_metadata_backups());
        }
        if let Some(bak_p) = restore_path {
            match restore_metadata_backup(&bak_p) {
                Ok(()) => {
                    let (reloaded, err) = load_metadata_checked();
                    if let Some(e) = err {
                        self.status_toast = format!("還原後讀取失敗: {e}");
                    } else {
                        if !self.metadata_load_blocked {
                            self.push_metadata_undo("還原備份前");
                        }
                        self.metadata = reloaded;
                        self.metadata_load_blocked = false;
                        self.metadata_load_error = None;
                        self.metadata_backups_cache = None;
                        self.overview_edit_key = None;
                        self.spawn_export_owned(false);
                        self.rebuild_unified_library();
                        self.status_toast = format!(
                            "已還原 metadata 備份：{}",
                            bak_p
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("backup")
                        );
                    }
                }
                Err(e) => {
                    self.status_toast = format!("還原備份失敗: {e}");
                }
            }
        }
        if close_modal {
            self.metadata_backup_modal_open = false;
            self.metadata_backups_cache = None;
        }
    }

    // -----------------------------------------------------------------------
    // #12 Sync Status Detail Modal
    // -----------------------------------------------------------------------

    pub(in crate::gui) fn render_sync_detail_modal(&mut self, ctx: &egui::Context) {
        if !self.sync_detail_open {
            return;
        }
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut sync_now = false;
        let mut open_folder = false;

        egui::Window::new("雲端同步狀態")
            .id(egui::Id::new("sync_detail_modal_win"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(true)
            .default_size(Vec2::new(540.0, 380.0))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                if let Some(ref st) = self.sync_status {
                    let ts_str = Local
                        .timestamp_opt(st.last_export_ts as i64, 0)
                        .single()
                        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
                        .unwrap_or_else(|| st.last_export_ts.to_string());
                    egui::Grid::new("sync_status_grid")
                        .num_columns(2)
                        .spacing(Vec2::new(16.0, 6.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new("上次同步時間").color(TEXT_MUTED));
                            ui.label(RichText::new(ts_str).color(TEXT_MAIN));
                            ui.end_row();

                            ui.label(RichText::new("匯出筆數").color(TEXT_MUTED));
                            ui.label(
                                RichText::new(format!(
                                    "總計 {} 款（DLsite {} / Steam {} / 072 {}）",
                                    st.exported_count, st.dlsite_count, st.steam_count, st.ra_count
                                ))
                                .color(TEXT_MAIN),
                            );
                            ui.end_row();

                            ui.label(RichText::new("輸出 CSV 路徑").color(TEXT_MUTED));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&st.csv_path)
                                        .size(11.5)
                                        .monospace()
                                        .color(STEAM_BLUE),
                                )
                                .wrap(),
                            );
                            ui.end_row();
                        });

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("資料警示（{} 項）", st.warnings.len()))
                            .size(12.0)
                            .strong()
                            .color(if st.warnings.is_empty() {
                                Color32::from_rgb(74, 222, 128)
                            } else {
                                Color32::from_rgb(251, 191, 36)
                            }),
                    );
                    ScrollArea::vertical()
                        .id_salt("sync_warnings_scroll")
                        .max_height(170.0)
                        .show(ui, |ui| {
                            if st.warnings.is_empty() {
                                ui.label(RichText::new("目前無資料警示").color(TEXT_MUTED));
                            } else {
                                for w in &st.warnings {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("• {w}"))
                                                .size(11.5)
                                                .color(Color32::from_rgb(251, 191, 36)),
                                        )
                                        .wrap(),
                                    );
                                }
                            }
                        });
                } else {
                    ui.label(
                        RichText::new("尚未有同步紀錄，請點擊下方「立即同步」").color(TEXT_MUTED),
                    );
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !self.metadata_load_blocked,
                            egui::Button::new(RichText::new("立即同步").color(Color32::WHITE))
                                .fill(ACCENT_BLUE),
                        )
                        .clicked()
                    {
                        sync_now = true;
                    }
                    if ui.button("開啟 sync 資料夾").clicked() {
                        open_folder = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("關閉").clicked() {
                            close_modal = true;
                        }
                    });
                });
            });

        if sync_now {
            self.spawn_export_owned(false);
            self.status_toast = "正在背景匯出 sync/cheat-owned-games.csv ...".to_string();
        }
        if open_folder {
            self.status_toast = Self::open_game_folder(&sync_dir());
        }
        if close_modal {
            self.sync_detail_open = false;
        }
    }
}
