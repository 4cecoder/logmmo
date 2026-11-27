#!/usr/bin/env bash
# Package LogMMO for Android arm64-v8a (APK, optional OBB in --bundled mode).
# Usage: scripts/package_android.sh [--byor | --bundled]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MODE="byor"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --bundled) MODE="bundled"; shift ;;
        --byor)    MODE="byor"; shift ;;
        -h|--help)
            echo "Usage: scripts/package_android.sh [--byor | --bundled]"
            exit 0
            ;;
        *)
            echo "Error: unknown argument: $1" >&2
            exit 1
            ;;
    esac
done

DIST_DIR="$ROOT/dist"
VERSION="$(tr -d '[:space:]' < "$ROOT/VERSION")"
APK_OUT_NAME="LogMMO-Android-arm64.apk"
APK_OUT_PATH="$DIST_DIR/$APK_OUT_NAME"
NDK_DIR="${ANDROID_NDK_HOME:-${ANDROID_NDK_ROOT:-$HOME/Library/Android/sdk/ndk/27.2.12479018}}"

cd "$ROOT"
mkdir -p "$DIST_DIR" "$ROOT/android/app/src/main/jniLibs"

echo "[1/4] Cross-compiling libbuus_android.so (arm64-v8a, LogMMO v$VERSION)..."
ANDROID_NDK_HOME="$NDK_DIR" \
    cargo ndk -P 29 -t arm64-v8a -o "$ROOT/android/app/src/main/jniLibs" \
    build -p buus-android-jni --release

if [[ "$MODE" == "bundled" && -d "$ROOT/assets" ]]; then
    VERSION_CODE="$(grep -E 'versionCode\s*=' "$ROOT/android/app/build.gradle.kts" | head -n1 | tr -dc '0-9')"
    OBB_NAME="main.${VERSION_CODE:-10001}.com.logmmo.client.obb"
    echo "[2/4] Repacking stored OBB ($OBB_NAME)..."
    bash "$ROOT/tools/release/make_obb.sh" "$ROOT/assets" "$DIST_DIR/$OBB_NAME"
else
    echo "[2/4] Skipping OBB packaging (--byor mode)."
fi

GRADLE_TASK="assembleDebug"
APK_SRC="$ROOT/android/app/build/outputs/apk/debug/app-debug.apk"
if [[ -n "${ANDROID_KEYSTORE_PATH:-}" && -f "${ANDROID_KEYSTORE_PATH:-}" ]]; then
    GRADLE_TASK="assembleRelease"
    APK_SRC="$ROOT/android/app/build/outputs/apk/release/app-release.apk"
fi

echo "[3/4] Building Android APK ($GRADLE_TASK)..."
"$ROOT/android/gradlew" -p "$ROOT/android" "$GRADLE_TASK"

if [[ ! -f "$APK_SRC" ]]; then
    echo "Error: built APK not found at $APK_SRC" >&2
    exit 1
fi
cp "$APK_SRC" "$APK_OUT_PATH"

echo "[4/4] Computing SHA-256..."
if command -v sha256sum >/dev/null 2>&1; then
    SHA256="$(sha256sum "$APK_OUT_PATH" | awk '{print $1}')"
else
    SHA256="$(shasum -a 256 "$APK_OUT_PATH" | awk '{print $1}')"
fi
echo "$SHA256  $APK_OUT_NAME" > "$DIST_DIR/$APK_OUT_NAME.sha256"
echo "Done: $APK_OUT_PATH ($SHA256)"
