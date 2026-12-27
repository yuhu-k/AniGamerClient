//! GPU upscaling (Anime4K v4.0.1 + built-in CAS) and frame interpolation presets for `libmpv`.

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const ANIME4K_BASE_URL: &str =
    "https://raw.githubusercontent.com/bloc97/Anime4K/v4.0.1/glsl";

/// Official Anime4K v4.0.1 GLSL files used across Mode A / A+A / B / C presets.
const ANIME4K_FILES: &[(&str, &str)] = &[
    (
        "Anime4K_Clamp_Highlights.glsl",
        "Restore/Anime4K_Clamp_Highlights.glsl",
    ),
    (
        "Anime4K_Restore_CNN_M.glsl",
        "Restore/Anime4K_Restore_CNN_M.glsl",
    ),
    (
        "Anime4K_Restore_CNN_VL.glsl",
        "Restore/Anime4K_Restore_CNN_VL.glsl",
    ),
    (
        "Anime4K_Restore_CNN_Soft_M.glsl",
        "Restore/Anime4K_Restore_CNN_Soft_M.glsl",
    ),
    (
        "Anime4K_Upscale_CNN_x2_M.glsl",
        "Upscale/Anime4K_Upscale_CNN_x2_M.glsl",
    ),
    (
        "Anime4K_Upscale_CNN_x2_VL.glsl",
        "Upscale/Anime4K_Upscale_CNN_x2_VL.glsl",
    ),
    (
        "Anime4K_Upscale_CNN_x2_S.glsl",
        "Upscale/Anime4K_Upscale_CNN_x2_S.glsl",
    ),
    (
        "Anime4K_Upscale_Denoise_CNN_x2_M.glsl",
        "Upscale+Denoise/Anime4K_Upscale_Denoise_CNN_x2_M.glsl",
    ),
    (
        "Anime4K_AutoDownscalePre_x2.glsl",
        "Upscale/Anime4K_AutoDownscalePre_x2.glsl",
    ),
    (
        "Anime4K_AutoDownscalePre_x4.glsl",
        "Upscale/Anime4K_AutoDownscalePre_x4.glsl",
    ),
];

/// Lightweight built-in Contrast Adaptive Sharpening (CAS) GLSL shader for mpv.
/// Works 100% offline with near-zero GPU overhead to crisp up anime lineart.
const BUILTIN_CAS_GLSL: &str = r#"//!HOOK MAIN
//!BIND HOOKED
//!DESC Built-in Anime Contrast Adaptive Sharpening (CAS)

vec4 hook() {
    float sharpness = 0.55;
    vec2 pt = HOOKED_pt;

    vec3 a = HOOKED_texOff(vec2(-1.0, -1.0)).rgb;
    vec3 b = HOOKED_texOff(vec2( 0.0, -1.0)).rgb;
    vec3 c = HOOKED_texOff(vec2( 1.0, -1.0)).rgb;
    vec3 d = HOOKED_texOff(vec2(-1.0,  0.0)).rgb;
    vec3 e = HOOKED_tex(HOOKED_pos).rgb;
    vec3 f = HOOKED_texOff(vec2( 1.0,  0.0)).rgb;
    vec3 g = HOOKED_texOff(vec2(-1.0,  1.0)).rgb;
    vec3 h = HOOKED_texOff(vec2( 0.0,  1.0)).rgb;
    vec3 i = HOOKED_texOff(vec2( 1.0,  1.0)).rgb;

    vec3 mnRGB = min(min(min(d, e), min(f, b)), h);
    vec3 mnRGB2 = min(mnRGB, min(min(a, c), min(g, i)));
    mnRGB += mnRGB2;

    vec3 mxRGB = max(max(max(d, e), max(f, b)), h);
    vec3 mxRGB2 = max(mxRGB, max(max(a, c), max(g, i)));
    mxRGB += mxRGB2;

    vec3 rcpMRGB = 1.0 / max(mxRGB, vec3(1e-5));
    vec3 ampRGB = clamp(min(mnRGB, 2.0 - mxRGB) * rcpMRGB, 0.0, 1.0);
    ampRGB = inversesqrt(max(ampRGB, vec3(1e-5)));

    float peak = -3.0 * sharpness + 8.0;
    vec3 wRGB = -1.0 / (ampRGB * peak);
    vec3 rcpWeightRGB = 1.0 / (1.0 + 4.0 * wRGB);

    vec3 window = (b + d) + (f + h);
    vec3 outColor = clamp((window * wRGB + e) * rcpWeightRGB, 0.0, 1.0);
    return vec4(outColor, 1.0);
}
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpscaleMode {
    Off,
    HighQuality,
    BuiltInCas,
    Anime4kAFast,
    Anime4kAHq,
    Anime4kBFast,
    Anime4kCFast,
}

impl Default for UpscaleMode {
    fn default() -> Self {
        Self::HighQuality
    }
}

