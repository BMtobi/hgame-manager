//! Right-pane hero header, overview tab, and live hook detail tab.

use super::*;

fn section_heading(ui: &mut egui::Ui, text: &str, hint: Option<&str>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(text).size(12.0).strong().color(TEXT_MUTED));
        if let Some(tip) = hint {
            ui_help_hint(ui, tip);
        }
    });
}

impl CheatGuiApp {
    pub(super) fn render_hero_header(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        entry: &UnifiedGameEntry,
    ) {
        let caps = capabilities_for(entry);
        let cover_tex = self.get_or_load_cover(ctx, &entry.meta_key, entry.cover_path.as_deref());
        let is_played = Self::entry_has_played_tag(entry);
        let full_title = format_unified_detail_title(entry);

        Frame::none()
            .fill(BG_PANEL)
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::same(12.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // 16:10 Hero Cover (192x120)
                    let cover_sz = Vec2::new(192.0, 120.0);
                    let cover_resp = if let Some(t) = &cover_tex {
                        let uv = aspect_cover_uv(t.size_vec2(), cover_sz);
                        ui.add(
                            egui::Image::new((t.id(), cover_sz))
                                .uv(uv)
                                .rounding(Rounding::same(6.0))
                                .sense(Sense::click()),
                        )
                    } else {
                        let (rect, resp) = ui.allocate_exact_size(cover_sz, Sense::click());
                        ui.painter().rect_filled(rect, Rounding::same(6.0), BG_CARD);
                        let placeholder = if entry.cover_path.is_some() {
                            "載入封面中..."
                        } else {
                            "尚無封面"
                        };
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            placeholder,
                            egui::FontId::proportional(12.5),
                            TEXT_MUTED,
                        );
                        resp
                    };
                    if cover_resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("點擊更換封面")
                        .clicked()
                    {
                        self.open_cover_modal(entry.meta_key.clone());
                    }

                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&full_title)
                                    .size(17.0)
                                    .strong()
                                    .color(TEXT_MAIN),
                            )
                            .wrap(),
                        );
                        if !entry.alt_titles.is_empty() {
                            ui.label(
                                RichText::new(format!("別名：{}", entry.alt_titles.join(" / ")))
                                    .size(11.5)
                                    .color(TEXT_MUTED),
                            );
                        }

                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            if caps.is_installed {
                                Frame::none()
                                    .fill(Color32::from_rgb(20, 83, 45))
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(Margin::symmetric(7.0, 2.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("已安裝")
                                                .size(11.5)
                                                .strong()
                                                .color(Color32::from_rgb(134, 239, 172)),
                                        );
                                    });
                            } else {
                                Frame::none()
                                    .fill(Color32::from_rgb(51, 65, 85))
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(Margin::symmetric(7.0, 2.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("未安裝")
                                                .size(11.5)
                                                .strong()
                                                .color(Color32::from_rgb(203, 213, 225)),
                                        );
                                    });
                            }

                            Frame::none()
                                .fill(Color32::from_rgb(49, 46, 129))
                                .rounding(Rounding::same(4.0))
                                .inner_margin(Margin::symmetric(7.0, 2.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(&entry.source)
                                            .size(11.5)
                                            .color(Color32::from_rgb(199, 210, 254)),
                                    );
                                });

                            if let Some(r) = entry.rating {
                                Frame::none()
                                    .fill(Color32::from_rgb(120, 53, 15))
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(Margin::symmetric(7.0, 2.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(format!("評分 {r}/5"))
                                                .size(11.5)
                                                .color(Color32::from_rgb(253, 224, 71)),
                                        );
                                    });
                            }

                            if let Some(ref pinfo) = entry.patch_info {
                                if !pinfo.patch_status.is_empty() {
                                    let p_col = match pinfo.patch_status.as_str() {
                                        "不需補丁" => Color32::from_rgb(74, 222, 128),
                                        "官方補丁" => Color32::from_rgb(96, 165, 250),
                                        "社群補丁（未驗證）" => Color32::from_rgb(251, 191, 36),
                                        "需要補丁（無可靠來源）" => Color32::from_rgb(248, 113, 113),
                                        _ => TEXT_MUTED,
                                    };
                                    Frame::none()
                                        .fill(Color32::from_rgb(26, 35, 47))
                                        .stroke(Stroke::new(1.0, Color32::from_rgb(48, 63, 84)))
                                        .rounding(Rounding::same(4.0))
                                        .inner_margin(Margin::symmetric(7.0, 2.0))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(&pinfo.patch_status)
                                                    .size(11.5)
                                                    .color(p_col),
                                            );
                                        });
                                }
                            }
                        });

                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            if caps.is_installed {
                                let has_exe = if self
                                    .cached_exe_exists
                                    .as_ref()
                                    .is_some_and(|(k, _)| k == &entry.meta_key)
                                {
                                    self.cached_exe_exists.as_ref().unwrap().1
                                } else {
                                    let exists = entry.installed.as_ref().is_some_and(|g| {
                                        g.exe_path.as_ref().is_some_and(|p| p.exists())
                                    });
                                    self.cached_exe_exists =
                                        Some((entry.meta_key.clone(), exists));
                                    exists
                                };
                                let (launch_txt, launch_fill) = if has_exe {
                                    ("啟動遊戲", BTN_PRIMARY_GREEN)
                                } else {
                                    ("指定啟動檔並啟動", BTN_PRIMARY_AMBER)
                                };
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(launch_txt)
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(launch_fill)
                                        .stroke(Stroke::NONE)
                                        .min_size(Vec2::new(0.0, 30.0)),
                                    )
                                    .clicked()
                                {
                                    self.launch_game_at(&entry.meta_key);
                                }
                                if ui
                                    .add(
                                        egui::Button::new("開啟資料夾")
                                            .min_size(Vec2::new(0.0, 30.0)),
                                    )
                                    .clicked()
                                {
                                    self.open_game_folder_for_entry(&entry.meta_key);
                                }
                                if ui
                                    .add(
                                        egui::Button::new("指定啟動檔")
                                            .min_size(Vec2::new(0.0, 30.0)),
                                    )
                                    .clicked()
                                {
                                    self.pick_exe_for_game(&entry.meta_key);
                                }
                            } else if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("綁定本地資料夾")
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(ACCENT_BLUE)
                                    .stroke(Stroke::NONE)
                                    .min_size(Vec2::new(0.0, 30.0)),
                                )
                                .on_hover_text("選擇本機已安裝的遊戲資料夾，將此條目轉為「已安裝」")
                                .clicked()
                            {
                                self.bind_install_folder_for_entry(&entry.meta_key);
                            }

                            if caps.can_open_store_link {
                                if ui
                                    .add(
                                        egui::Button::new("商店頁面")
                                            .min_size(Vec2::new(0.0, 30.0)),
                                    )
                                    .clicked()
                                {
                                    self.trigger_open_store(&entry.meta_key);
                                }
                            } else {
                                ui.add_enabled(
                                    false,
                                    egui::Button::new("無商店連結")
                                        .min_size(Vec2::new(0.0, 30.0)),
                                );
                            }

                            if ui
                                .add(
                                    egui::Button::new("取得標籤 (本地)")
                                        .min_size(Vec2::new(0.0, 30.0)),
                                )
                                .on_hover_text(
                                    "僅從本地整理清單、game_metadata.json 與封面索引離線取得標籤（不連線）",
                                )
                                .clicked()
                            {
                                let _ = self.acquire_local_tags_for_entry(&entry.meta_key);
                            }

                            if ui
                                .add(egui::Button::new("編輯資訊").min_size(Vec2::new(0.0, 30.0)))
                                .clicked()
                            {
                                self.open_meta_modal(entry.meta_key.clone());
                            }
                            if ui
                                .add(egui::Button::new("更換封面").min_size(Vec2::new(0.0, 30.0)))
                                .clicked()
                            {
                                self.open_cover_modal(entry.meta_key.clone());
                            }

                            let (pl_lbl, pl_fill, pl_stroke, pl_txt) = if is_played {
                                (
                                    "已遊玩",
                                    Color32::from_rgb(168, 108, 16),
                                    Stroke::NONE,
                                    Color32::WHITE,
                                )
                            } else {
                                (
                                    "標記已遊玩",
                                    BTN_SEC_BG,
                                    Stroke::new(1.0_f32, BTN_SEC_BORDER),
                                    PLAYED_GOLD,
                                )
                            };
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(pl_lbl).color(pl_txt))
                                        .fill(pl_fill)
                                        .stroke(pl_stroke)
                                        .min_size(Vec2::new(0.0, 30.0)),
                                )
                                .clicked()
                            {
                                self.toggle_played_tag(&entry.meta_key);
                            }
                        });
                    });
                });
            });
    }

    pub(super) fn render_overview_tab(&mut self, ui: &mut egui::Ui, entry: &UnifiedGameEntry) {
        let caps = capabilities_for(entry);
        let can_unbind = match &self.cached_can_unbind {
            Some((k, ver, res)) if k == &entry.meta_key && *ver == self.data_version => res.clone(),
            _ => {
                let res = self.can_unbind_entry(entry);
                self.cached_can_unbind =
                    Some((entry.meta_key.clone(), self.data_version, res.clone()));
                res
            }
        };

        ScrollArea::vertical()
            .id_salt("overview_tab_scroll")
            .show(ui, |ui| {
                // Card 1 (High frequency): Personal Rating, Collections & Notes
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::same(12.0))
                    .show(ui, |ui| {
                        section_heading(ui, "評分、分類與筆記", None);
                        ui.add_space(6.0);

                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("評分").size(12.0).color(TEXT_MUTED));
                            let mut rating_changed = false;
                            if ui
                                .selectable_label(self.overview_rating_val.is_none(), "未評分")
                                .clicked()
                            {
                                self.overview_rating_val = None;
                                rating_changed = true;
                            }
                            for star in 1u8..=5u8 {
                                let active = self.overview_rating_val == Some(star);
                                let lbl = format!("{star} 分");
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new(lbl).size(12.0).color(
                                            if active { Color32::WHITE } else { PLAYED_GOLD },
                                        ))
                                        .fill(if active { PLAYED_GOLD } else { BG_CARD }),
                                    )
                                    .clicked()
                                {
                                    self.overview_rating_val = Some(star);
                                    rating_changed = true;
                                }
                            }
                            if rating_changed {
                                let cols = self.overview_collections_input.clone();
                                let rat = self.overview_rating_val;
                                let notes = self.overview_notes_input.clone();
                                let _ = self.save_overview_personal_fields(
                                    &entry.meta_key,
                                    &cols,
                                    rat,
                                    &notes,
                                );
                            }
                        });

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("收藏分類").size(12.0).color(TEXT_MUTED));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.overview_collections_input)
                                    .hint_text("以逗號分隔，例如：精選, 待破關, 全CG")
                                    .desired_width(320.0),
                            );
                        });
                        if !self.cached_all_collections.is_empty() {
                            ui.add_space(4.0);
                            let all_cols = self.cached_all_collections.clone();
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new("快速切換").size(11.5).color(TEXT_MUTED),
                                );
                                let cur_list = normalize_collections(
                                    self.overview_collections_input
                                        .split([',', '，', ';', '；'])
                                        .map(|s| s.to_string()),
                                );
                                for (cname, cnt) in all_cols {
                                    let has = cur_list.iter().any(|c| c.eq_ignore_ascii_case(&cname));
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(format!("{cname} ({cnt})"))
                                                    .size(11.5)
                                                    .color(if has {
                                                        Color32::WHITE
                                                    } else {
                                                        TEXT_MUTED
                                                    }),
                                            )
                                            .fill(if has { ACCENT_BLUE } else { BG_CARD })
                                            .rounding(Rounding::same(10.0)),
                                        )
                                        .clicked()
                                    {
                                        let mut next = cur_list.clone();
                                        if has {
                                            next.retain(|c| !c.eq_ignore_ascii_case(&cname));
                                        } else {
                                            next.push(cname);
                                        }
                                        self.overview_collections_input = next.join(", ");
                                    }
                                }
                            });
                        }

                        ui.add_space(6.0);
                        ui.label(RichText::new("筆記").size(12.0).color(TEXT_MUTED));
                        ui.add(
                            egui::TextEdit::multiline(&mut self.overview_notes_input)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .hint_text("記錄攻略進度、補丁備忘或心得..."),
                        );
                        ui.add_space(6.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("儲存分類／評分／筆記").color(Color32::WHITE),
                                )
                                .fill(ACCENT_BLUE),
                            )
                            .clicked()
                        {
                            let cols = self.overview_collections_input.clone();
                            let rat = self.overview_rating_val;
                            let notes = self.overview_notes_input.clone();
                            let _ = self.save_overview_personal_fields(
                                &entry.meta_key,
                                &cols,
                                rat,
                                &notes,
                            );
                        }
                    });

                ui.add_space(10.0);

                // Card 2 (High frequency): Tags & Pure Offline Local Tag Acquisition
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::same(12.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            section_heading(
                                ui,
                                "標籤",
                                Some("「本地取得」僅離線比對本地整理清單、game_metadata.json 與封面索引，不發送網路請求"),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button("編輯標籤").clicked() {
                                    self.open_tag_modal(entry.meta_key.clone());
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("本地取得標籤").color(Color32::WHITE),
                                        )
                                        .fill(Color32::from_rgb(13, 148, 136)),
                                    )
                                    .clicked()
                                {
                                    let _ = self.acquire_local_tags_for_entry(&entry.meta_key);
                                }
                            });
                        });
                        ui.add_space(6.0);
                        let mut remove_tag: Option<String> = None;
                        let regular: Vec<&String> = entry
                            .tags
                            .iter()
                            .filter(|t| !t.eq_ignore_ascii_case(PLAYED_TAG))
                            .collect();
                        if regular.is_empty() {
                            ui.label(
                                RichText::new("尚無標籤")
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                for tag in regular {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(format!("#{tag} x"))
                                                    .size(11.5)
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(Color32::from_rgb(13, 148, 136))
                                            .rounding(Rounding::same(11.0)),
                                        )
                                        .on_hover_text("點擊移除此標籤")
                                        .clicked()
                                    {
                                        remove_tag = Some(tag.clone());
                                    }
                                }
                            });
                        }
                        if let Some(rm) = remove_tag {
                            if self.metadata_load_blocked {
                                self.status_toast =
                                    "啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定寫入"
                                        .to_string();
                            } else {
                                self.push_metadata_undo("移除標籤");
                                materialize_meta_from_entry(&mut self.metadata, entry);
                                let next: Vec<String> = entry
                                    .tags
                                    .iter()
                                    .filter(|t| !t.eq_ignore_ascii_case(&rm))
                                    .cloned()
                                    .collect();
                                match set_game_tags(&mut self.metadata, &entry.meta_key, next) {
                                    Ok(()) => {
                                        self.spawn_export_owned(false);
                                        self.rebuild_unified_library();
                                        self.status_toast = format!("已移除標籤 #{rm}");
                                    }
                                    Err(e) => {
                                        self.status_toast = format!("移除標籤失敗: {e}");
                                    }
                                }
                            }
                        }
                    });

                // Card 3 (High frequency when present): Cloud Patch Status
                if let Some(ref pinfo) = entry.patch_info {
                    if !pinfo.patch_status.is_empty()
                        || !pinfo.patch_urls.is_empty()
                        || !pinfo.version_notes.is_empty()
                    {
                        ui.add_space(10.0);
                        Frame::none()
                            .fill(BG_PANEL)
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(Margin::same(12.0))
                            .show(ui, |ui| {
                                section_heading(ui, "補丁狀態", None);
                                ui.add_space(4.0);
                                let status_label = if pinfo.patch_status.is_empty() {
                                    "待判定"
                                } else {
                                    pinfo.patch_status.as_str()
                                };
                                let badge_color = match status_label {
                                    "不需補丁" => Color32::from_rgb(74, 222, 128),
                                    "官方補丁" => Color32::from_rgb(96, 165, 250),
                                    "社群補丁（未驗證）" => Color32::from_rgb(251, 191, 36),
                                    "需要補丁（無可靠來源）" => Color32::from_rgb(248, 113, 113),
                                    _ => TEXT_MUTED,
                                };
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(status_label)
                                            .strong()
                                            .color(badge_color),
                                    );
                                    for (u_idx, url) in pinfo.patch_urls.iter().enumerate() {
                                        let host =
                                            url_host(url).unwrap_or_else(|| "外部".to_string());
                                        let lbl = if pinfo.patch_urls.len() == 1 {
                                            host
                                        } else {
                                            format!("來源 {} ({host})", u_idx + 1)
                                        };
                                        if ui
                                            .small_button(lbl)
                                            .on_hover_text(format!("開啟外部連結：{url}"))
                                            .clicked()
                                        {
                                            self.status_toast = Self::open_external_url(url);
                                        }
                                    }
                                });
                                if !pinfo.version_notes.is_empty() {
                                    ui.add_space(4.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&pinfo.version_notes)
                                                .size(12.0)
                                                .color(TEXT_MUTED),
                                        )
                                        .wrap(),
                                    );
                                }
                            });
                    }
                }

                // Broken path alert stays visible even when advanced section is collapsed
                if !caps.is_installed {
                    let broken_path = self
                        .metadata
                        .get(&entry.meta_key)
                        .map(|m| m.install_path.trim())
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned);
                    if let Some(bp) = broken_path {
                        ui.add_space(10.0);
                        Frame::none()
                            .fill(Color32::from_rgb(48, 34, 18))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(180, 83, 9)))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(Margin::same(12.0))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!("安裝路徑不存在：{bp}"))
                                        .size(12.0)
                                        .color(Color32::from_rgb(251, 191, 36)),
                                );
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("重新綁定資料夾")
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(ACCENT_BLUE),
                                        )
                                        .clicked()
                                    {
                                        self.bind_install_folder_for_entry(&entry.meta_key);
                                    }
                                    if ui.button("編輯資訊").clicked() {
                                        self.open_meta_modal(entry.meta_key.clone());
                                    }
                                });
                            });
                    }
                }

                ui.add_space(10.0);

                // Card 4 (Collapsible low-frequency technical & path fields)
                Frame::none()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::same(12.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let arrow = if self.detail_advanced_open {
                                "▼"
                            } else {
                                "▶"
                            };
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!("{arrow} 進階資訊"))
                                            .size(12.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                self.detail_advanced_open = !self.detail_advanced_open;
                            }
                            ui_help_hint(
                                ui,
                                "顯示條目鍵值、商店編號、上市日期、本機路徑與綁定管理",
                            );
                        });

                        if self.detail_advanced_open {
                            ui.add_space(8.0);
                            egui::Grid::new("overview_info_grid")
                                .num_columns(2)
                                .spacing(Vec2::new(18.0, 5.0))
                                .show(ui, |ui| {
                                    ui.label(RichText::new("條目鍵值").size(12.0).color(TEXT_MUTED));
                                    ui.label(
                                        RichText::new(&entry.meta_key)
                                            .size(12.0)
                                            .monospace()
                                            .color(TEXT_MAIN),
                                    );
                                    ui.end_row();

                                    ui.label(RichText::new("來源平台").size(12.0).color(TEXT_MUTED));
                                    ui.label(RichText::new(&entry.source).size(12.0).color(TEXT_MAIN));
                                    ui.end_row();

                                    if !entry.rj.is_empty() {
                                        ui.label(
                                            RichText::new("DLsite 編號").size(12.0).color(TEXT_MUTED),
                                        );
                                        ui.label(
                                            RichText::new(&entry.rj).size(12.0).color(STEAM_BLUE),
                                        );
                                        ui.end_row();
                                    }
                                    if !entry.ra.is_empty() {
                                        ui.label(
                                            RichText::new("072Project 編號")
                                                .size(12.0)
                                                .color(TEXT_MUTED),
                                        );
                                        ui.label(
                                            RichText::new(&entry.ra).size(12.0).color(STEAM_BLUE),
                                        );
                                        ui.end_row();
                                    }
                                    if !entry.steam_id.is_empty() {
                                        ui.label(
                                            RichText::new("Steam AppID").size(12.0).color(TEXT_MUTED),
                                        );
                                        ui.label(
                                            RichText::new(&entry.steam_id)
                                                .size(12.0)
                                                .color(STEAM_BLUE),
                                        );
                                        ui.end_row();
                                    }
                                    if !entry.release_date.is_empty() {
                                        ui.label(
                                            RichText::new("上市日期").size(12.0).color(TEXT_MUTED),
                                        );
                                        ui.label(
                                            RichText::new(&entry.release_date)
                                                .size(12.0)
                                                .color(TEXT_MAIN),
                                        );
                                        ui.end_row();
                                    }
                                    if entry.last_played_ts > 0 {
                                        let dt_str = Local
                                            .timestamp_opt(entry.last_played_ts as i64, 0)
                                            .single()
                                            .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                                            .unwrap_or_else(|| entry.last_played_ts.to_string());
                                        ui.label(
                                            RichText::new("最近遊玩").size(12.0).color(TEXT_MUTED),
                                        );
                                        ui.label(RichText::new(dt_str).size(12.0).color(TEXT_MAIN));
                                        ui.end_row();
                                    }
                                    if let Some(game) = entry.installed.as_ref() {
                                        ui.label(
                                            RichText::new("安裝資料夾").size(12.0).color(TEXT_MUTED),
                                        );
                                        ui.label(
                                            RichText::new(game.folder.display().to_string())
                                                .size(12.0)
                                                .color(TEXT_MAIN),
                                        );
                                        ui.end_row();

                                        let exe_disp = game
                                            .exe_path
                                            .as_ref()
                                            .map(|p| p.display().to_string())
                                            .unwrap_or_else(|| "未偵測／未指定".to_string());
                                        ui.label(
                                            RichText::new("啟動檔").size(12.0).color(TEXT_MUTED),
                                        );
                                        ui.label(
                                            RichText::new(exe_disp).size(12.0).color(TEXT_MUTED),
                                        );
                                        ui.end_row();

                                        ui.label(
                                            RichText::new("引擎／存檔").size(12.0).color(TEXT_MUTED),
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "{} ({} 個存檔)",
                                                game.engine_label,
                                                game.save_files.len()
                                            ))
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                        );
                                        ui.end_row();
                                    }
                                });

                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                if caps.is_installed {
                                    if ui.button("開啟資料夾").clicked() {
                                        self.open_game_folder_for_entry(&entry.meta_key);
                                    }
                                    if ui.button("指定啟動檔").clicked() {
                                        self.pick_exe_for_game(&entry.meta_key);
                                    }
                                    if ui.button("變更綁定資料夾").clicked() {
                                        self.bind_install_folder_for_entry(&entry.meta_key);
                                    }
                                    match &can_unbind {
                                        Ok(_) => {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("解除綁定")
                                                            .color(Color32::WHITE),
                                                    )
                                                    .fill(Color32::from_rgb(180, 83, 9)),
                                                )
                                                .clicked()
                                            {
                                                if let Err(e) = self
                                                    .unbind_install_folder_for_entry(
                                                        &entry.meta_key,
                                                    )
                                                {
                                                    self.status_toast = e;
                                                }
                                            }
                                        }
                                        Err(reason) => {
                                            ui.add_enabled(false, egui::Button::new("解除綁定"))
                                                .on_disabled_hover_text(reason);
                                        }
                                    }
                                } else {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("綁定本地資料夾")
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(ACCENT_BLUE),
                                        )
                                        .clicked()
                                    {
                                        self.bind_install_folder_for_entry(&entry.meta_key);
                                    }
                                    if ui.button("手動輸入路徑 / 編輯資訊").clicked() {
                                        self.open_meta_modal(entry.meta_key.clone());
                                    }
                                }
                            });
                        }
                    });
            });
    }

    pub(super) fn render_live_hook_tab(
        &mut self,
        ui: &mut egui::Ui,
        meta_key: &str,
        game: &GameEntry,
    ) {
        if let Some(uentry) = self.find_unified_entry(meta_key) {
            if let Err(e) = guard_action(uentry, GameAction::LiveHookCheat) {
                ui.label(RichText::new(format!("{e}")).color(DISABLED_TEXT));
                return;
            }
        }
        let supported = game.hook_supported;
        let target_norm = normalize_path_key(&game.folder);

        ScrollArea::vertical().show(ui, |ui| {
            Frame::none()
                .fill(if supported { BG_PANEL } else { DISABLED_BG })
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::same(12.0))
                .show(ui, |ui| {
                    section_heading(
                        ui,
                        "遊戲內即時外掛",
                        Some("支援遊戲中按 F10 或將滑鼠移到右上角呼出面板"),
                    );
                    ui.add_space(6.0);
                    let hook_txt = if game.hook_installed {
                        "狀態：已安裝（遊戲中按 F10 呼出）"
                    } else if supported {
                        "狀態：尚未安裝"
                    } else {
                        "此引擎不支援腳本注入外掛，請改用「存檔編輯」或「記憶體掃描」。"
                    };
                    ui.label(RichText::new(hook_txt).size(12.5).color(if supported {
                        TEXT_MAIN
                    } else {
                        DISABLED_TEXT
                    }));
                    ui.add_space(10.0);
                    ui.add_enabled_ui(supported, |ui| {
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("安裝 / 更新即時外掛").color(Color32::WHITE),
                                    )
                                    .fill(if supported {
                                        ACCENT_BLUE
                                    } else {
                                        DISABLED_BG
                                    }),
                                )
                                .clicked()
                            {
                                match install_live_hook(&game.folder, &game.name) {
                                    Ok((ok, msg)) => {
                                        self.status_toast = msg;
                                        if ok {
                                            let installed_now =
                                                is_live_hook_installed(&game.folder);
                                            for g in &mut self.installed_games {
                                                if normalize_path_key(&g.folder) == target_norm {
                                                    g.hook_installed = installed_now;
                                                }
                                            }
                                            self.live_bridge_dir =
                                                resolve_bridge_dir(&game.folder, &game.engine);
                                            self.last_live_poll =
                                                Instant::now() - Duration::from_secs(5);
                                            self.persist_library_cache_async();
                                            self.rebuild_unified_library();
                                        }
                                    }
                                    Err(e) => {
                                        self.status_toast = format!("安裝失敗: {e}");
                                    }
                                }
                            }
                            if ui
                                .add_enabled(
                                    game.hook_installed,
                                    egui::Button::new("移除外掛並還原"),
                                )
                                .clicked()
                            {
                                match uninstall_live_hook(&game.folder) {
                                    Ok((_, msg)) => {
                                        self.status_toast = msg;
                                        let installed_now = is_live_hook_installed(&game.folder);
                                        for g in &mut self.installed_games {
                                            if normalize_path_key(&g.folder) == target_norm {
                                                g.hook_installed = installed_now;
                                            }
                                        }
                                        self.live_bridge_dir =
                                            resolve_bridge_dir(&game.folder, &game.engine);
                                        self.live_state = None;
                                        self.persist_library_cache_async();
                                        self.rebuild_unified_library();
                                    }
                                    Err(e) => {
                                        self.status_toast = format!("移除失敗: {e}");
                                    }
                                }
                            }
                        });
                    });
                });

            ui.add_space(12.0);
            Frame::none()
                .fill(if supported { BG_PANEL } else { DISABLED_BG })
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::same(12.0))
                .show(ui, |ui| {
                    ui.add_enabled_ui(supported, |ui| {
                        section_heading(
                            ui,
                            "即時遠端橋接",
                            Some("遊戲執行中透過輕量檔案橋接即時套用指令"),
                        );
                        ui.add_space(6.0);
                        if !supported {
                            ui.label(
                                RichText::new("此遊戲引擎無法使用遠端腳本橋接")
                                    .color(DISABLED_TEXT),
                            );
                        } else {
                            match &self.live_state {
                                Some(st) if st.connected => {
                                    ui.label(
                                        RichText::new(format!(
                                            "已連線 ({:.1}s 前) | {}",
                                            st.age_sec, st.raw_summary
                                        ))
                                        .color(Color32::from_rgb(74, 222, 128)),
                                    );
                                }
                                Some(st) if st.pending => {
                                    ui.label(
                                        RichText::new("指令已送出，等待遊戲讀取...")
                                            .color(Color32::from_rgb(250, 204, 21)),
                                    );
                                }
                                _ => {
                                    ui.label(RichText::new("等待遊戲啟動並連線").color(TEXT_MUTED));
                                }
                            }
                        }

                        ui.add_space(10.0);
                        if game.engine == "Unity_Mono" {
                            ui.horizontal(|ui| {
                                ui.label("遊戲倍速 (Time.timeScale)：");
                                for spd in [0.5_f64, 1.0, 2.0, 3.0, 5.0] {
                                    if ui.button(format!("{spd}x")).clicked() {
                                        self.dispatch_live_cmd(
                                            game,
                                            json!({"action": "set_speed", "value": spd}),
                                            format!("已送出 Unity 遊戲倍速 = {spd}x"),
                                        );
                                    }
                                }
                                ui_help_hint(ui, "透過 BepInEx 5 輕量檔案橋接控制，每 0.5 秒同步");
                            });
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                if ui.button("立即寫入 PlayerPrefs").clicked() {
                                    self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "save_prefs"}),
                                        "已送出 PlayerPrefs.Save() 指令".to_string(),
                                    );
                                }
                                if ui.button("切換遊戲內面板 (F10)").clicked() {
                                    self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "toggle_ui"}),
                                        "已送出切換遊戲內面板指令".to_string(),
                                    );
                                }
                            });
                        } else {
                            ui.separator();
                            ui.add_space(6.0);
                            section_heading(ui, "資源與道具", None);
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label("設定金錢：");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.live_gold_input)
                                        .desired_width(120.0),
                                );
                                if ui.button("套用金錢").clicked() {
                                    if let Ok(val) = self.live_gold_input.trim().parse::<i64>() {
                                        self.dispatch_live_cmd(
                                            game,
                                            json!({"action": "set_gold", "value": val}),
                                            format!("已送出設定金錢 = {val} 指令"),
                                        );
                                    } else {
                                        self.status_toast = "金錢數值需為整數".to_string();
                                    }
                                }
                                if ui.button("全道具 x99").clicked() {
                                    self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "all_items", "value": 99}),
                                        "已送出全道具 x99 指令".to_string(),
                                    );
                                }
                            });

                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(6.0);
                            section_heading(ui, "倍率與倍速", None);
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label("經驗值倍率：");
                                for m in [1, 2, 5, 10, 50] {
                                    if ui.button(format!("{m}x")).clicked() {
                                        self.dispatch_live_cmd(
                                            game,
                                            json!({"action": "set_exp_mult", "value": m}),
                                            format!("已送出經驗倍率 = {m}x"),
                                        );
                                    }
                                }
                            });

                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label("金錢倍率：");
                                for m in [1, 2, 5, 10, 50] {
                                    if ui.button(format!("{m}x")).clicked() {
                                        self.dispatch_live_cmd(
                                            game,
                                            json!({"action": "set_gold_mult", "value": m}),
                                            format!("已送出金錢倍率 = {m}x"),
                                        );
                                    }
                                }
                            });

                            if matches!(game.engine.as_str(), "RMMZ" | "RMMV") {
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("遊戲倍速 (NW.js)：");
                                    for spd in [1, 2, 3, 5] {
                                        if ui.button(format!("{spd}x")).clicked() {
                                            self.dispatch_live_cmd(
                                                game,
                                                json!({"action": "set_speed", "value": spd}),
                                                format!("已送出遊戲倍速 = {spd}x"),
                                            );
                                        }
                                    }
                                });
                            }

                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(6.0);
                            section_heading(ui, "狀態開關", None);
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .checkbox(&mut self.live_god_mode, "無敵模式 (God Mode)")
                                    .changed()
                                {
                                    let next = self.live_god_mode;
                                    if !self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "god_mode", "value": next}),
                                        format!(
                                            "已切換無敵模式: {}",
                                            if next { "開" } else { "關" }
                                        ),
                                    ) {
                                        self.live_god_mode = !next;
                                    }
                                }
                                if ui
                                    .checkbox(&mut self.live_no_clip, "穿牆模式 (No-Clip)")
                                    .changed()
                                {
                                    let next = self.live_no_clip;
                                    if !self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "no_clip", "value": next}),
                                        format!(
                                            "已切換穿牆模式: {}",
                                            if next { "開" } else { "關" }
                                        ),
                                    ) {
                                        self.live_no_clip = !next;
                                    }
                                }
                                if ui
                                    .checkbox(&mut self.live_no_encounter, "關閉遇敵")
                                    .changed()
                                {
                                    let next = self.live_no_encounter;
                                    if !self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "no_encounter", "value": next}),
                                        format!(
                                            "已切換關閉遇敵: {}",
                                            if next { "開" } else { "關" }
                                        ),
                                    ) {
                                        self.live_no_encounter = !next;
                                    }
                                }
                                if ui.button("全隊滿血滿魔").clicked() {
                                    self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "heal_all"}),
                                        "已送出全隊滿血滿魔指令".to_string(),
                                    );
                                }
                            });

                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(6.0);
                            section_heading(ui, "進階變數 / 開關", None);
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label("變數 #");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.live_var_id_input)
                                        .desired_width(54.0),
                                );
                                ui.label("值:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.live_var_val_input)
                                        .desired_width(72.0),
                                );
                                if ui.button("送出變數").clicked() {
                                    if let (Ok(vid), Ok(vval)) = (
                                        self.live_var_id_input.trim().parse::<i64>(),
                                        self.live_var_val_input.trim().parse::<i64>(),
                                    ) {
                                        self.dispatch_live_cmd(
                                            game,
                                            json!({"action": "set_var", "id": vid, "value": vval}),
                                            format!("已送出即時修改變數 #{vid} = {vval}"),
                                        );
                                    } else {
                                        self.status_toast = "變數 ID 與數值需為整數".to_string();
                                    }
                                }
                                ui.separator();
                                ui.label("開關 #");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.live_sw_id_input)
                                        .desired_width(54.0),
                                );
                                ui.checkbox(&mut self.live_sw_val, "ON");
                                if ui.button("送出開關").clicked() {
                                    if let Ok(sid) = self.live_sw_id_input.trim().parse::<i64>() {
                                        let sw_val = self.live_sw_val;
                                        self.dispatch_live_cmd(
                                        game,
                                        json!({"action": "set_switch", "id": sid, "value": sw_val}),
                                        format!(
                                            "已送出即時切換開關 #{sid} -> {}",
                                            if sw_val { "ON" } else { "OFF" }
                                        ),
                                    );
                                    } else {
                                        self.status_toast = "開關 ID 需為整數".to_string();
                                    }
                                }
                            });
                        }
                    });
                });
        });
    }

    pub(super) fn dispatch_live_cmd(
        &mut self,
        game: &GameEntry,
        cmd: serde_json::Value,
        ok_msg: String,
    ) -> bool {
        if let Some(sel_key) = self.selected_meta_key.as_deref() {
            if let Some(uentry) = self.find_unified_entry(sel_key) {
                if let Err(e) = guard_action(uentry, GameAction::LiveHookCheat) {
                    self.status_toast = format!("{e}");
                    return false;
                }
            }
        }
        if !game.folder.is_dir() {
            self.status_toast = "找不到遊戲安裝資料夾".to_string();
            return false;
        }
        match send_live_command(&game.folder, &game.engine, &cmd) {
            Ok(true) => {
                self.status_toast = ok_msg;
                true
            }
            Ok(false) => {
                self.status_toast = "此遊戲引擎不支援遠端指令或尚未找到橋接目錄".to_string();
                false
            }
            Err(e) => {
                self.status_toast = format!("傳送即時指令失敗: {e}");
                false
            }
        }
    }
}
