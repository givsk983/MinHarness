package com.minharness.app;

import android.content.Context;
import android.graphics.Rect;
import android.os.Build;
import android.util.DisplayMetrics;
import android.view.Display;
import android.view.DisplayCutout;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.view.WindowMetrics;

/**
 * Display size, status bar, and top cutout geometry helper for {@link FloatingControlService}.
 */
final class OverlayCutoutGeometry {
    int screenW;
    int screenH;
    int statusBarH;
    boolean hasTopCutout;
    final Rect cutoutRect = new Rect();
    boolean isCenteredCutout;
    int cutoutCenterOffsetX;
    int cutoutGapPx;
    int islandHeightPx;
    int islandActiveHeightPx;
    int islandTopYPx;

    static OverlayCutoutGeometry compute(Context ctx, WindowManager wm) {
        OverlayCutoutGeometry g = new OverlayCutoutGeometry();
        DisplayMetrics dm = ctx.getResources().getDisplayMetrics();
        g.screenW = dm.widthPixels;
        g.screenH = dm.heightPixels;
        g.statusBarH = readStatusBarHeightPx(ctx);

        if (Build.VERSION.SDK_INT >= 30 && wm != null) {
            Api30.populateGeometry(ctx, wm, g);
        } else if (wm != null) {
            @SuppressWarnings("deprecation")
            Display d = wm.getDefaultDisplay();
            if (d != null) {
                DisplayCutout dc = d.getCutout();
                if (dc != null) {
                    Rect top = dc.getBoundingRectTop();
                    if (top != null) {
                        g.cutoutRect.set(top);
                    }
                }
            }
        }

        if (g.screenW <= 0) g.screenW = 1080;
        if (g.screenH <= 0) g.screenH = 2400;
        if (g.statusBarH <= 0) g.statusBarH = Theme.dp(ctx, 28);

        g.hasTopCutout = !g.cutoutRect.isEmpty() && g.cutoutRect.width() > 0 && g.cutoutRect.height() > 0;
        g.isCenteredCutout = g.hasTopCutout && Math.abs(g.cutoutRect.centerX() - g.screenW / 2) <= g.screenW / 6;
        g.cutoutCenterOffsetX = g.isCenteredCutout ? (g.cutoutRect.centerX() - g.screenW / 2) : 0;
        g.cutoutGapPx = g.isCenteredCutout
            ? clamp(g.cutoutRect.width() + Theme.dp(ctx, 10), Theme.dp(ctx, 36), Theme.dp(ctx, 84))
            : 0;
        // Place the self-drawn island strictly below StatusBar/cutout so SystemUI never paints
        // status icons or Live Update chips over it and never intercepts taps/horizontal drags.
        int topSafe = Math.max(g.statusBarH, g.hasTopCutout ? g.cutoutRect.bottom : 0);
        g.islandHeightPx = Theme.dp(ctx, 28);
        g.islandActiveHeightPx = Theme.dp(ctx, 32);
        g.islandTopYPx = topSafe + Theme.dp(ctx, 4);
        return g;
    }

    static void clearFitInsets(WindowManager.LayoutParams lp) {
        if (Build.VERSION.SDK_INT >= 30) {
            Api30.clearFitInsets(lp);
        }
    }

    static int clamp(int val, int min, int max) {
        if (max < min) return min;
        return Math.max(min, Math.min(max, val));
    }

    private static int readStatusBarHeightPx(Context ctx) {
        int resId = ctx.getResources().getIdentifier("status_bar_height", "dimen", "android");
        if (resId > 0) {
            int px = ctx.getResources().getDimensionPixelSize(resId);
            if (px > 0) return px;
        }
        return Theme.dp(ctx, 28);
    }

    /**
     * Nested class isolating Android 11+ (API 30) WindowMetrics / Insets calls.
     */
    private static final class Api30 {
        static void populateGeometry(Context ctx, WindowManager wm, OverlayCutoutGeometry g) {
            try {
                WindowMetrics metrics = wm.getMaximumWindowMetrics();
                Rect bounds = metrics.getBounds();
                if (bounds != null && bounds.width() > 0 && bounds.height() > 0) {
                    g.screenW = bounds.width();
                    g.screenH = bounds.height();
                }
                WindowInsets wi = metrics.getWindowInsets();
                if (wi != null) {
                    android.graphics.Insets sb = wi.getInsetsIgnoringVisibility(WindowInsets.Type.statusBars());
                    if (sb != null && sb.top > 0) {
                        g.statusBarH = sb.top;
                    }
                    DisplayCutout dc = wi.getDisplayCutout();
                    if (dc != null) {
                        Rect top = dc.getBoundingRectTop();
                        if (top != null) {
                            g.cutoutRect.set(top);
                        }
                    }
                }
            } catch (Throwable ignored) {
            }
        }

        static void clearFitInsets(WindowManager.LayoutParams lp) {
            lp.setFitInsetsTypes(0);
        }
    }
}
