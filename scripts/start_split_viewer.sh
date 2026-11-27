#!/usr/bin/env bash
# Launches the persistent thin Bevy display client (`buus-viewer`) ONCE.
# Keep this window open across all future `scripts/reload_sim.sh` hot-reloads and QA runs!
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CACHE_DIR="${BUUS_CARGO_TARGET:-$HOME/.cache/buus-cargo-target}"
mkdir -p "$CACHE_DIR"

cd "$ROOT"
CARGO_TARGET_DIR="$CACHE_DIR" \
CARGO_PROFILE_DEV_DEBUG=0 \
cargo build -p buus-fury-pc --bin buus-viewer --features dev-fast

RUST_SYSROOT_LIB="$(rustc --print target-libdir)"
cp "$CACHE_DIR/debug/buus-viewer" "$ROOT/buus-viewer"
install_name_tool -add_rpath "$CACHE_DIR/debug/deps" "$ROOT/buus-viewer" 2>/dev/null || true
install_name_tool -add_rpath "$RUST_SYSROOT_LIB" "$ROOT/buus-viewer" 2>/dev/null || true

if ! pgrep -f "$ROOT/buus-viewer" >/dev/null 2>&1; then
    nohup "$ROOT/buus-viewer" --assets "$ROOT/assets" >/tmp/buus_viewer.log 2>&1 &
    echo "VIEWER_STARTED PID=$!"
else
    echo "VIEWER_ALREADY_RUNNING"
fi
