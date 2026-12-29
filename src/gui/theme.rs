//! Color palette, CJK font setup, theme styling, and small UI helper widgets.

use super::*;

pub(super) const BG_DARK: Color32 = Color32::from_rgb(14, 19, 26);
pub(super) const BG_PANEL: Color32 = Color32::from_rgb(21, 28, 38);
pub(super) const BG_CARD: Color32 = Color32::from_rgb(29, 39, 52);
pub(super) const BORDER_SUBTLE: Color32 = Color32::from_rgb(42, 55, 73);
pub(super) const STEAM_BLUE: Color32 = Color32::from_rgb(102, 192, 244);
pub(super) const ACCENT_BLUE: Color32 = Color32::from_rgb(36, 118, 224);
pub(super) const BTN_SEC_BG: Color32 = Color32::from_rgb(38, 49, 64);
pub(super) const BTN_SEC_BORDER: Color32 = Color32::from_rgb(54, 70, 90);
pub(super) const BTN_SEC_HOVER: Color32 = Color32::from_rgb(52, 67, 88);
pub(super) const BTN_PRIMARY_GREEN: Color32 = Color32::from_rgb(28, 154, 78);
pub(super) const BTN_PRIMARY_AMBER: Color32 = Color32::from_rgb(194, 112, 24);
pub(super) const BTN_DANGER_RED: Color32 = Color32::from_rgb(176, 42, 46);
pub(super) const TEXT_MAIN: Color32 = Color32::from_rgb(236, 242, 248);
pub(super) const TEXT_MUTED: Color32 = Color32::from_rgb(139, 155, 176);
pub(super) const PLAYED_GOLD: Color32 = Color32::from_rgb(245, 158, 11);
pub(super) const DISABLED_BG: Color32 = Color32::from_rgb(30, 36, 46);
pub(super) const DISABLED_TEXT: Color32 = Color32::from_rgb(100, 116, 139);
pub(super) const PLAYED_TAG: &str = "已遊玩";

// Badge & semantic status design tokens
pub(super) const BADGE_INSTALLED_BG: Color32 = Color32::from_rgb(20, 83, 45);
pub(super) const BADGE_INSTALLED_FG: Color32 = Color32::from_rgb(134, 239, 172);
pub(super) const BADGE_UNINSTALLED_BG: Color32 = Color32::from_rgb(51, 65, 85);
pub(super) const BADGE_UNINSTALLED_FG: Color32 = Color32::from_rgb(203, 213, 225);
pub(super) const BADGE_SOURCE_BG: Color32 = Color32::from_rgb(49, 46, 129);
pub(super) const BADGE_SOURCE_FG: Color32 = Color32::from_rgb(199, 210, 254);
pub(super) const BADGE_RATING_BG: Color32 = Color32::from_rgb(120, 53, 15);
pub(super) const BADGE_RATING_FG: Color32 = Color32::from_rgb(253, 224, 71);
pub(super) const BADGE_PATCH_BG: Color32 = Color32::from_rgb(26, 35, 47);
pub(super) const BADGE_PATCH_BORDER: Color32 = Color32::from_rgb(48, 63, 84);
#[allow(dead_code)]
pub(super) const BADGE_PATCH_OK_BG: Color32 = Color32::from_rgb(20, 83, 45);
pub(super) const BADGE_PATCH_OK_FG: Color32 = Color32::from_rgb(74, 222, 128);
pub(super) const BADGE_PATCH_INFO_FG: Color32 = Color32::from_rgb(96, 165, 250);
pub(super) const BADGE_PATCH_WARN_BG: Color32 = Color32::from_rgb(48, 34, 18);
pub(super) const BADGE_PATCH_WARN_BORDER: Color32 = Color32::from_rgb(180, 83, 9);
pub(super) const BADGE_PATCH_WARN_FG: Color32 = Color32::from_rgb(251, 191, 36);
#[allow(dead_code)]
pub(super) const BADGE_PATCH_ERR_BG: Color32 = Color32::from_rgb(69, 26, 26);
pub(super) const BADGE_PATCH_ERR_FG: Color32 = Color32::from_rgb(248, 113, 113);

