//! Live memory scanner and bookmarks tab.

use super::*;

impl CheatGuiApp {
    pub(super) fn refresh_processes_and_auto_select(&mut self, game: Option<&GameEntry>) {
        self.processes = list_running_processes(false);
        self.selected_proc_idx = 0;
        let Some(g) = game else {
            return;
        };
        let exe_stem = g
            .exe_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase());
        if let Some(target_exe) = exe_stem {
            if let Some(pos) = self
                .processes
                .iter()
                .position(|p| p.name.to_ascii_lowercase() == target_exe)
            {
                self.selected_proc_idx = pos;
                return;
            }
        }
        let gname_low = g.name.to_ascii_lowercase();
        if let Some(pos) = self.processes.iter().position(|p| {
            let pl = p.name.to_ascii_lowercase();
            pl.contains(&gname_low) || p.is_game
        }) {
            self.selected_proc_idx = pos;
        }
    }

    pub(super) fn start_mem_bg_op(
        &mut self,
        ctx: &egui::Context,
        save_undo: bool,
        use_ui_vtype: bool,
        busy_msg: &str,
        op: impl FnOnce(
                Arc<crate::memory_scanner::SafeHandle>,
                ScanValueType,
                Vec<ScanCandidate>,
            ) -> (Vec<ScanCandidate>, String)
            + Send
            + 'static,
    ) {
        if let Some(entry) = self
            .selected_meta_key
            .as_deref()
            .and_then(|k| self.find_unified_entry(k))
        {
            if let Err(reason) = guard_action(entry, GameAction::MemoryScanner) {
                self.mem_status = format!("⚠ {reason}");
                return;
            }
        }
        let Some(sc) = self.mem_scanner.as_ref() else {
            self.mem_status = "⚠ 請先附加進程".to_string();
            return;
        };
        match sc.clone_handle() {
            Ok(hproc) => {
                let pid = sc.pid;
                let vtype = if use_ui_vtype {
                    self.mem_val_type
                } else {
                    sc.value_type
                };
                let cands = sc.candidates.clone();
                if save_undo {
                    self.mem_prev_candidates = cands.clone();
                }
                let tx = self.bg_tx.clone();
                let repaint_ctx = ctx.clone();
                self.mem_scanning = true;
                self.mem_status = busy_msg.to_string();
                thread::spawn(move || {
                    let (candidates, status) = op(hproc, vtype, cands);
                    let _ = tx.send(BgEvent::MemScanDone {
                        pid,
                        vtype,
                        candidates,
                        status,
                    });
                    repaint_ctx.request_repaint();
                });
            }
            Err(e) => self.mem_status = format!("❌ 操作失敗: {e}"),
        }
    }

    pub(super) fn render_memory_scanner_tab(
        &mut self,
        ui: &mut egui::Ui,
        game: Option<&GameEntry>,
    ) {
        // Lazy-load per-game memory address bookmarks strictly on-demand
        if let Some(g) = game {
            if self.mem_bookmarks_game.as_deref() != Some(g.name.as_str()) {
                self.mem_bookmarks = load_game_bookmarks(&g.name);
                self.mem_bookmark_vals = vec![None; self.mem_bookmarks.len()];
                self.mem_bookmarks_game = Some(g.name.clone());
            }
        }
        let mut add_bookmark_addr: Option<usize> = None;
        let mut del_bookmark_idx: Option<usize> = None;
        let mut write_bm: Option<(usize, usize, ScanValueType)> = None;
        let mut freeze_bm: Option<(usize, ScanValueType, String)> = None;
        let mut refresh_bookmarks = false;

        // Card 1: Process Attachment & Scan Controls
        Frame::none()
            .fill(BG_PANEL)
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::symmetric(12.0, 10.0))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("目標進程")
                            .size(12.5)
                            .strong()
                            .color(STEAM_BLUE),
                    );
                    let cur_proc_label = self
                        .processes
                        .get(self.selected_proc_idx)
                        .map(|p| {
                            let prefix = if p.is_game { "🎮 " } else { "" };
                            format!("{prefix}{} (PID: {})", p.name, p.pid)
                        })
                        .unwrap_or_else(|| "(無)".to_string());

                    egui::ComboBox::from_id_salt("proc_combo")
                        .selected_text(cur_proc_label)
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            for (i, p) in self.processes.iter().enumerate() {
                                let prefix = if p.is_game { "🎮 " } else { "" };
                                ui.selectable_value(
                                    &mut self.selected_proc_idx,
                                    i,
                                    format!("{prefix}{} (PID: {})", p.name, p.pid),
                                );
                            }
                        });

                    if ui
                        .add_enabled(!self.mem_scanning, egui::Button::new("🔄 重整"))
                        .clicked()
                    {
                        self.refresh_processes_and_auto_select(game);
                    }
                    if ui
                        .add_enabled(
                            !self.mem_scanning,
                            egui::Button::new(RichText::new("🔗 附加進程").color(Color32::WHITE))
                                .fill(ACCENT_BLUE),
                        )
                        .clicked()
                    {
                        if let Some(p) = self.processes.get(self.selected_proc_idx) {
                            match MemoryScanner::try_new(p.pid, Some(&p.name), self.mem_val_type) {
                                Ok(sc) => {
                                    self.mem_scanner = Some(sc);
                                    self.mem_prev_candidates.clear();
                                    self.mem_bookmark_vals.fill(None);
                                    self.mem_status =
                                        format!("✅ 已附加至 {} (PID: {})", p.name, p.pid);
                                }
                                Err(e) => {
                                    let err = format!(
                                        "❌ 附加進程 {} (PID: {}) 失敗: {e}",
                                        p.name, p.pid
                                    );
                                    self.mem_status = err.clone();
                                    self.status_toast = err;
                                }
                            }
                        } else {
                            self.mem_status = "⚠ 請先選擇要附加的目標進程".to_string();
                        }
                    }
                    if self.mem_scanning {
                        ui.spinner();
                    }
                });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("掃描條件")
                            .size(12.5)
                            .strong()
                            .color(STEAM_BLUE),
                    );
                    egui::ComboBox::from_id_salt("val_type_combo")
                        .selected_text(self.mem_val_type.label())
                        .width(155.0)
                        .show_ui(ui, |ui| {
                            for vt in [
                                ScanValueType::Int32,
                                ScanValueType::RgssFixnum,
                                ScanValueType::Int16,
                                ScanValueType::Int64,
                                ScanValueType::Float,
                                ScanValueType::Double,
                            ] {
                                ui.selectable_value(&mut self.mem_val_type, vt, vt.label());
                            }
                        });

                    ui.add(
                        egui::TextEdit::singleline(&mut self.mem_scan_input)
                            .hint_text("輸入數值...")
                            .desired_width(105.0),
                    );

                    let attached = self.mem_scanner.is_some() && !self.mem_scanning;
                    let has_cands = !self.mem_scanning
                        && self
                            .mem_scanner
                            .as_ref()
                            .is_some_and(|s| !s.candidates.is_empty());

                    if ui
                        .add_enabled(
                            attached,
                            egui::Button::new(if self.mem_scanning {
                                "⏳ 掃描中..."
                            } else {
                                "🔍 首次掃描"
                            }),
                        )
                        .clicked()
                    {
                        if let Ok(val) = self.mem_scan_input.trim().parse::<f64>() {
                            if !val.is_finite() {
                                self.mem_status = "⚠ 請輸入有限數字".to_string();
                            } else {
                                self.mem_prev_candidates.clear();
                                self.start_mem_bg_op(
                                    ui.ctx(),
                                    false,
                                    true,
                                    "⏳ 背景掃描記憶體中...",
                                    move |hproc, vtype, _| {
                                        let found = MemoryScanner::run_first_scan_on_handle(
                                            &hproc, val, vtype, true, 50_000,
                                        );
                                        let n = found.len();
                                        (found, format!("首次掃描完成：找到 {n} 個位址"))
                                    },
                                );
                            }
                        } else {
                            self.mem_status = "⚠ 請先附加進程並輸入有效數字".to_string();
                        }
                    }
                    if ui
                        .add_enabled(has_cands, egui::Button::new("🔎 精確篩選"))
                        .clicked()
                    {
                        if let Ok(val) = self.mem_scan_input.trim().parse::<f64>() {
                            if !val.is_finite() {
                                self.mem_status = "⚠ 請輸入有限數字".to_string();
                            } else {
                                self.start_mem_bg_op(
                                    ui.ctx(),
                                    true,
                                    false,
                                    "⏳ 背景精確篩選中...",
                                    move |hproc, vtype, prev| {
                                        let kept = MemoryScanner::run_next_scan_on_handle(
                                            &hproc,
                                            prev,
                                            vtype,
                                            Some(val),
                                            ScanComparison::Exact,
                                        );
                                        let n = kept.len();
                                        (kept, format!("篩選完成：剩餘 {n} 個位址"))
                                    },
                                );
                            }
                        } else {
                            self.mem_status = "⚠ 請輸入有效數字".to_string();
                        }
                    }
                    ui.add_space(6.0);
                    for (cmp, label) in [
                        (ScanComparison::Increased, "📈 增加"),
                        (ScanComparison::Decreased, "📉 減少"),
                        (ScanComparison::Changed, "🔄 變動"),
                        (ScanComparison::Unchanged, "⏸ 未變"),
                    ] {
                        if ui
                            .add_enabled(has_cands, egui::Button::new(label))
                            .clicked()
                        {
                            self.start_mem_bg_op(
                                ui.ctx(),
                                true,
                                false,
                                "⏳ 背景條件篩選中...",
                                move |hproc, vtype, prev| {
                                    let kept = MemoryScanner::run_next_scan_on_handle(
                                        &hproc, prev, vtype, None, cmp,
                                    );
                                    let n = kept.len();
                                    (kept, format!("篩選完成：剩餘 {n} 個位址"))
                                },
                            );
                        }
                    }
                    if ui
                        .add_enabled(has_cands, egui::Button::new("🔄 刷新"))
                        .on_hover_text("重讀目前所有候選位址的最新數值")
                        .clicked()
                    {
                        self.start_mem_bg_op(
                            ui.ctx(),
                            false,
                            false,
                            "⏳ 背景刷新候選位址數值中...",
                            move |hproc, vtype, prev| {
                                let refreshed =
                                    MemoryScanner::run_refresh_on_handle(&hproc, prev, vtype);
                                let n = refreshed.len();
                                (refreshed, format!("🔄 已刷新 {n} 個位址數值"))
                            },
                        );
                    }
                    if ui
                        .add_enabled(
                            !self.mem_scanning && !self.mem_prev_candidates.is_empty(),
                            egui::Button::new("↩ 復原"),
                        )
                        .on_hover_text("還原上一次篩選前的候選位址清單")
                        .clicked()
                    {
                        let prev = std::mem::take(&mut self.mem_prev_candidates);
                        let n = prev.len();
                        if let Some(sc) = self.mem_scanner.as_mut() {
                            sc.candidates = prev;
                        }
                        self.mem_status = format!("↩ 已復原上一步（共 {n} 個候選位址）");
                    }
                });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                // Row 3: Write / Freeze Parameters & Status
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("寫入 / 鎖定")
                            .size(12.5)
                            .strong()
                            .color(STEAM_BLUE),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.mem_write_input)
                            .hint_text("目標數值")
                            .desired_width(100.0),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.mem_freeze_label)
                            .hint_text("備註 / 書籤名稱")
                            .desired_width(120.0),
                    );

                    let cand_cnt = self
                        .mem_scanner
                        .as_ref()
                        .map(|s| s.candidates.len())
                        .unwrap_or(0);
                    if ui
                        .add_enabled(
                            !self.mem_scanning && (1..=50).contains(&cand_cnt),
                            egui::Button::new(format!("✏ 批次寫入全部 ({cand_cnt})")),
                        )
                        .on_hover_text("僅在候選位址 ≤ 50 筆時啟用，一次將所有候選位址寫入指定數值")
                        .clicked()
                    {
                        if let (Some(sc), Ok(v)) = (
                            self.mem_scanner.as_ref(),
                            self.mem_write_input.trim().parse::<f64>(),
                        ) {
                            if !v.is_finite() {
                                self.mem_status = "⚠ 請輸入有限數字".to_string();
                            } else {
                                let addrs: Vec<usize> =
                                    sc.candidates.iter().map(|c| c.address).collect();
                                let ok_cnt = sc.write_many(&addrs, v, None);
                                self.mem_status =
                                    format!("✅ 已批次寫入 {ok_cnt}/{} 筆 = {v}", addrs.len());
                            }
                        } else {
                            self.mem_status = "⚠ 請輸入有效數字".to_string();
                        }
                    }
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(&self.mem_status)
                        .size(12.0)
                        .color(toast_color(&self.mem_status)),
                );
            });
        ui.add_space(10.0);

        let mut write_addr: Option<usize> = None;
        let mut freeze_addr: Option<usize> = None;
        let mut unfreeze_addr: Option<usize> = None;

        let total_cands = self
            .mem_scanner
            .as_ref()
            .map(|s| s.candidates.len())
            .unwrap_or(0);
        let frozen_cnt = self
            .mem_scanner
            .as_ref()
            .map(|sc| sc.frozen_count())
            .unwrap_or(0);
        let card_h = (ui.available_height() - 4.0).max(200.0);

        ui.columns(2, |cols| {
            // Left Column Card: Scan Results
            Frame::none()
                .fill(BG_PANEL)
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::same(10.0))
                .show(&mut cols[0], |ui| {
                    ui.set_height((card_h - 20.0).max(160.0));
                    ui.label(
                        RichText::new(format!("📋 掃描結果（共 {total_cands} 筆）"))
                            .size(13.0)
                            .strong()
                            .color(STEAM_BLUE),
                    );
                    ui.add_space(6.0);
                    let row_h = 26.0;
                    ScrollArea::vertical()
                        .id_salt("mem_res_scroll")
                        .auto_shrink([false, false])
                        .show_rows(ui, row_h, total_cands, |ui, row_range| {
                            if let Some(sc) = self.mem_scanner.as_ref() {
                                for idx in row_range {
                                    let Some(c) = sc.candidates.get(idx) else {
                                        continue;
                                    };
                                    ui.push_id(c.address, |ui| {
                                        let bg = if idx % 2 == 0 {
                                            Color32::from_rgb(24, 31, 40)
                                        } else {
                                            Color32::from_rgb(29, 37, 48)
                                        };
                                        Frame::none()
                                            .fill(bg)
                                            .inner_margin(Margin::symmetric(6.0, 2.0))
                                            .show(ui, |ui| {
                                                ui.set_min_height(row_h - 4.0);
                                                ui.horizontal(|ui| {
                                                    ui.monospace(format!("0x{:012X}", c.address));
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{}",
                                                            c.current_value
                                                        ))
                                                        .color(STEAM_BLUE),
                                                    );
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            if ui.button("❄ 鎖定").clicked() {
                                                                freeze_addr = Some(c.address);
                                                            }
                                                            if ui.button("✏ 寫入").clicked() {
                                                                write_addr = Some(c.address);
                                                            }
                                                            if game.is_some()
                                                                && ui
                                                                    .small_button("⭐")
                                                                    .on_hover_text(
                                                                        "加入本遊戲記憶體位址書籤",
                                                                    )
                                                                    .clicked()
                                                            {
                                                                add_bookmark_addr = Some(c.address);
                                                            }
                                                        },
                                                    );
                                                });
                                            });
                                    });
                                }
                            }
                        });
                });

            // Right Column Card: Clean Tab Switcher (Frozen | Bookmarks)
            Frame::none()
                .fill(BG_PANEL)
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 70)))
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::same(10.0))
                .show(&mut cols[1], |ui| {
                    ui.set_height((card_h - 20.0).max(160.0));
                    ui.horizontal(|ui| {
                        let frz_active = self.mem_right_tab == MemRightTab::Frozen;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("❄ 已鎖定 ({frozen_cnt})"))
                                        .size(12.5)
                                        .strong()
                                        .color(if frz_active { Color32::WHITE } else { TEXT_MUTED }),
                                )
                                .fill(if frz_active { ACCENT_BLUE } else { BG_CARD })
                                .rounding(Rounding::same(5.0)),
                            )
                            .clicked()
                        {
                            self.mem_right_tab = MemRightTab::Frozen;
                        }
                        if game.is_some() {
                            let bm_active = self.mem_right_tab == MemRightTab::Bookmarks;
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!(
                                            "⭐ 位址書籤 ({})",
                                            self.mem_bookmarks.len()
                                        ))
                                        .size(12.5)
                                        .strong()
                                        .color(if bm_active { Color32::WHITE } else { TEXT_MUTED }),
                                    )
                                    .fill(if bm_active { ACCENT_BLUE } else { BG_CARD })
                                    .rounding(Rounding::same(5.0)),
                                )
                                .clicked()
                            {
                                self.mem_right_tab = MemRightTab::Bookmarks;
                            }
                        }
                        if game.is_some()
                            && self.mem_right_tab == MemRightTab::Bookmarks
                            && !self.mem_bookmarks.is_empty()
                        {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add_enabled(
                                        self.mem_scanner.is_some(),
                                        egui::Button::new("🔄 讀取數值"),
                                    )
                                    .clicked()
                                {
                                    refresh_bookmarks = true;
                                }
                            });
                        }
                    });
                    ui.add_space(6.0);

                    if self.mem_right_tab == MemRightTab::Frozen || game.is_none() {
                        let frozen_list = self
                            .mem_scanner
                            .as_ref()
                            .map(|sc| sc.frozen_list())
                            .unwrap_or_default();
                        ui.label(
                            RichText::new("每 100ms 強制維持鎖定值，遊戲關閉即自動停止")
                                .size(11.0)
                                .color(TEXT_MUTED),
                        );
                        ui.add_space(4.0);
                        ScrollArea::vertical()
                            .id_salt("mem_frz_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if frozen_list.is_empty() {
                                    ui.label(
                                        RichText::new("（尚無鎖定項目，點擊左側 ❄ 鎖定加入）")
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    );
                                } else {
                                    egui::Grid::new("mem_frz_grid")
                                        .striped(true)
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new("位址").strong().color(STEAM_BLUE),
                                            );
                                            ui.label(
                                                RichText::new("鎖定值").strong().color(STEAM_BLUE),
                                            );
                                            ui.label(
                                                RichText::new("備註").strong().color(STEAM_BLUE),
                                            );
                                            ui.label(
                                                RichText::new("操作").strong().color(STEAM_BLUE),
                                            );
                                            ui.end_row();
                                            for (addr, entry) in &frozen_list {
                                                ui.monospace(format!("0x{addr:012X}"));
                                                ui.label(format!("{}", entry.value));
                                                ui.label(&entry.label);
                                                if ui.button("解鎖").clicked() {
                                                    unfreeze_addr = Some(*addr);
                                                }
                                                ui.end_row();
                                            }
                                        });
                                }
                            });
                    } else {
                        ui.label(
                            RichText::new(
                                "⚠ 僅記錄當次執行位址；遊戲重啟後可能因 ASLR 失效，寫入前請先按「讀取數值」確認",
                            )
                            .size(11.0)
                            .color(TEXT_MUTED),
                        );
                        ui.add_space(4.0);
                        ScrollArea::vertical()
                            .id_salt("mem_bm_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if self.mem_bookmarks.is_empty() {
                                    ui.label(
                                        RichText::new("（點擊左側掃描結果的 ⭐ 即可儲存常用位址）")
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    );
                                } else {
                                    egui::Grid::new("mem_bm_grid")
                                        .striped(true)
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new("位址").strong().color(STEAM_BLUE),
                                            );
                                            ui.label(
                                                RichText::new("型別/值").strong().color(STEAM_BLUE),
                                            );
                                            ui.label(
                                                RichText::new("標籤").strong().color(STEAM_BLUE),
                                            );
                                            ui.label(
                                                RichText::new("操作").strong().color(STEAM_BLUE),
                                            );
                                            ui.end_row();
                                            for (bi, bm) in self.mem_bookmarks.iter().enumerate() {
                                                let vt = ScanValueType::from_str_key(&bm.value_type);
                                                let val_txt = self
                                                    .mem_bookmark_vals
                                                    .get(bi)
                                                    .and_then(|v| *v)
                                                    .map(|v| format!("{} = {v}", bm.value_type))
                                                    .unwrap_or_else(|| bm.value_type.clone());
                                                ui.monospace(format!("0x{:012X}", bm.address));
                                                ui.label(val_txt);
                                                ui.label(&bm.label);
                                                ui.horizontal(|ui| {
                                                    if ui
                                                        .add_enabled(
                                                            self.mem_scanner.is_some(),
                                                            egui::Button::new("✏"),
                                                        )
                                                        .on_hover_text("套用上方寫入值")
                                                        .clicked()
                                                    {
                                                        write_bm = Some((bi, bm.address, vt));
                                                    }
                                                    if ui
                                                        .add_enabled(
                                                            self.mem_scanner.is_some(),
                                                            egui::Button::new("❄"),
                                                        )
                                                        .on_hover_text("鎖定為上方寫入值")
                                                        .clicked()
                                                    {
                                                        freeze_bm = Some((
                                                            bm.address,
                                                            vt,
                                                            bm.label.clone(),
                                                        ));
                                                    }
                                                    if ui.small_button("🗑").clicked() {
                                                        del_bookmark_idx = Some(bi);
                                                    }
                                                });
                                                ui.end_row();
                                            }
                                        });
                                }
                            });
                    }
                });
        });

        if refresh_bookmarks {
            if let Some(sc) = self.mem_scanner.as_ref() {
                self.mem_bookmark_vals = self
                    .mem_bookmarks
                    .iter()
                    .map(|bm| {
                        let vt = ScanValueType::from_str_key(&bm.value_type);
                        sc.read_value(bm.address, Some(vt))
                    })
                    .collect();
                self.mem_status = "🔄 已更新所有書籤的即時記憶體數值".to_string();
            }
        }
        if let (Some(addr), Some(g)) = (add_bookmark_addr, game) {
            if self.mem_bookmarks.iter().any(|b| b.address == addr) {
                self.mem_status = format!("⚠ 0x{addr:X} 已在書籤清單中");
            } else {
                let lbl = {
                    let t = self.mem_freeze_label.trim();
                    if t.is_empty() || t == "鎖定數值" {
                        format!("Addr_{addr:X}")
                    } else {
                        t.to_string()
                    }
                };
                let vt_str = self
                    .mem_scanner
                    .as_ref()
                    .map(|s| s.value_type.to_str_key())
                    .unwrap_or_else(|| self.mem_val_type.to_str_key());
                self.mem_bookmarks.push(MemoryBookmark {
                    label: lbl,
                    address: addr,
                    value_type: vt_str.to_string(),
                });
                self.mem_bookmark_vals.push(None);
                self.mem_right_tab = MemRightTab::Bookmarks;
                match save_game_bookmarks(&g.name, &self.mem_bookmarks) {
                    Ok(()) => self.mem_status = format!("⭐ 已加入位址書籤 0x{addr:X}"),
                    Err(e) => self.mem_status = format!("⚠ 書籤僅暫存於記憶體（寫檔失敗: {e}）"),
                }
            }
        }
        if let (Some(bi), Some(g)) = (del_bookmark_idx, game) {
            if bi < self.mem_bookmarks.len() {
                let removed = self.mem_bookmarks.remove(bi);
                if bi < self.mem_bookmark_vals.len() {
                    self.mem_bookmark_vals.remove(bi);
                }
                match save_game_bookmarks(&g.name, &self.mem_bookmarks) {
                    Ok(()) => self.mem_status = format!("🗑 已移除書籤 0x{:X}", removed.address),
                    Err(e) => self.mem_status = format!("⚠ 書籤寫檔失敗: {e}"),
                }
            }
        }
        if let (Some((bi, addr, vt)), Some(sc)) = (write_bm, self.mem_scanner.as_ref()) {
            if let Some(v) = self
                .mem_write_input
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
            {
                if sc.write_value(addr, v, Some(vt)) {
                    if let Some(slot) = self.mem_bookmark_vals.get_mut(bi) {
                        *slot = sc.read_value(addr, Some(vt));
                    }
                    self.mem_status = format!("✅ 已寫入書籤 0x{addr:X} = {v}");
                } else {
                    self.mem_status = format!("❌ 寫入書籤 0x{addr:X} 失敗");
                }
            } else {
                self.mem_status = "⚠ 請輸入有效有限數字".to_string();
            }
        }
        if let (Some((addr, vt, lbl)), Some(sc)) = (freeze_bm, self.mem_scanner.as_ref()) {
            if let Some(v) = self
                .mem_write_input
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
            {
                if sc.freeze_address(addr, v, lbl, Some(vt)) {
                    self.mem_status = format!("❄ 已鎖定書籤 0x{addr:X} = {v}");
                } else {
                    self.mem_status = format!("❌ 鎖定書籤 0x{addr:X} 失敗");
                }
            } else {
                self.mem_status = "⚠ 請輸入有效有限數字".to_string();
            }
        }

        if let (Some(addr), Some(sc)) = (write_addr, self.mem_scanner.as_ref()) {
            if let Some(v) = self
                .mem_write_input
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
            {
                if sc.write_value(addr, v, None) {
                    self.mem_status = format!("✅ 已寫入 0x{addr:X} = {v}");
                } else {
                    self.mem_status = format!("❌ 寫入 0x{addr:X} 失敗");
                }
            } else {
                self.mem_status = "⚠ 請輸入有效有限數字".to_string();
            }
        }
        if let (Some(addr), Some(sc)) = (freeze_addr, self.mem_scanner.as_ref()) {
            if let Some(v) = self
                .mem_write_input
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
            {
                if sc.freeze_address(addr, v, self.mem_freeze_label.clone(), None) {
                    self.mem_right_tab = MemRightTab::Frozen;
                    self.mem_status = format!("❄ 已鎖定 0x{addr:X} = {v}");
                } else {
                    self.mem_status =
                        format!("❌ 鎖定 0x{addr:X} 失敗（數值超出型別範圍或無法寫入）");
                }
            } else {
                self.mem_status = "⚠ 請輸入有效有限數字".to_string();
            }
        }
        if let (Some(addr), Some(sc)) = (unfreeze_addr, self.mem_scanner.as_ref()) {
            sc.unfreeze_address(addr);
            self.mem_status = format!("已解除鎖定 0x{addr:X}");
        }
    }
}
