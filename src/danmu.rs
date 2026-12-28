//! Native high-FPS Rust Danmu (彈幕) layout and rendering engine.

use crate::api::DanmuItem;
use crate::config::AppConfig;
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Vec2};

const SCROLL_DURATION_BASE: f64 = 9.0;
const FIXED_DURATION: f64 = 4.5;

pub struct DanmuEngine {
    items: Vec<DanmuItem>,
}

impl DanmuEngine {
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }

    pub fn set_items(&mut self, mut items: Vec<DanmuItem>) {
        items.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
        self.items = items;
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn render(&self, painter: &Painter, rect: Rect, current_time: f64, cfg: &AppConfig) {
        if !cfg.danmu_enabled || self.items.is_empty() || rect.width() < 100.0 || rect.height() < 60.0
        {
            return;
        }

        let scroll_duration = (SCROLL_DURATION_BASE / cfg.danmu_speed.clamp(0.4, 2.5) as f64).max(2.5);
        let max_window = scroll_duration.max(FIXED_DURATION) + 0.5;
        let window_start = (current_time - max_window).max(0.0);

        // Binary search to first danmu within active time window
        let start_idx = self
            .items
            .partition_point(|d| d.time_sec < window_start);

        let base_font = (rect.height() * 0.036 * cfg.danmu_font_scale.clamp(0.6, 2.0)).clamp(14.0, 44.0);
        let line_height = base_font * 1.32;
        // Reserve bottom 18% of the video frame so neither scrolling nor bottom-fixed danmu cover subtitles
        let top_pad = 10.0;
        let subtitle_safe_margin = (rect.height() * 0.18).clamp(96.0, 200.0);
        let safe_bottom = (rect.bottom() - subtitle_safe_margin).max(rect.top() + top_pad + line_height);
        let safe_height = (safe_bottom - (rect.top() + top_pad)).max(line_height);
        let usable_height = (safe_height * cfg.danmu_area_ratio.clamp(0.25, 1.0)).max(line_height);
        let max_lanes = ((usable_height / line_height).floor() as usize).clamp(2, 20);
        let bottom_max_lanes = max_lanes.min(4);

        let mut scroll_lane_right_edge = vec![f32::NEG_INFINITY; max_lanes];
        let mut top_lane_used = vec![false; max_lanes];
        let mut bottom_lane_used = vec![false; bottom_max_lanes];

        let alpha = (cfg.danmu_opacity.clamp(0.1, 1.0) * 255.0).round() as u8;
        let shadow_alpha = ((alpha as f32) * 0.78).round() as u8;
        let shadow_color = Color32::from_rgba_unmultiplied(0, 0, 0, shadow_alpha);

        let mut drawn = 0usize;
        const MAX_ONSCREEN: usize = 120;

        for item in &self.items[start_idx..] {
            if item.time_sec > current_time {
                break;
            }
            if drawn >= MAX_ONSCREEN {
                break;
            }

            let elapsed = current_time - item.time_sec;
            let size_mul = match item.size {
                0 => 0.82,
                2 => 1.24,
                _ => 1.0,
            };
            let font_size = (base_font * size_mul).clamp(12.0, 52.0);
            let font_id = FontId::proportional(font_size);

            // Fast approximate width (or exact galley measurement)
            let galley = painter.layout_no_wrap(item.text.clone(), font_id.clone(), Color32::WHITE);
            let text_w = galley.size().x;

            let color = Color32::from_rgba_unmultiplied(
                item.color[0],
                item.color[1],
                item.color[2],
                alpha,
            );

            match item.position {
                // Top fixed
                1 => {
                    if elapsed > FIXED_DURATION {
                        continue;
                    }
                    if let Some(lane) = top_lane_used.iter().position(|u| !*u) {
                        top_lane_used[lane] = true;
                        let y = rect.top() + top_pad + (lane as f32) * line_height;
                        if y + line_height <= safe_bottom + 1.0 {
                            let pos = Pos2::new(rect.center().x, y);
                            draw_outlined_text(painter, pos, Align2::CENTER_TOP, &item.text, font_id, color, shadow_color);
                            drawn += 1;
                        }
                    }
                }
                // Bottom fixed (strictly above subtitle safe margin)
                2 => {
                    if elapsed > FIXED_DURATION {
                        continue;
                    }
                    if let Some(lane) = bottom_lane_used.iter().position(|u| !*u) {
                        bottom_lane_used[lane] = true;
                        let y = safe_bottom - (lane as f32) * line_height;
                        if y - line_height >= rect.top() + top_pad {
                            let pos = Pos2::new(rect.center().x, y);
                            draw_outlined_text(painter, pos, Align2::CENTER_BOTTOM, &item.text, font_id, color, shadow_color);
                            drawn += 1;
                        }
                    }
                }
                // Scrolling (right -> left)
                _ => {
                    if elapsed > scroll_duration {
                        continue;
                    }
                    let progress = (elapsed / scroll_duration) as f32;
                    let total_travel = rect.width() + text_w + 24.0;
                    let x = rect.right() + 12.0 - progress * total_travel;
                    let right_edge = x + text_w + 18.0;

                    // Pick first lane with no overlap
                    let chosen_lane = scroll_lane_right_edge
                        .iter()
                        .position(|&prev_right| prev_right < x)
                        .unwrap_or_else(|| {
                            // Fallback to lane with smallest right edge
                            scroll_lane_right_edge
                                .iter()
                                .enumerate()
                                .min_by(|a, b| a.1.total_cmp(b.1))
                                .map(|(i, _)| i)
                                .unwrap_or(0)
                        });

                    scroll_lane_right_edge[chosen_lane] = right_edge;
                    let y = rect.top() + top_pad + (chosen_lane as f32) * line_height;
                    if y + line_height <= safe_bottom + 1.0 {
                        let pos = Pos2::new(x, y);
                        draw_outlined_text(painter, pos, Align2::LEFT_TOP, &item.text, font_id, color, shadow_color);
                        drawn += 1;
                    }
                }
            }
        }
    }
}

fn draw_outlined_text(
    painter: &Painter,
    pos: Pos2,
    align: Align2,
    text: &str,
    font_id: FontId,
    color: Color32,
    shadow: Color32,
) {
    let offsets = [
        Vec2::new(1.2, 1.2),
        Vec2::new(-1.0, 0.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(0.0, -1.0),
        Vec2::new(0.0, 1.0),
    ];
    for off in offsets {
        painter.text(pos + off, align, text, font_id.clone(), shadow);
    }
    painter.text(pos, align, text, font_id, color);
}
