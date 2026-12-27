"""JavaScript bridge and theater-mode CSS for ani.gamer.com.tw."""

BRIDGE_HANDLER_NAME = "aniClient"

THEATER_CSS = """
html.ani-client-theater,
html.ani-client-theater body {
    background: #0b0d12 !important;
    overflow-x: hidden !important;
}

html.ani-client-theater .top_sky,
html.ani-client-theater .BH-menu,
html.ani-client-theater .TOP-bh,
html.ani-client-theater .sub_top,
html.ani-client-theater .anime-ad,
html.ani-client-theater .footer,
html.ani-client-theater #BH-footer,
html.ani-client-theater .anime-option,
html.ani-client-theater .anime_info_detail,
html.ani-client-theater .anime-detail-info-block,
html.ani-client-theater .danmu-info-block,
html.ani-client-theater .comment-block,
html.ani-client-theater .anime-list-block,
html.ani-client-theater .related-anime {
    display: none !important;
}

html.ani-client-theater .mainmenu,
html.ani-client-theater .container-player,
html.ani-client-theater .video {
    max-width: 100vw !important;
    width: 100vw !important;
    margin: 0 !important;
    padding: 0 !important;
}

html.ani-client-theater .videoframe,
html.ani-client-theater #video-container,
html.ani-client-theater .video-js {
    width: 100vw !important;
    max-width: 100vw !important;
    height: calc(100vh - 2px) !important;
    max-height: calc(100vh - 2px) !important;
    margin: 0 auto !important;
}
"""

