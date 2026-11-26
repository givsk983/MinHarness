package com.minharness.app;

import android.os.SystemClock;
import org.json.JSONObject;
import java.net.HttpURLConnection;
import java.util.concurrent.CopyOnWriteArraySet;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Process-wide shared SSE event bus for MainActivity and FloatingControlService.
 *
 * Maintaining a single SSE stream inside the app process guarantees that the main UI
 * and floating overlay always observe the exact same event stream, while bounded socket
 * read timeouts + liveness checks recover immediately from half-open loopback sockets
 * left behind by OEM background firewalls.
 */
public final class HarnessEventHub {
    private static final long STALE_ACTIVITY_MS = 18_000L;

    private static final CopyOnWriteArraySet<HarnessApi.EventCallback> listeners =
        new CopyOnWriteArraySet<>();
    private static final AtomicReference<HttpURLConnection> activeConn = new AtomicReference<>();
    private static final ExecutorService disconnectExec = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "mh-sse-ctrl");
        t.setDaemon(true);
        return t;
    });

    private static final Object LOCK = new Object();
    private static Thread sseThread = null;
    private static AtomicBoolean loopRunning = null;
    private static volatile boolean connected = false;
    private static volatile long lastActivityElapsedMs = 0L;

    private HarnessEventHub() {}

    public static boolean isConnected() {
        return connected;
    }

    public static void addListener(HarnessApi.EventCallback listener) {
        if (listener == null) return;
        listeners.add(listener);
        ensureStarted();
        if (connected) {
            try {
                listener.onConnectionState(true);
            } catch (Throwable ignored) {
            }
        }
    }

    public static void removeListener(HarnessApi.EventCallback listener) {
        if (listener == null) return;
        listeners.remove(listener);
        if (listeners.isEmpty()) {
            stopLoop();
        }
    }

    /**
     * Checks whether the shared SSE stream has received data or keep-alive recently.
     * If it appears stale (e.g. after returning from OEM background network blocking),
     * forces an immediate reconnect on a background thread.
     */
    public static void ensureHealthy() {
        if (listeners.isEmpty()) return;
        ensureStarted();
        long age = SystemClock.elapsedRealtime() - lastActivityElapsedMs;
        if (!connected || lastActivityElapsedMs == 0L || age > STALE_ACTIVITY_MS) {
            forceReconnect();
        }
    }

    /**
     * Immediately tears down the current SSE HTTP connection (if any) and wakes up the
     * SSE reader thread so it establishes a fresh connection without waiting for timeout.
     */
    public static void forceReconnect() {
        final HttpURLConnection conn = activeConn.getAndSet(null);
        final Thread t;
        synchronized (LOCK) {
            t = sseThread;
        }
        disconnectExec.execute(() -> {
            if (conn != null) {
                try {
                    conn.disconnect();
                } catch (Exception ignored) {
                }
            }
            if (t != null) {
                t.interrupt();
            }
        });
    }

    private static void ensureStarted() {
        synchronized (LOCK) {
            if (sseThread != null && sseThread.isAlive() && loopRunning != null && loopRunning.get()) {
                return;
            }
            final AtomicBoolean flag = new AtomicBoolean(true);
            loopRunning = flag;
            Thread t = new Thread(() -> runLoop(flag), "mh-sse-hub");
            t.setDaemon(true);
            sseThread = t;
            t.start();
        }
    }

    private static void stopLoop() {
        final HttpURLConnection conn = activeConn.getAndSet(null);
        final Thread t;
        synchronized (LOCK) {
            if (loopRunning != null) {
                loopRunning.set(false);
            }
            t = sseThread;
            sseThread = null;
            loopRunning = null;
            connected = false;
        }
        disconnectExec.execute(() -> {
            if (conn != null) {
                try {
                    conn.disconnect();
                } catch (Exception ignored) {
                }
            }
            if (t != null) {
                t.interrupt();
            }
        });
    }

    private static void runLoop(AtomicBoolean running) {
        HarnessApi.streamEvents(
            new HarnessApi.EventCallback() {
                @Override
                public void onConnectionState(boolean isConn) {
                    synchronized (LOCK) {
                        if (loopRunning != running) return;
                        connected = isConn;
                    }
                    if (isConn) {
                        lastActivityElapsedMs = SystemClock.elapsedRealtime();
                    }
                    for (HarnessApi.EventCallback cb : listeners) {
                        try {
                            cb.onConnectionState(isConn);
                        } catch (Throwable ignored) {
                        }
                    }
                }

                @Override
                public void onEvent(JSONObject ev) {
                    if (!running.get()) return;
                    synchronized (LOCK) {
                        if (loopRunning != running) return;
                    }
                    lastActivityElapsedMs = SystemClock.elapsedRealtime();
                    for (HarnessApi.EventCallback cb : listeners) {
                        try {
                            cb.onEvent(ev);
                        } catch (Throwable ignored) {
                        }
                    }
                }
            },
            running,
            activeConn,
            () -> {
                if (running.get()) {
                    lastActivityElapsedMs = SystemClock.elapsedRealtime();
                }
            }
        );
    }
}
