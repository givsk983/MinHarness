package de.robv.android.xposed;

import android.os.Bundle;
import de.robv.android.xposed.callbacks.XCallback;
import java.lang.reflect.Member;

public abstract class XC_MethodHook extends XCallback {
    public XC_MethodHook() {
        super();
    }

    public XC_MethodHook(int priority) {
        super(priority);
    }

    protected void beforeHookedMethod(MethodHookParam param) throws Throwable {}

    protected void afterHookedMethod(MethodHookParam param) throws Throwable {}

    public static final class MethodHookParam extends XCallback.Param {
        private final Object realParam;
        public Member method;
        public Object thisObject;
        public Object[] args;

        public MethodHookParam(Object realParam, Member method, Object thisObject, Object[] args) {
            this.realParam = realParam;
            this.method = method;
            this.thisObject = thisObject;
            this.args = args;
        }

        public Object getResult() {
            return XposedBridge.__callBridge("paramGetResult", new Class<?>[]{Object.class}, realParam);
        }

        public void setResult(Object result) {
            XposedBridge.__callBridge("paramSetResult", new Class<?>[]{Object.class, Object.class}, realParam, result);
        }

        public Throwable getThrowable() {
            return (Throwable) XposedBridge.__callBridge("paramGetThrowable", new Class<?>[]{Object.class}, realParam);
        }

        public boolean hasThrowable() {
            Object b = XposedBridge.__callBridge("paramHasThrowable", new Class<?>[]{Object.class}, realParam);
            return Boolean.TRUE.equals(b);
        }

        public void setThrowable(Throwable throwable) {
            XposedBridge.__callBridge("paramSetThrowable", new Class<?>[]{Object.class, Throwable.class}, realParam, throwable);
        }

        public Object getResultOrThrowable() throws Throwable {
            Throwable t = getThrowable();
            if (t != null) throw t;
            return getResult();
        }

        @Override
        public Bundle getExtra() {
            return (Bundle) XposedBridge.__callBridge("paramGetExtra", new Class<?>[]{Object.class}, realParam);
        }
    }

    public final class Unhook {
        private final Object realUnhook;

        public Unhook(Object realUnhook) {
            this.realUnhook = realUnhook;
        }

        public Member getHookedMethod() {
            return (Member) XposedBridge.__callBridge("unhookGetMethod", new Class<?>[]{Object.class}, realUnhook);
        }

        public XC_MethodHook getCallback() {
            return XC_MethodHook.this;
        }

        public void unhook() {
            XposedBridge.__callBridge("unhook", new Class<?>[]{Object.class}, realUnhook);
        }
    }
}
