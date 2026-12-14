package com.minharness.app;

import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.graphics.Color;
import android.graphics.drawable.Icon;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;

/**
 * Builds and updates the foreground-service notification, with optional Android 16 (API 36+)
 * Live Updates (promoted ongoing status-bar chip + progress style) isolated for backward compatibility.
 */
public final class LiveUpdateNotifier {
    public static final String CHANNEL_ID_QUIET = "minharness_overlay_channel";
    public static final String CHANNEL_ID_LIVE = "minharness_live_updates_channel";
    public static final String CHANNEL_ID_AUTONOMY = "minharness_autonomy_channel";
    public static final int NOTIF_ID = 1001;

    private static final int STOP_ACTION_REQ_CODE = 1002;
    private static final String EXTRA_REQUEST_PROMOTED_ONGOING = "android.requestPromotedOngoing";

    private LiveUpdateNotifier() {}

    public static boolean isSupported() {
        return Build.VERSION.SDK_INT >= 36;
    }

    public static boolean canPostPromoted(Context ctx) {
        if (!isSupported() || ctx == null) return false;
        NotificationManager nm = (NotificationManager) ctx.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null) return false;
        try {
            return Api36.canPostPromoted(nm);
        } catch (Throwable ignored) {
            return false;
        }
    }

    public static void openPromotionSettings(Context ctx) {
        if (ctx == null) return;
        if (isSupported()) {
            try {
                Api36.openPromotionSettings(ctx);
                return;
            } catch (Throwable ignored) {
            }
        }
        try {
            Intent fallback = new Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS);
            fallback.putExtra(Settings.EXTRA_APP_PACKAGE, ctx.getPackageName());
            if (!(ctx instanceof Activity)) {
                fallback.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            }
            ctx.startActivity(fallback);
        } catch (Throwable ignored) {
        }
    }

    public static void ensureChannels(Context ctx) {
        if (ctx == null || Build.VERSION.SDK_INT < 26) return;
        NotificationManager nm = (NotificationManager) ctx.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null) return;

        NotificationChannel quiet = new NotificationChannel(
            CHANNEL_ID_QUIET,
            "MinHarness 悬浮助手",
            NotificationManager.IMPORTANCE_LOW
        );
        quiet.setShowBadge(false);
        nm.createNotificationChannel(quiet);

        NotificationChannel autonomy = new NotificationChannel(
            CHANNEL_ID_AUTONOMY,
            "MinHarness 主动自治汇报",
            NotificationManager.IMPORTANCE_DEFAULT
        );
        nm.createNotificationChannel(autonomy);

        if (isSupported()) {
            NotificationChannel live = new NotificationChannel(
                CHANNEL_ID_LIVE,
                "MinHarness 实况胶囊",
                NotificationManager.IMPORTANCE_DEFAULT
            );
            live.setSound(null, null);
            live.enableVibration(false);
            live.enableLights(false);
            live.setShowBadge(false);
            nm.createNotificationChannel(live);
        }
    }

    public static Notification buildNotification(
        Context ctx,
        boolean liveMode,
        String sessionId,
        boolean running,
        boolean awaitingApproval,
        int currentStep,
        int maxSteps,
        String shortChipText,
        String title,
        String detailText
    ) {
        ensureChannels(ctx);

        boolean useLive = liveMode && isSupported();
        String channelId = useLive ? CHANNEL_ID_LIVE : CHANNEL_ID_QUIET;

        Intent openIntent = new Intent(ctx, MainActivity.class);
        openIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent openPi = PendingIntent.getActivity(
            ctx,
            0,
            openIntent,
            PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT
        );

        String safeTitle = (title == null || title.trim().isEmpty())
            ? "MinHarness 悬浮助手"
            : title.trim();
        String safeDetail = (detailText == null || detailText.trim().isEmpty())
            ? "点击返回对话 · 连按 3 次音量下键物理急停"
            : detailText.trim();

        Notification.Builder nb = Build.VERSION.SDK_INT >= 26
            ? new Notification.Builder(ctx, channelId)
            : new Notification.Builder(ctx);
        nb.setContentTitle(safeTitle)
            .setContentText(safeDetail)
            .setSmallIcon(R.drawable.ic_notif)
            .setContentIntent(openPi)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setColorized(false);

        if ((running || awaitingApproval) && TaskSelection.valid(sessionId)) {
            Intent stopIntent = new Intent(ctx, FloatingControlService.class);
            stopIntent.setData(android.net.Uri.fromParts("minharness", sessionId, null));
            stopIntent.setAction(FloatingControlService.ACTION_STOP_TASK);
            PendingIntent stopPi = PendingIntent.getService(
                ctx,
                STOP_ACTION_REQ_CODE,
                stopIntent,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT
            );
            Notification.Action stopAction = new Notification.Action.Builder(
                Icon.createWithResource(ctx, R.drawable.ic_stop),
                "急停",
                stopPi
            ).build();
            nb.addAction(stopAction);
        }

        if (useLive) {
            try {
                Api36.applyLiveUpdate(nb, running, awaitingApproval, currentStep, maxSteps, shortChipText, safeDetail);
            } catch (Throwable ignored) {
            }
        }

        return nb.build();
    }

    public static void notifyUpdate(Context ctx, Notification notif) {
        if (ctx == null || notif == null) return;
        NotificationManager nm = (NotificationManager) ctx.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null) return;
        try {
            nm.notify(NOTIF_ID, notif);
        } catch (Throwable ignored) {
        }
    }

    public static void postAutonomyResultNotification(Context ctx, String title, String summary) {
        if (ctx == null) return;
        ensureChannels(ctx);
        NotificationManager nm = (NotificationManager) ctx.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null) return;

        Intent openIntent = new Intent(ctx, MainActivity.class);
        openIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent openPi = PendingIntent.getActivity(
            ctx,
            4042,
            openIntent,
            PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT
        );

        String safeTitle = (title == null || title.trim().isEmpty()) ? "定时/前哨任务完成" : title.trim();
        String safeBody = (summary == null || summary.trim().isEmpty()) ? "后台自治任务已执行完毕" : summary.trim();
        Notification.Builder nb = Build.VERSION.SDK_INT >= 26
            ? new Notification.Builder(ctx, CHANNEL_ID_AUTONOMY)
            : new Notification.Builder(ctx);
        nb.setContentTitle(safeTitle)
            .setContentText(safeBody)
            .setStyle(new Notification.BigTextStyle().bigText(safeBody))
            .setSmallIcon(R.drawable.ic_notif)
            .setContentIntent(openPi)
            .setAutoCancel(true);

        try {
            int notifId = 1100 + Math.abs(safeTitle.hashCode() % 100);
            nm.notify(notifId, nb.build());
        } catch (Throwable ignored) {
        }
    }

    private static String sanitizeShortChip(String raw) {
        if (raw == null) return "AI";
        String trimmed = raw.trim();
        if (trimmed.isEmpty()) return "AI";
        if (trimmed.length() <= 8) return trimmed;
        int end = 8;
        if (Character.isHighSurrogate(trimmed.charAt(end - 1))) {
            end--;
        }
        return end > 0 ? trimmed.substring(0, end) : "AI";
    }

    /**
     * Nested class isolating Android 16 (API 36) symbols so older ART runtimes never fail verification.
     */
    private static final class Api36 {
        static boolean canPostPromoted(NotificationManager nm) {
            return nm.canPostPromotedNotifications();
        }

        static void openPromotionSettings(Context ctx) {
            Intent intent = new Intent(Settings.ACTION_APP_NOTIFICATION_PROMOTION_SETTINGS);
            intent.putExtra(Settings.EXTRA_APP_PACKAGE, ctx.getPackageName());
            if (!(ctx instanceof Activity)) {
                intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            }
            ctx.startActivity(intent);
        }

        static void applyLiveUpdate(
            Notification.Builder nb,
            boolean running,
            boolean awaitingApproval,
            int currentStep,
            int maxSteps,
            String shortChipText,
            String detailText
        ) {
            Bundle extras = new Bundle();
            extras.putBoolean(EXTRA_REQUEST_PROMOTED_ONGOING, true);
            nb.addExtras(extras);
            nb.setShortCriticalText(sanitizeShortChip(shortChipText));

            if (running && !awaitingApproval) {
                Notification.ProgressStyle ps = new Notification.ProgressStyle();
                ps.setStyledByProgress(true);
                if (maxSteps <= 0) {
                    ps.addProgressSegment(
                        new Notification.ProgressStyle.Segment(100)
                            .setColor(Color.parseColor("#14E3A8"))
                    );
                    ps.setProgressIndeterminate(true);
                } else {
                    int total = Math.max(1, Math.max(maxSteps, currentStep));
                    int prog = currentStep > 0 ? Math.min(currentStep, total) : 1;
                    ps.addProgressSegment(
                        new Notification.ProgressStyle.Segment(total)
                            .setColor(Color.parseColor("#14E3A8"))
                    );
                    ps.setProgress(prog);
                }
                nb.setStyle(ps);
            } else {
                nb.setStyle(new Notification.BigTextStyle().bigText(detailText));
            }
        }
    }
}
