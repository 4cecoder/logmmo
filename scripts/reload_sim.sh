#!/usr/bin/env bash
# Hot-rebuild & hot-swap ONLY the external simulation engine (`buus-sim`) in ~2 seconds!
# The persistent thin Bevy display client (`buus-viewer`) stays open and reconnects automatically.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CACHE_DIR="${BUUS_CARGO_TARGET:-$HOME/.cache/buus-cargo-target}"
mkdir -p "$CACHE_DIR"

cd "$ROOT"
T0=$(date +%s)
CARGO_TARGET_DIR="$CACHE_DIR" \
CARGO_PROFILE_DEV_DEBUG=0 \
cargo build -p buus-fury-pc --bin buus-sim --features dev-fast

RUST_SYSROOT_LIB="$(rustc --print target-libdir)"
cp "$CACHE_DIR/debug/buus-sim" "$ROOT/buus-sim"
install_name_tool -add_rpath "$CACHE_DIR/debug/deps" "$ROOT/buus-sim" 2>/dev/null || true
install_name_tool -add_rpath "$RUST_SYSROOT_LIB" "$ROOT/buus-sim" 2>/dev/null || true
T1=$(date +%s)
echo "SIM_REBUILD_OK in $((T1 - T0))s -> $ROOT/buus-sim"

# Hot-swap running buus-sim (buus-viewer stays open and catches the reconnect!)
pkill -f "$ROOT/buus-sim" 2>/dev/null || true
sleep 0.15
nohup "$ROOT/buus-sim" --assets "$ROOT/assets" --qa-control 127.0.0.1:7891 >/tmp/buus_sim.log 2>&1 &
echo "SIM_HOT_SWAPPED PID=$! (QA control live at 127.0.0.1:7891)"
