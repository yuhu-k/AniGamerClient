#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
IMAGE_NAME="ani-gamer-client-builder:latest"
CARGO_CACHE_VOL="ani-gamer-cargo-cache"

cd "$SCRIPT_DIR"

if ! podman image exists "$IMAGE_NAME"; then
    echo "[build] Building Podman builder image: $IMAGE_NAME"
    podman build -t "$IMAGE_NAME" -f Containerfile .
fi

MODE="${1:-release}"
CARGO_ARGS=("build" "--release")
if [[ "$MODE" == "test" ]]; then
    CARGO_ARGS=("test")
elif [[ "$MODE" == "debug" ]]; then
    CARGO_ARGS=("build")
elif [[ "$MODE" == "check" ]]; then
    CARGO_ARGS=("check")
fi

echo "[build] Running cargo ${CARGO_ARGS[*]} inside Podman..."
podman run --rm \
    --userns=keep-id \
    -v "$SCRIPT_DIR:/workspace:Z" \
    -v "${CARGO_CACHE_VOL}:/usr/local/cargo/registry:Z" \
    -e CARGO_TARGET_DIR=/workspace/target \
    "$IMAGE_NAME" \
    cargo "${CARGO_ARGS[@]}"
