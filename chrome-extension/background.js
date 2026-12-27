// Watches tabs opened by ani-gamer-client with #ani_client_port=...&ani_client_token=...
// and automatically syncs .gamer.com.tw cookies (including HttpOnly) back to localhost.

const pendingSessions = new Map(); // tabId -> { port, token, sn, redirectedToLogin }

function parseCallbackHash(urlStr) {
  try {
    const u = new URL(urlStr);
    if (!u.hash || !u.hash.includes("ani_client_port=")) return null;
    const params = new URLSearchParams(u.hash.slice(1));
    const port = params.get("ani_client_port");
    const token = params.get("ani_client_token");
    const sn = u.searchParams.get("sn") || "53391";
    if (!port || !token) return null;
    return { port, token, sn };
  } catch {
    return null;
  }
}

async function getGamerCookies() {
  const cookies = await chrome.cookies.getAll({ domain: "gamer.com.tw" });
  return cookies.map((c) => ({
    name: c.name,
    value: c.value,
    domain: c.domain,
  }));
}

function hasLoginCookies(cookies) {
  const hasId = cookies.some((c) => c.name === "BAHAID" && c.value);
  const hasRune = cookies.some((c) => c.name === "BAHARUNE" && c.value);
  return hasId && hasRune;
}

async function sendCookiesToPlayer(port, token, cookies) {
  const resp = await fetch(`http://127.0.0.1:${port}/callback`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      token,
      cookies,
      userAgent: navigator.userAgent,
    }),
  });
  return resp.ok;
}

async function tryCompleteSession(tabId, tab) {
  const session = pendingSessions.get(tabId);
  if (!session) return;

  const url = tab.url || "";
  const title = tab.title || "";

  // Wait if Cloudflare interstitial is currently verifying
  if (title.includes("Just a moment")) {
    return;
  }

  const cookies = await getGamerCookies();
  const loggedIn = hasLoginCookies(cookies);

  if (!loggedIn) {
    // Not logged in yet -> redirect once to Bahamut login page in user's personal Chrome
    if (!session.redirectedToLogin && !url.includes("user.gamer.com.tw/login.php")) {
      session.redirectedToLogin = true;
      await chrome.tabs.update(tabId, { url: "https://user.gamer.com.tw/login.php" });
    }
    return;
  }

  // Logged in! Make sure we've visited ani.gamer.com.tw so ani-scoped cookies settle
  if (!url.includes("ani.gamer.com.tw")) {
    await chrome.tabs.update(tabId, {
      url: `https://ani.gamer.com.tw/animeVideo.php?sn=${session.sn}`,
    });
    return;
  }

  // On ani.gamer.com.tw and logged in -> send cookies back to Rust player and close tab
  try {
    const ok = await sendCookiesToPlayer(session.port, session.token, cookies);
    if (ok) {
      pendingSessions.delete(tabId);
      chrome.action.setBadgeText({ text: "OK" });
      chrome.action.setBadgeBackgroundColor({ color: "#10b981" });
      setTimeout(() => chrome.action.setBadgeText({ text: "" }), 3000);
      await chrome.tabs.remove(tabId).catch(() => {});
    }
  } catch (err) {
    console.error("Failed to send cookies to Rust player:", err);
  }
}

chrome.tabs.onUpdated.addListener((tabId, changeInfo, tab) => {
  const url = changeInfo.url || tab.url || "";
  const parsed = parseCallbackHash(url);
  if (parsed && !pendingSessions.has(tabId)) {
    pendingSessions.set(tabId, {
      ...parsed,
      redirectedToLogin: false,
    });
  }

  if (changeInfo.status === "complete" && pendingSessions.has(tabId)) {
    setTimeout(() => {
      chrome.tabs.get(tabId, (freshTab) => {
        if (!chrome.runtime.lastError && freshTab) {
          tryCompleteSession(tabId, freshTab);
        }
      });
    }, 600);
  }
});

chrome.tabs.onRemoved.addListener((tabId) => {
  pendingSessions.delete(tabId);
});

// Support manual sync trigger from popup.js
chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg?.type === "MANUAL_SYNC") {
    (async () => {
      try {
        const cookies = await getGamerCookies();
        if (!hasLoginCookies(cookies)) {
          sendResponse({ ok: false, error: "尚未登入巴哈姆特帳號，請先在 Chrome 完成登入。" });
          return;
        }
        // Try any active pending session port first, else default port 19876
        const active = pendingSessions.values().next().value;
        const port = msg.port || active?.port || "19876";
        const token = active?.token || "";
        const ok = await sendCookiesToPlayer(port, token, cookies);
        if (ok) {
          sendResponse({ ok: true });
        } else {
          sendResponse({ ok: false, error: "播放器未處於等待登入狀態（請先在播放器點「Chrome 登入」）。" });
        }
      } catch (e) {
        sendResponse({ ok: false, error: `連線失敗：${e.message}` });
      }
    })();
    return true;
  }
});
