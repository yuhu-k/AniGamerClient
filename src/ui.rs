//! Custom native Rust video player UI built with `eframe` / `egui`.

use crate::api::{load_target, Episode, LoadedAnime, QualityVariant};
use crate::auth::{extension_dir, extract_baha_id, login_via_personal_chrome, ChromeLoginResult};
use crate::config::AppConfig;
use crate::danmu::DanmuEngine;
use crate::player::{MpvPlayer, PlaybackState};
use egui::{
    Align, Color32, Frame, Key, Layout, Margin, RichText, Rounding, ScrollArea, Sense, Slider,
    Stroke, Vec2, ViewportCommand,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

enum AsyncEvent {
    Loaded(Result<LoadedAnime, String>),
    ChromeLoginDone(Result<ChromeLoginResult, String>),
}

pub struct AniPlayerApp {
    rt: tokio::runtime::Runtime,
    player: Arc<MpvPlayer>,
    danmu: DanmuEngine,
    config: AppConfig,

    tx: Sender<AsyncEvent>,
    rx: Receiver<AsyncEvent>,

    // Navigation & metadata
    input_text: String,
    current_sn: Option<String>,
    title: String,
    episodes: Vec<Episode>,
    master_url: Option<String>,
    qualities: Vec<QualityVariant>,
    active_quality: String,

    // Status & UI state
    loading: bool,
    chrome_login_in_progress: bool,
    chrome_login_cancel: Option<Arc<AtomicBool>>,
    baha_id: Option<String>,
    notice: Option<String>,
    toast: Option<(String, Instant)>,
    show_sidebar: bool,
    show_settings: bool,
    show_danmu_popup: bool,
    is_fullscreen: bool,
    last_mouse_move: Instant,

    // Settings editor draft
    draft_cookie: String,
    draft_ua: String,

    // Seeking
    dragging_seek: bool,
    seek_preview: f64,
}

impl AniPlayerApp {
    pub fn new(
        rt: tokio::runtime::Runtime,
        player: Arc<MpvPlayer>,
        config: AppConfig,
        initial_target: String,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        player.set_http_headers(&config.cookie, &config.user_agent);

        let draft_cookie = config.cookie.clone();
        let draft_ua = config.user_agent.clone();
        let baha_id = extract_baha_id(&config.cookie);

        let mut app = Self {
            rt,
            player,
            danmu: DanmuEngine::new(),
            config,
            tx,
            rx,
            input_text: initial_target.clone(),
            current_sn: None,
            title: "巴哈姆特動畫瘋 Rust Player".to_string(),
            episodes: Vec::new(),
            master_url: None,
            qualities: Vec::new(),
            active_quality: "Auto".to_string(),
            loading: false,
            chrome_login_in_progress: false,
            chrome_login_cancel: None,
            baha_id,
            notice: None,
            toast: None,
            show_sidebar: false,
            show_settings: false,
            show_danmu_popup: false,
            is_fullscreen: false,
            last_mouse_move: Instant::now(),
            draft_cookie,
            draft_ua,
            dragging_seek: false,
            seek_preview: 0.0,
        };

        app.trigger_load(initial_target);
        app
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn trigger_load(&mut self, raw: String) {
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        self.input_text = trimmed.clone();
        self.loading = true;
        self.notice = None;

        let tx = self.tx.clone();
        let cookie = self.config.cookie.clone();
        let ua = self.config.user_agent.clone();

        self.rt.spawn(async move {
            let res = load_target(&trimmed, &cookie, &ua)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(AsyncEvent::Loaded(res));
        });
    }

    fn start_chrome_login(&mut self) {
        if self.chrome_login_in_progress {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.chrome_login_cancel = Some(Arc::clone(&cancel));
        self.chrome_login_in_progress = true;
        self.notice = None;
        self.set_toast("已以您的個人 Chrome 開啟登入頁面，等待同步 Cookie...");

        let tx = self.tx.clone();
        let sn = self.current_sn.clone();
        self.rt.spawn(async move {
            let res = login_via_personal_chrome(sn, cancel)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(AsyncEvent::ChromeLoginDone(res));
        });
    }

    fn cancel_chrome_login(&mut self) {
        if let Some(ref flag) = self.chrome_login_cancel {
            flag.store(true, Ordering::Relaxed);
        }
        self.chrome_login_in_progress = false;
        self.chrome_login_cancel = None;
        self.set_toast("已取消 Chrome 登入");
    }

    fn logout(&mut self) {
        self.draft_cookie.clear();
        self.config.cookie.clear();
        self.baha_id = None;
        let _ = self.config.save();
        self.set_toast("已登出並清除本機儲存的 Cookie");
    }

    fn handle_async_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                AsyncEvent::Loaded(Ok(loaded)) => {
                    self.loading = false;
                    self.current_sn = loaded.sn.clone();
                    self.title = loaded.title;
                    self.episodes = loaded.episodes;
                    self.master_url = loaded.master_url.clone();
                    self.qualities = loaded.qualities;
                    self.notice = loaded.notice;
                    self.danmu.set_items(loaded.danmu);

                    if !self.episodes.is_empty() {
                        self.show_sidebar = true;
                    }

                    // Pick preferred quality if available, else master_url
                    if let Some(pref) = self
                        .qualities
                        .iter()
                        .find(|q| q.label.eq_ignore_ascii_case(&self.config.preferred_quality))
                        .or_else(|| self.qualities.first())
                    {
                        self.active_quality = pref.label.clone();
                        let url = pref.url.clone();
                        self.start_playback(&url, None);
                    } else if let Some(url) = loaded.master_url {
                        self.active_quality = "Auto".to_string();
                        self.start_playback(&url, None);
                    } else {
                        self.player.stop();
                    }

                    if self.danmu.len() > 0 {
                        self.set_toast(format!("已載入 {} 則彈幕", self.danmu.len()));
                    }
                }
                AsyncEvent::Loaded(Err(err)) => {
                    self.loading = false;
                    self.notice = Some(err);
                }
                AsyncEvent::ChromeLoginDone(Ok(res)) => {
                    self.chrome_login_in_progress = false;
                    self.chrome_login_cancel = None;
                    self.baha_id = Some(res.baha_id.clone());
                    self.config.cookie = res.cookie_header.clone();
                    if !res.user_agent.is_empty() {
                        self.config.user_agent = res.user_agent.clone();
                    }
                    self.draft_cookie = self.config.cookie.clone();
                    self.draft_ua = self.config.user_agent.clone();
                    let _ = self.config.save();

                    // Bring the native Rust player back to focus and reload the video
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                    self.set_toast(format!("✅ 登入成功：{}，正在載入影片...", res.baha_id));
                    let target = self.input_text.clone();
                    self.trigger_load(target);
                }
                AsyncEvent::ChromeLoginDone(Err(err)) => {
                    self.chrome_login_in_progress = false;
                    self.chrome_login_cancel = None;
                    self.notice = Some(err);
                }
            }
        }
    }

    fn start_playback(&mut self, url: &str, resume_sec: Option<f64>) {
        self.player
            .set_http_headers(&self.config.cookie, &self.config.user_agent);
        if let Err(e) = self.player.load_url(url, resume_sec) {
            self.notice = Some(format!("播放器啟動失敗：{e}"));
        }
    }

    fn switch_quality(&mut self, label: String, url: String) {
        let pos = self.player.state().position;
        self.active_quality = label.clone();
        self.config.preferred_quality = label.clone();
        let _ = self.config.save();
        self.start_playback(&url, Some(pos));
        self.set_toast(format!("已切換畫質：{label}"));
    }

    fn step_episode(&mut self, delta: isize) {
        if let Some(idx) = self.episodes.iter().position(|e| e.active) {
            let next = idx as isize + delta;
            if next >= 0 && (next as usize) < self.episodes.len() {
                let ep = self.episodes[next as usize].clone();
                self.set_toast(format!("切換至第 {} 集", ep.label));
                self.trigger_load(ep.sn);
            }
        }
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.is_fullscreen = !self.is_fullscreen;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.is_fullscreen));
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context, state: &PlaybackState) {
        if ctx.wants_keyboard_input() || self.show_settings {
            return;
        }

        ctx.input(|i| {
            if i.key_pressed(Key::Space) {
                self.player.toggle_pause();
                self.last_mouse_move = Instant::now();
            }
            if i.key_pressed(Key::ArrowLeft) {
                self.player.seek_relative(-5.0);
                self.set_toast("快退 5 秒");
            }
            if i.key_pressed(Key::ArrowRight) {
                self.player.seek_relative(5.0);
                self.set_toast("快進 5 秒");
            }
            if i.key_pressed(Key::ArrowUp) {
                let v = (state.volume + 5.0).clamp(0.0, 150.0);
                self.player.set_volume(v);
                self.config.volume = v;
                self.set_toast(format!("音量 {}%", v.round() as i32));
            }
            if i.key_pressed(Key::ArrowDown) {
                let v = (state.volume - 5.0).clamp(0.0, 150.0);
                self.player.set_volume(v);
                self.config.volume = v;
                self.set_toast(format!("音量 {}%", v.round() as i32));
            }
            if i.key_pressed(Key::K) {
                self.player.seek_relative(85.0);
                self.set_toast("跳過 OP / ED (+85s)");
            }
            if i.key_pressed(Key::D) {
                self.config.danmu_enabled = !self.config.danmu_enabled;
                let _ = self.config.save();
                self.set_toast(if self.config.danmu_enabled {
                    "彈幕：開啟"
                } else {
                    "彈幕：關閉"
                });
            }
            if i.key_pressed(Key::S) {
                self.show_sidebar = !self.show_sidebar;
            }
            if i.key_pressed(Key::M) {
                self.player.set_muted(!state.muted);
                self.set_toast(if !state.muted { "靜音" } else { "取消靜音" });
            }
            if i.key_pressed(Key::F) || i.key_pressed(Key::F11) {
                self.toggle_fullscreen(ctx);
            }
            if i.key_pressed(Key::Escape) && self.is_fullscreen {
                self.toggle_fullscreen(ctx);
            }
        });
    }
}

