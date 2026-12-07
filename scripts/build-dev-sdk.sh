#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
SDK_DIR="${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}"
BUILD_TOOLS="${ANDROID_BUILD_TOOLS:-}"
if [[ -z "$BUILD_TOOLS" && -d "$SDK_DIR/build-tools" ]]; then
  while IFS= read -r ver; do
    [[ -n "$ver" ]] || continue
    cand="$SDK_DIR/build-tools/$ver"
    if [[ -f "$cand/lib/d8.jar" && -f "$cand/lib/apksigner.jar" && -f "$cand/core-lambda-stubs.jar" ]]; then
      BUILD_TOOLS="$cand"
      break
    fi
  done < <(ls -1 "$SDK_DIR/build-tools" 2>/dev/null | grep -E '^(37|36|35)\.' | sort -Vr || true)
fi
if [[ -z "$BUILD_TOOLS" ]]; then
  echo "ERROR: Missing Android SDK build-tools (37.x, 36.x, or 35.x) under $SDK_DIR/build-tools" >&2
  exit 1
fi

PLATFORM_JAR="${ANDROID_PLATFORM_JAR:-}"
if [[ -z "$PLATFORM_JAR" ]]; then
  for api in 37 36 35; do
    if [[ -f "$SDK_DIR/platforms/android-$api/android.jar" ]]; then
      PLATFORM_JAR="$SDK_DIR/platforms/android-$api/android.jar"
      break
    fi
  done
fi
if [[ -z "$PLATFORM_JAR" || ! -f "$PLATFORM_JAR" ]]; then
  echo "ERROR: Missing android.jar (37, 36, or 35) under $SDK_DIR/platforms" >&2
  exit 1
fi

if [[ ! -x "${JAVA_HOME:-}/bin/java" ]]; then
  JAVA_HOME="$ROOT_DIR/.tools/jdk17/Contents/Home"
fi
export JAVA_HOME
export PATH="$JAVA_HOME/bin:$PATH"

ECJ_JAR=""
AAPT2_BIN=""
DEX_VERIFY_ONLY=0
DO_PUSH=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --ecj)
      ECJ_JAR="${2:-}"
      shift 2
      ;;
    --aapt2)
      AAPT2_BIN="${2:-}"
      shift 2
      ;;
    --dex-verify-only)
      DEX_VERIFY_ONLY=1
      shift
      ;;
    --push)
      DO_PUSH=1
      shift
      ;;
    -h|--help)
      cat <<'EOF'
Usage: scripts/build-dev-sdk.sh [OPTIONS]

Packages the Method A on-device Android build SDK (dist/minharness-dev-sdk-arm64.tar.gz & .zip).

Options:
  --ecj <path>          Path to ecj.jar (auto-downloads org.eclipse.jdt:ecj:3.33.0 if omitted)
  --aapt2 <path>        Path to ARM64 Bionic aapt2 binary (downloads/guides if omitted)
  --dex-verify-only     Offline check: convert host d8.jar & apksigner.jar into /tmp/mh-dev-sdk-verify
  --push                Push staged SDK to /data/local/tmp/mh-sdk/ via ADB and run smoke test
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

D8_JAR="$BUILD_TOOLS/lib/d8.jar"
APKSIGNER_JAR="$BUILD_TOOLS/lib/apksigner.jar"
LAMBDA_STUBS="$BUILD_TOOLS/core-lambda-stubs.jar"
KEYSTORE="$ROOT_DIR/.tools/minharness-debug.keystore"
CACHE_DIR="$ROOT_DIR/.tools/dev-sdk-cache"

if [[ ! -f "$D8_JAR" || ! -f "$APKSIGNER_JAR" || ! -f "$LAMBDA_STUBS" ]]; then
  echo "ERROR: Missing d8.jar / apksigner.jar / core-lambda-stubs.jar in $BUILD_TOOLS" >&2
  exit 1
fi

