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

    private static Object real(String name, Class<?>[] types, Object... args) {
        return XposedBridge.__callBridge(
            "invokeRealHelpers",
            new Class<?>[]{String.class, Class[].class, Object[].class},
            name,
            types,
            args
        );
    }

    public static Class<?> findClass(String className, ClassLoader classLoader) {
        return (Class<?>) real("findClass", new Class<?>[]{String.class, ClassLoader.class}, className, classLoader);
    }

    public static Class<?> findClassIfExists(String className, ClassLoader classLoader) {
        return (Class<?>) XposedBridge.__callBridge(
            "findClassIfExists",
            new Class<?>[]{String.class, ClassLoader.class},
            className,
            classLoader
        );
    }

    public static Field findField(Class<?> clazz, String fieldName) {
        return (Field) real("findField", new Class<?>[]{Class.class, String.class}, clazz, fieldName);
    }

    public static Field findFieldIfExists(Class<?> clazz, String fieldName) {
        return (Field) real("findFieldIfExists", new Class<?>[]{Class.class, String.class}, clazz, fieldName);
    }

    public static Field findFirstFieldByExactType(Class<?> clazz, Class<?> type) {
        return (Field) real("findFirstFieldByExactType", new Class<?>[]{Class.class, Class.class}, clazz, type);
    }

    public static Method findMethodExact(Class<?> clazz, String methodName, Object... parameterTypes) {
        return (Method) real("findMethodExact", new Class<?>[]{Class.class, String.class, Object[].class}, clazz, methodName, parameterTypes);
    }

    public static Method findMethodExact(String className, ClassLoader classLoader, String methodName, Object... parameterTypes) {
        return (Method) real("findMethodExact", new Class<?>[]{String.class, ClassLoader.class, String.class, Object[].class}, className, classLoader, methodName, parameterTypes);
    }

    public static Method findMethodExactIfExists(Class<?> clazz, String methodName, Object... parameterTypes) {
        return (Method) real("findMethodExactIfExists", new Class<?>[]{Class.class, String.class, Object[].class}, clazz, methodName, parameterTypes);
    }

    public static Method findMethodExactIfExists(String className, ClassLoader classLoader, String methodName, Object... parameterTypes) {
        return (Method) real("findMethodExactIfExists", new Class<?>[]{String.class, ClassLoader.class, String.class, Object[].class}, className, classLoader, methodName, parameterTypes);
    }

    public static Method findMethodBestMatch(Class<?> clazz, String methodName, Class<?>... parameterTypes) {
        return (Method) real("findMethodBestMatch", new Class<?>[]{Class.class, String.class, Class[].class}, clazz, methodName, parameterTypes);
    }

    public static Method findMethodBestMatch(Class<?> clazz, String methodName, Object... args) {
        return (Method) real("findMethodBestMatch", new Class<?>[]{Class.class, String.class, Object[].class}, clazz, methodName, args);
    }

    public static Constructor<?> findConstructorExact(Class<?> clazz, Object... parameterTypes) {
        return (Constructor<?>) real("findConstructorExact", new Class<?>[]{Class.class, Object[].class}, clazz, parameterTypes);
    }

    public static Constructor<?> findConstructorExact(String className, ClassLoader classLoader, Object... parameterTypes) {
        return (Constructor<?>) real("findConstructorExact", new Class<?>[]{String.class, ClassLoader.class, Object[].class}, className, classLoader, parameterTypes);
    }

    public static Constructor<?> findConstructorBestMatch(Class<?> clazz, Object... args) {
        return (Constructor<?>) real("findConstructorBestMatch", new Class<?>[]{Class.class, Object[].class}, clazz, args);
    }

    public static XC_MethodHook.Unhook findAndHookMethod(Class<?> clazz, String methodName, Object... parameterTypesAndCallback) {
        XC_MethodHook cb = (XC_MethodHook) parameterTypesAndCallback[parameterTypesAndCallback.length - 1];
        Object realUnhook = XposedBridge.__callBridge(
            "findAndHookMethod",
            new Class<?>[]{Class.class, String.class, Object[].class},
            clazz,
            methodName,
            parameterTypesAndCallback
        );
        return realUnhook != null ? cb.new Unhook(realUnhook) : null;
    }

    public static XC_MethodHook.Unhook findAndHookMethod(String className, ClassLoader classLoader, String methodName, Object... parameterTypesAndCallback) {
        XC_MethodHook cb = (XC_MethodHook) parameterTypesAndCallback[parameterTypesAndCallback.length - 1];
        Object realUnhook = XposedBridge.__callBridge(
            "findAndHookMethod",
            new Class<?>[]{String.class, ClassLoader.class, String.class, Object[].class},
            className,
            classLoader,
            methodName,
            parameterTypesAndCallback
        );
        return realUnhook != null ? cb.new Unhook(realUnhook) : null;
    }

    public static XC_MethodHook.Unhook findAndHookConstructor(Class<?> clazz, Object... parameterTypesAndCallback) {
        XC_MethodHook cb = (XC_MethodHook) parameterTypesAndCallback[parameterTypesAndCallback.length - 1];
        Object realUnhook = XposedBridge.__callBridge(
            "findAndHookConstructor",
            new Class<?>[]{Class.class, Object[].class},
            clazz,
            parameterTypesAndCallback
        );
        return realUnhook != null ? cb.new Unhook(realUnhook) : null;
    }

    public static XC_MethodHook.Unhook findAndHookConstructor(String className, ClassLoader classLoader, Object... parameterTypesAndCallback) {
        XC_MethodHook cb = (XC_MethodHook) parameterTypesAndCallback[parameterTypesAndCallback.length - 1];
        Object realUnhook = XposedBridge.__callBridge(
            "findAndHookConstructor",
            new Class<?>[]{String.class, ClassLoader.class, Object[].class},
            className,
            classLoader,
            parameterTypesAndCallback
        );
        return realUnhook != null ? cb.new Unhook(realUnhook) : null;
    }

    public static void setObjectField(Object obj, String fieldName, Object value) {
        real("setObjectField", new Class<?>[]{Object.class, String.class, Object.class}, obj, fieldName, value);
    }

    public static void setBooleanField(Object obj, String fieldName, boolean value) {
        real("setBooleanField", new Class<?>[]{Object.class, String.class, boolean.class}, obj, fieldName, value);
    }

    public static void setByteField(Object obj, String fieldName, byte value) {
        real("setByteField", new Class<?>[]{Object.class, String.class, byte.class}, obj, fieldName, value);
    }

    public static void setCharField(Object obj, String fieldName, char value) {
        real("setCharField", new Class<?>[]{Object.class, String.class, char.class}, obj, fieldName, value);
    }

    public static void setShortField(Object obj, String fieldName, short value) {
        real("setShortField", new Class<?>[]{Object.class, String.class, short.class}, obj, fieldName, value);
    }

    public static void setIntField(Object obj, String fieldName, int value) {
        real("setIntField", new Class<?>[]{Object.class, String.class, int.class}, obj, fieldName, value);
    }

    public static void setLongField(Object obj, String fieldName, long value) {
        real("setLongField", new Class<?>[]{Object.class, String.class, long.class}, obj, fieldName, value);
    }

    public static void setFloatField(Object obj, String fieldName, float value) {
        real("setFloatField", new Class<?>[]{Object.class, String.class, float.class}, obj, fieldName, value);
    }

    public static void setDoubleField(Object obj, String fieldName, double value) {
        real("setDoubleField", new Class<?>[]{Object.class, String.class, double.class}, obj, fieldName, value);
    }

    public static Object getObjectField(Object obj, String fieldName) {
        return real("getObjectField", new Class<?>[]{Object.class, String.class}, obj, fieldName);
    }

    public static boolean getBooleanField(Object obj, String fieldName) {
        return Boolean.TRUE.equals(real("getBooleanField", new Class<?>[]{Object.class, String.class}, obj, fieldName));
    }

    public static byte getByteField(Object obj, String fieldName) {
        return ((Number) real("getByteField", new Class<?>[]{Object.class, String.class}, obj, fieldName)).byteValue();
    }

    public static char getCharField(Object obj, String fieldName) {
        return (Character) real("getCharField", new Class<?>[]{Object.class, String.class}, obj, fieldName);
    }

    public static short getShortField(Object obj, String fieldName) {
        return ((Number) real("getShortField", new Class<?>[]{Object.class, String.class}, obj, fieldName)).shortValue();
    }

    public static int getIntField(Object obj, String fieldName) {
        return ((Number) real("getIntField", new Class<?>[]{Object.class, String.class}, obj, fieldName)).intValue();
    }

    public static long getLongField(Object obj, String fieldName) {
        return ((Number) real("getLongField", new Class<?>[]{Object.class, String.class}, obj, fieldName)).longValue();
    }

    public static float getFloatField(Object obj, String fieldName) {
        return ((Number) real("getFloatField", new Class<?>[]{Object.class, String.class}, obj, fieldName)).floatValue();
    }

    public static double getDoubleField(Object obj, String fieldName) {
        return ((Number) real("getDoubleField", new Class<?>[]{Object.class, String.class}, obj, fieldName)).doubleValue();
    }

    public static void setStaticObjectField(Class<?> clazz, String fieldName, Object value) {
        real("setStaticObjectField", new Class<?>[]{Class.class, String.class, Object.class}, clazz, fieldName, value);
    }

    public static void setStaticBooleanField(Class<?> clazz, String fieldName, boolean value) {
        real("setStaticBooleanField", new Class<?>[]{Class.class, String.class, boolean.class}, clazz, fieldName, value);
    }

    public static void setStaticIntField(Class<?> clazz, String fieldName, int value) {
        real("setStaticIntField", new Class<?>[]{Class.class, String.class, int.class}, clazz, fieldName, value);
    }

    public static void setStaticLongField(Class<?> clazz, String fieldName, long value) {
        real("setStaticLongField", new Class<?>[]{Class.class, String.class, long.class}, clazz, fieldName, value);
    }

    public static Object getStaticObjectField(Class<?> clazz, String fieldName) {
        return real("getStaticObjectField", new Class<?>[]{Class.class, String.class}, clazz, fieldName);
    }

    public static boolean getStaticBooleanField(Class<?> clazz, String fieldName) {
        return Boolean.TRUE.equals(real("getStaticBooleanField", new Class<?>[]{Class.class, String.class}, clazz, fieldName));
    }

    public static int getStaticIntField(Class<?> clazz, String fieldName) {
        return ((Number) real("getStaticIntField", new Class<?>[]{Class.class, String.class}, clazz, fieldName)).intValue();
    }

    public static long getStaticLongField(Class<?> clazz, String fieldName) {
        return ((Number) real("getStaticLongField", new Class<?>[]{Class.class, String.class}, clazz, fieldName)).longValue();
    }

    public static Object callMethod(Object obj, String methodName, Object... args) {
        return real("callMethod", new Class<?>[]{Object.class, String.class, Object[].class}, obj, methodName, args);
    }

    public static Object callMethod(Object obj, String methodName, Class<?>[] parameterTypes, Object... args) {
        return real("callMethod", new Class<?>[]{Object.class, String.class, Class[].class, Object[].class}, obj, methodName, parameterTypes, args);
    }

    public static Object callStaticMethod(Class<?> clazz, String methodName, Object... args) {
        return real("callStaticMethod", new Class<?>[]{Class.class, String.class, Object[].class}, clazz, methodName, args);
    }

    public static Object callStaticMethod(Class<?> clazz, String methodName, Class<?>[] parameterTypes, Object... args) {
        return real("callStaticMethod", new Class<?>[]{Class.class, String.class, Class[].class, Object[].class}, clazz, methodName, parameterTypes, args);
    }

    public static Object newInstance(Class<?> clazz, Object... args) {
        return real("newInstance", new Class<?>[]{Class.class, Object[].class}, clazz, args);
    }

    public static Object newInstance(Class<?> clazz, Class<?>[] parameterTypes, Object... args) {
        return real("newInstance", new Class<?>[]{Class.class, Class[].class, Object[].class}, clazz, parameterTypes, args);
    }

    public static Object setAdditionalInstanceField(Object obj, String key, Object value) {
        return real("setAdditionalInstanceField", new Class<?>[]{Object.class, String.class, Object.class}, obj, key, value);
    }

    public static Object getAdditionalInstanceField(Object obj, String key) {
        return real("getAdditionalInstanceField", new Class<?>[]{Object.class, String.class}, obj, key);
    }

    public static Object removeAdditionalInstanceField(Object obj, String key) {
        return real("removeAdditionalInstanceField", new Class<?>[]{Object.class, String.class}, obj, key);
    }

    public static Object setAdditionalStaticField(Object obj, String key, Object value) {
        return real("setAdditionalStaticField", new Class<?>[]{Object.class, String.class, Object.class}, obj, key, value);
    }

    public static Object getAdditionalStaticField(Object obj, String key) {
        return real("getAdditionalStaticField", new Class<?>[]{Object.class, String.class}, obj, key);
    }

    public static Object removeAdditionalStaticField(Object obj, String key) {
        return real("removeAdditionalStaticField", new Class<?>[]{Object.class, String.class}, obj, key);
    }

    public static Object setAdditionalStaticField(Class<?> clazz, String key, Object value) {
        return real("setAdditionalStaticField", new Class<?>[]{Class.class, String.class, Object.class}, clazz, key, value);
    }

    public static Object getAdditionalStaticField(Class<?> clazz, String key) {
        return real("getAdditionalStaticField", new Class<?>[]{Class.class, String.class}, clazz, key);
    }

    public static Object removeAdditionalStaticField(Class<?> clazz, String key) {
        return real("removeAdditionalStaticField", new Class<?>[]{Class.class, String.class}, clazz, key);
    }

    public static Class<?>[] getParameterTypes(Object... args) {
        return (Class<?>[]) real("getParameterTypes", new Class<?>[]{Object[].class}, (Object) args);
    }
}
