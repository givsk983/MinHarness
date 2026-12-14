#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
SDK_DIR="${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}"

BUILD_TOOLS="${ANDROID_BUILD_TOOLS:-}"
if [[ -z "$BUILD_TOOLS" && -d "$SDK_DIR/build-tools" ]]; then
  while IFS= read -r ver; do
    [[ -n "$ver" ]] || continue
    cand="$SDK_DIR/build-tools/$ver"
    if [[ -x "$cand/aapt2" && -x "$cand/d8" && -x "$cand/zipalign" && -x "$cand/apksigner" ]]; then
      BUILD_TOOLS="$cand"
      break
    fi
  done < <(ls -1 "$SDK_DIR/build-tools" 2>/dev/null | grep -E '^(37|36)\.' | sort -Vr || true)
fi
if [[ -z "$BUILD_TOOLS" || ! -x "$BUILD_TOOLS/aapt2" || ! -x "$BUILD_TOOLS/d8" || ! -x "$BUILD_TOOLS/zipalign" || ! -x "$BUILD_TOOLS/apksigner" ]]; then
  echo "ERROR: Missing Android SDK build-tools (37.x or 36.x with aapt2/d8/zipalign/apksigner) under $SDK_DIR/build-tools" >&2
  exit 1
fi

PLATFORM_JAR="${ANDROID_PLATFORM_JAR:-}"
PLATFORM_API=""
if [[ -n "$PLATFORM_JAR" ]]; then
  PLATFORM_API="$(basename "$(dirname "$PLATFORM_JAR")" | sed -n 's/^android-//p')"
  PLATFORM_API="${PLATFORM_API:-custom}"
else
  for api in 37 36; do
    if [[ -f "$SDK_DIR/platforms/android-$api/android.jar" ]]; then
      PLATFORM_JAR="$SDK_DIR/platforms/android-$api/android.jar"
      PLATFORM_API="$api"
      break
    fi
  done
fi
if [[ -z "$PLATFORM_JAR" || ! -f "$PLATFORM_JAR" ]]; then
  echo "ERROR: Missing android-37 or android-36 android.jar under $SDK_DIR/platforms (API 36+ required)" >&2
  exit 1
fi
if [[ ! -x "${JAVA_HOME:-}/bin/javac" ]]; then
  JAVA_HOME="$ROOT_DIR/.tools/jdk17/Contents/Home"
fi
export JAVA_HOME
export PATH="$JAVA_HOME/bin:$HOME/.cargo/bin:$PATH"

if [[ "${CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS:-}" != *"max-page-size=16384"* ]]; then
  export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="${CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS:+$CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS }-C force-unwind-tables=no -C link-arg=-Wl,-z,max-page-size=16384 -C link-arg=-Wl,-z,common-page-size=16384 -C link-arg=-Wl,--gc-sections -C link-arg=-Wl,--icf=safe"
fi

# Android packed relocations are supported from API 23 (APK minSdk 29).
# Keep the executable uncompressed and directly mappable at 16 KiB.
if [[ "$CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS" != *"pack-dyn-relocs="* ]]; then
  export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="$CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS -C link-arg=-Wl,--pack-dyn-relocs=android"
fi

# Compact bundled SQLite3 flags for ARM64 Android binary size discipline
export CFLAGS_aarch64_linux_android="${CFLAGS_aarch64_linux_android:+$CFLAGS_aarch64_linux_android }-Oz -fno-unwind-tables -fno-asynchronous-unwind-tables -DSQLITE_OMIT_DEPRECATED -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_OMIT_UTF16 -DSQLITE_OMIT_SHARED_CACHE -DSQLITE_OMIT_JSON -DSQLITE_OMIT_COMPLETE -DSQLITE_OMIT_TCL_VARIABLE -DSQLITE_OMIT_EXPLAIN -DSQLITE_OMIT_PROGRESS_CALLBACK"

APP_DIR="$ROOT_DIR/android-app"
BUILD_DIR="$APP_DIR/build"
DIST_DIR="$ROOT_DIR/dist"
RUST_BIN="$ROOT_DIR/target/aarch64-linux-android/release/minharness"

if [[ "${1:-}" == "--rebuild-rust" ]]; then
  echo "[0/6] Rebuilding Rust ARM64 release binary..."
  (cd "$ROOT_DIR" && cargo build --locked --offline --release --target aarch64-linux-android)
fi

if [[ "${1:-}" != "--dex-only" && ! -f "$RUST_BIN" ]]; then
  echo "Missing Rust ARM64 binary at $RUST_BIN; building now..."
  (cd "$ROOT_DIR" && cargo build --locked --offline --release --target aarch64-linux-android)
fi

rm -rf "$BUILD_DIR"
mkdir -p "$ROOT_DIR/.tools" "$BUILD_DIR/res_flat" "$BUILD_DIR/gen" "$BUILD_DIR/classes" "$BUILD_DIR/dex" "$BUILD_DIR/apk_stage/lib/arm64-v8a" "$DIST_DIR"

