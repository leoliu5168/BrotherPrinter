#!/usr/bin/env bash
# Builds SwiftPrint for Android (arm64) and signs it so that it can be installed directly.
#
#   scripts/build-apk.sh [output.apk]
#
# Needs Java 17+, Node 20+ and Rust. The Android SDK and NDK are installed when missing.
#   ANDROID_HOME          where they are, or should go          (default ~/Android/Sdk)
#   SWIFTPRINT_KEYSTORE   signing key, created when missing     (default ~/.android/swiftprint.keystore)
#   SWIFTPRINT_KEYPASS    its password                          (default android)
#   SWIFTPRINT_TARGET     processor of the phone                (default aarch64; the emulator has x86_64)
#   SWIFTPRINT_FEATURES   additional cargo features             (default none)
# Keep the key: Android only installs an update over the app when both were signed with the same one.
set -euo pipefail

NDK_VERSION=28.2.13676358
BUILD_TOOLS=36.0.0 # the version Gradle would fetch by itself
PLATFORM=android-36
CMDLINE_TOOLS=commandlinetools-linux-17093898_latest.zip
CMDLINE_TOOLS_SHA1=004febf4fc1c08a429c3a8bb9811ce5b48c69652

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
out=${1:-$root/target-app/SwiftPrint.apk}
[[ $out = /* ]] || out=$PWD/$out
export ANDROID_HOME=${ANDROID_HOME:-$HOME/Android/Sdk}
export ANDROID_SDK_ROOT=$ANDROID_HOME
export NDK_HOME=$ANDROID_HOME/ndk/$NDK_VERSION
export ANDROID_NDK_HOME=$NDK_HOME ANDROID_NDK_ROOT=$NDK_HOME
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$root/target-app}
keystore=${SWIFTPRINT_KEYSTORE:-$HOME/.android/swiftprint.keystore}
export SWIFTPRINT_KEYPASS=${SWIFTPRINT_KEYPASS:-android}
target=${SWIFTPRINT_TARGET:-aarch64}

step() { printf '\n== %s\n' "$*"; }
need() { command -v "$1" >/dev/null || { echo "missing: $1 ($2)" >&2; exit 1; }; }
need java "Java 17 or newer"
need keytool "part of the Java JDK"
need node "Node.js 20 or newer"
need cargo "https://rustup.rs"

step "Android SDK in $ANDROID_HOME"
wanted=("platform-tools" "platforms;$PLATFORM" "build-tools;$BUILD_TOOLS" "ndk;$NDK_VERSION")
missing=()
for package in "${wanted[@]}"; do
  [[ -f $ANDROID_HOME/${package//;//}/source.properties ]] || missing+=("$package")
done
if ((${#missing[@]})); then
  sdkmanager=$(command -v sdkmanager || true)
  for candidate in "$ANDROID_HOME"/cmdline-tools/*/bin/sdkmanager; do
    [[ -x $candidate ]] && sdkmanager=$candidate
  done
  if [[ -z $sdkmanager ]]; then
    need unzip "to unpack the Android tools"
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    curl -fL --retry 3 --no-progress-meter -o "$tmp/tools.zip" "https://dl.google.com/android/repository/$CMDLINE_TOOLS"
    echo "$CMDLINE_TOOLS_SHA1  $tmp/tools.zip" | sha1sum -c -
    unzip -q "$tmp/tools.zip" -d "$tmp"
    mkdir -p "$ANDROID_HOME/cmdline-tools"
    mv "$tmp/cmdline-tools" "$ANDROID_HOME/cmdline-tools/latest"
    sdkmanager=$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager
  fi
  echo "installing: ${missing[*]}"
  # `yes` dies of a closed pipe once every licence is accepted; that is not a failure.
  (yes || true) | "$sdkmanager" --sdk_root="$ANDROID_HOME" --licenses >/dev/null
  "$sdkmanager" --sdk_root="$ANDROID_HOME" --install "${missing[@]}" | grep -v '^\[' || true
  for package in "${missing[@]}"; do
    [[ -f $ANDROID_HOME/${package//;//}/source.properties ]] || { echo "could not install $package" >&2; exit 1; }
  done
fi
if command -v rustup >/dev/null; then
  grep -qx "$target-linux-android" < <(rustup target list --installed) || rustup target add "$target-linux-android"
fi

step "Android project"
cd "$root/app"
[[ -x node_modules/.bin/tauri ]] || npm ci --no-audit --no-fund
[[ -f src-tauri/gen/android/app/build.gradle.kts ]] || npx tauri android init --ci --skip-targets-install
node "$root/scripts/patch-android.mjs"

step "Building"
outputs=$root/app/src-tauri/gen/android/app/build/outputs/apk
rm -rf "$outputs"
npx tauri android build --ci --apk --target "$target" ${SWIFTPRINT_FEATURES:+--features "$SWIFTPRINT_FEATURES"}
unsigned=$(find "$outputs" -name '*release*.apk' -print -quit)
[[ -n $unsigned ]] || { echo "the build produced no APK" >&2; exit 1; }

step "Signing"
if [[ ! -f $keystore ]]; then
  mkdir -p "$(dirname "$keystore")"
  (umask 077 && keytool -genkeypair -keystore "$keystore" -storetype PKCS12 -alias swiftprint \
    -storepass:env SWIFTPRINT_KEYPASS -keypass:env SWIFTPRINT_KEYPASS \
    -keyalg RSA -keysize 3072 -validity 10950 -dname "CN=SwiftPrint")
  echo "new signing key: $keystore (keep it, updates need it)"
fi
tools=$ANDROID_HOME/build-tools/$BUILD_TOOLS
mkdir -p "$(dirname "$out")"
"$tools/zipalign" -f -P 16 4 "$unsigned" "$out.tmp"
"$tools/apksigner" sign --ks "$keystore" --ks-key-alias swiftprint --ks-pass env:SWIFTPRINT_KEYPASS --out "$out" "$out.tmp"
rm -f "$out.tmp" "$out.idsig"
"$tools/apksigner" verify --min-sdk-version 26 "$out"

step "Done"
"$tools/aapt2" dump badging "$out" | grep -E "^(package|sdkVersion|targetSdkVersion|minSdkVersion|native-code|application-label):"
printf '%s  %s MB\n' "$out" "$(du -m "$out" | cut -f1)"
