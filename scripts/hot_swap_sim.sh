#!/usr/bin/env bash
# Zero-restart playtest workflow: rebuild & hot-swap `buus-sim` while keeping
# the persistent `buus-viewer` window open over `/tmp/buus_sim_viewer.sock`.
# Pass `--with-viewer` to also build and start `buus-viewer` if not running.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

CARGO_BIN="/opt/homebrew/bin/cargo"
TARGET_DIR="$HOME/.cache/buus-cargo-target"
WITH_VIEWER=0

for arg in "$@"; do
    case "$arg" in
        --with-viewer)
            WITH_VIEWER=1
            ;;
        *)
            echo "Unknown option: $arg" >&2
            echo "Usage: $0 [--with-viewer]" >&2
            exit 1
            ;;
    esac
done

if [ "$WITH_VIEWER" -eq 1 ]; then
    if ! pgrep -f "buus-viewer" >/dev/null 2>&1; then
        CARGO_TARGET_DIR="$TARGET_DIR" CARGO_PROFILE_DEV_DEBUG=0 \
            "$CARGO_BIN" build -p buus-fury-pc --bin buus-viewer
        nohup "$TARGET_DIR/debug/buus-viewer" --assets "$PWD/assets" \
            >/tmp/buus_viewer.log 2>&1 &
        echo "Started buus-viewer (PID=$!, log=/tmp/buus_viewer.log)"
    else
        echo "buus-viewer is already running"
    fi
fi

CARGO_TARGET_DIR="$TARGET_DIR" CARGO_PROFILE_DEV_DEBUG=0 \
    "$CARGO_BIN" build -p buus-fury-pc --bin buus-sim

pkill -f "buus-sim" 2>/dev/null || true
sleep 0.1

nohup "$TARGET_DIR/debug/buus-sim" --assets "$PWD/assets" \
    >/tmp/buus_sim.log 2>&1 &
echo "Hot-swapped buus-sim (PID=$!, log=/tmp/buus_sim.log)"
