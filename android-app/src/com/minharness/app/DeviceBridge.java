package com.minharness.app;

import android.app.KeyguardManager;
import android.app.UiAutomation;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.graphics.Bitmap;
import android.graphics.Point;
import android.graphics.Rect;
import android.os.Build;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.util.Base64;
import android.view.Display;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;
import org.json.JSONArray;
import org.json.JSONObject;
import java.io.BufferedReader;
import java.io.ByteArrayOutputStream;
import java.io.InputStreamReader;
import java.lang.reflect.Constructor;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.util.List;

/**
 * Persistent Phase-M2 DEX Bridge launched by the Rust daemon via:
 *   CLASSPATH=<apk> app_process / com.minharness.app.DeviceBridge
 *
 * Speaks newline-delimited JSON over stdin/stdout to keep ART, UiAutomation,
 * IClipboard, and PackageManager warm across steps (cutting observe from ~2.8s to ~150ms).
 * Any ROM-restricted hidden API fails gracefully per-op so the Rust backend falls back to shell.
 */
public final class DeviceBridge {
    private static UiAutomation uiAutomation;
    private static HandlerThread uiThread;
    private static Context systemContext;
    private static Object clipboardService;

    public static void main(String[] args) {
        if (Looper.myLooper() == null) {
            try {
                Looper.prepareMainLooper();
            } catch (Throwable ignored) {
            }
        }
        initSystemContext();
        initClipboard();
        initUiAutomation();

        try {
            JSONObject ready = new JSONObject();
            ready.put("ready", true);
            ready.put("ui_automation", uiAutomation != null);
            ready.put("system_context", systemContext != null);
            ready.put("clipboard", clipboardService != null);
            emit(ready);
        } catch (Throwable ignored) {
        }

        try (BufferedReader br = new BufferedReader(
            new InputStreamReader(System.in, StandardCharsets.UTF_8)
        )) {
            String line;
            while ((line = br.readLine()) != null) {
                String trimmed = line.trim();
                if (trimmed.isEmpty()) continue;
                JSONObject resp = handleCommand(trimmed);
                emit(resp);
            }
        } catch (Throwable ignored) {
        } finally {
            shutdown();
        }
    }

    private static void emit(JSONObject obj) {
        System.out.println(obj.toString());
        System.out.flush();
    }

    private static void initSystemContext() {
        try {
            Class<?> atClass = Class.forName("android.app.ActivityThread");
            Method sysMain = atClass.getMethod("systemMain");
            Object at = sysMain.invoke(null);
            if (at != null) {
                Method getSysCtx = atClass.getMethod("getSystemContext");
                systemContext = (Context) getSysCtx.invoke(at);
            }
        } catch (Throwable ignored) {
            systemContext = null;
        }
    }

    private static void initClipboard() {
        try {
            Class<?> smClass = Class.forName("android.os.ServiceManager");
            Method getService = smClass.getMethod("getService", String.class);
            IBinder binder = (IBinder) getService.invoke(null, "clipboard");
            if (binder != null) {
                Class<?> stubClass = Class.forName("android.content.IClipboard$Stub");
                clipboardService = stubClass.getMethod("asInterface", IBinder.class).invoke(null, binder);
            }
        } catch (Throwable ignored) {
            clipboardService = null;
        }
    }

    private static void initUiAutomation() {
        try {
            uiThread = new HandlerThread("MinHarnessUiAuto");
            uiThread.start();
            Looper looper = uiThread.getLooper();

            Class<?> connClass = Class.forName("android.app.UiAutomationConnection");
            Object conn = connClass.getDeclaredConstructor().newInstance();

            Class<?> iConnClass = Class.forName("android.app.IUiAutomationConnection");
            Constructor<UiAutomation> ctor =
                UiAutomation.class.getDeclaredConstructor(Looper.class, iConnClass);
            ctor.setAccessible(true);
            UiAutomation ua = ctor.newInstance(looper, conn);

            // Connect with FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES (1) if available, else no-arg connect()
            boolean connected = false;
            try {
                Method connectFlags = UiAutomation.class.getDeclaredMethod("connect", int.class);
                connectFlags.setAccessible(true);
                connectFlags.invoke(ua, 1);
                connected = true;
            } catch (Throwable ignored) {
            }
            if (!connected) {
                Method connectNoArg = UiAutomation.class.getDeclaredMethod("connect");
                connectNoArg.setAccessible(true);
                connectNoArg.invoke(ua);
            }
            uiAutomation = ua;
        } catch (Throwable ignored) {
            uiAutomation = null;
            if (uiThread != null) {
                try {
                    uiThread.quitSafely();
                } catch (Throwable ignored2) {
                }
                uiThread = null;
            }
        }
    }

