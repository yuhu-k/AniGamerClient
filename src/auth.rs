//! Browser-handoff login using the user's personal Google Chrome profile.
//!
//! Opens `ani.gamer.com.tw` directly in the user's existing personal Chrome (no incognito,
//! no isolated profile) with a one-time localhost callback port & token in the URL fragment.
//! The companion `chrome-extension/` reads `.gamer.com.tw` cookies (including HttpOnly) via
//! Chrome's official `chrome.cookies` API, POSTs them back to `127.0.0.1:<port>/callback`,
//! closes the tab, and returns control to the native Rust player.

use crate::api::ANI_ORIGIN;
use crate::config::DEFAULT_SN;
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const DEFAULT_CALLBACK_PORT: u16 = 19876;

#[derive(Debug, Clone)]
pub struct ChromeLoginResult {
    pub baha_id: String,
    pub cookie_header: String,
    pub user_agent: String,
}

#[derive(Debug, Deserialize)]
struct SyncCookie {
    name: String,
    value: String,
    #[serde(default = "default_domain")]
    domain: String,
}

fn default_domain() -> String {
    ".gamer.com.tw".to_string()
}

#[derive(Debug, Deserialize)]
struct CallbackPayload {
    #[serde(default)]
    token: String,
    cookies: Vec<SyncCookie>,
    #[serde(rename = "userAgent", default)]
    user_agent: String,
}

pub fn extension_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        // target/release/ani-gamer-client -> repo root / chrome-extension
        if let Some(root) = exe.parent().and_then(|p| p.parent()).and_then(|p| p.parent()) {
            let candidate = root.join("chrome-extension");
            if candidate.exists() {
                return candidate;
            }
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("chrome-extension")
}

pub fn extract_baha_id(cookie: &str) -> Option<String> {
    for part in cookie.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == "BAHAID" && !v.trim().is_empty() {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

pub fn find_chrome_binary() -> Result<PathBuf> {
    if let Ok(env_path) = std::env::var("ANI_CHROME_BIN") {
        let p = PathBuf::from(env_path);
        if p.exists() {
            return Ok(p);
        }
    }

    let candidates = [
        "/usr/bin/google-chrome-stable",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/brave-browser",
    ];
    for path in candidates {
        if Path::new(path).exists() {
            return Ok(PathBuf::from(path));
        }
    }

    for name in [
        "google-chrome-stable",
        "google-chrome",
        "chromium",
        "chromium-browser",
        "brave-browser",
    ] {
        if let Ok(out) = Command::new("which").arg(name).output() {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Ok(PathBuf::from(s));
                }
            }
        }
    }

    Err(anyhow!(
        "找不到 Google Chrome / Chromium。請確認已安裝 Chrome 或設定環境變數 ANI_CHROME_BIN。"
    ))
}

fn generate_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    format!("{:016x}{:08x}", nanos ^ (pid << 32), (nanos >> 64) as u32 ^ std::process::id())
}

