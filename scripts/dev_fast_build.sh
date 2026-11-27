#!/usr/bin/env bash
# Split-binary fast dev build using cached global Rust Bevy (`bevy/dynamic_linking`).
# Tier 0 (frozen): Bevy + wgpu + rodio compile ONCE into ~/.cache/buus-cargo-target/debug/deps/libbevy_dylib.dylib.
# Tier 1 (volatile): Gameplay / rendering / UI relinks into thin buus-fury-pc in ~2-3s.
# Tier 2 (live): AssetHotReloader reloads sprites/maps/UI/projectiles in-place with 0ms restart.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CACHE_DIR="${BUUS_CARGO_TARGET:-$HOME/.cache/buus-cargo-target}"
mkdir -p "$CACHE_DIR"

cd "$ROOT"
CARGO_TARGET_DIR="$CACHE_DIR" \
CARGO_PROFILE_DEV_DEBUG=0 \
cargo build -p buus-fury-pc --bin buus-fury-pc --features dev-fast

RUST_SYSROOT_LIB="$(rustc --print target-libdir)"
cp "$CACHE_DIR/debug/buus-fury-pc" "$ROOT/buus-fury-pc"
install_name_tool -add_rpath "$CACHE_DIR/debug/deps" "$ROOT/buus-fury-pc" 2>/dev/null || true
install_name_tool -add_rpath "$RUST_SYSROOT_LIB" "$ROOT/buus-fury-pc" 2>/dev/null || true
echo "FAST_BUILD_OK -> $ROOT/buus-fury-pc (cached Bevy in $CACHE_DIR)"
