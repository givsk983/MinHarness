package com.minharness.app.pilot;

import android.os.Bundle;
import de.robv.android.xposed.XC_MethodHook;
import de.robv.android.xposed.XposedBridge;
import de.robv.android.xposed.XposedHelpers;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Member;
import java.lang.reflect.Method;
import java.util.Set;

/**
 * Runtime bridge between un-rewritten `de.robv.android.xposed.*` shim classes (loaded into
 * `InMemoryDexClassLoader` for dynamic scripts) and LSPosed's obfuscated/rewritten Xposed API
 * classes inside `MinHarness.apk`.
 */
public final class PilotBridge {
    private PilotBridge() {}

    public static void log(String text) {
        XposedBridge.log(text);
    }

    public static void log(Throwable t) {
        XposedBridge.log(t);
    }

    public static Class<?> findClassIfExists(String className, ClassLoader cl) {
        return XposedHelpers.findClassIfExists(className, cl);
    }

    public static Object invokeRealHelpers(String methodName, Class<?>[] paramTypes, Object... args)
        throws Throwable {
        try {
            Method m = XposedHelpers.class.getMethod(methodName, paramTypes);
            return m.invoke(null, args);
        } catch (InvocationTargetException e) {
            Throwable cause = e.getCause();
            throw cause != null ? cause : e;
        }
    }

    public static Object invokeOriginalMethod(Member method, Object thisObject, Object[] args)
        throws Throwable {
        try {
            Method m = XposedBridge.class.getMethod(
                "invokeOriginalMethod",
                Member.class,
                Object.class,
                Object[].class
            );
            return m.invoke(null, method, thisObject, args);
        } catch (InvocationTargetException e) {
            Throwable cause = e.getCause();
            throw cause != null ? cause : e;
        }
    }

    public static Object hookMethod(Member m, Object shimCb) {
        return XposedBridge.hookMethod(m, wrapShimCallback(shimCb));
    }

    public static Set<?> hookAllMethods(Class<?> c, String methodName, Object shimCb) {
        return XposedBridge.hookAllMethods(c, methodName, wrapShimCallback(shimCb));
    }

    public static Set<?> hookAllConstructors(Class<?> c, Object shimCb) {
        return XposedBridge.hookAllConstructors(c, wrapShimCallback(shimCb));
    }

    public static Object findAndHookMethod(Class<?> c, String methodName, Object... paramsAndShimCb) {
        Object[] converted = convertTrailingCallback(paramsAndShimCb);
        return XposedHelpers.findAndHookMethod(c, methodName, converted);
    }

    public static Object findAndHookMethod(
        String className,
        ClassLoader cl,
        String methodName,
        Object... paramsAndShimCb
    ) throws Throwable {
        Class<?> c = (Class<?>) invokeRealHelpers(
            "findClass",
            new Class<?>[]{String.class, ClassLoader.class},
            className,
            cl
        );
        return findAndHookMethod(c, methodName, paramsAndShimCb);
    }

    public static Object findAndHookConstructor(Class<?> c, Object... paramsAndShimCb)
        throws Throwable {
        Object[] converted = convertTrailingCallback(paramsAndShimCb);
        return invokeRealHelpers(
            "findAndHookConstructor",
            new Class<?>[]{Class.class, Object[].class},
            c,
            converted
        );
    }

    public static Object findAndHookConstructor(
        String className,
        ClassLoader cl,
        Object... paramsAndShimCb
    ) throws Throwable {
        Class<?> c = (Class<?>) invokeRealHelpers(
            "findClass",
            new Class<?>[]{String.class, ClassLoader.class},
            className,
            cl
        );
        return findAndHookConstructor(c, paramsAndShimCb);
    }

    public static Object paramGetResult(Object realParam) {
        return ((XC_MethodHook.MethodHookParam) realParam).getResult();
    }

    public static void paramSetResult(Object realParam, Object result) {
        ((XC_MethodHook.MethodHookParam) realParam).setResult(result);
    }

    public static Throwable paramGetThrowable(Object realParam) {
        return ((XC_MethodHook.MethodHookParam) realParam).getThrowable();
    }