convert_jar_to_art_dex() {
  local in_jar="$1"
  local out_jar="$2"
  local label="$3"
  shift 3
  local extra_jars=("$@")
  mkdir -p "$(dirname "$out_jar")"
  local out_abs
  out_abs="$(cd "$(dirname "$out_jar")" && pwd)/$(basename "$out_jar")"
  rm -f "$out_abs"
  echo "  -> Dexing $label ($(ls -lh "$in_jar" | awk '{print $5}')) -> $out_abs"
  "$JAVA_HOME/bin/java" -Xmx1024m -cp "$D8_JAR" com.android.tools.r8.D8 \
    --min-api 29 \
    --release \
    --lib "$JAVA_HOME" \
    --output "$out_abs" \
    "$in_jar" ${extra_jars[@]+"${extra_jars[@]}"}
  local res_tmp
  res_tmp="$(mktemp -d)"
  unzip -q "$in_jar" -d "$res_tmp" -x '*.class' 'META-INF/*.SF' 'META-INF/*.RSA' 'META-INF/*.DSA' 'META-INF/*.EC' 'META-INF/MANIFEST.MF' 'META-INF/eclipse.inf' 2>/dev/null || true
  if [[ -n "$(find "$res_tmp" -type f -print -quit 2>/dev/null)" ]]; then
    (cd "$res_tmp" && zip -qr "$out_abs" .)
  fi
  rm -rf "$res_tmp"
  local dex_count
  dex_count=$(unzip -l "$out_abs" | grep -cE 'classes[0-9]*\.dex$' || true)
  local out_sz
  out_sz=$(ls -lh "$out_abs" | awk '{print $5}')
  echo "     OK: $out_sz ($dex_count dex file(s) + Java resources)"
}

build_xposed_api_stub_jar() {
  local out_jar="$1"
  local xp_tmp
  xp_tmp="$(mktemp -d)"
  mkdir -p "$xp_tmp/src/de/robv/android/xposed/callbacks" \
    "$xp_tmp/src/android/content/res" \
    "$xp_tmp/classes"

  cat > "$xp_tmp/src/android/content/res/XResources.java" <<'JAVA'
package android.content.res;

import android.util.DisplayMetrics;

public class XResources extends Resources {
    public XResources(AssetManager assets, DisplayMetrics metrics, Configuration config) {
        super(assets, metrics, config);
    }
    public static void setSystemWideReplacement(String pkg, String type, String name, Object replacement) {}
    public static void setSystemWideReplacement(int id, Object replacement) {}
    public void setReplacement(String pkg, String type, String name, Object replacement) {}
    public void setReplacement(int id, Object replacement) {}
    public String getPackageName() { return ""; }
}
JAVA

  cat > "$xp_tmp/src/de/robv/android/xposed/IXposedMod.java" <<'JAVA'
package de.robv.android.xposed;

public interface IXposedMod {}
JAVA

  cat > "$xp_tmp/src/de/robv/android/xposed/callbacks/XCallback.java" <<'JAVA'
package de.robv.android.xposed.callbacks;

import android.os.Bundle;

public abstract class XCallback implements Comparable<XCallback> {
    public static final int PRIORITY_DEFAULT = 50;
    public static final int PRIORITY_LOWEST = -10000;
    public static final int PRIORITY_HIGHEST = 10000;
    public final int priority;

    protected XCallback() { this.priority = PRIORITY_DEFAULT; }
    protected XCallback(int priority) { this.priority = priority; }

    @Override
    public int compareTo(XCallback other) {
        if (this == other) return 0;
        return Integer.compare(other.priority, this.priority);
    }

    public static class Param {
        public final Object[] callbacks;
        private Bundle extra;
        protected Param() { this.callbacks = null; }
        public synchronized Bundle getExtra() {
            if (extra == null) extra = new Bundle();
            return extra;
        }
        public Object getObjectExtra(String key) { return getExtra().getSerializable(key); }
        public void setObjectExtra(String key, Object o) {
            if (o instanceof java.io.Serializable) getExtra().putSerializable(key, (java.io.Serializable) o);
        }
    }
}
JAVA

  cat > "$xp_tmp/src/de/robv/android/xposed/callbacks/XC_LoadPackage.java" <<'JAVA'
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

    public void handleLoadPackage(LoadPackageParam lpparam) throws Throwable {}
}
JAVA

  cat > "$xp_tmp/src/de/robv/android/xposed/callbacks/XC_InitPackageResources.java" <<'JAVA'
