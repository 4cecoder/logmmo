#!/usr/bin/env bash
# Package LogMMO for Linux x86_64 (Ubuntu, Arch, Fedora, SteamOS / Steam Deck) as a portable .tar.gz.
# Usage: scripts/package_linux.sh [--byor | --bundled]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MODE="byor"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --bundled) MODE="bundled"; shift ;;
        --byor)    MODE="byor"; shift ;;
        -h|--help)
            echo "Usage: scripts/package_linux.sh [--byor | --bundled]"
            exit 0
            ;;
        *)
            echo "Error: unknown argument: $1" >&2
            exit 1
            ;;
    esac
done

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
DIST_DIR="$ROOT/dist"
VERSION="$(tr -d '[:space:]' < "$ROOT/VERSION")"
ARCHIVE_NAME="LogMMO-Linux-x86_64.tar.gz"
ARCHIVE_PATH="$DIST_DIR/$ARCHIVE_NAME"
STAGE_NAME="LogMMO-Linux-x86_64"
STAGE_DIR="$DIST_DIR/$STAGE_NAME"

cd "$ROOT"
mkdir -p "$DIST_DIR"

echo "[1/4] Building release buus-fury-pc (LogMMO v$VERSION, Linux x86_64, mode=$MODE)..."
CARGO_TARGET_DIR="$TARGET_DIR" \
    cargo build --release -p buus-fury-pc --bin buus-fury-pc

BIN_SRC="$TARGET_DIR/release/buus-fury-pc"
if [[ ! -f "$BIN_SRC" ]]; then
    echo "Error: release binary not found at $BIN_SRC" >&2
    exit 1
fi

echo "[2/4] Staging Linux portable package..."
rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR"

cp "$BIN_SRC" "$STAGE_DIR/logmmo"
chmod +x "$STAGE_DIR/logmmo"

if [[ -d "$ROOT/assets_hd" ]]; then
    cp -R "$ROOT/assets_hd" "$STAGE_DIR/assets_hd"
fi
if [[ -f "$ROOT/branding/discord_icon_512.png" ]]; then
    cp "$ROOT/branding/discord_icon_512.png" "$STAGE_DIR/logmmo.png"
fi
if [[ "$MODE" == "bundled" && -d "$ROOT/assets" ]]; then
    cp -R "$ROOT/assets" "$STAGE_DIR/assets"
fi

cat > "$STAGE_DIR/logmmo.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=LogMMO
Comment=16:9 HD Remaster & Online Engine for Legacy of Goku / Buu's Fury
Exec=./logmmo
Icon=logmmo
Categories=Game;RolePlaying;
Terminal=false
EOF

cat > "$STAGE_DIR/README-BYOR.txt" <<EOF
LogMMO v${VERSION} (Linux x86_64 / Steam Deck - Bring Your Own ROM)

1. Extract your legally dumped US GBA ROM (dbz.gba) into ./assets using buus-tools.
2. Run ./logmmo --assets ./assets

Releases & auto-updates: https://github.com/4cecoder/logmmo/releases
EOF

echo "[3/4] Creating $ARCHIVE_NAME..."
rm -f "$ARCHIVE_PATH"
tar -C "$DIST_DIR" -czf "$ARCHIVE_PATH" "$STAGE_NAME"

echo "[4/4] Computing SHA-256..."
SHA256="$(sha256sum "$ARCHIVE_PATH" | awk '{print $1}')"
echo "$SHA256  $ARCHIVE_NAME" > "$DIST_DIR/$ARCHIVE_NAME.sha256"
echo "Done: $ARCHIVE_PATH ($SHA256)"
