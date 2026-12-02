package de.robv.android.xposed.callbacks;

import android.os.Bundle;

public abstract class XCallback implements Comparable<XCallback> {
    public static final int PRIORITY_DEFAULT = 50;
    public static final int PRIORITY_LOWEST = -10000;
    public static final int PRIORITY_HIGHEST = 10000;

    public final int priority;

    protected XCallback() {
        this.priority = PRIORITY_DEFAULT;
    }

    protected XCallback(int priority) {
        this.priority = priority;
    }

    @Override
    public int compareTo(XCallback other) {
        if (this == other) return 0;
        if (other.priority != this.priority) {
            return other.priority < this.priority ? -1 : 1;
        }
        return System.identityHashCode(this) < System.identityHashCode(other) ? -1 : 1;
    }

    public static class Param {
        public final Object[] callbacks = null;
        private Bundle extra;

        public synchronized Bundle getExtra() {
            if (extra == null) extra = new Bundle();
            return extra;
        }
    }
}
