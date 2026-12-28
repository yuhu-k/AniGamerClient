use anyhow::{anyhow, Context, Result};
use regex::Regex;
use reqwest::cookie::Jar;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, ORIGIN, REFERER, USER_AGENT};
use serde::Deserialize;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use url::Url;

pub const ANI_ORIGIN: &str = "https://ani.gamer.com.tw";
pub const ANI_REFERER: &str = "https://ani.gamer.com.tw/";
pub const API_ORIGIN: &str = "https://api.gamer.com.tw";

#[derive(Debug, Clone)]
pub enum TargetInput {
    AniSn(String),
    AniRef(String),
    DirectStream { url: String, title: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Episode {
    pub sn: String,
    pub label: String,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualityVariant {
    pub label: String,
    pub height: u32,
    pub bandwidth: u64,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct DanmuItem {
    pub text: String,
    pub color: [u8; 3],
    pub size: u8,     // 0=small, 1=medium, 2=large
    pub position: u8, // 0=scroll, 1=top, 2=bottom
    pub time_sec: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeAnimeCard {
    pub sn: String,
    pub anime_sn: String,
    pub title: String,
    pub episode: String,
    pub date_label: String,
    pub time_label: String,
    pub cover_url: String,
    pub is_favorite: bool,
    /// True if `sn` is an animeRef.php?sn=... ID (e.g. search result poster) rather than animeVideo.php?sn=...
    pub is_ref: bool,
}

#[derive(Debug, Clone)]
pub struct LoadedAnime {
    pub sn: Option<String>,
    pub title: String,
    #[allow(dead_code)]
    pub cover_url: String,
    pub episodes: Vec<Episode>,
    pub master_url: Option<String>,
    pub qualities: Vec<QualityVariant>,
    pub danmu: Vec<DanmuItem>,
    pub notice: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DeviceIdResp {
    deviceid: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenResp {
    #[serde(default)]
    vip: bool,
    #[serde(default)]
    time: Option<i64>,
    #[serde(default)]
    error: Option<TokenError>,
}

#[derive(Debug, Deserialize)]
struct TokenError {
    code: Option<i64>,
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawDanmu {
    text: String,
    color: String,
    #[serde(default = "default_size")]
    size: u8,
    #[serde(default)]
    position: u8,
    time: f64,
}

fn default_size() -> u8 {
    1
}

pub fn parse_target_input(raw: &str) -> Result<TargetInput> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("請輸入 sn 編號、動畫瘋網址或影片路徑"));
    }

    // Plain numeric SN
    if trimmed.chars().all(|c| c.is_ascii_digit()) {
        return Ok(TargetInput::AniSn(trimmed.to_string()));
    }

    // "sn=53391"
    let sn_re = Regex::new(r"^(?:sn=)?(\d+)$").unwrap();
    if let Some(cap) = sn_re.captures(trimmed) {
        return Ok(TargetInput::AniSn(cap[1].to_string()));
    }

    // Local file path
    if Path::new(trimmed).exists() {
        let title = Path::new(trimmed)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| trimmed.to_string());
        return Ok(TargetInput::DirectStream {
            url: trimmed.to_string(),
            title,
        });
    }

    // URL
    let url_str = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };

    let parsed = Url::parse(&url_str).context("無法解析網址格式")?;
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();

    if host == "ani.gamer.com.tw" {
        let is_ref = parsed.path().contains("animeRef.php");
        for (k, v) in parsed.query_pairs() {
            if k == "sn" && v.chars().all(|c| c.is_ascii_digit()) && !v.is_empty() {
                return Ok(if is_ref {
                    TargetInput::AniRef(v.to_string())
                } else {
                    TargetInput::AniSn(v.to_string())
                });
            }
        }
        return Err(anyhow!("動畫瘋網址缺少有效的 sn 參數"));
    }

    // Direct media stream (e.g. .m3u8, .mp4, .mkv)
    let title = parsed
        .path_segments()
        .and_then(|mut s| s.next_back())
        .filter(|s| !s.is_empty())
        .unwrap_or("Direct Stream")
        .to_string();

    Ok(TargetInput::DirectStream {
        url: parsed.to_string(),
        title,
    })
}

pub fn build_http_client(cookie: &str, user_agent: &str) -> Result<reqwest::Client> {
    let mut headers = HeaderMap::new();
    headers.insert(ORIGIN, HeaderValue::from_static(ANI_ORIGIN));
    headers.insert(REFERER, HeaderValue::from_static(ANI_REFERER));
    if let Ok(ua) = HeaderValue::from_str(user_agent.trim()) {
        headers.insert(USER_AGENT, ua);
    }

    // Seed reqwest's Cookie Jar for both ani.gamer.com.tw and api.gamer.com.tw
    // so Set-Cookie responses merge cleanly without duplicate Cookie headers.
    let jar = Arc::new(Jar::default());
    if !cookie.trim().is_empty() {
        let ani_url = Url::parse(ANI_REFERER).unwrap();
        let api_url = Url::parse(&format!("{API_ORIGIN}/")).unwrap();
        for part in cookie.split(';') {
            let trimmed = part.trim();
            if trimmed.contains('=') {
                let with_domain = format!("{trimmed}; Domain=.gamer.com.tw; Path=/");
                jar.add_cookie_str(&with_domain, &ani_url);
                jar.add_cookie_str(trimmed, &ani_url);
                jar.add_cookie_str(trimmed, &api_url);
            }
        }
    }

    reqwest::Client::builder()
        .default_headers(headers)
        .cookie_provider(jar)
        .gzip(true)
        .build()
        .context("建立 HTTP 客戶端失敗")
}

pub async fn fetch_home_recent(cookie: &str, user_agent: &str) -> Result<Vec<HomeAnimeCard>> {
    let client = build_http_client(cookie, user_agent)?;
    let is_logged_in = cookie.contains("BAHAID=");

    let home_fut = client.get(ANI_REFERER).send();
    let gather_fut = async {
        if !is_logged_in {
            return HashSet::new();
        }
        fetch_my_gather_sns(&client).await
    };

    let (home_res, fav_sns) = tokio::join!(home_fut, gather_fut);

    let resp = home_res.context("讀取動畫瘋首頁失敗")?;
    let status = resp.status();
    let html = resp.text().await.unwrap_or_default();

    if status.as_u16() == 403 || html.contains("Just a moment...") || html.contains("cf-turnstile") {
        return Err(anyhow!(
            "首頁受 Cloudflare 驗證保護（HTTP {status}），請點右上角「Chrome 登入」同步 Cookie 後重試。"
        ));
    }

    let mut cards = parse_home_recent_html(&html);
    if cards.is_empty() {
        return Err(anyhow!("未從動畫瘋首頁解析到近期更新動畫（HTTP {status}）"));
    }

    if !fav_sns.is_empty() {
        for card in &mut cards {
            if (!card.anime_sn.is_empty() && fav_sns.contains(&card.anime_sn))
                || fav_sns.contains(&card.sn)
            {
                card.is_favorite = true;
            }
        }
    }

    let matched_favs = cards.iter().filter(|c| c.is_favorite).count();
    eprintln!(
        "[ani-api] home: total={} cards, mygather fav_sns={}, matched_favs={}",
        cards.len(),
        fav_sns.len(),
        matched_favs
    );
    Ok(cards)
}

/// Fetch the logged-in Bahamut account's watch history from the official
/// `https://api.gamer.com.tw/anime/v3/history.php` JSON API (up to 3 pages).
pub async fn fetch_watch_history(cookie: &str, user_agent: &str) -> Result<Vec<HomeAnimeCard>> {
    if !cookie.contains("BAHAID=") {
        return Err(anyhow!("尚未登入巴哈姆特帳號，請先點擊「Chrome 登入」。"));
    }
    let client = build_http_client(cookie, user_agent)?;
    let mut all_cards = Vec::new();
    let mut seen_sn = HashSet::new();

    for page in 1..=3usize {
        let url = format!("{API_ORIGIN}/anime/v3/history.php?page={page}");
        let resp = client
            .get(&url)
            .header(ORIGIN, ANI_ORIGIN)
            .header(REFERER, format!("{ANI_ORIGIN}/viewList.php"))
            .send()
            .await
            .context("讀取巴哈姆特帳號觀看紀錄失敗")?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();

        if status.as_u16() == 403 || text.contains("Just a moment...") || text.contains("cf-turnstile") {
            return Err(anyhow!(
                "觀看紀錄受 Cloudflare 驗證保護（HTTP {status}），請點右上角「Chrome 登入」刷新 Cookie 後重試。"
            ));
        }

        let (page_cards, total_page) = parse_history_api_json(&text).with_context(|| {
            let preview: String = text.trim().chars().take(120).collect();
            format!("解析觀看紀錄 API 失敗（HTTP {status}，回應：{preview:?}）")
        })?;

        eprintln!(
            "[ani-api] history.php?page={page} -> HTTP {status}, items={}, totalPage={total_page}",
            page_cards.len()
        );

        for card in page_cards {
            if seen_sn.insert(card.sn.clone()) {
                all_cards.push(card);
            }
        }

        if page >= total_page || total_page == 0 {
            break;
        }
    }

    Ok(all_cards)
}

/// Parse `https://api.gamer.com.tw/anime/v3/history.php` JSON response into `(cards, total_page)`.
pub fn parse_history_api_json(json_str: &str) -> Result<(Vec<HomeAnimeCard>, usize)> {
    let val: serde_json::Value = serde_json::from_str(json_str)?;

    if let Some(err) = val.get("error") {
        if !err.is_null() {
            let msg = err
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("登入狀態已失效，請重新點擊「Chrome 登入」");
            return Err(anyhow!("{msg}"));
        }
    }

    let data = val
        .get("data")
        .ok_or_else(|| anyhow!("觀看紀錄回應缺少 data 欄位"))?;
    let total_page = data
        .get("totalPage")
        .and_then(|v| v.as_u64())
        .unwrap_or(1) as usize;
    let Some(list) = data.get("history").and_then(|v| v.as_array()) else {
        return Ok((Vec::new(), total_page));
    };

    let mut cards = Vec::with_capacity(list.len());
    for item in list {
        let video_sn = item
            .get("videoSn")
            .and_then(|v| v.as_u64().map(|n| n.to_string()).or_else(|| v.as_str().map(|s| s.to_string())))
            .unwrap_or_default();
        if video_sn.is_empty() {
            continue;
        }
        let anime_sn = item
            .get("animeSn")
            .and_then(|v| v.as_u64().map(|n| n.to_string()).or_else(|| v.as_str().map(|s| s.to_string())))
            .unwrap_or_default();
        let title = item
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("未命名動畫")
            .trim()
            .to_string();
        let cover_url = item
            .get("cover")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let ep_raw = item
            .get("episode")
            .and_then(|v| v.as_str().map(|s| s.to_string()).or_else(|| v.as_u64().map(|n| n.to_string())))
            .unwrap_or_default();
        let episode = if ep_raw.is_empty() {
            String::new()
        } else if ep_raw.contains('集') {
            ep_raw
        } else {
            format!("第 {ep_raw} 集")
        };

        // Format "2026-12-29 00:41:15" -> date_label="12/29", time_label="00:41"
        let watch_time = item
            .get("watchTime")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let (date_label, time_label) = if let Some((d, t)) = watch_time.split_once(' ') {
            let short_d = d
                .split_once('-')
                .map(|(_, md)| md.replace('-', "/"))
                .unwrap_or_else(|| d.to_string());
            let short_t = t.get(..5).unwrap_or(t).to_string();
            (short_d, short_t)
        } else {
            (watch_time.to_string(), String::new())
        };

        cards.push(HomeAnimeCard {
            sn: video_sn,
            anime_sn,
            title,
            episode,
            date_label,
            time_label,
            cover_url,
            is_favorite: false,
            is_ref: false,
        });
    }

    Ok((cards, total_page))
}

async fn fetch_my_gather_sns(client: &reqwest::Client) -> HashSet<String> {
    let mut fav_sns = HashSet::new();
    // Fetch up to 3 pages of mygather.php so users with large collections get all recent favorites
    for page in 1..=3 {
        let url = if page == 1 {
            format!("{ANI_ORIGIN}/mygather.php")
        } else {
            format!("{ANI_ORIGIN}/mygather.php?page={page}")
        };
        let Ok(resp) = client
            .get(&url)
            .header(REFERER, ANI_REFERER)
            .send()
            .await
        else {
            break;
        };
        if !resp.status().is_success() {
            break;
        }
        let html = resp.text().await.unwrap_or_default();
        let before = fav_sns.len();
        parse_my_gather_sns(&html, &mut fav_sns);
        // Stop early if this page yielded no new entries or has no next page link
        if fav_sns.len() == before || !html.contains(&format!("page={}", page + 1)) {
            break;
        }
    }
    fav_sns
}

pub fn parse_my_gather_sns(html: &str, out: &mut HashSet<String>) {
    let ref_re = Regex::new(r#"animeRef\.php\?sn=(\d+)"#).unwrap();
    let data_re = Regex::new(r#"data-animesn=['"](\d+)['"]"#).unwrap();
    let toggle_re = Regex::new(r#"toggleGather\(\s*\d+\s*,\s*(\d+)"#).unwrap();

    // Limit to main gather list area if present so we don't pick up unrelated banner links
    let scope = html
        .find("theme-list-block")
        .or_else(|| html.find("mygather"))
        .map(|i| &html[i..])
        .unwrap_or(html);

    for cap in ref_re.captures_iter(scope) {
        out.insert(cap[1].to_string());
    }
    for cap in data_re.captures_iter(scope) {
        out.insert(cap[1].to_string());
    }
    for cap in toggle_re.captures_iter(scope) {
        out.insert(cap[1].to_string());
    }
}

pub async fn fetch_cover_rgba(url: &str, user_agent: &str) -> Result<(usize, usize, Vec<u8>)> {
    let client = reqwest::Client::builder()
        .user_agent(user_agent)
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let bytes = client
        .get(url)
        .header(REFERER, ANI_REFERER)
        .send()
        .await?
        .bytes()
        .await?;
    let img = image::load_from_memory(&bytes)?;
    let resized = img.thumbnail(512, 512);
    let rgba = resized.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok((w as usize, h as usize, rgba.into_raw()))
}

pub async fn search_anime(
    keyword: &str,
    cookie: &str,
    user_agent: &str,
) -> Result<Vec<HomeAnimeCard>> {
    let kw = keyword.trim();
    if kw.is_empty() {
        return Ok(Vec::new());
    }
    let client = build_http_client(cookie, user_agent)?;
    let mut url = Url::parse(&format!("{ANI_ORIGIN}/search.php"))?;
    url.query_pairs_mut().append_pair("keyword", kw);

    let resp = client
        .get(url.clone())
        .header(REFERER, ANI_REFERER)
        .send()
        .await
        .context("搜尋動畫瘋失敗")?;
    let status = resp.status();
    let html = resp.text().await.unwrap_or_default();

    if status.as_u16() == 403 || html.contains("Just a moment...") || html.contains("cf-turnstile") {
        return Err(anyhow!(
            "搜尋頁受 Cloudflare 驗證保護（HTTP {status}），請先點「Chrome 登入」同步 Cookie。"
        ));
    }

    let cards = parse_search_html(&html);
    eprintln!(
        "[ani-api] search.php ({url}) -> HTTP {status}, html={} bytes, results={}",
        html.len(),
        cards.len()
    );
    if cards.is_empty() {
        let has_tlm = html.contains("theme-list-main");
        let has_ref = html.contains("animeRef.php");
        let has_tlb = html.contains("theme-list-block");
        let snippet: String = html
            .find("theme-list-block")
            .map(|idx| html[idx..].chars().take(280).collect())
            .unwrap_or_else(|| html.chars().take(200).collect());
        eprintln!(
            "[ani-api] search.php debug: has_theme_list_main={has_tlm}, has_animeRef={has_ref}, has_theme_list_block={has_tlb}, snippet={snippet:?}"
        );
    }
    Ok(cards)
}

pub fn parse_search_html(html: &str) -> Vec<HomeAnimeCard> {
    let mut cards = Vec::new();
    let mut seen = HashSet::new();

    let href_re =
        Regex::new(r#"(?i)href\s*=\s*['"][^'"]*(animeRef|animeVideo)\.php\?[^'"]*sn=(\d+)"#)
            .unwrap();
    let cover_re = Regex::new(
        r#"(?i)(?:data-src|src)\s*=\s*['"](https?://[^'"]+\.(?:jpg|jpeg|png|webp)[^'"]*)['"]"#,
    )
    .unwrap();
    let title_re =
        Regex::new(r#"(?is)<p[^>]*class=['"][^'"]*theme-name[^'"]*['"][^>]*>(.*?)</p>"#).unwrap();
    let alt_re = Regex::new(r#"(?i)alt\s*=\s*['"]([^'"]+)['"]"#).unwrap();
    let time_re =
        Regex::new(r#"(?is)<p[^>]*class=['"][^'"]*theme-time[^'"]*['"][^>]*>(.*?)</p>"#).unwrap();
    let ep_re =
        Regex::new(r#"(?is)<span[^>]*class=['"][^'"]*theme-number[^'"]*['"][^>]*>(.*?)</span>"#)
            .unwrap();

    // Limit to search results section if present (avoid matching header/banner links)
    let search_scope = html
        .find("theme-list-block")
        .map(|i| &html[i..])
        .unwrap_or(html);

    // Split by each `<a` anchor tag — completely immune to attribute order, newlines, or quote style
    for raw_part in search_scope.split("<a").skip(1) {
        let block = raw_part.split("</a>").next().unwrap_or(raw_part);
        if !block.contains("theme-list-main") && !block.contains("theme-name") {
            continue;
        }
        let Some(href_cap) = href_re.captures(block) else {
            continue;
        };
        let is_ref = href_cap[1].eq_ignore_ascii_case("animeRef");
        let sn = href_cap[2].to_string();
        if !seen.insert((is_ref, sn.clone())) {
            continue;
        }

        let title = title_re
            .captures(block)
            .map(|c| strip_html_tags(&c[1]).trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                alt_re
                    .captures(block)
                    .map(|c| strip_html_tags(&c[1]).trim().to_string())
                    .filter(|s| !s.is_empty() && s != "anime_pic")
            })
            .unwrap_or_else(|| format!("sn={sn}"));

        let time_label = time_re
            .captures(block)
            .map(|c| {
                strip_html_tags(&c[1])
                    .trim()
                    .trim_start_matches("年份：")
                    .trim()
                    .to_string()
            })
            .unwrap_or_default();

        let episode = ep_re
            .captures(block)
            .map(|c| strip_html_tags(&c[1]).trim().to_string())
            .unwrap_or_default();

        let cover_url = cover_re
            .captures(block)
            .map(|c| c[1].trim().to_string())
            .unwrap_or_default();

        let is_favorite = block.contains("btn-favorite")
            && (block.contains("btn-is-active") || block.contains("is-active"))
            && !block.contains("btn-not-active");

        cards.push(HomeAnimeCard {
            anime_sn: if is_ref { sn.clone() } else { String::new() },
            sn,
            title,
            episode,
            date_label: String::new(),
            time_label,
            cover_url,
            is_favorite,
            is_ref,
        });
    }

    cards
}

pub fn parse_home_recent_html(html: &str) -> Vec<HomeAnimeCard> {
    let mut cards = Vec::new();
    let mut seen_sn = HashSet::new();

    let sn_re = Regex::new(r#"href=['"]animeVideo\.php\?sn=(\d+)['"]"#).unwrap();
    let anime_sn_re = Regex::new(r#"data-animesn=['"](\d+)['"]"#).unwrap();
    let cover_re = Regex::new(r#"data-src=['"]([^'"]+)['"]"#).unwrap();
    let title_re = Regex::new(r#"(?s)<p\s+class=['"]anime-name['"][^>]*>(.*?)</p>"#).unwrap();
    let ep_re = Regex::new(r#"(?s)<div\s+class=['"]anime-episode['"][^>]*>.*?<p[^>]*>(.*?)</p>"#).unwrap();
    let hours_re = Regex::new(r#"(?s)<span\s+class=['"]anime-hours['"][^>]*>(.*?)</span>"#).unwrap();
    let date_re = Regex::new(r#"(?s)<span\s+class=['"][^'"]*anime-date-info[^'"]*['"][^>]*>.*?(\d{1,2}/\d{1,2}\s*\([^)]+\))"#).unwrap();

    // Split by each `.newanime-date-area` block
    let marker = "class='newanime-date-area";
    let marker_dq = "class=\"newanime-date-area";
    let split_pat = if html.contains(marker) { marker } else { marker_dq };

    for chunk in html.split(split_pat).skip(1) {
        // Do NOT skip `newanime-content-hide`: ani.gamer.com.tw puts items 19..53 inside
        // collapsed `newanime-content-hide` blocks, and `seen_sn` already deduplicates them.
        let Some(sn_cap) = sn_re.captures(chunk) else {
            continue;
        };
        let sn = sn_cap[1].to_string();
        if !seen_sn.insert(sn.clone()) {
            continue;
        }

        let anime_sn = anime_sn_re
            .captures(chunk)
            .map(|c| c[1].to_string())
            .unwrap_or_default();

        let title = title_re
            .captures(chunk)
            .map(|c| strip_html_tags(&c[1]).trim().to_string())
            .unwrap_or_else(|| format!("sn={sn}"));

        let episode = ep_re
            .captures(chunk)
            .map(|c| strip_html_tags(&c[1]).trim().to_string())
            .unwrap_or_default();

        let time_label = hours_re
            .captures(chunk)
            .map(|c| strip_html_tags(&c[1]).trim().to_string())
            .unwrap_or_default();

        let date_label = date_re
            .captures(chunk)
            .map(|c| c[1].split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default();

        let cover_url = cover_re
            .captures(chunk)
            .map(|c| c[1].trim().to_string())
            .unwrap_or_default();

        // Check favorite button active state inside this card block (limit scan before next card)
        let fav_scope: &str = chunk.split("anime-detail-block").next().unwrap_or(chunk);
        let is_favorite = fav_scope.contains("btn-favorite")
            && (fav_scope.contains("btn-is-active") || fav_scope.contains("is-active"))
            && !fav_scope.contains("btn-not-active");

        cards.push(HomeAnimeCard {
            sn,
            anime_sn,
            title,
            episode,
            date_label,
            time_label,
            cover_url,
            is_favorite,
            is_ref: false,
        });
    }

    cards
}

pub async fn load_target(raw: &str, cookie: &str, user_agent: &str) -> Result<LoadedAnime> {
    match parse_target_input(raw)? {
        TargetInput::DirectStream { url, title } => {
            let mut qualities = Vec::new();
            if url.contains(".m3u8") && url.starts_with("http") {
                if let Ok(client) = build_http_client(cookie, user_agent) {
                    if let Ok(resp) = client.get(&url).send().await {
                        if let Ok(body) = resp.text().await {
                            qualities = parse_hls_variants(&body, &url);
                        }
                    }
                }
            }
            Ok(LoadedAnime {
                sn: None,
                title,
                cover_url: String::new(),
                episodes: Vec::new(),
                master_url: Some(url),
                qualities,
                danmu: Vec::new(),
                notice: None,
            })
        }
        TargetInput::AniSn(sn) => load_ani_gamer_sn(&sn, cookie, user_agent).await,
        TargetInput::AniRef(ref_sn) => {
            let client = build_http_client(cookie, user_agent)?;
            let ref_url = format!("{ANI_ORIGIN}/animeRef.php?sn={ref_sn}");
            let resp = client
                .get(&ref_url)
                .header(REFERER, ANI_REFERER)
                .send()
                .await
                .context("解析 animeRef 跳轉失敗")?;
            let final_url = resp.url().clone();
            let resolved_sn = final_url
                .query_pairs()
                .find(|(k, _)| k == "sn")
                .map(|(_, v)| v.to_string())
                .filter(|v| !v.is_empty() && v != &ref_sn);

            if let Some(ep_sn) = resolved_sn {
                load_ani_gamer_sn(&ep_sn, cookie, user_agent).await
            } else {
                // Fallback: extract first animeVideo.php?sn= from HTML
                let html = resp.text().await.unwrap_or_default();
                let re = Regex::new(r#"animeVideo\.php\?sn=(\d+)"#).unwrap();
                if let Some(cap) = re.captures(&html) {
                    load_ani_gamer_sn(&cap[1], cookie, user_agent).await
                } else {
                    Err(anyhow!("無法從 animeRef.php?sn={ref_sn} 取得集數 sn"))
                }
            }
        }
    }
}

async fn load_ani_gamer_sn(sn: &str, cookie: &str, user_agent: &str) -> Result<LoadedAnime> {
    let client = build_http_client(cookie, user_agent)?;

    // 1. Fetch page HTML (title & episode list) + Danmu concurrently
    let page_url = format!("{ANI_ORIGIN}/animeVideo.php?sn={sn}");
    let danmu_url = format!("{ANI_ORIGIN}/ajax/danmuGet.php");

    let page_fut = client.get(&page_url).send();
    let danmu_fut = client.post(&danmu_url).form(&[("sn", sn)]).send();

    let (page_res, danmu_res) = tokio::join!(page_fut, danmu_fut);

    let mut title = format!("動畫瘋 sn={sn}");
    let mut cover_url = String::new();
    let mut episodes = Vec::new();
    let mut notice: Option<String> = None;

    match page_res {
        Ok(resp) => {
            let status = resp.status();
            let html = resp.text().await.unwrap_or_default();
            if status.as_u16() == 403 || html.contains("Just a moment...") || html.contains("cf-turnstile") {
                notice = Some(
                    "收到 Cloudflare 驗證保護。請於右上角「設定 / Cookie」貼上瀏覽器登入後的 Cookie（含 cf_clearance、BAHAID、BAHARUNE）與相同 User-Agent，或直接輸入 .m3u8 串流網址播放。"
                        .to_string(),
                );
            } else {
                if let Some(t) = parse_title_from_html(&html) {
                    title = t;
                }
                if let Some(img) = parse_og_image_from_html(&html) {
                    cover_url = img;
                }
                episodes = parse_episodes_from_html(&html, sn);
            }
        }
        Err(e) => {
            notice = Some(format!("讀取動畫瘋頁面失敗：{e}"));
        }
    }

    let mut danmu = Vec::new();
    if let Ok(resp) = danmu_res {
        if resp.status().is_success() {
            if let Ok(text) = resp.text().await {
                danmu = parse_danmu_json(&text);
            }
        }
    }

    // If blocked by Cloudflare already, return early with clear notice
    if notice.is_some() {
        return Ok(LoadedAnime {
            sn: Some(sn.to_string()),
            title,
            cover_url,
            episodes,
            master_url: None,
            qualities: Vec::new(),
            danmu,
            notice,
        });
    }

    // 2. Official device ID -> token check -> checklock -> m3u8 resolution (no ad/VIP/CF bypass)
    let page_referer = HeaderValue::from_str(&page_url)
        .unwrap_or_else(|_| HeaderValue::from_static(ANI_REFERER));
    let xhr_accept = HeaderValue::from_static("application/json, text/javascript, */*; q=0.01");

    let dev_resp = client
        .get(format!("{ANI_ORIGIN}/ajax/getdeviceid.php"))
        .header(REFERER, page_referer.clone())
        .header(ACCEPT, xhr_accept.clone())
        .header("X-Requested-With", "XMLHttpRequest")
        .send()
        .await
        .context("取得 deviceid 失敗")?;

    if dev_resp.status().as_u16() == 403 {
        return Ok(LoadedAnime {
            sn: Some(sn.to_string()),
            title,
            cover_url,
            episodes,
            master_url: None,
            qualities: Vec::new(),
            danmu,
            notice: Some(
                "API 端點需要瀏覽器驗證 Cookie（cf_clearance）。請點右上角「Chrome 登入」刷新 Cookie 後重試。"
                    .to_string(),
            ),
        });
    }

    let dev_text = dev_resp.text().await.unwrap_or_default();
    let dev_json: DeviceIdResp = serde_json::from_str(&dev_text)
        .unwrap_or(DeviceIdResp { deviceid: None });
    let device_id = match dev_json.deviceid {
        Some(id) if !id.is_empty() => id,
        _ => {
            return Ok(LoadedAnime {
                sn: Some(sn.to_string()),
                title,
                cover_url,
                episodes,
                master_url: None,
                qualities: Vec::new(),
                danmu,
                notice: Some("無法取得動畫瘋 deviceid，請確認網路連線或重新用 Chrome 登入。".to_string()),
            });
        }
    };

    let hash = format!(
        "{:012x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
            & 0xffff_ffff_ffff
    );
    let token_url =
        format!("{ANI_ORIGIN}/ajax/token.php?adID=0&sn={sn}&device={device_id}&hash={hash}");
    let token_http = client
        .get(&token_url)
        .header(REFERER, page_referer.clone())
        .header(ACCEPT, xhr_accept.clone())
        .header("X-Requested-With", "XMLHttpRequest")
        .send()
        .await
        .context("取得播放 token 失敗")?;
    let token_status = token_http.status();
    let token_text = token_http.text().await.unwrap_or_default();
    eprintln!("[ani-api] token.php (HTTP {token_status}): {token_text}");
    let token_resp: TokenResp = serde_json::from_str(&token_text).with_context(|| {
        let preview: String = token_text.trim().chars().take(120).collect();
        format!("解析 token 回應失敗（HTTP {token_status}，內容：{preview:?}）")
    })?;

    if let Some(err) = token_resp.error {
        let msg = err
            .message
            .unwrap_or_else(|| format!("錯誤碼 {:?}", err.code));
        return Ok(LoadedAnime {
            sn: Some(sn.to_string()),
            title,
            cover_url,
            episodes,
            master_url: None,
            qualities: Vec::new(),
            danmu,
            notice: Some(format!("動畫瘋回傳無法播放：{msg}")),
        });
    }

    // For ani.gamer.com.tw: `time == 1` means an ad is NOT required (already cleared / VIP);
    // `time == 0` (or missing) when not VIP means an official ad must be watched first.
    if !token_resp.vip && token_resp.time.unwrap_or(0) != 1 {
        return Ok(LoadedAnime {
            sn: Some(sn.to_string()),
            title,
            cover_url,
            episodes,
            master_url: None,
            qualities: Vec::new(),
            danmu,
            notice: Some(format!(
                "目前為非 VIP / 尚未完成廣告驗證（token 回應：{token_text}）。本客戶端不繞過官方廣告；請登入巴哈 VIP 帳號，或直接輸入 .m3u8 串流網址播放。"
            )),
        });
    }

    // Official unlock + playback lock check before requesting m3u8
    let _ = client
        .get(format!("{ANI_ORIGIN}/ajax/unlock.php?sn={sn}&ttl=0"))
        .header(REFERER, page_referer.clone())
        .header(ACCEPT, xhr_accept.clone())
        .header("X-Requested-With", "XMLHttpRequest")
        .send()
        .await;
    let _ = client
        .get(format!("{ANI_ORIGIN}/ajax/checklock.php?device={device_id}&sn={sn}"))
        .header(REFERER, page_referer.clone())
        .header(ACCEPT, xhr_accept.clone())
        .header("X-Requested-With", "XMLHttpRequest")
        .send()
        .await;
    let _ = client
        .get(format!("{ANI_ORIGIN}/ajax/videoStart.php?sn={sn}"))
        .header(REFERER, page_referer.clone())
        .header(ACCEPT, xhr_accept.clone())
        .header("X-Requested-With", "XMLHttpRequest")
        .send()
        .await;

    let video_src_url = format!(
        "{API_ORIGIN}/anime/v1/video_src.php?videoSn={sn}&deviceid={device_id}&deviceTypeUseCases=1"
    );
    let m3u8_http = client
        .get(&video_src_url)
        .header(ORIGIN, HeaderValue::from_static(ANI_ORIGIN))
        .header(REFERER, page_referer.clone())
        .header(ACCEPT, xhr_accept.clone())
        .send()
        .await
        .context("取得 video_src 串流位址失敗")?;
    let m3u8_status = m3u8_http.status();
    let m3u8_text = m3u8_http.text().await.unwrap_or_default();
    eprintln!("[ani-api] video_src.php (HTTP {m3u8_status}): {m3u8_text}");

    if m3u8_text.trim().is_empty() {
        return Ok(LoadedAnime {
            sn: Some(sn.to_string()),
            title,
            cover_url,
            episodes,
            master_url: None,
            qualities: Vec::new(),
            danmu,
            notice: Some(format!(
                "動畫瘋 video_src API 回傳空內容（HTTP {m3u8_status}；token={token_text}）。請確認帳號為 VIP 或重新點「Chrome 登入」同步最新 Cookie。"
            )),
        });
    }

    let m3u8_val: serde_json::Value = serde_json::from_str(&m3u8_text).with_context(|| {
        let preview: String = m3u8_text.trim().chars().take(160).collect();
        format!("解析 video_src 回應失敗（HTTP {m3u8_status}，內容：{preview:?}）")
    })?;

    if let Some(err_obj) = m3u8_val.get("error") {
        if !err_obj.is_null() {
            let code = err_obj.get("code").and_then(|v| v.as_i64());
            let msg = err_obj
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("未知錯誤");
            return Ok(LoadedAnime {
                sn: Some(sn.to_string()),
                title,
                cover_url,
                episodes,
                master_url: None,
                qualities: Vec::new(),
                danmu,
                notice: Some(format!("動畫瘋回傳無法播放（code={code:?}）：{msg}")),
            });
        }
    }

    let extracted_src = extract_playlist_url(&m3u8_val);

    let src = match extracted_src {
        Some(s) if !s.is_empty() => {
            if s.starts_with("//") {
                format!("https:{s}")
            } else {
                s
            }
        }
        _ => {
            return Ok(LoadedAnime {
                sn: Some(sn.to_string()),
                title,
                cover_url,
                episodes,
                master_url: None,
                qualities: Vec::new(),
                danmu,
                notice: Some(format!(
                    "動畫瘋尚未核發 m3u8 串流位址（回應：{m3u8_text}）。"
                )),
            });
        }
    };

    // Fetch master m3u8 to discover quality variants (1080p, 720p, 540p, 360p)
    let mut qualities = Vec::new();
    if let Ok(resp) = client.get(&src).send().await {
        if let Ok(body) = resp.text().await {
            qualities = parse_hls_variants(&body, &src);
        }
    }

    Ok(LoadedAnime {
        sn: Some(sn.to_string()),
        title,
        cover_url,
        episodes,
        master_url: Some(src),
        qualities,
        danmu,
        notice: None,
    })
}

pub fn extract_playlist_url(val: &serde_json::Value) -> Option<String> {
    // 2026 api.gamer.com.tw/anime/v1/video_src.php format:
    // { "data": { "srcUseCases": [{ "deviceType": 1, "src": { "playlist": "https://...m3u8" } }] } }
    if let Some(cases) = val
        .get("data")
        .and_then(|d| d.get("srcUseCases"))
        .and_then(|c| c.as_array())
    {
        for case in cases {
            if let Some(playlist) = case
                .get("src")
                .and_then(|s| s.get("playlist"))
                .and_then(|p| p.as_str())
            {
                let trimmed = playlist.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
            if let Some(src_str) = case.get("src").and_then(|s| s.as_str()) {
                let trimmed = src_str.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }

    // Fallback formats: data.src.playlist, data.src, or top-level src
    val.get("data")
        .and_then(|d| d.get("src"))
        .and_then(|s| s.get("playlist").and_then(|p| p.as_str()).or_else(|| s.as_str()))
        .or_else(|| val.get("src").and_then(|s| s.as_str()))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn parse_title_from_html(html: &str) -> Option<String> {
    let h1_re = Regex::new(r#"(?s)<div[^>]*class="[^"]*anime_name[^"]*"[^>]*>.*?<h1[^>]*>(.*?)</h1>"#).ok()?;
    if let Some(cap) = h1_re.captures(html) {
        let cleaned = strip_html_tags(&cap[1]).trim().to_string();
        if !cleaned.is_empty() {
            return Some(cleaned);
        }
    }
    let title_re = Regex::new(r"(?s)<title>(.*?)</title>").ok()?;
    if let Some(cap) = title_re.captures(html) {
        let raw = strip_html_tags(&cap[1]);
        let cleaned = raw
            .split(" - 巴哈姆特動畫瘋")
            .next()
            .unwrap_or(&raw)
            .trim()
            .to_string();
        if !cleaned.is_empty() {
            return Some(cleaned);
        }
    }
    None
}

pub fn parse_episodes_from_html(html: &str, current_sn: &str) -> Vec<Episode> {
    let mut episodes = Vec::new();
    let mut seen = HashSet::new();

    // Focus on <section class="season"> if present, otherwise scan whole document
    let section_re = Regex::new(r#"(?s)<section[^>]*class="[^"]*season[^"]*"[^>]*>(.*?)</section>"#).unwrap();
    let scope = section_re
        .captures(html)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str())
        .unwrap_or(html);

    let link_re = Regex::new(r#"(?s)<a[^>]*href="[^"]*sn=(\d+)[^"]*"[^>]*>(.*?)</a>"#).unwrap();
    for cap in link_re.captures_iter(scope) {
        let sn = cap[1].to_string();
        if !seen.insert(sn.clone()) {
            continue;
        }
        let label = strip_html_tags(&cap[2]).trim().to_string();
        if label.is_empty() || label.len() > 24 {
            continue;
        }
        episodes.push(Episode {
            active: sn == current_sn,
            sn,
            label,
        });
    }
    episodes
}

fn parse_og_image_from_html(html: &str) -> Option<String> {
    let og_re = Regex::new(
        r#"(?i)<meta[^>]+property=["']og:image["'][^>]+content=["']([^"']+)["']|<meta[^>]+content=["']([^"']+)["'][^>]+property=["']og:image["']"#,
    )
    .ok()?;
    if let Some(cap) = og_re.captures(html) {
        let raw = cap.get(1).or_else(|| cap.get(2))?.as_str().trim();
        if !raw.is_empty() {
            if raw.starts_with("//") {
                return Some(format!("https:{raw}"));
            }
            return Some(raw.to_string());
        }
    }
    None
}

pub fn parse_danmu_json(json_str: &str) -> Vec<DanmuItem> {
    let raw_list: Vec<RawDanmu> = match serde_json::from_str(json_str) {
        Ok(list) => list,
        Err(_) => return Vec::new(),
    };

    let mut items: Vec<DanmuItem> = raw_list
        .into_iter()
        .filter(|d| !d.text.trim().is_empty())
        .map(|d| DanmuItem {
            text: d.text,
            color: parse_hex_color(&d.color),
            size: d.size,
            position: d.position,
            // ani.gamer.com.tw danmu time is in deciseconds (1/10 sec)
            time_sec: d.time / 10.0,
        })
        .collect();

    items.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
    items
}

pub fn parse_hls_variants(master_m3u8: &str, base_url: &str) -> Vec<QualityVariant> {
    let base = Url::parse(base_url).ok();
    let res_re = Regex::new(r"RESOLUTION=(\d+)x(\d+)").unwrap();
    let bw_re = Regex::new(r"BANDWIDTH=(\d+)").unwrap();

    let mut variants = Vec::new();
    let mut lines = master_m3u8.lines().peekable();

    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if !trimmed.starts_with("#EXT-X-STREAM-INF:") {
            continue;
        }
        let height = res_re
            .captures(trimmed)
            .and_then(|c| c[2].parse::<u32>().ok())
            .unwrap_or(0);
        let bandwidth = bw_re
            .captures(trimmed)
            .and_then(|c| c[1].parse::<u64>().ok())
            .unwrap_or(0);

        // Next non-comment, non-empty line is the variant URI
        while let Some(next_line) = lines.next() {
            let uri = next_line.trim();
            if uri.is_empty() || uri.starts_with('#') {
                continue;
            }
            let resolved = if uri.starts_with("http://") || uri.starts_with("https://") {
                uri.to_string()
            } else if let Some(ref b) = base {
                b.join(uri)
                    .map(|u| u.to_string())
                    .unwrap_or_else(|_| uri.to_string())
            } else {
                uri.to_string()
            };

            let label = if height > 0 {
                format!("{height}p")
            } else {
                format!("{} kbps", bandwidth / 1000)
            };

            variants.push(QualityVariant {
                label,
                height,
                bandwidth,
                url: resolved,
            });
            break;
        }
    }

    // Sort highest quality first, deduplicate by label
    variants.sort_by(|a, b| b.height.cmp(&a.height).then_with(|| b.bandwidth.cmp(&a.bandwidth)));
    let mut seen = HashSet::new();
    variants.retain(|v| seen.insert(v.label.clone()));
    variants
}

fn parse_hex_color(hex: &str) -> [u8; 3] {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&clean[0..2], 16),
            u8::from_str_radix(&clean[2..4], 16),
            u8::from_str_radix(&clean[4..6], 16),
        ) {
            return [r, g, b];
        }
    }
    [255, 255, 255]
}

fn strip_html_tags(input: &str) -> String {
    let re = Regex::new(r"<[^>]+>").unwrap();
    re.replace_all(input, "")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_target_input() {
        match parse_target_input("53391").unwrap() {
            TargetInput::AniSn(sn) => assert_eq!(sn, "53391"),
            _ => panic!("expected AniSn"),
        }
        match parse_target_input("https://ani.gamer.com.tw/animeVideo.php?sn=53391").unwrap() {
            TargetInput::AniSn(sn) => assert_eq!(sn, "53391"),
            _ => panic!("expected AniSn"),
        }
        match parse_target_input("https://cdn.example.com/live/master.m3u8").unwrap() {
            TargetInput::DirectStream { url, .. } => {
                assert_eq!(url, "https://cdn.example.com/live/master.m3u8")
            }
            _ => panic!("expected DirectStream"),
        }
    }

    #[test]
    fn test_parse_hls_variants() {
        let m3u8 = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=1500000,RESOLUTION=1280x720
720p/playlist.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=3500000,RESOLUTION=1920x1080
1080p/playlist.m3u8
";
        let vars = parse_hls_variants(m3u8, "https://cdn.example.com/video/master.m3u8");
        assert_eq!(vars.len(), 2);
        assert_eq!(vars[0].label, "1080p");
        assert_eq!(vars[0].url, "https://cdn.example.com/video/1080p/playlist.m3u8");
        assert_eq!(vars[1].label, "720p");
    }

    #[test]
    fn test_parse_danmu_json() {
        let json = r##"[{"text":"神作","color":"#FF6600","size":1,"position":0,"time":125}]"##;
        let items = parse_danmu_json(json);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "神作");
        assert_eq!(items[0].color, [255, 102, 0]);
        assert!((items[0].time_sec - 12.5).abs() < 1e-6);
    }

    #[test]
    fn test_extract_playlist_url_from_video_src() {
        let raw = r#"{"data":{"deviceid":"dev1","srcUseCases":[{"deviceType":1,"src":{"playlist":"https://bahamut.akamaized.net/abc/playlist_advance.m3u8?hdnts=1"}}]}}"#;
        let val: serde_json::Value = serde_json::from_str(raw).unwrap();
        assert_eq!(
            extract_playlist_url(&val).as_deref(),
            Some("https://bahamut.akamaized.net/abc/playlist_advance.m3u8?hdnts=1")
        );
    }

    #[test]
    fn test_parse_home_recent_html() {
        let sample = r#"
<div class='newanime-date-area new-count-1 fadeIn' data-animesn='114209' data-date-code='1'>
<a class='anime-card-block' href='animeVideo.php?sn=53391'>
<span class='anime-hours'>01:00</span>
<img class='lazyload' data-src='https://p2.bahamut.com.tw/B/2KU/31/test.JPG'>
<div class='btn-card-block btn-favorite btn-is-active '></div>
<div class='anime-detail-block'>
<div class='anime-episode'><p>第12集</p></div>
<p class='anime-name'>學生會也有洞！</p>
</div>
<span class='anime-date-info anime-date-info-block-arrow'>
<svg><title>svg_is_active</title></svg>
12/27 (日)
</span>
<div class='newanime-date-area new-count-2 fadeIn' data-animesn='114206'>
<a class='anime-card-block' href='animeVideo.php?sn=53388'>
<span class='anime-hours'>23:30</span>
<img class='lazyload' data-src='https://p2.bahamut.com.tw/B/2KU/13/test2.JPG'>
<div class='btn-card-block btn-favorite btn-not-active '></div>
<div class='anime-detail-block'>
<div class='anime-episode'><p>第5集</p></div>
<p class='anime-name'>黑色五葉草</p>
</div>
"#;
        let cards = parse_home_recent_html(sample);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].sn, "53391");
        assert_eq!(cards[0].title, "學生會也有洞！");
        assert_eq!(cards[0].episode, "第12集");
        assert_eq!(cards[0].date_label, "12/27 (日)");
        assert_eq!(cards[0].time_label, "01:00");
        assert!(cards[0].is_favorite);
        assert_eq!(cards[1].sn, "53388");
        assert!(!cards[1].is_favorite);
    }

    #[test]
    fn test_parse_search_html() {
        let sample = r#"
<a href='animeRef.php?sn=113946' class='theme-list-main' >
<img class='theme-img lazyload' data-src='https://p2.bahamut.com.tw/B/ACG/c/47/0000141647.JPG' alt='葬送的芙莉蓮 第二季'>
<div class='btn-card-block btn-favorite btn-is-active '></div>
<p class='theme-name'>葬送的芙莉蓮 第二季</p>
<p class='theme-time'>年份：2026/01</p>
<span class='theme-number'>共10集</span>
</a>
"#;
        let cards = parse_search_html(sample);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].sn, "113946");
        assert!(cards[0].is_ref);
        assert_eq!(cards[0].title, "葬送的芙莉蓮 第二季");
        assert_eq!(cards[0].time_label, "2026/01");
        assert_eq!(cards[0].episode, "共10集");
        assert!(cards[0].is_favorite);
    }

    #[test]
    fn test_parse_my_gather_sns() {
        let html = r#"
<div class="theme-list-block">
<a href='animeRef.php?sn=114206' class='theme-list-main'></a>
<div onclick='animefun.toggleGather(146146, 114209, $(this), "btn-is-active");'></div>
</div>
"#;
        let mut sns = HashSet::new();
        parse_my_gather_sns(html, &mut sns);
        assert!(sns.contains("114206"));
        assert!(sns.contains("114209"));
    }

    #[test]
    fn test_parse_history_api_json() {
        let sample = r#"{
            "data": {
                "totalPage": 3,
                "history": [
                    {
                        "animeSn": 114195,
                        "videoSn": 51689,
                        "title": "轉生就是劍 第二季",
                        "cover": "https://p2.bahamut.com.tw/B/ACG/c/31/0000129331.JPG",
                        "episode": "1",
                        "watchTime": "2026-12-29 00:41:15"
                    }
                ]
            }
        }"#;
        let (cards, total_page) = parse_history_api_json(sample).unwrap();
        assert_eq!(total_page, 3);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].sn, "51689");
        assert_eq!(cards[0].anime_sn, "114195");
        assert_eq!(cards[0].title, "轉生就是劍 第二季");
        assert_eq!(cards[0].episode, "第 1 集");
        assert_eq!(cards[0].date_label, "12/29");
        assert_eq!(cards[0].time_label, "00:41");
    }
}
