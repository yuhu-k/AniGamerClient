use crate::enhance::{InterpMode, TargetFps, TargetResolution, UpscaleMode};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

pub const DEFAULT_SN: &str = "53391";
pub const DEFAULT_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub cookie: String,
    pub user_agent: String,
    pub volume: f64,
    pub danmu_enabled: bool,
    pub danmu_opacity: f32,
    pub danmu_font_scale: f32,
    pub danmu_speed: f32,
    pub danmu_area_ratio: f32,
    pub preferred_quality: String,
    pub upscale_mode: UpscaleMode,
    pub target_resolution: TargetResolution,
    pub interp_mode: InterpMode,
    pub target_fps: TargetFps,
    pub deband: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            cookie: String::new(),
            user_agent: DEFAULT_USER_AGENT.to_string(),
            volume: 85.0,
            danmu_enabled: true,
            danmu_opacity: 0.88,
            danmu_font_scale: 1.0,
            danmu_speed: 1.0,
            danmu_area_ratio: 0.75,
            preferred_quality: "1080p".to_string(),
            upscale_mode: UpscaleMode::HighQuality,
            target_resolution: TargetResolution::Native,
            interp_mode: InterpMode::Off,
            target_fps: TargetFps::Native,
            deband: true,
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join("ani-gamer-client").join("config.toml")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(cfg) = toml::from_str::<Self>(&content) {
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let content = toml::to_string_pretty(self)?;
        fs::write(path, content)?;
        Ok(())
    }

    /// Normalize a pasted cookie string or Cookie-Editor JSON array into a `Cookie` header string.
    pub fn normalize_cookie_input(raw: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return String::new();
        }

        // Support Cookie-Editor / EditThisCookie JSON export
        if trimmed.starts_with('[') || trimmed.starts_with('{') {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
                let mut pairs = Vec::new();
                if let Some(arr) = val.as_array() {
                    for item in arr {
                        if let (Some(name), Some(value)) = (
                            item.get("name").and_then(|v| v.as_str()),
                            item.get("value").and_then(|v| v.as_str()),
                        ) {
                            let n = name.trim();
                            if !n.is_empty() {
                                pairs.push(format!("{n}={}", value.trim()));
                            }
                        }
                    }
                    if !pairs.is_empty() {
                        return pairs.join("; ");
                    }
                } else if let Some(obj) = val.as_object() {
                    for (k, v) in obj {
                        if let Some(s) = v.as_str() {
                            pairs.push(format!("{}={}", k.trim(), s.trim()));
                        }
                    }
                    if !pairs.is_empty() {
                        return pairs.join("; ");
                    }
                }
            }
        }

        // Strip optional leading "Cookie:" prefix
        let lower = trimmed.to_ascii_lowercase();
        let body = if lower.starts_with("cookie:") {
            trimmed[7..].trim()
        } else {
            trimmed
        };
        body.replace(['\r', '\n'], "")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_cookie_header() {
        let out = AppConfig::normalize_cookie_input("Cookie: BAHAID=user1; BAHARUNE=xyz\n");
        assert_eq!(out, "BAHAID=user1; BAHARUNE=xyz");
    }

    #[test]
    fn test_normalize_cookie_json() {
        let raw = r#"[{"name":"BAHAID","value":"abc"},{"name":"BAHARUNE","value":"def"}]"#;
        let out = AppConfig::normalize_cookie_input(raw);
        assert_eq!(out, "BAHAID=abc; BAHARUNE=def");
    }
}