impl eframe::App for AniPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_async_events(ctx);

        // Track pointer movement for OSD auto-hide
        if ctx.input(|i| i.pointer.delta().length_sq() > 0.5 || i.pointer.any_down()) {
            self.last_mouse_move = Instant::now();
        }

        let state = self.player.state();
        self.handle_shortcuts(ctx, &state);

        // Keep smooth danmu & seekbar updates while playing or waiting for Chrome login
        if !state.paused || self.loading || self.chrome_login_in_progress {
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        let osd_visible = !self.is_fullscreen
            || self.last_mouse_move.elapsed() < Duration::from_secs(3)
            || state.paused
            || self.show_danmu_popup
            || self.dragging_seek;

        // Top navigation bar (hidden in idle fullscreen)
        if !self.is_fullscreen || osd_visible {
            egui::TopBottomPanel::top("top_bar")
                .frame(
                    Frame::none()
                        .fill(Color32::from_rgb(18, 20, 26))
                        .inner_margin(Margin::symmetric(10.0, 6.0)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("▶ 動畫瘋")
                                .strong()
                                .color(Color32::from_rgb(0, 180, 216)),
                        );

                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.input_text)
                                .hint_text("輸入 sn (如 53391)、動畫瘋網址、.m3u8 或本機影片路徑...")
                                .desired_width(340.0),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            let target = self.input_text.clone();
                            self.trigger_load(target);
                        }

                        if ui.button(if self.loading { "載入中..." } else { "播放" }).clicked() {
                            let target = self.input_text.clone();
                            self.trigger_load(target);
                        }

                        ui.separator();

                        ui.label(
                            RichText::new(&self.title)
                                .color(Color32::from_gray(230))
                                .strong(),
                        );

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("⚙ 設定").clicked() {
                                self.draft_cookie = self.config.cookie.clone();
                                self.draft_ua = self.config.user_agent.clone();
                                self.show_settings = true;
                            }

                            if self.chrome_login_in_progress {
                                if ui.button("✖ 取消登入").clicked() {
                                    self.cancel_chrome_login();
                                }
                                ui.label(
                                    RichText::new("等待 Chrome 登入中...")
                                        .color(Color32::from_rgb(255, 196, 61)),
                                );
                            } else if let Some(ref uid) = self.baha_id.clone() {
                                ui.menu_button(
                                    RichText::new(format!("👤 {uid}"))
                                        .color(Color32::from_rgb(110, 231, 183)),
                                    |ui| {
                                        if ui.button("🔄 用 Chrome 重新登入 / 刷新 Cookie").clicked() {
                                            ui.close_menu();
                                            self.start_chrome_login();
                                        }
                                        if ui.button("🚪 登出並清除 Cookie").clicked() {
                                            ui.close_menu();
                                            self.logout();
                                        }
                                    },
                                );
                            } else if ui
                                .button(
                                    RichText::new("🔑 Chrome 登入")
                                        .color(Color32::from_rgb(125, 211, 252))
                                        .strong(),
                                )
                                .on_hover_text("開啟 Chrome 完成巴哈姆特登入後自動同步 Cookie 並跳回播放")
                                .clicked()
                            {
                                self.start_chrome_login();
                            }

                            let ep_label = if self.episodes.is_empty() {
                                "集數".to_string()
                            } else {
                                format!("集數 ({})", self.episodes.len())
                            };
                            if ui.selectable_label(self.show_sidebar, ep_label).clicked() {
                                self.show_sidebar = !self.show_sidebar;
                            }
                        });
                    });
                });
        }

        // Optional right episode sidebar
        if self.show_sidebar && !self.is_fullscreen {
            egui::SidePanel::right("episode_sidebar")
                .default_width(210.0)
                .resizable(true)
                .frame(
                    Frame::none()
                        .fill(Color32::from_rgb(20, 22, 28))
                        .inner_margin(Margin::same(10.0)),
                )
                .show(ctx, |ui| {
                    ui.heading(RichText::new("集數列表").size(16.0).color(Color32::WHITE));
                    ui.separator();

                    if self.episodes.is_empty() {
                        ui.label(
                            RichText::new("尚未偵測到集數列表")
                                .color(Color32::from_gray(140)),
                        );
                    } else {
                        ScrollArea::vertical().show(ui, |ui| {
                            let mut clicked_sn: Option<(String, String)> = None;
                            for ep in &self.episodes {
                                let label = format!("第 {} 集", ep.label);
                                let resp = ui.add_sized(
                                    Vec2::new(ui.available_width(), 28.0),
                                    egui::SelectableLabel::new(ep.active, label),
                                );
                                if resp.clicked() {
                                    clicked_sn = Some((ep.sn.clone(), ep.label.clone()));
                                }
                            }
                            if let Some((sn, label)) = clicked_sn {
                                self.set_toast(format!("載入第 {label} 集"));
                                self.trigger_load(sn);
                            }
                        });
                    }
                });
        }

        // Main Video + Danmu + Floating OSD Canvas
        egui::CentralPanel::default()
            .frame(Frame::none().fill(Color32::BLACK))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let resp = ui.allocate_rect(rect, Sense::click());

                if resp.clicked() {
                    self.player.toggle_pause();
                    self.last_mouse_move = Instant::now();
                }
                if resp.double_clicked() {
                    self.toggle_fullscreen(ctx);
                }

                // 1. Hardware-accelerated libmpv OpenGL frame
                let player = Arc::clone(&self.player);
                let egui_ctx = ctx.clone();
                let callback = egui_glow::CallbackFn::new(move |info, painter| {
                    player.render_gl(painter.gl(), &egui_ctx, info);
                });
                ui.painter().add(egui::PaintCallback {
                    rect,
                    callback: Arc::new(callback),
                });

                // 2. Native 60fps Rust Danmu overlay
                let danmu_painter = ui.painter().with_clip_rect(rect);
                self.danmu
                    .render(&danmu_painter, rect, state.position, &self.config);

                // 3. Loading / Chrome Login / Notice overlay banner
                if self.chrome_login_in_progress {
                    let ext_path = extension_dir().display().to_string();
                    let mut copy_ext = false;
                    let mut open_manual = false;
                    let mut cancel_login = false;
                    egui::Area::new(egui::Id::new("chrome_login_card"))
                        .fixed_pos(rect.center() - Vec2::new(260.0, 95.0))
                        .show(ctx, |ui| {
                            Frame::none()
                                .fill(Color32::from_rgba_unmultiplied(18, 22, 30, 240))
                                .rounding(Rounding::same(10.0))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(56, 189, 248)))
                                .inner_margin(Margin::same(18.0))
                                .show(ui, |ui| {
                                    ui.set_max_width(520.0);
                                    ui.label(
                                        RichText::new("🔑 已使用您的個人 Chrome 開啟登入頁面")
                                            .strong()
                                            .size(16.0)
                                            .color(Color32::from_rgb(125, 211, 252)),
                                    );
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(
                                            "若已安裝本專案附帶的 Chrome 擴充功能，登入後會自動同步 Cookie、關閉分頁並跳回播放。\n\
                                            首次使用請在個人 Chrome 開啟 chrome://extensions → 開啟「開發人員模式」→「載入未封裝項目」選擇：",
                                        )
                                        .color(Color32::from_gray(225)),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(&ext_path)
                                            .monospace()
                                            .size(12.0)
                                            .color(Color32::from_rgb(110, 231, 183)),
                                    );
                                    ui.add_space(10.0);
                                    ui.horizontal(|ui| {
                                        if ui.button("📋 複製擴充功能路徑").clicked() {
                                            copy_ext = true;
                                        }
                                        if ui.button("手動貼上 Cookie").clicked() {
                                            open_manual = true;
                                        }
                                        if ui.button("✖ 取消").clicked() {
                                            cancel_login = true;
                                        }
                                    });
                                });
                        });
                    if copy_ext {
                        ctx.copy_text(ext_path);
                        self.set_toast("已複製 chrome-extension 路徑");
                    }
                    if open_manual {
                        self.cancel_chrome_login();
                        self.show_settings = true;
                    }
                    if cancel_login {
                        self.cancel_chrome_login();
                    }
                } else if self.loading || state.buffering {
                    let msg = if self.loading {
                        "正在解析動畫瘋串流與彈幕..."
                    } else {
                        "緩衝中..."
                    };
                    draw_center_badge(ui, rect, msg, Color32::from_rgb(0, 180, 216));
                } else if let Some(ref notice) = self.notice.clone() {
                    let mut trigger_login = false;
                    draw_notice_card(
                        ui,
                        rect,
                        notice,
                        &mut self.show_settings,
                        &mut trigger_login,
                    );
                    if trigger_login {
                        self.start_chrome_login();
                    }
                }

                // 4. Toast notification
                if let Some((ref text, at)) = self.toast {
                    if at.elapsed() < Duration::from_secs(2) {
                        egui::Area::new(egui::Id::new("toast_area"))
                            .fixed_pos(rect.left_top() + Vec2::new(16.0, 16.0))
                            .show(ctx, |ui| {
                                Frame::none()
                                    .fill(Color32::from_rgba_unmultiplied(15, 18, 24, 215))
                                    .rounding(Rounding::same(6.0))
                                    .inner_margin(Margin::symmetric(12.0, 6.0))
                                    .show(ui, |ui| {
                                        ui.label(RichText::new(text).color(Color32::WHITE));
                                    });
                            });
                    }
                }

                // 5. Floating Dark OSD Control Bar
                if osd_visible {
                    self.draw_osd_bar(ctx, rect, &state);
                }
            });

        // Settings / Cookie modal
        if self.show_settings {
            self.draw_settings_modal(ctx);
        }
    }

    fn on_exit(&mut self, gl: Option<&egui_glow::glow::Context>) {
        let _ = self.config.save();
        if let Some(gl) = gl {
            self.player.destroy_gl(gl);
        }
    }
}

