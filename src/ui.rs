//! Custom native Rust video player UI built with `eframe` / `egui`.

use crate::api::{
    fetch_cover_rgba, fetch_home_recent, load_target, search_anime, Episode, HomeAnimeCard,
    LoadedAnime, QualityVariant, ANI_ORIGIN,
};
use crate::auth::{clear_chrome_profile, extract_baha_id, login_via_chrome, ChromeLoginResult};
use crate::config::{now_unix_secs, AppConfig, WatchHistory, WatchHistoryEntry};
use crate::danmu::DanmuEngine;
use crate::enhance::{
    download_anime4k_shaders, is_anime4k_installed, InterpMode, TargetFps, TargetResolution,
    UpscaleMode,
};
use crate::player::{MpvPlayer, PlaybackState};
use crate::theme::{
    ACCENT, BG_BASE, BG_CARD, BG_ELEVATED, BG_GLASS, BG_HIGHEST, BG_THEATER, BORDER_SUBTLE, GOLD,
    ON_ACCENT, ON_PRIMARY, OUTLINE_VARIANT, PRIMARY, TEAL, TEAL_BG, TEAL_BORDER, TEAL_DOT,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use egui::epaint::Shadow;
use egui::{
    Align, Color32, ColorImage, CornerRadius, Frame, Key, Layout, Margin, RichText, ScrollArea,
    Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2, ViewportCommand,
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
    History,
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
    current_cover_url: String,
    episodes: Vec<Episode>,
    master_url: Option<String>,
    qualities: Vec<QualityVariant>,
    active_quality: String,

    // Watch history
    watch_history: Vec<WatchHistoryEntry>,
    last_history_save: Instant,
    pending_resume_seek: Option<(String, f64)>,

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
            title: "巴哈姆特動畫瘋".to_string(),
            current_cover_url: String::new(),
            episodes: Vec::new(),
            master_url: None,
            qualities: Vec::new(),
            active_quality: "Auto".to_string(),
            watch_history: WatchHistory::load(),
            last_history_save: Instant::now(),
            pending_resume_seek: None,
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

    fn record_current_watch_progress(&mut self, position_override: Option<f64>) {
        let Some(sn) = self.current_sn.clone() else {
            return;
        };
        if sn.is_empty() {
            return;
        }
        let state = self.player.state();
        let position_sec = position_override.unwrap_or(state.position).max(0.0);
        let duration_sec = state.duration.max(0.0);
        let episode = self
            .episodes
            .iter()
            .find(|e| e.active)
            .map(|e| e.label.clone())
            .unwrap_or_default();

        // Try to resolve cover URL from current_cover_url or cached home/search cards
        let cover_url = if !self.current_cover_url.is_empty() {
            self.current_cover_url.clone()
        } else {
            self.home_cards
                .iter()
                .chain(self.search_results.iter())
                .find(|c| c.sn == sn)
                .map(|c| c.cover_url.clone())
                .unwrap_or_default()
        };

        WatchHistory::upsert(
            &mut self.watch_history,
            WatchHistoryEntry {
                sn,
                title: self.title.clone(),
                episode,
                cover_url,
                position_sec,
                duration_sec,
                watched_at: now_unix_secs(),
            },
        );
        let _ = WatchHistory::save(&self.watch_history);
        self.last_history_save = Instant::now();
    }

    fn trigger_load(&mut self, raw: String) {
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        // Flush current watch progress before switching episodes
        if self.current_sn.is_some() && self.master_url.is_some() {
            self.record_current_watch_progress(None);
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
                    self.current_cover_url = loaded.cover_url;
                    self.episodes = loaded.episodes;
                    self.master_url = loaded.master_url.clone();
                    self.qualities = loaded.qualities;
                    self.notice = loaded.notice;
                    self.danmu.set_items(loaded.danmu);

                    if !self.episodes.is_empty() {
                        self.show_sidebar = true;
                    }

                    // Check if we have a pending resume seek for this episode
                    let resume_sec = self.pending_resume_seek.take().and_then(|(rsn, pos)| {
                        if self.current_sn.as_deref() == Some(rsn.as_str()) && pos > 5.0 {
                            Some(pos)
                        } else {
                            None
                        }
                    });

                    // Pick preferred quality if available, else master_url
                    if let Some(pref) = self
                        .qualities
                        .iter()
                        .find(|q| q.label.eq_ignore_ascii_case(&self.config.preferred_quality))
                        .or_else(|| self.qualities.first())
                    {
                        self.active_quality = pref.label.clone();
                        let url = pref.url.clone();
                        self.start_playback(&url, resume_sec);
                    } else if let Some(url) = loaded.master_url {
                        self.active_quality = "Auto".to_string();
                        self.start_playback(&url, resume_sec);
                    } else {
                        self.player.stop();
                    }

                    // Immediately record this episode into Watch History
                    self.record_current_watch_progress(resume_sec.or(Some(0.0)));

                    if let Some(pos) = resume_sec {
                        self.set_toast(format!("繼續播放 {}", format_time(pos)));
                    } else if self.danmu.len() > 0 {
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

        // Periodically save playback progress into watch history every 10s
        if self.view_mode == ViewMode::Player
            && self.current_sn.is_some()
            && state.duration > 5.0
            && self.last_history_save.elapsed() >= Duration::from_secs(10)
        {
            self.record_current_watch_progress(None);
        }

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

        // Home Page View (Stitch seamless full-page layout — no docked top bar divider)
        if self.view_mode == ViewMode::Home {
            self.draw_home_view(ctx);
            if self.show_settings {
                self.draw_settings_modal(ctx);
            }
            return;
        }

        // Player View: 100% Full-Bleed Theater Canvas (no docked top bar or side panel!)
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
                        "請在開啟的 Chrome 視窗完成巴哈姆特登入，完成後將自動跳回並播放...",
                        PRIMARY,
                    );
                } else if self.loading || state.buffering {
                    let msg = if self.loading {
                        "正在解析動畫瘋串流與彈幕..."
                    } else {
                        "緩衝中..."
                    };
                    draw_center_badge(ui, rect, msg, TEAL);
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

                // 4. Top-Left Floating Navigation Pills & Real-Time Stats HUD (Stitch Player.html)
                if osd_visible || self.show_stats_hud {
                    let mut go_home = false;
                    egui::Area::new(egui::Id::new("player_top_left"))
                        .fixed_pos(rect.left_top() + Vec2::new(24.0, 24.0))
                        .show(ctx, |ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 8.0;

                                if osd_visible {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        let back_btn = egui::Button::new(
                                            RichText::new("← 首頁").size(12.5).color(TEXT_PRIMARY),
                                        )
                                        .fill(BG_GLASS)
                                        .stroke(Stroke::new(1.0_f32, OUTLINE_VARIANT))
                                        .corner_radius(CornerRadius::same(99));
                                        if ui.add(back_btn).clicked() {
                                            go_home = true;
                                        }

                                        let ep_suffix = self
                                            .episodes
                                            .iter()
                                            .find(|e| e.active)
                                            .map(|e| format!(" · 第{}集", e.label))
                                            .unwrap_or_default();
                                        Frame::NONE
                                            .fill(BG_GLASS)
                                            .corner_radius(CornerRadius::same(99))
                                            .stroke(Stroke::new(1.0_f32, OUTLINE_VARIANT))
                                            .inner_margin(Margin::symmetric(14, 6))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{}{}",
                                                        self.title, ep_suffix
                                                    ))
                                                    .size(12.5)
                                                    .strong()
                                                    .color(TEXT_PRIMARY),
                                                );
                                            });
                                    });
                                }

                                // Subtle Single-Line Real-Time FPS / Resolution Monitor Pill (Ctrl+I)
                                if self.show_stats_hud {
                                    let stats = self.player.stats();
                                    let render_fps = self.frame_times.len();
                                    let drop_txt = if stats.frame_drops > 0 {
                                        format!(" · 掉幀 {}", stats.frame_drops)
                                    } else {
                                        String::new()
                                    };
                                    Frame::NONE
                                        .fill(Color32::from_rgba_unmultiplied(16, 13, 15, 210))
                                        .corner_radius(CornerRadius::same(99))
                                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                        .inner_margin(Margin::symmetric(12, 5))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 7.0;
                                                let (dot_rect, _) = ui.allocate_exact_size(
                                                    Vec2::new(8.0, 8.0),
                                                    Sense::hover(),
                                                );
                                                ui.painter().circle_filled(
                                                    dot_rect.center(),
                                                    4.0,
                                                    TEAL_DOT,
                                                );
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{}×{} → {}×{} · {:.0} fps (畫面 {} fps){}",
                                                        stats.source_w,
                                                        stats.source_h,
                                                        stats.fbo_w,
                                                        stats.fbo_h,
                                                        stats.vf_fps.max(stats.container_fps),
                                                        render_fps,
                                                        drop_txt
                                                    ))
                                                    .monospace()
                                                    .size(12.0)
                                                    .color(TEXT_PRIMARY),
                                                );
                                            });
                                        });
                                }
                            });
                        });
                    if go_home {
                        self.record_current_watch_progress(None);
                        self.player.set_paused(true);
                        self.view_mode = ViewMode::Home;
                        if self.home_cards.is_empty() && !self.home_loading {
                            self.trigger_load_home();
                        }
                    }
                }

                // 5. Top-Right Floating Collapsible Episode Grid Drawer (Stitch Player.html)
                if self.show_sidebar && !self.is_fullscreen {
                    let mut clicked_sn: Option<(String, String)> = None;
                    let mut close_drawer = false;
                    egui::Area::new(egui::Id::new("player_episode_drawer"))
                        .fixed_pos(egui::pos2(rect.right() - 280.0, rect.top() + 24.0))
                        .show(ctx, |ui| {
                            Frame::NONE
                                .fill(BG_GLASS)
                                .corner_radius(CornerRadius::same(12))
                                .stroke(Stroke::new(1.0_f32, OUTLINE_VARIANT))
                                .shadow(Shadow {
                                    offset: [0, 10],
                                    blur: 28,
                                    spread: 0,
                                    color: Color32::from_rgba_premultiplied(0, 0, 0, 155),
                                })
                                .inner_margin(Margin::same(16))
                                .show(ui, |ui| {
                                    ui.set_width(224.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("選集列表")
                                                .size(15.0)
                                                .strong()
                                                .color(TEXT_PRIMARY),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                let close_btn = egui::Button::new(
                                                    RichText::new("×")
                                                        .size(15.0)
                                                        .color(TEXT_SECONDARY),
                                                )
                                                .fill(BG_ELEVATED)
                                                .corner_radius(CornerRadius::same(99))
                                                .min_size(Vec2::new(26.0, 26.0));
                                                if ui.add(close_btn).clicked() {
                                                    close_drawer = true;
                                                }
                                            },
                                        );
                                    });
                                    ui.add_space(10.0);

                                    if self.episodes.is_empty() {
                                        ui.label(
                                            RichText::new("尚未偵測到集數列表").color(TEXT_MUTED),
                                        );
                                    } else {
                                        ScrollArea::vertical()
                                            .max_height((rect.height() - 220.0).max(160.0))
                                            .show(ui, |ui| {
                                                let cols = 4usize;
                                                let chip_w = (224.0 - 24.0) / 4.0;
                                                for row in self.episodes.chunks(cols) {
                                                    ui.horizontal(|ui| {
                                                        ui.spacing_mut().item_spacing =
                                                            Vec2::new(8.0, 8.0);
                                                        for ep in row {
                                                            let btn = egui::Button::new(
                                                                RichText::new(&ep.label)
                                                                    .monospace()
                                                                    .size(12.5)
                                                                    .strong()
                                                                    .color(if ep.active {
                                                                        ON_PRIMARY
                                                                    } else {
                                                                        TEXT_PRIMARY
                                                                    }),
                                                            )
                                                            .fill(if ep.active {
                                                                PRIMARY
                                                            } else {
                                                                BG_ELEVATED
                                                            })
                                                            .stroke(Stroke::NONE)
                                                            .corner_radius(CornerRadius::same(8));
                                                            if ui
                                                                .add_sized(
                                                                    Vec2::new(chip_w, 30.0),
                                                                    btn,
                                                                )
                                                                .clicked()
                                                            {
                                                                clicked_sn = Some((
                                                                    ep.sn.clone(),
                                                                    ep.label.clone(),
                                                                ));
                                                            }
                                                        }
                                                    });
                                                    ui.add_space(8.0);
                                                }
                                            });
                                    }
                                });
                        });
                    if close_drawer {
                        self.show_sidebar = false;
                    }
                    if let Some((sn, label)) = clicked_sn {
                        self.set_toast(format!("載入第 {label} 集"));
                        self.trigger_load(sn);
                    }
                }

                // 6. Toast notification
                if let Some((ref text, at)) = self.toast {
                    if at.elapsed() < Duration::from_secs(2) {
                        egui::Area::new(egui::Id::new("toast_area"))
                            .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 24.0))
                            .show(ctx, |ui| {
                                Frame::NONE
                                    .fill(BG_GLASS)
                                    .corner_radius(CornerRadius::same(99))
                                    .stroke(Stroke::new(1.0_f32, OUTLINE_VARIANT))
                                    .inner_margin(Margin::symmetric(16, 7))
                                    .show(ui, |ui| {
                                        ui.label(RichText::new(text).color(TEXT_PRIMARY));
                                    });
                            });
                    }
                }

                // 7. Floating Minimal Bottom OSD Control Bar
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
        self.record_current_watch_progress(None);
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
                    .inner_margin(Margin::symmetric(32, 24)),
            )
            .show(ctx, |ui| {
                // Stitch Home.html seamless Top Bar (sits directly on #161214 background)
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;

                    // 32x32 rounded crimson play square + "動畫瘋"
                    let (logo_rect, _) =
                        ui.allocate_exact_size(Vec2::new(32.0, 32.0), Sense::hover());
                    ui.painter()
                        .rect_filled(logo_rect, CornerRadius::same(8), ACCENT);
                    ui.painter().text(
                        logo_rect.center() + Vec2::new(1.0, 0.0),
                        egui::Align2::CENTER_CENTER,
                        "▶",
                        egui::FontId::proportional(14.0),
                        ON_ACCENT,
                    );
                    ui.label(
                        RichText::new("動畫瘋")
                            .size(19.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );

                    ui.add_space(6.0);

                    // Inline nav tabs (active = #2D292B pill, inactive = transparent)
                    let home_nav = egui::Button::new(
                        RichText::new("首頁").size(13.0).color(TEXT_PRIMARY),
                    )
                    .fill(BG_ELEVATED)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(99));
                    let _ = ui.add(home_nav);

                    if self.current_sn.is_some() || self.master_url.is_some() {
                        let player_nav = egui::Button::new(
                            RichText::new("播放器").size(13.0).color(TEXT_SECONDARY),
                        )
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(99));
                        if ui.add(player_nav).clicked() {
                            self.view_mode = ViewMode::Player;
                        }
                    }

                    ui.add_space(16.0);

                    // Full-pill unified search input (Stitch searchbar-standard)
                    Frame::NONE
                        .fill(BG_CARD)
                        .corner_radius(CornerRadius::same(99))
                        .stroke(Stroke::new(1.0_f32, OUTLINE_VARIANT))
                        .inner_margin(Margin::symmetric(14, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.input_text)
                                        .frame(false)
                                        .hint_text("搜尋動畫名稱、輸入 sn 或網址...")
                                        .desired_width(340.0),
                                );
                                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                                    self.handle_top_bar_submit();
                                }
                            });
                        });

                    // Right: Primary soft-rose Chrome Login pill + Settings pill
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;

                        let settings_btn = egui::Button::new(
                            RichText::new("設定").size(13.0).color(TEXT_PRIMARY),
                        )
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0_f32, OUTLINE_VARIANT))
                        .corner_radius(CornerRadius::same(99));
                        if ui.add(settings_btn).clicked() {
                            self.draft_cookie = self.config.cookie.clone();
                            self.draft_ua = self.config.user_agent.clone();
                            self.show_settings = true;
                        }

                        if self.chrome_login_in_progress {
                            if ui.button("取消登入").clicked() {
                                self.cancel_chrome_login();
                            }
                            ui.label(RichText::new("等待 Chrome 登入...").color(GOLD).size(12.5));
                        } else if let Some(ref uid) = self.baha_id.clone() {
                            ui.menu_button(
                                RichText::new(format!("● {uid}")).color(TEAL).strong(),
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
                                    .size(13.0)
                                    .strong()
                                    .color(ON_PRIMARY),
                            )
                            .fill(PRIMARY)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(99));
                            if ui.add(login_btn).clicked() {
                                self.start_chrome_login();
                            }
                        }
                    });
                });

                ui.add_space(28.0);

                let total_count = self.home_cards.len();
                let fav_count = self.home_cards.iter().filter(|c| c.is_favorite).count();

                // Section header: 24px title + full-pill filter bar (solid #FFB3B5 active) + action pill
                let history_count = self.watch_history.len();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 18.0;

                    let heading_text = match self.home_filter {
                        HomeFilter::Search => format!("搜尋結果 · {}", self.search_keyword_active),
                        HomeFilter::History => "觀看紀錄".to_string(),
                        HomeFilter::Favorites => "我的收藏".to_string(),
                        HomeFilter::All => "近期更新動畫".to_string(),
                    };
                    ui.label(
                        RichText::new(heading_text)
                            .size(24.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );

                    // Stitch tabs-horizontal pill container
                    Frame::NONE
                        .fill(BG_CARD)
                        .corner_radius(CornerRadius::same(99))
                        .stroke(Stroke::new(1.0_f32, OUTLINE_VARIANT))
                        .inner_margin(Margin::same(4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                if stitch_filter_pill(
                                    ui,
                                    self.home_filter == HomeFilter::All,
                                    &format!("全部更新 ({total_count})"),
                                )
                                .clicked()
                                {
                                    self.home_filter = HomeFilter::All;
                                    self.home_error = None;
                                }

                                if stitch_filter_pill(
                                    ui,
                                    self.home_filter == HomeFilter::Favorites,
                                    &format!("我的收藏 ({fav_count})"),
                                )
                                .clicked()
                                {
                                    self.home_filter = HomeFilter::Favorites;
                                    self.home_error = None;
                                }

                                if stitch_filter_pill(
                                    ui,
                                    self.home_filter == HomeFilter::History,
                                    &format!("觀看紀錄 ({history_count})"),
                                )
                                .clicked()
                                {
                                    self.home_filter = HomeFilter::History;
                                    self.home_error = None;
                                }

                                if !self.search_keyword_active.is_empty()
                                    && stitch_filter_pill(
                                        ui,
                                        self.home_filter == HomeFilter::Search,
                                        &format!("搜尋 ({})", self.search_results.len()),
                                    )
                                    .clicked()
                                {
                                    self.home_filter = HomeFilter::Search;
                                }
                            });
                        });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.home_filter == HomeFilter::History {
                            if !self.watch_history.is_empty() {
                                let clear_btn = egui::Button::new(
                                    RichText::new("清空紀錄").size(13.0).color(TEXT_SECONDARY),
                                )
                                .fill(BG_CARD)
                                .stroke(Stroke::new(1.0_f32, OUTLINE_VARIANT))
                                .corner_radius(CornerRadius::same(99));
                                if ui.add(clear_btn).clicked() {
                                    self.watch_history.clear();
                                    let _ = WatchHistory::save(&self.watch_history);
                                    self.set_toast("已清空觀看紀錄");
                                }
                            }
                        } else {
                            let refresh_label = if self.home_loading || self.search_loading {
                                "更新中..."
                            } else {
                                "重新整理"
                            };
                            let refresh_btn = egui::Button::new(
                                RichText::new(refresh_label).size(13.0).color(TEXT_PRIMARY),
                            )
                            .fill(BG_CARD)
                            .stroke(Stroke::new(1.0_f32, OUTLINE_VARIANT))
                            .corner_radius(CornerRadius::same(99));
                            if ui.add(refresh_btn).clicked() {
                                if self.home_filter == HomeFilter::Search
                                    && !self.search_keyword_active.is_empty()
                                {
                                    self.home_search = self.search_keyword_active.clone();
                                    self.trigger_search();
                                } else {
                                    self.trigger_load_home();
                                }
                            }
                        }
                    });
                });

                ui.add_space(20.0);

                // Dedicated Watch History tab view
                if self.home_filter == HomeFilter::History {
                    self.draw_history_grid(ui);
                    return;
                }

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
                            HomeFilter::All | HomeFilter::History | HomeFilter::Search => true,
                            HomeFilter::Favorites => c.is_favorite,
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
                            HomeFilter::History => "尚無觀看紀錄",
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

                // Stitch Home.html: clean 3-column 16:9 frameless gallery grid (24px gutter)
                let avail_w = ui.available_width();
                let spacing = 24.0_f32;
                let (cols, card_w, cover_h) = if is_search_mode {
                    let c = (((avail_w + spacing) / (196.0 + spacing)).floor() as usize).max(2);
                    let w = (avail_w - spacing * (c as f32 - 1.0)) / c as f32;
                    (c, w, (w * 1.32).min(280.0))
                } else {
                    let c = if avail_w >= 1480.0 { 4 } else if avail_w >= 860.0 { 3 } else { 2 };
                    let w = (avail_w - spacing * (c as f32 - 1.0)) / c as f32;
                    (c, w, w * 9.0 / 16.0) // Exact 16:9 aspect-video!
                };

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
        // Stitch Home.html: frameless borderless card — pure rounded 16:9 thumbnail + title & star below
        let total_h = cover_h + 34.0;

        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, total_h), Sense::click());
        let hovered = resp.hovered();
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        let painter = ui.painter();
        let cover_rect = egui::Rect::from_min_size(rect.min, Vec2::new(width, cover_h));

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
            // Subtle 1.04x hover scale from Stitch Home.html
            if hovered {
                let dx = uv.width() * 0.02;
                let dy = uv.height() * 0.02;
                uv = egui::Rect::from_min_max(
                    egui::pos2(uv.min.x + dx, uv.min.y + dy),
                    egui::pos2(uv.max.x - dx, uv.max.y - dy),
                );
            }
            painter.image(tex.id(), cover_rect, uv, Color32::WHITE);
            // Subtle rounded frame outline on hover
            if hovered {
                painter.rect_stroke(
                    cover_rect,
                    CornerRadius::same(12),
                    Stroke::new(1.5_f32, PRIMARY),
                    StrokeKind::Inside,
                );
            }
        } else {
            painter.rect_filled(cover_rect, CornerRadius::same(12), BG_HIGHEST);
            painter.text(
                cover_rect.center(),
                egui::Align2::CENTER_CENTER,
                "載入封面...",
                egui::FontId::proportional(12.0),
                TEXT_MUTED,
            );
        }

        // Top-left update date + time / year full-pill (#100D0F/85%)
        let badge_text = if card.is_ref {
            card.time_label.clone()
        } else {
            match (card.date_label.is_empty(), card.time_label.is_empty()) {
                (false, false) => format!("{} {}", card.date_label, card.time_label),
                (false, true) => card.date_label.clone(),
                (true, false) => card.time_label.clone(),
                (true, true) => String::new(),
            }
        };
        if !badge_text.is_empty() {
            let pill_galley = painter.layout_no_wrap(
                badge_text,
                egui::FontId::monospace(11.5),
                TEXT_PRIMARY,
            );
            let pill_w = (pill_galley.size().x + 16.0).min(cover_rect.width() - 20.0);
            let pill_rect = egui::Rect::from_min_size(
                cover_rect.left_top() + Vec2::new(10.0, 10.0),
                Vec2::new(pill_w, 22.0),
            );
            painter.rect_filled(
                pill_rect,
                CornerRadius::same(99),
                Color32::from_rgba_unmultiplied(16, 13, 15, 216),
            );
            painter.galley(
                egui::pos2(
                    pill_rect.left() + 8.0,
                    pill_rect.center().y - pill_galley.size().y * 0.5,
                ),
                pill_galley,
                Color32::WHITE,
            );
        }

        // Bottom-right episode pill (#F35D6D fill, #3D000B text — Stitch Home.html)
        if !card.episode.is_empty() {
            let ep_galley = painter.layout_no_wrap(
                card.episode.clone(),
                egui::FontId::proportional(12.0),
                ON_ACCENT,
            );
            let ep_w = (ep_galley.size().x + 16.0).clamp(48.0, 112.0);
            let ep_rect = egui::Rect::from_min_size(
                egui::pos2(cover_rect.right() - ep_w - 10.0, cover_rect.bottom() - 32.0),
                Vec2::new(ep_w, 22.0),
            );
            painter.rect_filled(ep_rect, CornerRadius::same(99), ACCENT);
            painter.galley(
                egui::pos2(
                    ep_rect.center().x - ep_galley.size().x * 0.5,
                    ep_rect.center().y - ep_galley.size().y * 0.5,
                ),
                ep_galley,
                ON_ACCENT,
            );
        }

        // Clean title row below thumbnail: title on left, single amber star ★ on right if favorited
        let title_right = if card.is_favorite {
            rect.right() - 22.0
        } else {
            rect.right()
        };
        let title_rect = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 2.0, cover_rect.bottom() + 9.0),
            egui::pos2(title_right, rect.bottom()),
        );
        let title_color = if hovered { PRIMARY } else { TEXT_PRIMARY };
        let galley = ui.painter().layout(
            card.title.clone(),
            egui::FontId::proportional(14.5),
            title_color,
            title_rect.width(),
        );
        ui.painter()
            .with_clip_rect(title_rect)
            .galley(title_rect.left_top(), galley, title_color);

        if card.is_favorite {
            painter.text(
                egui::pos2(rect.right() - 8.0, cover_rect.bottom() + 18.0),
                egui::Align2::CENTER_CENTER,
                "★",
                egui::FontId::proportional(15.0),
                GOLD,
            );
        }

        resp.clicked()
    }

    fn draw_history_grid(&mut self, ui: &mut egui::Ui) {
        if self.watch_history.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(80.0);
                ui.label(
                    RichText::new("尚無觀看紀錄")
                        .size(16.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("開始播放任何動畫後，系統會自動記錄觀看集數與播放進度")
                        .size(13.5)
                        .color(TEXT_MUTED),
                );
            });
            return;
        }

        let entries = self.watch_history.clone();
        for entry in &entries {
            if !entry.cover_url.is_empty() {
                self.request_cover(&entry.cover_url);
            }
        }

        let avail_w = ui.available_width();
        let spacing = 24.0_f32;
        let cols = if avail_w >= 860.0 {
            3usize
        } else if avail_w >= 540.0 {
            2usize
        } else {
            1usize
        };
        let card_w = ((avail_w - spacing * (cols.saturating_sub(1) as f32)) / cols as f32)
            .max(200.0);
        let cover_h = (card_w * 9.0 / 16.0).round();

        let mut resume_target: Option<(String, String, f64)> = None;
        let mut remove_sn: Option<String> = None;

        ScrollArea::vertical()
            .id_salt("watch_history_scroll")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                for row in entries.chunks(cols) {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = spacing;
                        for entry in row {
                            ui.vertical(|ui| {
                                ui.set_width(card_w);
                                ui.spacing_mut().item_spacing.y = 8.0;

                                let (thumb_rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(card_w, cover_h),
                                    Sense::click(),
                                );

                                // Top-right delete button (rendered over thumb corner, intercepts clicks)
                                let del_rect = egui::Rect::from_min_size(
                                    egui::pos2(thumb_rect.right() - 32.0, thumb_rect.top() + 8.0),
                                    Vec2::new(24.0, 24.0),
                                );
                                let del_resp = ui.interact(
                                    del_rect,
                                    ui.id().with(("hist_del", &entry.sn)),
                                    Sense::click(),
                                );

                                let painter = ui.painter();
                                let corner = CornerRadius::same(12);
                                painter.rect_filled(thumb_rect, corner, BG_CARD);

                                if let Some(tex) = self.cover_textures.get(&entry.cover_url) {
                                    let uv = egui::Rect::from_min_max(
                                        egui::pos2(0.0, 0.0),
                                        egui::pos2(1.0, 1.0),
                                    );
                                    painter.image(tex.id(), thumb_rect, uv, Color32::WHITE);
                                } else {
                                    painter.text(
                                        thumb_rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        "載入封面...",
                                        egui::FontId::proportional(12.0),
                                        TEXT_MUTED,
                                    );
                                }

                                // Hover subtle rim
                                if resp.hovered() && !del_resp.hovered() {
                                    painter.rect_stroke(
                                        thumb_rect,
                                        corner,
                                        Stroke::new(1.5_f32, PRIMARY),
                                        StrokeKind::Inside,
                                    );
                                }

                                // Top-left relative time pill
                                let rel_text = format_relative_time(entry.watched_at);
                                let rel_galley = painter.layout_no_wrap(
                                    rel_text,
                                    egui::FontId::proportional(11.0),
                                    TEXT_PRIMARY,
                                );
                                let rel_rect = egui::Rect::from_min_size(
                                    thumb_rect.min + Vec2::new(8.0, 8.0),
                                    rel_galley.size() + Vec2::new(14.0, 6.0),
                                );
                                painter.rect_filled(
                                    rel_rect,
                                    CornerRadius::same(99),
                                    Color32::from_rgba_unmultiplied(16, 13, 15, 215),
                                );
                                painter.galley(
                                    rel_rect.min + Vec2::new(7.0, 3.0),
                                    rel_galley,
                                    TEXT_PRIMARY,
                                );

                                // Bottom-right episode + timestamp pill
                                let ep_prefix = if entry.episode.is_empty() {
                                    String::new()
                                } else {
                                    format!("第 {} 集 · ", entry.episode)
                                };
                                let prog_text = if entry.duration_sec > 1.0 {
                                    format!(
                                        "{ep_prefix}{} / {}",
                                        format_time(entry.position_sec),
                                        format_time(entry.duration_sec)
                                    )
                                } else if entry.position_sec > 1.0 {
                                    format!("{ep_prefix}{}", format_time(entry.position_sec))
                                } else if !entry.episode.is_empty() {
                                    format!("第 {} 集", entry.episode)
                                } else {
                                    "已觀看".to_string()
                                };
                                let prog_galley = painter.layout_no_wrap(
                                    prog_text,
                                    egui::FontId::monospace(11.0),
                                    ON_ACCENT,
                                );
                                let prog_size = prog_galley.size() + Vec2::new(14.0, 6.0);
                                let prog_rect = egui::Rect::from_min_size(
                                    egui::pos2(
                                        thumb_rect.right() - prog_size.x - 8.0,
                                        thumb_rect.bottom() - prog_size.y - 12.0,
                                    ),
                                    prog_size,
                                );
                                painter.rect_filled(prog_rect, CornerRadius::same(99), ACCENT);
                                painter.galley(
                                    prog_rect.min + Vec2::new(7.0, 3.0),
                                    prog_galley,
                                    ON_ACCENT,
                                );

                                // Bottom progress bar along thumbnail edge
                                if entry.duration_sec > 1.0 {
                                    let frac = (entry.position_sec / entry.duration_sec)
                                        .clamp(0.0, 1.0)
                                        as f32;
                                    let bar_bg = egui::Rect::from_min_max(
                                        egui::pos2(thumb_rect.left() + 8.0, thumb_rect.bottom() - 6.0),
                                        egui::pos2(thumb_rect.right() - 8.0, thumb_rect.bottom() - 3.0),
                                    );
                                    painter.rect_filled(
                                        bar_bg,
                                        CornerRadius::same(2),
                                        Color32::from_rgba_unmultiplied(16, 13, 15, 190),
                                    );
                                    if frac > 0.005 {
                                        let bar_fg = egui::Rect::from_min_max(
                                            bar_bg.min,
                                            egui::pos2(
                                                bar_bg.left() + bar_bg.width() * frac,
                                                bar_bg.max.y,
                                            ),
                                        );
                                        painter.rect_filled(bar_fg, CornerRadius::same(2), PRIMARY);
                                    }
                                }

                                // Top-right delete pill (shown on hover)
                                if resp.hovered() || del_resp.hovered() {
                                    let bg = if del_resp.hovered() {
                                        ACCENT
                                    } else {
                                        Color32::from_rgba_unmultiplied(16, 13, 15, 200)
                                    };
                                    let fg = if del_resp.hovered() {
                                        ON_ACCENT
                                    } else {
                                        TEXT_PRIMARY
                                    };
                                    painter.circle_filled(del_rect.center(), 11.0, bg);
                                    painter.text(
                                        del_rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        "×",
                                        egui::FontId::proportional(14.0),
                                        fg,
                                    );
                                }

                                // Title below thumbnail
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&entry.title)
                                            .size(14.0)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    )
                                    .truncate(),
                                );

                                if del_resp.clicked() {
                                    remove_sn = Some(entry.sn.clone());
                                } else if resp.clicked() {
                                    let resume_pos = if entry.position_sec > 5.0
                                        && (entry.duration_sec <= 1.0
                                            || entry.position_sec < entry.duration_sec - 15.0)
                                    {
                                        entry.position_sec
                                    } else {
                                        0.0
                                    };
                                    resume_target =
                                        Some((entry.sn.clone(), entry.title.clone(), resume_pos));
                                }
                            });
                        }
                    });
                    ui.add_space(22.0);
                }
            });

        if let Some(sn) = remove_sn {
            self.watch_history.retain(|e| e.sn != sn);
            let _ = WatchHistory::save(&self.watch_history);
            self.set_toast("已移除該筆觀看紀錄");
        } else if let Some((sn, title, resume_pos)) = resume_target {
            if resume_pos > 5.0 {
                self.pending_resume_seek = Some((sn.clone(), resume_pos));
                self.set_toast(format!("載入「{title}」並續播 {}...", format_time(resume_pos)));
            } else {
                self.pending_resume_seek = None;
                self.set_toast(format!("正在載入：{title}"));
            }
            self.trigger_load(sn);
        }
    }

    fn draw_osd_bar(&mut self, ctx: &egui::Context, video_rect: egui::Rect, state: &PlaybackState) {
        let bar_height = 84.0;
        let inset = 24.0;
        let bar_pos = egui::pos2(
            video_rect.left() + inset,
            video_rect.bottom() - bar_height - inset,
        );
        let bar_width = (video_rect.width() - inset * 2.0).max(400.0);

        egui::Area::new(egui::Id::new("osd_bar"))
            .fixed_pos(bar_pos)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(BG_GLASS)
                    .corner_radius(CornerRadius::same(12))
                    .stroke(Stroke::new(1.0_f32, OUTLINE_VARIANT))
                    .shadow(Shadow {
                        offset: [0, 10],
                        blur: 28,
                        spread: 0,
                        color: Color32::from_rgba_premultiplied(0, 0, 0, 165),
                    })
                    .inner_margin(Margin::symmetric(20, 12))
                    .show(ui, |ui| {
                        ui.set_width(bar_width - 40.0);

                        // Row 1: Full-width sleek seekbar (Stitch Player.html)
                        let duration = state.duration.max(1.0);
                        let display_pos = if self.dragging_seek {
                            self.seek_preview
                        } else {
                            state.position.clamp(0.0, duration)
                        };

                        let (track_hit, track_resp) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 16.0),
                            Sense::click_and_drag(),
                        );
                        let hovered = track_resp.hovered() || track_resp.dragged();
                        if hovered {
                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        }

                        let ptr_ratio = track_resp
                            .interact_pointer_pos()
                            .or(track_resp.hover_pos())
                            .map(|p| ((p.x - track_hit.left()) / track_hit.width()).clamp(0.0, 1.0));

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
                        let track_h = if hovered { 7.0 } else { 5.0 };
                        let cy = track_hit.center().y;
                        let track_rect = egui::Rect::from_min_max(
                            egui::pos2(track_hit.left(), cy - track_h * 0.5),
                            egui::pos2(track_hit.right(), cy + track_h * 0.5),
                        );
                        painter.rect_filled(track_rect, CornerRadius::same(99), BG_HIGHEST);

                        let progress = (display_pos / duration).clamp(0.0, 1.0) as f32;
                        let filled_x = track_rect.left() + track_rect.width() * progress;
                        let filled_rect = egui::Rect::from_min_max(
                            track_rect.min,
                            egui::pos2(filled_x, track_rect.max.y),
                        );
                        painter.rect_filled(filled_rect, CornerRadius::same(99), ACCENT);
                        painter.circle_filled(
                            egui::pos2(filled_x, cy),
                            if hovered { 7.0 } else { 5.5 },
                            PRIMARY,
                        );

                        if hovered {
                            if let Some(r) = ptr_ratio {
                                let hover_sec = r as f64 * duration;
                                let tip_x = (track_rect.left() + track_rect.width() * r)
                                    .clamp(track_rect.left() + 26.0, track_rect.right() - 26.0);
                                let tip_rect = egui::Rect::from_center_size(
                                    egui::pos2(tip_x, cy - 22.0),
                                    Vec2::new(56.0, 20.0),
                                );
                                painter.rect_filled(
                                    tip_rect,
                                    CornerRadius::same(99),
                                    Color32::from_rgba_unmultiplied(16, 13, 15, 235),
                                );
                                painter.text(
                                    tip_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    format_time(hover_sec),
                                    egui::FontId::monospace(11.0),
                                    TEXT_PRIMARY,
                                );
                            }
                        }

                        ui.add_space(8.0);

                        // Row 2: Stitch Player.html Control Row
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 7.0;

                            // Circular soft-rose Play/Pause button (#FFB3B5 fill, #680019 icon)
                            let play_btn = egui::Button::new(
                                RichText::new(if state.paused { "▶" } else { "⏸" })
                                    .size(14.0)
                                    .strong()
                                    .color(ON_PRIMARY),
                            )
                            .fill(PRIMARY)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(99))
                            .min_size(Vec2::new(34.0, 34.0));
                            if ui.add(play_btn).on_hover_text("播放 / 暫停 (Space)").clicked() {
                                self.player.toggle_pause();
                            }

                            let prev_btn = egui::Button::new(RichText::new("⏮").color(TEXT_PRIMARY))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(99));
                            if ui.add(prev_btn).on_hover_text("上一集").clicked() {
                                self.step_episode(-1);
                            }

                            let next_btn = egui::Button::new(RichText::new("⏭").color(TEXT_PRIMARY))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(99));
                            if ui.add(next_btn).on_hover_text("下一集").clicked() {
                                self.step_episode(1);
                            }

                            let skip_btn = egui::Button::new(
                                RichText::new("+85s").monospace().size(12.0).color(TEXT_PRIMARY),
                            )
                            .fill(BG_ELEVATED)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(99));
                            if ui.add(skip_btn).on_hover_text("跳過片頭 / 片尾 (K)").clicked() {
                                self.player.seek_relative(85.0);
                                self.set_toast("跳過 85 秒");
                            }

                            let vol_btn = egui::Button::new(
                                RichText::new(if state.muted || state.volume <= 0.1 {
                                    "靜音"
                                } else {
                                    "音量"
                                })
                                .size(12.0)
                                .color(TEXT_PRIMARY),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(99));
                            if ui.add(vol_btn).on_hover_text("靜音切換 (M)").clicked() {
                                self.player.set_muted(!state.muted);
                            }

                            let mut vol = state.volume as f32;
                            if cinema_slider(ui, &mut vol, 0.0..=150.0, 86.0) {
                                let vol_f64 = vol as f64;
                                self.player.set_volume(vol_f64);
                                self.config.volume = vol_f64;
                            }

                            // Inline monospace timestamp (Stitch Player.html)
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!(
                                    "{} / {}",
                                    format_time(display_pos),
                                    format_time(state.duration)
                                ))
                                .monospace()
                                .size(12.5)
                                .color(TEXT_PRIMARY),
                            );

                            // Right controls
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;

                                let fs_btn = egui::Button::new(
                                    RichText::new(if self.is_fullscreen { "退出" } else { "全螢幕" })
                                        .size(12.0)
                                        .color(TEXT_PRIMARY),
                                )
                                .fill(BG_ELEVATED)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(99));
                                if ui.add(fs_btn).on_hover_text("全螢幕切換 (F / F11)").clicked() {
                                    self.toggle_fullscreen(ctx);
                                }

                                if pill_tab(ui, self.show_sidebar, "選集")
                                    .on_hover_text("展開 / 收合選集列表 (S)")
                                    .clicked()
                                {
                                    self.show_sidebar = !self.show_sidebar;
                                }

                                if pill_tab(ui, self.show_stats_hud, "監控")
                                    .on_hover_text("即時幀率與解析度監控 (Ctrl+I)")
                                    .clicked()
                                {
                                    self.show_stats_hud = !self.show_stats_hud;
                                }

                                // Speed selector
                                egui::ComboBox::from_id_salt("speed_combo")
                                    .selected_text(format!("{:.1}x", state.speed))
                                    .width(52.0)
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
                                    .width(64.0)
                                    .show_ui(ui, |ui| {
                                        if let Some(ref master) = self.master_url {
                                            if ui
                                                .selectable_label(
                                                    self.active_quality == "Auto",
                                                    "Auto",
                                                )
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

                                // Cool Teal Enhancement chip (Stitch Player.html)
                                let enh_label = format!(
                                    "{} · {} · {}",
                                    self.config.upscale_mode.short_label(),
                                    self.config.target_resolution.short_label(),
                                    self.config.target_fps.short_label()
                                );
                                let enh_btn = egui::Button::new(
                                    RichText::new(enh_label).monospace().size(12.0).color(TEAL),
                                )
                                .fill(TEAL_BG)
                                .stroke(Stroke::new(1.0_f32, TEAL_BORDER))
                                .corner_radius(CornerRadius::same(99));
                                if ui
                                    .add(enh_btn)
                                    .on_hover_text("Anime4K 超解析度與補幀設定 (E)")
                                    .clicked()
                                {
                                    self.show_enhance_popup = !self.show_enhance_popup;
                                }

                                if pill_tab(ui, self.show_danmu_popup, "彈幕設定").clicked() {
                                    self.show_danmu_popup = !self.show_danmu_popup;
                                }

                                let danmu_btn_text = if self.config.danmu_enabled {
                                    format!("彈幕 ({})", self.danmu.len())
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
                    egui::Grid::new("danmu_settings_grid")
                        .num_columns(3)
                        .spacing([10.0, 10.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("透明度").size(12.5).color(TEXT_SECONDARY));
                            changed |= cinema_slider(
                                ui,
                                &mut self.config.danmu_opacity,
                                0.15..=1.0,
                                140.0,
                            );
                            ui.add_sized(
                                Vec2::new(42.0, 18.0),
                                egui::Label::new(
                                    RichText::new(format!(
                                        "{:>3}%",
                                        (self.config.danmu_opacity * 100.0).round() as i32
                                    ))
                                    .monospace()
                                    .size(12.0)
                                    .color(TEXT_PRIMARY),
                                ),
                            );
                            ui.end_row();

                            ui.label(RichText::new("字體大小").size(12.5).color(TEXT_SECONDARY));
                            changed |= cinema_slider(
                                ui,
                                &mut self.config.danmu_font_scale,
                                0.6..=1.8,
                                140.0,
                            );
                            ui.add_sized(
                                Vec2::new(42.0, 18.0),
                                egui::Label::new(
                                    RichText::new(format!("{:.2}x", self.config.danmu_font_scale))
                                        .monospace()
                                        .size(12.0)
                                        .color(TEXT_PRIMARY),
                                ),
                            );
                            ui.end_row();

                            ui.label(RichText::new("滾動速度").size(12.5).color(TEXT_SECONDARY));
                            changed |= cinema_slider(
                                ui,
                                &mut self.config.danmu_speed,
                                0.5..=2.0,
                                140.0,
                            );
                            ui.add_sized(
                                Vec2::new(42.0, 18.0),
                                egui::Label::new(
                                    RichText::new(format!("{:.2}x", self.config.danmu_speed))
                                        .monospace()
                                        .size(12.0)
                                        .color(TEXT_PRIMARY),
                                ),
                            );
                            ui.end_row();

                            ui.label(RichText::new("顯示區域").size(12.5).color(TEXT_SECONDARY));
                            changed |= cinema_slider(
                                ui,
                                &mut self.config.danmu_area_ratio,
                                0.25..=1.0,
                                140.0,
                            );
                            ui.add_sized(
                                Vec2::new(42.0, 18.0),
                                egui::Label::new(
                                    RichText::new(format!(
                                        "{:>3}%",
                                        (self.config.danmu_area_ratio * 100.0).round() as i32
                                    ))
                                    .monospace()
                                    .size(12.0)
                                    .color(TEXT_PRIMARY),
                                ),
                            );
                            ui.end_row();
                        });

                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("底部已保留字幕保護區，避免遮擋字幕")
                            .size(11.0)
                            .color(TEXT_MUTED),
                    );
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

fn stitch_filter_pill(ui: &mut egui::Ui, selected: bool, label: &str) -> egui::Response {
    let text = RichText::new(label)
        .size(12.5)
        .color(if selected { ON_PRIMARY } else { TEXT_SECONDARY });
    let btn = egui::Button::new(if selected { text.strong() } else { text })
        .fill(if selected { PRIMARY } else { Color32::TRANSPARENT })
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(99));
    ui.add(btn)
}

fn pill_tab(ui: &mut egui::Ui, selected: bool, label: &str) -> egui::Response {
    let text = RichText::new(label)
        .size(12.0)
        .color(if selected { TEXT_PRIMARY } else { TEXT_SECONDARY });
    let btn = egui::Button::new(if selected { text.strong() } else { text })
        .fill(if selected { BG_HIGHEST } else { BG_ELEVATED })
        .stroke(if selected {
            Stroke::new(1.0_f32, PRIMARY)
        } else {
            Stroke::NONE
        })
        .corner_radius(CornerRadius::same(99));
    ui.add(btn)
}

/// Custom fixed-width Stitch-style horizontal slider.
/// Keeps a constant track width while dragging and never overflows into adjacent widgets.
fn cinema_slider(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    width: f32,
) -> bool {
    let min = *range.start();
    let max = *range.end();
    let span = (max - min).max(f32::EPSILON);

    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::click_and_drag());
    let mut changed = false;

    let knob_r: f32 = if response.hovered() || response.dragged() {
        6.5
    } else {
        5.5
    };
    let track_left = rect.left() + 7.0;
    let track_right = (rect.right() - 7.0).max(track_left + 1.0);
    let track_w = track_right - track_left;

    if response.dragged() || response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let frac = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
            let next = min + frac * span;
            if (next - *value).abs() > 1e-5 {
                *value = next;
                changed = true;
            }
        }
    }

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let cy = rect.center().y;
        let track_h = 4.0;
        let frac = ((*value - min) / span).clamp(0.0, 1.0);
        let knob_x = track_left + frac * track_w;

        let full_track = egui::Rect::from_min_max(
            egui::pos2(track_left, cy - track_h * 0.5),
            egui::pos2(track_right, cy + track_h * 0.5),
        );
        painter.rect_filled(
            full_track,
            CornerRadius::same(2),
            Color32::from_rgba_unmultiplied(255, 255, 255, 52),
        );

        if frac > 0.001 {
            let fill_track = egui::Rect::from_min_max(
                egui::pos2(track_left, cy - track_h * 0.5),
                egui::pos2(knob_x, cy + track_h * 0.5),
            );
            painter.rect_filled(fill_track, CornerRadius::same(2), PRIMARY);
        }

        let knob_fill = if response.hovered() || response.dragged() {
            Color32::WHITE
        } else {
            PRIMARY
        };
        painter.circle_filled(egui::pos2(knob_x, cy), knob_r, knob_fill);
        painter.circle_stroke(
            egui::pos2(knob_x, cy),
            knob_r,
            Stroke::new(1.2_f32, BG_THEATER),
        );
    }

    changed
}

fn format_relative_time(watched_at: u64) -> String {
    let now = now_unix_secs();
    let diff = now.saturating_sub(watched_at);
    if diff < 60 {
        "剛剛".to_string()
    } else if diff < 3600 {
        format!("{} 分鐘前", diff / 60)
    } else if diff < 86400 {
        format!("{} 小時前", diff / 3600)
    } else if diff < 86400 * 30 {
        format!("{} 天前", diff / 86400)
    } else {
        format!("{} 個月前", diff / (86400 * 30))
    }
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
