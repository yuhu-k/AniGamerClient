#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN="$SCRIPT_DIR/target/release/ani-gamer-client"

if [[ ! -x "$BIN" ]]; then
    echo "[run] Binary not found, building via Podman..."
    "$SCRIPT_DIR/build.sh" release
fi

exec "$BIN" "$@"