impl AniPlayerApp {
    fn draw_osd_bar(&mut self, ctx: &egui::Context, video_rect: egui::Rect, state: &PlaybackState) {
        let bar_height = 76.0;
        let bar_pos = egui::pos2(video_rect.left() + 12.0, video_rect.bottom() - bar_height - 10.0);
        let bar_width = (video_rect.width() - 24.0).max(320.0);

        egui::Area::new(egui::Id::new("osd_bar"))
            .fixed_pos(bar_pos)
            .show(ctx, |ui| {
                Frame::none()
                    .fill(Color32::from_rgba_unmultiplied(14, 16, 22, 220))
                    .rounding(Rounding::same(10.0))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 28)))
                    .inner_margin(Margin::symmetric(12.0, 8.0))
                    .show(ui, |ui| {
                        ui.set_width(bar_width - 24.0);

                        // Row 1: Seekbar
                        let duration = state.duration.max(1.0);
                        let mut seek_val = if self.dragging_seek {
                            self.seek_preview
                        } else {
                            state.position.clamp(0.0, duration)
                        };

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format_time(seek_val))
                                    .monospace()
                                    .size(12.0)
                                    .color(Color32::WHITE),
                            );

                            let slider_w = (ui.available_width() - 58.0).max(80.0);
                            ui.spacing_mut().slider_width = slider_w;
                            let resp = ui.add(
                                Slider::new(&mut seek_val, 0.0..=duration)
                                    .show_value(false)
                                    .trailing_fill(true),
                            );
                            if resp.dragged() {
                                self.dragging_seek = true;
                                self.seek_preview = seek_val;
                            }
                            if resp.drag_stopped() || (resp.clicked() && !self.dragging_seek) {
                                self.dragging_seek = false;
                                self.player.seek_absolute(seek_val);
                            }