BRIDGE_JS = r"""
(function () {
    if (window.__aniClientInstalled) return;
    window.__aniClientInstalled = true;

    const HANDLER = "aniClient";
    let lastPayloadJson = "";

    function postToNative(payload) {
        try {
            if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers[HANDLER]) {
                window.webkit.messageHandlers[HANDLER].postMessage(JSON.stringify(payload));
            }
        } catch (err) {
            // Ignore bridge errors on non-target frames
        }
    }

    function getCurrentSn() {
        try {
            const url = new URL(window.location.href);
            return url.searchParams.get("sn") || "";
        } catch (e) {
            return "";
        }
    }

    function collectEpisodes() {
        const currentSn = getCurrentSn();
        const seen = new Set();
        const episodes = [];

        const selectors = [
            ".season a[href*='sn=']",
            ".anime_list a[href*='sn=']",
            "section.season a[href*='sn=']"
        ];

        let links = [];
        for (const sel of selectors) {
            const found = document.querySelectorAll(sel);
            if (found && found.length > 0) {
                links = Array.from(found);
                break;
            }
        }

        for (const a of links) {
            const href = a.getAttribute("href") || "";
            const m = href.match(/sn=(\d+)/);
            if (!m) continue;
            const sn = m[1];
            if (seen.has(sn)) continue;
            seen.add(sn);

            const label = (a.textContent || "").trim().replace(/\s+/g, " ") || sn;
            const li = a.closest("li");
            const active =
                sn === currentSn ||
                a.classList.contains("playing") ||
                (li && (li.classList.contains("playing") || li.id === "playing"));

            episodes.push({
                sn: sn,
                label: label,
                active: Boolean(active),
                url: new URL(href, window.location.origin + "/animeVideo.php").toString()
            });
        }

        return episodes;
    }

    function findQualityMenuItems() {
        const candidates = [
            ".vjs-resolution-button .vjs-menu-item",
            ".vjs-quality-selector .vjs-menu-item",
            ".vjs-menu-button-popup .vjs-menu-item"
        ];
        const qualityRegex = /(1080p|720p|540p|480p|360p|240p|自動|Auto)/i;
        for (const sel of candidates) {
            const items = Array.from(document.querySelectorAll(sel)).filter((el) => {
                const txt = (el.textContent || "").trim();
                return qualityRegex.test(txt);
            });
            if (items.length > 0) return items;
        }
        return [];
    }

    function collectQualities() {
        const items = findQualityMenuItems();
        const seen = new Set();
        const qualities = [];
        for (const el of items) {
            const raw = (el.textContent || "").trim().replace(/\s+/g, " ");
            const label = raw.replace(/, selected$/i, "").trim();
            if (!label || seen.has(label)) continue;
            seen.add(label);
            const selected =
                el.classList.contains("vjs-selected") ||
                el.getAttribute("aria-checked") === "true";
            qualities.push({ label, selected });
        }
        return qualities;
    }

    function findDanmuToggle() {
        const selectors = [
            ".vjs-danmu-control",
            ".danmu-switch",
            "#danmu-switch",
            "input[name='danmu']",
            ".bullet-switch",
            "[data-danmu-toggle]",
            "button[title*='彈幕']",
            "[aria-label*='彈幕']"
        ];
        for (const sel of selectors) {
            const el = document.querySelector(sel);
            if (el) return el;
        }
        return null;
    }

    function getDanmuEnabled() {
        const toggle = findDanmuToggle();
        if (toggle) {
            if (toggle.tagName === "INPUT" && toggle.type === "checkbox") {
                return Boolean(toggle.checked);
            }
            if (toggle.classList.contains("vjs-danmu-off") || toggle.classList.contains("off")) {
                return false;
            }
            const ariaPressed = toggle.getAttribute("aria-pressed");
            if (ariaPressed !== null) return ariaPressed === "true";
        }
        const canvas = document.querySelector(".danmu, .bullet-screen, canvas.danmu-canvas, #danmu");
        if (canvas) {
            return window.getComputedStyle(canvas).display !== "none" &&
                   window.getComputedStyle(canvas).visibility !== "hidden";
        }
        return !document.documentElement.classList.contains("ani-client-hide-danmu");
    }

    function getPageTitle() {
        const h1 = document.querySelector(".anime_name h1, h1.anime-title");
        if (h1 && h1.textContent.trim()) {
            return h1.textContent.trim();
        }
        return (document.title || "").replace(/\s*-\s*巴哈姆特動畫瘋.*$/, "").trim();
    }

    function syncState(force) {
        if (!window.location.hostname.includes("gamer.com.tw")) return;
        const payload = {
            type: "state",
            url: window.location.href,
            sn: getCurrentSn(),
            title: getPageTitle(),
            episodes: collectEpisodes(),
            qualities: collectQualities(),
            danmuEnabled: getDanmuEnabled(),
            theater: document.documentElement.classList.contains("ani-client-theater")
        };
        const json = JSON.stringify(payload);
        if (force || json !== lastPayloadJson) {
            lastPayloadJson = json;
            postToNative(payload);
        }
    }

    window.__aniClient = {
        sync: function () {
            syncState(true);
        },
        selectQuality: function (targetLabel) {
            const items = findQualityMenuItems();
            for (const el of items) {
                const raw = (el.textContent || "").trim().replace(/\s+/g, " ");
                const label = raw.replace(/, selected$/i, "").trim();
                if (label === targetLabel) {
                    el.click();
                    setTimeout(() => syncState(true), 300);
                    return true;
                }
            }
            return false;
        },
        toggleDanmu: function () {
            const toggle = findDanmuToggle();
            if (toggle) {
                toggle.click();
                setTimeout(() => syncState(true), 200);
                return true;
            }
            // Visual fallback if native toggle button is not yet rendered
            document.documentElement.classList.toggle("ani-client-hide-danmu");
            const hidden = document.documentElement.classList.contains("ani-client-hide-danmu");
            document.querySelectorAll(".danmu, .bullet-screen, canvas.danmu-canvas, #danmu").forEach((el) => {
                el.style.visibility = hidden ? "hidden" : "";
            });
            syncState(true);
            return true;
        },
        setTheater: function (enabled) {
            document.documentElement.classList.toggle("ani-client-theater", Boolean(enabled));
            syncState(true);
        }
    };

    const observer = new MutationObserver(() => {
        syncState(false);
    });

    function start() {
        syncState(true);
        if (document.body) {
            observer.observe(document.body, { childList: true, subtree: true });
        }
        setInterval(() => syncState(false), 2000);
    }

    if (document.readyState === "loading") {
        document.addEventListener("DOMContentLoaded", start);
    } else {
        start();
    }
})();
"""