    private static void shutdown() {
        if (uiAutomation != null) {
            try {
                Method disc = UiAutomation.class.getDeclaredMethod("disconnect");
                disc.setAccessible(true);
                disc.invoke(uiAutomation);
            } catch (Throwable ignored) {
            }
            uiAutomation = null;
        }
        if (uiThread != null) {
            try {
                uiThread.quitSafely();
            } catch (Throwable ignored) {
            }
            uiThread = null;
        }
    }

    private static JSONObject handleCommand(String raw) {
        JSONObject out = new JSONObject();
        try {
            JSONObject req = new JSONObject(raw);
            String op = req.optString("op", "");
            switch (op) {
                case "ping":
                    out.put("ok", true);
                    out.put("ui_automation", uiAutomation != null);
                    return out;

                case "display_info":
                    out.put("ok", true);
                    fillDisplayInfo(out);
                    return out;

                case "clip_set":
                    setClipboard(req.optString("text", ""));
                    out.put("ok", true);
                    return out;

                case "clip_get":
                    out.put("ok", true);
                    out.put("text", getClipboard());
                    return out;

                case "list_apps":
                    out.put("ok", true);
                    out.put("apps", listLaunchableApps());
                    return out;

                case "dump_ui":
                    return dumpUiTree();

                case "screenshot":
                    return captureScreenshot(req.optInt("quality", 78));

                default:
                    out.put("ok", false);
                    out.put("error", "unknown op: " + op);
                    return out;
            }
        } catch (Throwable t) {
            try {
                out.put("ok", false);
                out.put("error", t.getClass().getSimpleName() + ": " + t.getMessage());
            } catch (Throwable ignored) {
            }
            return out;
        }
    }

    @SuppressWarnings("deprecation")
    private static void fillDisplayInfo(JSONObject out) {
        int width = 0;
        int height = 0;
        int rotation = 0;
        boolean screenOn = true;
        boolean screenLocked = false;
        try {
            if (systemContext != null) {
                WindowManager wm = (WindowManager) systemContext.getSystemService(Context.WINDOW_SERVICE);
                if (wm != null) {
                    Display disp = wm.getDefaultDisplay();
                    if (disp != null) {
                        Point pt = new Point();
                        disp.getRealSize(pt);
                        width = pt.x;
                        height = pt.y;
                        rotation = disp.getRotation();
                    }
                }
                PowerManager pm = (PowerManager) systemContext.getSystemService(Context.POWER_SERVICE);
                if (pm != null) {
                    screenOn = pm.isInteractive();
                }
                KeyguardManager km = (KeyguardManager) systemContext.getSystemService(Context.KEYGUARD_SERVICE);
                if (km != null) {
                    screenLocked = km.isKeyguardLocked();
                }
            }
        } catch (Throwable ignored) {
        }
        try {
            if (width > 0 && height > 0) {
                out.put("width", width);
                out.put("height", height);
            }
            out.put("rotation", rotation);
            out.put("screen_on", screenOn);
            out.put("screen_locked", screenLocked);
        } catch (Throwable ignored) {
        }
    }

    private static JSONObject dumpUiTree() throws Exception {
        JSONObject out = new JSONObject();
        if (uiAutomation == null) {
            out.put("ok", false);
            out.put("error", "UiAutomation unavailable");
            return out;
        }

        fillDisplayInfo(out);
        int rotation = out.optInt("rotation", 0);

        StringBuilder xml = new StringBuilder(16384);
        xml.append("<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>\n");
        xml.append("<hierarchy rotation=\"").append(rotation).append("\">");

        String fgPackage = "";
        int dumpedRoots = 0;

        try {
            List<AccessibilityWindowInfo> windows = uiAutomation.getWindows();
            if (windows != null && !windows.isEmpty()) {
                for (AccessibilityWindowInfo win : windows) {
                    if (win == null) continue;
                    AccessibilityNodeInfo root = win.getRoot();
                    if (root != null) {
                        if (win.getType() == AccessibilityWindowInfo.TYPE_APPLICATION && fgPackage.isEmpty()) {
                            CharSequence pkg = root.getPackageName();
                            if (pkg != null) fgPackage = pkg.toString();
                        }
                        appendNodeXml(xml, root, 0);
                        root.recycle();
                        dumpedRoots++;
                    }
                }
            }
        } catch (Throwable ignored) {
        }

        if (dumpedRoots == 0) {
            AccessibilityNodeInfo root = uiAutomation.getRootInActiveWindow();
            if (root == null) {
                out.put("ok", false);
                out.put("error", "no active accessibility window");
                return out;
            }
            CharSequence pkg = root.getPackageName();
            if (pkg != null) fgPackage = pkg.toString();
            appendNodeXml(xml, root, 0);
            root.recycle();
        }

        xml.append("</hierarchy>");
        out.put("ok", true);
        out.put("xml", xml.toString());
        out.put("package", fgPackage);
        return out;
    }

