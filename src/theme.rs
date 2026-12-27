//! "Midnight Cinema" design system & custom `egui` visual theme.

use egui::epaint::Shadow;
use egui::{Color32, CornerRadius, FontId, Margin, Stroke, Style, TextStyle, Vec2, Visuals};

// Surface hierarchy
pub const BG_BASE: Color32 = Color32::from_rgb(11, 14, 20); // #0B0E14
pub const BG_HEADER: Color32 = Color32::from_rgb(15, 19, 28); // #0F131C
pub const BG_CARD: Color32 = Color32::from_rgb(19, 23, 34); // #131722
pub const BG_CARD_HOVER: Color32 = Color32::from_rgb(26, 32, 46); // #1A202E
pub const BG_ELEVATED: Color32 = Color32::from_rgb(24, 29, 42); // #181D2A
pub const BG_INPUT: Color32 = Color32::from_rgb(20, 25, 36); // #141924
pub const BG_GLASS: Color32 = Color32::from_rgba_premultiplied(14, 18, 26, 232);

// Accents
pub const ACCENT: Color32 = Color32::from_rgb(0, 180, 216); // Bahamut Cyan #00B4D8
pub const ACCENT_BRIGHT: Color32 = Color32::from_rgb(56, 211, 240); // #38D3F0
pub const ACCENT_SOFT: Color32 = Color32::from_rgba_premultiplied(0, 180, 216, 42);
pub const GOLD: Color32 = Color32::from_rgb(245, 176, 38); // Favorite gold
pub const GOLD_BG: Color32 = Color32::from_rgba_premultiplied(195, 128, 12, 225);
pub const GREEN_OK: Color32 = Color32::from_rgb(74, 222, 128);

// Text & hairlines
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(241, 245, 249); // #F1F5F9
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(148, 163, 184); // #94A3B8
pub const TEXT_MUTED: Color32 = Color32::from_rgb(100, 116, 139); // #64748B
pub const BORDER_SUBTLE: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 18);
pub const BORDER_HOVER: Color32 = Color32::from_rgba_premultiplied(56, 211, 240, 175);

pub fn apply_cinema_theme(ctx: &egui::Context) {
    let mut style = Style::default();
    let mut v = Visuals::dark();

    v.panel_fill = BG_BASE;
    v.window_fill = BG_ELEVATED;
    v.extreme_bg_color = BG_INPUT;
    v.faint_bg_color = BG_CARD;
    v.code_bg_color = BG_INPUT;

    v.window_corner_radius = CornerRadius::same(12);
    v.window_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    v.window_shadow = Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: Color32::from_rgba_premultiplied(0, 0, 0, 140),
    };
    v.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_rgba_premultiplied(0, 0, 0, 130),
    };
    v.menu_corner_radius = CornerRadius::same(10);

    v.selection.bg_fill = Color32::from_rgba_premultiplied(0, 180, 216, 90);
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT_BRIGHT);

    // Non-interactive widgets
    v.widgets.noninteractive.bg_fill = BG_CARD;
    v.widgets.noninteractive.weak_bg_fill = BG_CARD;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    // Inactive buttons / inputs
    v.widgets.inactive.bg_fill = BG_ELEVATED;
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(24, 30, 44);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.inactive.corner_radius = CornerRadius::same(8);

    // Hovered
    v.widgets.hovered.bg_fill = Color32::from_rgb(33, 41, 60);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(33, 41, 60);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_HOVER);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.hovered.corner_radius = CornerRadius::same(8);

    // Active / pressed
    v.widgets.active.bg_fill = Color32::from_rgb(0, 145, 180);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(0, 145, 180);
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_BRIGHT);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.active.corner_radius = CornerRadius::same(8);

    // Open combo/menu
    v.widgets.open.bg_fill = Color32::from_rgb(28, 36, 54);
    v.widgets.open.weak_bg_fill = Color32::from_rgb(28, 36, 54);
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.open.corner_radius = CornerRadius::same(8);

    v.slider_trailing_fill = true;

    style.visuals = v;
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(11.0, 6.0);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.menu_margin = Margin::same(8);
    style.spacing.indent = 16.0;
    style.spacing.scroll.bar_width = 7.0;
    style.spacing.scroll.floating = true;

    style.text_styles.insert(TextStyle::Heading, FontId::proportional(20.0));
    style.text_styles.insert(TextStyle::Body, FontId::proportional(13.5));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(13.0));
    style.text_styles.insert(TextStyle::Small, FontId::proportional(11.5));
    style.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.5));

    ctx.set_style(style);
}