package de.robv.android.xposed.callbacks;

import android.content.res.XResources;

public abstract class XC_InitPackageResources extends XCallback {
    public static final class InitPackageResourcesParam extends XCallback.Param {
        public String packageName;
        public XResources res;
    }

    public void handleInitPackageResources(InitPackageResourcesParam resparam) throws Throwable {}
}
JAVA

  cat > "$xp_tmp/src/de/robv/android/xposed/IXposedHookLoadPackage.java" <<'JAVA'
package de.robv.android.xposed;

import de.robv.android.xposed.callbacks.XC_LoadPackage;

public interface IXposedHookLoadPackage extends IXposedMod {
    void handleLoadPackage(XC_LoadPackage.LoadPackageParam lpparam) throws Throwable;
}
JAVA

  cat > "$xp_tmp/src/de/robv/android/xposed/IXposedHookZygoteInit.java" <<'JAVA'
package de.robv.android.xposed;

public interface IXposedHookZygoteInit extends IXposedMod {
    final class StartupParam {
        public String modulePath;
        public boolean startsSystemServer;
    }
    void initZygote(StartupParam startupParam) throws Throwable;
}
JAVA

  cat > "$xp_tmp/src/de/robv/android/xposed/IXposedHookInitPackageResources.java" <<'JAVA'
package de.robv.android.xposed;

import de.robv.android.xposed.callbacks.XC_InitPackageResources;

public interface IXposedHookInitPackageResources extends IXposedMod {
    void handleInitPackageResources(XC_InitPackageResources.InitPackageResourcesParam resparam) throws Throwable;
}
JAVA

  cat > "$xp_tmp/src/de/robv/android/xposed/XC_MethodHook.java" <<'JAVA'
package de.robv.android.xposed;

import de.robv.android.xposed.callbacks.XCallback;
import java.lang.reflect.Member;

public abstract class XC_MethodHook extends XCallback {
    public XC_MethodHook() { super(); }
    public XC_MethodHook(int priority) { super(priority); }

    protected void beforeHookedMethod(MethodHookParam param) throws Throwable {}
    protected void afterHookedMethod(MethodHookParam param) throws Throwable {}

    public static final class MethodHookParam extends XCallback.Param {
        public Member method;
        public Object thisObject;
        public Object[] args;
        public Object getResult() { return null; }
        public void setResult(Object result) {}
        public Throwable getThrowable() { return null; }
        public boolean hasThrowable() { return false; }
        public void setThrowable(Throwable throwable) {}
        public Object getResultOrThrowable() throws Throwable { return null; }
    }

    public final class Unhook {
        public Member getHookedMethod() { return null; }
        public XC_MethodHook getCallback() { return XC_MethodHook.this; }
        public void unhook() {}
    }
}
JAVA

  cat > "$xp_tmp/src/de/robv/android/xposed/XC_MethodReplacement.java" <<'JAVA'
package de.robv.android.xposed;

public abstract class XC_MethodReplacement extends XC_MethodHook {
    public static final XC_MethodReplacement DO_NOTHING = new XC_MethodReplacement(PRIORITY_HIGHEST * 2) {
        @Override
        protected Object replaceHookedMethod(MethodHookParam param) throws Throwable {
            return null;
        }
    };

    public XC_MethodReplacement() { super(); }
    public XC_MethodReplacement(int priority) { super(priority); }

    @Override
    protected final void beforeHookedMethod(MethodHookParam param) throws Throwable {
        Object r = replaceHookedMethod(param);
        param.setResult(r);
    }

    @Override
    protected final void afterHookedMethod(MethodHookParam param) throws Throwable {}

    protected abstract Object replaceHookedMethod(MethodHookParam param) throws Throwable;

    public static XC_MethodReplacement returnConstant(final Object result) {
        return returnConstant(PRIORITY_DEFAULT, result);
    }

    public static XC_MethodReplacement returnConstant(int priority, final Object result) {
        return new XC_MethodReplacement(priority) {
            @Override
            protected Object replaceHookedMethod(MethodHookParam param) throws Throwable {
                return result;
            }
        };
    }
}
JAVA

  cat > "$xp_tmp/src/de/robv/android/xposed/XposedBridge.java" <<'JAVA'