    private static void appendNodeXml(StringBuilder sb, AccessibilityNodeInfo node, int depth) {
        if (node == null || depth > 40) return;
        if (!node.isVisibleToUser()) return;

        Rect bounds = new Rect();
        node.getBoundsInScreen(bounds);

        sb.append("<node");
        appendAttr(sb, "text", csToStr(node.getText()));
        appendAttr(sb, "resource-id", csToStr(node.getViewIdResourceName()));
        appendAttr(sb, "class", csToStr(node.getClassName()));
        appendAttr(sb, "package", csToStr(node.getPackageName()));
        appendAttr(sb, "content-desc", csToStr(node.getContentDescription()));
        appendAttr(sb, "checkable", node.isCheckable() ? "true" : "false");
        appendAttr(sb, "checked", node.isChecked() ? "true" : "false");
        appendAttr(sb, "clickable", node.isClickable() ? "true" : "false");
        appendAttr(sb, "enabled", node.isEnabled() ? "true" : "false");
        appendAttr(sb, "focused", node.isFocused() ? "true" : "false");
        appendAttr(sb, "scrollable", node.isScrollable() ? "true" : "false");
        appendAttr(sb, "long-clickable", node.isLongClickable() ? "true" : "false");
        appendAttr(sb, "password", node.isPassword() ? "true" : "false");
        appendAttr(sb, "editable", node.isEditable() ? "true" : "false");
        sb.append(" bounds=\"[")
            .append(bounds.left).append(',').append(bounds.top)
            .append("][")
            .append(bounds.right).append(',').append(bounds.bottom)
            .append("]\"");

        int childCount = node.getChildCount();
        if (childCount <= 0) {
            sb.append("/>");
            return;
        }
        sb.append('>');
        for (int i = 0; i < childCount; i++) {
            AccessibilityNodeInfo child = node.getChild(i);
            if (child != null) {
                appendNodeXml(sb, child, depth + 1);
                child.recycle();
            }
        }
        sb.append("</node>");
    }

    private static String csToStr(CharSequence cs) {
        return cs == null ? "" : cs.toString();
    }

    private static void appendAttr(StringBuilder sb, String key, String val) {
        sb.append(' ').append(key).append("=\"");
        for (int i = 0; i < val.length(); i++) {
            char c = val.charAt(i);
            switch (c) {
                case '&': sb.append("&amp;"); break;
                case '<': sb.append("&lt;"); break;
                case '>': sb.append("&gt;"); break;
                case '"': sb.append("&quot;"); break;
                case '\'': sb.append("&apos;"); break;
                default:
                    if (c >= 0x20 || c == '\t' || c == '\n' || c == '\r') {
                        sb.append(c);
                    }
                    break;
            }
        }
        sb.append('"');
    }

    private static JSONObject captureScreenshot(int quality) throws Exception {
        JSONObject out = new JSONObject();
        if (uiAutomation == null) {
            out.put("ok", false);
            out.put("error", "UiAutomation unavailable");
            return out;
        }
        Bitmap bmp = uiAutomation.takeScreenshot();
        if (bmp == null) {
            out.put("ok", false);
            out.put("error", "takeScreenshot returned null");
            return out;
        }
        try {
            Bitmap target = bmp;
            int maxDim = 1080;
            int w = bmp.getWidth();
            int h = bmp.getHeight();
            if (Math.max(w, h) > maxDim) {
                float scale = (float) maxDim / Math.max(w, h);
                target = Bitmap.createScaledBitmap(
                    bmp,
                    Math.max(1, Math.round(w * scale)),
                    Math.max(1, Math.round(h * scale)),
                    true
                );
            }
            ByteArrayOutputStream bos = new ByteArrayOutputStream(65536);
            int q = Math.max(40, Math.min(95, quality));
            target.compress(Bitmap.CompressFormat.JPEG, q, bos);
            if (target != bmp) target.recycle();
            String b64 = Base64.encodeToString(bos.toByteArray(), Base64.NO_WRAP);
            out.put("ok", true);
            out.put("mime", "image/jpeg");
            out.put("b64", b64);
            return out;
        } finally {
            bmp.recycle();
        }
    }

