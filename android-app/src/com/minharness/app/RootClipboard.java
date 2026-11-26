package com.minharness.app;

import android.content.ClipData;
import android.os.IBinder;
import android.util.Base64;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;

/**
 * Invoked directly by MinHarness Rust daemon via:
 *   CLASSPATH=<apk> app_process / com.minharness.app.RootClipboard <base64_utf8>
 *   CLASSPATH=<apk> app_process / com.minharness.app.RootClipboard --get
 * Sets or reads Android system clipboard on Android 11-16 without requiring any third-party IME app.
 */
public final class RootClipboard {
    public static void main(String[] args) {
        if (args == null || args.length == 0) {
            System.err.println("Usage: RootClipboard <base64> | --get");
            System.exit(1);
        }
        try {
            Class<?> smClass = Class.forName("android.os.ServiceManager");
            Method getService = smClass.getMethod("getService", String.class);
            IBinder binder = (IBinder) getService.invoke(null, "clipboard");
            if (binder == null) {
                throw new IllegalStateException("clipboard binder unavailable");
            }

            Class<?> stubClass = Class.forName("android.content.IClipboard$Stub");
            Object clipboard = stubClass.getMethod("asInterface", IBinder.class).invoke(null, binder);
            String pkg = "com.android.shell";

            if ("--get".equals(args[0])) {
                for (Method m : clipboard.getClass().getMethods()) {
                    if (!"getPrimaryClip".equals(m.getName())) continue;
                    Object[] callArgs = buildGetArgs(m.getParameterTypes(), pkg);
                    Object res = m.invoke(clipboard, callArgs);
                    String txt = "";
                    if (res instanceof ClipData) {
                        ClipData cd = (ClipData) res;
                        if (cd.getItemCount() > 0 && cd.getItemAt(0).getText() != null) {
                            txt = cd.getItemAt(0).getText().toString();
                        }
                    }
                    String b64 = Base64.encodeToString(txt.getBytes(StandardCharsets.UTF_8), Base64.NO_WRAP);
                    System.out.println("CLIP:" + b64);
                    return;
                }
                throw new NoSuchMethodException("no compatible IClipboard.getPrimaryClip signature found");
            }

            byte[] raw = Base64.decode(args[0], Base64.DEFAULT);
            String text = new String(raw, StandardCharsets.UTF_8);
            ClipData clip = ClipData.newPlainText("minharness", text);

            boolean invoked = false;
            for (Method m : clipboard.getClass().getMethods()) {
                if (!"setPrimaryClip".equals(m.getName())) continue;
                Class<?>[] params = m.getParameterTypes();
                Object[] callArgs = buildArgs(params, clip, pkg);
                if (callArgs != null) {
                    m.invoke(clipboard, callArgs);
                    invoked = true;
                    break;
                }
            }
            if (!invoked) {
                throw new NoSuchMethodException("no compatible IClipboard.setPrimaryClip signature found");
            }
            System.out.println("OK");
        } catch (Throwable t) {
            t.printStackTrace(System.err);
            System.exit(2);
        }
    }

    private static Object[] buildArgs(Class<?>[] params, ClipData clip, String pkg) {
        if (params.length == 0 || !ClipData.class.isAssignableFrom(params[0])) {
            return null;
        }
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

    private static Object[] buildGetArgs(Class<?>[] params, String pkg) {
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
