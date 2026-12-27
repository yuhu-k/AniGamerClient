//! Custom native Rust video player UI built with `eframe` / `egui`.

use crate::api::{
    fetch_cover_rgba, fetch_home_recent, load_target, search_anime, Episode, HomeAnimeCard,
    LoadedAnime, QualityVariant, ANI_ORIGIN,
};
use crate::auth::{clear_chrome_profile, extract_baha_id, login_via_chrome, ChromeLoginResult};
use crate::config::AppConfig;
use crate::danmu::DanmuEngine;
use crate::enhance::{
    download_anime4k_shaders, is_anime4k_installed, InterpMode, TargetFps, TargetResolution,
    UpscaleMode,
};
use crate::player::{MpvPlayer, PlaybackState};
use crate::theme::{
    ACCENT, ACCENT_BRIGHT, ACCENT_SOFT, BG_BASE, BG_CARD, BG_CARD_HOVER, BG_ELEVATED, BG_GLASS,
    BG_HEADER, BG_THEATER, BORDER_HOVER, BORDER_SUBTLE, GOLD, GOLD_BG, GREEN_OK, TEAL, TEAL_SOFT,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use egui::epaint::Shadow;
use egui::{
    Align, Color32, ColorImage, CornerRadius, Frame, Key, Layout, Margin, RichText, ScrollArea,
    Sense, Slider, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2, ViewportCommand,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Home,
    Player,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HomeFilter {
    All,
    Favorites,
    Search,
}

enum AsyncEvent {
    Loaded(Result<LoadedAnime, String>),
    ChromeLoginDone(Result<ChromeLoginResult, String>),
    HomeLoaded(Result<Vec<HomeAnimeCard>, String>),
    SearchLoaded {
        keyword: String,
        result: Result<Vec<HomeAnimeCard>, String>,
    },
    CoverLoaded {
        url: String,
        width: usize,
        height: usize,
        rgba: Vec<u8>,
    },
    Anime4kDownloaded(Result<usize, String>),
}

pub struct AniPlayerApp {
    rt: tokio::runtime::Runtime,
    player: Arc<MpvPlayer>,
    danmu: DanmuEngine,
    config: AppConfig,

    tx: Sender<AsyncEvent>,
    rx: Receiver<AsyncEvent>,

    // Navigation & metadata
    view_mode: ViewMode,
    input_text: String,
    current_sn: Option<String>,
    title: String,
    episodes: Vec<Episode>,
    master_url: Option<String>,
    qualities: Vec<QualityVariant>,
    active_quality: String,

    // Home page (recently updated anime, favorites & full-site search)
    home_cards: Vec<HomeAnimeCard>,
    home_loading: bool,
    home_error: Option<String>,
    home_filter: HomeFilter,
    home_search: String,
    search_results: Vec<HomeAnimeCard>,
    search_loading: bool,
    search_keyword_active: String,
    cover_textures: HashMap<String, TextureHandle>,
    cover_loading: HashSet<String>,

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
    show_enhance_popup: bool,
    show_stats_hud: bool,
    frame_times: VecDeque<Instant>,
    anime4k_downloading: bool,
    pending_upscale_after_dl: Option<UpscaleMode>,
    is_fullscreen: bool,
    last_mouse_move: Instant,
    last_pointer_pos: Option<egui::Pos2>,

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
        initial_target: Option<String>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        player.set_http_headers(&config.cookie, &config.user_agent);

        let draft_cookie = config.cookie.clone();
        let draft_ua = config.user_agent.clone();
        let baha_id = extract_baha_id(&config.cookie);
        let start_in_player = initial_target.is_some();

        let mut app = Self {
            rt,
            player,
            danmu: DanmuEngine::new(),
            config,
            tx,
            rx,
            view_mode: if start_in_player {
                ViewMode::Player
            } else {
                ViewMode::Home
            },
            input_text: initial_target.clone().unwrap_or_default(),
            current_sn: None,
            title: "巴哈姆特動畫瘋 Rust Player".to_string(),
            episodes: Vec::new(),
            master_url: None,
            qualities: Vec::new(),
            active_quality: "Auto".to_string(),
            home_cards: Vec::new(),
            home_loading: false,
            home_error: None,
            home_filter: HomeFilter::All,
            home_search: String::new(),
            search_results: Vec::new(),
            search_loading: false,
            search_keyword_active: String::new(),
            cover_textures: HashMap::new(),
            cover_loading: HashSet::new(),
            loading: false,
            chrome_login_in_progress: false,
            chrome_login_cancel: None,
            baha_id,
            notice: None,
            toast: None,
            show_sidebar: false,
            show_settings: false,
            show_danmu_popup: false,
            show_enhance_popup: false,
            show_stats_hud: false,
            frame_times: VecDeque::with_capacity(180),
            anime4k_downloading: false,
            pending_upscale_after_dl: None,
            is_fullscreen: false,
            last_mouse_move: Instant::now(),
            last_pointer_pos: None,
            draft_cookie,
            draft_ua,
            dragging_seek: false,
            seek_preview: 0.0,
        };

        if let Some(target) = initial_target {
            app.trigger_load(target);
        } else {
            app.trigger_load_home();
        }
        app.apply_enhancement_silent();
        app
    }

    fn apply_enhancement_silent(&mut self) {
        let upscale = if self.config.upscale_mode.needs_anime4k() && !is_anime4k_installed() {
            UpscaleMode::HighQuality
        } else {
            self.config.upscale_mode
        };
        let _ = self.player.apply_enhancement(
            upscale,
            self.config.target_resolution,
            self.config.interp_mode,
            self.config.target_fps,
            self.config.deband,
        );
    }

    fn select_upscale_mode(&mut self, mode: UpscaleMode) {
        if mode.needs_anime4k() && !is_anime4k_installed() {
            self.pending_upscale_after_dl = Some(mode);
            self.start_anime4k_download();
            return;
        }
        self.config.upscale_mode = mode;
        let _ = self.config.save();
        match self.player.apply_enhancement(
            self.config.upscale_mode,
            self.config.target_resolution,
            self.config.interp_mode,
            self.config.target_fps,
            self.config.deband,
        ) {
            Ok(()) => self.set_toast(format!("畫質增強：{}", mode.label())),
            Err(e) => self.set_toast(format!("套用增強失敗：{e}")),
        }
    }

    fn select_target_resolution(&mut self, res: TargetResolution) {
        self.config.target_resolution = res;
        let _ = self.config.save();
        match self.player.apply_enhancement(
            self.config.upscale_mode,
            self.config.target_resolution,
            self.config.interp_mode,
            self.config.target_fps,
            self.config.deband,
        ) {
            Ok(()) => self.set_toast(format!("超分解析度：{}", res.label())),
            Err(e) => self.set_toast(format!("套用解析度失敗：{e}")),
        }
    }

    fn select_interp_mode(&mut self, mode: InterpMode) {
        self.config.interp_mode = mode;
        if mode == InterpMode::Off {
            self.config.target_fps = TargetFps::Native;
        } else if self.config.target_fps == TargetFps::Native {
            self.config.target_fps = TargetFps::Fps60;
        }
        let _ = self.config.save();
        match self.player.apply_enhancement(
            self.config.upscale_mode,
            self.config.target_resolution,
            self.config.interp_mode,
            self.config.target_fps,
            self.config.deband,
        ) {
            Ok(()) => self.set_toast(format!(
                "補幀：{} ({})",
                mode.label(),
                self.config.target_fps.short_label()
            )),
            Err(e) => self.set_toast(format!("套用補幀失敗：{e}")),
        }
    }

    fn select_target_fps(&mut self, fps: TargetFps) {
        self.config.target_fps = fps;
        if fps == TargetFps::Native {
            self.config.interp_mode = InterpMode::Off;
        } else if self.config.interp_mode == InterpMode::Off {
            self.config.interp_mode = InterpMode::SmoothGpu;
        }
        let _ = self.config.save();
        match self.player.apply_enhancement(
            self.config.upscale_mode,
            self.config.target_resolution,
            self.config.interp_mode,
            self.config.target_fps,
            self.config.deband,
        ) {
            Ok(()) => self.set_toast(format!("目標幀率：{}", fps.label())),
            Err(e) => self.set_toast(format!("套用幀率失敗：{e}")),
        }
    }

    fn start_anime4k_download(&mut self) {
        if self.anime4k_downloading {
            return;
        }
        self.anime4k_downloading = true;
        self.set_toast("正在下載官方 Anime4K v4.0.1 GLSL 著色器...");
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = download_anime4k_shaders()
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(AsyncEvent::Anime4kDownloaded(res));
        });
    }

    fn trigger_load_home(&mut self) {
        self.home_loading = true;
        self.home_error = None;
        let tx = self.tx.clone();
        let cookie = self.config.cookie.clone();
        let ua = self.config.user_agent.clone();
        self.rt.spawn(async move {
            let res = fetch_home_recent(&cookie, &ua)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(AsyncEvent::HomeLoaded(res));
        });
    }

    fn trigger_search(&mut self) {
        let kw = self.home_search.trim().to_string();
        if kw.is_empty() {
            self.home_filter = HomeFilter::All;
            return;
        }
        self.view_mode = ViewMode::Home;
        self.home_filter = HomeFilter::Search;
        self.search_loading = true;
        self.search_keyword_active = kw.clone();
        self.home_error = None;

        let tx = self.tx.clone();
        let cookie = self.config.cookie.clone();
        let ua = self.config.user_agent.clone();
        self.rt.spawn(async move {
            let res = search_anime(&kw, &cookie, &ua)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(AsyncEvent::SearchLoaded {
                keyword: kw,
                result: res,
            });
        });
    }

    fn request_cover(&mut self, url: &str) {
        if url.is_empty()
            || self.cover_textures.contains_key(url)
            || self.cover_loading.contains(url)
        {
            return;
        }
        self.cover_loading.insert(url.to_string());
        let tx = self.tx.clone();
        let url_owned = url.to_string();
        let ua = self.config.user_agent.clone();
        self.rt.spawn(async move {
            if let Ok((width, height, rgba)) = fetch_cover_rgba(&url_owned, &ua).await {
                let _ = tx.send(AsyncEvent::CoverLoaded {
                    url: url_owned,
                    width,
                    height,
                    rgba,
                });
            }
        });
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn handle_top_bar_submit(&mut self) {
        let trimmed = self.input_text.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let is_direct_target = trimmed.chars().all(|c| c.is_ascii_digit())
            || trimmed.starts_with("sn=")
            || trimmed.starts_with("http://")
            || trimmed.starts_with("https://")
            || trimmed.contains("gamer.com.tw")
            || trimmed.contains(".m3u8")
            || std::path::Path::new(&trimmed).exists();

        if is_direct_target {
            self.trigger_load(trimmed);
        } else {
            self.home_search = trimmed;
            self.trigger_search();
        }
    }

    fn trigger_load(&mut self, raw: String) {
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        self.view_mode = ViewMode::Player;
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
        self.set_toast("已開啟 Chrome 登入視窗，請完成巴哈姆特登入...");

        let tx = self.tx.clone();
        let sn = self.current_sn.clone();
        self.rt.spawn(async move {
            let res = login_via_chrome(sn, cancel)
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
        clear_chrome_profile();
        let _ = self.config.save();
        self.set_toast("已登出並清除 Cookie 與 Chrome 登入資料");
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

                    // Bring the native Rust player back to focus and reload current view
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                    if self.view_mode == ViewMode::Home {
                        self.set_toast(format!("✅ 登入成功：{}，正在更新主頁收藏狀態...", res.baha_id));
                        self.trigger_load_home();
                    } else {
                        self.set_toast(format!("✅ 登入成功：{}，正在載入影片...", res.baha_id));
                        let target = self.input_text.clone();
                        self.trigger_load(target);
                    }
                }
                AsyncEvent::ChromeLoginDone(Err(err)) => {
                    self.chrome_login_in_progress = false;
                    self.chrome_login_cancel = None;
                    if self.view_mode == ViewMode::Home {
                        self.home_error = Some(err);
                    } else {
                        self.notice = Some(err);
                    }
                }
                AsyncEvent::HomeLoaded(Ok(cards)) => {
                    self.home_loading = false;
                    self.home_error = None;
                    let fav_count = cards.iter().filter(|c| c.is_favorite).count();
                    let total = cards.len();
                    self.home_cards = cards;
                    self.set_toast(format!("已更新 {total} 部近期動畫（收藏 {fav_count} 部）"));
                }
                AsyncEvent::HomeLoaded(Err(err)) => {
                    self.home_loading = false;
                    self.home_error = Some(err);
                }
                AsyncEvent::SearchLoaded { keyword, result } => {
                    self.search_loading = false;
                    match result {
                        Ok(cards) => {
                            self.home_error = None;
                            let count = cards.len();
                            self.search_results = cards;
                            self.set_toast(format!("搜尋「{keyword}」找到 {count} 部動畫"));
                        }
                        Err(err) => {
                            self.home_error = Some(err);
                        }
                    }
                }
                AsyncEvent::CoverLoaded {
                    url,
                    width,
                    height,
                    rgba,
                } => {
                    let img = ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                    let tex = ctx.load_texture(url.clone(), img, TextureOptions::LINEAR);
                    self.cover_textures.insert(url, tex);
                }
                AsyncEvent::Anime4kDownloaded(Ok(count)) => {
                    self.anime4k_downloading = false;
                    if let Some(pending) = self.pending_upscale_after_dl.take() {
                        self.select_upscale_mode(pending);
                    } else {
                        self.set_toast(format!("✅ Anime4K v4.0.1 安裝完成（下載 {count} 個著色器）"));
                    }
                }
                AsyncEvent::Anime4kDownloaded(Err(err)) => {
                    self.anime4k_downloading = false;
                    self.pending_upscale_after_dl = None;
                    self.set_toast(format!("❌ Anime4K 下載失敗：{err}"));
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

    fn set_fullscreen(&mut self, ctx: &egui::Context, enable: bool) {
        if self.is_fullscreen == enable {
            return;
        }
        self.is_fullscreen = enable;
        self.last_mouse_move = Instant::now();
        ctx.set_cursor_icon(egui::CursorIcon::Default);
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(enable));
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.set_fullscreen(ctx, !self.is_fullscreen);
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context, state: &PlaybackState) {
        if ctx.wants_keyboard_input() || self.show_settings {
            return;
        }

        // IMPORTANT: Never call `ctx.send_viewport_cmd` or `ctx.set_cursor_icon` inside
        // `ctx.input(...)`, as that tries to take a write lock while holding a read lock
        // on egui's Context RwLock and deadlocks the UI thread.
        let mut want_toggle_fs = false;
        let mut want_exit_fs = false;

        if self.view_mode != ViewMode::Player {
            ctx.input(|i| {
                if i.key_pressed(Key::F11) {
                    want_toggle_fs = true;
                }
                if i.key_pressed(Key::Escape) && self.is_fullscreen {
                    want_exit_fs = true;
                }
            });
            if want_exit_fs {
                self.set_fullscreen(ctx, false);
            } else if want_toggle_fs {
                self.toggle_fullscreen(ctx);
            }
            return;
        }

        ctx.input(|i| {
            if i.modifiers.ctrl && i.key_pressed(Key::I) {
                self.show_stats_hud = !self.show_stats_hud;
            }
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
            if i.key_pressed(Key::E) {
                self.show_enhance_popup = !self.show_enhance_popup;
            }
            if i.key_pressed(Key::M) {
                self.player.set_muted(!state.muted);
                self.set_toast(if !state.muted { "靜音" } else { "取消靜音" });
            }
            if i.key_pressed(Key::F) || i.key_pressed(Key::F11) {
                want_toggle_fs = true;
            }
            if i.key_pressed(Key::Escape) {
                if self.show_enhance_popup {
                    self.show_enhance_popup = false;
                } else if self.show_danmu_popup {
                    self.show_danmu_popup = false;
                } else if self.is_fullscreen {
                    want_exit_fs = true;
                }
            }
        });

        if want_exit_fs {
            self.set_fullscreen(ctx, false);
        } else if want_toggle_fs {
            self.toggle_fullscreen(ctx);
        }
    }
}

impl eframe::App for AniPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.player.drain_events();
        self.handle_async_events(ctx);

        // Track pointer movement (works on both Wayland & X11) for OSD & cursor auto-hide
        let pointer_moved = ctx.input(|i| {
            let pos = i.pointer.hover_pos().or_else(|| i.pointer.interact_pos());
            let pos_changed = match (pos, self.last_pointer_pos) {
                (Some(a), Some(b)) => a.distance_sq(b) > 1.0,
                (Some(_), None) => true,
                _ => false,
            };
            if pos.is_some() {
                self.last_pointer_pos = pos;
            }
            pos_changed || i.pointer.delta().length_sq() > 0.5 || i.pointer.any_down()
        });
        if pointer_moved {
            self.last_mouse_move = Instant::now();
        }

        let state = self.player.state();
        self.handle_shortcuts(ctx, &state);

        // Track actual rendered FPS (1-second rolling window)
        let now = Instant::now();
        self.frame_times.push_back(now);
        while let Some(&front) = self.frame_times.front() {
            if now.duration_since(front) > Duration::from_secs(1) {
                self.frame_times.pop_front();
            } else {
                break;
            }
        }

        // Sync fullscreen state from compositor if reported
        if let Some(fs) = ctx.input(|i| i.viewport().fullscreen) {
            self.is_fullscreen = fs;
        }

        // Keep smooth danmu, seekbar & target FPS updates while playing or loading
        if (self.view_mode == ViewMode::Player && !state.paused)
            || self.loading
            || self.home_loading
            || self.search_loading
            || self.chrome_login_in_progress
        {
            let interval_ms = match self.config.target_fps {
                TargetFps::Fps120 => 8,
                TargetFps::Fps90 => 11,
                _ => 16,
            };
            ctx.request_repaint_after(Duration::from_millis(interval_ms));
        }

        let osd_visible = self.view_mode == ViewMode::Home
            || !self.is_fullscreen
            || self.last_mouse_move.elapsed() < Duration::from_secs(3)
            || state.paused
            || self.show_danmu_popup
            || self.show_enhance_popup
            || self.show_settings
            || self.dragging_seek;

        // Auto-hide mouse cursor in fullscreen cleanly via CursorIcon::None (Wayland-safe)
        if self.view_mode == ViewMode::Player && self.is_fullscreen && !osd_visible {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }

        // Top navigation bar (hidden in idle fullscreen player)
        if self.view_mode == ViewMode::Home || !self.is_fullscreen || osd_visible {
            egui::TopBottomPanel::top("top_bar")
                .frame(
                    Frame::NONE
                        .fill(BG_HEADER)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .inner_margin(Margin::symmetric(16, 10)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;

                        // Brand mark
                        Frame::NONE
                            .fill(ACCENT_SOFT)
                            .corner_radius(CornerRadius::same(8))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 180, 216, 90)))
                            .inner_margin(Margin::symmetric(10, 5))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("▶ 動畫瘋")
                                        .strong()
                                        .size(14.0)
                                        .color(ACCENT_BRIGHT),
                                );
                            });

                        // Segmented nav switcher
                        Frame::NONE
                            .fill(BG_CARD)
                            .corner_radius(CornerRadius::same(9))
                            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                            .inner_margin(Margin::same(3))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    if pill_tab(ui, self.view_mode == ViewMode::Home, "首頁").clicked() {
                                        if self.view_mode == ViewMode::Player {
                                            self.player.set_paused(true);
                                        }
                                        self.view_mode = ViewMode::Home;
                                        if self.home_cards.is_empty() && !self.home_loading {
                                            self.trigger_load_home();
                                        }
                                    }
                                    if self.current_sn.is_some() || self.master_url.is_some() {
                                        if pill_tab(ui, self.view_mode == ViewMode::Player, "播放器")
                                            .clicked()
                                        {
                                            self.view_mode = ViewMode::Player;
                                        }
                                    }
                                });
                            });

                        // Unified Search / URL / SN bar
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.input_text)
                                .hint_text("搜尋動畫名稱、輸入 sn（如 53391）或網址...")
                                .margin(Margin::symmetric(12, 6))
                                .desired_width(320.0),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            self.handle_top_bar_submit();
                        }

                        let submit_btn = egui::Button::new(
                            RichText::new(if self.loading || self.search_loading {
                                "載入中..."
                            } else {
                                "搜尋"
                            })
                            .color(Color32::WHITE)
                            .strong(),
                        )
                        .fill(ACCENT)
                        .corner_radius(CornerRadius::same(8));
                        if ui.add(submit_btn).clicked() {
                            self.handle_top_bar_submit();
                        }

                        if self.view_mode == ViewMode::Player {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(&self.title)
                                    .color(TEXT_PRIMARY)
                                    .strong()
                                    .size(14.0),
                            );
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("設定").clicked() {
                                self.draft_cookie = self.config.cookie.clone();
                                self.draft_ua = self.config.user_agent.clone();
                                self.show_settings = true;
                            }

                            if self.chrome_login_in_progress {
                                if ui.button("取消登入").clicked() {
                                    self.cancel_chrome_login();
                                }
                                ui.label(
                                    RichText::new("等待 Chrome 登入...")
                                        .color(GOLD)
                                        .size(12.5),
                                );
                            } else if let Some(ref uid) = self.baha_id.clone() {
                                ui.menu_button(
                                    RichText::new(format!("● {uid}")).color(GREEN_OK).strong(),
                                    |ui| {
                                        if ui.button("用 Chrome 重新登入 / 刷新 Cookie").clicked() {
                                            ui.close_menu();
                                            self.start_chrome_login();
                                        }
                                        if ui.button("登出並清除 Cookie").clicked() {
                                            ui.close_menu();
                                            self.logout();
                                        }
                                    },
                                );
                            } else {
                                let login_btn = egui::Button::new(
                                    RichText::new("Chrome 登入")
                                        .color(ACCENT_BRIGHT)
                                        .strong(),
                                )
                                .fill(ACCENT_SOFT)
                                .stroke(Stroke::new(1.0_f32, ACCENT))
                                .corner_radius(CornerRadius::same(8));
                                if ui
                                    .add(login_btn)
                                    .on_hover_text("開啟專屬 Chrome 完成巴哈姆特登入並自動同步 Cookie")
                                    .clicked()
                                {
                                    self.start_chrome_login();
                                }
                            }

                            if self.view_mode == ViewMode::Player {
                                let ep_label = if self.episodes.is_empty() {
                                    "集數".to_string()
                                } else {
                                    format!("集數 ({})", self.episodes.len())
                                };
                                if pill_tab(ui, self.show_sidebar, &ep_label).clicked() {
                                    self.show_sidebar = !self.show_sidebar;
                                }
                            }
                        });
                    });
                });
        }

        // Home Page View (Recently Updated Anime + Favorites Toggle)
        if self.view_mode == ViewMode::Home {
            self.draw_home_view(ctx);
            if self.show_settings {
                self.draw_settings_modal(ctx);
            }
            return;
        }

        // Optional right episode sidebar (clean 4-column pill grid)
        if self.show_sidebar && !self.is_fullscreen {
            egui::SidePanel::right("episode_sidebar")
                .default_width(248.0)
                .resizable(true)
                .frame(
                    Frame::NONE
                        .fill(BG_HEADER)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .inner_margin(Margin::same(14)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("集數列表")
                                .size(15.5)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("共 {} 集", self.episodes.len()))
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                        });
                    });
                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(8.0);

                    if self.episodes.is_empty() {
                        ui.label(RichText::new("尚未偵測到集數列表").color(TEXT_MUTED));
                    } else {
                        ScrollArea::vertical().show(ui, |ui| {
                            let mut clicked_sn: Option<(String, String)> = None;
                            let avail = ui.available_width();
                            let cols = ((avail / 54.0).floor() as usize).clamp(3, 6);
                            let chip_w = (avail - (cols as f32 - 1.0) * 6.0) / cols as f32;

                            for row in self.episodes.chunks(cols) {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                                    for ep in row {
                                        let btn = egui::Button::new(
                                            RichText::new(&ep.label)
                                                .size(12.5)
                                                .strong()
                                                .color(if ep.active {
                                                    Color32::WHITE
                                                } else {
                                                    TEXT_PRIMARY
                                                }),
                                        )
                                        .fill(if ep.active { ACCENT } else { BG_CARD })
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            if ep.active { ACCENT_BRIGHT } else { BORDER_SUBTLE },
                                        ))
                                        .corner_radius(CornerRadius::same(7));

                                        if ui
                                            .add_sized(Vec2::new(chip_w, 30.0), btn)
                                            .on_hover_text(format!("第 {} 集", ep.label))
                                            .clicked()
                                        {
                                            clicked_sn = Some((ep.sn.clone(), ep.label.clone()));
                                        }
                                    }
                                });
                                ui.add_space(6.0);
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
            .frame(Frame::NONE.fill(BG_THEATER))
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
                    draw_center_badge(
                        ui,
                        rect,
                        "🔑 請在開啟的 Chrome 視窗完成巴哈姆特登入，完成後將自動跳回並播放...",
                        Color32::from_rgb(255, 196, 61),
                    );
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

                // 4. Real-time FPS & Performance Monitor HUD (Ctrl+I)
                if self.show_stats_hud {
                    let stats = self.player.stats();
                    let render_fps = self.frame_times.len();
                    egui::Area::new(egui::Id::new("stats_hud"))
                        .fixed_pos(rect.left_top() + Vec2::new(24.0, 24.0))
                        .show(ctx, |ui| {
                            Frame::NONE
                                .fill(BG_GLASS)
                                .corner_radius(CornerRadius::same(12))
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    Color32::from_rgba_unmultiplied(94, 234, 212, 110),
                                ))
                                .inner_margin(Margin::symmetric(14, 10))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("即時效能監控 · Ctrl+I")
                                            .strong()
                                            .size(12.5)
                                            .color(TEAL),
                                    );
                                    ui.add_space(4.0);
                                    let lines = [
                                        format!("影片來源：{}×{}", stats.source_w, stats.source_h),
                                        format!(
                                            "超分渲染：{}×{} ({})",
                                            stats.fbo_w,
                                            stats.fbo_h,
                                            self.config.target_resolution.short_label()
                                        ),
                                        format!(
                                            "影片幀率：{:.2} fps  |  濾鏡輸出：{:.1} fps",
                                            stats.container_fps, stats.vf_fps
                                        ),
                                        format!(
                                            "畫面渲染：{} fps  |  目標：{}",
                                            render_fps,
                                            self.config.target_fps.short_label()
                                        ),
                                        format!(
                                            "畫質增強：{}  |  補幀：{}",
                                            self.config.upscale_mode.short_label(),
                                            self.config.interp_mode.label()
                                        ),
                                        format!(
                                            "掉幀統計：輸出 {} / 解碼 {}",
                                            stats.frame_drops, stats.decoder_drops
                                        ),
                                    ];
                                    for line in lines {
                                        ui.label(
                                            RichText::new(line)
                                                .monospace()
                                                .size(11.5)
                                                .color(Color32::from_gray(235)),
                                        );
                                    }
                                });
                        });
                }

                // 5. Toast notification
                if let Some((ref text, at)) = self.toast {
                    if at.elapsed() < Duration::from_secs(2) {
                        let toast_y = if self.show_stats_hud { 165.0 } else { 16.0 };
                        egui::Area::new(egui::Id::new("toast_area"))
                            .fixed_pos(rect.left_top() + Vec2::new(16.0, toast_y))
                            .show(ctx, |ui| {
                                Frame::NONE
                                    .fill(Color32::from_rgba_unmultiplied(15, 18, 24, 215))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(12, 6))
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
    fn draw_home_view(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(BG_BASE)
                    .inner_margin(Margin::symmetric(32, 22)),
            )
            .show(ctx, |ui| {
                let total_count = self.home_cards.len();
                let fav_count = self.home_cards.iter().filter(|c| c.is_favorite).count();

                // Hero section header: clean title + segmented filter pills + refresh
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;

                    let heading_text = if self.home_filter == HomeFilter::Search {
                        format!("搜尋結果 · {}", self.search_keyword_active)
                    } else if self.home_filter == HomeFilter::Favorites {
                        "我的收藏更新".to_string()
                    } else {
                        "近期更新動畫".to_string()
                    };
                    ui.label(
                        RichText::new(heading_text)
                            .size(22.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );

                    // Segmented filter pill bar
                    Frame::NONE
                        .fill(BG_CARD)
                        .corner_radius(CornerRadius::same(10))
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .inner_margin(Margin::same(3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                if pill_tab(
                                    ui,
                                    self.home_filter == HomeFilter::All,
                                    &format!("全部更新  {total_count}"),
                                )
                                .clicked()
                                {
                                    self.home_filter = HomeFilter::All;
                                    self.home_error = None;
                                }

                                if pill_tab(
                                    ui,
                                    self.home_filter == HomeFilter::Favorites,
                                    &format!("★ 我的收藏  {fav_count}"),
                                )
                                .clicked()
                                {
                                    self.home_filter = HomeFilter::Favorites;
                                    self.home_error = None;
                                }

                                if !self.search_keyword_active.is_empty()
                                    && pill_tab(
                                        ui,
                                        self.home_filter == HomeFilter::Search,
                                        &format!("搜尋結果  {}", self.search_results.len()),
                                    )
                                    .clicked()
                                {
                                    self.home_filter = HomeFilter::Search;
                                }
                            });
                        });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let refresh_label = if self.home_loading || self.search_loading {
                            "更新中..."
                        } else {
                            "重新整理"
                        };
                        if ui.button(refresh_label).clicked() {
                            if self.home_filter == HomeFilter::Search
                                && !self.search_keyword_active.is_empty()
                            {
                                self.home_search = self.search_keyword_active.clone();
                                self.trigger_search();
                            } else {
                                self.trigger_load_home();
                            }
                        }
                    });
                });

                ui.add_space(16.0);

                if self.chrome_login_in_progress {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new("🔑 請在開啟的 Chrome 視窗完成巴哈姆特登入，完成後將自動更新主頁收藏狀態...")
                                .size(16.0)
                                .color(Color32::from_rgb(255, 196, 61)),
                        );
                    });
                    return;
                }

                if (self.home_filter == HomeFilter::Search && self.search_loading)
                    || (self.home_filter != HomeFilter::Search
                        && self.home_loading
                        && self.home_cards.is_empty())
                {
                    let msg = if self.home_filter == HomeFilter::Search {
                        format!("正在搜尋「{}」...", self.search_keyword_active)
                    } else {
                        "正在載入巴哈姆特動畫瘋近期更新清單...".to_string()
                    };
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new(msg)
                                .size(16.0)
                                .color(Color32::from_rgb(56, 189, 248)),
                        );
                    });
                    return;
                }

                if let Some(ref err) = self.home_error.clone() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(40.0);
                        ui.label(
                            RichText::new(format!("⚠ {err}"))
                                .size(15.0)
                                .color(Color32::from_rgb(255, 196, 61)),
                        );
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui.button("🔄 重試").clicked() {
                                if self.home_filter == HomeFilter::Search {
                                    self.trigger_search();
                                } else {
                                    self.trigger_load_home();
                                }
                            }
                            if ui.button("🔑 Chrome 登入").clicked() {
                                self.start_chrome_login();
                            }
                        });
                    });
                    return;
                }

                if self.home_filter == HomeFilter::Favorites && self.baha_id.is_none() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(60.0);
                        ui.label(
                            RichText::new("尚未登入巴哈姆特帳號，無法辨識您的收藏清單")
                                .size(16.0)
                                .color(Color32::from_gray(220)),
                        );
                        ui.add_space(12.0);
                        if ui
                            .button(
                                RichText::new("🔑 使用 Chrome 登入以同步我的收藏")
                                    .size(15.0)
                                    .strong()
                                    .color(Color32::from_rgb(125, 211, 252)),
                            )
                            .clicked()
                        {
                            self.start_chrome_login();
                        }
                    });
                    return;
                }

                let is_search_mode = self.home_filter == HomeFilter::Search;
                let filtered: Vec<HomeAnimeCard> = if is_search_mode {
                    self.search_results.clone()
                } else {
                    self.home_cards
                        .iter()
                        .filter(|c| match self.home_filter {
                            HomeFilter::All => true,
                            HomeFilter::Favorites => c.is_favorite,
                            HomeFilter::Search => true,
                        })
                        .cloned()
                        .collect()
                };

                if filtered.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(60.0);
                        let msg = match self.home_filter {
                            HomeFilter::Favorites => {
                                "近期更新中沒有您加入收藏的動畫（或請試著重新整理 / 切換回「全部」）"
                            }
                            HomeFilter::Search => "找不到符合關鍵字的動畫，請試試其他關鍵字",
                            HomeFilter::All => "尚無近期更新動畫資料",
                        };
                        ui.label(RichText::new(msg).size(15.0).color(Color32::from_gray(170)));
                    });
                    return;
                }

                // Request async cover thumbnails for visible cards
                for card in &filtered {
                    self.request_cover(&card.cover_url);
                }

                // Recent updates use spacious 3-col 16:9 theater cards (32px page margin, 22px gutter);
                // search results use vertical poster cards.
                let (card_w, cover_h) = if is_search_mode {
                    (192.0_f32, 244.0_f32)
                } else {
                    (320.0_f32, 173.25_f32) // (320 - 12) = 308 px width -> 308 / 173.25 = 16:9 exact!
                };
                let avail_w = ui.available_width();
                let spacing = 22.0_f32;
                let cols = (((avail_w + spacing) / (card_w + spacing)).floor() as usize).max(2);

                let mut clicked_target: Option<String> = None;

                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for row in filtered.chunks(cols) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(spacing, spacing);
                                for card in row {
                                    if self.draw_anime_card(ui, card, card_w, cover_h) {
                                        let target = if card.is_ref {
                                            format!("{ANI_ORIGIN}/animeRef.php?sn={}", card.sn)
                                        } else {
                                            card.sn.clone()
                                        };
                                        clicked_target = Some(target);
                                    }
                                }
                            });
                            ui.add_space(spacing);
                        }
                    });

                if let Some(target) = clicked_target {
                    self.trigger_load(target);
                }

                // Toast notification on Home view
                if let Some((ref text, at)) = self.toast {
                    if at.elapsed() < Duration::from_secs(2) {
                        egui::Area::new(egui::Id::new("home_toast_area"))
                            .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -18.0))
                            .show(ctx, |ui| {
                                Frame::NONE
                                    .fill(Color32::from_rgba_unmultiplied(18, 22, 30, 230))
                                    .corner_radius(CornerRadius::same(6))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(56, 189, 248)))
                                    .inner_margin(Margin::symmetric(12, 6))
                                    .show(ui, |ui| {
                                        ui.label(RichText::new(text).color(Color32::WHITE));
                                    });
                            });
                    }
                }
            });
    }

    fn draw_anime_card(
        &self,
        ui: &mut egui::Ui,
        card: &HomeAnimeCard,
        width: f32,
        cover_h: f32,
    ) -> bool {
        let total_h = cover_h + 58.0;

        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, total_h), Sense::click());
        let hovered = resp.hovered();
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        let painter = ui.painter();
        let bg = if hovered { BG_CARD_HOVER } else { BG_CARD };
        let border = if hovered {
            Stroke::new(1.5_f32, BORDER_HOVER)
        } else if card.is_favorite {
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(245, 176, 38, 120))
        } else {
            Stroke::new(1.0_f32, BORDER_SUBTLE)
        };

        painter.rect(rect, CornerRadius::same(12), bg, border, StrokeKind::Outside);

        // Cover area (exact 16:9 for recent episodes, portrait for search posters)
        let cover_rect = egui::Rect::from_min_size(
            rect.min + Vec2::new(6.0, 6.0),
            Vec2::new(width - 12.0, cover_h),
        );

        if let Some(tex) = self.cover_textures.get(&card.cover_url) {
            let tex_size = tex.size_vec2();
            let tex_aspect = tex_size.x / tex_size.y.max(1.0);
            let rect_aspect = cover_rect.width() / cover_rect.height().max(1.0);
            let mut uv = if tex_aspect > rect_aspect {
                let keep = rect_aspect / tex_aspect;
                let margin = (1.0 - keep) * 0.5;
                egui::Rect::from_min_max(egui::pos2(margin, 0.0), egui::pos2(1.0 - margin, 1.0))
            } else {
                let keep = tex_aspect / rect_aspect;
                let margin = (1.0 - keep) * 0.5;
                egui::Rect::from_min_max(egui::pos2(0.0, margin), egui::pos2(1.0, 1.0 - margin))
            };
            // Subtle 1.03x hover zoom from Stitch DESIGN.md without shifting layout
            if hovered {
                let dx = uv.width() * 0.015;
                let dy = uv.height() * 0.015;
                uv = egui::Rect::from_min_max(
                    egui::pos2(uv.min.x + dx, uv.min.y + dy),
                    egui::pos2(uv.max.x - dx, uv.max.y - dy),
                );
            }
            painter.image(tex.id(), cover_rect, uv, Color32::WHITE);
        } else {
            painter.rect_filled(cover_rect, CornerRadius::same(8), BG_ELEVATED);
            painter.text(
                cover_rect.center(),
                egui::Align2::CENTER_CENTER,
                "載入封面...",
                egui::FontId::proportional(12.0),
                TEXT_MUTED,
            );
        }

        // Subtle bottom gradient scrim so episode pill pops cleanly
        let scrim_h = cover_h * 0.36;
        for step in 0..6 {
            let t0 = step as f32 / 6.0;
            let t1 = (step + 1) as f32 / 6.0;
            let alpha = (t1 * t1 * 175.0) as u8;
            let band = egui::Rect::from_min_max(
                egui::pos2(cover_rect.left(), cover_rect.bottom() - scrim_h * (1.0 - t0)),
                egui::pos2(cover_rect.right(), cover_rect.bottom() - scrim_h * (1.0 - t1)),
            );
            painter.rect_filled(
                band,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(8, 10, 16, alpha),
            );
        }

        // Hover play circle overlay (Cinema Crimson accent)
        if hovered {
            painter.rect_filled(
                cover_rect,
                CornerRadius::same(8),
                Color32::from_rgba_unmultiplied(16, 13, 15, 70),
            );
            let center = cover_rect.center();
            painter.circle_filled(
                center,
                22.0,
                Color32::from_rgba_unmultiplied(243, 93, 109, 232),
            );
            painter.text(
                center + Vec2::new(1.5, 0.0),
                egui::Align2::CENTER_CENTER,
                "▶",
                egui::FontId::proportional(16.0),
                Color32::WHITE,
            );
        }

        // Top-left update date + time / year pill
        let badge_text = if card.is_ref {
            card.time_label.clone()
        } else {
            match (card.date_label.is_empty(), card.time_label.is_empty()) {
                (false, false) => format!("{}  {}", card.date_label, card.time_label),
                (false, true) => card.date_label.clone(),
                (true, false) => card.time_label.clone(),
                (true, true) => String::new(),
            }
        };
        if !badge_text.is_empty() {
            let pill_galley = painter.layout_no_wrap(
                badge_text,
                egui::FontId::proportional(11.0),
                TEXT_PRIMARY,
            );
            let pill_w = (pill_galley.size().x + 14.0).min(cover_rect.width() - 62.0);
            let pill_rect = egui::Rect::from_min_size(
                cover_rect.left_top() + Vec2::new(6.0, 6.0),
                Vec2::new(pill_w, 21.0),
            );
            painter.rect_filled(
                pill_rect,
                CornerRadius::same(6),
                Color32::from_rgba_unmultiplied(10, 14, 22, 195),
            );
            painter.galley(
                egui::pos2(
                    pill_rect.left() + 7.0,
                    pill_rect.center().y - pill_galley.size().y * 0.5,
                ),
                pill_galley,
                Color32::WHITE,
            );
        }

        // Top-right favorite badge
        if card.is_favorite {
            let fav_rect = egui::Rect::from_min_size(
                egui::pos2(cover_rect.right() - 52.0, cover_rect.top() + 6.0),
                Vec2::new(46.0, 21.0),
            );
            painter.rect_filled(fav_rect, CornerRadius::same(6), GOLD_BG);
            painter.text(
                fav_rect.center(),
                egui::Align2::CENTER_CENTER,
                "★ 收藏",
                egui::FontId::proportional(11.0),
                Color32::WHITE,
            );
        }

        // Bottom-right episode badge
        if !card.episode.is_empty() {
            let ep_galley = painter.layout_no_wrap(
                card.episode.clone(),
                egui::FontId::proportional(11.5),
                Color32::WHITE,
            );
            let ep_w = (ep_galley.size().x + 14.0).clamp(46.0, 108.0);
            let ep_rect = egui::Rect::from_min_size(
                egui::pos2(cover_rect.right() - ep_w - 6.0, cover_rect.bottom() - 27.0),
                Vec2::new(ep_w, 21.0),
            );
            painter.rect_filled(
                ep_rect,
                CornerRadius::same(99),
                Color32::from_rgba_unmultiplied(243, 93, 109, 228),
            );
            painter.galley(
                egui::pos2(
                    ep_rect.center().x - ep_galley.size().x * 0.5,
                    ep_rect.center().y - ep_galley.size().y * 0.5,
                ),
                ep_galley,
                Color32::WHITE,
            );
        }

        // Title below cover
        let title_rect = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 10.0, cover_rect.bottom() + 8.0),
            egui::pos2(rect.right() - 10.0, rect.bottom() - 8.0),
        );
        let galley = ui.painter().layout(
            card.title.clone(),
            egui::FontId::proportional(13.5),
            if hovered { Color32::WHITE } else { TEXT_PRIMARY },
            title_rect.width(),
        );
        ui.painter()
            .with_clip_rect(title_rect)
            .galley(title_rect.left_top(), galley, Color32::WHITE);

        resp.clicked()
    }

    fn draw_osd_bar(&mut self, ctx: &egui::Context, video_rect: egui::Rect, state: &PlaybackState) {
        let bar_height = 84.0;
        let horizontal_pad = 18.0;
        let bar_pos = egui::pos2(
            video_rect.left() + horizontal_pad,
            video_rect.bottom() - bar_height - 14.0,
        );
        let bar_width = (video_rect.width() - horizontal_pad * 2.0).max(360.0);

        egui::Area::new(egui::Id::new("osd_bar"))
            .fixed_pos(bar_pos)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(BG_GLASS)
                    .corner_radius(CornerRadius::same(14))
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .shadow(Shadow {
                        offset: [0, 8],
                        blur: 24,
                        spread: 0,
                        color: Color32::from_rgba_premultiplied(0, 0, 0, 150),
                    })
                    .inner_margin(Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        ui.set_width(bar_width - 32.0);

                        // Row 1: Custom sleek cinema seekbar with hover expansion & timestamp tooltip
                        let duration = state.duration.max(1.0);
                        let display_pos = if self.dragging_seek {
                            self.seek_preview
                        } else {
                            state.position.clamp(0.0, duration)
                        };

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format_time(display_pos))
                                    .monospace()
                                    .size(12.0)
                                    .color(TEXT_PRIMARY),
                            );

                            let bar_w = (ui.available_width() - 62.0).max(100.0);
                            let (track_hit, track_resp) =
                                ui.allocate_exact_size(Vec2::new(bar_w, 18.0), Sense::click_and_drag());
                            let hovered = track_resp.hovered() || track_resp.dragged();
                            if hovered {
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            }

                            let ptr_ratio = track_resp.interact_pointer_pos().or(track_resp.hover_pos()).map(|p| {
                                ((p.x - track_hit.left()) / track_hit.width()).clamp(0.0, 1.0)
                            });

                            if track_resp.dragged() {
                                if let Some(r) = ptr_ratio {
                                    self.dragging_seek = true;
                                    self.seek_preview = r as f64 * duration;
                                }
                            }
                            if track_resp.drag_stopped() {
                                self.dragging_seek = false;
                                self.player.seek_absolute(self.seek_preview);
                            } else if track_resp.clicked() {
                                if let Some(r) = ptr_ratio {
                                    self.player.seek_absolute(r as f64 * duration);
                                }
                            }

                            let painter = ui.painter();
                            let track_h = if hovered { 6.5 } else { 4.0 };
                            let cy = track_hit.center().y;
                            let track_rect = egui::Rect::from_min_max(
                                egui::pos2(track_hit.left(), cy - track_h * 0.5),
                                egui::pos2(track_hit.right(), cy + track_h * 0.5),
                            );
                            painter.rect_filled(
                                track_rect,
                                CornerRadius::same(4),
                                Color32::from_rgba_unmultiplied(255, 255, 255, 42),
                            );

                            let progress = (display_pos / duration).clamp(0.0, 1.0) as f32;
                            let filled_x = track_rect.left() + track_rect.width() * progress;
                            let filled_rect = egui::Rect::from_min_max(
                                track_rect.min,
                                egui::pos2(filled_x, track_rect.max.y),
                            );
                            painter.rect_filled(filled_rect, CornerRadius::same(4), ACCENT);

                            if hovered {
                                painter.circle_filled(
                                    egui::pos2(filled_x, cy),
                                    7.0,
                                    Color32::WHITE,
                                );
                                painter.circle_stroke(
                                    egui::pos2(filled_x, cy),
                                    7.0,
                                    Stroke::new(2.0_f32, ACCENT_BRIGHT),
                                );
                                if let Some(r) = ptr_ratio {
                                    let hover_sec = r as f64 * duration;
                                    let tip_x = (track_rect.left() + track_rect.width() * r)
                                        .clamp(track_rect.left() + 24.0, track_rect.right() - 24.0);
                                    let tip_rect = egui::Rect::from_center_size(
                                        egui::pos2(tip_x, cy - 22.0),
                                        Vec2::new(54.0, 20.0),
                                    );
                                    painter.rect_filled(
                                        tip_rect,
                                        CornerRadius::same(5),
                                        Color32::from_rgba_unmultiplied(12, 16, 24, 235),
                                    );
                                    painter.text(
                                        tip_rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        format_time(hover_sec),
                                        egui::FontId::monospace(11.0),
                                        Color32::WHITE,
                                    );
                                }
                            }

                            ui.label(
                                RichText::new(format_time(state.duration))
                                    .monospace()
                                    .size(12.0)
                                    .color(TEXT_SECONDARY),
                            );
                        });

                        ui.add_space(6.0);

                        // Row 2: Playback controls
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 7.0;

                            let play_btn = egui::Button::new(
                                RichText::new(if state.paused { "▶" } else { "⏸" })
                                    .size(14.0)
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(ACCENT)
                            .corner_radius(CornerRadius::same(16))
                            .min_size(Vec2::new(34.0, 28.0));
                            if ui.add(play_btn).on_hover_text("播放 / 暫停 (Space)").clicked() {
                                self.player.toggle_pause();
                            }

                            if ui.button("⏮").on_hover_text("上一集").clicked() {
                                self.step_episode(-1);
                            }
                            if ui.button("⏭").on_hover_text("下一集").clicked() {
                                self.step_episode(1);
                            }
                            if ui.button("+85s").on_hover_text("跳過片頭 / 片尾 (K)").clicked() {
                                self.player.seek_relative(85.0);
                                self.set_toast("跳過 85 秒");
                            }

                            ui.add_space(4.0);

                            // Volume
                            if ui
                                .button(if state.muted || state.volume <= 0.1 {
                                    "靜音"
                                } else {
                                    "音量"
                                })
                                .on_hover_text("靜音切換 (M)")
                                .clicked()
                            {
                                self.player.set_muted(!state.muted);
                            }
                            let mut vol = state.volume;
                            ui.spacing_mut().slider_width = 76.0;
                            if ui
                                .add(Slider::new(&mut vol, 0.0..=150.0).show_value(false))
                                .changed()
                            {
                                self.player.set_volume(vol);
                                self.config.volume = vol;
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;

                                if ui
                                    .button(if self.is_fullscreen { "退出全螢幕" } else { "全螢幕" })
                                    .on_hover_text("全螢幕切換 (F / F11)")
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

                                // Stats HUD toggle (Ctrl+I)
                                if pill_tab(ui, self.show_stats_hud, "監控")
                                    .on_hover_text("即時幀率與解析度監控 (Ctrl+I)")
                                    .clicked()
                                {
                                    self.show_stats_hud = !self.show_stats_hud;
                                }

                                // Enhancement (Anime4K / Target Res / Frame Interpolation) toggle (Cool Teal highlight)
                                let enh_label = format!(
                                    "{} · {} · {}",
                                    self.config.upscale_mode.short_label(),
                                    self.config.target_resolution.short_label(),
                                    self.config.target_fps.short_label()
                                );
                                let enh_btn = egui::Button::new(
                                    RichText::new(enh_label)
                                        .size(12.5)
                                        .strong()
                                        .color(if self.show_enhance_popup {
                                            Color32::WHITE
                                        } else {
                                            TEAL
                                        }),
                                )
                                .fill(if self.show_enhance_popup {
                                    Color32::from_rgba_unmultiplied(94, 234, 212, 72)
                                } else {
                                    TEAL_SOFT
                                })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    Color32::from_rgba_unmultiplied(94, 234, 212, 110),
                                ))
                                .corner_radius(CornerRadius::same(99));
                                if ui
                                    .add(enh_btn)
                                    .on_hover_text("Anime4K 超解析度與補幀設定 (E)")
                                    .clicked()
                                {
                                    self.show_enhance_popup = !self.show_enhance_popup;
                                }

                                // Danmu settings toggle
                                if pill_tab(ui, self.show_danmu_popup, "彈幕設定").clicked() {
                                    self.show_danmu_popup = !self.show_danmu_popup;
                                }

                                // Danmu on/off
                                let danmu_btn_text = if self.config.danmu_enabled {
                                    format!("彈幕 {}", self.danmu.len())
                                } else {
                                    "彈幕 關".to_string()
                                };
                                if pill_tab(ui, self.config.danmu_enabled, &danmu_btn_text)
                                    .on_hover_text("開啟 / 關閉彈幕 (D)")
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

        // Floating Enhancement (Anime4K + Target Resolution + Target FPS) popover
        if self.show_enhance_popup {
            let mut open = self.show_enhance_popup;
            let mut picked_upscale: Option<UpscaleMode> = None;
            let mut picked_res: Option<TargetResolution> = None;
            let mut picked_fps: Option<TargetFps> = None;
            let mut picked_interp: Option<InterpMode> = None;
            let mut trigger_dl = false;
            let mut deband_changed = false;
            let a4k_ready = is_anime4k_installed();

            egui::Window::new("✨ 畫質增強 (Anime4K) 與補幀")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -96.0))
                .show(ctx, |ui| {
                    ui.set_min_width(350.0);

                    ui.label(
                        RichText::new("超解析度 / GPU 著色器 (即時套用)")
                            .strong()
                            .color(Color32::from_rgb(125, 211, 252)),
                    );
                    ui.add_space(4.0);
                    for &mode in UpscaleMode::ALL {
                        let suffix = if mode.needs_anime4k() && !a4k_ready {
                            " [點選自動下載]"
                        } else {
                            ""
                        };
                        let label = format!("{}{suffix}", mode.label());
                        if ui
                            .selectable_label(self.config.upscale_mode == mode, label)
                            .clicked()
                        {
                            picked_upscale = Some(mode);
                        }
                    }

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if a4k_ready {
                            ui.label(
                                RichText::new("✅ 官方 Anime4K v4.0.1 已安裝")
                                    .size(12.0)
                                    .color(Color32::from_rgb(110, 231, 183)),
                            );
                        } else if self.anime4k_downloading {
                            ui.label(
                                RichText::new("⏳ 正在下載 Anime4K v4.0.1...")
                                    .size(12.0)
                                    .color(Color32::from_rgb(255, 196, 61)),
                            );
                        } else if ui.button("⬇ 一鍵下載官方 Anime4K v4.0.1 (~300KB)").clicked()
                        {
                            trigger_dl = true;
                        }
                    });

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);

                    ui.label(
                        RichText::new("超分目標解析度 (GPU FBO 超採樣)")
                            .strong()
                            .color(Color32::from_rgb(125, 211, 252)),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for &res in TargetResolution::ALL {
                            if ui
                                .selectable_label(self.config.target_resolution == res, res.label())
                                .clicked()
                            {
                                picked_res = Some(res);
                            }
                        }
                    });

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);

                    ui.label(
                        RichText::new("目標更新率 / 補幀 (Frame Interpolation)")
                            .strong()
                            .color(Color32::from_rgb(125, 211, 252)),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        for &fps in TargetFps::ALL {
                            if ui
                                .selectable_label(self.config.target_fps == fps, fps.short_label())
                                .clicked()
                            {
                                picked_fps = Some(fps);
                            }
                        }
                    });
                    ui.add_space(4.0);
                    for &mode in InterpMode::ALL {
                        if ui
                            .selectable_label(self.config.interp_mode == mode, mode.label())
                            .clicked()
                        {
                            picked_interp = Some(mode);
                        }
                    }

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(4.0);

                    if ui
                        .checkbox(&mut self.config.deband, "啟用去色帶 (Deband，消除暗部漸層斷層)")
                        .changed()
                    {
                        deband_changed = true;
                    }
                });

            if !open {
                self.show_enhance_popup = false;
            }
            if trigger_dl {
                self.start_anime4k_download();
            }
            if let Some(m) = picked_upscale {
                self.select_upscale_mode(m);
            }
            if let Some(r) = picked_res {
                self.select_target_resolution(r);
            }
            if let Some(f) = picked_fps {
                self.select_target_fps(f);
            }
            if let Some(m) = picked_interp {
                self.select_interp_mode(m);
            }
            if deband_changed {
                let _ = self.config.save();
                self.apply_enhancement_silent();
            }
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
                            self.show_settings = false;
                            if self.view_mode == ViewMode::Home {
                                self.trigger_load_home();
                            } else {
                                let target = self.input_text.clone();
                                self.trigger_load(target);
                            }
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
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(15, 18, 24, 225))
                .corner_radius(CornerRadius::same(8))
                .stroke(Stroke::new(1.0_f32, accent))
                .inner_margin(Margin::symmetric(18, 10))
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
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(22, 24, 32, 238))
                .corner_radius(CornerRadius::same(10))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(240, 165, 0)))
                .inner_margin(Margin::same(18))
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

fn pill_tab(ui: &mut egui::Ui, selected: bool, label: &str) -> egui::Response {
    let text = RichText::new(label)
        .size(12.5)
        .color(if selected { Color32::WHITE } else { TEXT_SECONDARY });
    let btn = egui::Button::new(if selected { text.strong() } else { text })
        .fill(if selected {
            Color32::from_rgba_unmultiplied(243, 93, 109, 58)
        } else {
            Color32::TRANSPARENT
        })
        .stroke(if selected {
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 179, 181, 130))
        } else {
            Stroke::NONE
        })
        .corner_radius(CornerRadius::same(99));
    ui.add(btn)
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
