package com.minharness.app.pilot;

import dalvik.system.InMemoryDexClassLoader;
import de.robv.android.xposed.IXposedHookLoadPackage;
import de.robv.android.xposed.XC_MethodHook;
import de.robv.android.xposed.XSharedPreferences;
import de.robv.android.xposed.XposedBridge;
import de.robv.android.xposed.XposedHelpers;
import de.robv.android.xposed.callbacks.XC_LoadPackage;
import org.json.JSONArray;
import org.json.JSONObject;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.lang.reflect.Member;
import java.lang.reflect.Method;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Date;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.Consumer;

/**
 * MinHarness LSPilot built-in LSPosed entry point (optional; active only if the user enables
 * MinHarness inside LSPosed Manager and checks target scope).
 *
 * Supports:
 * 1. Zero-recompile declarative JSON rules (/data/data/<pkg>/cache/mh_pilot/rules.json)
 *    with hot-reload on file mtime change for enabled/value tweaks.
 * 2. Fast single-file dynamic .dex scripts (/data/data/<pkg>/cache/mh_pilot/scripts/*.dex)
 *    loaded in memory via InMemoryDexClassLoader (Android 14-16 W^X compliant).
 */
public final class PilotHookEntry implements IXposedHookLoadPackage {
    private static final String SELF_PKG = "com.minharness.app";
    private static final long MAX_LOG_BYTES = 512 * 1024;

    private static volatile long cachedMtime = -1L;
    private static volatile ClassLoader cachedShimLoader = null;
    private static final Map<String, JSONObject> liveRulesById = new ConcurrentHashMap<>();
    private static final Map<String, AtomicInteger> logCountersByRule = new ConcurrentHashMap<>();

    @Override
    public void handleLoadPackage(XC_LoadPackage.LoadPackageParam lpparam) throws Throwable {
        if (lpparam == null || lpparam.packageName == null) return;
        final String pkg = lpparam.packageName;
        if (SELF_PKG.equals(pkg)) return;

        final File pilotDir = new File("/data/data/" + pkg + "/cache/mh_pilot");
        final File rulesFile = new File(pilotDir, "rules.json");
        final File logFile = new File(pilotDir, "pilot.log");

        String rawRules = readFileUtf8(rulesFile);
        if (rawRules == null || rawRules.trim().isEmpty()) {
            try {
                XSharedPreferences prefs = new XSharedPreferences(SELF_PKG, "mh_pilot");
                prefs.reload();
                rawRules = prefs.getString("rules_" + pkg, null);
            } catch (Throwable ignored) {
            }
        }

        if (rawRules != null && !rawRules.trim().isEmpty()) {
            if (rulesFile.exists()) {
                cachedMtime = rulesFile.lastModified();
            }
            installRules(lpparam, rulesFile, logFile, rawRules);
        }

        loadDynamicDexScripts(lpparam, pilotDir, logFile);
    }

    private static void installRules(
        XC_LoadPackage.LoadPackageParam lpparam,
        File rulesFile,
        File logFile,
        String rawRules
    ) {
        try {
            JSONObject root = new JSONObject(rawRules);
            JSONArray rules = root.optJSONArray("rules");
            if (rules == null) return;

            for (int i = 0; i < rules.length(); i++) {
                JSONObject rule = rules.optJSONObject(i);
                if (rule == null) continue;
                String id = rule.optString("id", "rule_" + i);
                liveRulesById.put(id, rule);
                if (!rule.optBoolean("enabled", true)) continue;

                final String className = rule.optString("class_name", "").trim();
                final String methodName = rule.optString("method_name", "").trim();
                if (className.isEmpty() || methodName.isEmpty()) continue;

                Class<?> targetCls = XposedHelpers.findClassIfExists(className, lpparam.classLoader);
                if (targetCls == null) {
                    writeLog(logFile, "[WARN][" + id + "] class not found: " + className);
                    continue;
                }

                XC_MethodHook hook = createRuleHook(id, rulesFile, logFile);
                JSONArray paramTypesArr = rule.optJSONArray("param_types");
                if ("<init>".equals(methodName)) {
                    XposedBridge.hookAllConstructors(targetCls, hook);
                    writeLog(logFile, "[HOOK][" + id + "] hooked all constructors of " + className);
                } else if (paramTypesArr != null && paramTypesArr.length() > 0) {
                    Object[] paramsAndCb = new Object[paramTypesArr.length() + 1];
                    boolean resolvedAll = true;
                    for (int p = 0; p < paramTypesArr.length(); p++) {
                        Class<?> pt = resolveType(paramTypesArr.optString(p, ""), lpparam.classLoader);
                        if (pt == null) {
                            resolvedAll = false;
                            break;
                        }
                        paramsAndCb[p] = pt;
                    }
                    paramsAndCb[paramTypesArr.length()] = hook;
                    if (resolvedAll) {
                        XposedHelpers.findAndHookMethod(targetCls, methodName, paramsAndCb);
                        writeLog(logFile, "[HOOK][" + id + "] hooked exact " + className + "." + methodName);
                    } else {
                        XposedBridge.hookAllMethods(targetCls, methodName, hook);
                        writeLog(logFile, "[HOOK][" + id + "] fallback hookAllMethods " + className + "." + methodName);
                    }
                } else {
                    int hooked = XposedBridge.hookAllMethods(targetCls, methodName, hook).size();
                    writeLog(logFile, "[HOOK][" + id + "] hooked " + hooked + " overload(s) of " + className + "." + methodName);
                }
            }
        } catch (Throwable t) {
            writeLog(logFile, "[ERROR] installRules failed: " + t.getMessage());
            XposedBridge.log(t);
        }
    }

