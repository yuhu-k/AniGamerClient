//! Native high-FPS Rust Danmu (彈幕) layout and rendering engine.

use crate::api::DanmuItem;
use crate::config::AppConfig;
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Vec2};
use std::collections::HashMap;

const SCROLL_DURATION_BASE: f64 = 9.0;
const FIXED_DURATION: f64 = 4.5;

pub struct DanmuEngine {
    items: Vec<DanmuItem>,
    /// Persistent lane assignment keyed by index in `items` so active danmu never jump lanes mid-flight.
    active_lanes: HashMap<usize, usize>,
    last_time: f64,
}

impl DanmuEngine {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            active_lanes: HashMap::new(),
            last_time: 0.0,
        }
    }

    pub fn set_items(&mut self, mut items: Vec<DanmuItem>) {
        items.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
        self.items = items;
        self.active_lanes.clear();
        self.last_time = 0.0;
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn render(&mut self, painter: &Painter, rect: Rect, current_time: f64, cfg: &AppConfig) {
        if !cfg.danmu_enabled || self.items.is_empty() || rect.width() < 100.0 || rect.height() < 60.0
        {
            return;
        }

        // Reset locked lanes on seek (backward or large forward jump)
        if current_time < self.last_time - 0.25 || current_time > self.last_time + 2.5 {
            self.active_lanes.clear();
        }
        self.last_time = current_time;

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

        // Prune expired or out-of-window entries from active_lanes
        let items_ref = &self.items;
        self.active_lanes.retain(|&idx, &mut lane| {
            if idx < start_idx || idx >= items_ref.len() {
                return false;
            }
            let item = &items_ref[idx];
            if item.time_sec > current_time {
                return false;
            }
            let elapsed = current_time - item.time_sec;
            match item.position {
                1 => elapsed <= FIXED_DURATION && lane < max_lanes,
                2 => elapsed <= FIXED_DURATION && lane < bottom_max_lanes,
                _ => elapsed <= scroll_duration && lane < max_lanes,
            }
        });

        let mut scroll_lane_right_edge = vec![f32::NEG_INFINITY; max_lanes];
        let mut top_lane_used = vec![false; max_lanes];
        let mut bottom_lane_used = vec![false; bottom_max_lanes];

        let alpha = (cfg.danmu_opacity.clamp(0.1, 1.0) * 255.0).round() as u8;
        let shadow_alpha = ((alpha as f32) * 0.78).round() as u8;
        let shadow_color = Color32::from_rgba_unmultiplied(0, 0, 0, shadow_alpha);

        const MAX_ONSCREEN: usize = 120;
        let mut drawn = 0usize;

        // Collect currently visible candidate indices
        let mut existing_indices: Vec<usize> = Vec::new();
        let mut new_indices: Vec<usize> = Vec::new();
        for (offset, item) in self.items[start_idx..].iter().enumerate() {
            if item.time_sec > current_time {
                break;
            }
            let elapsed = current_time - item.time_sec;
            let alive = match item.position {
                1 | 2 => elapsed <= FIXED_DURATION,
                _ => elapsed <= scroll_duration,
            };
            if !alive {
                continue;
            }
            let idx = start_idx + offset;
            if self.active_lanes.contains_key(&idx) {
                existing_indices.push(idx);
            } else {
                new_indices.push(idx);
            }
        }

        // Pass 1: Draw danmu that already have a locked lane (guarantees zero vertical jumping)
        for idx in existing_indices {
            if drawn >= MAX_ONSCREEN {
                break;
            }
            let Some(&lane) = self.active_lanes.get(&idx) else {
                continue;
            };
            let item = &self.items[idx];
            let elapsed = current_time - item.time_sec;
            let size_mul = match item.size {
                0 => 0.82,
                2 => 1.24,
                _ => 1.0,
            };
            let font_size = (base_font * size_mul).clamp(12.0, 52.0);
            let font_id = FontId::proportional(font_size);
            let color = Color32::from_rgba_unmultiplied(
                item.color[0],
                item.color[1],
                item.color[2],
                alpha,
            );

            match item.position {
                1 => {
                    top_lane_used[lane] = true;
                    let y = rect.top() + top_pad + (lane as f32) * line_height;
                    if y + line_height <= safe_bottom + 1.0 {
                        let pos = Pos2::new(rect.center().x, y);
                        draw_outlined_text(painter, pos, Align2::CENTER_TOP, &item.text, font_id, color, shadow_color);
                        drawn += 1;
                    }
                }
                2 => {
                    bottom_lane_used[lane] = true;
                    let y = safe_bottom - (lane as f32) * line_height;
                    if y - line_height >= rect.top() + top_pad {
                        let pos = Pos2::new(rect.center().x, y);
                        draw_outlined_text(painter, pos, Align2::CENTER_BOTTOM, &item.text, font_id, color, shadow_color);
                        drawn += 1;
                    }
                }
                _ => {
                    let galley = painter.layout_no_wrap(item.text.clone(), font_id.clone(), Color32::WHITE);
                    let text_w = galley.size().x;
                    let progress = (elapsed / scroll_duration) as f32;
                    let total_travel = rect.width() + text_w + 24.0;
                    let x = rect.right() + 12.0 - progress * total_travel;
                    let right_edge = x + text_w + 18.0;
                    if right_edge > scroll_lane_right_edge[lane] {
                        scroll_lane_right_edge[lane] = right_edge;
                    }
                    let y = rect.top() + top_pad + (lane as f32) * line_height;
                    if y + line_height <= safe_bottom + 1.0 {
                        let pos = Pos2::new(x, y);
                        draw_outlined_text(painter, pos, Align2::LEFT_TOP, &item.text, font_id, color, shadow_color);
                        drawn += 1;
                    }
                }
            }
        }

        // Pass 2: Assign and lock lanes for newly entering danmu
        for idx in new_indices {
            if drawn >= MAX_ONSCREEN {
                break;
            }
            let item = &self.items[idx];
            let elapsed = current_time - item.time_sec;
            let size_mul = match item.size {
                0 => 0.82,
                2 => 1.24,
                _ => 1.0,
            };
            let font_size = (base_font * size_mul).clamp(12.0, 52.0);
            let font_id = FontId::proportional(font_size);
            let color = Color32::from_rgba_unmultiplied(
                item.color[0],
                item.color[1],
                item.color[2],
                alpha,
            );

            match item.position {
                // Top fixed
                1 => {
                    if let Some(lane) = top_lane_used.iter().position(|u| !*u) {
                        top_lane_used[lane] = true;
                        self.active_lanes.insert(idx, lane);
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
                    if let Some(lane) = bottom_lane_used.iter().position(|u| !*u) {
                        bottom_lane_used[lane] = true;
                        self.active_lanes.insert(idx, lane);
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
                    let galley = painter.layout_no_wrap(item.text.clone(), font_id.clone(), Color32::WHITE);
                    let text_w = galley.size().x;
                    let progress = (elapsed / scroll_duration) as f32;
                    let total_travel = rect.width() + text_w + 24.0;
                    let x = rect.right() + 12.0 - progress * total_travel;
                    let right_edge = x + text_w + 18.0;

                    // Pick first lane with no overlap at entry, else lane with smallest right edge
                    let chosen_lane = scroll_lane_right_edge
                        .iter()
                        .position(|&prev_right| prev_right < x)
                        .unwrap_or_else(|| {
                            scroll_lane_right_edge
                                .iter()
                                .enumerate()
                                .min_by(|a, b| a.1.total_cmp(b.1))
                                .map(|(i, _)| i)
                                .unwrap_or(0)
                        });

                    scroll_lane_right_edge[chosen_lane] = right_edge;
                    self.active_lanes.insert(idx, chosen_lane);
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
