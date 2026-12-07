package com.minharness.app;

import android.app.Notification;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.os.Bundle;
import android.provider.Settings;
import android.service.notification.NotificationListenerService;
import android.service.notification.StatusBarNotification;
import org.json.JSONObject;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Zero-token local notification sentinel forwarding incoming non-ongoing notifications
 * (excluding MinHarness itself to prevent feedback loops) to the Rust scheduler's
 * `/api/sentinel/event` filter endpoint.
 */
public class MinHarnessNotificationListener extends NotificationListenerService {
    private static final ExecutorService EXEC = Executors.newSingleThreadExecutor();

    @Override
    public void onNotificationPosted(StatusBarNotification sbn) {
        if (sbn == null) return;
        String pkg = sbn.getPackageName();
        if (pkg == null || pkg.isEmpty() || getPackageName().equalsIgnoreCase(pkg)) {
            return;
        }
        Notification n = sbn.getNotification();
        if (n == null) return;
        if ((n.flags & Notification.FLAG_ONGOING_EVENT) != 0) {
            return;
        }

        Bundle extras = n.extras;
        String title = "";
        String text = "";
        if (extras != null) {
            CharSequence tc = extras.getCharSequence(Notification.EXTRA_TITLE);
            if (tc != null) title = tc.toString();
            CharSequence big = extras.getCharSequence(Notification.EXTRA_BIG_TEXT);
            CharSequence body = big != null ? big : extras.getCharSequence(Notification.EXTRA_TEXT);
            if (body != null) text = body.toString();
        }
        if (title.trim().isEmpty() && text.trim().isEmpty()) {
            return;
        }

        final String key = sbn.getKey() != null ? sbn.getKey() : String.valueOf(sbn.getId());
        final long postedAt = sbn.getPostTime();
        final String fTitle = title;
        final String fText = text;
        final Context appCtx = getApplicationContext();

        EXEC.execute(() -> {
            try {
                DaemonManager.init(appCtx);
                HarnessApi.setAuthToken(DaemonManager.getOrCreateAuthToken(appCtx));
                JSONObject ev = new JSONObject();
                ev.put("kind", "notification");
                ev.put("package", pkg);
                ev.put("title", fTitle);
                ev.put("text", fText);
                ev.put("key", key);
                ev.put("posted_at_ms", postedAt);
                HarnessApi.postSentinelEvent(ev);
            } catch (Throwable ignored) {
            }
        });
    }

    public static boolean isEnabled(Context ctx) {
        if (ctx == null) return false;
        try {
            String flat = Settings.Secure.getString(
                ctx.getContentResolver(),
                "enabled_notification_listeners"
            );
            if (flat == null || flat.isEmpty()) return false;
            String expected = new ComponentName(ctx, MinHarnessNotificationListener.class).flattenToString();
            return flat.contains(expected);
        } catch (Throwable ignored) {
            return false;
        }
    }

    public static void openSettings(Context ctx) {
        if (ctx == null) return;
        try {
            Intent i = new Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS);
            i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            ctx.startActivity(i);
        } catch (Throwable ignored) {
        }
    }
}
