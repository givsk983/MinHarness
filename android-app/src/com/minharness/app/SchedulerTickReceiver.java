package com.minharness.app;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import org.json.JSONObject;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * AlarmManager fallback receiver waking the Rust scheduler via `/api/scheduler/tick`
 * if kernel alarm timerfd is restricted on an OEM ROM.
 */
public class SchedulerTickReceiver extends BroadcastReceiver {
    private static final ExecutorService EXEC = Executors.newSingleThreadExecutor();

    @Override
    public void onReceive(Context context, Intent intent) {
        if (context == null) return;
        final PendingResult pr = goAsync();
        final Context appCtx = context.getApplicationContext();
        EXEC.execute(() -> {
            try {
                DaemonManager.init(appCtx);
                HarnessApi.setAuthToken(DaemonManager.getOrCreateAuthToken(appCtx));
                JSONObject res = HarnessApi.triggerSchedulerTick();
                long nextMs = res.optLong("next_wake_at_ms", 0L);
                SentinelMonitor.scheduleNextAlarmFallback(appCtx, nextMs);
            } catch (Throwable ignored) {
            } finally {
                pr.finish();
            }
        });
    }
}
