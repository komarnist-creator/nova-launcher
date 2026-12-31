//! Тема и мелкие виджеты: цвета, карточки, полоски, кнопка «ИГРАТЬ», шрифты, стиль.
use eframe::egui;
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, RichText, Stroke};

pub const BG: Color32 = Color32::from_rgb(0x0b, 0x0b, 0x0c);
pub const PANEL: Color32 = Color32::from_rgb(0x18, 0x18, 0x1a);
pub const FG: Color32 = Color32::from_rgb(0xf2, 0xf2, 0xf2);
pub const MUTED: Color32 = Color32::from_rgb(0x9d, 0x9d, 0xa3);
pub const ACCENT: Color32 = Color32::from_rgb(0x6a, 0x6a, 0x70);
pub const ACCENT_H: Color32 = Color32::from_rgb(0xb4, 0xb4, 0xba);
pub const BG_COL: Color32 = Color32::from_rgb(0x05, 0x05, 0x05);
pub const AMBER: Color32 = Color32::from_rgb(0xe0, 0xa0, 0x30);

pub const COL_W: f32 = 330.0;

pub fn muted(s: impl Into<String>) -> RichText {
    RichText::new(s).color(MUTED)
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Выбранное значение в закрытом списке: яркий крупный текст.
pub fn picked(text: &str) -> RichText {
    RichText::new(text).size(14.0).color(Color32::WHITE)
}

/// Открытый список: белый текст, а выбранная строка - чёрным по белому.
pub fn list_style(ui: &mut egui::Ui) {
    let v = ui.visuals_mut();
    v.selection.bg_fill = Color32::from_rgb(0xf0, 0xf0, 0xf2);
    v.selection.stroke = Stroke::new(1.0, BG);
    v.widgets.inactive.fg_stroke.color = Color32::WHITE;
}

pub fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(PANEL)
        .rounding(14.0)
        .stroke(Stroke::new(1.0, mix(PANEL, ACCENT, 0.22)))
        .inner_margin(egui::Margin::symmetric(11.0, 9.0))
        .show(ui, |ui| {
            ui.set_width(COL_W - 24.0);
            ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
            add(ui);
        });
}

pub fn bar(ui: &mut egui::Ui, w: f32, frac: f32, col: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(w, 14.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 7.0, BG);
    let fill = Rect::from_min_size(rect.min, vec2(w * frac.clamp(0.0, 1.0), 14.0));
    ui.painter().rect_filled(fill, 7.0, col);
}

/// Полоска «таблетки» с горизонтальным градиентом и закруглёнными краями.
pub fn pill(p: &egui::Painter, x1: f32, y1: f32, x2: f32, y2: f32, c0: Color32, c1: Color32) {
    let r = 14.0_f32;
    let span = (x2 - x1).max(1.0);
    let mut x = x1 + 2.0;
    while x < x2 - 1.0 {
        let dx = (x - x1).min(x2 - x);
        let inset = if dx >= r { 0.0 } else { r - (r * r - (r - dx) * (r - dx)).max(0.0).sqrt() };
        p.line_segment(
            [pos2(x, y1 + inset), pos2(x, y2 - inset)],
            Stroke::new(4.0, mix(c0, c1, (x - x1) / span)),
        );
        x += 3.0;
    }
}