echo "[1/6] Compiling Android resources with aapt2..."
"$BUILD_TOOLS/aapt2" compile --dir "$APP_DIR/res" -o "$BUILD_DIR/res_flat.zip"
AAPT_ASSETS_ARGS=()
if [[ -d "$APP_DIR/assets" ]]; then
  AAPT_ASSETS_ARGS=(-A "$APP_DIR/assets")
fi
"$BUILD_TOOLS/aapt2" link \
  -I "$PLATFORM_JAR" \
  --manifest "$APP_DIR/AndroidManifest.xml" \
  ${AAPT_ASSETS_ARGS[@]+"${AAPT_ASSETS_ARGS[@]}"} \
  --java "$BUILD_DIR/gen" \
  -o "$BUILD_DIR/base.apk" \
  "$BUILD_DIR/res_flat.zip"

XPOSED_STUB_JAR="$ROOT_DIR/.tools/xposed-api-82.jar"
if [[ ! -f "$XPOSED_STUB_JAR" ]]; then
  echo "Building compileOnly Xposed API 82 stub jar..."
  XP_TMP="$(mktemp -d)"
  mkdir -p "$XP_TMP/src/de/robv/android/xposed/callbacks" "$XP_TMP/src/android/content/res" "$XP_TMP/classes"
  cat > "$XP_TMP/src/de/robv/android/xposed/IXposedMod.java" <<'JAVA'
package de.robv.android.xposed;
public interface IXposedMod {}
JAVA
  cat > "$XP_TMP/src/de/robv/android/xposed/callbacks/XCallback.java" <<'JAVA'
package de.robv.android.xposed.callbacks;
import android.os.Bundle;
public abstract class XCallback implements Comparable<XCallback> {
    public static final int PRIORITY_DEFAULT = 50;
    public final int priority;
    protected XCallback() { this.priority = PRIORITY_DEFAULT; }
    protected XCallback(int p) { this.priority = p; }
    @Override public int compareTo(XCallback o) { return Integer.compare(o.priority, this.priority); }
    public static class Param {
        public final Object[] callbacks = null;
        private Bundle extra;
        public synchronized Bundle getExtra() { if (extra == null) extra = new Bundle(); return extra; }
    }
}
JAVA
  cat > "$XP_TMP/src/de/robv/android/xposed/callbacks/XC_LoadPackage.java" <<'JAVA'
package de.robv.android.xposed.callbacks;
import android.content.pm.ApplicationInfo;
public abstract class XC_LoadPackage extends XCallback {
    public static final class LoadPackageParam extends XCallback.Param {
        public String packageName;
        public String processName;
        public ClassLoader classLoader;
        public ApplicationInfo appInfo;
        public boolean isFirstApplication;
    }
}
JAVA
  cat > "$XP_TMP/src/de/robv/android/xposed/IXposedHookLoadPackage.java" <<'JAVA'
package de.robv.android.xposed;
import de.robv.android.xposed.callbacks.XC_LoadPackage;
public interface IXposedHookLoadPackage extends IXposedMod {
    void handleLoadPackage(XC_LoadPackage.LoadPackageParam lpparam) throws Throwable;
}
JAVA
  cat > "$XP_TMP/src/de/robv/android/xposed/XC_MethodHook.java" <<'JAVA'
package de.robv.android.xposed;
import de.robv.android.xposed.callbacks.XCallback;
import java.lang.reflect.Member;
public abstract class XC_MethodHook extends XCallback {
    public XC_MethodHook() { super(); }
    public XC_MethodHook(int p) { super(p); }
    protected void beforeHookedMethod(MethodHookParam param) throws Throwable {}
    protected void afterHookedMethod(MethodHookParam param) throws Throwable {}
    public static final class MethodHookParam extends XCallback.Param {
        public Member method;
        public Object thisObject;
        public Object[] args;
        public Object getResult() { return null; }
        public void setResult(Object r) {}
        public Throwable getThrowable() { return null; }
        public boolean hasThrowable() { return false; }
        public void setThrowable(Throwable t) {}
    }
    public final class Unhook {
        public Member getHookedMethod() { return null; }
        public void unhook() {}
    }
}
JAVA
  cat > "$XP_TMP/src/de/robv/android/xposed/XposedBridge.java" <<'JAVA'
package de.robv.android.xposed;
import java.lang.reflect.Member;
import java.util.Collections;
import java.util.Set;
public final class XposedBridge {
    private XposedBridge() {}
    public static void log(String text) {}
    public static void log(Throwable t) {}
    public static XC_MethodHook.Unhook hookMethod(Member m, XC_MethodHook cb) { return null; }
    public static Set<XC_MethodHook.Unhook> hookAllMethods(Class<?> c, String n, XC_MethodHook cb) { return Collections.emptySet(); }
    public static Set<XC_MethodHook.Unhook> hookAllConstructors(Class<?> c, XC_MethodHook cb) { return Collections.emptySet(); }
}
JAVA
  cat > "$XP_TMP/src/de/robv/android/xposed/XposedHelpers.java" <<'JAVA'
