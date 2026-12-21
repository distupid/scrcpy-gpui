#!/usr/bin/env bash
# Reproducible build of helper.dex from Helper.java IconHelper.java.
#
# Downloads a pinned toolchain (Temurin JDK 17 + Google R8/D8 8.5.35 +
# Android platform 34 android.jar), verifies SHA-256 of every download,
# then compiles:
#   javac -source 8 -target 8 -bootclasspath android.jar Helper.java IconHelper.java
#   java -cp r8.jar com.android.tools.r8.D8 --min-api 21 --lib android.jar ...
#
# Toolchain cache dir: $ICON_HELPER_TOOLCHAIN, default
# ${XDG_CACHE_HOME:-$HOME/.cache}/scrcpy-gpui-icon-helper
# (Not /tmp: the unpacked JDK alone is ~300MB and /tmp may be a small tmpfs.)
# Re-running reuses the cache and overwrites ./helper.dex.
set -euo pipefail

cd "$(dirname "$0")"

JDK_URL="https://github.com/adoptium/temurin17-binaries/releases/download/jdk-17.0.21.1%2B2/OpenJDK17U-jdk_x64_linux_hotspot_17.0.21.1_2.tar.gz"
JDK_SHA256="0b0ac5eab6db6abaec68c9913bcddb31321e5da411c45073d520d9c125e6f7b4"
# Note: https://storage.googleapis.com/r8-releases/raw/main/r8.jar no longer
# exists (NoSuchKey); use a pinned release path instead.
R8_URL="https://storage.googleapis.com/r8-releases/raw/8.5.35/r8.jar"
R8_SHA256="cb112407ef132dfcb1e5e1a9d4e6fefa89807822e65a9ffbdbb68ee442985405"
PLATFORM_URL="https://dl.google.com/android/repository/platform-34-ext7_r03.zip"
PLATFORM_SHA256="16fdb74c55e59ae3ef52def135aec713508467bd56d7dabcd8c9be31fa8b20f3"

TC="${ICON_HELPER_TOOLCHAIN:-${XDG_CACHE_HOME:-$HOME/.cache}/scrcpy-gpui-icon-helper}"
mkdir -p "$TC"

fetch() { # url file sha256
    if [ ! -f "$TC/$2" ]; then
        echo "downloading $2"
        curl -fL -o "$TC/$2.tmp" "$1"
        mv "$TC/$2.tmp" "$TC/$2"
    fi
    echo "$3  $TC/$2" | sha256sum -c -
}

fetch "$JDK_URL" jdk.tar.gz "$JDK_SHA256"
fetch "$R8_URL" r8.jar "$R8_SHA256"
fetch "$PLATFORM_URL" platform.zip "$PLATFORM_SHA256"

if [ ! -x "$TC/jdk/bin/javac" ]; then
    mkdir -p "$TC/jdk"
    tar -xzf "$TC/jdk.tar.gz" -C "$TC/jdk" --strip-components=1
fi
if [ ! -f "$TC/platform/android-34/android.jar" ]; then
    mkdir -p "$TC/platform"
    (cd "$TC/platform" && "$TC/jdk/bin/jar" xf "$TC/platform.zip" android-34/android.jar)
fi

ANDROID_JAR="$TC/platform/android-34/android.jar"
"$TC/jdk/bin/java" -version
"$TC/jdk/bin/java" -cp "$TC/r8.jar" com.android.tools.r8.D8 --version

BUILD_DIR="$(mktemp -d)"
trap 'rm -rf "$BUILD_DIR"' EXIT
mkdir -p "$BUILD_DIR/classes"

# -bootclasspath android.jar (instead of -cp) so no host-JDK API can sneak
# in: everything referenced must exist on Android.
"$TC/jdk/bin/javac" -source 8 -target 8 \
    -bootclasspath "$ANDROID_JAR" \
    -d "$BUILD_DIR/classes" stubs/android/app/TaskStackListener.java Helper.java IconHelper.java

# --min-api 21 keeps the dex at version 035 (loadable on old devices);
# AdaptiveIconDrawable use is guarded by an SDK_INT >= 26 check in source.
"$TC/jdk/bin/java" -cp "$TC/r8.jar" com.android.tools.r8.D8 \
    --min-api 21 --lib "$ANDROID_JAR" \
    --output "$BUILD_DIR" \
    "$BUILD_DIR/classes/com/scrcpygpui/Helper.class" \
    "$BUILD_DIR/classes/com/scrcpygpui/Helper\$Events.class" \
    "$BUILD_DIR/classes/com/scrcpygpui/Helper\$Task.class" \
    "$BUILD_DIR/classes/com/scrcpygpui/IconHelper.class" \
    "$BUILD_DIR/classes/com/scrcpygpui/IconHelper\$Entry.class"

cp "$BUILD_DIR/classes.dex" helper.dex
ls -l helper.dex
sha256sum helper.dex
