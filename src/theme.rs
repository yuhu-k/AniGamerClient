//! "動畫瘋極簡劇院 — Minimalist Cinema" exact design tokens from Stitch `DESIGN.md` & screens.

use egui::epaint::Shadow;
use egui::{Color32, CornerRadius, FontId, Margin, Stroke, Style, TextStyle, Vec2, Visuals};

// Stitch Obsidian-Plum Surface Hierarchy
pub const BG_THEATER: Color32 = Color32::from_rgb(16, 13, 15); // #100D0F surface-container-lowest
pub const BG_BASE: Color32 = Color32::from_rgb(22, 18, 20); // #161214 background / surface
pub const BG_CARD: Color32 = Color32::from_rgb(30, 27, 29); // #1E1B1D surface-container-low
pub const BG_INPUT: Color32 = Color32::from_rgb(34, 31, 33); // #221F21 surface-container
pub const BG_ELEVATED: Color32 = Color32::from_rgb(45, 41, 43); // #2D292B surface-container-high
pub const BG_HIGHEST: Color32 = Color32::from_rgb(56, 52, 54); // #383436 surface-container-highest
pub const BG_GLASS: Color32 = Color32::from_rgba_premultiplied(34, 31, 33, 232); // #221F21/90%

// Cinema Crimson Primary
pub const PRIMARY: Color32 = Color32::from_rgb(255, 179, 181); // #FFB3B5 dark-primary (soft rose)
pub const ON_PRIMARY: Color32 = Color32::from_rgb(104, 0, 25); // #680019 dark-on-primary
pub const ACCENT: Color32 = Color32::from_rgb(243, 93, 109); // #F35D6D dark-primary-container
pub const ON_ACCENT: Color32 = Color32::from_rgb(61, 0, 11); // #3D000B dark-on-primary-container

// Cool Teal Tertiary (Anime4K, 60fps, telemetry)
pub const TEAL: Color32 = Color32::from_rgb(104, 220, 166); // #68DCA6 dark-tertiary
pub const TEAL_DOT: Color32 = Color32::from_rgb(94, 234, 212); // #5EEAD4 accent-teal
pub const TEAL_BG: Color32 = Color32::from_rgba_premultiplied(38, 164, 115, 64); // #26A473/25%
pub const TEAL_BORDER: Color32 = Color32::from_rgba_premultiplied(104, 220, 166, 102);

// Favorite Amber
pub const GOLD: Color32 = Color32::from_rgb(251, 191, 36); // #FBBF24 accent-amber

// Text & Hairlines
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(233, 224, 227); // #E9E0E3 on-surface
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(224, 191, 191); // #E0BFBF on-surface-variant
pub const TEXT_MUTED: Color32 = Color32::from_rgb(167, 138, 138); // #A78A8A outline
pub const OUTLINE_VARIANT: Color32 = Color32::from_rgba_premultiplied(88, 65, 65, 150); // #584141/60%
pub const BORDER_SUBTLE: Color32 = Color32::from_rgba_premultiplied(88, 65, 65, 110);

pub fn apply_cinema_theme(ctx: &egui::Context) {
    let mut style = Style::default();
    let mut v = Visuals::dark();

    v.panel_fill = BG_BASE;
    v.window_fill = BG_INPUT;
    v.extreme_bg_color = BG_CARD;
    v.faint_bg_color = BG_CARD;
    v.code_bg_color = BG_THEATER;

    v.window_corner_radius = CornerRadius::same(12);
    v.window_stroke = Stroke::new(1.0_f32, OUTLINE_VARIANT);
    v.window_shadow = Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: Color32::from_rgba_premultiplied(0, 0, 0, 160),
    };
    v.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 20,
        spread: 0,
        color: Color32::from_rgba_premultiplied(0, 0, 0, 145),
    };
    v.menu_corner_radius = CornerRadius::same(12);

    v.selection.bg_fill = Color32::from_rgba_premultiplied(243, 93, 109, 95);
    v.selection.stroke = Stroke::new(1.0_f32, PRIMARY);

    v.widgets.noninteractive.bg_fill = BG_CARD;
    v.widgets.noninteractive.weak_bg_fill = BG_CARD;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(99);

    v.widgets.inactive.bg_fill = BG_CARD;
    v.widgets.inactive.weak_bg_fill = BG_ELEVATED;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.inactive.corner_radius = CornerRadius::same(99);

    v.widgets.hovered.bg_fill = BG_ELEVATED;
    v.widgets.hovered.weak_bg_fill = BG_HIGHEST;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, PRIMARY);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.hovered.corner_radius = CornerRadius::same(99);

    v.widgets.active.bg_fill = PRIMARY;
    v.widgets.active.weak_bg_fill = PRIMARY;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, PRIMARY);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, ON_PRIMARY);
    v.widgets.active.corner_radius = CornerRadius::same(99);

    v.widgets.open.bg_fill = BG_ELEVATED;
    v.widgets.open.weak_bg_fill = BG_ELEVATED;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, PRIMARY);
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.open.corner_radius = CornerRadius::same(99);

    v.slider_trailing_fill = true;

    style.visuals = v;
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(14.0, 6.0);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.menu_margin = Margin::same(8);
    style.spacing.indent = 16.0;
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.scroll.floating = true;

    style.text_styles.insert(TextStyle::Heading, FontId::proportional(24.0));
    style.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(13.0));
    style.text_styles.insert(TextStyle::Small, FontId::proportional(11.5));
    style.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.5));

    ctx.set_style(style);
}
