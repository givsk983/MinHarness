package com.minharness.app;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.Window;
import android.view.WindowInsetsController;
import android.widget.ImageView;
import android.widget.TextView;

/**
 * Dual dark obsidian / clean porcelain light design system with MinHarness teal accent.
 */
public final class Theme {
    public static final String MODE_DARK = "dark";
    public static final String MODE_LIGHT = "light";
    public static final String MODE_SYSTEM = "system";

    private static final String PREFS = "minharness_prefs";
    private static final String KEY_THEME_MODE = "theme_mode";

    private static boolean lightActive = false;

    // Surfaces
    public static int BG = Color.parseColor("#0F0F12");
    public static int DRAWER_BG = Color.parseColor("#141418");
    public static int SURFACE = Color.parseColor("#1B1B20");
    public static int SURFACE_2 = Color.parseColor("#24242B");
    public static int USER_BUBBLE = Color.parseColor("#2A2A33");
    public static int HAIRLINE = Color.parseColor("#2A2A34");
    public static int CODE_BG = Color.parseColor("#131317");

    // Typography & icons
    public static int TEXT = Color.parseColor("#F4F4F6");
    public static int TEXT_SOFT = Color.parseColor("#D4D4DC");
    public static int MUTED = Color.parseColor("#8E8E9A");
    public static int DIM = Color.parseColor("#5C5C68");
    public static int ICON = Color.parseColor("#E4E4EA");

    // Primary buttons & semantic accents
    public static int PRIMARY_BTN = Color.parseColor("#F4F4F6");
    public static int PRIMARY_BTN_TEXT = Color.parseColor("#0F0F12");
    public static int BRAND = Color.parseColor("#14E3A8");
    public static int ACCENT = Color.parseColor("#6B9BFF");
    public static int GREEN = Color.parseColor("#34D399");
    public static int GREEN_BG = Color.parseColor("#122920");
    public static int AMBER = Color.parseColor("#FBBF24");
    public static int AMBER_BG = Color.parseColor("#2B2110");
    public static int RED = Color.parseColor("#F87171");
    public static int RED_BG = Color.parseColor("#2E1518");
    public static int SCRIM = Color.parseColor("#99000000");

    // Floating overlay surfaces
    public static int OVERLAY_BG = Color.parseColor("#EB16161C");
    public static int OVERLAY_SHEET_BG = Color.parseColor("#F516161C");
    public static int OVERLAY_STROKE = Color.parseColor("#32323E");

    public static String getMode(Context ctx) {
        SharedPreferences sp = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        String m = sp.getString(KEY_THEME_MODE, MODE_DARK);
        if (MODE_LIGHT.equals(m) || MODE_SYSTEM.equals(m)) return m;
        return MODE_DARK;
    }