                            ui.label(
                                RichText::new(format_time(state.duration))
                                    .monospace()
                                    .size(12.0)
                                    .color(Color32::from_gray(180)),
                            );
                        });

                        ui.add_space(4.0);

                        // Row 2: Playback controls
                        ui.horizontal(|ui| {
                            if ui
                                .button(if state.paused { "▶ 播放" } else { "⏸ 暫停" })
                                .clicked()
                            {
                                self.player.toggle_pause();
                            }

                            if ui.button("⏮ 上一集").clicked() {
                                self.step_episode(-1);
                            }
                            if ui.button("⏭ 下一集").clicked() {
                                self.step_episode(1);
                            }
                            if ui.button("+85s OP").on_hover_text("跳過片頭/片尾 (K)").clicked() {
                                self.player.seek_relative(85.0);
                                self.set_toast("跳過 85 秒");
                            }

                            ui.separator();

                            // Volume
                            if ui
                                .button(if state.muted || state.volume <= 0.1 {
                                    "🔇"
                                } else {
                                    "🔊"
                                })
                                .clicked()
                            {
                                self.player.set_muted(!state.muted);
                            }
                            let mut vol = state.volume;
                            ui.spacing_mut().slider_width = 75.0;
                            if ui
                                .add(Slider::new(&mut vol, 0.0..=150.0).show_value(false))
                                .changed()
                            {
                                self.player.set_volume(vol);
                                self.config.volume = vol;
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .button(if self.is_fullscreen { "🗗 退出全螢幕" } else { "⛶ 全螢幕" })
                                    .clicked()
                                {
                                    self.toggle_fullscreen(ctx);
                                }

                                // Speed selector
                                egui::ComboBox::from_id_salt("speed_combo")
                                    .selected_text(format!("{:.2}x", state.speed))
                                    .width(58.0)
                                    .show_ui(ui, |ui| {
                                        for spd in [0.5, 0.75, 1.0, 1.25, 1.5, 2.0] {
                                            if ui
                                                .selectable_label(
                                                    (state.speed - spd).abs() < 0.05,
                                                    format!("{spd:.2}x"),
                                                )
                                                .clicked()
                                            {
                                                self.player.set_speed(spd);
                                            }
                                        }
                                    });

                                // Quality selector
                                let mut quality_switch: Option<(String, String)> = None;
                                egui::ComboBox::from_id_salt("quality_combo")
                                    .selected_text(&self.active_quality)
                                    .width(68.0)
                                    .show_ui(ui, |ui| {
                                        if let Some(ref master) = self.master_url {
                                            if ui
                                                .selectable_label(self.active_quality == "Auto", "Auto")
                                                .clicked()
                                            {
                                                quality_switch =
                                                    Some(("Auto".to_string(), master.clone()));
                                            }
                                        }
                                        for q in &self.qualities {
                                            if ui
                                                .selectable_label(
                                                    self.active_quality == q.label,
                                                    &q.label,
                                                )
                                                .clicked()
                                            {
                                                quality_switch =
                                                    Some((q.label.clone(), q.url.clone()));
                                            }
                                        }
                                    });
                                if let Some((lbl, url)) = quality_switch {
                                    self.switch_quality(lbl, url);
                                }

                                // Danmu settings toggle
                                if ui
                                    .selectable_label(self.show_danmu_popup, "彈幕設定")
                                    .clicked()
                                {
                                    self.show_danmu_popup = !self.show_danmu_popup;
                                }

                                // Danmu on/off
                                let danmu_btn_text = if self.config.danmu_enabled {
                                    format!("彈幕:開 ({})", self.danmu.len())
                                } else {
                                    "彈幕:關".to_string()
                                };
                                if ui
                                    .selectable_label(self.config.danmu_enabled, danmu_btn_text)
                                    .clicked()
                                {
                                    self.config.danmu_enabled = !self.config.danmu_enabled;
                                    let _ = self.config.save();
                                }
                            });
                        });
                    });
            });

        // Floating Danmu settings popover
        if self.show_danmu_popup {
            egui::Window::new("彈幕外觀設定")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -96.0))
                .show(ctx, |ui| {
                    let mut changed = false;
                    changed |= ui
                        .add(
                            Slider::new(&mut self.config.danmu_opacity, 0.15..=1.0)
                                .text("透明度"),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            Slider::new(&mut self.config.danmu_font_scale, 0.6..=1.8)
                                .text("字體大小"),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            Slider::new(&mut self.config.danmu_speed, 0.5..=2.0)
                                .text("滾動速度"),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            Slider::new(&mut self.config.danmu_area_ratio, 0.25..=1.0)
                                .text("顯示區域"),
                        )
                        .changed();
                    if changed {
                        let _ = self.config.save();
                    }
                });
        }
    }

    fn draw_settings_modal(&mut self, ctx: &egui::Context) {
        let mut open = self.show_settings;
        egui::Window::new("帳號 Cookie 與播放器設定")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(540.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "貼上從瀏覽器複製的巴哈姆特 Cookie（支援 Cookie: 字串或 Cookie-Editor JSON）：",
                    )
                    .color(Color32::from_gray(220)),
                );
                ui.add_space(4.0);
                ui.add(
                    egui::TextEdit::multiline(&mut self.draft_cookie)
                        .desired_rows(5)
                        .desired_width(f32::INFINITY)
                        .hint_text("BAHAID=...; BAHARUNE=...; cf_clearance=..."),
                );

                ui.add_space(8.0);
                ui.label("User-Agent（建議與擷取 Cookie 的瀏覽器一致）：");
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft_ua)
                        .desired_width(f32::INFINITY),
                );

                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("設定檔路徑：{}", AppConfig::config_path().display()))
                        .size(11.0)
                        .color(Color32::from_gray(150)),
                );

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("🔑 使用 Chrome 登入並同步").clicked() {
                        self.show_settings = false;
                        self.start_chrome_login();
                    }
                    if ui.button("儲存並重新載入").clicked() {
                        self.config.cookie = AppConfig::normalize_cookie_input(&self.draft_cookie);
                        self.config.user_agent = self.draft_ua.trim().to_string();
                        self.baha_id = extract_baha_id(&self.config.cookie);
                        if let Err(e) = self.config.save() {
                            self.set_toast(format!("儲存失敗：{e}"));
                        } else {
                            self.set_toast("已儲存 Cookie 設定並重新載入");
                            let target = self.input_text.clone();
                            self.show_settings = false;
                            self.trigger_load(target);
                        }
                    }
                    if ui.button("登出 / 清除 Cookie").clicked() {
                        self.logout();
                    }
                });
            });
        if !open {
            self.show_settings = false;
        }
    }
}

