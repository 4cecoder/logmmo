#!/usr/bin/env bash
# Package LogMMO as a macOS arm64 .app bundle and compressed .dmg.
# Usage: scripts/package_macos.sh [--byor | --bundled]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MODE="byor"

usage() {
    cat <<'EOF'
Usage: scripts/package_macos.sh [--byor | --bundled]

Options:
  --byor      Build Bring-Your-Own-ROM package without ROM assets (default).
  --bundled   Include locally extracted assets/ inside Contents/Resources/assets.
  -h, --help  Show this help message.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --bundled) MODE="bundled"; shift ;;
        --byor)    MODE="byor"; shift ;;
        -h|--help) usage; exit 0 ;;
        *)
            echo "Error: unknown argument: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

CARGO_BIN="$(command -v cargo || echo /opt/homebrew/bin/cargo)"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
DIST_DIR="$ROOT/dist"
APP_NAME="LogMMO.app"
APP_DIR="$DIST_DIR/$APP_NAME"
DMG_NAME="LogMMO-macOS-arm64.dmg"
DMG_PATH="$DIST_DIR/$DMG_NAME"
ICNS_SRC="$ROOT/branding/BuusFuryHD.icns"
VERSION="$(tr -d '[:space:]' < "$ROOT/VERSION")"
BUILD_NUM="${GITHUB_RUN_NUMBER:-100}"

cd "$ROOT"
mkdir -p "$DIST_DIR"

echo "[1/5] Building release buus-fury-pc (LogMMO v$VERSION, mode=$MODE)..."
CARGO_TARGET_DIR="$TARGET_DIR" \
    "$CARGO_BIN" build --release -p buus-fury-pc --bin buus-fury-pc

BIN_SRC="$TARGET_DIR/release/buus-fury-pc"
if [[ ! -f "$BIN_SRC" ]]; then
    echo "Error: release binary not found at $BIN_SRC" >&2
    exit 1
fi

echo "[2/5] Assembling $APP_NAME..."
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN_SRC" "$APP_DIR/Contents/MacOS/logmmo-bin"
chmod +x "$APP_DIR/Contents/MacOS/logmmo-bin"

cat > "$APP_DIR/Contents/MacOS/logmmo" <<'WRAPPER'
#!/usr/bin/env bash
set -euo pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"
RESOURCES="$(cd "$DIR/../Resources" && pwd)"
LOG_DIR="$HOME/Library/Logs/LogMMO"
mkdir -p "$LOG_DIR"

if [[ -d "$RESOURCES/assets" ]]; then
    exec "$DIR/logmmo-bin" --assets "$RESOURCES/assets" "$@"
elif [[ -d "$HOME/Library/Application Support/LogMMO/assets" ]]; then
    exec "$DIR/logmmo-bin" --assets "$HOME/Library/Application Support/LogMMO/assets" "$@"
elif [[ -d "$HOME/Library/Application Support/buus-fury/assets" ]]; then
    exec "$DIR/logmmo-bin" --assets "$HOME/Library/Application Support/buus-fury/assets" "$@"
else
    exec "$DIR/logmmo-bin" "$@"
fi
WRAPPER
chmod +x "$APP_DIR/Contents/MacOS/logmmo"

cat > "$APP_DIR/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>LogMMO</string>
    <key>CFBundleExecutable</key>
    <string>logmmo</string>
    <key>CFBundleIconFile</key>
    <string>LogMMO</string>
    <key>CFBundleIdentifier</key>
    <string>com.logmmo.client</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>LogMMO</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${BUILD_NUM}</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.role-playing-games</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
PLIST

if [[ -f "$ICNS_SRC" ]]; then
    cp "$ICNS_SRC" "$APP_DIR/Contents/Resources/LogMMO.icns"
fi

if [[ -d "$ROOT/assets_hd" ]]; then
    mkdir -p "$APP_DIR/Contents/Resources/assets_hd"
    cp -R "$ROOT/assets_hd/." "$APP_DIR/Contents/Resources/assets_hd/"
fi

if [[ "$MODE" == "bundled" && -d "$ROOT/assets" ]]; then
    echo "[3/5] Copying locally extracted game assets into bundle..."
    mkdir -p "$APP_DIR/Contents/Resources/assets"
    rsync -a --exclude '.DS_Store' "$ROOT/assets/" "$APP_DIR/Contents/Resources/assets/"
else
    echo "[3/5] Skipping ROM asset copy (--byor mode)."
fi

SIGN_ID="${MACOS_SIGN_IDENTITY:--}"
if command -v codesign >/dev/null 2>&1; then
    codesign --force --deep --sign "$SIGN_ID" "$APP_DIR" >/dev/null 2>&1 || true
fi

echo "[4/5] Creating $DMG_NAME..."
STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/logmmo_dmg_stage.XXXXXX")"
trap 'rm -rf "$STAGE_DIR"' EXIT
cp -R "$APP_DIR" "$STAGE_DIR/$APP_NAME"
ln -s /Applications "$STAGE_DIR/Applications"

rm -f "$DMG_PATH"
hdiutil create \
    -volname "LogMMO" \
    -srcfolder "$STAGE_DIR" \
    -ov \
    -format UDZO \
    "$DMG_PATH"

echo "[5/5] Computing SHA-256..."
SHA256="$(shasum -a 256 "$DMG_PATH" | awk '{print $1}')"
echo "$SHA256  $DMG_NAME" > "$DIST_DIR/$DMG_NAME.sha256"
echo "Done: $DMG_PATH ($SHA256)"
