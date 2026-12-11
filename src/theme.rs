use crate::models::{GuestOs, HubColor, VmPhase};
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Pos2, Rect, Shape, Stroke, StrokeKind,
    TextStyle, Ui, Vec2,
};

/// Exact VMPal / Libadwaita design tokens extracted from VMPal's style.css
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub window_bg: Color32,
    pub sidebar_bg: Color32,
    pub card_bg: Color32,
    pub card_hover: Color32,
    pub view_bg: Color32,
    pub border: Color32,
    pub separator: Color32,
    pub fg: Color32,
    pub fg_secondary: Color32,
    pub fg_tertiary: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub green: Color32,      // #34c759
    pub orange: Color32,     // #ff9500
    pub blue: Color32,       // #007aff
    pub indigo: Color32,     // #5856d6
    pub red: Color32,        // #ff453a
    pub capsule_fill: Color32,
}

impl Palette {
    /// Libadwaita Dark palette + VMPal style.css accents
    pub fn dark() -> Self {
        Self {
            window_bg: Color32::from_rgb(30, 30, 32),      // Adwaita @window_bg_color
            sidebar_bg: Color32::from_rgb(36, 36, 39),     // Adwaita sidebar
            card_bg: Color32::from_rgb(44, 44, 47),        // Adwaita @card_bg_color
            card_hover: Color32::from_rgb(53, 53, 57),
            view_bg: Color32::from_rgb(24, 24, 26),        // Adwaita @view_bg_color
            border: Color32::from_rgba_unmultiplied(255, 255, 255, 31),     // alpha(fg, 0.12)
            separator: Color32::from_rgba_unmultiplied(255, 255, 255, 22),
            fg: Color32::from_rgb(244, 244, 246),
            fg_secondary: Color32::from_rgb(168, 168, 176),
            fg_tertiary: Color32::from_rgba_unmultiplied(244, 244, 246, 90), // opacity 0.35
            accent: Color32::from_rgb(53, 132, 228),       // Adwaita @accent_color
            accent_soft: Color32::from_rgba_unmultiplied(53, 132, 228, 52),
            green: Color32::from_rgb(52, 199, 89),         // #34c759
            orange: Color32::from_rgb(255, 149, 0),        // #ff9500
            blue: Color32::from_rgb(0, 122, 255),          // #007aff
            indigo: Color32::from_rgb(88, 86, 214),        // #5856d6
            red: Color32::from_rgb(255, 69, 58),           // #ff453a
            capsule_fill: Color32::from_rgba_unmultiplied(255, 255, 255, 16),
        }
    }