package de.robv.android.xposed;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Member;
import java.util.Collections;
import java.util.Set;

public final class XposedBridge {
    public static final ClassLoader BOOTCLASSLOADER = ClassLoader.getSystemClassLoader();
    public static int XPOSED_BRIDGE_VERSION = 82;

    private XposedBridge() {}

    public static int getXposedVersion() { return 82; }
    public static void log(String text) {}
    public static void log(Throwable t) {}
    public static XC_MethodHook.Unhook hookMethod(Member hookMethod, XC_MethodHook callback) { return null; }
    public static void unhookMethod(Member hookMethod, XC_MethodHook callback) {}
    public static Set<XC_MethodHook.Unhook> hookAllMethods(Class<?> hookClass, String methodName, XC_MethodHook callback) {
        return Collections.emptySet();
    }
    public static Set<XC_MethodHook.Unhook> hookAllConstructors(Class<?> hookClass, XC_MethodHook callback) {
        return Collections.emptySet();
    }
    public static Object invokeOriginalMethod(Member method, Object thisObject, Object[] args)
        throws NullPointerException, IllegalAccessException, IllegalArgumentException, InvocationTargetException {
        return null;
    }
}
JAVA

  cat > "$xp_tmp/src/de/robv/android/xposed/XposedHelpers.java" <<'JAVA'
package de.robv.android.xposed;

import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.lang.reflect.Method;

public final class XposedHelpers {
    private XposedHelpers() {}

    public static final class ClassNotFoundError extends Error {
        public ClassNotFoundError(Throwable cause) { super(cause); }
        public ClassNotFoundError(String detailMessage, Throwable cause) { super(detailMessage, cause); }
    }

    public static final class InvocationTargetError extends Error {
        public InvocationTargetError(Throwable cause) { super(cause); }
    }

    public static Class<?> findClass(String className, ClassLoader classLoader) { return null; }
    public static Class<?> findClassIfExists(String className, ClassLoader classLoader) { return null; }

    public static Field findField(Class<?> clazz, String fieldName) { return null; }
    public static Field findFieldIfExists(Class<?> clazz, String fieldName) { return null; }
    public static Field findFirstFieldByExactType(Class<?> clazz, Class<?> type) { return null; }

    public static Method findMethodExact(Class<?> clazz, String methodName, Object... parameterTypes) { return null; }
    public static Method findMethodExact(String className, ClassLoader classLoader, String methodName, Object... parameterTypes) { return null; }
    public static Method findMethodExactIfExists(Class<?> clazz, String methodName, Object... parameterTypes) { return null; }
    public static Method findMethodExactIfExists(String className, ClassLoader classLoader, String methodName, Object... parameterTypes) { return null; }
    public static Method findMethodBestMatch(Class<?> clazz, String methodName, Class<?>... parameterTypes) { return null; }
    public static Method findMethodBestMatch(Class<?> clazz, String methodName, Object... args) { return null; }

    public static Constructor<?> findConstructorExact(Class<?> clazz, Object... parameterTypes) { return null; }
    public static Constructor<?> findConstructorExact(String className, ClassLoader classLoader, Object... parameterTypes) { return null; }
    public static Constructor<?> findConstructorBestMatch(Class<?> clazz, Object... args) { return null; }

    public static XC_MethodHook.Unhook findAndHookMethod(Class<?> clazz, String methodName, Object... parameterTypesAndCallback) { return null; }
    public static XC_MethodHook.Unhook findAndHookMethod(String className, ClassLoader classLoader, String methodName, Object... parameterTypesAndCallback) { return null; }
    public static XC_MethodHook.Unhook findAndHookConstructor(Class<?> clazz, Object... parameterTypesAndCallback) { return null; }
    public static XC_MethodHook.Unhook findAndHookConstructor(String className, ClassLoader classLoader, Object... parameterTypesAndCallback) { return null; }