    private static XC_MethodHook createRuleHook(
        final String ruleId,
        final File rulesFile,
        final File logFile
    ) {
        return new XC_MethodHook() {
            @Override
            protected void beforeHookedMethod(MethodHookParam param) {
                try {
                    refreshRulesIfChanged(rulesFile);
                    JSONObject rule = liveRulesById.get(ruleId);
                    if (rule == null || !rule.optBoolean("enabled", true)) return;

                    String action = rule.optString("action", "trace").toLowerCase(Locale.US);
                    if ("nop".equals(action)) {
                        param.setResult(null);
                        logInvocation(logFile, rule, param, "NOP");
                    } else if ("modify_args".equals(action)) {
                        JSONArray overrides = rule.optJSONArray("arg_overrides");
                        if (overrides != null && param.args != null) {
                            for (int i = 0; i < overrides.length(); i++) {
                                JSONObject ov = overrides.optJSONObject(i);
                                if (ov == null) continue;
                                int idx = ov.optInt("index", -1);
                                if (idx >= 0 && idx < param.args.length) {
                                    param.args[idx] = convertValue(
                                        ov.optString("value_type", "string"),
                                        ov.opt("value")
                                    );
                                }
                            }
                        }
                        logInvocation(logFile, rule, param, "MODIFY_ARGS");
                    } else if ("replace_return".equals(action)) {
                        Object rep = convertValue(
                            rule.optString("value_type", "string"),
                            rule.opt("value")
                        );
                        param.setResult(rep);
                        logInvocation(logFile, rule, param, "REPLACE_RETURN -> " + rep);
                    }
                } catch (Throwable t) {
                    writeLog(logFile, "[ERR][" + ruleId + "] before: " + t.getMessage());
                }
            }

            @Override
            protected void afterHookedMethod(MethodHookParam param) {
                try {
                    JSONObject rule = liveRulesById.get(ruleId);
                    if (rule == null || !rule.optBoolean("enabled", true)) return;
                    String action = rule.optString("action", "trace").toLowerCase(Locale.US);
                    if ("trace".equals(action)) {
                        logInvocation(logFile, rule, param, "TRACE");
                    }
                } catch (Throwable t) {
                    writeLog(logFile, "[ERR][" + ruleId + "] after: " + t.getMessage());
                }
            }
        };
    }

    private static synchronized void refreshRulesIfChanged(File rulesFile) {
        if (rulesFile == null) return;
        if (!rulesFile.exists()) {
            liveRulesById.clear();
            logCountersByRule.clear();
            cachedMtime = 0L;
            return;
        }
        long mtime = rulesFile.lastModified();
        if (mtime <= cachedMtime) return;
        String raw = readFileUtf8(rulesFile);
        if (raw == null || raw.trim().isEmpty()) {
            liveRulesById.clear();
            logCountersByRule.clear();
            cachedMtime = mtime;
            return;
        }
        try {
            JSONObject root = new JSONObject(raw);
            JSONArray rules = root.optJSONArray("rules");
            Map<String, JSONObject> fresh = new HashMap<>();
            if (rules != null) {
                for (int i = 0; i < rules.length(); i++) {
                    JSONObject r = rules.optJSONObject(i);
                    if (r != null && r.has("id")) {
                        fresh.put(r.optString("id"), r);
                    }
                }
            }
            liveRulesById.clear();
            liveRulesById.putAll(fresh);
            logCountersByRule.clear();
            cachedMtime = mtime;
        } catch (Throwable ignored) {
        }
    }

