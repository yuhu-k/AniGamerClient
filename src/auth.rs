//! Browser-handoff login via an isolated Google Chrome profile and local CDP.
//!
//! Launches a visible Chrome window with its own dedicated `--user-data-dir` so the user
//! can log into Bahamut normally (including 2FA / passkeys / any verification). Once login
//! completes on `gamer.com.tw` and `ani.gamer.com.tw` settles, this module reads the session
//! cookies and matching User-Agent over localhost CDP, closes the temporary window, and
//! hands them back to the native Rust player.

use crate::api::ANI_ORIGIN;
use crate::config::DEFAULT_SN;
use anyhow::{anyhow, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message;

const LOGIN_URL: &str = "https://user.gamer.com.tw/login.php";

#[derive(Debug, Clone)]
pub struct ChromeLoginResult {
    pub baha_id: String,
    pub cookie_header: String,
    pub user_agent: String,
}

#[derive(Debug, Deserialize)]
struct CdpVersion {
    #[serde(rename = "webSocketDebuggerUrl")]
    ws_url: String,
    #[serde(rename = "User-Agent")]
    user_agent: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CdpTarget {
    #[serde(rename = "type")]
    target_type: Option<String>,
    url: Option<String>,
    title: Option<String>,
    #[serde(rename = "webSocketDebuggerUrl")]
    ws_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CdpCookie {
    name: String,
    value: String,
    domain: String,
}

pub fn chrome_profile_dir() -> PathBuf {
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("ani-gamer-client").join("chrome-login-profile")
}

pub fn clear_chrome_profile() {
    let dir = chrome_profile_dir();
    if dir.exists() {
        let _ = std::fs::remove_dir_all(dir);
    }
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
        "找不到 Google Chrome / Chromium。請安裝 Chrome 或設定環境變數 ANI_CHROME_BIN。"
    ))
}

fn allocate_local_port() -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").context("無法分配本機除錯埠號")?;
    Ok(listener.local_addr()?.port())
}

struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn is_exited(&mut self) -> bool {
        if let Some(ref mut child) = self.0 {
            matches!(child.try_wait(), Ok(Some(_)))
        } else {
            true
        }
    }

    fn kill_now(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

pub async fn login_via_chrome(
    target_sn: Option<String>,
    cancel: Arc<AtomicBool>,
) -> Result<ChromeLoginResult> {
    let chrome_bin = find_chrome_binary()?;
    let port = allocate_local_port()?;
    let profile_dir = chrome_profile_dir();
    std::fs::create_dir_all(&profile_dir).context("建立 Chrome 登入設定檔目錄失敗")?;

    let sn = target_sn.unwrap_or_else(|| DEFAULT_SN.to_string());
    let ani_target_url = format!("{ANI_ORIGIN}/animeVideo.php?sn={sn}");
    let start_url = if profile_dir.join("Default").join("Cookies").exists() {
        ani_target_url.as_str()
    } else {
        LOGIN_URL
    };

    let child = Command::new(&chrome_bin)
        .arg(format!("--remote-debugging-port={port}"))
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--window-size=1024,760")
        .arg(start_url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("無法啟動 Chrome：{}", chrome_bin.display()))?;

    let mut guard = ChildGuard(Some(child));
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()?;

    // 1. Wait for Chrome CDP endpoint to come up
    let version_url = format!("http://127.0.0.1:{port}/json/version");
    let mut version_info: Option<CdpVersion> = None;
    let boot_deadline = Instant::now() + Duration::from_secs(20);

    while Instant::now() < boot_deadline {
        if cancel.load(Ordering::Relaxed) {
            return Err(anyhow!("已取消 Chrome 登入"));
        }
        if guard.is_exited() {
            return Err(anyhow!("Chrome 視窗在完成登入前已關閉"));
        }
        if let Ok(resp) = http.get(&version_url).send().await {
            if let Ok(v) = resp.json::<CdpVersion>().await {
                version_info = Some(v);
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    let version = version_info.ok_or_else(|| anyhow!("等待 Chrome 啟動逾時"))?;
    let user_agent = version.user_agent.unwrap_or_default();

    // 2. Connect to Browser-level CDP WebSocket to poll cookies across all gamer.com.tw domains
    let (mut ws, _) = tokio_tungstenite::connect_async(&version.ws_url)
        .await
        .context("連線至 Chrome CDP 失敗")?;

    let mut msg_id: u64 = 1;
    let mut navigated_to_ani = false;
    let mut ani_settle_since: Option<Instant> = None;
    let login_deadline = Instant::now() + Duration::from_secs(300);

    while Instant::now() < login_deadline {
        if cancel.load(Ordering::Relaxed) {
            return Err(anyhow!("已取消 Chrome 登入"));
        }
        if guard.is_exited() {
            return Err(anyhow!("Chrome 視窗已關閉，未完成登入"));
        }

        let cookies = fetch_all_cookies(&mut ws, &mut msg_id).await.unwrap_or_default();
        let gamer_cookies: Vec<&CdpCookie> = cookies
            .iter()
            .filter(|c| is_gamer_domain(&c.domain))
            .collect();

        let baha_id = gamer_cookies
            .iter()
            .find(|c| c.name == "BAHAID" && !c.value.is_empty())
            .map(|c| c.value.clone());
        let has_rune = gamer_cookies
            .iter()
            .any(|c| c.name == "BAHARUNE" && !c.value.is_empty());

        if let (Some(uid), true) = (baha_id, has_rune) {
            // Once logged into Bahamut, navigate the visible Chrome tab to ani.gamer.com.tw
            // so ani.gamer.com.tw session / verification cookies are established naturally.
            let targets = fetch_targets(&http, port).await.unwrap_or_default();
            let on_ani_ready = targets.iter().any(|t| {
                let is_page = t.target_type.as_deref() == Some("page");
                let url = t.url.as_deref().unwrap_or("");
                let title = t.title.as_deref().unwrap_or("");
                is_page
                    && url.contains("ani.gamer.com.tw")
                    && !title.contains("Just a moment")
                    && !title.is_empty()
            });

            if !navigated_to_ani && !on_ani_ready {
                if let Some(page) = targets
                    .iter()
                    .find(|t| t.target_type.as_deref() == Some("page") && t.ws_url.is_some())
                {
                    if let Some(ref page_ws) = page.ws_url {
                        let _ = navigate_page(page_ws, &ani_target_url).await;
                        navigated_to_ani = true;
                    }
                }
            }

            if on_ani_ready {
                let since = ani_settle_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_millis(1200) {
                    // Re-fetch final settled cookies
                    let final_cookies =
                        fetch_all_cookies(&mut ws, &mut msg_id).await.unwrap_or(cookies);
                    let header = format_gamer_cookie_header(&final_cookies);
                    // Close Chrome gracefully via CDP Browser.close
                    let _ = send_cdp_command(&mut ws, &mut msg_id, "Browser.close", json!({})).await;
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    guard.kill_now();

                    return Ok(ChromeLoginResult {
                        baha_id: uid,
                        cookie_header: header,
                        user_agent,
                    });
                }
            }
        }

        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    Err(anyhow!("Chrome 登入逾時（超過 5 分鐘）"))
}

fn is_gamer_domain(domain: &str) -> bool {
    let d = domain.trim_start_matches('.').to_ascii_lowercase();
    d == "gamer.com.tw" || d.ends_with(".gamer.com.tw")
}

fn format_gamer_cookie_header(cookies: &[CdpCookie]) -> String {
    // Prefer ani.gamer.com.tw specific cookies over broader .gamer.com.tw if same name exists
    let mut map = std::collections::BTreeMap::<String, (bool, String)>::new();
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

async fn fetch_targets(http: &reqwest::Client, port: u16) -> Result<Vec<CdpTarget>> {
    let list_url = format!("http://127.0.0.1:{port}/json/list");
    let targets = http.get(list_url).send().await?.json::<Vec<CdpTarget>>().await?;
    Ok(targets)
}

async fn navigate_page(page_ws_url: &str, url: &str) -> Result<()> {
    let (mut ws, _) = tokio_tungstenite::connect_async(page_ws_url).await?;
    let mut id = 1u64;
    let _ = send_cdp_command(&mut ws, &mut id, "Page.navigate", json!({ "url": url })).await?;
    Ok(())
}

async fn fetch_all_cookies<S>(ws: &mut S, msg_id: &mut u64) -> Result<Vec<CdpCookie>>
where
    S: SinkExt<Message> + StreamExt<Item = std::result::Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    S::Error: std::fmt::Display,
{
    let val = send_cdp_command(ws, msg_id, "Storage.getCookies", json!({})).await?;
    let cookies_val = val
        .get("result")
        .and_then(|r| r.get("cookies"))
        .cloned()
        .unwrap_or(Value::Array(Vec::new()));
    let cookies: Vec<CdpCookie> = serde_json::from_value(cookies_val).unwrap_or_default();
    Ok(cookies)
}

async fn send_cdp_command<S>(
    ws: &mut S,
    msg_id: &mut u64,
    method: &str,
    params: Value,
) -> Result<Value>
where
    S: SinkExt<Message> + StreamExt<Item = std::result::Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    S::Error: std::fmt::Display,
{
    let id = *msg_id;
    *msg_id += 1;
    let payload = json!({
        "id": id,
        "method": method,
        "params": params,
    });
    ws.send(Message::Text(payload.to_string().into()))
        .await
        .map_err(|e| anyhow!("CDP send error: {e}"))?;

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let next = tokio::time::timeout(Duration::from_secs(2), ws.next()).await;
        match next {
            Ok(Some(Ok(Message::Text(txt)))) => {
                if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                    if v.get("id").and_then(|i| i.as_u64()) == Some(id) {
                        return Ok(v);
                    }
                }
            }
            Ok(Some(Ok(_))) => continue,
            _ => break,
        }
    }
    Err(anyhow!("CDP command {method} timed out"))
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
            CdpCookie {
                name: "BAHAID".into(),
                value: "u1".into(),
                domain: ".gamer.com.tw".into(),
            },
            CdpCookie {
                name: "sid".into(),
                value: "broad".into(),
                domain: ".gamer.com.tw".into(),
            },
            CdpCookie {
                name: "sid".into(),
                value: "ani_specific".into(),
                domain: "ani.gamer.com.tw".into(),
            },
            CdpCookie {
                name: "other".into(),
                value: "ignored".into(),
                domain: "google.com".into(),
            },
        ];
        let header = format_gamer_cookie_header(&cookies);
        assert_eq!(header, "BAHAID=u1; sid=ani_specific");
    }
}