    public static void setObjectField(Object obj, String fieldName, Object value) {}
    public static void setBooleanField(Object obj, String fieldName, boolean value) {}
    public static void setByteField(Object obj, String fieldName, byte value) {}
    public static void setCharField(Object obj, String fieldName, char value) {}
    public static void setShortField(Object obj, String fieldName, short value) {}
    public static void setIntField(Object obj, String fieldName, int value) {}
    public static void setLongField(Object obj, String fieldName, long value) {}
    public static void setFloatField(Object obj, String fieldName, float value) {}
    public static void setDoubleField(Object obj, String fieldName, double value) {}

    public static Object getObjectField(Object obj, String fieldName) { return null; }
    public static boolean getBooleanField(Object obj, String fieldName) { return false; }
    public static byte getByteField(Object obj, String fieldName) { return 0; }
    public static char getCharField(Object obj, String fieldName) { return 0; }
    public static short getShortField(Object obj, String fieldName) { return 0; }
    public static int getIntField(Object obj, String fieldName) { return 0; }
    public static long getLongField(Object obj, String fieldName) { return 0L; }
    public static float getFloatField(Object obj, String fieldName) { return 0f; }
    public static double getDoubleField(Object obj, String fieldName) { return 0d; }

    public static void setStaticObjectField(Class<?> clazz, String fieldName, Object value) {}
    public static void setStaticBooleanField(Class<?> clazz, String fieldName, boolean value) {}
    public static void setStaticIntField(Class<?> clazz, String fieldName, int value) {}
    public static void setStaticLongField(Class<?> clazz, String fieldName, long value) {}
    public static Object getStaticObjectField(Class<?> clazz, String fieldName) { return null; }
    public static boolean getStaticBooleanField(Class<?> clazz, String fieldName) { return false; }
    public static int getStaticIntField(Class<?> clazz, String fieldName) { return 0; }
    public static long getStaticLongField(Class<?> clazz, String fieldName) { return 0L; }

    public static Object callMethod(Object obj, String methodName, Object... args) { return null; }
    public static Object callMethod(Object obj, String methodName, Class<?>[] parameterTypes, Object... args) { return null; }
    public static Object callStaticMethod(Class<?> clazz, String methodName, Object... args) { return null; }
    public static Object callStaticMethod(Class<?> clazz, String methodName, Class<?>[] parameterTypes, Object... args) { return null; }
    public static Object newInstance(Class<?> clazz, Object... args) { return null; }
    public static Object newInstance(Class<?> clazz, Class<?>[] parameterTypes, Object... args) { return null; }

    public static Object setAdditionalInstanceField(Object obj, String key, Object value) { return null; }
    public static Object getAdditionalInstanceField(Object obj, String key) { return null; }
    public static Object removeAdditionalInstanceField(Object obj, String key) { return null; }
    public static Object setAdditionalStaticField(Object obj, String key, Object value) { return null; }
    public static Object getAdditionalStaticField(Object obj, String key) { return null; }
    public static Object removeAdditionalStaticField(Object obj, String key) { return null; }
    public static Object setAdditionalStaticField(Class<?> clazz, String key, Object value) { return null; }
    public static Object getAdditionalStaticField(Class<?> clazz, String key) { return null; }
    public static Object removeAdditionalStaticField(Class<?> clazz, String key) { return null; }

    public static Class<?>[] getParameterTypes(Object... args) { return new Class<?>[0]; }
    public static String getMD5Sum(String file) throws java.io.IOException { return ""; }
}
JAVA

  cat > "$xp_tmp/src/de/robv/android/xposed/XSharedPreferences.java" <<'JAVA'
package de.robv.android.xposed;

import android.content.SharedPreferences;
import java.io.File;
import java.util.Collections;
import java.util.Map;
import java.util.Set;