    private static void logInvocation(
        File logFile,
        JSONObject rule,
        XC_MethodHook.MethodHookParam param,
        String tag
    ) {
        String id = rule.optString("id", "rule");
        int maxLogs = Math.max(1, Math.min(2000, rule.optInt("max_logs", 50)));
        if (logCountersByRule.computeIfAbsent(id, k -> new AtomicInteger(0)).incrementAndGet() > maxLogs) {
            return;
        }
        Member m = param.method;
        String mName = m != null ? (m.getDeclaringClass().getName() + "." + m.getName()) : "?";
        String argsStr = param.args != null ? Arrays.deepToString(param.args) : "[]";
        if (argsStr.length() > 300) argsStr = argsStr.substring(0, 300) + "...";
        Object res = param.hasThrowable() ? ("THREW:" + param.getThrowable()) : param.getResult();
        String resStr = String.valueOf(res);
        if (resStr.length() > 220) resStr = resStr.substring(0, 220) + "...";

        StringBuilder sb = new StringBuilder();
        sb.append("[").append(tag).append("][").append(id).append("] ")
          .append(mName).append(" args=").append(argsStr)
          .append(" res=").append(resStr);
        if (rule.optBoolean("include_stack", false)) {
            StackTraceElement[] st = Thread.currentThread().getStackTrace();
            sb.append(" stack=[");
            int lim = Math.min(st.length, 10);
            for (int i = 3; i < lim; i++) {
                if (i > 3) sb.append(" <- ");
                sb.append(st[i].getClassName()).append(".").append(st[i].getMethodName());
            }
            sb.append("]");
        }
        writeLog(logFile, sb.toString());
    }

    private static synchronized ClassLoader getScriptParentClassLoader(File logFile) {
        String lpName = XC_LoadPackage.LoadPackageParam.class.getName();
        if (lpName.startsWith("de.robv.android.xposed.")) {
            return PilotHookEntry.class.getClassLoader();
        }
        if (cachedShimLoader != null) {
            return cachedShimLoader;
        }
        try {
            byte[] shimBytes = PilotShimDex.getDexBytes();
            InMemoryDexClassLoader shim = new InMemoryDexClassLoader(
                ByteBuffer.wrap(shimBytes),
                PilotHookEntry.class.getClassLoader()
            );
            Class<?> shimBridge = shim.loadClass("de.robv.android.xposed.XposedBridge");
            Method setBridge = shimBridge.getMethod("__setBridgeClass", Class.class);
            setBridge.invoke(null, PilotBridge.class);
            cachedShimLoader = shim;
            return shim;
        } catch (Throwable t) {
            writeLog(logFile, "[SCRIPT-WARN] Failed initializing Xposed shim: " + t.getMessage());
            XposedBridge.log(t);
            return PilotHookEntry.class.getClassLoader();
        }
    }

    private static void loadDynamicDexScripts(
        XC_LoadPackage.LoadPackageParam lpparam,
        File pilotDir,
        final File logFile
    ) {
        File scriptsDir = new File(pilotDir, "scripts");
        File[] files = scriptsDir.listFiles();
        if (files == null || files.length == 0) return;

        Arrays.sort(files);
        ClassLoader parentLoader = getScriptParentClassLoader(logFile);
        boolean useShim = (parentLoader != PilotHookEntry.class.getClassLoader());
        Class<?> lpParamCls = XC_LoadPackage.LoadPackageParam.class;
        Object lpParamObj = lpparam;
        if (useShim) {
            try {
                lpParamCls = parentLoader.loadClass("de.robv.android.xposed.callbacks.XC_LoadPackage$LoadPackageParam");
                Object shimLp = lpParamCls.getDeclaredConstructor().newInstance();
                lpParamCls.getField("packageName").set(shimLp, lpparam.packageName);
                lpParamCls.getField("processName").set(shimLp, lpparam.processName);
                lpParamCls.getField("classLoader").set(shimLp, lpparam.classLoader);
                lpParamCls.getField("appInfo").set(shimLp, lpparam.appInfo);
                lpParamCls.getField("isFirstApplication").setBoolean(shimLp, lpparam.isFirstApplication);
                lpParamObj = shimLp;
            } catch (Throwable t) {
                writeLog(logFile, "[SCRIPT-ERR] Failed creating shim LoadPackageParam: " + t.getMessage());
                XposedBridge.log(t);
                return;
            }
        }

        Consumer<String> logger = msg -> writeLog(logFile, "[SCRIPT] " + msg);
        for (File f : files) {
            if (!f.isFile() || !f.getName().endsWith(".dex")) continue;
            try {
                byte[] dexBytes = readFileBytes(f);
                if (dexBytes == null || dexBytes.length < 32) continue;

                String base = f.getName().substring(0, f.getName().length() - 4);
                File metaFile = new File(scriptsDir, base + ".meta");
                String className = readFileUtf8(metaFile);
                if (className == null || className.trim().isEmpty()) {
                    className = "com.minharness.pilot.PilotScript";
                } else {
                    className = className.trim();
                }

                InMemoryDexClassLoader loader = new InMemoryDexClassLoader(
                    ByteBuffer.wrap(dexBytes),
                    parentLoader
                );
                Class<?> scriptCls = loader.loadClass(className);
                Object instance = scriptCls.getDeclaredConstructor().newInstance();

                boolean invoked = false;
                try {
                    Method m2 = scriptCls.getMethod("init", lpParamCls, Consumer.class);
                    m2.invoke(instance, lpParamObj, logger);
                    invoked = true;
                } catch (NoSuchMethodException ignored) {
                }
                if (!invoked) {
                    Method m1 = scriptCls.getMethod("init", lpParamCls);
                    m1.invoke(instance, lpParamObj);
                }
                writeLog(logFile, "[SCRIPT] Loaded " + f.getName() + " (" + className + ")");
            } catch (Throwable t) {
                Throwable cause = t.getCause() != null ? t.getCause() : t;
                writeLog(logFile, "[SCRIPT-ERR][" + f.getName() + "] " + cause.getClass().getSimpleName() + ": " + cause.getMessage());
                XposedBridge.log(cause);
            }
        }
    }

