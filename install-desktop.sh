#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_ID="ani-gamer-client"
ICON_SRC="$SCRIPT_DIR/assets/icon-512.png"
ICON_FALLBACK="$SCRIPT_DIR/assets/icon.png"

APPS_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICONS_BASE="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor"

mkdir -p "$APPS_DIR"

if [[ -f "$ICON_SRC" ]] && command -v magick >/dev/null 2>&1; then
    for size in 48 64 128 256 512; do
        dest_dir="$ICONS_BASE/${size}x${size}/apps"
        mkdir -p "$dest_dir"
        if [[ "$size" == "512" ]]; then
            cp -f "$ICON_SRC" "$dest_dir/${APP_ID}.png"
        else
            magick "$ICON_SRC" -resize "${size}x${size}" "$dest_dir/${APP_ID}.png"
        fi
    done
elif [[ -f "$ICON_FALLBACK" ]]; then
    dest_dir="$ICONS_BASE/256x256/apps"
    mkdir -p "$dest_dir"
    cp -f "$ICON_FALLBACK" "$dest_dir/${APP_ID}.png"
else
    echo "[install-desktop] Error: icon file not found in $SCRIPT_DIR/assets/" >&2
    exit 1
fi

DESKTOP_FILE="$APPS_DIR/${APP_ID}.desktop"
cat > "$DESKTOP_FILE" <<EOF
[Desktop Entry]
Version=1.0
Type=Application
Name=巴哈姆特動畫瘋
Name[en]=Ani-Gamer Client
GenericName=動畫播放器
Comment=Native Rust GPU-accelerated video player for Bahamut Ani-Gamer
Exec=${SCRIPT_DIR}/run.sh %U
Path=${SCRIPT_DIR}
Icon=${APP_ID}
Terminal=false
Categories=AudioVideo;Video;Player;
Keywords=anime;bahamut;anigamer;動畫瘋;巴哈姆特;播放器;
StartupWMClass=${APP_ID}
StartupNotify=true
EOF

chmod 644 "$DESKTOP_FILE"

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$ICONS_BASE" 2>/dev/null || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APPS_DIR" 2>/dev/null || true
fi

echo "[install-desktop] Installed desktop entry: $DESKTOP_FILE"
echo "[install-desktop] Installed icons under: $ICONS_BASE/*/apps/${APP_ID}.png"
