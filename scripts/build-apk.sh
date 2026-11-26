#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
SDK_DIR="${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}"
BUILD_TOOLS="$SDK_DIR/build-tools/36.0.0"
PLATFORM_JAR="$SDK_DIR/platforms/android-36/android.jar"
if [[ ! -x "${JAVA_HOME:-}/bin/javac" ]]; then
  JAVA_HOME="$ROOT_DIR/.tools/jdk17/Contents/Home"
fi
export JAVA_HOME
export PATH="$JAVA_HOME/bin:$HOME/.cargo/bin:$PATH"

APP_DIR="$ROOT_DIR/android-app"
BUILD_DIR="$APP_DIR/build"
DIST_DIR="$ROOT_DIR/dist"
RUST_BIN="$ROOT_DIR/target/aarch64-linux-android/release/minharness"

if [[ "${1:-}" == "--rebuild-rust" ]]; then
  echo "[0/6] Rebuilding Rust ARM64 release binary..."
  (cd "$ROOT_DIR" && cargo build --offline --release --target aarch64-linux-android)
fi

if [[ ! -f "$RUST_BIN" ]]; then
  echo "Missing Rust ARM64 binary at $RUST_BIN; building now..."
  (cd "$ROOT_DIR" && cargo build --offline --release --target aarch64-linux-android)
fi

rm -rf "$BUILD_DIR"
mkdir -p "$BUILD_DIR/res_flat" "$BUILD_DIR/gen" "$BUILD_DIR/classes" "$BUILD_DIR/dex" "$BUILD_DIR/apk_stage/lib/arm64-v8a" "$DIST_DIR"

echo "[1/6] Compiling Android resources with aapt2..."
"$BUILD_TOOLS/aapt2" compile --dir "$APP_DIR/res" -o "$BUILD_DIR/res_flat.zip"
"$BUILD_TOOLS/aapt2" link \
  -I "$PLATFORM_JAR" \
  --manifest "$APP_DIR/AndroidManifest.xml" \
  --java "$BUILD_DIR/gen" \
  -o "$BUILD_DIR/base.apk" \
  "$BUILD_DIR/res_flat.zip"

echo "[2/6] Compiling Java sources against Android 16 (API 36)..."
(
  cd "$ROOT_DIR"
  find android-app/src android-app/build/gen -name "*.java" > android-app/build/sources.txt
  "$JAVA_HOME/bin/javac" \
    --release 11 \
    -classpath "$PLATFORM_JAR" \
    -d android-app/build/classes \
    @android-app/build/sources.txt
)

echo "[3/6] Converting bytecode to DEX with d8..."
(
  cd "$BUILD_DIR/classes"
  find . -name "*.class" -print0 | xargs -0 "$BUILD_TOOLS/d8" \
    --min-api 29 \
    --lib "$PLATFORM_JAR" \
    --output "$BUILD_DIR/dex"
)

echo "[4/6] Bundling classes.dex + Rust ARM64 libminharness.so into APK..."
cp "$BUILD_DIR/base.apk" "$BUILD_DIR/unaligned.apk"
cp "$BUILD_DIR/dex/classes.dex" "$BUILD_DIR/apk_stage/classes.dex"
cp "$RUST_BIN" "$BUILD_DIR/apk_stage/lib/arm64-v8a/libminharness.so"
(
  cd "$BUILD_DIR/apk_stage"
  zip -q -u "$BUILD_DIR/unaligned.apk" classes.dex
  # Store libminharness.so uncompressed & page-aligned for fast native extraction/execution
  zip -q -u -0 "$BUILD_DIR/unaligned.apk" lib/arm64-v8a/libminharness.so
)

echo "[5/6] Zipaligning APK..."
"$BUILD_TOOLS/zipalign" -f -p 4 "$BUILD_DIR/unaligned.apk" "$BUILD_DIR/aligned.apk"

KEYSTORE="$ROOT_DIR/.tools/minharness-debug.keystore"
if [[ ! -f "$KEYSTORE" ]]; then
  echo "Generating local debug signing keystore..."
  "$JAVA_HOME/bin/keytool" -genkeypair -v \
    -keystore "$KEYSTORE" \
    -storepass android -keypass android \
    -alias minharness \
    -keyalg RSA -keysize 2048 -validity 10000 \
    -dname "CN=MinHarness,OU=Dev,O=MinHarness,L=Local,ST=Local,C=CN" >/dev/null 2>&1
fi

echo "[6/6] Signing APK with apksigner..."
OUT_APK="$DIST_DIR/MinHarness.apk"
"$BUILD_TOOLS/apksigner" sign \
  --ks "$KEYSTORE" \
  --ks-pass pass:android \
  --key-pass pass:android \
  --ks-key-alias minharness \
  --out "$OUT_APK" \
  "$BUILD_DIR/aligned.apk"

ls -lh "$OUT_APK"
echo "APK built successfully: $OUT_APK"
