//! Library root directories & extra folders manager modal.

use super::*;

impl CheatGuiApp {
    pub(in crate::gui) fn render_library_modal(&mut self, ctx: &egui::Context) {
        if !self.library_modal_open {
            return;
        }
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut scan_single_req: Option<PathBuf> = None;
        let mut scan_all_req = false;
        let mut remove_req: Option<PathBuf> = None;
        let mut open_folder_req: Option<PathBuf> = None;
        let mut add_new_root: Option<PathBuf> = None;

        let roots_snapshot = self.library_roots.clone();
        egui::Window::new("遊戲資料庫管理")
            .id(egui::Id::new("library_modal_win"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(560.0);
                ui.label(
                    RichText::new(
                        "每個資料庫資料夾下的子資料夾都會自動掃描為遊戲，你也可以隨時針對單一資料庫重新掃描。",
                    )
                    .size(12.0)
                    .color(TEXT_MUTED),
                );
                ui.add_space(8.0);

                ScrollArea::vertical()
                    .id_salt("lib_modal_scroll")
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for root in &roots_snapshot {
                            let lib_name = library_display_name(root);
                            let root_low = normalize_path_key(root);
                            let count = self
                                .installed_games
                                .iter()
                                .filter(|g| {
                                    !g.is_extra && normalize_path_key(&g.library_root) == root_low
                                })
                                .count();
                            Frame::none()
                                .fill(BG_CARD)
                                .rounding(Rounding::same(6.0))
                                .inner_margin(Margin::symmetric(10.0, 8.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.set_max_width(300.0);
                                            ui.label(
                                                RichText::new(format!(
                                                    "{lib_name}  ({count} 款)"
                                                ))
                                                .size(13.5)
                                                .strong()
                                                .color(TEXT_MAIN),
                                            );
                                            let path_str = root.display().to_string();
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&path_str)
                                                        .size(11.5)
                                                        .color(TEXT_MUTED),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(path_str);
                                        });
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .add_enabled(
                                                        roots_snapshot.len() > 1,
                                                        egui::Button::new("移除"),
                                                    )
                                                    .on_disabled_hover_text("至少需保留一個資料庫")
                                                    .clicked()
                                                {
                                                    remove_req = Some(root.clone());
                                                }
                                                if ui.button("開啟").clicked() {
                                                    open_folder_req = Some(root.clone());
                                                }
                                                if ui
                                                    .add_enabled(
                                                        !self.is_scanning,
                                                        egui::Button::new(
                                                            RichText::new("單獨掃描")
                                                                .color(Color32::WHITE),
                                                        )
                                                        .fill(Color32::from_rgb(2, 132, 199)),
                                                    )
                                                    .clicked()
                                                {
                                                    scan_single_req = Some(root.clone());
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(6.0);
                        }
                    });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Locale Emulator (LEProc.exe)")
                            .size(12.5)
                            .strong()
                            .color(STEAM_BLUE),
                    );
                    ui_help_hint(
                        ui,
                        "僅使用此處明確指定的 LEProc.exe 絕對路徑（不會從目前目錄或遊戲資料夾自動尋找）。",
                    );
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [340.0, 26.0],
                        egui::TextEdit::singleline(&mut self.le_proc_path)
                            .hint_text("例如 C:\\Tools\\LocaleEmulator\\LEProc.exe")
                            .vertical_align(Align::Center),
                    );
                    if ui.button("選擇 LEProc.exe").clicked() {
                        if let Some(exe) = rfd::FileDialog::new()
                            .set_title("選擇 Locale Emulator 主程式 (LEProc.exe)")
                            .add_filter("LEProc.exe", &["exe"])
                            .pick_file()
                        {
                            self.le_proc_path = exe.display().to_string();
                        }
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new("儲存").color(Color32::WHITE))
                                .fill(ACCENT_BLUE),
                        )
                        .clicked()
                    {
                        let trimmed = self.le_proc_path.trim().to_string();
                        if !trimmed.is_empty()
                            && (!Path::new(&trimmed).is_absolute() || !Path::new(&trimmed).is_file())
                        {
                            self.status_toast =
                                format!("警告：請指定有效的 LEProc.exe 絕對路徑：{trimmed}");
                        } else {
                            self.le_proc_path = trimmed.clone();
                            save_le_proc_path(&trimmed);
                            self.status_toast = if trimmed.is_empty() {
                                "已清除 Locale Emulator 路徑設定".to_string()
                            } else {
                                format!("已儲存 Locale Emulator 路徑：{trimmed}")
                            };
                        }
                    }
                    if !self.le_proc_path.is_empty() && ui.button("清除").clicked() {
                        self.le_proc_path.clear();
                        save_le_proc_path("");
                        self.status_toast = "已清除 Locale Emulator 路徑設定".to_string();
                    }
                });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("新增資料庫資料夾...").color(Color32::WHITE),
                            )
                            .fill(ACCENT_BLUE),
                        )
                        .clicked()
                    {
                        if let Some(dir) = rfd::FileDialog::new()
                            .set_title("選擇要加入的遊戲資料庫根目錄")
                            .pick_folder()
                        {
                            add_new_root = Some(dir);
                        }
                    }
                    if ui
                        .add_enabled(!self.is_scanning, egui::Button::new("掃描全部資料庫"))
                        .clicked()
                    {
                        scan_all_req = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("關閉").clicked() {
                            close_modal = true;
                        }
                    });
                });
            });

        if let Some(dir) = add_new_root {
            if add_library_root(&dir) {
                self.library_roots = load_library_roots();
                self.start_async_rescan(ctx, Some(dir));
            } else {
                self.status_toast = format!("ℹ 此資料庫資料夾已存在: {}", dir.display());
            }
        }
        if let Some(root) = remove_req {
            if remove_library_root(&root) {
                self.library_roots = load_library_roots();
                if self.selected_library_filter.as_ref() == Some(&root) {
                    self.selected_library_filter = None;
                }
                self.start_async_rescan(ctx, None);
            } else {
                self.status_toast =
                    format!("⚠ 無法移除資料庫或該項目已不在清單中: {}", root.display());
            }
        }
        if let Some(root) = open_folder_req {
            self.status_toast = Self::open_game_folder(&root);
        }
        if let Some(root) = scan_single_req {
            self.start_async_rescan(ctx, Some(root));
        } else if scan_all_req {
            self.start_async_rescan(ctx, None);
        }
        if close_modal {
            self.library_modal_open = false;
        }
    }
}