    /// Libadwaita Light palette + VMPal style.css accents
    pub fn light() -> Self {
        Self {
            window_bg: Color32::from_rgb(246, 246, 248),
            sidebar_bg: Color32::from_rgb(237, 237, 240),
            card_bg: Color32::from_rgb(255, 255, 255),
            card_hover: Color32::from_rgb(242, 242, 245),
            view_bg: Color32::from_rgb(250, 250, 252),
            border: Color32::from_rgba_unmultiplied(0, 0, 0, 31),
            separator: Color32::from_rgba_unmultiplied(0, 0, 0, 22),
            fg: Color32::from_rgb(28, 28, 30),
            fg_secondary: Color32::from_rgb(102, 102, 110),
            fg_tertiary: Color32::from_rgba_unmultiplied(28, 28, 30, 88),
            accent: Color32::from_rgb(0, 122, 255),
            accent_soft: Color32::from_rgba_unmultiplied(0, 122, 255, 36),
            green: Color32::from_rgb(52, 199, 89),
            orange: Color32::from_rgb(255, 149, 0),
            blue: Color32::from_rgb(0, 122, 255),
            indigo: Color32::from_rgb(88, 86, 214),
            red: Color32::from_rgb(224, 49, 49),
            capsule_fill: Color32::from_rgba_unmultiplied(0, 0, 0, 14),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum PaneTint {
    Indigo,
    Teal,
    Green,
    Blue,
    Purple,
    Gray,
    Cyan,
    Orange,
    Brown,
}

impl PaneTint {
    /// Exact gradient stops from VMPal's style.css (.vmpal-pane-icon.*)
    pub fn colors(&self) -> (Color32, Color32) {
        match self {
            PaneTint::Indigo => (Color32::from_rgb(0x74, 0x72, 0xe6), Color32::from_rgb(0x58, 0x56, 0xd6)),
            PaneTint::Teal => (Color32::from_rgb(0x55, 0xc3, 0xd6), Color32::from_rgb(0x30, 0xb0, 0xc7)),
            PaneTint::Green => (Color32::from_rgb(0x5a, 0xd3, 0x7a), Color32::from_rgb(0x34, 0xc7, 0x59)),
            PaneTint::Blue => (Color32::from_rgb(0x33, 0x95, 0xff), Color32::from_rgb(0x00, 0x7a, 0xff)),
            PaneTint::Purple => (Color32::from_rgb(0xc6, 0x6f, 0xf0), Color32::from_rgb(0xaf, 0x52, 0xde)),
            PaneTint::Gray => (Color32::from_rgb(0xa1, 0xa1, 0xa6), Color32::from_rgb(0x8e, 0x8e, 0x93)),
            PaneTint::Cyan => (Color32::from_rgb(0x5a, 0xc8, 0xfa), Color32::from_rgb(0x32, 0xad, 0xe6)),
            PaneTint::Orange => (Color32::from_rgb(0xff, 0xaa, 0x33), Color32::from_rgb(0xff, 0x95, 0x00)),
            PaneTint::Brown => (Color32::from_rgb(0xb8, 0x9a, 0x74), Color32::from_rgb(0xa2, 0x84, 0x5e)),
        }
    }
}

pub fn hub_color_rgb(c: HubColor) -> Color32 {
    // Exact 13 Hub row colors from VMPal's style.css
    match c {
        HubColor::Red => Color32::from_rgb(0xff, 0x45, 0x3a),
        HubColor::Orange => Color32::from_rgb(0xff, 0x9f, 0x0a),
        HubColor::Yellow => Color32::from_rgb(0xff, 0xd6, 0x0a),
        HubColor::Green => Color32::from_rgb(0x30, 0xd1, 0x58),
        HubColor::Mint => Color32::from_rgb(0x63, 0xe6, 0xe2),
        HubColor::Teal => Color32::from_rgb(0x40, 0xc8, 0xe0),
        HubColor::Cyan => Color32::from_rgb(0x64, 0xd2, 0xff),
        HubColor::Blue => Color32::from_rgb(0x0a, 0x84, 0xff),
        HubColor::Indigo => Color32::from_rgb(0x5e, 0x5c, 0xe6),
        HubColor::Purple => Color32::from_rgb(0xbf, 0x5a, 0xf2),
        HubColor::Pink => Color32::from_rgb(0xff, 0x37, 0x5f),
        HubColor::Brown => Color32::from_rgb(0xac, 0x8e, 0x68),
        HubColor::Gray => Color32::from_rgb(0x8e, 0x8e, 0x93),
    }
}

pub fn hub_row_fill(c: HubColor, selected: bool) -> Color32 {
    let base = hub_color_rgb(c);
    let alpha = if selected { 44 } else { 16 };
    Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), alpha)
}

pub fn guest_os_tint(guest: GuestOs) -> Color32 {
    // .vmpal-guest-linux: #ff9500, .vmpal-guest-windows: #007aff
    if guest.is_windows() {
        Color32::from_rgb(0x00, 0x7a, 0xff)
    } else {
        Color32::from_rgb(0xff, 0x95, 0x00)
    }
}

pub fn phase_dot_color(phase: VmPhase) -> Option<Color32> {
    match phase {
        VmPhase::Running => Some(Color32::from_rgb(0x34, 0xc7, 0x59)), // #34c759
        VmPhase::Starting | VmPhase::Paused | VmPhase::Saving | VmPhase::Stopping => {
            Some(Color32::from_rgb(0xff, 0x95, 0x00)) // #ff9500
        }
        VmPhase::Suspended => Some(Color32::from_rgb(0x00, 0x7a, 0xff)), // #007aff
        VmPhase::Stopped => None,
    }
}

pub fn apply_theme(ctx: &egui::Context, dark_mode: bool) -> Palette {
    let p = if dark_mode {
        Palette::dark()
    } else {
        Palette::light()
    };

    let mut style = (*ctx.style()).clone();
    style.visuals = if dark_mode {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    style.visuals.panel_fill = p.window_bg;
    style.visuals.window_fill = p.window_bg;
    style.visuals.extreme_bg_color = p.view_bg;
    style.visuals.faint_bg_color = p.card_bg;
    style.visuals.override_text_color = Some(p.fg);
    style.visuals.window_stroke = Stroke::new(1.0, p.border);
    style.visuals.window_corner_radius = CornerRadius::same(14);
    style.visuals.menu_corner_radius = CornerRadius::same(10);

    style.visuals.widgets.noninteractive.bg_fill = p.card_bg;
    style.visuals.widgets.noninteractive.weak_bg_fill = p.card_bg;
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.fg_secondary);
    style.visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    style.visuals.widgets.inactive.bg_fill = p.card_hover;
    style.visuals.widgets.inactive.weak_bg_fill = p.card_bg;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.fg);
    style.visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