pub async fn login_via_personal_chrome(
    target_sn: Option<String>,
    cancel: Arc<AtomicBool>,
) -> Result<ChromeLoginResult> {
    let chrome_bin = find_chrome_binary()?;

    // Bind localhost callback server (prefer 19876 for easy manual sync fallback)
    let listener = match TcpListener::bind(("127.0.0.1", DEFAULT_CALLBACK_PORT)).await {
        Ok(l) => l,
        Err(_) => TcpListener::bind(("127.0.0.1", 0))
            .await
            .context("無法啟動本機登入回呼伺服器")?,
    };
    let port = listener.local_addr()?.port();
    let token = generate_token();

    let sn = target_sn.unwrap_or_else(|| DEFAULT_SN.to_string());
    let launch_url = format!(
        "{ANI_ORIGIN}/animeVideo.php?sn={sn}#ani_client_port={port}&ani_client_token={token}"
    );

    // Open directly in the user's personal Chrome profile (no --user-data-dir, no --incognito)
    Command::new(&chrome_bin)
        .arg(&launch_url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("無法啟動個人 Chrome：{}", chrome_bin.display()))?;

    let deadline = Instant::now() + Duration::from_secs(300);

    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return Err(anyhow!("已取消 Chrome 登入"));
        }

        let accept_res = tokio::time::timeout(Duration::from_millis(300), listener.accept()).await;
        let Ok(Ok((mut stream, _))) = accept_res else {
            continue;
        };

        let mut buf = Vec::with_capacity(16384);
        let mut chunk = [0u8; 4096];
        let mut expected_total: Option<usize> = None;

        // Read HTTP request headers + body
        let read_deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < read_deadline {
            let n = match tokio::time::timeout(Duration::from_millis(300), stream.read(&mut chunk)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(n)) => n,
                _ => break,
            };
            buf.extend_from_slice(&chunk[..n]);

            if expected_total.is_none() {
                if let Some(hdr_end) = find_header_end(&buf) {
                    let headers_str = String::from_utf8_lossy(&buf[..hdr_end]);
                    let content_len = parse_content_length(&headers_str).unwrap_or(0);
                    expected_total = Some(hdr_end + content_len);
                }
            }
            if let Some(total) = expected_total {
                if buf.len() >= total {
                    break;
                }
            }
        }

        let req_str = String::from_utf8_lossy(&buf);

        // Handle CORS preflight
        if req_str.starts_with("OPTIONS ") {
            let resp = "HTTP/1.1 204 No Content\r\n\
                Access-Control-Allow-Origin: *\r\n\
                Access-Control-Allow-Methods: POST, OPTIONS\r\n\
                Access-Control-Allow-Headers: Content-Type\r\n\
                Content-Length: 0\r\n\
                Connection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes()).await;
            continue;
        }

        if !req_str.starts_with("POST /callback") {
            let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes()).await;
            continue;
        }

        let Some(hdr_end) = find_header_end(&buf) else {
            continue;
        };
        let body = &buf[hdr_end..];
        let payload: CallbackPayload = match serde_json::from_slice(body) {
            Ok(p) => p,
            Err(_) => {
                let resp = "HTTP/1.1 400 Bad Request\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes()).await;
                continue;
            }
        };

        // Allow matching token (automatic flow) or empty token from manual popup click on 127.0.0.1
        if !payload.token.is_empty() && payload.token != token {
            let resp = "HTTP/1.1 403 Forbidden\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes()).await;
            continue;
        }

        let cookie_header = format_gamer_cookie_header(&payload.cookies);
        let Some(baha_id) = extract_baha_id(&cookie_header) else {
            let resp = "HTTP/1.1 400 Bad Request\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes()).await;
            continue;
        };

        let resp = "HTTP/1.1 200 OK\r\n\
            Access-Control-Allow-Origin: *\r\n\
            Content-Type: application/json\r\n\
            Content-Length: 11\r\n\
            Connection: close\r\n\r\n\
            {\"ok\":true}";
        let _ = stream.write_all(resp.as_bytes()).await;

        return Ok(ChromeLoginResult {
            baha_id,
            cookie_header,
            user_agent: payload.user_agent,
        });
    }

    Err(anyhow!("等待個人 Chrome 同步 Cookie 逾時（超過 5 分鐘）"))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|pos| pos + 4)
}

fn parse_content_length(headers: &str) -> Option<usize> {
    for line in headers.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                return v.trim().parse::<usize>().ok();
            }
        }
    }
    None
}

fn is_gamer_domain(domain: &str) -> bool {
    let d = domain.trim_start_matches('.').to_ascii_lowercase();
    d == "gamer.com.tw" || d.ends_with(".gamer.com.tw")
}

fn format_gamer_cookie_header(cookies: &[SyncCookie]) -> String {
    let mut map = BTreeMap::<String, (bool, String)>::new();
    for c in cookies {
        if !is_gamer_domain(&c.domain) || c.name.is_empty() {
            continue;
        }
        let is_ani = c.domain.to_ascii_lowercase().contains("ani.gamer.com.tw");
        match map.get(&c.name) {
            Some((prev_ani, _)) if *prev_ani && !is_ani => {}
            _ => {
                map.insert(c.name.clone(), (is_ani, c.value.clone()));
            }
        }
    }
    map.into_iter()
        .map(|(k, (_, v))| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_baha_id() {
        assert_eq!(
            extract_baha_id("foo=1; BAHAID=testuser; BAHARUNE=xyz"),
            Some("testuser".to_string())
        );
        assert_eq!(extract_baha_id("foo=1"), None);
    }

    #[test]
    fn test_format_gamer_cookie_header_prefers_ani_domain() {
        let cookies = vec![
            SyncCookie {
                name: "BAHAID".into(),
                value: "u1".into(),
                domain: ".gamer.com.tw".into(),
            },
            SyncCookie {
                name: "sid".into(),
                value: "broad".into(),
                domain: ".gamer.com.tw".into(),
            },
            SyncCookie {
                name: "sid".into(),
                value: "ani_specific".into(),
                domain: "ani.gamer.com.tw".into(),
            },
            SyncCookie {
                name: "other".into(),
                value: "ignored".into(),
                domain: "google.com".into(),
            },
        ];
        let header = format_gamer_cookie_header(&cookies);
        assert_eq!(header, "BAHAID=u1; sid=ani_specific");
    }

    #[test]
    fn test_parse_content_length() {
        let h = "POST /callback HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 42\r\n";
        assert_eq!(parse_content_length(h), Some(42));
    }
}
