#!/usr/bin/env bash
# Builds everything that the test on the emulator needs, except the documents:
#
#   scripts/ci/android/build.sh <folder for the result> <folder with the documents>
#
#   app.apk      SwiftPrint as it is released, but for x86_64 and with a page that can be inspected
#   tester.apk   another app, which shares and prints the documents
#   printer-sim  the simulated printer
#   brdecode     turns a print job back into pictures; by the author of brlaser, not by us
# With app.apk there already, that one is kept.
set -euo pipefail

BRLASER=2a49e3287c70c254e7e3ac9dabe9d6a07218c3fa
BUILD_TOOLS=36.0.0
PLATFORM=android-36

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(cd "$here/../../.." && pwd)
out=$(mkdir -p "$1" && cd "$1" && pwd)
docs=$(cd "$2" && pwd)
export ANDROID_HOME=${ANDROID_HOME:-$HOME/Android/Sdk}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

if [[ ! -f $out/app.apk ]]; then
  SWIFTPRINT_TARGET=x86_64 SWIFTPRINT_FEATURES=tauri/devtools SWIFTPRINT_KEYSTORE=$tmp/app.keystore \
    "$root/scripts/build-apk.sh" "$out/app.apk"
fi

echo "== The other app"
tools=$ANDROID_HOME/build-tools/$BUILD_TOOLS
jar=$ANDROID_HOME/platforms/$PLATFORM/android.jar
if [[ ! -f $jar || ! -x $tools/d8 ]]; then
  "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" --install "platforms;$PLATFORM" "build-tools;$BUILD_TOOLS" >/dev/null
fi
mkdir -p "$tmp/classes" "$tmp/assets/docs"
cp "$docs"/* "$tmp/assets/docs/"
javac -nowarn --release 11 -classpath "$jar" -d "$tmp/classes" "$here"/tester/src/tw/swiftprint/tester/*.java
"$tools/d8" --lib "$jar" --min-api 26 --output "$tmp" "$tmp"/classes/tw/swiftprint/tester/*.class
"$tools/aapt2" link -o "$tmp/tester.zip" -I "$jar" --manifest "$here/tester/AndroidManifest.xml" -A "$tmp/assets"
(cd "$tmp" && zip -q tester.zip classes.dex)
"$tools/zipalign" -f 4 "$tmp/tester.zip" "$tmp/tester.apk"
keytool -genkeypair -keystore "$tmp/tester.keystore" -storepass android -keypass android -alias tester \
  -keyalg RSA -keysize 2048 -validity 30 -dname CN=Tester 2>/dev/null
"$tools/apksigner" sign --ks "$tmp/tester.keystore" --ks-pass pass:android --out "$out/tester.apk" "$tmp/tester.apk"
rm -f "$out/tester.apk.idsig"

echo "== The printer"
CARGO_TARGET_DIR=$root/target CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  cargo build --locked --release --manifest-path "$root/Cargo.toml" -p printer-sim
cp "$root/target/release/printer-sim" "$out/"
git clone -q --filter=blob:none --no-checkout https://github.com/pdewacht/brlaser "$tmp/brlaser"
git -C "$tmp/brlaser" checkout -q "$BRLASER"
g++ -O2 -std=c++11 -o "$out/brdecode" "$tmp/brlaser/src/brdecode.cc"
ls -l "$out"
