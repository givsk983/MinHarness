#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"

echo "[1/3] Building release binary for Android ARM64 (aarch64-linux-android)..."
cargo build --release --target aarch64-linux-android

BIN="target/aarch64-linux-android/release/minharness"
ls -lh "$BIN"

if [[ "${1:-}" == "--push" ]]; then
  ADB="${ADB_PATH:-$HOME/Library/Android/sdk/platform-tools/adb}"
  echo "[2/3] Pushing binary to /data/local/tmp/minharness..."
  "$ADB" push "$BIN" /data/local/tmp/minharness
  "$ADB" shell chmod 755 /data/local/tmp/minharness
  echo "[3/3] Testing on-device observe..."
  "$ADB" shell "su -c '/data/local/tmp/minharness --transport local observe'"
fi