    public static boolean paramHasThrowable(Object realParam) {
        return ((XC_MethodHook.MethodHookParam) realParam).hasThrowable();
    }

    public static void paramSetThrowable(Object realParam, Throwable t) {
        ((XC_MethodHook.MethodHookParam) realParam).setThrowable(t);
    }

    public static Bundle paramGetExtra(Object realParam) {
        return ((XC_MethodHook.MethodHookParam) realParam).getExtra();
    }

    public static void unhook(Object realUnhook) {
        ((XC_MethodHook.Unhook) realUnhook).unhook();
    }

    public static Member unhookGetMethod(Object realUnhook) {
        return ((XC_MethodHook.Unhook) realUnhook).getHookedMethod();
    }

    private static Object[] convertTrailingCallback(Object[] paramsAndShimCb) {
        if (paramsAndShimCb == null || paramsAndShimCb.length == 0) {
            throw new IllegalArgumentException("no parameters/callback specified");
        }
        Object[] out = new Object[paramsAndShimCb.length];
        System.arraycopy(paramsAndShimCb, 0, out, 0, paramsAndShimCb.length);
        out[out.length - 1] = wrapShimCallback(paramsAndShimCb[paramsAndShimCb.length - 1]);
        return out;
    }

    public static XC_MethodHook wrapShimCallback(final Object shimCallback) {
        if (shimCallback == null) {
            throw new IllegalArgumentException("callback must not be null");
        }
        if (shimCallback instanceof XC_MethodHook) {
            return (XC_MethodHook) shimCallback;
        }
        int priority = 50;
        try {
            Field pf = findFieldInHierarchy(shimCallback.getClass(), "priority");
            if (pf != null) {
                pf.setAccessible(true);
                priority = pf.getInt(shimCallback);
            }
        } catch (Throwable ignored) {
        }

        final ClassLoader shimLoader = shimCallback.getClass().getClassLoader();
        return new XC_MethodHook(priority) {
            @Override
            protected void beforeHookedMethod(MethodHookParam realParam) throws Throwable {
                dispatch("beforeHookedMethod", realParam);
            }

            @Override
            protected void afterHookedMethod(MethodHookParam realParam) throws Throwable {
                dispatch("afterHookedMethod", realParam);
            }

            private void dispatch(String methodName, MethodHookParam realParam) throws Throwable {
                Class<?> shimParamCls = shimLoader.loadClass(
                    "de.robv.android.xposed.XC_MethodHook$MethodHookParam"
                );
                Object shimParam = shimParamCls.getDeclaredConstructor(
                    Object.class,
                    Member.class,
                    Object.class,
                    Object[].class
                ).newInstance(
                    realParam,
                    realParam.method,
                    realParam.thisObject,
                    realParam.args
                );

                Method cbMethod = findMethodInHierarchy(
                    shimCallback.getClass(),
                    methodName,
                    shimParamCls
                );
                if (cbMethod == null) {
                    throw new NoSuchMethodException(
                        shimCallback.getClass().getName() + "." + methodName
                    );
                }
                cbMethod.setAccessible(true);
                try {
                    cbMethod.invoke(shimCallback, shimParam);
                } catch (InvocationTargetException ite) {
                    Throwable cause = ite.getCause();
                    throw cause != null ? cause : ite;
                } finally {
                    Field argsField = shimParamCls.getField("args");
                    realParam.args = (Object[]) argsField.get(shimParam);
                }
            }
        };
    }

    private static Field findFieldInHierarchy(Class<?> cls, String name) {
        Class<?> cur = cls;
        while (cur != null && cur != Object.class) {
            try {
                return cur.getDeclaredField(name);
            } catch (NoSuchFieldException ignored) {
                cur = cur.getSuperclass();
            }
        }
        return null;
    }

    private static Method findMethodInHierarchy(Class<?> cls, String name, Class<?> paramType) {
        Class<?> cur = cls;
        while (cur != null && cur != Object.class) {
            try {
                return cur.getDeclaredMethod(name, paramType);
            } catch (NoSuchMethodException ignored) {
                cur = cur.getSuperclass();
            }
        }
        return null;
    }
}
