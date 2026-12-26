package com.minharness.app;

import android.content.Context;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.text.TextUtils;
import android.transition.ChangeBounds;
import android.transition.Fade;
import android.transition.TransitionManager;
import android.transition.TransitionSet;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;
import android.view.animation.DecelerateInterpolator;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

/**
 * Top cutout-aware Dynamic Island view and horizontal drag controller extracted from
 * {@link FloatingControlService}.
 */
final class OverlayIslandController {
    interface Host {
        WindowManager getWindowManager();
        WindowManager.LayoutParams getLayoutParams();
        LinearLayout getRoot();
        OverlayCutoutGeometry getGeometry();
        boolean isExpanded();
        boolean isActive();
        boolean isTaskRunning();
        String getFullLabel();
        String getLeftTag();
        String getRightDetail();
        int getOffsetX();
        void onOffsetCommitted(int offsetX);
        void onExpandRequested();
        void onStopRequested();
        void onUpdateDotColors();
    }

    private final Context ctx;
    private final Host host;

    private LinearLayout islandBar;
    private LinearLayout islandLeftWing;
    private View islandDot;
    private TextView islandLeftText;
    private View islandCutoutSpacer;
    private LinearLayout islandRightWing;
    private TextView islandRightText;
    private ImageView islandIdleBrand;
    private FrameLayout islandStopBtn;

    OverlayIslandController(Context ctx, Host host) {
        this.ctx = ctx;
        this.host = host;
    }

    LinearLayout buildIsland() {
        OverlayCutoutGeometry geom = host.getGeometry();
        islandBar = new LinearLayout(ctx);
        islandBar.setOrientation(LinearLayout.HORIZONTAL);
        islandBar.setGravity(Gravity.CENTER_VERTICAL);

        GradientDrawable islandBg = new GradientDrawable();
        islandBg.setColor(Color.parseColor("#FA050507"));
        islandBg.setCornerRadius(Theme.dp(ctx, 99));
        islandBg.setStroke(Theme.dp(ctx, 1), Color.parseColor("#2A2A34"));
        islandBar.setBackground(islandBg);
        islandBar.setElevation(Theme.dp(ctx, 6));
        islandBar.setLayoutParams(new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, geom.islandHeightPx
        ));