public final class XSharedPreferences implements SharedPreferences {
    public XSharedPreferences(File prefFile) {}
    public XSharedPreferences(String packageName) {}
    public XSharedPreferences(String packageName, String prefFileName) {}
    public void reload() {}
    public boolean hasFileChanged() { return false; }
    public File getFile() { return null; }
    public boolean makeWorldReadable() { return false; }
    @Override public Map<String, ?> getAll() { return Collections.emptyMap(); }
    @Override public String getString(String key, String defValue) { return defValue; }
    @Override public Set<String> getStringSet(String key, Set<String> defValues) { return defValues; }
    @Override public int getInt(String key, int defValue) { return defValue; }
    @Override public long getLong(String key, long defValue) { return defValue; }
    @Override public float getFloat(String key, float defValue) { return defValue; }
    @Override public boolean getBoolean(String key, boolean defValue) { return defValue; }
    @Override public boolean contains(String key) { return false; }
    @Override public Editor edit() { throw new UnsupportedOperationException(); }
    @Override public void registerOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener listener) {}
    @Override public void unregisterOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener listener) {}
}
JAVA

  find "$xp_tmp/src" -name "*.java" > "$xp_tmp/sources.txt"
  "$JAVA_HOME/bin/javac" --release 8 -classpath "$PLATFORM_JAR" -d "$xp_tmp/classes" @"$xp_tmp/sources.txt"
  "$JAVA_HOME/bin/jar" cf "$out_jar" -C "$xp_tmp/classes" .
  rm -rf "$xp_tmp"
  echo "  -> Built compileOnly Xposed API 82 stub: $out_jar ($(ls -lh "$out_jar" | awk '{print $5}'))"
}

convert_ecj_to_art_dex() {
  local ecj_in="$1"
  local ecj_out="$2"
  local jcomp_tmp
  jcomp_tmp="$(mktemp -d)"
  "$JAVA_HOME/bin/jmod" extract --dir "$jcomp_tmp" "$JAVA_HOME/jmods/java.compiler.jmod"
  rm -f "$jcomp_tmp/classes/module-info.class"

  mkdir -p "$jcomp_tmp/patch_src/javax/lang/model"
  cat > "$jcomp_tmp/patch_src/javax/lang/model/SourceVersion.java" <<'JAVA'
package javax.lang.model;

import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.Set;

public enum SourceVersion {
    RELEASE_0,
    RELEASE_1,
    RELEASE_2,
    RELEASE_3,
    RELEASE_4,
    RELEASE_5,
    RELEASE_6,
    RELEASE_7,
    RELEASE_8,
    RELEASE_9,
    RELEASE_10,
    RELEASE_11,
    RELEASE_12,
    RELEASE_13,
    RELEASE_14,
    RELEASE_15,
    RELEASE_16,
    RELEASE_17;

    private static final Set<String> KEYWORDS = Collections.unmodifiableSet(new HashSet<>(Arrays.asList(
        "abstract", "continue", "for", "new", "switch",
        "assert", "default", "if", "package", "synchronized",
        "boolean", "do", "goto", "private", "this",
        "break", "double", "implements", "protected", "throw",
        "byte", "else", "import", "public", "throws",
        "case", "enum", "instanceof", "return", "transient",
        "catch", "extends", "int", "short", "try",
        "char", "final", "interface", "static", "void",
        "class", "finally", "long", "strictfp", "volatile",
        "const", "float", "native", "super", "while",
        "null", "true", "false"
    )));

    public static SourceVersion latest() {
        return RELEASE_17;
    }

    public static SourceVersion latestSupported() {
        return RELEASE_17;
    }

    public static boolean isIdentifier(CharSequence name) {
        String id = name.toString();
        if (id.isEmpty()) {
            return false;
        }
        int cp = id.codePointAt(0);
        if (!Character.isJavaIdentifierStart(cp)) {
            return false;
        }
        int i = Character.charCount(cp);
        while (i < id.length()) {
            cp = id.codePointAt(i);
            if (!Character.isJavaIdentifierPart(cp)) {
                return false;
            }
            i += Character.charCount(cp);
        }
        return true;
    }

    public static boolean isName(CharSequence name) {
        return isName(name, latest());
    }

    public static boolean isName(CharSequence name, SourceVersion version) {
        String id = name.toString();
        if (id.isEmpty()) {
            return false;
        }
        for (String s : id.split("\\.", -1)) {
            if (!isIdentifier(s) || isKeyword(s, version)) {
                return false;
            }
        }
        return true;
    }

    public static boolean isKeyword(CharSequence s) {
        return isKeyword(s, latest());
    }

    public static boolean isKeyword(CharSequence s, SourceVersion version) {
        String id = s.toString();
        if (KEYWORDS.contains(id)) {
            return true;
        }
        return "_".equals(id) && version.compareTo(RELEASE_9) >= 0;
    }
}
JAVA

  rm -f "$jcomp_tmp/classes/javax/lang/model/SourceVersion.class"
  "$JAVA_HOME/bin/javac" -source 11 -target 11 \
    --patch-module "java.compiler=$jcomp_tmp/patch_src" \
    -d "$jcomp_tmp/classes" \
    "$jcomp_tmp/patch_src/javax/lang/model/SourceVersion.java"

  "$JAVA_HOME/bin/jar" cf "$jcomp_tmp/java-compiler-api.jar" -C "$jcomp_tmp/classes" .
  convert_jar_to_art_dex "$ecj_in" "$ecj_out" "ecj.jar + java.compiler" "$jcomp_tmp/java-compiler-api.jar"
  rm -rf "$jcomp_tmp"
}

