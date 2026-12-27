mod api;
mod auth;
mod config;
mod danmu;
mod mpv_ffi;
mod player;
mod ui;

use anyhow::Result;
use clap::Parser;
use config::{AppConfig, DEFAULT_SN};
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
    /// Target anime sn (e.g. 53391), ani.gamer.com.tw URL, direct .m3u8 URL, or local video file
    #[arg(default_value = DEFAULT_SN)]
    target: String,
}

fn load_system_cjk_font(ctx: &egui::Context) {
    let candidates = [
        "/usr/share/fonts/google-noto-sans-cjk-vf-fonts/NotoSansCJK-VF.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    ];

    for path in candidates {
        if Path::new(path).exists() {
            if let Ok(bytes) = std::fs::read(path) {
                let mut fonts = egui::FontDefinitions::default();
                fonts.font_data.insert(
                    "cjk_fallback".to_owned(),
                    egui::FontData::from_owned(bytes),
                );
                if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                    family.push("cjk_fallback".to_owned());
                }
                if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
                    family.push("cjk_fallback".to_owned());
                }
                ctx.set_fonts(fonts);
                return;
            }
        }
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let config = AppConfig::load();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let player = Arc::new(MpvPlayer::new(config.volume)?);

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("巴哈姆特動畫瘋 Rust Player")
            .with_inner_size([1280.0, 760.0])
            .with_min_inner_size([640.0, 400.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    let target = cli.target;
    eframe::run_native(
        "ani-gamer-client",
        native_options,
        Box::new(move |cc| {
            load_system_cjk_font(&cc.egui_ctx);
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(AniPlayerApp::new(rt, player, config, target)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe 啟動失敗：{e}"))?;

    Ok(())
}