    private static JSONArray listLaunchableApps() throws Exception {
        JSONArray arr = new JSONArray();
        if (systemContext == null) {
            throw new IllegalStateException("systemContext unavailable");
        }
        PackageManager pm = systemContext.getPackageManager();
        Intent intent = new Intent(Intent.ACTION_MAIN);
        intent.addCategory(Intent.CATEGORY_LAUNCHER);
        List<ResolveInfo> list = pm.queryIntentActivities(intent, 0);
        if (list != null) {
            for (ResolveInfo ri : list) {
                if (ri.activityInfo == null) continue;
                String pkg = ri.activityInfo.packageName;
                String cls = ri.activityInfo.name;
                CharSequence labelCs = ri.loadLabel(pm);
                String label = labelCs != null ? labelCs.toString().trim() : "";
                JSONObject item = new JSONObject();
                item.put("package", pkg);
                item.put("label", label);
                item.put("activity", pkg + "/" + cls);
                arr.put(item);
            }
        }
        return arr;
    }

    private static void setClipboard(String text) throws Exception {
        if (clipboardService == null) {
            throw new IllegalStateException("clipboard binder unavailable");
        }
        ClipData clip = ClipData.newPlainText("minharness", text);
        String pkg = "com.android.shell";
        for (Method m : clipboardService.getClass().getMethods()) {
            if (!"setPrimaryClip".equals(m.getName())) continue;
            Object[] callArgs = buildClipArgs(m.getParameterTypes(), clip, pkg);
            if (callArgs != null) {
                m.invoke(clipboardService, callArgs);
                return;
            }
        }
        throw new NoSuchMethodException("no compatible IClipboard.setPrimaryClip signature");
    }

    private static String getClipboard() throws Exception {
        if (clipboardService == null) {
            throw new IllegalStateException("clipboard binder unavailable");
        }
        String pkg = "com.android.shell";
        for (Method m : clipboardService.getClass().getMethods()) {
            if (!"getPrimaryClip".equals(m.getName())) continue;
            Object[] callArgs = buildGetClipArgs(m.getParameterTypes(), pkg);
            if (callArgs != null) {
                Object res = m.invoke(clipboardService, callArgs);
                if (res instanceof ClipData) {
                    ClipData cd = (ClipData) res;
                    if (cd.getItemCount() > 0 && cd.getItemAt(0).getText() != null) {
                        return cd.getItemAt(0).getText().toString();
                    }
                }
                return "";
            }
        }
        throw new NoSuchMethodException("no compatible IClipboard.getPrimaryClip signature");
    }

    private static Object[] buildClipArgs(Class<?>[] params, ClipData clip, String pkg) {
        if (params.length == 0 || !ClipData.class.isAssignableFrom(params[0])) return null;
        Object[] args = new Object[params.length];
        args[0] = clip;
        int strCount = 0;
        for (int i = 1; i < params.length; i++) {
            Class<?> p = params[i];
            if (p == String.class) {
                args[i] = (strCount == 0) ? pkg : null;
                strCount++;
            } else if (p == int.class || p == Integer.class) {
                args[i] = 0;
            } else if (p == boolean.class || p == Boolean.class) {
                args[i] = false;
            } else {
                args[i] = null;
            }
        }
        return args;
    }

    private static Object[] buildGetClipArgs(Class<?>[] params, String pkg) {
        Object[] args = new Object[params.length];
        int strCount = 0;
        for (int i = 0; i < params.length; i++) {
            Class<?> p = params[i];
            if (p == String.class) {
                args[i] = (strCount == 0) ? pkg : null;
                strCount++;
            } else if (p == int.class || p == Integer.class) {
                args[i] = 0;
            } else if (p == boolean.class || p == Boolean.class) {
                args[i] = false;
            } else {
                args[i] = null;
            }
        }
        return args;
    }
}