        islandLeftWing = new LinearLayout(ctx);
        islandLeftWing.setOrientation(LinearLayout.HORIZONTAL);
        islandLeftWing.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);

        islandDot = new View(ctx);
        islandDot.setBackground(Theme.circle(Theme.GREEN));
        LinearLayout.LayoutParams dotLp = new LinearLayout.LayoutParams(Theme.dp(ctx, 7), Theme.dp(ctx, 7));
        islandLeftWing.addView(islandDot, dotLp);

        islandLeftText = new TextView(ctx);
        islandLeftText.setTextColor(Color.parseColor("#F4F4F6"));
        islandLeftText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        islandLeftText.setTypeface(Typeface.DEFAULT_BOLD);
        islandLeftText.setSingleLine(true);
        islandLeftText.setEllipsize(TextUtils.TruncateAt.END);
        LinearLayout.LayoutParams ltLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        ltLp.leftMargin = Theme.dp(ctx, 6);
        islandLeftWing.addView(islandLeftText, ltLp);
        islandBar.addView(islandLeftWing);

        islandCutoutSpacer = new View(ctx);
        islandBar.addView(islandCutoutSpacer, new LinearLayout.LayoutParams(
            Math.max(0, geom.cutoutGapPx), Theme.dp(ctx, 1)
        ));

        islandRightWing = new LinearLayout(ctx);
        islandRightWing.setOrientation(LinearLayout.HORIZONTAL);
        islandRightWing.setGravity(Gravity.CENTER_VERTICAL | Gravity.END);

        islandRightText = new TextView(ctx);
        islandRightText.setTextColor(Color.parseColor("#DCDCE6"));
        islandRightText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        islandRightText.setSingleLine(true);
        islandRightText.setEllipsize(TextUtils.TruncateAt.END);
        islandRightText.setGravity(Gravity.END | Gravity.CENTER_VERTICAL);
        islandRightWing.addView(islandRightText, new LinearLayout.LayoutParams(
            0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f
        ));

        islandIdleBrand = new ImageView(ctx);
        islandIdleBrand.setImageResource(R.drawable.ic_notif);
        islandIdleBrand.setColorFilter(Color.parseColor("#B0B0BE"));
        islandIdleBrand.setAlpha(0.78f);
        int brandSize = Theme.dp(ctx, 13);
        islandRightWing.addView(islandIdleBrand, new LinearLayout.LayoutParams(brandSize, brandSize));

        islandStopBtn = new FrameLayout(ctx);
        islandStopBtn.setBackground(Theme.circle(Theme.RED));
        ImageView stopIcon = new ImageView(ctx);
        stopIcon.setImageResource(R.drawable.ic_stop);
        stopIcon.setColorFilter(Color.WHITE);
        int sp = Theme.dp(ctx, 4);
        stopIcon.setPadding(sp, sp, sp, sp);
        islandStopBtn.addView(stopIcon, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT
        ));
        LinearLayout.LayoutParams sLp = new LinearLayout.LayoutParams(Theme.dp(ctx, 22), Theme.dp(ctx, 22));
        sLp.leftMargin = Theme.dp(ctx, 6);
        islandStopBtn.setVisibility(View.GONE);
        islandStopBtn.setOnClickListener(v -> host.onStopRequested());
        islandRightWing.addView(islandStopBtn, sLp);

        islandBar.addView(islandRightWing);

        islandBar.setOnTouchListener(new View.OnTouchListener() {
            private float downX, downY;
            private int startLpX;
            private boolean swipeConsumed;
            private boolean draggingX;

            @Override
            public boolean onTouch(View v, MotionEvent event) {
                WindowManager.LayoutParams lp = host.getLayoutParams();
                switch (event.getAction()) {
                    case MotionEvent.ACTION_DOWN:
                        downX = event.getRawX();
                        downY = event.getRawY();
                        startLpX = lp != null ? lp.x : 0;
                        swipeConsumed = false;
                        draggingX = false;
                        return true;
                    case MotionEvent.ACTION_MOVE:
                        float dx = event.getRawX() - downX;
                        float dy = event.getRawY() - downY;
                        int slop = Theme.dp(ctx, 14);
                        if (draggingX) {
                            moveHorizontally(startLpX + Math.round(dx));
                            return true;
                        }
                        if (swipeConsumed) {
                            return true;
                        }
                        if (dy > Theme.dp(ctx, 18) && Math.abs(dy) > Math.abs(dx)) {
                            swipeConsumed = true;
                            host.onExpandRequested();
                        } else if (Math.abs(dx) > slop && Math.abs(dx) > Math.abs(dy)) {
                            // Horizontal drag: let the user slide the island away from system status-bar chips
                            draggingX = true;
                            swipeConsumed = true;
                            moveHorizontally(startLpX + Math.round(dx));
                        } else if (Math.abs(dx) > slop || Math.abs(dy) > slop) {
                            swipeConsumed = true;
                        }
                        return true;
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        if (draggingX) {
                            commitOffset();
                        } else if (!swipeConsumed && event.getAction() == MotionEvent.ACTION_UP) {
                            host.onExpandRequested();
                        }
                        return true;
                }
                return false;
            }
        });
        return islandBar;
    }

    void clear() {
        islandBar = null;
    }

    boolean isBuilt() {
        return islandBar != null;
    }

    void setVisibility(int visibility) {
        if (islandBar != null) {
            islandBar.setVisibility(visibility);
        }
    }

    void setDotColor(int color) {
        if (islandDot != null) {
            islandDot.setBackground(Theme.circle(color));
        }
    }

    void setModelDeltaText(boolean centeredCutout, String leftTag, String fullLabel, String rightDetail) {
        if (islandLeftText != null && islandLeftText.getVisibility() == View.VISIBLE) {
            islandLeftText.setText(centeredCutout ? leftTag : fullLabel);
        }
        if (islandRightText != null && islandRightText.getVisibility() == View.VISIBLE) {
            islandRightText.setText(rightDetail);
        }
    }

    private boolean useCutoutWings() {
        // The island sits strictly below topSafe/StatusBar so TYPE_APPLICATION_OVERLAY never sits
        // beneath StatusBar icons or StatusBar touch interception, making a center cutout gap unneeded.
        return false;
    }

    private int islandActiveWidthPx() {
        OverlayCutoutGeometry geom = host.getGeometry();
        return Math.min(
            Theme.dp(ctx, 248),
            Math.max(Theme.dp(ctx, 200), Math.round(geom.screenW * 0.6f))
        );
    }

    int currentWidthEstimate() {
        if (islandBar != null && islandBar.getWidth() > 0) {
            return islandBar.getWidth();
        }
        return Theme.dp(ctx, 96);
    }

    int clampX(int x, int barWidthPx) {
        OverlayCutoutGeometry geom = host.getGeometry();
        if (geom == null) return x;
        int maxOff = Math.max(0, geom.screenW / 2 - barWidthPx / 2 - Theme.dp(ctx, 6));
        return OverlayCutoutGeometry.clamp(x, -maxOff, maxOff);
    }

    private void moveHorizontally(int targetX) {
        WindowManager wm = host.getWindowManager();
        WindowManager.LayoutParams lp = host.getLayoutParams();
        LinearLayout root = host.getRoot();
        OverlayCutoutGeometry geom = host.getGeometry();
        if (lp == null || wm == null || root == null || geom == null || host.isExpanded()) return;
        lp.x = clampX(targetX, currentWidthEstimate());
        try {
            wm.updateViewLayout(root, lp);
        } catch (Exception ignored) {
        }
    }

    private void commitOffset() {
        WindowManager wm = host.getWindowManager();
        WindowManager.LayoutParams lp = host.getLayoutParams();
        LinearLayout root = host.getRoot();
        OverlayCutoutGeometry geom = host.getGeometry();
        if (lp == null || geom == null) return;
        int off = lp.x - geom.cutoutCenterOffsetX;
        // Snap back to the centered (cutout-wrapping) position when released near the middle
        if (Math.abs(off) < Theme.dp(ctx, 24)) {
            off = 0;
        }
        host.onOffsetCommitted(off);
        lp.x = clampX(geom.cutoutCenterOffsetX + off, currentWidthEstimate());
        applyPresentation(true);
        if (wm != null && root != null && root.isAttachedToWindow()) {
            try {
                wm.updateViewLayout(root, lp);
            } catch (Exception ignored) {
            }
        }
    }

    void applyPresentation(boolean animate) {
        LinearLayout root = host.getRoot();
        WindowManager wm = host.getWindowManager();
        WindowManager.LayoutParams lp = host.getLayoutParams();
        OverlayCutoutGeometry geom = host.getGeometry();
        if (islandBar == null || root == null) return;
        boolean expanded = host.isExpanded();
        if (animate && !expanded && root.isAttachedToWindow()) {
            TransitionSet ts = new TransitionSet();
            ts.setOrdering(TransitionSet.ORDERING_TOGETHER);
            ts.addTransition(new ChangeBounds());
            ts.addTransition(new Fade(Fade.IN | Fade.OUT));
            ts.setDuration(220);
            ts.setInterpolator(new DecelerateInterpolator());
            TransitionManager.beginDelayedTransition(root, ts);
        }

        boolean active = host.isActive();
        boolean taskRunning = host.isTaskRunning();
        LinearLayout.LayoutParams barLp = (LinearLayout.LayoutParams) islandBar.getLayoutParams();
        if (barLp == null) {
            barLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                geom.islandHeightPx
            );
        }

        if (useCutoutWings()) {
            islandCutoutSpacer.setVisibility(View.VISIBLE);
            LinearLayout.LayoutParams spLp = (LinearLayout.LayoutParams) islandCutoutSpacer.getLayoutParams();
            spLp.width = geom.cutoutGapPx;
            islandCutoutSpacer.setLayoutParams(spLp);

            LinearLayout.LayoutParams lwLp = new LinearLayout.LayoutParams(
                0, LinearLayout.LayoutParams.MATCH_PARENT, 1f
            );
            islandLeftWing.setLayoutParams(lwLp);

            LinearLayout.LayoutParams rwLp = new LinearLayout.LayoutParams(
                0, LinearLayout.LayoutParams.MATCH_PARENT, 1f
            );
            islandRightWing.setLayoutParams(rwLp);

            if (!active) {
                barLp.width = geom.cutoutGapPx + Theme.dp(ctx, 56);
                barLp.height = geom.islandHeightPx;
                islandBar.setPadding(Theme.dp(ctx, 9), 0, Theme.dp(ctx, 9), 0);
                islandLeftWing.setGravity(Gravity.CENTER);
                islandRightWing.setGravity(Gravity.CENTER);

                LinearLayout.LayoutParams dotLp = (LinearLayout.LayoutParams) islandDot.getLayoutParams();
                dotLp.rightMargin = 0;
                islandDot.setLayoutParams(dotLp);

                islandLeftText.setVisibility(View.GONE);
                islandRightText.setVisibility(View.GONE);
                islandStopBtn.setVisibility(View.GONE);
                islandIdleBrand.setVisibility(View.VISIBLE);
            } else {
                barLp.width = islandActiveWidthPx();
                barLp.height = geom.islandActiveHeightPx;
                islandBar.setPadding(Theme.dp(ctx, 12), 0, Theme.dp(ctx, 8), 0);
                islandLeftWing.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);
                islandRightWing.setGravity(Gravity.CENTER_VERTICAL | Gravity.END);

                LinearLayout.LayoutParams dotLp = (LinearLayout.LayoutParams) islandDot.getLayoutParams();
                dotLp.rightMargin = 0;
                islandDot.setLayoutParams(dotLp);

                LinearLayout.LayoutParams ltLp = new LinearLayout.LayoutParams(
                    0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f
                );
                ltLp.leftMargin = Theme.dp(ctx, 6);
                islandLeftText.setLayoutParams(ltLp);
                islandLeftText.setMaxWidth(Integer.MAX_VALUE);
                islandLeftText.setText(host.getLeftTag());
                islandLeftText.setVisibility(View.VISIBLE);

                LinearLayout.LayoutParams rtLp = (LinearLayout.LayoutParams) islandRightText.getLayoutParams();
                rtLp.width = 0;
                rtLp.weight = 1f;
                rtLp.rightMargin = taskRunning ? Theme.dp(ctx, 2) : Theme.dp(ctx, 4);
                islandRightText.setLayoutParams(rtLp);
                islandRightText.setText(host.getRightDetail());
                islandRightText.setVisibility(View.VISIBLE);

                islandIdleBrand.setVisibility(View.GONE);
                islandStopBtn.setVisibility(taskRunning ? View.VISIBLE : View.GONE);
            }
        } else {
            islandCutoutSpacer.setVisibility(View.GONE);
            islandLeftWing.setLayoutParams(new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.MATCH_PARENT
            ));
            islandRightWing.setLayoutParams(new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.MATCH_PARENT
            ));
            islandLeftWing.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);
            islandRightWing.setGravity(Gravity.CENTER_VERTICAL | Gravity.END);

            if (!active) {
                barLp.width = LinearLayout.LayoutParams.WRAP_CONTENT;
                barLp.height = geom.islandHeightPx;
                islandBar.setPadding(Theme.dp(ctx, 11), 0, Theme.dp(ctx, 11), 0);

                LinearLayout.LayoutParams dotLp = (LinearLayout.LayoutParams) islandDot.getLayoutParams();
                dotLp.rightMargin = Theme.dp(ctx, 7);
                islandDot.setLayoutParams(dotLp);

                islandLeftText.setVisibility(View.GONE);
                islandRightText.setVisibility(View.GONE);
                islandStopBtn.setVisibility(View.GONE);
                islandIdleBrand.setVisibility(View.VISIBLE);
            } else {
                barLp.width = LinearLayout.LayoutParams.WRAP_CONTENT;
                barLp.height = geom.islandActiveHeightPx;
                islandBar.setPadding(Theme.dp(ctx, 12), 0, Theme.dp(ctx, 8), 0);

                LinearLayout.LayoutParams dotLp = (LinearLayout.LayoutParams) islandDot.getLayoutParams();
                dotLp.rightMargin = 0;
                islandDot.setLayoutParams(dotLp);

                LinearLayout.LayoutParams ltLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                ltLp.leftMargin = Theme.dp(ctx, 7);
                ltLp.rightMargin = taskRunning ? 0 : Theme.dp(ctx, 4);
                islandLeftText.setLayoutParams(ltLp);
                islandLeftText.setMaxWidth(Math.min(Theme.dp(ctx, 160), Math.max(Theme.dp(ctx, 110), geom.screenW - Theme.dp(ctx, 120))));
                islandLeftText.setText(host.getFullLabel());
                islandLeftText.setVisibility(View.VISIBLE);

                islandRightText.setVisibility(View.GONE);
                islandIdleBrand.setVisibility(View.GONE);
                islandStopBtn.setVisibility(taskRunning ? View.VISIBLE : View.GONE);
            }
        }

        islandBar.setLayoutParams(barLp);
        host.onUpdateDotColors();
        if (lp != null && !expanded) {
            // Keep a horizontally-dragged island fully on screen when it widens for a running task
            int estW = barLp.width > 0
                ? barLp.width
                : (active ? Theme.dp(ctx, 210) : currentWidthEstimate());
            lp.x = clampX(geom.cutoutCenterOffsetX + host.getOffsetX(), estW);
        }
        if (wm != null && lp != null && root.isAttachedToWindow() && !expanded) {
            try {
                wm.updateViewLayout(root, lp);
            } catch (Exception ignored) {
            }
        }
    }
}
