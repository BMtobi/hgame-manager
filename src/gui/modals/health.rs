//! Library health check & batch remediation modal.

use super::*;
use crate::catalog::{run_health_check, HealthIssueKind};

fn format_bytes_human(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

impl CheatGuiApp {
    pub(in crate::gui) fn render_health_modal(&mut self, ctx: &egui::Context) {
        if !self.health_modal_open {
            return;
        }
        let filter_id = egui::Id::new("health_modal_kind_filter");
        let mut kind_filter: Option<HealthIssueKind> = ctx
            .data(|d| d.get_temp::<Option<HealthIssueKind>>(filter_id))
            .flatten();

        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut do_rescan = false;
        let mut do_orphan_scan = false;
        let mut do_orphan_delete = false;
        let mut row_action: Option<(u8, String)> = None;
        let mut batch_local_tags = false;
        let mut batch_unbind_broken = false;

        let all_kinds = [
            HealthIssueKind::BrokenPath,
            HealthIssueKind::DuplicateId,
            HealthIssueKind::MissingExe,
            HealthIssueKind::MissingCover,
            HealthIssueKind::MissingTags,
            HealthIssueKind::UnboundEntry,
        ];

        egui::Window::new("資料庫健康檢查")
            .id(egui::Id::new("health_modal_win"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(true)
            .default_size(Vec2::new(720.0, 480.0))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("重新掃描").color(Color32::WHITE))
                                .fill(ACCENT_BLUE),
                        )
                        .clicked()
                    {
                        do_rescan = true;
                    }
                    ui.label(
                        RichText::new(format!("共發現 {} 項問題", self.health_issues.len()))
                            .size(12.5)
                            .color(TEXT_MUTED),
                    );
                    ui_help_hint(
                        ui,
                        "檢查失效安裝路徑、遺失執行檔、重複 DLsite/Steam ID、缺封面、缺標籤與未綁定條目；共用的 072 RA 編號不會誤報為重複",
                    );
                });

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .selectable_label(
                            kind_filter.is_none(),
                            format!("全部 ({})", self.health_issues.len()),
                        )
                        .clicked()
                    {
                        kind_filter = None;
                    }
                    for kind in all_kinds {
                        let cnt = self.health_issues.iter().filter(|i| i.kind == kind).count();
                        if ui
                            .selectable_label(
                                kind_filter == Some(kind),
                                format!("{} ({cnt})", kind.label()),
                            )
                            .clicked()
                        {
                            kind_filter = Some(kind);
                        }
                    }
                });

                let filtered_indices: Vec<usize> = self
                    .health_issues
                    .iter()
                    .enumerate()
                    .filter(|(_, issue)| kind_filter.is_none_or(|k| issue.kind == k))
                    .map(|(idx, _)| idx)
                    .collect();

                if !self.health_selected.is_empty() {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("已勾選 {} 項", self.health_selected.len()))
                                .size(12.0)
                                .color(STEAM_BLUE),
                        );
                        if ui
                            .add_enabled(
                                !self.metadata_load_blocked,
                                egui::Button::new("批次本地補標籤"),
                            )
                            .on_disabled_hover_text(
                                "啟動時讀取 game_metadata.json 失敗，已鎖定批次寫入",
                            )
                            .clicked()
                        {
                            batch_local_tags = true;
                        }
                        if ui
                            .add_enabled(
                                !self.metadata_load_blocked,
                                egui::Button::new("批次解除失效路徑"),
                            )
                            .on_disabled_hover_text(
                                "啟動時讀取 game_metadata.json 失敗，已鎖定批次寫入",
                            )
                            .clicked()
                        {
                            batch_unbind_broken = true;
                        }
                        if ui.button("清除勾選").clicked() {
                            self.health_selected.clear();
                        }
                    });
                }

                ui.add_space(6.0);
                ui.separator();

                ScrollArea::vertical()
                    .id_salt("health_issues_scroll")
                    .max_height(330.0)
                    .show(ui, |ui| {
                        if filtered_indices.is_empty() {
                            ui.add_space(16.0);
                            ui.label(
                                RichText::new("此篩選條件下沒有偵測到問題")
                                    .color(Color32::from_rgb(74, 222, 128)),
                            );
                        }
                        for idx in filtered_indices {
                            let issue = &self.health_issues[idx];
                            let mut checked = self.health_selected.contains(&idx);
                            let badge_col = match issue.kind.severity() {
                                3 => Color32::from_rgb(248, 113, 113),
                                2 => Color32::from_rgb(251, 191, 36),
                                _ => TEXT_MUTED,
                            };
                            Frame::none()
                                .fill(BG_CARD)
                                .rounding(Rounding::same(5.0))
                                .inner_margin(Margin::symmetric(8.0, 6.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        if ui.checkbox(&mut checked, "").changed() {
                                            if checked {
                                                self.health_selected.insert(idx);
                                            } else {
                                                self.health_selected.remove(&idx);
                                            }
                                        }
                                        ui.vertical(|ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(issue.kind.label())
                                                        .size(11.5)
                                                        .strong()
                                                        .color(badge_col),
                                                );
                                                ui.label(
                                                    RichText::new(&issue.display_name)
                                                        .size(12.5)
                                                        .strong()
                                                        .color(TEXT_MAIN),
                                                );
                                            });
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&issue.detail)
                                                        .size(11.5)
                                                        .color(TEXT_MUTED),
                                                )
                                                .wrap(),
                                            );
                                        });
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                match issue.kind {
                                                    HealthIssueKind::BrokenPath => {
                                                        if ui.small_button("解除路徑").clicked() {
                                                            row_action =
                                                                Some((1, issue.meta_key.clone()));
                                                        }
                                                        if ui.small_button("綁定資料夾").clicked()
                                                        {
                                                            row_action =
                                                                Some((2, issue.meta_key.clone()));
                                                        }
                                                    }
                                                    HealthIssueKind::MissingExe => {
                                                        if ui.small_button("選擇 EXE").clicked() {
                                                            row_action =
                                                                Some((3, issue.meta_key.clone()));
                                                        }
                                                        if ui.small_button("開啟資料夾").clicked()
                                                        {
                                                            row_action =
                                                                Some((4, issue.meta_key.clone()));
                                                        }
                                                    }
                                                    HealthIssueKind::MissingCover => {
                                                        if ui.small_button("更換封面").clicked() {
                                                            row_action =
                                                                Some((5, issue.meta_key.clone()));
                                                        }
                                                    }
                                                    HealthIssueKind::MissingTags => {
                                                        if ui.small_button("本地補標籤").clicked()
                                                        {
                                                            row_action =
                                                                Some((6, issue.meta_key.clone()));
                                                        }
                                                        if ui.small_button("編輯標籤").clicked() {
                                                            row_action =
                                                                Some((7, issue.meta_key.clone()));
                                                        }
                                                    }
                                                    HealthIssueKind::UnboundEntry => {
                                                        if ui.small_button("綁定資料夾").clicked()
                                                        {
                                                            row_action =
                                                                Some((2, issue.meta_key.clone()));
                                                        }
                                                    }
                                                    HealthIssueKind::DuplicateId => {
                                                        if ui.small_button("編輯資訊").clicked() {
                                                            row_action =
                                                                Some((8, issue.meta_key.clone()));
                                                        }
                                                    }
                                                }
                                                if ui.small_button("檢視").clicked() {
                                                    row_action =
                                                        Some((0, issue.meta_key.clone()));
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(4.0);
                        }
                    });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);

                // Safe Orphan Cover Cleaner
                Frame::none()
                    .fill(BG_CARD)
                    .rounding(Rounding::same(6.0))
                    .inner_margin(Margin::symmetric(10.0, 8.0))
                    .show(ui, |ui| {
                        let orphan_allowed = !self.metadata_load_blocked && !self.is_scanning;
                        let orphan_disabled_tip = if self.metadata_load_blocked {
                            "啟動時讀取 game_metadata.json 失敗，為避免誤刪封面已鎖定清理"
                        } else {
                            "背景掃描遊戲庫中，請等待掃描完成後再掃描或清理封面"
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new("空間清理（孤兒封面）")
                                    .size(12.5)
                                    .strong()
                                    .color(STEAM_BLUE),
                            );
                            if ui
                                .add_enabled(orphan_allowed, egui::Button::new("掃描孤兒封面"))
                                .on_disabled_hover_text(orphan_disabled_tip)
                                .clicked()
                            {
                                do_orphan_scan = true;
                            }
                            ui_help_hint(
                                ui,
                                "僅掃描 covers/ 根層未被任何遊戲或 metadata 引用的圖片檔，絕不觸碰 .orig 備份或目錄外檔案",
                            );
                        });

                        if let Some(ref scan) = self.orphan_cover_scan {
                            ui.add_space(6.0);
                            if scan.files.is_empty() {
                                ui.label(
                                    RichText::new("未發現孤兒封面（所有快取封面皆有對應遊戲）")
                                        .size(12.0)
                                        .color(Color32::from_rgb(74, 222, 128)),
                                );
                            } else {
                                let count = scan.files.len();
                                ui.label(
                                    RichText::new(format!(
                                        "發現 {count} 個孤兒封面，約可釋放 {}",
                                        format_bytes_human(scan.total_bytes)
                                    ))
                                    .size(12.0)
                                    .strong()
                                    .color(Color32::from_rgb(251, 191, 36)),
                                );
                                ui.label(
                                    RichText::new(
                                        "已安裝、未安裝清單與自訂封面皆受保護，絕不刪除 .orig 備份",
                                    )
                                    .size(11.5)
                                    .color(TEXT_MUTED),
                                );
                                ui.add_space(4.0);
                                ScrollArea::vertical()
                                    .id_salt("orphan_covers_scroll")
                                    .max_height(110.0)
                                    .show(ui, |ui| {
                                        for (path, sz) in &scan.files {
                                            let fname = path
                                                .file_name()
                                                .and_then(|s| s.to_str())
                                                .unwrap_or("unknown");
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(fname)
                                                        .size(11.5)
                                                        .monospace()
                                                        .color(TEXT_MAIN),
                                                );
                                                ui.label(
                                                    RichText::new(format_bytes_human(*sz))
                                                        .size(11.0)
                                                        .color(TEXT_MUTED),
                                                );
                                            });
                                        }
                                    });
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    if self.orphan_cover_confirm {
                                        if ui
                                            .add_enabled(
                                                orphan_allowed,
                                                egui::Button::new(
                                                    RichText::new(format!(
                                                        "確認刪除 ({count} 檔)"
                                                    ))
                                                    .color(Color32::WHITE),
                                                )
                                                .fill(BTN_DANGER_RED),
                                            )
                                            .on_disabled_hover_text(orphan_disabled_tip)
                                            .clicked()
                                        {
                                            do_orphan_delete = true;
                                        }
                                        if ui.button("取消").clicked() {
                                            self.orphan_cover_confirm = false;
                                        }
                                    } else if ui
                                        .add_enabled(
                                            orphan_allowed,
                                            egui::Button::new(
                                                RichText::new("清理孤兒封面")
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(Color32::from_rgb(180, 83, 9)),
                                        )
                                        .on_disabled_hover_text(orphan_disabled_tip)
                                        .clicked()
                                    {
                                        self.orphan_cover_confirm = true;
                                    }
                                });
                            }
                        }
                    });

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("關閉").clicked() {
                        close_modal = true;
                    }
                });
            });

        if let Some((op, mkey)) = row_action {
            match op {
                0 => {
                    self.switch_to_game(&mkey, false);
                    close_modal = true;
                }
                1 => {
                    if let Err(e) = self.unbind_install_folder_for_entry(&mkey) {
                        self.status_toast = e;
                    } else {
                        do_rescan = true;
                    }
                }
                2 => {
                    self.bind_install_folder_for_entry(&mkey);
                    do_rescan = true;
                }
                3 => {
                    if self.pick_exe_for_game(&mkey) {
                        do_rescan = true;
                    }
                }
                4 => self.open_game_folder_for_entry(&mkey),
                5 => self.open_cover_modal(mkey),
                6 => {
                    let _ = self.acquire_local_tags_for_entry(&mkey);
                    do_rescan = true;
                }
                7 => self.open_tag_modal(mkey),
                8 => self.open_meta_modal(mkey),
                _ => {}
            }
        }

        if batch_local_tags {
            let tag_keys: Vec<String> = self
                .health_selected
                .iter()
                .filter_map(|&idx| self.health_issues.get(idx))
                .filter(|i| i.kind == HealthIssueKind::MissingTags)
                .map(|i| i.meta_key.clone())
                .collect();
            let mut updated = 0usize;
            for k in tag_keys {
                if let Ok(n) = self.acquire_local_tags_for_entry(&k) {
                    if n > 0 {
                        updated += 1;
                    }
                }
            }
            self.status_toast = format!("批次本地補標籤完成，共更新 {updated} 款");
            do_rescan = true;
        }

        if batch_unbind_broken {
            let broken_keys: Vec<String> = self
                .health_selected
                .iter()
                .filter_map(|&idx| self.health_issues.get(idx))
                .filter(|i| i.kind == HealthIssueKind::BrokenPath)
                .map(|i| i.meta_key.clone())
                .collect();
            if !broken_keys.is_empty() && !self.metadata_load_blocked {
                self.push_metadata_undo("批次解除失效路徑");
                let mut cleared = 0usize;
                for k in broken_keys {
                    if let Some(m) = self.metadata.get_mut(&k) {
                        clear_install_binding_fields(m);
                        cleared += 1;
                    }
                }
                if let Err(e) = self.persist_metadata() {
                    self.status_toast = format!("批次解除失效路徑失敗: {e}");
                } else {
                    self.rebuild_unified_library();
                    self.status_toast = format!("已解除 {cleared} 筆失效安裝路徑");
                }
                do_rescan = true;
            }
        }

        if do_orphan_scan {
            if !self.metadata_load_blocked && !self.is_scanning {
                self.orphan_cover_scan =
                    Some(scan_orphan_covers(&self.unified_games, &self.metadata));
                self.orphan_cover_confirm = false;
            } else {
                self.orphan_cover_scan = None;
                self.orphan_cover_confirm = false;
                self.status_toast = if self.metadata_load_blocked {
                    "啟動時讀取 game_metadata.json 失敗，已鎖定孤兒封面掃描".to_string()
                } else {
                    "背景掃描遊戲庫中，請稍後再掃描孤兒封面".to_string()
                };
            }
        }

        if do_orphan_delete {
            if !self.metadata_load_blocked && !self.is_scanning {
                let candidate_paths: std::collections::HashSet<PathBuf> = self
                    .orphan_cover_scan
                    .as_ref()
                    .map(|s| s.files.iter().map(|(p, _)| p.clone()).collect())
                    .unwrap_or_default();
                // Re-scan immediately before deletion so a stale scan can never delete a newly referenced cover.
                let fresh = scan_orphan_covers(&self.unified_games, &self.metadata);
                let paths: Vec<PathBuf> = fresh
                    .files
                    .into_iter()
                    .map(|(p, _)| p)
                    .filter(|p| candidate_paths.contains(p))
                    .collect();
                let (deleted, freed, errors) = delete_orphan_covers(&paths);
                self.orphan_cover_scan = None;
                self.orphan_cover_confirm = false;
                if errors.is_empty() {
                    self.status_toast = format!(
                        "已清理 {deleted} 個孤兒封面，釋放 {}",
                        format_bytes_human(freed)
                    );
                } else {
                    self.status_toast = format!(
                        "已清理 {deleted} 個孤兒封面（釋放 {}），{} 項失敗：{}",
                        format_bytes_human(freed),
                        errors.len(),
                        errors.join("；")
                    );
                }
            } else {
                self.orphan_cover_confirm = false;
                self.status_toast = if self.metadata_load_blocked {
                    "啟動時讀取 game_metadata.json 失敗，已拒絕刪除孤兒封面".to_string()
                } else {
                    "背景掃描遊戲庫中，已暫緩刪除孤兒封面".to_string()
                };
            }
        }

        if do_rescan {
            self.health_issues = run_health_check(&self.unified_games, &self.metadata);
            self.health_selected.clear();
            self.orphan_cover_scan = None;
            self.orphan_cover_confirm = false;
        }

        if close_modal {
            self.health_modal_open = false;
            self.health_selected.clear();
            self.orphan_cover_scan = None;
            self.orphan_cover_confirm = false;
            ctx.data_mut(|d| d.remove::<Option<HealthIssueKind>>(filter_id));
        } else {
            ctx.data_mut(|d| d.insert_temp(filter_id, kind_filter));
        }
    }

    // -----------------------------------------------------------------------
    // #9 Catalog Import Preview & Result Report Modal
    // -----------------------------------------------------------------------
}