pub(super) fn patch_status_color(status: &str) -> Color32 {
    match status {
        "不需補丁" => BADGE_PATCH_OK_FG,
        "官方補丁" => BADGE_PATCH_INFO_FG,
        "社群補丁（未驗證）" => BADGE_PATCH_WARN_FG,
        "需要補丁（無可靠來源）" => BADGE_PATCH_ERR_FG,
        _ => TEXT_MUTED,
    }
}

pub(super) fn render_numeric_stepper_str(
    ui: &mut egui::Ui,
    raw: &str,
    eff_step: i64,
) -> Option<String> {
    let mut updated = None;
    if let Ok(mut num) = raw.trim().parse::<i64>() {
        if ui
            .add(egui::Button::new("▲").min_size(Vec2::new(26.0, 22.0)))
            .on_hover_text(format!("+{eff_step}"))
            .clicked()
        {
            updated = Some(num.saturating_add(eff_step).to_string());
        }
        let drag_resp = ui.add_sized(
            [96.0, 22.0],
            egui::DragValue::new(&mut num).speed((eff_step as f64 * 0.2).max(0.2)),
        );
        if drag_resp.changed() {
            updated = Some(num.to_string());
        } else if drag_resp.hovered() {
            let dy = ui.input(|i| i.raw_scroll_delta.y);
            if dy.abs() > 0.5 {
                let delta = if dy > 0.0 { eff_step } else { -eff_step };
                updated = Some(num.saturating_add(delta).to_string());
                ui.ctx().input_mut(|i| {
                    i.raw_scroll_delta.y = 0.0;
                    i.smooth_scroll_delta.y = 0.0;
                });
            }
        }
        if ui
            .add(egui::Button::new("▼").min_size(Vec2::new(26.0, 22.0)))
            .on_hover_text(format!("-{eff_step}"))
            .clicked()
        {
            updated = Some(num.saturating_sub(eff_step).to_string());
        }
    } else if let Ok(mut fnum) = raw.trim().parse::<f64>() {
        if !fnum.is_finite() {
            return None;
        }
        if ui
            .add(egui::Button::new("▲").min_size(Vec2::new(26.0, 22.0)))
            .on_hover_text(format!("+{eff_step}"))
            .clicked()
        {
            updated = Some((fnum + eff_step as f64).to_string());
        }
        let drag_resp = ui.add_sized(
            [96.0, 22.0],
            egui::DragValue::new(&mut fnum).speed((eff_step as f64 * 0.2).max(0.1)),
        );
        if drag_resp.changed() {
            updated = Some(fnum.to_string());
        } else if drag_resp.hovered() {
            let dy = ui.input(|i| i.raw_scroll_delta.y);
            if dy.abs() > 0.5 {
                let delta = if dy > 0.0 {
                    eff_step as f64
                } else {
                    -(eff_step as f64)
                };
                updated = Some((fnum + delta).to_string());
                ui.ctx().input_mut(|i| {
                    i.raw_scroll_delta.y = 0.0;
                    i.smooth_scroll_delta.y = 0.0;
                });
            }
        }
        if ui
            .add(egui::Button::new("▼").min_size(Vec2::new(26.0, 22.0)))
            .on_hover_text(format!("-{eff_step}"))
            .clicked()
        {
            updated = Some((fnum - eff_step as f64).to_string());
        }
    }
    updated
}

pub(super) fn setup_cjk_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates = [
        r"C:\Windows\Fonts\msjh.ttc",
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\meiryo.ttc",
        r"C:\Windows\Fonts\YuGothR.ttc",
        r"C:\Windows\Fonts\msgothic.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("cjk_ui".to_owned(), FontData::from_owned(bytes));
            if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
                prop.insert(0, "cjk_ui".to_owned());
            }
            if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
                mono.push("cjk_ui".to_owned());
            }
            break;
        }
    }
    // Add Windows Segoe UI Symbol as fallback so all icons render without tofu boxes
    if let Ok(sym_bytes) = std::fs::read(r"C:\Windows\Fonts\seguisym.ttf") {
        fonts
            .font_data
            .insert("win_sym".to_owned(), FontData::from_owned(sym_bytes));
        if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
            let pos = prop.len().min(1);
            prop.insert(pos, "win_sym".to_owned());
        }
        if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
            mono.push("win_sym".to_owned());
        }
    }
    ctx.set_fonts(fonts);
}

