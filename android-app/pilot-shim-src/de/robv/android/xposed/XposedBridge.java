package de.robv.android.xposed;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Member;
import java.lang.reflect.Method;
import java.util.Collections;
import java.util.HashSet;
import java.util.Set;

public final class XposedBridge {
    public static final ClassLoader BOOTCLASSLOADER = ClassLoader.getSystemClassLoader();
    public static int XPOSED_BRIDGE_VERSION = 82;

    private static volatile Class<?> bridgeClass;

    private XposedBridge() {}

    public static void __setBridgeClass(Class<?> cls) {
        bridgeClass = cls;
    }

    static Object __callBridge(String methodName, Class<?>[] paramTypes, Object... args) {
        try {
            return __callBridgeThrowing(methodName, paramTypes, args);
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    static Object __callBridgeThrowing(String methodName, Class<?>[] paramTypes, Object... args)
        throws Throwable {
        Class<?> cls = bridgeClass;
        if (cls == null) {
            throw new IllegalStateException("PilotBridge not initialized on Xposed shim");
        }
        try {
            Method m = cls.getMethod(methodName, paramTypes);
            return m.invoke(null, args);
        } catch (InvocationTargetException ite) {
            Throwable cause = ite.getCause();
            throw cause != null ? cause : ite;
        }
    }

    public static int getXposedVersion() {
        return 82;
    }

    public static void log(String text) {
        __callBridge("log", new Class<?>[]{String.class}, text);
    }

    public static void log(Throwable t) {
        __callBridge("log", new Class<?>[]{Throwable.class}, t);
    }

    public static XC_MethodHook.Unhook hookMethod(Member hookMethod, XC_MethodHook callback) {
        Object realUnhook = __callBridge(
            "hookMethod",
            new Class<?>[]{Member.class, Object.class},
            hookMethod,
            callback
        );
        return realUnhook != null ? callback.new Unhook(realUnhook) : null;
    }

    public static void unhookMethod(Member hookMethod, XC_MethodHook callback) {
        // Unhook via returned Unhook handle when using shim.
    }

    public static Set<XC_MethodHook.Unhook> hookAllMethods(
        Class<?> hookClass,
        String methodName,
        XC_MethodHook callback
    ) {
        Set<?> raw = (Set<?>) __callBridge(
            "hookAllMethods",
            new Class<?>[]{Class.class, String.class, Object.class},
            hookClass,
            methodName,
            callback
        );
        return wrapUnhooks(callback, raw);
    }

    public static Set<XC_MethodHook.Unhook> hookAllConstructors(
        Class<?> hookClass,
        XC_MethodHook callback
    ) {
        Set<?> raw = (Set<?>) __callBridge(
            "hookAllConstructors",
            new Class<?>[]{Class.class, Object.class},
            hookClass,
            callback
        );
        return wrapUnhooks(callback, raw);
    }

    private static Set<XC_MethodHook.Unhook> wrapUnhooks(XC_MethodHook callback, Set<?> raw) {
        if (raw == null || raw.isEmpty()) return Collections.emptySet();
        Set<XC_MethodHook.Unhook> out = new HashSet<>();
        for (Object u : raw) {
            if (u != null) out.add(callback.new Unhook(u));
        }
        return out;
    }

    public static Object invokeOriginalMethod(Member method, Object thisObject, Object[] args)
        throws NullPointerException, IllegalAccessException, IllegalArgumentException, InvocationTargetException {
        try {
            return __callBridgeThrowing(
                "invokeOriginalMethod",
                new Class<?>[]{Member.class, Object.class, Object[].class},
                method,
                thisObject,
                args
            );
        } catch (NullPointerException | IllegalAccessException | IllegalArgumentException | InvocationTargetException e) {
            throw e;
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new InvocationTargetException(t);
        }
    }
}
