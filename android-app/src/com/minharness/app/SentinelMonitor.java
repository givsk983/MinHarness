package com.minharness.app;

import android.app.AlarmManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkRequest;
import android.net.wifi.WifiInfo;
import android.net.wifi.WifiManager;
import android.os.Build;
import org.json.JSONObject;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Registers zero-polling Wi-Fi state callbacks and schedules AlarmManager fallback wakeups
 * for scheduled Cron jobs.
 */
public final class SentinelMonitor {
    private static final int ALARM_REQ_CODE = 4041;
    private static final AtomicBoolean STARTED = new AtomicBoolean(false);
    private static final ExecutorService EXEC = Executors.newSingleThreadExecutor();

    private SentinelMonitor() {}

    public static void start(Context ctx) {
        if (ctx == null || !STARTED.compareAndSet(false, true)) {
            return;
        }
        final Context appCtx = ctx.getApplicationContext();
        try {
            ConnectivityManager cm = (ConnectivityManager) appCtx.getSystemService(Context.CONNECTIVITY_SERVICE);
            if (cm == null) return;
            NetworkRequest req = new NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .build();
            cm.registerNetworkCallback(req, new ConnectivityManager.NetworkCallback() {
                @Override
                public void onAvailable(Network network) {
                    emitWifiEvent(appCtx, true);
                }

                @Override
                public void onLost(Network network) {
                    emitWifiEvent(appCtx, false);
                }
            });
        } catch (Throwable ignored) {
        }
    }

    @SuppressWarnings("deprecation")
    private static void emitWifiEvent(Context appCtx, boolean connected) {
        EXEC.execute(() -> {
            try {
                DaemonManager.init(appCtx);
                HarnessApi.setAuthToken(DaemonManager.getOrCreateAuthToken(appCtx));
                String ssid = null;
                String bssid = null;
                if (connected) {
                    try {
                        WifiManager wm = (WifiManager) appCtx.getApplicationContext().getSystemService(Context.WIFI_SERVICE);
                        if (wm != null) {
                            WifiInfo wi = wm.getConnectionInfo();
                            if (wi != null) {
                                String rawSsid = wi.getSSID();
                                if (rawSsid != null && !"<unknown ssid>".equalsIgnoreCase(rawSsid)) {
                                    ssid = rawSsid.replace("\"", "");
                                }
                                bssid = wi.getBSSID();
                            }
                        }
                    } catch (Throwable ignored) {
                    }
                }
                JSONObject ev = new JSONObject();
                ev.put("kind", "wifi");
                ev.put("connected", connected);
                if (ssid != null) ev.put("ssid", ssid);
                if (bssid != null) ev.put("bssid", bssid);
                HarnessApi.postSentinelEvent(ev);
            } catch (Throwable ignored) {
            }
        });
    }

    public static void scheduleNextAlarmFallback(Context ctx, long nextWakeAtMs) {
        if (ctx == null) return;
        AlarmManager am = (AlarmManager) ctx.getSystemService(Context.ALARM_SERVICE);
        if (am == null) return;

        Intent i = new Intent(ctx.getApplicationContext(), SchedulerTickReceiver.class);
        PendingIntent pi = PendingIntent.getBroadcast(
            ctx.getApplicationContext(),
            ALARM_REQ_CODE,
            i,
            PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT
        );
        if (nextWakeAtMs <= 0L) {
            try {
                am.cancel(pi);
            } catch (Throwable ignored) {
            }
            return;
        }

        long triggerAt = Math.max(System.currentTimeMillis() + 5_000L, nextWakeAtMs);
        try {
            if (Build.VERSION.SDK_INT >= 31 && am.canScheduleExactAlarms()) {
                am.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, triggerAt, pi);
            } else {
                am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, triggerAt, pi);
            }
        } catch (Throwable ignored) {
        }
    }
}
