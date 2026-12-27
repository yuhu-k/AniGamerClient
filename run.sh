#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN="$SCRIPT_DIR/target/release/ani-gamer-client"

if [[ ! -x "$BIN" ]]; then
    echo "[run] Binary not found, building via Podman..."
    "$SCRIPT_DIR/build.sh" release
fi

# Workaround for CJK IME (fcitx5 / ibus) on GNOME Wayland with winit/egui:
# GNOME Mutter's Wayland text-input-v3 does not route to fcitx5 (and winit/egui 0.29
# Wayland IME is unreliable). Running via XWayland with matching XMODIFIERS enables
# full Traditional Chinese (注音 / 倉頡 / 嘸蝦米) input seamlessly.
if [[ -z "${ANI_KEEP_WAYLAND:-}" ]] && [[ -n "${DISPLAY:-}" ]]; then
    if pgrep -f "fcitx5" >/dev/null 2>&1; then
        export WINIT_UNIX_BACKEND=x11
        export XMODIFIERS="@im=fcitx"
        export GTK_IM_MODULE="fcitx"
        export QT_IM_MODULE="fcitx"
        unset EGL_PLATFORM
    elif pgrep -f "ibus-daemon" >/dev/null 2>&1 && [[ "${XDG_SESSION_TYPE:-}" == "wayland" ]]; then
        export WINIT_UNIX_BACKEND=x11
        export XMODIFIERS="@im=ibus"
        unset EGL_PLATFORM
    fi
fi

exec "$BIN" "$@"
