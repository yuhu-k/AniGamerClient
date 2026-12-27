"""GTK4 + Libadwaita + WebKit6 desktop client for Bahamut Ani-Gamer."""

from __future__ import annotations

import json
import os
from pathlib import Path
from typing import Any, Dict, List, Optional

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
gi.require_version("WebKit", "6.0")
gi.require_version("Soup", "3.0")

from gi.repository import Adw, Gdk, Gio, GLib, Gtk, Soup, WebKit

from . import DEFAULT_URL, LOGIN_URL, __version__
from .bridge import BRIDGE_HANDLER_NAME, BRIDGE_JS, THEATER_CSS
from .url_utils import extract_sn, normalize_target_url, parse_cookie_input

APP_ID = "tw.com.gamer.ani.Client"


def get_storage_dirs() -> tuple[Path, Path]:
    """Return persistent data and cache directories for session & cookies."""
    xdg_data = Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local" / "share"))
    xdg_cache = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache"))
    data_dir = xdg_data / "ani-gamer-client"
    cache_dir = xdg_cache / "ani-gamer-client"
    data_dir.mkdir(parents=True, exist_ok=True)
    cache_dir.mkdir(parents=True, exist_ok=True)
    return data_dir, cache_dir


class CookieImportDialog(Gtk.Window):
    """Dialog for importing Bahamut session cookies from a browser."""

    def __init__(self, parent: Gtk.Window, on_import) -> None:
        super().__init__(
            title="匯入巴哈姆特 Cookie",
            transient_for=parent,
            modal=True,
            default_width=560,
            default_height=380,
        )
        self._on_import = on_import

        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        root.set_margin_top(16)
        root.set_margin_bottom(16)
        root.set_margin_start(16)
        root.set_margin_end(16)
        self.set_child(root)

        hint = Gtk.Label(
            label=(
                "請貼上從瀏覽器複製的 Cookie 字串（例如 BAHAID=...; BAHARUNE=...）\n"
                "或 Cookie-Editor 匯出的 JSON 格式，匯入後將套用至 .gamer.com.tw。"
            ),
            xalign=0.0,
            wrap=True,
        )
        hint.add_css_class("dim-label")
        root.append(hint)

        scrolled = Gtk.ScrolledWindow()
        scrolled.set_vexpand(True)
        scrolled.set_has_frame(True)
        self._text_view = Gtk.TextView()
        self._text_view.set_wrap_mode(Gtk.WrapMode.CHAR)
        self._text_view.set_monospace(True)
        self._text_view.set_top_margin(8)
        self._text_view.set_bottom_margin(8)
        self._text_view.set_left_margin(8)
        self._text_view.set_right_margin(8)
        scrolled.set_child(self._text_view)
        root.append(scrolled)

        btn_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        btn_box.set_halign(Gtk.Align.END)

        cancel_btn = Gtk.Button(label="取消")
        cancel_btn.connect("clicked", lambda *_: self.close())
        btn_box.append(cancel_btn)

        import_btn = Gtk.Button(label="匯入並套用")
        import_btn.add_css_class("suggested-action")
        import_btn.connect("clicked", self._handle_import)
        btn_box.append(import_btn)

        root.append(btn_box)

    def _handle_import(self, *_args) -> None:
        buf = self._text_view.get_buffer()
        start, end = buf.get_bounds()
        raw_text = buf.get_text(start, end, True)
        self._on_import(raw_text)
        self.close()


