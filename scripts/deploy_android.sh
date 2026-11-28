#!/usr/bin/env bash
# One-command Android build, stored OBB packager, and ADB deployer for Buu's Fury HD Remaster.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OBB_NAME="main.100.com.buusfury.remaster.obb"
OBB_PATH="$ROOT/dist/$OBB_NAME"
APK_PATH="$ROOT/android/app/build/outputs/apk/debug/app-debug.apk"
NDK_DIR="${ANDROID_NDK_HOME:-$HOME/Library/Android/sdk/ndk/27.2.12479018}"
JAVA20="${JAVA_HOME:-$([ -d "/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home" ] && echo "/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home" || /usr/libexec/java_home -v 17 2>/dev/null || /usr/libexec/java_home -v 20 2>/dev/null || /usr/libexec/java_home 2>/dev/null || true)}"
RUSTUP_BIN="$(rustup which rustc >/dev/null 2>&1 && dirname "$(rustup which rustc)" || echo "$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin")"
export PATH="$RUSTUP_BIN:$HOME/.cargo/bin:$PATH"

cd "$ROOT"

echo "[1/4] Packaging stored OBB ($OBB_NAME)..."
bash "$ROOT/tools/release/make_obb.sh" "$ROOT/assets" "$OBB_PATH"

echo "[2/4] Cross-compiling libbuus_android.so (arm64-v8a)..."
mkdir -p "$ROOT/android/app/src/main/jniLibs"
ANDROID_NDK_HOME="$NDK_DIR" \
CARGO_TARGET_DIR="$HOME/.cache/buus-android-target" \
cargo ndk -P 29 -t arm64-v8a -o "$ROOT/android/app/src/main/jniLibs" build -p buus-android-jni --release

echo "[3/4] Assembling Android Debug APK (Kotlin + Jetpack Compose + Material 3)..."
JAVA_HOME="$JAVA20" "$ROOT/android/gradlew" -p "$ROOT/android" assembleDebug

echo "[4/4] Checking ADB devices..."
if adb get-state >/dev/null 2>&1; then
    echo "Installing APK..."
    adb install -r "$APK_PATH"
    echo "Pushing OBB to /sdcard/Android/obb/com.buusfury.remaster/$OBB_NAME..."
    adb shell mkdir -p /sdcard/Android/obb/com.buusfury.remaster
    adb push "$OBB_PATH" "/sdcard/Android/obb/com.buusfury.remaster/$OBB_NAME"
    SAVE_MAC="$HOME/Library/Application Support/buus-fury/save.eep"
    if [ -f "$SAVE_MAC" ]; then
        echo "Syncing MacBook save.eep into device app storage..."
        adb push "$SAVE_MAC" /data/local/tmp/buus_save.eep >/dev/null
        adb shell run-as com.buusfury.remaster cp /data/local/tmp/buus_save.eep files/save.eep || true
        adb shell rm -f /data/local/tmp/buus_save.eep || true
    fi
    echo "Launching Buu's Fury HD on device..."
    adb shell am start -n com.buusfury.remaster/.MainActivity
else
    echo "No ADB device attached. Build artifacts ready:"
    echo "  APK: $APK_PATH"
    echo "  OBB: $OBB_PATH"
fi
