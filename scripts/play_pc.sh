#!/usr/bin/env bash
# Builds (fast incremental) and launches Buu's Fury PC Widescreen Remaster with the F2/F3 Bug Reporter.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CACHE_DIR="${BUUS_CARGO_TARGET:-$HOME/.cache/buus-cargo-target}"
mkdir -p "$CACHE_DIR" "$ROOT/qa_bugs/shots"

cd "$ROOT"

if [[ "${1:-}" == "--sync-phone" ]]; then
    DEV=$(adb devices | awk 'NR>1 && $2=="device" {print $1; exit}')
    if [[ -n "$DEV" ]]; then
        SAVE_DIR="$HOME/Library/Application Support/buus-fury"
        mkdir -p "$SAVE_DIR"
        adb -s "$DEV" exec-out run-as com.buusfury.remaster cat files/save.eep > "$SAVE_DIR/save.eep" 2>/dev/null || true
        echo "Synced save.eep from $DEV"
    fi
fi

CARGO_TARGET_DIR="$CACHE_DIR" \
CARGO_PROFILE_DEV_DEBUG=0 \
/opt/homebrew/bin/cargo build -p buus-fury-pc --bin buus-fury-pc --features dev-fast

RUST_SYSROOT_LIB="$(/opt/homebrew/bin/rustc --print target-libdir)"
BIN="$CACHE_DIR/debug/buus-fury-pc"
install_name_tool -add_rpath "$CACHE_DIR/debug/deps" "$BIN" 2>/dev/null || true
install_name_tool -add_rpath "$RUST_SYSROOT_LIB" "$BIN" 2>/dev/null || true

pkill -f "buus-fury-pc --assets" 2>/dev/null || true
nohup "$BIN" --assets "$ROOT/assets" >/tmp/buus_pc.log 2>&1 &
echo "BUUS_PC_STARTED PID=$! (Press F2 to log a bug + screenshot, F3 to view bug list)"
