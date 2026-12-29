//! Cover, metadata, tag, and batch edit modals.

use super::*;

impl CheatGuiApp {
    pub(in crate::gui) fn render_cover_modal(&mut self, ctx: &egui::Context) {
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut applied_cover: Option<(String, PathBuf)> = None;
        let bg_tx = self.bg_tx.clone();

        if let Some(modal) = self.cover_modal.as_mut() {
            let title_src = if modal.folder_display.is_empty() {
                modal.meta_key.as_str()
            } else {
                modal.folder_display.as_str()
            };
            let short_name = truncate_chars(title_src, 26);
            egui::Window::new(format!("更換封面 — {short_name}"))
                .id(egui::Id::new("cover_modal_win"))
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(480.0);
                    ui.horizontal(|ui| {
                        if ui.button("從剪貼簿讀取").clicked() {
                            modal.status_msg = "⏳ 正在背景讀取剪貼簿...".to_string();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            thread::spawn(move || {
                                let result = grab_image_from_clipboard()
                                    .map(|(img, desc)| (img, format!("✅ 已讀取{desc}")))
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::CoverPreviewReady {
                                    meta_key: mkey,
                                    result,
                                });
                                rctx.request_repaint();
                            });
                        }
                        if ui.button("選擇本機圖片...").clicked() {
                            if let Some(p) = rfd::FileDialog::new()
                                .add_filter("Images", &["png", "jpg", "jpeg", "webp", "bmp"])
                                .pick_file()
                            {
                                match set_custom_cover_from_file(&modal.meta_key, &p) {
                                    Ok(dst) => {
                                        applied_cover = Some((modal.meta_key.clone(), dst));
                                        close_modal = true;
                                    }
                                    Err(e) => modal.status_msg = format!("❌ {e}"),
                                }
                            }
                        }
                    });

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("編號：");
                        let code_resp = ui.add(
                            egui::TextEdit::singleline(&mut modal.code_input)
                                .hint_text("RJ / VJ / RA / Steam ID 或貼上網址")
                                .desired_width(210.0),
                        );
                        if code_resp.changed() && has_extra_url_or_noise(&modal.code_input) {
                            let clean = extract_any_store_code(&modal.code_input);
                            if !clean.is_empty() {
                                modal.code_input = clean;
                            }
                        }
                        if ui.button("抓取預覽圖").clicked() {
                            let clean = extract_any_store_code(&modal.code_input);
                            if !clean.is_empty() {
                                modal.code_input = clean;
                            }
                            let code = modal.code_input.trim().to_ascii_uppercase();
                            modal.status_msg = format!("⏳ 正在背景抓取 {code} 預覽圖...");
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            thread::spawn(move || {
                                let result = fetch_cover_image_by_code(&code)
                                    .map(|img| {
                                        (
                                            img,
                                            format!("✅ 已抓取 {code} 第一個預覽圖，點擊下方套用"),
                                        )
                                    })
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::CoverPreviewReady {
                                    meta_key: mkey,
                                    result,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("網址：");
                        ui.add(
                            egui::TextEdit::singleline(&mut modal.url_input)
                                .hint_text("貼上圖片網址 / DLsite 作品頁 / Steam 商店頁")
                                .desired_width(320.0),
                        );
                        if ui.button("下載預覽").clicked() {
                            let url = modal.url_input.clone();
                            modal.status_msg = "⏳ 正在背景下載圖片預覽...".to_string();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            thread::spawn(move || {
                                let result = fetch_cover_image_from_url(&url)
                                    .map(|img| (img, "✅ 下載成功，點擊下方套用".to_string()))
                                    .map_err(|e| format!("❌ {e}"));
                                let _ = tx.send(BgEvent::CoverPreviewReady {
                                    meta_key: mkey,
                                    result,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });

                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(&modal.status_msg)
                            .size(12.0)
                            .color(toast_color(&modal.status_msg)),
                    );

                    if let Some(tex) = &modal.preview_tex {
                        ui.add_space(6.0);
                        let sz = Vec2::new(320.0, 200.0);
                        let uv = aspect_cover_uv(tex.size_vec2(), sz);
                        ui.add(
                            egui::Image::new((tex.id(), sz))
                                .uv(uv)
                                .rounding(Rounding::same(6.0)),
                        );
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if let Some(img) = &modal.pending_img {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("套用為封面").color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(22, 163, 74)),
                                )
                                .clicked()
                            {
                                match set_custom_cover_from_image(&modal.meta_key, img) {
                                    Ok(dst) => {
                                        applied_cover = Some((modal.meta_key.clone(), dst));
                                        close_modal = true;
                                    }
                                    Err(e) => modal.status_msg = format!("❌ 儲存失敗: {e}"),
                                }
                            }
                        }
                        if ui.button("關閉").clicked() {
                            close_modal = true;
                        }
                    });
                });
        }

        if let Some((mkey, dst)) = applied_cover {
            let mut warn_msg: Option<String> = None;
            if !self.metadata_load_blocked {
                self.push_metadata_undo("更換封面");
                if let Some(uentry) = self.find_unified_entry(&mkey).cloned() {
                    let meta_entry = materialize_meta_from_entry(&mut self.metadata, &uentry);
                    if let Some(fname) = dst.file_name().and_then(|s| s.to_str()) {
                        meta_entry.custom_cover = fname.to_string();
                    }
                    if let Err(e) = self.persist_metadata() {
                        warn_msg = Some(format!("⚠ 封面已儲存，但更新清單失敗: {e}"));
                    }
                } else if let Some(meta_entry) = self.metadata.get_mut(&mkey) {
                    if let Some(fname) = dst.file_name().and_then(|s| s.to_str()) {
                        meta_entry.custom_cover = fname.to_string();
                    }
                    if let Err(e) = self.persist_metadata() {
                        warn_msg = Some(format!("⚠ 封面已儲存，但更新清單失敗: {e}"));
                    }
                } else {
                    warn_msg = Some(
                        "⚠ 封面已儲存，但遊戲清單已重整且找不到對應條目（未寫入中繼資料）"
                            .to_string(),
                    );
                }
            }
            self.invalidate_cover(&mkey, dst);
            self.rebuild_unified_library();
            let disp = self
                .find_unified_entry(&mkey)
                .map(|e| e.display_name.clone())
                .unwrap_or_else(|| get_game_display_info(&mkey, &self.metadata).0);
            self.status_toast = warn_msg.unwrap_or_else(|| format!("✅ 已更新「{disp}」封面"));
        }
        if close_modal {
            if let Some(mut modal) = self.cover_modal.take() {
                if let Some(old) = modal.preview_tex.take() {
                    self.retired_textures.push((3, old));
                }
            }
        }
    }