    style.visuals.widgets.hovered.bg_fill = p.card_hover;
    style.visuals.widgets.hovered.weak_bg_fill = p.card_hover;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.fg);
    style.visuals.widgets.hovered.corner_radius = CornerRadius::same(8);

    style.visuals.widgets.active.bg_fill = p.accent;
    style.visuals.widgets.active.weak_bg_fill = p.accent;
    style.visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    style.visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    style.visuals.widgets.active.corner_radius = CornerRadius::same(8);

    style.visuals.selection.bg_fill = p.accent_soft;
    style.visuals.selection.stroke = Stroke::new(1.0, p.accent);

    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(12.0, 5.0);
    style.spacing.interact_size.y = 28.0;

    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(18.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Body,
        FontId::new(13.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(13.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(11.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(12.0, FontFamily::Monospace),
    );

    ctx.set_style(style);
    p
}

/// Draws a VMPal Settings PaneIcon: 24x24 rounded square (radius 6) with vertical tint gradient and white glyph.
pub fn draw_pane_icon(ui: &mut Ui, tint: PaneTint, glyph: &str, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let (top, bot) = tint.colors();
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(6), bot);
    let top_half = Rect::from_min_max(rect.min, Pos2::new(rect.max.x, rect.center().y + 1.0));
    painter.rect_filled(top_half, CornerRadius::same(6), top);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        FontId::new(size * 0.52, FontFamily::Proportional),
        Color32::WHITE,
    );
}

/// Draws VMPal's Guest OS symbol (24px) in Linux orange (#ff9500) or Windows blue (#007aff),
/// with the 9px status dot ringed in card_bg_color on the bottom-right.
pub fn draw_vm_symbol(ui: &mut Ui, guest: GuestOs, phase: VmPhase, card_bg: Color32) {
    let size = 32.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let painter = ui.painter();
    let tint = guest_os_tint(guest);
    let bg_tint = Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 34);
    painter.rect_filled(rect, CornerRadius::same(8), bg_tint);

    if guest.is_windows() {
        // Clean 4-pane window symbol
        let c = rect.center();
        let s = 5.5;
        let g = 1.2;
        for (dx, dy) in [(-s - g, -s - g), (g, -s - g), (-s - g, g), (g, g)] {
            let r = Rect::from_min_size(Pos2::new(c.x + dx, c.y + dy), Vec2::splat(s));
            painter.rect_filled(r, CornerRadius::same(1), tint);
        }
    } else {
        // Clean Linux display / terminal glyph
        let inner = rect.shrink(6.5);
        painter.rect_stroke(inner, CornerRadius::same(3), Stroke::new(1.8, tint), StrokeKind::Inside);
        let p0 = Pos2::new(inner.left() + 4.0, inner.center().y - 3.0);
        let p1 = Pos2::new(inner.left() + 7.5, inner.center().y);
        let p2 = Pos2::new(inner.left() + 4.0, inner.center().y + 3.0);
        painter.add(Shape::line(vec![p0, p1, p2], Stroke::new(1.8, tint)));
        painter.line_segment(
            [
                Pos2::new(inner.left() + 9.5, inner.center().y + 3.0),
                Pos2::new(inner.right() - 4.0, inner.center().y + 3.0),
            ],
            Stroke::new(1.8, tint),
        );
    }

    // 9px status dot with 2px card_bg ring (style.css .vmpal-row-dot)
    if let Some(dot_color) = phase_dot_color(phase) {
        let center = Pos2::new(rect.right() - 2.0, rect.bottom() - 2.0);
        painter.circle_filled(center, 6.0, card_bg);
        painter.circle_filled(center, 4.5, dot_color);
    }
}

/// Draws a VMPal 28px round titlebar button inside a `.vmpal-title-group` capsule.
pub fn titlebar_round_button(
    ui: &mut Ui,
    active: bool,
    tooltip: &str,
    p: Palette,
    draw_icon: impl FnOnce(&egui::Painter, Rect, Color32),
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::click());
    let hovered = resp.hovered();
    let bg = if active {
        p.accent_soft
    } else if hovered {
        p.capsule_fill
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter();
    if bg != Color32::TRANSPARENT {
        painter.circle_filled(rect.center(), 14.0, bg);
    }
    let fg = if active { p.accent } else { p.fg };
    draw_icon(painter, rect, fg);
    resp.on_hover_text(tooltip)
}