if [[ "$DEX_VERIFY_ONLY" -eq 1 ]]; then
  VERIFY_DIR="/tmp/mh-dev-sdk-verify"
  rm -rf "$VERIFY_DIR"
  mkdir -p "$VERIFY_DIR"
  echo "[Method A Offline Verification] Build tools: $BUILD_TOOLS"
  convert_jar_to_art_dex "$APKSIGNER_JAR" "$VERIFY_DIR/apksigner-art.jar" "apksigner.jar"
  convert_jar_to_art_dex "$D8_JAR" "$VERIFY_DIR/d8-art.jar" "d8.jar"
  if [[ -n "$ECJ_JAR" && -f "$ECJ_JAR" ]]; then
    convert_ecj_to_art_dex "$ECJ_JAR" "$VERIFY_DIR/ecj-art.jar"
  fi
  echo "DEX verification succeeded in $VERIFY_DIR"
  ls -lh "$VERIFY_DIR"
  exit 0
fi

mkdir -p "$CACHE_DIR"

if [[ -z "$ECJ_JAR" ]]; then
  ECJ_JAR="$CACHE_DIR/ecj-3.33.0.jar"
  if [[ ! -f "$ECJ_JAR" ]]; then
    echo "[1/5] Downloading Eclipse ECJ 3.33.0 from Maven Central..."
    curl -fsSL "https://repo1.maven.org/maven2/org/eclipse/jdt/ecj/3.33.0/ecj-3.33.0.jar" -o "$ECJ_JAR"
  fi
fi
if [[ ! -f "$ECJ_JAR" ]]; then
  echo "ERROR: ECJ jar not found at $ECJ_JAR" >&2
  exit 1
fi

if [[ -z "$AAPT2_BIN" ]]; then
  AAPT2_BIN="$CACHE_DIR/aapt2-arm64"
  if [[ ! -f "$AAPT2_BIN" ]]; then
    echo "[2/5] Attempting to fetch prebuilt ARM64 Bionic aapt2..."
    if curl -fsSL "https://github.com/lzhiyong/android-sdk-tools/releases/download/35.0.2/android-sdk-tools-static-aarch64.zip" -o "$CACHE_DIR/sdk-tools-arm64.zip" 2>/dev/null; then
      unzip -p "$CACHE_DIR/sdk-tools-arm64.zip" "build-tools/aapt2" > "$AAPT2_BIN" || \
      unzip -j -o "$CACHE_DIR/sdk-tools-arm64.zip" "*aapt2" -d "$CACHE_DIR" >/dev/null 2>&1 || true
      [[ -f "$CACHE_DIR/aapt2" && ! -f "$AAPT2_BIN" ]] && mv "$CACHE_DIR/aapt2" "$AAPT2_BIN"
    fi
  fi
fi
if [[ ! -s "$AAPT2_BIN" ]]; then
  echo "ERROR: ARM64 Bionic aapt2 binary not found. Pass --aapt2 <path-to-arm64-aapt2>." >&2
  exit 1
fi

if [[ ! -f "$KEYSTORE" ]]; then
  echo "Generating debug keystore at $KEYSTORE..."
  "$JAVA_HOME/bin/keytool" -genkeypair -v \
    -keystore "$KEYSTORE" \
    -storetype PKCS12 \
    -storepass android -keypass android \
    -alias minharness \
    -keyalg RSA -keysize 2048 -validity 10000 \
    -dname "CN=MinHarness,OU=Dev,O=MinHarness,L=Local,ST=Local,C=CN" >/dev/null 2>&1