class AniGamerWindow(Adw.ApplicationWindow):
    """Main desktop window with native toolbar and embedded WebKit6 player."""

    def __init__(self, app: Adw.Application, initial_url: str) -> None:
        super().__init__(application=app, title="巴哈姆特動畫瘋 Client")
        self.set_default_size(1280, 800)

        self._initial_url = initial_url
        self._last_video_url = initial_url
        self._episodes: List[Dict[str, Any]] = []
        self._qualities: List[Dict[str, Any]] = []
        self._is_fullscreen = False
        self._theater_mode = False
        self._danmu_enabled = True
        self._updating_danmu_btn = False
        self._baha_user: Optional[str] = None

        self._setup_webkit()
        self._build_ui()
        self._setup_shortcuts()
        self._refresh_auth_status()
        self.load_url(initial_url)

    def _setup_webkit(self) -> None:
        data_dir, cache_dir = get_storage_dirs()
        self._network_session = WebKit.NetworkSession.new(str(data_dir), str(cache_dir))
        self._cookie_manager = self._network_session.get_cookie_manager()
        self._cookie_manager.set_persistent_storage(
            str(data_dir / "cookies.sqlite"),
            WebKit.CookiePersistentStorage.SQLITE,
        )
        self._cookie_manager.connect("changed", lambda *_: self._refresh_auth_status())

        self._ucm = WebKit.UserContentManager()
        self._ucm.add_style_sheet(
            WebKit.UserStyleSheet(
                THEATER_CSS,
                WebKit.UserContentInjectedFrames.TOP_FRAME,
                WebKit.UserStyleLevel.USER,
                None,
                None,
            )
        )
        self._ucm.add_script(
            WebKit.UserScript(
                BRIDGE_JS,
                WebKit.UserContentInjectedFrames.TOP_FRAME,
                WebKit.UserScriptInjectionTime.END,
                None,
                None,
            )
        )
        self._ucm.register_script_message_handler(BRIDGE_HANDLER_NAME, None)
        self._ucm.connect(
            f"script-message-received::{BRIDGE_HANDLER_NAME}",
            self._on_bridge_message,
        )

        settings = WebKit.Settings()
        settings.set_enable_javascript(True)
        settings.set_enable_mediasource(True)
        settings.set_enable_media_stream(True)
        settings.set_enable_encrypted_media(True)
        settings.set_enable_fullscreen(True)
        settings.set_enable_developer_extras(True)
        settings.set_media_playback_requires_user_gesture(False)
        settings.set_hardware_acceleration_policy(
            WebKit.HardwareAccelerationPolicy.ALWAYS
        )

        self._webview = WebKit.WebView(
            network_session=self._network_session,
            user_content_manager=self._ucm,
            settings=settings,
        )
        self._webview.set_vexpand(True)
        self._webview.set_hexpand(True)

        self._webview.connect("notify::uri", self._on_uri_changed)
        self._webview.connect("notify::estimated-load-progress", self._on_progress_changed)
        self._webview.connect("load-changed", self._on_load_changed)
        self._webview.connect("enter-fullscreen", self._on_webview_enter_fullscreen)
        self._webview.connect("leave-fullscreen", self._on_webview_leave_fullscreen)
        self._webview.connect("create", self._on_webview_create)

    def _build_ui(self) -> None:
        self._toast_overlay = Adw.ToastOverlay()
        self.set_content(self._toast_overlay)

        outer_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        self._toast_overlay.set_child(outer_box)

        # Native HeaderBar
        self._header = Adw.HeaderBar()
        self._header.set_centering_policy(Adw.CenteringPolicy.LOOSE)
        outer_box.append(self._header)

        # Left navigation buttons
        nav_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=2)
        nav_box.add_css_class("linked")

        self._back_btn = Gtk.Button.new_from_icon_name("go-previous-symbolic")
        self._back_btn.set_tooltip_text("上一頁 (Alt+Left)")
        self._back_btn.connect("clicked", lambda *_: self._webview.go_back())
        nav_box.append(self._back_btn)

        self._fwd_btn = Gtk.Button.new_from_icon_name("go-next-symbolic")
        self._fwd_btn.set_tooltip_text("下一頁 (Alt+Right)")
        self._fwd_btn.connect("clicked", lambda *_: self._webview.go_forward())
        nav_box.append(self._fwd_btn)

        self._reload_btn = Gtk.Button.new_from_icon_name("view-refresh-symbolic")
        self._reload_btn.set_tooltip_text("重新整理 (Ctrl+R)")
        self._reload_btn.connect("clicked", lambda *_: self._webview.reload())
        nav_box.append(self._reload_btn)

        self._header.pack_start(nav_box)

        # Center SN / URL entry
        self._url_entry = Gtk.Entry()
        self._url_entry.set_placeholder_text("輸入 sn 編號（如 53391）或動畫瘋網址...")
        self._url_entry.set_width_chars(34)
        self._url_entry.set_hexpand(True)
        self._url_entry.connect("activate", self._on_url_entry_activate)
        self._header.set_title_widget(self._url_entry)

        # Right controls: Episodes, Quality, Danmu, Theater, Account, Fullscreen
        right_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)

        # Episode navigation group
        ep_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        ep_box.add_css_class("linked")

        self._prev_ep_btn = Gtk.Button.new_from_icon_name("media-skip-backward-symbolic")
        self._prev_ep_btn.set_tooltip_text("上一集")
        self._prev_ep_btn.set_sensitive(False)
        self._prev_ep_btn.connect("clicked", lambda *_: self._step_episode(-1))
        ep_box.append(self._prev_ep_btn)

        self._ep_menu_btn = Gtk.MenuButton(label="集數")
        self._ep_menu_btn.set_tooltip_text("選擇集數")
        self._ep_popover = Gtk.Popover()
        self._ep_menu_btn.set_popover(self._ep_popover)
        ep_box.append(self._ep_menu_btn)

        self._next_ep_btn = Gtk.Button.new_from_icon_name("media-skip-forward-symbolic")
        self._next_ep_btn.set_tooltip_text("下一集")
        self._next_ep_btn.set_sensitive(False)
        self._next_ep_btn.connect("clicked", lambda *_: self._step_episode(1))
        ep_box.append(self._next_ep_btn)

        right_box.append(ep_box)

        # Quality selector
        self._quality_btn = Gtk.MenuButton(label="畫質")
        self._quality_btn.set_tooltip_text("切換影片畫質")
        self._quality_popover = Gtk.Popover()
        self._quality_btn.set_popover(self._quality_popover)
        right_box.append(self._quality_btn)

        # Danmu toggle
        self._danmu_btn = Gtk.ToggleButton(label="彈幕")
        self._danmu_btn.set_active(True)
        self._danmu_btn.set_tooltip_text("開啟 / 關閉彈幕")
        self._danmu_btn.connect("toggled", self._on_danmu_toggled)
        right_box.append(self._danmu_btn)

        # Theater mode toggle
        self._theater_btn = Gtk.ToggleButton(label="劇院")
        self._theater_btn.set_tooltip_text("純淨劇院模式 (Ctrl+T)")
        self._theater_btn.connect("toggled", self._on_theater_toggled)
        right_box.append(self._theater_btn)

        # Account menu
        self._account_btn = Gtk.MenuButton(label="帳號")
        self._account_btn.set_tooltip_text("巴哈姆特登入與 Cookie 管理")
        self._account_popover = Gtk.Popover()
        self._account_btn.set_popover(self._account_popover)
        self._rebuild_account_menu()
        right_box.append(self._account_btn)

        # Fullscreen button
        self._fs_btn = Gtk.Button.new_from_icon_name("view-fullscreen-symbolic")
        self._fs_btn.set_tooltip_text("全螢幕切換 (F11)")
        self._fs_btn.connect("clicked", lambda *_: self.toggle_fullscreen())
        right_box.append(self._fs_btn)

        self._header.pack_end(right_box)

        # Loading progress bar
        self._progress = Gtk.ProgressBar()
        self._progress.add_css_class("osd")
        self._progress.set_visible(False)
        outer_box.append(self._progress)

        # WebView
        outer_box.append(self._webview)

        self._rebuild_episode_popover()
        self._rebuild_quality_popover()

    def _setup_shortcuts(self) -> None:
        key_ctrl = Gtk.EventControllerKey()
        key_ctrl.connect("key-pressed", self._on_key_pressed)
        self.add_controller(key_ctrl)

    def _on_key_pressed(self, _ctrl, keyval: int, _keycode: int, state: Gdk.ModifierType) -> bool:
        ctrl = bool(state & Gdk.ModifierType.CONTROL_MASK)
        alt = bool(state & Gdk.ModifierType.ALT_MASK)

        if keyval == Gdk.KEY_F11:
            self.toggle_fullscreen()
            return True
        if keyval == Gdk.KEY_Escape and self._is_fullscreen:
            self.toggle_fullscreen()
            return True
        if ctrl and keyval in (Gdk.KEY_l, Gdk.KEY_L):
            self._url_entry.grab_focus()
            self._url_entry.select_region(0, -1)
            return True
        if (ctrl and keyval in (Gdk.KEY_r, Gdk.KEY_R)) or keyval == Gdk.KEY_F5:
            self._webview.reload()
            return True
        if ctrl and keyval in (Gdk.KEY_t, Gdk.KEY_T):
            self._theater_btn.set_active(not self._theater_btn.get_active())
            return True
        if alt and keyval == Gdk.KEY_Left:
            self._webview.go_back()
            return True
        if alt and keyval == Gdk.KEY_Right:
            self._webview.go_forward()
            return True
        return False

    def show_toast(self, message: str, timeout: int = 3) -> None:
        toast = Adw.Toast.new(message)
        toast.set_timeout(timeout)
        self._toast_overlay.add_toast(toast)

    def load_url(self, user_input: str) -> None:
        try:
            url = normalize_target_url(user_input)
        except ValueError as exc:
            self.show_toast(str(exc), timeout=4)
            return

        if "animeVideo.php" in url:
            self._last_video_url = url
        self._url_entry.set_text(url)
        self._webview.load_uri(url)

    def _on_url_entry_activate(self, entry: Gtk.Entry) -> None:
        self.load_url(entry.get_text())

    def _on_uri_changed(self, webview: WebKit.WebView, _pspec) -> None:
        uri = webview.get_uri() or ""
        if uri and not self._url_entry.has_focus():
            self._url_entry.set_text(uri)
        if "ani.gamer.com.tw/animeVideo.php" in uri:
            self._last_video_url = uri
        self._back_btn.set_sensitive(webview.can_go_back())
        self._fwd_btn.set_sensitive(webview.can_go_forward())

    def _on_progress_changed(self, webview: WebKit.WebView, _pspec) -> None:
        progress = webview.get_estimated_load_progress()
        if 0.0 < progress < 1.0:
            self._progress.set_visible(True)
            self._progress.set_fraction(progress)
        else:
            self._progress.set_visible(False)

    def _on_load_changed(self, webview: WebKit.WebView, load_event: WebKit.LoadEvent) -> None:
        self._back_btn.set_sensitive(webview.can_go_back())
        self._fwd_btn.set_sensitive(webview.can_go_forward())
        if load_event == WebKit.LoadEvent.FINISHED:
            self._refresh_auth_status()
            if self._theater_mode:
                self._eval_js("window.__aniClient && window.__aniClient.setTheater(true);")
            self._eval_js("window.__aniClient && window.__aniClient.sync();")

    def _on_webview_create(self, _webview: WebKit.WebView, nav_action: WebKit.NavigationAction):
        req = nav_action.get_request()
        uri = req.get_uri() if req else None
        if uri:
            self._webview.load_uri(uri)
        return None

    def _on_webview_enter_fullscreen(self, _webview: WebKit.WebView) -> bool:
        self._set_fullscreen_state(True)
        return False

    def _on_webview_leave_fullscreen(self, _webview: WebKit.WebView) -> bool:
        self._set_fullscreen_state(False)
        return False

    def toggle_fullscreen(self) -> None:
        self._set_fullscreen_state(not self._is_fullscreen)

    def _set_fullscreen_state(self, enable: bool) -> None:
        self._is_fullscreen = enable
        self._header.set_visible(not enable)
        if enable:
            self.fullscreen()
        else:
            self.unfullscreen()

    def _eval_js(self, script: str) -> None:
        self._webview.evaluate_javascript(script, -1, None, None, None, None, None)

    def _on_bridge_message(self, _ucm: WebKit.UserContentManager, js_value) -> None:
        try:
            raw = js_value.to_string()
            data = json.loads(raw)
        except Exception:
            return

        if data.get("type") != "state":
            return

        title = data.get("title") or ""
        sn = data.get("sn") or ""
        if title:
            self.set_title(f"{title} - 動畫瘋 Client")
        elif sn:
            self.set_title(f"動畫瘋 sn={sn}")

        episodes = data.get("episodes") or []
        if episodes != self._episodes:
            self._episodes = episodes
            self._rebuild_episode_popover()

        qualities = data.get("qualities") or []
        if qualities != self._qualities:
            self._qualities = qualities
            self._rebuild_quality_popover()

        danmu_enabled = bool(data.get("danmuEnabled", True))
        if danmu_enabled != self._danmu_enabled:
            self._danmu_enabled = danmu_enabled
            self._updating_danmu_btn = True
            self._danmu_btn.set_active(danmu_enabled)
            self._updating_danmu_btn = False

    def _rebuild_episode_popover(self) -> None:
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        box.set_margin_top(6)
        box.set_margin_bottom(6)
        box.set_margin_start(6)
        box.set_margin_end(6)

        if not self._episodes:
            lbl = Gtk.Label(label="尚未偵測到集數列表")
            lbl.add_css_class("dim-label")
            lbl.set_margin_top(8)
            lbl.set_margin_bottom(8)
            lbl.set_margin_start(12)
            lbl.set_margin_end(12)
            box.append(lbl)
            self._ep_popover.set_child(box)
            self._ep_menu_btn.set_label("集數")
            self._prev_ep_btn.set_sensitive(False)
            self._next_ep_btn.set_sensitive(False)
            return

        active_idx = next((i for i, ep in enumerate(self._episodes) if ep.get("active")), -1)
        if active_idx >= 0:
            self._ep_menu_btn.set_label(f"第 {self._episodes[active_idx]['label']} 集")
            self._prev_ep_btn.set_sensitive(active_idx > 0)
            self._next_ep_btn.set_sensitive(active_idx < len(self._episodes) - 1)
        else:
            self._ep_menu_btn.set_label(f"集數 ({len(self._episodes)})")
            self._prev_ep_btn.set_sensitive(False)
            self._next_ep_btn.set_sensitive(False)

        scrolled = Gtk.ScrolledWindow()
        scrolled.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        scrolled.set_max_content_height(360)
        scrolled.set_propagate_natural_height(True)
        scrolled.set_min_content_width(180)

        list_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
        for ep in self._episodes:
            label = f"第 {ep['label']} 集" + ("  ●" if ep.get("active") else "")
            btn = Gtk.Button(label=label)
            btn.add_css_class("flat")
            if ep.get("active"):
                btn.add_css_class("accent")
            target_url = ep["url"]
            btn.connect("clicked", self._make_ep_click_handler(target_url, ep["label"]))
            list_box.append(btn)

        scrolled.set_child(list_box)
        box.append(scrolled)
        self._ep_popover.set_child(box)

    def _make_ep_click_handler(self, url: str, label: str):
        def _handler(_btn) -> None:
            self._ep_popover.popdown()
            self.load_url(url)
            self.show_toast(f"切換至第 {label} 集")

        return _handler

    def _step_episode(self, delta: int) -> None:
        active_idx = next((i for i, ep in enumerate(self._episodes) if ep.get("active")), -1)
        if active_idx < 0:
            return
        target_idx = active_idx + delta
        if 0 <= target_idx < len(self._episodes):
            ep = self._episodes[target_idx]
            self.load_url(ep["url"])
            self.show_toast(f"切換至第 {ep['label']} 集")

    def _rebuild_quality_popover(self) -> None:
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
        box.set_margin_top(6)
        box.set_margin_bottom(6)
        box.set_margin_start(6)
        box.set_margin_end(6)

        if not self._qualities:
            lbl = Gtk.Label(label="開始播放後可切換畫質")
            lbl.add_css_class("dim-label")
            lbl.set_margin_top(8)
            lbl.set_margin_bottom(8)
            lbl.set_margin_start(12)
            lbl.set_margin_end(12)
            box.append(lbl)
            self._quality_popover.set_child(box)
            self._quality_btn.set_label("畫質")
            return

        selected_label = next((q["label"] for q in self._qualities if q.get("selected")), None)
        self._quality_btn.set_label(selected_label or "畫質")

        for q in self._qualities:
            text = q["label"] + ("  ✓" if q.get("selected") else "")
            btn = Gtk.Button(label=text)
            btn.add_css_class("flat")
            btn.connect("clicked", self._make_quality_click_handler(q["label"]))
            box.append(btn)

        self._quality_popover.set_child(box)

    def _make_quality_click_handler(self, label: str):
        def _handler(_btn) -> None:
            self._quality_popover.popdown()
            escaped = json.dumps(label)
            self._eval_js(f"window.__aniClient && window.__aniClient.selectQuality({escaped});")
            self.show_toast(f"已切換畫質：{label}")

        return _handler

    def _on_danmu_toggled(self, btn: Gtk.ToggleButton) -> None:
        if self._updating_danmu_btn:
            return
        self._danmu_enabled = btn.get_active()
        self._eval_js("window.__aniClient && window.__aniClient.toggleDanmu();")
        self.show_toast("彈幕：開啟" if self._danmu_enabled else "彈幕：關閉")

    def _on_theater_toggled(self, btn: Gtk.ToggleButton) -> None:
        self._theater_mode = btn.get_active()
        js_bool = "true" if self._theater_mode else "false"
        self._eval_js(f"window.__aniClient && window.__aniClient.setTheater({js_bool});")

    def _rebuild_account_menu(self) -> None:
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        box.set_margin_top(8)
        box.set_margin_bottom(8)
        box.set_margin_start(8)
        box.set_margin_end(8)

        status_text = f"目前登入：{self._baha_user}" if self._baha_user else "尚未登入巴哈姆特帳號"
        status_lbl = Gtk.Label(label=status_text, xalign=0.0)
        status_lbl.add_css_class("dim-label")
        status_lbl.set_margin_start(8)
        status_lbl.set_margin_end(8)
        status_lbl.set_margin_bottom(4)
        box.append(status_lbl)

        login_btn = Gtk.Button(label="登入巴哈姆特帳號")
        login_btn.add_css_class("flat")
        login_btn.connect("clicked", self._on_open_login)
        box.append(login_btn)

        back_video_btn = Gtk.Button(label="回到最近影片")
        back_video_btn.add_css_class("flat")
        back_video_btn.connect("clicked", self._on_return_to_video)
        box.append(back_video_btn)

        import_btn = Gtk.Button(label="匯入瀏覽器 Cookie...")
        import_btn.add_css_class("flat")
        import_btn.connect("clicked", self._on_open_cookie_import)
        box.append(import_btn)

        logout_btn = Gtk.Button(label="清除登入 Cookie（登出）")
        logout_btn.add_css_class("flat")
        logout_btn.add_css_class("destructive-action")
        logout_btn.connect("clicked", self._on_clear_cookies)
        box.append(logout_btn)

        self._account_popover.set_child(box)
        self._account_btn.set_label(self._baha_user if self._baha_user else "帳號")

    def _on_open_login(self, *_args) -> None:
        self._account_popover.popdown()
        self._webview.load_uri(LOGIN_URL)
        self.show_toast("請完成巴哈姆特登入，完成後可點「回到最近影片」", timeout=4)

    def _on_return_to_video(self, *_args) -> None:
        self._account_popover.popdown()
        self.load_url(self._last_video_url)

    def _on_open_cookie_import(self, *_args) -> None:
        self._account_popover.popdown()
        dlg = CookieImportDialog(self, self._import_cookies_text)
        dlg.present()

    def _import_cookies_text(self, raw_text: str) -> None:
        parsed = parse_cookie_input(raw_text)
        if not parsed:
            self.show_toast("未偵測到有效的 Cookie 內容", timeout=4)
            return

        pending = len(parsed)

        def _done_cb(cm: WebKit.CookieManager, res: Gio.AsyncResult) -> None:
            nonlocal pending
            try:
                cm.add_cookie_finish(res)
            except Exception:
                pass
            pending -= 1
            if pending <= 0:
                self._refresh_auth_status()
                self._webview.reload()
                self.show_toast(f"已匯入 {len(parsed)} 筆 Cookie 並重新整理")

        for c in parsed:
            soup_cookie = Soup.Cookie.new(
                c.name,
                c.value,
                c.domain,
                c.path,
                60 * 60 * 24 * 30,  # 30 days
            )
            soup_cookie.set_secure(c.secure)
            soup_cookie.set_http_only(c.http_only)
            self._cookie_manager.add_cookie(soup_cookie, None, _done_cb)

    def _on_clear_cookies(self, *_args) -> None:
        self._account_popover.popdown()
        data_mgr = self._network_session.get_website_data_manager()
        data_mgr.clear(
            WebKit.WebsiteDataTypes.COOKIES,
            0,
            None,
            self._on_cookies_cleared,
        )

    def _on_cookies_cleared(self, data_mgr, res: Gio.AsyncResult) -> None:
        try:
            data_mgr.clear_finish(res)
        except Exception:
            pass
        self._baha_user = None
        self._rebuild_account_menu()
        self._webview.reload()
        self.show_toast("已清除登入狀態與 Cookie")

    def _refresh_auth_status(self) -> None:
        self._cookie_manager.get_cookies(
            "https://ani.gamer.com.tw/",
            None,
            self._on_cookies_loaded,
        )

    def _on_cookies_loaded(self, cm: WebKit.CookieManager, res: Gio.AsyncResult) -> None:
        try:
            cookies = cm.get_cookies_finish(res)
        except Exception:
            return

        user_id: Optional[str] = None
        for c in cookies:
            if c.get_name() == "BAHAID" and c.get_value():
                user_id = c.get_value()
                break

        if user_id != self._baha_user:
            self._baha_user = user_id
            self._rebuild_account_menu()


class AniGamerApp(Adw.Application):
    """Main Adw.Application wrapper."""

    def __init__(self, initial_url: str = DEFAULT_URL) -> None:
        super().__init__(application_id=APP_ID, flags=Gio.ApplicationFlags.FLAGS_NONE)
        self._initial_url = initial_url
        self._window: Optional[AniGamerWindow] = None

    def do_activate(self) -> None:
        if self._window is None:
            self._window = AniGamerWindow(self, self._initial_url)
        self._window.present()


def run_app(target: Optional[str] = None) -> int:
    url = normalize_target_url(target) if target else DEFAULT_URL
    app = AniGamerApp(initial_url=url)
    return app.run([])