    pub(in crate::gui) fn render_meta_modal(&mut self, ctx: &egui::Context) {
        struct MetaSaveReq {
            meta_key: String,
            display_name: String,
            rj_code: String,
            ra_code: String,
            steam_id: String,
            release_date: String,
            source: String,
            collections_input: String,
            rating_val: Option<u8>,
            notes_input: String,
            install_path_input: String,
            exe_path_input: String,
            use_locale_emulator: bool,
            launch_args_input: String,
        }

        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut save_req: Option<MetaSaveReq> = None;
        let mut full_fetch_req: Option<(String, String, String, String)> = None;
        let mut local_tags_req: Option<String> = None;
        let mut unbind_req: Option<String> = None;
        let is_fetching = self.is_full_fetching;
        let bg_tx = self.bg_tx.clone();
        let lib_roots = self.library_roots.clone();

        if let Some(modal) = self.meta_modal.as_mut() {
            egui::Window::new("編輯遊戲資訊與來源")
                .id(egui::Id::new("meta_modal_win"))
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(540.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "識別鍵：{}  |  資料夾：{}",
                                modal.meta_key, modal.folder_display
                            ))
                            .size(12.0)
                            .color(TEXT_MUTED),
                        )
                        .truncate(),
                    );
                    ui.add_space(6.0);
                    let mut rj_changed = false;
                    let mut ra_changed = false;
                    let mut steam_changed = false;
                    let lbl_w = 98.0;
                    let field_w = 260.0;
                    let full_field_w = 400.0;
                    let btn_w = 132.0;
                    let row_h = 25.0;

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("顯示名稱："));
                        ui.add_sized(
                            [full_field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.display_name)
                                .vertical_align(Align::Center),
                        );
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("RJ / VJ 編號："));
                        let rj_resp = ui.add_sized(
                            [field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.rj_code)
                                .hint_text("RJ399541 或貼上 DLsite 網址")
                                .vertical_align(Align::Center),
                        );
                        rj_changed = rj_resp.changed();
                        if ui
                            .add(
                                egui::Button::new("DLsite 抓標題")
                                    .min_size(Vec2::new(btn_w, row_h)),
                            )
                            .clicked()
                        {
                            let clean = normalize_rj_code(&modal.rj_code);
                            if !clean.is_empty() {
                                modal.rj_code = clean;
                            }
                            let rj = modal.rj_code.clone();
                            let need_rd = modal.release_date.trim().is_empty();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = "⏳ 正在背景從 DLsite 抓取標題...".to_string();
                            thread::spawn(move || {
                                let (title, rd) =
                                    fetch_dlsite_title_release_by_rj(&rj).unwrap_or((None, None));
                                let release_date = if need_rd { rd } else { None };
                                let status = if title.is_some() || release_date.is_some() {
                                    "✅ 已從 DLsite 抓回繁中/日文標題".to_string()
                                } else {
                                    "⚠ 無法從 DLsite 抓取標題，請檢查 RJ 編號".to_string()
                                };
                                let _ = tx.send(BgEvent::MetaFieldFetched {
                                    meta_key: mkey,
                                    title,
                                    release_date,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("RA 編號："));
                        let ra_resp = ui.add_sized(
                            [field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.ra_code)
                                .hint_text("RA25069898 或貼上 072 網址")
                                .vertical_align(Align::Center),
                        );
                        ra_changed = ra_resp.changed();
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("Steam ID："));
                        let steam_resp = ui.add_sized(
                            [field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.steam_id)
                                .hint_text("AppID 或貼上 Steam 網址")
                                .vertical_align(Align::Center),
                        );
                        steam_changed = steam_resp.changed();
                        if ui
                            .add(
                                egui::Button::new("Steam 抓標題").min_size(Vec2::new(btn_w, row_h)),
                            )
                            .clicked()
                        {
                            let clean = normalize_steam_id(&modal.steam_id);
                            if !clean.is_empty() {
                                modal.steam_id = clean;
                            }
                            let sid = modal.steam_id.clone();
                            let rj = modal.rj_code.clone();
                            let ra = modal.ra_code.clone();
                            let need_rd = modal.release_date.trim().is_empty();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = "⏳ 正在背景從 Steam 抓取標題...".to_string();
                            thread::spawn(move || {
                                let (title, steam_rd) =
                                    fetch_steam_title_release_by_id(&sid).unwrap_or((None, None));
                                let release_date =
                                    if need_rd && (title.is_some() || steam_rd.is_some()) {
                                        if !rj.is_empty() || !ra.is_empty() {
                                            fetch_release_date_with_source(&rj, &ra, "")
                                                .map(|(d, _)| d)
                                                .or(steam_rd)
                                        } else {
                                            steam_rd
                                        }
                                    } else {
                                        None
                                    };
                                let status = if title.is_some() {
                                    "✅ 已從 Steam 抓回繁中/官方標題".to_string()
                                } else {
                                    "⚠ 無法從 Steam 抓取標題，請檢查 AppID".to_string()
                                };
                                let _ = tx.send(BgEvent::MetaFieldFetched {
                                    meta_key: mkey,
                                    title,
                                    release_date,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("上市日期："));
                        ui.add_sized(
                            [field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.release_date)
                                .hint_text("YYYY-MM-DD，例如 2024-05-18")
                                .vertical_align(Align::Center),
                        );
                        if ui
                            .add(
                                egui::Button::new("抓商店上市日").min_size(Vec2::new(btn_w, row_h)),
                            )
                            .on_hover_text("多平台優先順序：DLsite > 072Project > Steam")
                            .clicked()
                        {
                            let rj = modal.rj_code.clone();
                            let ra = modal.ra_code.clone();
                            let sid = modal.steam_id.clone();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = "⏳ 正在背景查詢商店上市日期...".to_string();
                            thread::spawn(move || {
                                let (release_date, status) = match fetch_release_date_with_source(
                                    &rj, &ra, &sid,
                                ) {
                                    Some((d, src)) => (
                                        Some(d.clone()),
                                        format!("✅ 已從 {src} 抓回上市日期：{d}"),
                                    ),
                                    None => (
                                        None,
                                        "⚠ 無法從商店取得上市日期（請確認 RJ / RA / Steam 編號）"
                                            .to_string(),
                                    ),
                                };
                                let _ = tx.send(BgEvent::MetaFieldFetched {
                                    meta_key: mkey,
                                    title: None,
                                    release_date,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });
                    auto_extract_store_inputs(
                        &mut modal.rj_code,
                        &mut modal.ra_code,
                        &mut modal.steam_id,
                        &mut modal.status_msg,
                        rj_changed,
                        ra_changed,
                        steam_changed,
                    );
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("遊戲來源："));
                        for opt in ["自動", "DLsite", "Steam", "072", "其他"] {
                            let active = modal.source == opt;
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(opt).size(12.0).color(if active {
                                            Color32::WHITE
                                        } else {
                                            TEXT_MUTED
                                        }),
                                    )
                                    .fill(if active {
                                        Color32::from_rgb(79, 70, 229)
                                    } else {
                                        BG_CARD
                                    }),
                                )
                                .clicked()
                            {
                                modal.source = opt.to_string();
                            }
                        }
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("收藏分類："));
                        ui.add_sized(
                            [full_field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.collections_input)
                                .hint_text("以逗號分隔，例如：最愛, 本週待玩")
                                .vertical_align(Align::Center),
                        );
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("個人評分："));
                        let none_active = modal.rating_val.is_none();
                        if ui
                            .add(
                                egui::Button::new(RichText::new("未評分").size(12.0).color(
                                    if none_active {
                                        Color32::WHITE
                                    } else {
                                        TEXT_MUTED
                                    },
                                ))
                                .fill(if none_active {
                                    ACCENT_BLUE
                                } else {
                                    BG_CARD
                                }),
                            )
                            .clicked()
                        {
                            modal.rating_val = None;
                        }
                        for star in 1u8..=5u8 {
                            let active = modal.rating_val == Some(star);
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!("★ {star}")).size(12.0).color(
                                            if active { Color32::WHITE } else { PLAYED_GOLD },
                                        ),
                                    )
                                    .fill(if active {
                                        Color32::from_rgb(180, 83, 9)
                                    } else {
                                        BG_CARD
                                    }),
                                )
                                .clicked()
                            {
                                modal.rating_val = Some(star);
                            }
                        }
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("安裝資料夾："));
                        ui.add_sized(
                            [field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.install_path_input)
                                .hint_text("本地遊戲資料夾完整路徑（可留空）")
                                .vertical_align(Align::Center),
                        );
                        if ui.button("瀏覽...").clicked() {
                            if let Some(dir) = rfd::FileDialog::new()
                                .set_title("選擇本地安裝資料夾")
                                .pick_folder()
                            {
                                modal.install_path_input = dir.display().to_string();
                            }
                        }
                        let inst_trimmed = modal.install_path_input.trim();
                        if !inst_trimmed.is_empty() {
                            let inst_path = Path::new(inst_trimmed);
                            let inside_auto =
                                Self::is_folder_inside_library_roots(inst_path, &lib_roots)
                                    && detect_single_game(inst_path).engine != "Unknown";
                            if ui
                                .add_enabled(!inside_auto, egui::Button::new("解除"))
                                .on_disabled_hover_text(
                                    "此資料夾位於遊戲庫根目錄下，無法手動解除綁定",
                                )
                                .clicked()
                            {
                                unbind_req = Some(modal.meta_key.clone());
                            }
                        }
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("執行檔路徑："));
                        ui.add_sized(
                            [field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.exe_path_input)
                                .hint_text("指定啟動 .exe 完整路徑（可留空自動偵測）")
                                .vertical_align(Align::Center),
                        );
                        if ui.button("選擇 EXE...").clicked() {
                            let mut dlg = rfd::FileDialog::new()
                                .set_title("選擇遊戲主執行檔")
                                .add_filter("Executable", &["exe"]);
                            let inst_dir = Path::new(modal.install_path_input.trim());
                            if inst_dir.is_dir() {
                                dlg = dlg.set_directory(inst_dir);
                            }
                            if let Some(exe) = dlg.pick_file() {
                                modal.exe_path_input = exe.display().to_string();
                            }
                        }
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("啟動參數："));
                        ui.add_sized(
                            [field_w, row_h],
                            egui::TextEdit::singleline(&mut modal.launch_args_input)
                                .hint_text("例：-popupwindow \"--lang=ja\"（可留空）")
                                .vertical_align(Align::Center),
                        );
                        ui_help_hint(
                            ui,
                            "支援雙引號與反斜線跳脫空白，直接以參數陣列傳遞給執行檔（不經過 cmd/shell）。",
                        );
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("區域轉碼："));
                        ui.checkbox(&mut modal.use_locale_emulator, "以 Locale Emulator 啟動");
                        ui_help_hint(
                            ui,
                            "開啟後點擊「啟動遊戲」會透過「資料庫」中設定的 LEProc.exe 啟動。",
                        );
                    });
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.add_sized([lbl_w, row_h], egui::Label::new("個人筆記："));
                        ui.add_sized(
                            [full_field_w, 54.0],
                            egui::TextEdit::multiline(&mut modal.notes_input)
                                .desired_rows(2)
                                .hint_text("備註、攻略提示或存檔說明..."),
                        );
                    });

                    if !modal.status_msg.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&modal.status_msg)
                                .size(12.0)
                                .color(toast_color(&modal.status_msg)),
                        );
                    }

                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button("本地取得標籤")
                            .on_hover_text("100% 離線比對本地整理清單、metadata 與封面索引")
                            .clicked()
                        {
                            local_tags_req = Some(modal.meta_key.clone());
                        }
                        let fetch_all_btn = egui::Button::new(
                            RichText::new(if is_fetching {
                                "抓取中..."
                            } else {
                                "一鍵抓全部"
                            })
                            .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(13, 148, 136));
                        if ui
                            .add_enabled(!is_fetching, fetch_all_btn)
                            .on_hover_text("以 DLsite 為主一鍵抓取標題、標籤、封面與上市日")
                            .clicked()
                        {
                            full_fetch_req = Some((
                                modal.meta_key.clone(),
                                modal.rj_code.clone(),
                                modal.ra_code.clone(),
                                modal.steam_id.clone(),
                            ));
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new("儲存").color(Color32::WHITE))
                                    .fill(ACCENT_BLUE),
                            )
                            .clicked()
                        {
                            save_req = Some(MetaSaveReq {
                                meta_key: modal.meta_key.clone(),
                                display_name: modal.display_name.clone(),
                                rj_code: modal.rj_code.clone(),
                                ra_code: modal.ra_code.clone(),
                                steam_id: modal.steam_id.clone(),
                                release_date: modal.release_date.clone(),
                                source: modal.source.clone(),
                                collections_input: modal.collections_input.clone(),
                                rating_val: modal.rating_val,
                                notes_input: modal.notes_input.clone(),
                                install_path_input: modal.install_path_input.clone(),
                                exe_path_input: modal.exe_path_input.clone(),
                                use_locale_emulator: modal.use_locale_emulator,
                                launch_args_input: modal.launch_args_input.clone(),
                            });
                            close_modal = true;
                        }
                        if ui.button("取消").clicked() {
                            close_modal = true;
                        }
                    });
                });
        }

        if let Some(mkey) = unbind_req {
            match self.unbind_install_folder_for_entry(&mkey) {
                Ok(()) => {
                    if let Some(m) = self.meta_modal.as_mut() {
                        if m.meta_key == mkey {
                            m.install_path_input.clear();
                            m.exe_path_input.clear();
                            m.status_msg = "🔓 已解除本地安裝綁定".to_string();
                        }
                    }
                }
                Err(e) => {
                    if let Some(m) = self.meta_modal.as_mut() {
                        if m.meta_key == mkey {
                            m.status_msg = format!("⚠ {e}");
                        }
                    }
                }
            }
        }

        if let Some(mkey) = local_tags_req {
            match self.acquire_local_tags_for_entry(&mkey) {
                Ok(cnt) => {
                    let msg = self.status_toast.clone();
                    let updated_entry = self.find_unified_entry(&mkey).cloned();
                    if let Some(m) = self.meta_modal.as_mut() {
                        if m.meta_key == mkey {
                            if let Some(u) = updated_entry {
                                if m.rj_code.trim().is_empty() && !u.rj.is_empty() {
                                    m.rj_code = u.rj;
                                }
                                if m.ra_code.trim().is_empty() && !u.ra.is_empty() {
                                    m.ra_code = u.ra;
                                }
                                if m.steam_id.trim().is_empty() && !u.steam_id.is_empty() {
                                    m.steam_id = u.steam_id;
                                }
                            }
                            m.status_msg = if cnt > 0 {
                                msg
                            } else {
                                "ℹ 本地未發現新標籤（已比對整理清單／metadata／封面索引）"
                                    .to_string()
                            };
                        }
                    }
                }
                Err(e) => {
                    if let Some(m) = self.meta_modal.as_mut() {
                        if m.meta_key == mkey {
                            m.status_msg = format!("❌ {e}");
                        }
                    }
                }
            }
        }

        if let Some((mkey, rj, ra, sid)) = full_fetch_req {
            self.start_full_store_fetch(ctx, mkey, rj, ra, sid);
        }

        if let Some(req) = save_req {
            match self.apply_meta_modal_save(
                &req.meta_key,
                &req.display_name,
                &req.rj_code,
                &req.ra_code,
                &req.steam_id,
                &req.release_date,
                &req.source,
                &req.collections_input,
                req.rating_val,
                &req.notes_input,
                &req.install_path_input,
                &req.exe_path_input,
                req.use_locale_emulator,
                &req.launch_args_input,
            ) {
                Ok(msg) => {
                    self.status_toast = msg;
                }
                Err(err) => {
                    self.status_toast = err.clone();
                    if let Some(m) = self.meta_modal.as_mut() {
                        m.status_msg = err;
                    }
                    close_modal = false;
                }
            }
        }
        if close_modal {
            self.meta_modal = None;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::gui) fn apply_meta_modal_save(
        &mut self,
        meta_key: &str,
        display_name: &str,
        rj_code: &str,
        ra_code: &str,
        steam_id: &str,
        release_date: &str,
        source: &str,
        collections_input: &str,
        rating_val: Option<u8>,
        notes_input: &str,
        install_path_input: &str,
        exe_path_input: &str,
        use_locale_emulator: bool,
        launch_args_input: &str,
    ) -> Result<String, String> {
        if self.metadata_load_blocked {
            return Err(
                "❌ 啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定寫入".to_string(),
            );
        }
        let uentry_opt = self.find_unified_entry(meta_key).cloned();
        if uentry_opt.is_none() && !self.metadata.contains_key(meta_key) {
            return Err(
                "⚠ 遊戲清單已重整，找不到對應條目（可能已被背景掃描合併），請重新開啟編輯視窗"
                    .to_string(),
            );
        }

        let prev_inst = uentry_opt
            .as_ref()
            .and_then(|e| {
                e.installed
                    .as_ref()
                    .map(|g| g.folder.to_string_lossy().into_owned())
            })
            .or_else(|| {
                self.metadata
                    .get(meta_key)
                    .map(|m| m.install_path.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default();
        let new_inst = install_path_input.trim().to_string();
        let new_exe = exe_path_input.trim().to_string();
        let prev_norm = normalize_path_key(Path::new(&prev_inst));
        let new_norm = normalize_path_key(Path::new(&new_inst));

        // Refuse overriding install_path on auto-scanned library_roots entries
        if let Some(auto_ig) = uentry_opt
            .as_ref()
            .and_then(|u| u.installed.as_ref())
            .filter(|ig| {
                Self::is_folder_inside_library_roots(&ig.folder, &self.library_roots)
                    && detect_single_game(&ig.folder).engine != "Unknown"
            })
        {
            if new_inst.is_empty() || new_norm != normalize_path_key(&auto_ig.folder) {
                return Err("⚠ 此遊戲位於遊戲庫根目錄下，無法手動覆寫安裝路徑".to_string());
            }
        }

        // Validate exe_path early before mutating any install binding or metadata
        if !new_inst.is_empty() && !new_exe.is_empty() {
            let inst_p = Path::new(&new_inst);
            if inst_p.is_dir() {
                let exe_abs = if Path::new(&new_exe).is_absolute() {
                    PathBuf::from(&new_exe)
                } else {
                    inst_p.join(&new_exe)
                };
                if !exe_abs.is_file() {
                    return Err(format!(
                        "❌ 找不到指定的執行檔（未套用變更）：{}",
                        exe_abs.display()
                    ));
                }
            }
        }

        let mut bind_warning: Option<String> = None;
        if new_inst.is_empty() {
            if !prev_inst.is_empty() {
                if Self::is_folder_inside_library_roots(Path::new(&prev_inst), &self.library_roots)
                    && detect_single_game(Path::new(&prev_inst)).engine != "Unknown"
                {
                    bind_warning = Some(
                        "⚠ 原安裝資料夾位於遊戲庫根目錄下，已保留自動偵測狀態（僅儲存其他欄位）"
                            .to_string(),
                    );
                } else {
                    if self.selected_meta_key.as_deref() == Some(meta_key) && self.save_dirty {
                        return Err(
                            "⚠ 目前存檔編輯器有未寫入的修改，請先儲存或捨棄變更後再解除綁定"
                                .to_string(),
                        );
                    }
                    if !Self::is_folder_inside_library_roots(
                        Path::new(&prev_inst),
                        &self.library_roots,
                    ) {
                        #[cfg(not(test))]
                        let _ = remove_extra_game_folder(Path::new(&prev_inst));
                        #[cfg(test)]
                        if !self.test_skip_disk_io {
                            let _ = remove_extra_game_folder(Path::new(&prev_inst));
                        }
                    }
                    if let Some(m) = self.metadata.get_mut(meta_key) {
                        clear_install_binding_fields(m);
                    }
                    self.installed_games
                        .retain(|g| normalize_path_key(&g.folder) != prev_norm);
                    if self.selected_meta_key.as_deref() == Some(meta_key) {
                        self.teardown_active_game_session();
                        self.detail_tab = DetailTab::Overview;
                    }
                }
            }
        } else {
            let inst_p = PathBuf::from(&new_inst);
            if new_norm.is_empty() {
                return Err("⚠ 無效的安裝資料夾路徑".to_string());
            }
            if [
                normalize_path_key(&app_root()),
                normalize_path_key(&sync_dir()),
            ]
            .contains(&new_norm)
                || self
                    .library_roots
                    .iter()
                    .any(|r| normalize_path_key(r) == new_norm)
            {
                return Err("⚠ 不可將整個遊戲庫根目錄或程式根目錄綁定為單一遊戲".to_string());
            }
            if let Some(conflict) = self.unified_games.iter().find(|other| {
                if other.meta_key == meta_key {
                    return false;
                }
                other
                    .installed
                    .as_ref()
                    .is_some_and(|g| normalize_path_key(&g.folder) == new_norm)
                    || self
                        .metadata
                        .get(&other.meta_key)
                        .map(|m| m.install_path.trim())
                        .filter(|s| !s.is_empty())
                        .is_some_and(|p| normalize_path_key(Path::new(p)) == new_norm)
            }) {
                return Err(format!("⚠ 此資料夾已綁定至「{}」", conflict.display_name));
            }

            if inst_p.is_dir() {
                if prev_norm != new_norm {
                    self.bind_install_folder_in_memory(meta_key, inst_p)?;
                    if self.selected_meta_key.as_deref() == Some(meta_key) {
                        self.teardown_active_game_session();
                    }
                }
            } else {
                if !prev_inst.is_empty()
                    && !Self::is_folder_inside_library_roots(
                        Path::new(&prev_inst),
                        &self.library_roots,
                    )
                {
                    #[cfg(not(test))]
                    let _ = remove_extra_game_folder(Path::new(&prev_inst));
                    #[cfg(test)]
                    if !self.test_skip_disk_io {
                        let _ = remove_extra_game_folder(Path::new(&prev_inst));
                    }
                    self.installed_games
                        .retain(|g| normalize_path_key(&g.folder) != prev_norm);
                    if self.selected_meta_key.as_deref() == Some(meta_key) {
                        self.teardown_active_game_session();
                        self.detail_tab = DetailTab::Overview;
                    }
                }
                bind_warning = Some(format!(
                    "⚠ 已儲存設定，但安裝路徑不存在於本機（狀態維持未安裝）：{}",
                    inst_p.display()
                ));
            }
        }

        self.push_metadata_undo("編輯遊戲資訊");
        let refreshed_uentry = self.find_unified_entry(meta_key).cloned();
        let meta_entry = if let Some(u) = refreshed_uentry.as_ref().or(uentry_opt.as_ref()) {
            materialize_meta_from_entry(&mut self.metadata, u)
        } else {
            self.metadata.entry(meta_key.to_string()).or_default()
        };
        meta_entry.display_name = display_name.trim().to_string();
        let clean_rj = normalize_rj_code(rj_code);
        meta_entry.rj = if !clean_rj.is_empty() {
            clean_rj
        } else if rj_code.contains("://") {
            String::new()
        } else {
            rj_code.trim().to_ascii_uppercase()
        };
        let clean_ra = normalize_ra_code(ra_code);
        meta_entry.ra = if !clean_ra.is_empty() {
            clean_ra
        } else if ra_code.contains("://") {
            String::new()
        } else {
            ra_code.trim().to_ascii_uppercase()
        };
        meta_entry.steam_id = normalize_steam_id(steam_id);
        meta_entry.release_date = normalize_release_date(release_date);
        let trimmed_src = source.trim();
        meta_entry.source = if trimmed_src == "自動" {
            String::new()
        } else {
            trimmed_src.to_string()
        };
        meta_entry.collections = normalize_collections(
            collections_input
                .split([',', '，', ';', '；'])
                .map(|s| s.to_string()),
        );
        meta_entry.rating = normalize_rating(rating_val);
        meta_entry.notes = notes_input.trim().to_string();
        meta_entry.use_locale_emulator = use_locale_emulator;
        meta_entry.launch_args = launch_args_input.trim().to_string();

        if !new_inst.is_empty() {
            let inst_p = Path::new(&new_inst);
            if !inst_p.is_dir() {
                meta_entry.install_path = new_inst.clone();
                meta_entry.exe_path = new_exe;
            } else if !new_exe.is_empty() {
                let exe_abs = if Path::new(&new_exe).is_absolute() {
                    PathBuf::from(&new_exe)
                } else {
                    inst_p.join(&new_exe)
                };
                set_game_exe_path_in_memory(meta_entry, inst_p, &exe_abs);
                if let Some(ig) = self
                    .installed_games
                    .iter_mut()
                    .find(|g| normalize_path_key(&g.folder) == new_norm)
                {
                    ig.exe_path = Some(exe_abs);
                }
            } else {
                meta_entry.exe_path.clear();
                let auto_exe = detect_single_game(inst_p).exe_path;
                if let Some(ig) = self
                    .installed_games
                    .iter_mut()
                    .find(|g| normalize_path_key(&g.folder) == new_norm)
                {
                    ig.exe_path = auto_exe;
                }
            }
        }

        self.persist_metadata()
            .map_err(|e| format!("❌ 儲存資訊失敗: {e}"))?;
        self.persist_library_cache_async();
        self.rebuild_unified_library();
        if self.selected_meta_key.as_deref() == Some(meta_key) {
            if prev_norm != new_norm && !new_inst.is_empty() && Path::new(&new_inst).is_dir() {
                self.apply_selected_entry(meta_key, false);
            } else if let Some(updated) = self.find_unified_entry(meta_key).cloned() {
                self.overview_edit_key = None;
                self.sync_overview_editor_fields(&updated);
            }
        }
        Ok(bind_warning.unwrap_or_else(|| format!("✅ 已儲存資訊與來源: {}", display_name.trim())))
    }

    pub(in crate::gui) fn render_tag_modal(&mut self, ctx: &egui::Context) {
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut save_req: Option<(String, String, String, String, Vec<String>)> = None;
        let mut full_fetch_req: Option<(String, String, String, String)> = None;
        let mut local_tags_req: Option<String> = None;
        let is_fetching = self.is_full_fetching;
        let bg_tx = self.bg_tx.clone();

        if let Some(modal) = self.tag_modal.as_mut() {
            let existing_all: Vec<(String, usize)> =
                if self.cached_tags_version == self.data_version {
                    self.cached_all_tags.clone()
                } else {
                    collect_all_tags(&self.metadata)
                };
            let presets = [
                "已遊玩",
                "收藏",
                "遊玩中",
                "已通關",
                "全CG",
                "RPG",
                "SLG",
                "ACT",
                "純愛",
                "NTR",
                "觸手",
            ];

            let short_title = truncate_chars(&modal.display_name, 26);
            egui::Window::new(format!("編輯標籤 — {short_title}"))
                .id(egui::Id::new("tag_modal_win"))
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(560.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "識別鍵：{}  |  資料夾：{}",
                                modal.meta_key, modal.folder_display
                            ))
                            .size(12.0)
                            .color(TEXT_MUTED),
                        )
                        .truncate(),
                    );
                    ui.add_space(4.0);

                    let mut rj_changed = false;
                    let mut ra_changed = false;
                    let mut steam_changed = false;
                    ui.horizontal(|ui| {
                        ui.label("RJ / VJ 編號：");
                        let rj_resp = ui.add(
                            egui::TextEdit::singleline(&mut modal.rj_code)
                                .hint_text("RJ399541 或直接貼上網址")
                                .desired_width(170.0),
                        );
                        rj_changed = rj_resp.changed();
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("抓 DLsite 標籤").color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(13, 148, 136)),
                            )
                            .clicked()
                        {
                            let clean = normalize_rj_code(&modal.rj_code);
                            if !clean.is_empty() {
                                modal.rj_code = clean;
                            }
                            let code = modal.rj_code.trim().to_ascii_uppercase();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = format!("⏳ 正在背景從 DLsite ({code}) 抓標籤...");
                            thread::spawn(move || {
                                let (tags, status) = match fetch_tags_by_code(&code) {
                                    Ok(fetched) => {
                                        let cnt = fetched.len();
                                        (
                                            fetched,
                                            format!("✅ 已從 DLsite ({code}) 捕捉 {cnt} 個標籤"),
                                        )
                                    }
                                    Err(e) => (Vec::new(), format!("⚠ {e}")),
                                };
                                let _ = tx.send(BgEvent::TagsFetched {
                                    meta_key: mkey,
                                    tags,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                        if ui.button("抓預覽圖設封面").clicked() {
                            let clean = normalize_rj_code(&modal.rj_code);
                            if !clean.is_empty() {
                                modal.rj_code = clean;
                            }
                            let code = modal.rj_code.trim().to_ascii_uppercase();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = format!("⏳ 正在背景抓取 {code} 預覽圖...");
                            thread::spawn(move || {
                                let result = fetch_cover_image_by_code(&code)
                                    .and_then(|img| set_custom_cover_from_image(&mkey, &img))
                                    .map(|dst| {
                                        (dst, format!("✅ 已將 {code} 第一個預覽圖設為封面！"))
                                    })
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::QuickCoverApplied {
                                    meta_key: mkey,
                                    result,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("RA 編號：");
                        let ra_resp = ui.add(
                            egui::TextEdit::singleline(&mut modal.ra_code)
                                .hint_text("RA25069898 或直接貼上網址")
                                .desired_width(160.0),
                        );
                        ra_changed = ra_resp.changed();
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("抓 072 標籤").color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(13, 148, 136)),
                            )
                            .clicked()
                        {
                            let clean = normalize_ra_code(&modal.ra_code);
                            if !clean.is_empty() {
                                modal.ra_code = clean;
                            }
                            let code = modal.ra_code.trim().to_ascii_uppercase();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg =
                                format!("⏳ 正在背景從 072Project ({code}) 抓標籤...");
                            thread::spawn(move || {
                                let (tags, status) = match fetch_tags_by_code(&code) {
                                    Ok(fetched) => {
                                        let cnt = fetched.len();
                                        (
                                            fetched,
                                            format!(
                                                "✅ 已從 072Project ({code}) 捕捉 {cnt} 個標籤"
                                            ),
                                        )
                                    }
                                    Err(e) => (Vec::new(), format!("⚠ {e}")),
                                };
                                let _ = tx.send(BgEvent::TagsFetched {
                                    meta_key: mkey,
                                    tags,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                        if ui.button("抓預覽圖設封面").clicked() {
                            let clean = normalize_ra_code(&modal.ra_code);
                            if !clean.is_empty() {
                                modal.ra_code = clean;
                            }
                            let code = modal.ra_code.trim().to_ascii_uppercase();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = format!("⏳ 正在背景抓取 {code} 預覽圖...");
                            thread::spawn(move || {
                                let result = fetch_cover_image_by_code(&code)
                                    .and_then(|img| set_custom_cover_from_image(&mkey, &img))
                                    .map(|dst| {
                                        (dst, format!("✅ 已將 {code} 第一個預覽圖設為封面！"))
                                    })
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::QuickCoverApplied {
                                    meta_key: mkey,
                                    result,
                                });
                                rctx.request_repaint();
                            });
                        }
                        if !modal.rj_code.trim().is_empty()
                            && !modal.ra_code.trim().is_empty()
                            && ui.button("兩邊一起抓").clicked()
                        {
                            let clean_rj = normalize_rj_code(&modal.rj_code);
                            if !clean_rj.is_empty() {
                                modal.rj_code = clean_rj;
                            }
                            let clean_ra = normalize_ra_code(&modal.ra_code);
                            if !clean_ra.is_empty() {
                                modal.ra_code = clean_ra;
                            }
                            let rj_c = modal.rj_code.clone();
                            let ra_c = modal.ra_code.clone();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = "⏳ 正在背景同時抓取 RJ 與 RA 標籤...".to_string();
                            thread::spawn(move || {
                                let mut combined = Vec::new();
                                let mut errs = Vec::new();
                                for code in [rj_c, ra_c] {
                                    match fetch_tags_by_code(&code) {
                                        Ok(f) => combined.extend(f),
                                        Err(e) => errs.push(e.to_string()),
                                    }
                                }
                                let total = combined.len();
                                let status = if errs.is_empty() {
                                    format!("✅ 已從 RJ 與 RA 共捕捉 {total} 個標籤（已去重合併）")
                                } else {
                                    format!("⚠ 已捕捉 {total} 個，部分失敗：{}", errs.join("；"))
                                };
                                let _ = tx.send(BgEvent::TagsFetched {
                                    meta_key: mkey,
                                    tags: combined,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Steam ID：");
                        let steam_resp = ui.add(
                            egui::TextEdit::singleline(&mut modal.steam_id)
                                .hint_text("4150720 或直接貼上網址")
                                .desired_width(160.0),
                        );
                        steam_changed = steam_resp.changed();
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("抓 Steam 標籤").color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(13, 148, 136)),
                            )
                            .clicked()
                        {
                            let clean = normalize_steam_id(&modal.steam_id);
                            if !clean.is_empty() {
                                modal.steam_id = clean;
                            }
                            let sid = modal.steam_id.trim().to_string();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = format!("⏳ 正在背景從 Steam ({sid}) 抓標籤...");
                            thread::spawn(move || {
                                let (tags, status) = match fetch_tags_by_code(&sid) {
                                    Ok(fetched) => {
                                        let cnt = fetched.len();
                                        (
                                            fetched,
                                            format!("✅ 已從 Steam ({sid}) 捕捉 {cnt} 個標籤"),
                                        )
                                    }
                                    Err(e) => (Vec::new(), format!("⚠ {e}")),
                                };
                                let _ = tx.send(BgEvent::TagsFetched {
                                    meta_key: mkey,
                                    tags,
                                    status,
                                });
                                rctx.request_repaint();
                            });
                        }
                        if ui.button("抓預覽圖設封面").clicked() {
                            let clean = normalize_steam_id(&modal.steam_id);
                            if !clean.is_empty() {
                                modal.steam_id = clean;
                            }
                            let sid = modal.steam_id.trim().to_string();
                            let mkey = modal.meta_key.clone();
                            let tx = bg_tx.clone();
                            let rctx = ctx.clone();
                            modal.status_msg = format!("⏳ 正在背景抓取 Steam ({sid}) 預覽圖...");
                            thread::spawn(move || {
                                let result = fetch_cover_image_by_code(&sid)
                                    .and_then(|img| set_custom_cover_from_image(&mkey, &img))
                                    .map(|dst| {
                                        (dst, format!("✅ 已將 Steam ({sid}) 預覽圖設為封面！"))
                                    })
                                    .map_err(|e| format!("⚠ {e}"));
                                let _ = tx.send(BgEvent::QuickCoverApplied {
                                    meta_key: mkey,
                                    result,
                                });
                                rctx.request_repaint();
                            });
                        }
                    });
                    auto_extract_store_inputs(
                        &mut modal.rj_code,
                        &mut modal.ra_code,
                        &mut modal.steam_id,
                        &mut modal.status_msg,
                        rj_changed,
                        ra_changed,
                        steam_changed,
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button("本地取得標籤")
                            .on_hover_text("100% 離線比對本地整理清單、metadata 與封面索引")
                            .clicked()
                        {
                            local_tags_req = Some(modal.meta_key.clone());
                        }
                        let fetch_all_btn = egui::Button::new(
                            RichText::new(if is_fetching {
                                "抓取中..."
                            } else {
                                "一鍵抓全部"
                            })
                            .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(79, 70, 229));
                        if ui
                            .add_enabled(!is_fetching, fetch_all_btn)
                            .on_hover_text(
                                "僅抓 DLsite 標籤；有 072 (RA) 或 Steam ID 時優先保留／抓取中文名稱，封面與上市日以 DLsite 為主",
                            )
                            .clicked()
                        {
                            full_fetch_req = Some((
                                modal.meta_key.clone(),
                                modal.rj_code.clone(),
                                modal.ra_code.clone(),
                                modal.steam_id.clone(),
                            ));
                        }
                    });
                    if !modal.status_msg.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&modal.status_msg)
                                .size(12.0)
                                .color(toast_color(&modal.status_msg)),
                        );
                    }
                    ui.separator();

                    ui.label(
                        RichText::new(format!(
                            "目前標籤（共 {} 個，點擊可移除）：",
                            modal.tags.len()
                        ))
                        .size(12.5)
                        .color(TEXT_MUTED),
                    );
                    ui.add_space(4.0);
                    if modal.tags.is_empty() {
                        ui.label(RichText::new("（尚無標籤）").size(12.0).color(TEXT_MUTED));
                    } else {
                        let mut to_remove: Option<usize> = None;
                        ScrollArea::vertical()
                            .id_salt("tag_modal_cur_scroll")
                            .max_height(88.0)
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for (i, t) in modal.tags.iter().enumerate() {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(format!("#{t} ×"))
                                                        .size(12.5)
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(Color32::from_rgb(13, 148, 136))
                                                .rounding(Rounding::same(12.0)),
                                            )
                                            .clicked()
                                        {
                                            to_remove = Some(i);
                                        }
                                    }
                                });
                            });
                        if let Some(idx) = to_remove {
                            modal.tags.remove(idx);
                        }
                    }

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut modal.new_tag_input)
                                .hint_text("輸入新標籤（可用逗號一次輸入多個，或直接貼上商店網址）")
                                .desired_width(360.0),
                        );
                        if resp.changed() && modal.new_tag_input.contains("://") {
                            let rj = normalize_rj_code(&modal.new_tag_input);
                            let ra = normalize_ra_code(&modal.new_tag_input);
                            let st = normalize_steam_id(&modal.new_tag_input);
                            if !rj.is_empty() {
                                modal.rj_code = rj.clone();
                                modal.new_tag_input.clear();
                                modal.status_msg = format!("✨ 已從網址自動捕捉 RJ 編號：{rj}");
                            } else if !ra.is_empty() {
                                modal.ra_code = ra.clone();
                                modal.new_tag_input.clear();
                                modal.status_msg = format!("✨ 已從網址自動捕捉 RA 編號：{ra}");
                            } else if !st.is_empty() {
                                modal.steam_id = st.clone();
                                modal.new_tag_input.clear();
                                modal.status_msg = format!("✨ 已從網址自動捕捉 Steam ID：{st}");
                            }
                        }
                        let enter_pressed =
                            resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (ui.button("新增").clicked() || enter_pressed)
                            && !modal.new_tag_input.trim().is_empty()
                        {
                            let pieces: Vec<String> = modal
                                .new_tag_input
                                .split([',', '，', ';', '；'])
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            modal.tags.extend(pieces);
                            modal.tags = normalize_tags(std::mem::take(&mut modal.tags));
                            modal.new_tag_input.clear();
                        }
                    });

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("快速點選（搜尋既有標籤）：")
                                .size(12.5)
                                .color(TEXT_MUTED),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut modal.tag_search)
                                .hint_text("🔍 輸入關鍵字篩選標籤...")
                                .desired_width(210.0),
                        );
                        if !modal.tag_search.is_empty() && ui.button("✕").clicked() {
                            modal.tag_search.clear();
                        }
                    });
                    ui.add_space(4.0);
                    let search_q = modal
                        .tag_search
                        .trim()
                        .trim_start_matches('#')
                        .to_lowercase();
                    let mut suggestions: Vec<(String, Option<usize>)> = Vec::new();
                    for (t, cnt) in &existing_all {
                        suggestions.push((t.clone(), Some(*cnt)));
                    }
                    for p in presets {
                        if !suggestions.iter().any(|(s, _)| s.eq_ignore_ascii_case(p)) {
                            suggestions.push((p.to_string(), None));
                        }
                    }
                    let filtered_sugs: Vec<(String, Option<usize>)> = suggestions
                        .into_iter()
                        .filter(|(s, _)| {
                            search_q.is_empty() || s.to_lowercase().contains(&search_q)
                        })
                        .collect();

                    ScrollArea::vertical()
                        .id_salt("tag_modal_sug_scroll")
                        .max_height(150.0)
                        .show(ui, |ui| {
                            if filtered_sugs.is_empty() {
                                ui.label(
                                    RichText::new("找不到相符的既有標籤，可直接在上方輸入框新增")
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                );
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    for (sug, cnt_opt) in filtered_sugs {
                                        let has =
                                            modal.tags.iter().any(|t| t.eq_ignore_ascii_case(&sug));
                                        let btn_txt = match cnt_opt {
                                            Some(c) => format!("#{sug} ({c})"),
                                            None => format!("#{sug}"),
                                        };
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(btn_txt).size(12.0).color(
                                                        if has {
                                                            Color32::WHITE
                                                        } else {
                                                            Color32::from_rgb(186, 230, 253)
                                                        },
                                                    ),
                                                )
                                                .fill(if has {
                                                    Color32::from_rgb(13, 148, 136)
                                                } else {
                                                    BG_CARD
                                                })
                                                .rounding(Rounding::same(12.0)),
                                            )
                                            .clicked()
                                        {
                                            if has {
                                                modal
                                                    .tags
                                                    .retain(|t| !t.eq_ignore_ascii_case(&sug));
                                            } else {
                                                modal.tags.push(sug);
                                            }
                                        }
                                    }
                                });
                            }
                        });

                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("儲存標籤").color(Color32::WHITE),
                                )
                                .fill(ACCENT_BLUE),
                            )
                            .clicked()
                        {
                            save_req = Some((
                                modal.meta_key.clone(),
                                modal.rj_code.clone(),
                                modal.ra_code.clone(),
                                modal.steam_id.clone(),
                                modal.tags.clone(),
                            ));
                            close_modal = true;
                        }
                        if ui.button("取消").clicked() {
                            close_modal = true;
                        }
                    });
                });
        }

        if let Some(mkey) = local_tags_req {
            match self.acquire_local_tags_for_entry(&mkey) {
                Ok(_) => {
                    let msg = self.status_toast.clone();
                    let updated_entry = self.find_unified_entry(&mkey).cloned();
                    if let Some(m) = self.tag_modal.as_mut() {
                        if m.meta_key == mkey {
                            if let Some(u) = updated_entry {
                                let mut merged = std::mem::take(&mut m.tags);
                                merged.extend(u.tags);
                                m.tags = normalize_tags(merged);
                                if m.rj_code.trim().is_empty() && !u.rj.is_empty() {
                                    m.rj_code = u.rj;
                                }
                                if m.ra_code.trim().is_empty() && !u.ra.is_empty() {
                                    m.ra_code = u.ra;
                                }
                                if m.steam_id.trim().is_empty() && !u.steam_id.is_empty() {
                                    m.steam_id = u.steam_id;
                                }
                            }
                            m.status_msg = msg;
                        }
                    }
                }
                Err(e) => {
                    if let Some(m) = self.tag_modal.as_mut() {
                        if m.meta_key == mkey {
                            m.status_msg = format!("❌ {e}");
                        }
                    }
                }
            }
        }
        if let Some((mkey, rj, ra, sid)) = full_fetch_req {
            self.start_full_store_fetch(ctx, mkey, rj, ra, sid);
        }
        if let Some((mkey, rj, ra, sid, tags)) = save_req {
            if self.metadata_load_blocked {
                self.status_toast =
                    "❌ 啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定寫入".to_string();
                close_modal = false;
            } else {
                let uentry_opt = self.find_unified_entry(&mkey).cloned();
                if uentry_opt.is_none() && !self.metadata.contains_key(&mkey) {
                    let msg = "⚠ 遊戲清單已重整，找不到對應條目，請重新開啟標籤視窗".to_string();
                    self.status_toast = msg.clone();
                    if let Some(m) = self.tag_modal.as_mut() {
                        m.status_msg = msg;
                    }
                    close_modal = false;
                } else {
                    self.push_metadata_undo("編輯標籤");
                    let entry = if let Some(u) = uentry_opt.as_ref() {
                        materialize_meta_from_entry(&mut self.metadata, u)
                    } else {
                        self.metadata.entry(mkey).or_default()
                    };
                    let clean_rj = normalize_rj_code(&rj);
                    entry.rj = if !clean_rj.is_empty() {
                        clean_rj
                    } else if rj.contains("://") {
                        String::new()
                    } else {
                        rj.trim().to_ascii_uppercase()
                    };
                    let clean_ra = normalize_ra_code(&ra);
                    entry.ra = if !clean_ra.is_empty() {
                        clean_ra
                    } else if ra.contains("://") {
                        String::new()
                    } else {
                        ra.trim().to_ascii_uppercase()
                    };
                    entry.steam_id = normalize_steam_id(&sid);
                    entry.tags = normalize_tags(tags);
                    match self.persist_metadata() {
                        Ok(()) => {
                            self.rebuild_unified_library();
                            self.status_toast = "✅ 已儲存遊戲標籤".to_string();
                        }
                        Err(e) => self.status_toast = format!("❌ 儲存標籤失敗: {e}"),
                    }
                }
            }
        }
        if close_modal {
            self.tag_modal = None;
        }
    }

    pub(in crate::gui) fn render_batch_edit_modal(&mut self, ctx: &egui::Context) {
        if !self.batch_edit_modal_open {
            return;
        }
        let draft_id = egui::Id::new("batch_edit_draft_state");
        let mut draft = ctx
            .data(|d| d.get_temp::<BatchEditDraft>(draft_id))
            .unwrap_or_default();

        let keys: Vec<String> = self.selected_keys.iter().cloned().collect();
        let count = keys.len();
        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut do_apply = false;

        egui::Window::new(format!("批次編輯 ({count} 款)"))
            .id(egui::Id::new("batch_edit_modal_win"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(480.0);
                if count == 0 {
                    ui.label(RichText::new("目前未選取任何遊戲").color(TEXT_MUTED));
                } else {
                    let preview_names: Vec<String> = keys
                        .iter()
                        .take(6)
                        .map(|k| {
                            self.find_unified_entry(k)
                                .map(|e| e.display_name.clone())
                                .unwrap_or_else(|| k.clone())
                        })
                        .collect();
                    let extra = count.saturating_sub(preview_names.len());
                    let summary = if extra > 0 {
                        format!("{} … 等共 {count} 款", preview_names.join("、"))
                    } else {
                        preview_names.join("、")
                    };
                    ui.add(
                        egui::Label::new(RichText::new(summary).size(12.0).color(TEXT_MUTED))
                            .wrap(),
                    );
                }

                ui.add_space(8.0);
                egui::Grid::new("batch_edit_grid")
                    .num_columns(2)
                    .spacing(Vec2::new(12.0, 8.0))
                    .show(ui, |ui| {
                        ui.label("新增標籤：");
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.add_tags)
                                .hint_text("逗號分隔，例如：精選, 純愛")
                                .desired_width(300.0),
                        );
                        ui.end_row();

                        ui.label("移除標籤：");
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.remove_tags)
                                .hint_text("逗號分隔，留空則不移除")
                                .desired_width(300.0),
                        );
                        ui.end_row();

                        ui.label("加入收藏分類：");
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.add_collection)
                                .hint_text("留空則不變更")
                                .desired_width(300.0),
                        );
                        ui.end_row();

                        ui.label("個人評分：");
                        ui.horizontal_wrapped(|ui| {
                            ui.selectable_value(&mut draft.rating_mode, 0, "不變更");
                            ui.selectable_value(&mut draft.rating_mode, 6, "清除");
                            for s in 1u8..=5u8 {
                                ui.selectable_value(&mut draft.rating_mode, s, format!("{s} 分"));
                            }
                        });
                        ui.end_row();

                        ui.label("已遊玩狀態：");
                        ui.horizontal_wrapped(|ui| {
                            ui.selectable_value(&mut draft.played_mode, 0, "不變更");
                            ui.selectable_value(&mut draft.played_mode, 1, "標記已遊玩");
                            ui.selectable_value(&mut draft.played_mode, 2, "取消已遊玩");
                        });
                        ui.end_row();
                    });

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            count > 0 && !self.metadata_load_blocked,
                            egui::Button::new(
                                RichText::new(format!("套用至 {count} 款")).color(Color32::WHITE),
                            )
                            .fill(ACCENT_BLUE),
                        )
                        .clicked()
                    {
                        do_apply = true;
                        close_modal = true;
                    }
                    ui_help_hint(ui, "套用前會自動建立單筆 Undo 快照，可按 Ctrl+Z 復原");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("取消").clicked() {
                            close_modal = true;
                        }
                    });
                });
            });

        if do_apply {
            if self.metadata_load_blocked {
                self.status_toast =
                    "啟動時讀取 game_metadata.json 失敗，為避免覆蓋資料已鎖定寫入".to_string();
            } else {
                let add_tags: Vec<String> = normalize_tags(
                    draft
                        .add_tags
                        .split([',', '，', ';', '；'])
                        .map(|s| s.trim().to_string()),
                );
                let rm_tags: Vec<String> = normalize_tags(
                    draft
                        .remove_tags
                        .split([',', '，', ';', '；'])
                        .map(|s| s.trim().to_string()),
                );
                let add_cols: Vec<String> = normalize_collections(
                    draft
                        .add_collection
                        .split([',', '，', ';', '；'])
                        .map(|s| s.trim().to_string()),
                );

                self.push_metadata_undo(&format!("批次編輯 {count} 款"));
                for key in &keys {
                    let uentry_opt = self.find_unified_entry(key).cloned();
                    let entry = if let Some(ref u) = uentry_opt {
                        materialize_meta_from_entry(&mut self.metadata, u)
                    } else {
                        self.metadata.entry(key.clone()).or_default()
                    };

                    if !add_tags.is_empty() || !rm_tags.is_empty() || draft.played_mode != 0 {
                        let mut tags = entry.tags.clone();
                        if !add_tags.is_empty() {
                            tags.extend(add_tags.iter().cloned());
                        }
                        if draft.played_mode == 1 {
                            tags.push(PLAYED_TAG.to_string());
                        }
                        tags = normalize_tags(tags);
                        if !rm_tags.is_empty() {
                            tags.retain(|t| !rm_tags.iter().any(|r| r.eq_ignore_ascii_case(t)));
                        }
                        if draft.played_mode == 2 {
                            tags.retain(|t| !t.eq_ignore_ascii_case(PLAYED_TAG));
                        }
                        entry.tags = tags;
                    }
                    if !add_cols.is_empty() {
                        let mut cols = entry.collections.clone();
                        cols.extend(add_cols.iter().cloned());
                        entry.collections = normalize_collections(cols);
                    }
                    match draft.rating_mode {
                        1..=5 => entry.rating = Some(draft.rating_mode),
                        6 => entry.rating = None,
                        _ => {}
                    }
                }
                match self.persist_metadata() {
                    Ok(()) => {
                        self.rebuild_unified_library();
                        self.status_toast = format!("已批次更新 {count} 款遊戲");
                    }
                    Err(e) => {
                        self.status_toast = format!("批次更新失敗: {e}");
                    }
                }
            }
        }

        if close_modal {
            self.batch_edit_modal_open = false;
            ctx.data_mut(|d| d.remove::<BatchEditDraft>(draft_id));
        } else {
            ctx.data_mut(|d| d.insert_temp(draft_id, draft));
        }
    }

    // -----------------------------------------------------------------------
    // #8 Library Health Check Modal
    // -----------------------------------------------------------------------
}