fn draw_center_badge(ui: &mut egui::Ui, rect: egui::Rect, text: &str, accent: Color32) {
    egui::Area::new(egui::Id::new("center_badge"))
        .fixed_pos(rect.center() - Vec2::new(140.0, 24.0))
        .show(ui.ctx(), |ui| {
            Frame::none()
                .fill(Color32::from_rgba_unmultiplied(15, 18, 24, 225))
                .rounding(Rounding::same(8.0))
                .stroke(Stroke::new(1.0_f32, accent))
                .inner_margin(Margin::symmetric(18.0, 10.0))
                .show(ui, |ui| {
                    ui.label(RichText::new(text).color(Color32::WHITE).size(15.0));
                });
        });
}

fn draw_notice_card(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    notice: &str,
    show_settings: &mut bool,
    trigger_chrome_login: &mut bool,
) {
    egui::Area::new(egui::Id::new("notice_card"))
        .fixed_pos(rect.center() - Vec2::new(240.0, 70.0))
        .show(ui.ctx(), |ui| {
            Frame::none()
                .fill(Color32::from_rgba_unmultiplied(22, 24, 32, 238))
                .rounding(Rounding::same(10.0))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(240, 165, 0)))
                .inner_margin(Margin::same(18.0))
                .show(ui, |ui| {
                    ui.set_max_width(480.0);
                    ui.label(
                        RichText::new("⚠ 播放提示")
                            .strong()
                            .size(16.0)
                            .color(Color32::from_rgb(255, 196, 61)),
                    );
                    ui.add_space(6.0);
                    ui.label(RichText::new(notice).color(Color32::from_gray(230)));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui
                            .button(
                                RichText::new("🔑 使用 Chrome 登入並同步 Cookie")
                                    .strong()
                                    .color(Color32::from_rgb(125, 211, 252)),
                            )
                            .clicked()
                        {
                            *trigger_chrome_login = true;
                        }
                        if ui.button("手動設定 Cookie").clicked() {
                            *show_settings = true;
                        }
                    });
                });
        });
}

fn format_time(sec: f64) -> String {
    let total = sec.max(0.0).floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}