pub(super) fn setup_steam_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_DARK;
    visuals.window_fill = BG_PANEL;
    visuals.extreme_bg_color = Color32::from_rgb(10, 14, 20);
    visuals.window_rounding = Rounding::same(10.0);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_MAIN);
    visuals.widgets.inactive.bg_fill = BTN_SEC_BG;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BTN_SEC_BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_MAIN);
    visuals.widgets.inactive.rounding = Rounding::same(5.0);
    visuals.widgets.hovered.bg_fill = BTN_SEC_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(88, 118, 152));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.rounding = Rounding::same(5.0);
    visuals.widgets.active.bg_fill = ACCENT_BLUE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, STEAM_BLUE);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.rounding = Rounding::same(5.0);
    visuals.selection.bg_fill = Color32::from_rgb(26, 86, 168);
    visuals.selection.stroke = Stroke::new(1.0_f32, STEAM_BLUE);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.button_padding = Vec2::new(11.0, 5.0);
    style.spacing.item_spacing = Vec2::new(7.0, 6.0);
    style.spacing.window_margin = Margin::same(14.0);
    ctx.set_style(style);
}

pub(super) fn toast_color(msg: &str) -> Color32 {
    if msg.starts_with('❌') || msg.starts_with("錯誤：") || msg.starts_with("無法") {
        Color32::from_rgb(248, 113, 113)
    } else if msg.starts_with('⚠') || msg.starts_with("警告：") {
        Color32::from_rgb(251, 191, 36)
    } else if msg.starts_with('✅')
        || msg.starts_with('🚀')
        || msg.starts_with("已儲存")
        || msg.starts_with("已復原")
        || msg.starts_with("已加入")
        || msg.starts_with("已套用")
    {
        Color32::from_rgb(74, 222, 128)
    } else {
        STEAM_BLUE
    }
}

/// Compute `object-fit: cover` UV rect so non-16:10 covers never stretch or distort.
pub(super) fn aspect_cover_uv(tex_size: Vec2, rect_size: Vec2) -> egui::Rect {
    if tex_size.x <= 0.0 || tex_size.y <= 0.0 || rect_size.x <= 0.0 || rect_size.y <= 0.0 {
        return egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    }
    let tex_aspect = tex_size.x / tex_size.y;
    let dst_aspect = rect_size.x / rect_size.y;
    if (tex_aspect - dst_aspect).abs() < 0.01 {
        return egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    }
    if tex_aspect > dst_aspect {
        let keep = dst_aspect / tex_aspect;
        let pad = (1.0 - keep) * 0.5;
        egui::Rect::from_min_max(egui::pos2(pad, 0.0), egui::pos2(1.0 - pad, 1.0))
    } else {
        let keep = tex_aspect / dst_aspect;
        let pad = (1.0 - keep) * 0.5;
        egui::Rect::from_min_max(egui::pos2(0.0, pad), egui::pos2(1.0, 1.0 - pad))
    }
}

pub(super) fn render_modal_backdrop(ctx: &egui::Context) -> bool {
    let screen = ctx.screen_rect();
    let mut clicked = false;
    egui::Area::new(egui::Id::new("modal_backdrop_scrim"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, Rounding::ZERO, Color32::from_black_alpha(150));
            clicked = resp.clicked();
        });
    clicked
}

pub(super) fn load_app_icon() -> Option<egui::IconData> {
    const ICON_PNG: &[u8] = include_bytes!("../../assets/app_icon_64.png");
    let img = image::load_from_memory(ICON_PNG).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

/// Compact muted `?` indicator that moves verbose explanations into a hover tooltip.
pub(super) fn ui_help_hint(ui: &mut egui::Ui, tip: &str) {
    ui.add(
        egui::Label::new(RichText::new("?").size(11.0).strong().color(TEXT_MUTED))
            .sense(Sense::hover()),
    )
    .on_hover_text(tip);
}