fi

STAGE_DIR="$ROOT_DIR/dist/mh-sdk-stage"
DIST_DIR="$ROOT_DIR/dist"
rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR/bin" "$STAGE_DIR/dex" "$STAGE_DIR/lib" "$STAGE_DIR/keys" "$STAGE_DIR/.art-cache/dalvik-cache" "$DIST_DIR"

echo "[3/5] Pre-dexing compilers & signer for Android ART (min-api 29)..."
convert_ecj_to_art_dex "$ECJ_JAR" "$STAGE_DIR/dex/ecj-art.jar"
convert_jar_to_art_dex "$D8_JAR" "$STAGE_DIR/dex/d8-art.jar" "d8.jar"
convert_jar_to_art_dex "$APKSIGNER_JAR" "$STAGE_DIR/dex/apksigner-art.jar" "apksigner.jar"

echo "[4/5] Copying aapt2, android.jar, core-lambda-stubs.jar, xposed-api-82.jar, debug.keystore..."
cp "$AAPT2_BIN" "$STAGE_DIR/bin/aapt2"
chmod 0755 "$STAGE_DIR/bin/aapt2"
cp "$PLATFORM_JAR" "$STAGE_DIR/lib/android.jar"
cp "$LAMBDA_STUBS" "$STAGE_DIR/lib/core-lambda-stubs.jar"
build_xposed_api_stub_jar "$STAGE_DIR/lib/xposed-api-82.jar"
cp "$KEYSTORE" "$STAGE_DIR/keys/debug.keystore"
chmod 0444 "$STAGE_DIR/dex/"*.jar "$STAGE_DIR/lib/"*.jar

OUT_TGZ="$DIST_DIR/minharness-dev-sdk-arm64.tar.gz"
OUT_ZIP="$DIST_DIR/minharness-dev-sdk-arm64.zip"
rm -f "$OUT_TGZ" "$OUT_ZIP"

echo "[5/5] Packing archives..."
COPYFILE_DISABLE=1 tar -czf "$OUT_TGZ" -C "$STAGE_DIR" .
(cd "$STAGE_DIR" && zip -qr "$OUT_ZIP" .)
rm -rf "$STAGE_DIR"
ls -lh "$OUT_TGZ" "$OUT_ZIP"

if [[ "$DO_PUSH" -eq 1 ]]; then
  ADB="${ADB_PATH:-$SDK_DIR/platform-tools/adb}"
  echo "[ADB Push] Pushing SDK to /data/local/tmp/mh-sdk/..."
  "$ADB" push "$OUT_TGZ" /data/local/tmp/minharness-dev-sdk-arm64.tar.gz
  "$ADB" shell "mkdir -p /data/local/tmp/mh-sdk && tar -xzf /data/local/tmp/minharness-dev-sdk-arm64.tar.gz -C /data/local/tmp/mh-sdk && rm -f /data/local/tmp/minharness-dev-sdk-arm64.tar.gz && chmod -R a+rX /data/local/tmp/mh-sdk && chmod 0755 /data/local/tmp/mh-sdk/bin/* && chmod 0444 /data/local/tmp/mh-sdk/dex/*.jar && mkdir -p /data/local/tmp/mh-sdk/.art-cache/dalvik-cache && chmod 0777 /data/local/tmp/mh-sdk/.art-cache /data/local/tmp/mh-sdk/.art-cache/dalvik-cache"
  echo "[ADB Smoke] Verifying aapt2 + ART tools on device..."
  "$ADB" shell "export ANDROID_DATA=/data/local/tmp/mh-sdk/.art-cache; /data/local/tmp/mh-sdk/bin/aapt2 version; DALVIK=/apex/com.android.art/bin/dalvikvm64; [ -x \"\$DALVIK\" ] || DALVIK=dalvikvm64; \"\$DALVIK\" -cp /data/local/tmp/mh-sdk/dex/apksigner-art.jar com.android.apksigner.ApkSignerTool version"
fi
