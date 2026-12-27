mod api;
mod auth;
mod config;
mod danmu;
mod enhance;
mod mpv_ffi;
mod player;
mod theme;
mod ui;

use anyhow::Result;
use clap::Parser;
use config::AppConfig;
use player::MpvPlayer;
use std::path::Path;
use std::sync::Arc;
use ui::AniPlayerApp;

#[derive(Parser, Debug)]
#[command(
    name = "ani-gamer-client",
    version,
    about = "Native Rust GPU-accelerated video player & danmu engine for Bahamut Ani-Gamer"
)]
struct Cli {
    /// Optional target anime sn (e.g. 53391), ani.gamer.com.tw URL, direct .m3u8 URL, or local video file.
    /// If omitted, launches directly to the Recently Updated Home page.
    target: Option<String>,
}

fn load_system_cjk_font(ctx: &egui::Context) {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    // 1. Prefer rounded Traditional Chinese font (jf-openhuninn 粉圓體)
    if let Some(dir) = dirs::data_local_dir() {
        candidates.push(dir.join("ani-gamer-client").join("fonts").join("jf-openhuninn.ttf"));
    }
    // 2. System fallbacks
    for p in [
        "/usr/share/fonts/google-noto-sans-cjk-vf-fonts/NotoSansCJK-VF.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    ] {
        candidates.push(std::path::PathBuf::from(p));
    }

    let mut fonts = egui::FontDefinitions::default();
    let mut loaded_any = false;

    for (idx, path) in candidates.iter().enumerate() {
        if Path::new(path).exists() {
            if let Ok(bytes) = std::fs::read(path) {
                let key = format!("cjk_font_{idx}");
                fonts
                    .font_data
                    .insert(key.clone(), Arc::new(egui::FontData::from_owned(bytes)));
                if !loaded_any {
                    // Put the primary rounded CJK font at index 0 so all Chinese & Latin UI uses it
                    if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                        family.insert(0, key.clone());
                    }
                    if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
                        family.push(key);
                    }
                    loaded_any = true;
                } else {
                    if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                        family.push(key);
                    }
                    break;
                }
            }
        }
    }

    if loaded_any {
        ctx.set_fonts(fonts);
    }
}

fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        let report = format!("PANIC: {info}\nBacktrace:\n{bt}\n");
        eprintln!("{report}");
        if let Some(dir) = dirs::data_local_dir() {
            let log_dir = dir.join("ani-gamer-client");
            let _ = std::fs::create_dir_all(&log_dir);
            let _ = std::fs::write(log_dir.join("crash.log"), report);
        }
        default_hook(info);
    }));
}

fn main() -> Result<()> {
    install_panic_hook();
    let cli = Cli::parse();
    let config = AppConfig::load();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let player = Arc::new(MpvPlayer::new(config.volume)?);

    let mut viewport = egui::ViewportBuilder::default()
        .with_app_id("ani-gamer-client")
        .with_title("巴哈姆特動畫瘋")
        .with_inner_size([1280.0, 760.0])
        .with_min_inner_size([640.0, 400.0]);
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let native_options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    let target = cli.target;
    eframe::run_native(
        "ani-gamer-client",
        native_options,
        Box::new(move |cc| {
            load_system_cjk_font(&cc.egui_ctx);
            theme::apply_cinema_theme(&cc.egui_ctx);
            Ok(Box::new(AniPlayerApp::new(rt, player, config, target)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe 啟動失敗：{e}"))?;

    Ok(())
}
