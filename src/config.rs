use crate::enhance::{InterpMode, TargetFps, TargetResolution, UpscaleMode};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_SN: &str = "53391";
pub const DEFAULT_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchHistoryEntry {
    pub sn: String,
    pub title: String,
    pub episode: String,
    pub cover_url: String,
    pub position_sec: f64,
    pub duration_sec: f64,
    pub watched_at: u64,
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct WatchHistory;

impl WatchHistory {
    pub fn path() -> PathBuf {
        let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join("ani-gamer-client").join("watch_history.json")
    }

    pub fn load() -> Vec<WatchHistoryEntry> {
        let path = Self::path();
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(list) = serde_json::from_str::<Vec<WatchHistoryEntry>>(&content) {
                return list;
            }
        }
        Vec::new()
    }

    pub fn save(entries: &[WatchHistoryEntry]) -> Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let content = serde_json::to_string_pretty(entries)?;
        fs::write(path, content)?;
        Ok(())
    }

    pub fn upsert(entries: &mut Vec<WatchHistoryEntry>, mut entry: WatchHistoryEntry) {
        if let Some(pos) = entries.iter().position(|e| e.sn == entry.sn) {
            let old = entries.remove(pos);
            if entry.cover_url.is_empty() {
                entry.cover_url = old.cover_url;
            }
            if entry.episode.is_empty() {
                entry.episode = old.episode;
            }
            if entry.duration_sec <= 0.1 && old.duration_sec > 0.1 {
                entry.duration_sec = old.duration_sec;
            }
        }
        entries.insert(0, entry);
        if entries.len() > 100 {
            entries.truncate(100);
        }
    }
}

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

    #[test]
    fn test_watch_history_upsert_and_dedup() {
        let mut hist = Vec::new();
        WatchHistory::upsert(
            &mut hist,
            WatchHistoryEntry {
                sn: "53391".to_string(),
                title: "測試動畫".to_string(),
                episode: "1".to_string(),
                cover_url: "https://example.com/1.jpg".to_string(),
                position_sec: 120.0,
                duration_sec: 1440.0,
                watched_at: 1000,
            },
        );
        WatchHistory::upsert(
            &mut hist,
            WatchHistoryEntry {
                sn: "99999".to_string(),
                title: "另一部".to_string(),
                episode: "2".to_string(),
                cover_url: String::new(),
                position_sec: 50.0,
                duration_sec: 1440.0,
                watched_at: 1005,
            },
        );
        // Re-watching 53391 moves it back to index 0 and preserves cover_url when empty
        WatchHistory::upsert(
            &mut hist,
            WatchHistoryEntry {
                sn: "53391".to_string(),
                title: "測試動畫".to_string(),
                episode: "1".to_string(),
                cover_url: String::new(),
                position_sec: 300.0,
                duration_sec: 1440.0,
                watched_at: 1010,
            },
        );
        assert_eq!(hist.len(), 2);
        assert_eq!(hist[0].sn, "53391");
        assert_eq!(hist[0].position_sec, 300.0);
        assert_eq!(hist[0].cover_url, "https://example.com/1.jpg");
    }
}