    private static Class<?> resolveType(String name, ClassLoader cl) {
        String t = name != null ? name.trim() : "";
        switch (t) {
            case "boolean": case "Z": return boolean.class;
            case "byte": case "B": return byte.class;
            case "short": case "S": return short.class;
            case "char": case "C": return char.class;
            case "int": case "I": return int.class;
            case "long": case "J": return long.class;
            case "float": case "F": return float.class;
            case "double": case "D": return double.class;
            case "String": case "java.lang.String": return String.class;
            default:
                if (t.isEmpty()) return null;
                return XposedHelpers.findClassIfExists(t, cl);
        }
    }

    private static Object convertValue(String valueType, Object raw) {
        if (raw == null || raw == JSONObject.NULL) return null;
        String vt = valueType != null ? valueType.trim().toLowerCase(Locale.US) : "string";
        String s = String.valueOf(raw);
        switch (vt) {
            case "null":
            case "void":
                return null;
            case "bool":
            case "boolean":
                if (raw instanceof Boolean) return raw;
                return Boolean.parseBoolean(s.trim());
            case "int":
            case "integer":
                if (raw instanceof Number) return ((Number) raw).intValue();
                return Integer.parseInt(s.trim());
            case "long":
                if (raw instanceof Number) return ((Number) raw).longValue();
                return Long.parseLong(s.trim());
            case "float":
                if (raw instanceof Number) return ((Number) raw).floatValue();
                return Float.parseFloat(s.trim());
            case "double":
                if (raw instanceof Number) return ((Number) raw).doubleValue();
                return Double.parseDouble(s.trim());
            default:
                return s;
        }
    }

    private static synchronized void writeLog(File logFile, String line) {
        try {
            XposedBridge.log("[MinHarness-LSPilot] " + line);
            if (logFile == null) return;
            File parent = logFile.getParentFile();
            if (parent != null && !parent.exists()) parent.mkdirs();
            if (logFile.exists() && logFile.length() > MAX_LOG_BYTES) {
                File old = new File(logFile.getAbsolutePath() + ".old");
                if (old.exists()) old.delete();
                logFile.renameTo(old);
            }
            String ts = new SimpleDateFormat("HH:mm:ss.SSS", Locale.US).format(new Date());
            String entry = ts + " " + line + "\n";
            try (FileOutputStream fos = new FileOutputStream(logFile, true)) {
                fos.write(entry.getBytes(StandardCharsets.UTF_8));
            }
        } catch (Throwable ignored) {
        }
    }

    private static String readFileUtf8(File f) {
        byte[] b = readFileBytes(f);
        return b != null ? new String(b, StandardCharsets.UTF_8) : null;
    }

    private static byte[] readFileBytes(File f) {
        if (f == null || !f.exists() || !f.isFile() || f.length() > 8 * 1024 * 1024) {
            return null;
        }
        try (FileInputStream fis = new FileInputStream(f);
             ByteArrayOutputStream bos = new ByteArrayOutputStream((int) f.length())) {
            byte[] buf = new byte[4096];
            int n;
            while ((n = fis.read(buf)) != -1) {
                bos.write(buf, 0, n);
            }
            return bos.toByteArray();
        } catch (Throwable ignored) {
            return null;
        }
    }
}