impl UpscaleMode {
    pub const ALL: &'static [Self] = &[
        Self::Off,
        Self::HighQuality,
        Self::BuiltInCas,
        Self::Anime4kAFast,
        Self::Anime4kAHq,
        Self::Anime4kBFast,
        Self::Anime4kCFast,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "關閉（原畫）",
            Self::HighQuality => "高品質 GPU 縮放 (EWA Lanczos)",
            Self::BuiltInCas => "內建動漫銳化 (CAS，免下載)",
            Self::Anime4kAFast => "Anime4K Mode A (Fast，推薦 1080p)",
            Self::Anime4kAHq => "Anime4K Mode A+A (HQ，最高畫質)",
            Self::Anime4kBFast => "Anime4K Mode B (Fast，推薦 720p)",
            Self::Anime4kCFast => "Anime4K Mode C (Fast，自然原畫)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Off => "原畫",
            Self::HighQuality => "HQ",
            Self::BuiltInCas => "CAS",
            Self::Anime4kAFast => "A4K-A",
            Self::Anime4kAHq => "A4K-A+",
            Self::Anime4kBFast => "A4K-B",
            Self::Anime4kCFast => "A4K-C",
        }
    }

    pub fn needs_anime4k(self) -> bool {
        matches!(
            self,
            Self::Anime4kAFast | Self::Anime4kAHq | Self::Anime4kBFast | Self::Anime4kCFast
        )
    }

    pub fn shader_filenames(self) -> &'static [&'static str] {
        match self {
            Self::Off | Self::HighQuality => &[],
            Self::BuiltInCas => &["builtin_cas.glsl"],
            Self::Anime4kAFast => &[
                "Anime4K_Clamp_Highlights.glsl",
                "Anime4K_Restore_CNN_M.glsl",
                "Anime4K_Upscale_CNN_x2_M.glsl",
                "Anime4K_AutoDownscalePre_x2.glsl",
                "Anime4K_AutoDownscalePre_x4.glsl",
                "Anime4K_Upscale_CNN_x2_S.glsl",
            ],
            Self::Anime4kAHq => &[
                "Anime4K_Clamp_Highlights.glsl",
                "Anime4K_Restore_CNN_VL.glsl",
                "Anime4K_Upscale_CNN_x2_VL.glsl",
                "Anime4K_Restore_CNN_M.glsl",
                "Anime4K_AutoDownscalePre_x2.glsl",
                "Anime4K_AutoDownscalePre_x4.glsl",
                "Anime4K_Upscale_CNN_x2_M.glsl",
            ],
            Self::Anime4kBFast => &[
                "Anime4K_Clamp_Highlights.glsl",
                "Anime4K_Restore_CNN_Soft_M.glsl",
                "Anime4K_Upscale_CNN_x2_M.glsl",
                "Anime4K_AutoDownscalePre_x2.glsl",
                "Anime4K_AutoDownscalePre_x4.glsl",
                "Anime4K_Upscale_CNN_x2_S.glsl",
            ],
            Self::Anime4kCFast => &[
                "Anime4K_Clamp_Highlights.glsl",
                "Anime4K_Upscale_Denoise_CNN_x2_M.glsl",
                "Anime4K_AutoDownscalePre_x2.glsl",
                "Anime4K_AutoDownscalePre_x4.glsl",
                "Anime4K_Upscale_CNN_x2_S.glsl",
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TargetResolution {
    Native,
    P1080,
    Qhd2k,
    Uhd4k,
}

impl Default for TargetResolution {
    fn default() -> Self {
        Self::Native
    }
}

impl TargetResolution {
    pub const ALL: &'static [Self] = &[Self::Native, Self::P1080, Self::Qhd2k, Self::Uhd4k];

    pub fn label(self) -> &'static str {
        match self {
            Self::Native => "跟隨視窗解析度",
            Self::P1080 => "1080p (1920×1080)",
            Self::Qhd2k => "2K (2560×1440)",
            Self::Uhd4k => "4K (3840×2160)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Native => "原生",
            Self::P1080 => "1080p",
            Self::Qhd2k => "2K",
            Self::Uhd4k => "4K",
        }
    }

    /// Compute the FBO dimensions for the given viewport size while preserving aspect ratio.
    pub fn compute_fbo_size(self, vp_w: i32, vp_h: i32) -> (i32, i32) {
        let base_w = vp_w.clamp(16, 4096);
        let base_h = vp_h.clamp(16, 4096);
        let target_h = match self {
            Self::Native => return (base_w, base_h),
            Self::P1080 => 1080,
            Self::Qhd2k => 1440,
            Self::Uhd4k => 2160,
        };
        let aspect = (base_w as f64) / (base_h as f64);
        let h = target_h.clamp(16, 4096);
        let w = ((h as f64) * aspect).round() as i32;
        (w.clamp(16, 4096), h)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TargetFps {
    Native,
    Fps60,
    Fps90,
    Fps120,
}

impl Default for TargetFps {
    fn default() -> Self {
        Self::Native
    }
}

impl TargetFps {
    pub const ALL: &'static [Self] = &[Self::Native, Self::Fps60, Self::Fps90, Self::Fps120];

    pub fn label(self) -> &'static str {
        match self {
            Self::Native => "原生幀率 (24fps)",
            Self::Fps60 => "60 fps",
            Self::Fps90 => "90 fps",
            Self::Fps120 => "120 fps",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Native => "24p",
            Self::Fps60 => "60fps",
            Self::Fps90 => "90fps",
            Self::Fps120 => "120fps",
        }
    }

    pub fn numeric(self) -> Option<u32> {
        match self {
            Self::Native => None,
            Self::Fps60 => Some(60),
            Self::Fps90 => Some(90),
            Self::Fps120 => Some(120),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InterpMode {
    Off,
    SmoothGpu,
    UltraSmoothGpu,
    FramerateBlend,
    MotionFast,
}

impl Default for InterpMode {
    fn default() -> Self {
        Self::Off
    }
}

impl InterpMode {
    pub const ALL: &'static [Self] = &[
        Self::Off,
        Self::SmoothGpu,
        Self::UltraSmoothGpu,
        Self::FramerateBlend,
        Self::MotionFast,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "關閉補幀",
            Self::SmoothGpu => "GPU 流暢補幀（Linear，極低負擔）",
            Self::UltraSmoothGpu => "GPU 柔滑補幀（Sphinx）",
            Self::FramerateBlend => "多執行緒平滑補幀（Framerate，場景防殘影）",
            Self::MotionFast => "真實動態補償補幀（MCI 光流，效果最明顯）",
        }
    }
}

pub fn shaders_root_dir() -> PathBuf {
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("ani-gamer-client").join("shaders")
}

pub fn anime4k_dir() -> PathBuf {
    shaders_root_dir().join("anime4k")
}

pub fn ensure_builtin_shaders() -> Result<PathBuf> {
    let root = shaders_root_dir();
    std::fs::create_dir_all(&root)?;
    let cas_path = root.join("builtin_cas.glsl");
    if !cas_path.exists() {
        std::fs::write(&cas_path, BUILTIN_CAS_GLSL)?;
    }
    Ok(cas_path)
}

pub fn is_anime4k_installed() -> bool {
    let dir = anime4k_dir();
    ANIME4K_FILES
        .iter()
        .all(|(fname, _)| dir.join(fname).exists())
}

/// Resolve the ordered list of absolute GLSL shader paths for the selected upscale mode.
pub fn resolve_shader_paths(mode: UpscaleMode) -> Result<Vec<PathBuf>> {
    match mode {
        UpscaleMode::Off | UpscaleMode::HighQuality => Ok(Vec::new()),
        UpscaleMode::BuiltInCas => Ok(vec![ensure_builtin_shaders()?]),
        _ => {
            let dir = anime4k_dir();
            let mut paths = Vec::new();
            for fname in mode.shader_filenames() {
                let p = dir.join(fname);
                if !p.exists() {
                    return Err(anyhow!("尚未下載 Anime4K 著色器：{fname}"));
                }
                paths.push(p);
            }
            Ok(paths)
        }
    }
}

/// Download official Anime4K v4.0.1 GLSL shaders from GitHub into `~/.local/share/ani-gamer-client/shaders/anime4k`.
pub async fn download_anime4k_shaders() -> Result<usize> {
    let dir = anime4k_dir();
    std::fs::create_dir_all(&dir).context("建立 Anime4K 目錄失敗")?;

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()?;

    let mut downloaded = 0usize;
    for (fname, rel_path) in ANIME4K_FILES {
        let dest = dir.join(fname);
        if dest.exists() {
            continue;
        }
        let url = format!("{ANIME4K_BASE_URL}/{rel_path}");
        let resp = client
            .get(&url)
            .send()
            .await
            .with_context(|| format!("下載 {fname} 失敗"))?;
        if !resp.status().is_success() {
            return Err(anyhow!("下載 {fname} 失敗（HTTP {}）", resp.status()));
        }
        let body = resp.text().await?;
        std::fs::write(&dest, body)?;
        downloaded += 1;
    }

    Ok(downloaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_upscale_presets() {
        assert!(!UpscaleMode::Off.needs_anime4k());
        assert!(!UpscaleMode::BuiltInCas.needs_anime4k());
        assert!(UpscaleMode::Anime4kAFast.needs_anime4k());
        assert_eq!(UpscaleMode::Anime4kAFast.shader_filenames().len(), 6);
        assert_eq!(UpscaleMode::Anime4kAHq.shader_filenames().len(), 7);
        assert_eq!(TargetResolution::Qhd2k.compute_fbo_size(1280, 720), (2560, 1440));
        assert_eq!(TargetResolution::Uhd4k.compute_fbo_size(1920, 1080), (3840, 2160));
    }
}