package de.robv.android.xposed;
public final class XposedHelpers {
    private XposedHelpers() {}
    public static Class<?> findClassIfExists(String c, ClassLoader cl) { return null; }
    public static XC_MethodHook.Unhook findAndHookMethod(Class<?> c, String m, Object... args) { return null; }
}
JAVA
  cat > "$XP_TMP/src/de/robv/android/xposed/XSharedPreferences.java" <<'JAVA'
package de.robv.android.xposed;
public final class XSharedPreferences {
    public XSharedPreferences(String pkg, String name) {}
    public void reload() {}
    public String getString(String k, String d) { return d; }
}
JAVA
  find "$XP_TMP/src" -name "*.java" > "$XP_TMP/sources.txt"
  "$JAVA_HOME/bin/javac" --release 8 -classpath "$PLATFORM_JAR" -d "$XP_TMP/classes" @"$XP_TMP/sources.txt"
  "$JAVA_HOME/bin/jar" cf "$XPOSED_STUB_JAR" -C "$XP_TMP/classes" .
  rm -rf "$XP_TMP"
fi

echo "[1.5/6] Building un-rewritten Xposed shim DEX for obfuscated LSPosed dynamic scripts..."
SHIM_TMP="$BUILD_DIR/pilot-shim"
rm -rf "$SHIM_TMP"
mkdir -p "$SHIM_TMP/classes" "$SHIM_TMP/dex" "$BUILD_DIR/gen/com/minharness/app/pilot"
(
  cd "$ROOT_DIR"
  find android-app/pilot-shim-src -name "*.java" > "$SHIM_TMP/sources.txt"
  "$JAVA_HOME/bin/javac" --release 8 -classpath "$PLATFORM_JAR" -d "$SHIM_TMP/classes" @"$SHIM_TMP/sources.txt"
)
(
  cd "$SHIM_TMP/classes"
  find . -name "*.class" -print0 | xargs -0 "$BUILD_TOOLS/d8" \
    --min-api 29 \
    --lib "$PLATFORM_JAR" \
    --output "$SHIM_TMP/dex"
)
python3 - "$SHIM_TMP/dex/classes.dex" "$BUILD_DIR/gen/com/minharness/app/pilot/PilotShimDex.java" <<'PY'
import base64, sys
dex_path, out_java = sys.argv[1], sys.argv[2]
with open(dex_path, "rb") as f:
    b64 = base64.b64encode(f.read()).decode("ascii")
chunks = [b64[i:i+1600] for i in range(0, len(b64), 1600)]
with open(out_java, "w", encoding="utf-8") as out:
    out.write("package com.minharness.app.pilot;\n\n")
    out.write("import android.util.Base64;\n\n")
    out.write("public final class PilotShimDex {\n")
    out.write("    private static final String[] CHUNKS = {\n")
    for idx, ch in enumerate(chunks):
        comma = "," if idx + 1 < len(chunks) else ""
        out.write(f'        "{ch}"{comma}\n')
    out.write("    };\n\n")
    out.write("    public static byte[] getDexBytes() {\n")
    out.write("        StringBuilder sb = new StringBuilder();\n")
    out.write("        for (String c : CHUNKS) sb.append(c);\n")
    out.write("        return Base64.decode(sb.toString(), Base64.DEFAULT);\n")
    out.write("    }\n")
    out.write("}\n")
PY

echo "[2/6] Compiling Java sources against Android API ${PLATFORM_API} (targetSdk 37)..."
(
  cd "$ROOT_DIR"
  find android-app/src android-app/build/gen -name "*.java" > android-app/build/sources.txt
  "$JAVA_HOME/bin/javac" \
    --release 11 \
    -classpath "$PLATFORM_JAR:$XPOSED_STUB_JAR" \
    -d android-app/build/classes \
    @android-app/build/sources.txt
)

echo "[3/6] Converting bytecode to DEX with d8..."
(
  cd "$BUILD_DIR/classes"
  find . -name "*.class" -print0 | xargs -0 "$BUILD_TOOLS/d8" \
    --min-api 29 \
    --lib "$PLATFORM_JAR" \
    --lib "$XPOSED_STUB_JAR" \
    --output "$BUILD_DIR/dex"
)

test -s "$BUILD_DIR/dex/classes.dex"
if [[ "${1:-}" == "--dex-only" ]]; then
  exit 0
fi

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

echo "[5/6] Zipaligning APK (16 KB .so page alignment)..."
"$BUILD_TOOLS/zipalign" -f -P 16 4 "$BUILD_DIR/unaligned.apk" "$BUILD_DIR/aligned.apk"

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

"$BUILD_TOOLS/zipalign" -c -P 16 4 "$OUT_APK"

"$BUILD_TOOLS/apksigner" verify --verbose "$OUT_APK"
size=$(wc -c < "$OUT_APK")
if (( size > 7864320 )); then
  echo "APK exceeds 7.5 MiB ($size bytes)" >&2
  exit 1
fi
ls -lh "$OUT_APK"
echo "APK built successfully: $OUT_APK"