/// Draws a 1x16 vertical separator inside a `.vmpal-title-group` capsule (4px horizontal margin).
pub fn titlebar_separator(ui: &mut Ui, p: Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(9.0, 28.0), egui::Sense::hover());
    let x = rect.center().x;
    let cy = rect.center().y;
    ui.painter().line_segment(
        [Pos2::new(x, cy - 8.0), Pos2::new(x, cy + 8.0)],
        Stroke::new(1.0, p.border),
    );
}

/// Draws clean vector icons for the 4 VMPal sections + utility icons
pub fn draw_icon_vms(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = Rect::from_center_size(Pos2::new(c.x, c.y - 1.0), Vec2::new(14.0, 10.0));
    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.5, color), StrokeKind::Inside);
    painter.line_segment(
        [Pos2::new(c.x - 4.0, r.bottom() + 2.5), Pos2::new(c.x + 4.0, r.bottom() + 2.5)],
        Stroke::new(1.5, color),
    );
}

pub fn draw_icon_remote(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r1 = Rect::from_center_size(Pos2::new(c.x - 2.5, c.y - 2.0), Vec2::new(9.0, 7.0));
    let r2 = Rect::from_center_size(Pos2::new(c.x + 2.5, c.y + 2.5), Vec2::new(9.0, 7.0));
    painter.rect_stroke(r1, CornerRadius::same(2), Stroke::new(1.4, color), StrokeKind::Inside);
    painter.rect_stroke(r2, CornerRadius::same(2), Stroke::new(1.4, color), StrokeKind::Inside);
}

pub fn draw_icon_containers(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = Rect::from_center_size(c, Vec2::new(13.0, 11.0));
    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.5, color), StrokeKind::Inside);
    painter.line_segment([Pos2::new(r.left(), c.y - 1.5), Pos2::new(r.right(), c.y - 1.5)], Stroke::new(1.2, color));
    painter.line_segment([Pos2::new(c.x, c.y - 1.5), Pos2::new(c.x, r.bottom())], Stroke::new(1.2, color));
}

pub fn draw_icon_hub(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    // Script / terminal chevron + line
    let p0 = Pos2::new(c.x - 5.5, c.y - 3.5);
    let p1 = Pos2::new(c.x - 1.5, c.y);
    let p2 = Pos2::new(c.x - 5.5, c.y + 3.5);
    painter.add(Shape::line(vec![p0, p1, p2], Stroke::new(1.6, color)));
    painter.line_segment(
        [Pos2::new(c.x + 0.5, c.y + 3.5), Pos2::new(c.x + 6.0, c.y + 3.5)],
        Stroke::new(1.6, color),
    );
}

pub fn draw_icon_settings(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    painter.circle_stroke(c, 5.2, Stroke::new(1.6, color));
    painter.circle_filled(c, 1.8, color);
    for i in 0..6 {
        let a = (i as f32) * std::f32::consts::PI / 3.0;
        let p0 = Pos2::new(c.x + a.cos() * 5.2, c.y + a.sin() * 5.2);
        let p1 = Pos2::new(c.x + a.cos() * 7.2, c.y + a.sin() * 7.2);
        painter.line_segment([p0, p1], Stroke::new(1.6, color));
    }
}

pub fn draw_icon_plus(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    painter.line_segment([Pos2::new(c.x - 5.5, c.y), Pos2::new(c.x + 5.5, c.y)], Stroke::new(1.7, color));
    painter.line_segment([Pos2::new(c.x, c.y - 5.5), Pos2::new(c.x, c.y + 5.5)], Stroke::new(1.7, color));
}

pub fn draw_icon_sidebar(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = Rect::from_center_size(c, Vec2::new(14.0, 11.0));
    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.4, color), StrokeKind::Inside);
    painter.line_segment(
        [Pos2::new(r.right() - 4.5, r.top()), Pos2::new(r.right() - 4.5, r.bottom())],
        Stroke::new(1.4, color),
    );
}

pub fn beta_badge(ui: &mut Ui, p: Palette) {
    pill_badge(
        ui,
        "Beta",
        p.fg_secondary,
        Color32::from_rgba_unmultiplied(p.fg.r(), p.fg.g(), p.fg.b(), 26),
    );
}

pub fn pill_badge(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) {
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        FontId::new(10.5, FontFamily::Proportional),
        fg,
    );
    let size = Vec2::new(galley.size().x + 14.0, (galley.size().y + 5.0).max(18.0));
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same((size.y * 0.5) as u8), bg);
    let text_pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, fg);
}