pub fn play_button(ui: &mut egui::Ui, w: f32, label: &str, sub: &str, enabled: bool, bold: &egui::FontFamily) -> bool {
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 66.0), sense);
    let hover = enabled && resp.hovered();
    let pressed = enabled && resp.is_pointer_button_down_on();
    if hover {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let off = if pressed { 2.0 } else { 0.0 };
    let (c0, c1, sh) = if !enabled {
        (
            Color32::from_rgb(0x2c, 0x2c, 0x2f),
            Color32::from_rgb(0x38, 0x38, 0x3c),
            Color32::from_rgb(0x1a, 0x1a, 0x1c),
        )
    } else if hover {
        (
            Color32::from_rgb(0xff, 0xff, 0xff),
            Color32::from_rgb(0xdc, 0xdc, 0xe0),
            Color32::from_rgb(0x3a, 0x3a, 0x3e),
        )
    } else {
        (
            Color32::from_rgb(0xf0, 0xf0, 0xf2),
            Color32::from_rgb(0xc4, 0xc4, 0xc9),
            Color32::from_rgb(0x30, 0x30, 0x34),
        )
    };
    let p = ui.painter();
    let h = 66.0 - 8.0;
    pill(p, rect.min.x + 4.0, rect.min.y + 8.0, rect.max.x - 4.0, rect.max.y, sh, sh);
    pill(p, rect.min.x + 4.0, rect.min.y + 3.0 + off, rect.max.x - 4.0, rect.min.y + h + 3.0 + off, c0, c1);
    let cy = rect.min.y + (h + 6.0) / 2.0 + off;
    let cx = rect.center().x;
    let txt_col = if enabled { Color32::from_rgb(0x0b, 0x0b, 0x0c) } else { MUTED };
    let dy = if sub.is_empty() { 0.0 } else { 8.0 };
    p.text(
        pos2(cx, cy - dy),
        Align2::CENTER_CENTER,
        label,
        FontId::new(19.0, bold.clone()),
        txt_col,
    );
    if !sub.is_empty() {
        let sc = if enabled { Color32::from_rgb(0x45, 0x45, 0x4a) } else { MUTED };
        p.text(pos2(cx, cy + 15.0), Align2::CENTER_CENTER, sub, FontId::proportional(11.0), sc);
    }
    enabled && resp.clicked()
}

pub fn load_tex(ctx: &egui::Context, name: &str, bytes: &[u8], opts: egui::TextureOptions) -> Option<egui::TextureHandle> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let ci = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(ctx.load_texture(name, ci, opts))
}

pub fn setup_fonts(ctx: &egui::Context) -> bool {
    let mut fonts = egui::FontDefinitions::default();
    let base: Vec<String> = fonts
        .families
        .get(&egui::FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut has_bold = false;
    if let Ok(b) = std::fs::read("C:\\Windows\\Fonts\\segoeuib.ttf") {
        fonts.font_data.insert("segoeb".to_string(), egui::FontData::from_owned(b));
        let mut fam = vec!["segoeb".to_string()];
        fam.extend(base.clone());
        fonts.families.insert(egui::FontFamily::Name("bold".into()), fam);
        has_bold = true;
    }
    if let Ok(b) = std::fs::read("C:\\Windows\\Fonts\\segoeui.ttf") {
        fonts.font_data.insert("segoe".to_string(), egui::FontData::from_owned(b));
        if let Some(f) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            f.insert(0, "segoe".to_string());
        }
    }
    ctx.set_fonts(fonts);
    has_bold
}

pub fn setup_style(ctx: &egui::Context) {
    ctx.style_mut(|s| {
        let v = &mut s.visuals;
        v.dark_mode = true;
        v.window_fill = PANEL;
        v.panel_fill = BG_COL;
        v.extreme_bg_color = BG;
        v.faint_bg_color = BG;
        v.selection.bg_fill = ACCENT;
        v.widgets.noninteractive.fg_stroke.color = FG;
        v.widgets.inactive.fg_stroke.color = FG;
        v.widgets.hovered.fg_stroke.color = Color32::WHITE;
        v.widgets.active.fg_stroke.color = Color32::WHITE;
        v.widgets.inactive.weak_bg_fill = BG;
        v.widgets.inactive.bg_fill = BG;
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x26, 0x26, 0x29);
        v.widgets.hovered.bg_fill = Color32::from_rgb(0x26, 0x26, 0x29);
        v.widgets.active.weak_bg_fill = ACCENT;
        v.widgets.active.bg_fill = ACCENT;
        v.widgets.inactive.bg_stroke = Stroke::NONE;
        v.window_stroke = Stroke::new(1.0, ACCENT); // рамка отделяет список от фона
        // скругления: кнопки, поля ввода, ползунки, выпадающие списки, окна
        let r = egui::Rounding::same(10.0);
        v.widgets.noninteractive.rounding = r;
        v.widgets.inactive.rounding = r;
        v.widgets.hovered.rounding = r;
        v.widgets.active.rounding = r;
        v.widgets.open.rounding = r;
        v.window_rounding = egui::Rounding::same(14.0);
        v.menu_rounding = egui::Rounding::same(10.0);
        // мягкая подсветка рамкой при наведении и в фокусе
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, mix(PANEL, ACCENT_H, 0.55));
        v.selection.stroke = Stroke::new(1.0, ACCENT_H);
        s.spacing.button_padding = vec2(8.0, 3.0);
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(13.0));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(13.0));
    });
}