    public static void setMode(Context ctx, String mode) {
        String normalized = (MODE_LIGHT.equals(mode) || MODE_SYSTEM.equals(mode)) ? mode : MODE_DARK;
        ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_THEME_MODE, normalized)
            .apply();
        apply(ctx);
    }

    public static boolean isLight() {
        return lightActive;
    }

    public static void apply(Context ctx) {
        String mode = getMode(ctx);
        boolean useLight;
        if (MODE_LIGHT.equals(mode)) {
            useLight = true;
        } else if (MODE_SYSTEM.equals(mode)) {
            int uiMode = ctx.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
            useLight = (uiMode != Configuration.UI_MODE_NIGHT_YES);
        } else {
            useLight = false;
        }
        lightActive = useLight;
        if (useLight) {
            BG = Color.parseColor("#F6F7F9");
            DRAWER_BG = Color.parseColor("#FFFFFF");
            SURFACE = Color.parseColor("#FFFFFF");
            SURFACE_2 = Color.parseColor("#EFEFF4");
            USER_BUBBLE = Color.parseColor("#E8EBF3");
            HAIRLINE = Color.parseColor("#E2E4EC");
            CODE_BG = Color.parseColor("#F1F3F7");

            TEXT = Color.parseColor("#14151A");
            TEXT_SOFT = Color.parseColor("#343642");
            MUTED = Color.parseColor("#666978");
            DIM = Color.parseColor("#9A9DAD");
            ICON = Color.parseColor("#1D1F27");

            PRIMARY_BTN = Color.parseColor("#14151A");
            PRIMARY_BTN_TEXT = Color.parseColor("#FFFFFF");
            BRAND = Color.parseColor("#0D9488");
            ACCENT = Color.parseColor("#2563EB");
            GREEN = Color.parseColor("#059669");
            GREEN_BG = Color.parseColor("#E6F7F1");
            AMBER = Color.parseColor("#D97706");
            AMBER_BG = Color.parseColor("#FEF6E7");
            RED = Color.parseColor("#DC2626");
            RED_BG = Color.parseColor("#FDECEC");
            SCRIM = Color.parseColor("#59000000");

            OVERLAY_BG = Color.parseColor("#F5FFFFFF");
            OVERLAY_SHEET_BG = Color.parseColor("#FCFFFFFF");
            OVERLAY_STROKE = Color.parseColor("#D9DCE6");
        } else {
            BG = Color.parseColor("#0F0F12");
            DRAWER_BG = Color.parseColor("#141418");
            SURFACE = Color.parseColor("#1B1B20");
            SURFACE_2 = Color.parseColor("#24242B");
            USER_BUBBLE = Color.parseColor("#2A2A33");
            HAIRLINE = Color.parseColor("#2A2A34");
            CODE_BG = Color.parseColor("#131317");

            TEXT = Color.parseColor("#F4F4F6");
            TEXT_SOFT = Color.parseColor("#D4D4DC");
            MUTED = Color.parseColor("#8E8E9A");
            DIM = Color.parseColor("#5C5C68");
            ICON = Color.parseColor("#E4E4EA");

            PRIMARY_BTN = Color.parseColor("#F4F4F6");
            PRIMARY_BTN_TEXT = Color.parseColor("#0F0F12");
            BRAND = Color.parseColor("#14E3A8");
            ACCENT = Color.parseColor("#6B9BFF");
            GREEN = Color.parseColor("#34D399");
            GREEN_BG = Color.parseColor("#122920");
            AMBER = Color.parseColor("#FBBF24");
            AMBER_BG = Color.parseColor("#2B2110");
            RED = Color.parseColor("#F87171");
            RED_BG = Color.parseColor("#2E1518");
            SCRIM = Color.parseColor("#99000000");

            OVERLAY_BG = Color.parseColor("#EB16161C");
            OVERLAY_SHEET_BG = Color.parseColor("#F516161C");
            OVERLAY_STROKE = Color.parseColor("#32323E");
        }
    }

    public static void applyActivityTheme(Activity act) {
        apply(act);
        act.setTheme(lightActive ? R.style.MinHarnessLightTheme : R.style.MinHarnessTheme);
    }

    @SuppressWarnings("deprecation")
    public static void applySystemBars(Window w, boolean isBottomSheet) {
        if (w == null) return;
        if (!isBottomSheet) {
            w.setBackgroundDrawable(new ColorDrawable(BG));
            w.setStatusBarColor(BG);
            w.setNavigationBarColor(BG);
        }
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController ctrl = w.getInsetsController();
            if (ctrl != null) {
                int navFlag = WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                int statusFlag = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS;
                if (isBottomSheet) {
                    // Dimmed backdrop covers status bar; only adjust nav bar pill for light sheets
                    ctrl.setSystemBarsAppearance(lightActive ? navFlag : 0, navFlag);
                } else {
                    int both = statusFlag | navFlag;
                    ctrl.setSystemBarsAppearance(lightActive ? both : 0, both);
                }
            }
        } else {
            View decor = w.getDecorView();
            int vis = decor.getSystemUiVisibility();
            if (lightActive && !isBottomSheet) {
                vis |= View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR | View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR;
            } else if (lightActive) {
                vis |= View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR;
            } else {
                vis &= ~(View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR | View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR);
            }
            decor.setSystemUiVisibility(vis);
        }
    }

    public static int bottomSheetStyleRes() {
        return lightActive ? R.style.MinHarnessBottomSheetDialogLight : R.style.MinHarnessBottomSheetDialog;
    }

    public static int brandIconRes() {
        return lightActive ? R.drawable.ic_brand_light : R.drawable.ic_brand_dark;
    }

    public static int dp(Context ctx, int value) {
        return Math.round(
            TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP,
                value,
                ctx.getResources().getDisplayMetrics()
            )
        );
    }

    public static GradientDrawable rounded(Context ctx, int fillColor, int strokeColor, int radiusDp) {
        GradientDrawable d = new GradientDrawable();
        d.setColor(fillColor);
        d.setCornerRadius(dp(ctx, radiusDp));
        if (strokeColor != 0) {
            d.setStroke(dp(ctx, 1), strokeColor);
        }
        return d;
    }

    public static GradientDrawable userBubbleBg(Context ctx) {
        GradientDrawable d = new GradientDrawable();
        d.setColor(USER_BUBBLE);
        float r = dp(ctx, 20);
        float rSmall = dp(ctx, 6);
        d.setCornerRadii(new float[]{r, r, r, r, rSmall, rSmall, r, r});
        return d;
    }

    public static GradientDrawable circle(int fillColor) {
        GradientDrawable d = new GradientDrawable();
        d.setShape(GradientDrawable.OVAL);
        d.setColor(fillColor);
        return d;
    }

    public static GradientDrawable sheetBg(Context ctx) {
        GradientDrawable d = new GradientDrawable();
        d.setColor(SURFACE);
        float r = dp(ctx, 24);
        d.setCornerRadii(new float[]{r, r, r, r, 0, 0, 0, 0});
        return d;
    }

    public static ImageView iconButton(Context ctx, int drawableRes, int sizeDp, int padDp) {
        ImageView iv = new ImageView(ctx);
        iv.setImageResource(drawableRes);
        iv.setColorFilter(ICON);
        iv.setScaleType(ImageView.ScaleType.FIT_CENTER);
        int p = dp(ctx, padDp);
        iv.setPadding(p, p, p, p);
        iv.setClickable(true);
        iv.setFocusable(true);
        return iv;
    }

    public static TextView pillChip(Context ctx, String text, int fillColor, int strokeColor, int textColor) {
        TextView tv = new TextView(ctx);
        tv.setText(text);
        tv.setTextColor(textColor);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        tv.setGravity(Gravity.CENTER);
        tv.setSingleLine(true);
        tv.setEllipsize(TextUtils.TruncateAt.END);
        tv.setBackground(rounded(ctx, fillColor, strokeColor, 99));
        tv.setPadding(dp(ctx, 12), dp(ctx, 6), dp(ctx, 12), dp(ctx, 6));
        return tv;
    }
}
