package com.minharness.app;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Outline;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.provider.Settings;
import android.text.TextUtils;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Display;
import android.view.DisplayCutout;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.ViewOutlineProvider;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.view.WindowMetrics;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;
import org.json.JSONObject;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Draggable, resizable Picture-in-Picture floating overlay window showing live frames
 * from the headless background VirtualDisplay alongside current AI activity status.
 */
final class VirtualDisplayPreviewOverlay {
    interface Callbacks {
        void onVisibilityChanged(boolean visible);
        void onStopTaskRequested();
    }

    private static final String PREFS = "minharness_prefs";
    private static final String KEY_POS_X = "vdisplay_preview_x";
    private static final String KEY_POS_Y = "vdisplay_preview_y";
    private static final String KEY_LARGE = "vdisplay_preview_large";
    private static final int UNSET_COORD = Integer.MIN_VALUE;

    private final Context ctx;
    private final Callbacks callbacks;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final ExecutorService actionIo = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "mh-vd-ctrl");
        t.setDaemon(true);
        return t;
    });

    private WindowManager wm;
    private WindowManager.LayoutParams lp;
    private LinearLayout root;

    // Expanded PiP card
    private LinearLayout expandedCard;
    private View headerDot;
    private TextView headerTitle;
    private TextView sizeBtn;
    private TextView collapseBtn;
    private TextView closeBtn;
    private FrameLayout viewport;
    private ImageView previewImage;
    private LinearLayout placeholderBox;
    private TextView placeholderText;
    private TextView startVdBtn;
    private TextView activityText;
    private TextView stopBtn;

    // Collapsed compact pill
    private LinearLayout collapsedPill;
    private View collapsedDot;
    private TextView collapsedTitle;
    private TextView expandBtn;
    private TextView collapsedCloseBtn;

    // Layout & state
    private int screenW = 1080;
    private int screenH = 2400;
    private int topSafePx = 0;
    private int savedX = UNSET_COORD;
    private int savedY = UNSET_COORD;
    private volatile boolean largeSize = false;
    private volatile boolean visible = false;
    private volatile boolean collapsed = false;
    private volatile boolean destroyed = false;
    private boolean ghosted = false;

    private volatile boolean taskRunning = false;
    private String currentActivityText = "等待任务";
    private int virtualDisplayId = 0;
    private int virtualW = 0;
    private int virtualH = 0;
    private HarnessApi.VDisplayFrame.Status lastStatus = HarnessApi.VDisplayFrame.Status.INACTIVE;
    private Bitmap currentBitmap = null;
    private boolean startingVirtualDisplay = false;
    private long lastViewportTapMs = 0L;

    // Single adaptive poller thread guarded by pollLock
    private final Object pollLock = new Object();
    private Thread pollThread = null;
    private volatile long lastFrameSeq = 0L;
    private volatile long pendingNudgeAtMs = 0L;
    private volatile boolean forceImmediatePoll = false;

    VirtualDisplayPreviewOverlay(Context ctx, Callbacks callbacks) {
        this.ctx = ctx;
        this.callbacks = callbacks;
        SharedPreferences sp = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        this.savedX = sp.getInt(KEY_POS_X, UNSET_COORD);
        this.savedY = sp.getInt(KEY_POS_Y, UNSET_COORD);
        this.largeSize = sp.getBoolean(KEY_LARGE, false);
    }

    boolean isVisible() {
        return visible;
    }

    void show() {
        if (destroyed) return;
        if (!Settings.canDrawOverlays(ctx)) return;
        if (visible && root != null) {
            if (collapsed) {
                setCollapsed(false);
            } else {
                forceRefreshNow();
            }
            return;
        }

        collapsed = false;
        attachWindow();
        if (root != null) {
            visible = true;
            lastFrameSeq = 0L;
            forceImmediatePoll = true;
            startPollerIfNeeded();
            if (callbacks != null) {
                callbacks.onVisibilityChanged(true);
            }
        }
    }

    void hide() {
        boolean wasVisible = visible;
        visible = false;
        stopPoller();
        detachWindow();
        if (wasVisible && callbacks != null) {
            callbacks.onVisibilityChanged(false);
        }
    }

    void toggle() {
        if (visible) {
            hide();
        } else {
            show();
        }
    }

    void destroy() {
        destroyed = true;
        visible = false;
        stopPoller();
        detachWindow();
        actionIo.shutdownNow();
        currentBitmap = null;
    }

    void refreshTheme() {
        if (!visible || root == null) return;
        boolean wasCollapsed = collapsed;
        Bitmap preserved = currentBitmap;
        int prevVdId = virtualDisplayId;
        int prevVw = virtualW;
        int prevVh = virtualH;
        HarnessApi.VDisplayFrame.Status prevStatus = lastStatus;

        detachWindow();
        collapsed = wasCollapsed;
        virtualDisplayId = prevVdId;
        virtualW = prevVw;
        virtualH = prevVh;
        lastStatus = prevStatus;
        currentBitmap = preserved;
        attachWindow();
        if (root != null && previewImage != null && currentBitmap != null) {
            previewImage.setImageBitmap(currentBitmap);
            if (placeholderBox != null) placeholderBox.setVisibility(View.GONE);
        }
        applyStatusViews();
    }

    void onConfigurationChanged() {
        if (!visible || root == null || wm == null || lp == null) return;
        computeScreenMetrics();
        updateViewportGeometry();
        clampWindowPosition(false);
        try {
            wm.updateViewLayout(root, lp);
        } catch (Exception ignored) {
        }
    }

    void setGhost(boolean ghost) {
        if (ghosted == ghost) return;
        ghosted = ghost;
        if (!visible || root == null || lp == null || wm == null) return;
        if (ghost) {
            lp.flags |= WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE;
            root.setAlpha(0.25f);
        } else {
            lp.flags &= ~WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE;
            root.setAlpha(1.0f);
        }
        try {
            wm.updateViewLayout(root, lp);
        } catch (Exception ignored) {
        }
    }

    void updateAgentStatus(boolean running, String statusText) {
        this.taskRunning = running;
        String clean = statusText != null ? statusText.trim() : "";
        if (clean.isEmpty()) {
            clean = running ? "正在运行…" : "等待任务";
        }
        this.currentActivityText = clean;
        if (visible) {
            mainHandler.post(() -> {
                if (activityText != null) {
                    activityText.setText(currentActivityText);
                }
                if (stopBtn != null) {
                    stopBtn.setVisibility(taskRunning ? View.VISIBLE : View.GONE);
                }
            });
            synchronized (pollLock) {
                pollLock.notifyAll();
            }
        }
    }

    void nudgeRefresh() {
        if (!visible || collapsed || destroyed) return;
        synchronized (pollLock) {
            long target = SystemClock.elapsedRealtime() + 120L;
            if (pendingNudgeAtMs == 0L || target < pendingNudgeAtMs) {
                pendingNudgeAtMs = target;
            }
            pollLock.notifyAll();
        }
    }

    void notifyVirtualDisplayDestroyed() {
        lastFrameSeq = 0L;
        virtualDisplayId = 0;
        virtualW = 0;
        virtualH = 0;
        lastStatus = HarnessApi.VDisplayFrame.Status.INACTIVE;
        currentBitmap = null;
        if (visible) {
            mainHandler.post(() -> {
                if (previewImage != null) previewImage.setImageBitmap(null);
                applyStatusViews();
            });
            forceRefreshNow();
        }
    }

    private void forceRefreshNow() {
        synchronized (pollLock) {
            lastFrameSeq = 0L;
            forceImmediatePoll = true;
            pendingNudgeAtMs = 0L;
            pollLock.notifyAll();
        }
    }

    private void attachWindow() {
        if (root != null) return;
        wm = (WindowManager) ctx.getSystemService(Context.WINDOW_SERVICE);
        if (wm == null) return;
        computeScreenMetrics();

        lp = new WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                | (ghosted ? WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE : 0),
            PixelFormat.TRANSLUCENT
        );
        lp.gravity = Gravity.TOP | Gravity.START;
        if (Build.VERSION.SDK_INT >= 28) {
            lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_DEFAULT;
        }

        root = new LinearLayout(ctx);
        root.setOrientation(LinearLayout.VERTICAL);
        // Critical: mh-android ui_tree.rs skips subtrees starting with "minharness_overlay"
        root.setContentDescription("minharness_overlay_vdisplay_preview");
        root.setAlpha(ghosted ? 0.25f : 1.0f);

        buildExpandedCard();
        buildCollapsedPill();

        root.addView(expandedCard);
        root.addView(collapsedPill);
        expandedCard.setVisibility(collapsed ? View.GONE : View.VISIBLE);
        collapsedPill.setVisibility(collapsed ? View.VISIBLE : View.GONE);

        int[] est = estimateWindowSize();
        if (savedX == UNSET_COORD || savedY == UNSET_COORD) {
            savedX = Math.max(Theme.dp(ctx, 8), screenW - est[0] - Theme.dp(ctx, 12));
            savedY = topSafePx + Theme.dp(ctx, 72);
        }
        lp.x = savedX;
        lp.y = savedY;
        clampWindowPosition(false);

        try {
            wm.addView(root, lp);
        } catch (Exception ignored) {
            root = null;
        }
    }

    private void detachWindow() {
        if (wm != null && root != null) {
            try {
                wm.removeView(root);
            } catch (Exception ignored) {
            }
        }
        root = null;
        expandedCard = null;
        collapsedPill = null;
        previewImage = null;
        placeholderBox = null;
        placeholderText = null;
        startVdBtn = null;
        viewport = null;
        headerDot = null;
        headerTitle = null;
        sizeBtn = null;
        collapseBtn = null;
        closeBtn = null;
        activityText = null;
        stopBtn = null;
        collapsedDot = null;
        collapsedTitle = null;
        expandBtn = null;
        collapsedCloseBtn = null;
    }

    private void buildExpandedCard() {
        expandedCard = new LinearLayout(ctx);
        expandedCard.setOrientation(LinearLayout.VERTICAL);
        expandedCard.setBackground(Theme.rounded(ctx, Theme.OVERLAY_BG, Theme.OVERLAY_STROKE, 16));
        expandedCard.setPadding(Theme.dp(ctx, 8), Theme.dp(ctx, 7), Theme.dp(ctx, 8), Theme.dp(ctx, 8));
        expandedCard.setElevation(Theme.dp(ctx, 10));

        // Header bar
        LinearLayout header = new LinearLayout(ctx);
        header.setOrientation(LinearLayout.HORIZONTAL);
        header.setGravity(Gravity.CENTER_VERTICAL);

        headerDot = new View(ctx);
        headerDot.setBackground(Theme.circle(Theme.MUTED));
        LinearLayout.LayoutParams dLp = new LinearLayout.LayoutParams(Theme.dp(ctx, 8), Theme.dp(ctx, 8));
        dLp.rightMargin = Theme.dp(ctx, 6);
        header.addView(headerDot, dLp);

        headerTitle = new TextView(ctx);
        headerTitle.setText("虚拟屏");
        headerTitle.setTextColor(Theme.TEXT);
        headerTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        headerTitle.setTypeface(Typeface.DEFAULT_BOLD);
        headerTitle.setSingleLine(true);
        headerTitle.setEllipsize(TextUtils.TruncateAt.END);
        header.addView(headerTitle, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        sizeBtn = makeCompactButton(largeSize ? "小" : "大", Theme.TEXT_SOFT);
        sizeBtn.setContentDescription("切换预览大小");
        sizeBtn.setOnClickListener(v -> toggleSize());
        LinearLayout.LayoutParams sbLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        sbLp.leftMargin = Theme.dp(ctx, 4);
        header.addView(sizeBtn, sbLp);

        collapseBtn = makeCompactButton("−", Theme.TEXT_SOFT);
        collapseBtn.setContentDescription("收起预览小窗");
        collapseBtn.setOnClickListener(v -> setCollapsed(true));
        LinearLayout.LayoutParams cbLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        cbLp.leftMargin = Theme.dp(ctx, 4);
        header.addView(collapseBtn, cbLp);

        closeBtn = makeCompactButton("×", Theme.MUTED);
        closeBtn.setContentDescription("关闭预览小窗");
        closeBtn.setOnClickListener(v -> hide());
        LinearLayout.LayoutParams xLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        xLp.leftMargin = Theme.dp(ctx, 4);
        header.addView(closeBtn, xLp);

        attachDragListener(header, false);

        LinearLayout.LayoutParams hLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        hLp.bottomMargin = Theme.dp(ctx, 6);
        expandedCard.addView(header, hLp);

        // Obsidian Screen Viewport
        int[] vpSize = computeViewportSize();
        viewport = new FrameLayout(ctx);
        viewport.setBackground(Theme.rounded(ctx, Color.parseColor("#0A0A0E"), Theme.HAIRLINE, 10));
        final float cornerPx = Theme.dp(ctx, 10);
        viewport.setOutlineProvider(new ViewOutlineProvider() {
            @Override
            public void getOutline(View view, Outline outline) {
                outline.setRoundRect(0, 0, view.getWidth(), view.getHeight(), cornerPx);
            }
        });
        viewport.setClipToOutline(true);

        previewImage = new ImageView(ctx);
        previewImage.setScaleType(ImageView.ScaleType.FIT_CENTER);
        viewport.addView(previewImage, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT
        ));

        placeholderBox = new LinearLayout(ctx);
        placeholderBox.setOrientation(LinearLayout.VERTICAL);
        placeholderBox.setGravity(Gravity.CENTER);
        int pp = Theme.dp(ctx, 10);
        placeholderBox.setPadding(pp, pp, pp, pp);

        placeholderText = new TextView(ctx);
        placeholderText.setText("正在连接虚拟屏…");
        placeholderText.setTextColor(Color.parseColor("#B4B6C2"));
        placeholderText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        placeholderText.setGravity(Gravity.CENTER);
        placeholderText.setLineSpacing(0f, 1.25f);
        placeholderBox.addView(placeholderText);

        startVdBtn = Theme.pillChip(ctx, "启动虚拟屏", Theme.BRAND, 0, Color.parseColor("#081310"));
        startVdBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
        startVdBtn.setTypeface(Typeface.DEFAULT_BOLD);
        startVdBtn.setPadding(Theme.dp(ctx, 10), Theme.dp(ctx, 5), Theme.dp(ctx, 10), Theme.dp(ctx, 5));
        startVdBtn.setVisibility(View.GONE);
        startVdBtn.setOnClickListener(v -> triggerStartVirtualDisplay());
        LinearLayout.LayoutParams stBtnLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        stBtnLp.topMargin = Theme.dp(ctx, 8);
        placeholderBox.addView(startVdBtn, stBtnLp);

        viewport.addView(placeholderBox, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT
        ));

        attachDragListener(viewport, true);
        expandedCard.addView(viewport, new LinearLayout.LayoutParams(vpSize[0], vpSize[1]));

        // Bottom live activity bar
        LinearLayout footer = new LinearLayout(ctx);
        footer.setOrientation(LinearLayout.HORIZONTAL);
        footer.setGravity(Gravity.CENTER_VERTICAL);

        activityText = new TextView(ctx);
        activityText.setText(currentActivityText);
        activityText.setTextColor(Theme.TEXT_SOFT);
        activityText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        activityText.setSingleLine(true);
        activityText.setEllipsize(TextUtils.TruncateAt.END);
        footer.addView(activityText, new LinearLayout.LayoutParams(
            0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f
        ));

        stopBtn = Theme.pillChip(ctx, "停止", Theme.RED, 0, Color.WHITE);
        stopBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
        stopBtn.setTypeface(Typeface.DEFAULT_BOLD);
        stopBtn.setPadding(Theme.dp(ctx, 8), Theme.dp(ctx, 3), Theme.dp(ctx, 8), Theme.dp(ctx, 3));
        stopBtn.setVisibility(taskRunning ? View.VISIBLE : View.GONE);
        stopBtn.setOnClickListener(v -> {
            if (callbacks != null) {
                callbacks.onStopTaskRequested();
            }
        });
        LinearLayout.LayoutParams stopLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        stopLp.leftMargin = Theme.dp(ctx, 6);
        footer.addView(stopBtn, stopLp);

        LinearLayout.LayoutParams fLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        fLp.topMargin = Theme.dp(ctx, 6);
        expandedCard.addView(footer, fLp);
    }

    private void buildCollapsedPill() {
        collapsedPill = new LinearLayout(ctx);
        collapsedPill.setOrientation(LinearLayout.HORIZONTAL);
        collapsedPill.setGravity(Gravity.CENTER_VERTICAL);
        collapsedPill.setBackground(Theme.rounded(ctx, Theme.OVERLAY_BG, Theme.OVERLAY_STROKE, 99));
        collapsedPill.setPadding(Theme.dp(ctx, 10), Theme.dp(ctx, 7), Theme.dp(ctx, 8), Theme.dp(ctx, 7));
        collapsedPill.setElevation(Theme.dp(ctx, 8));

        collapsedDot = new View(ctx);
        collapsedDot.setBackground(Theme.circle(Theme.MUTED));
        LinearLayout.LayoutParams dLp = new LinearLayout.LayoutParams(Theme.dp(ctx, 8), Theme.dp(ctx, 8));
        dLp.rightMargin = Theme.dp(ctx, 6);
        collapsedPill.addView(collapsedDot, dLp);

        collapsedTitle = new TextView(ctx);
        collapsedTitle.setText("虚拟屏");
        collapsedTitle.setTextColor(Theme.TEXT);
        collapsedTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        collapsedTitle.setTypeface(Typeface.DEFAULT_BOLD);
        collapsedTitle.setSingleLine(true);
        LinearLayout.LayoutParams tLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        tLp.rightMargin = Theme.dp(ctx, 8);
        collapsedPill.addView(collapsedTitle, tLp);

        expandBtn = makeCompactButton("展开", Theme.TEXT_SOFT);
        expandBtn.setOnClickListener(v -> setCollapsed(false));
        LinearLayout.LayoutParams eLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        eLp.rightMargin = Theme.dp(ctx, 4);
        collapsedPill.addView(expandBtn, eLp);

        collapsedCloseBtn = makeCompactButton("×", Theme.MUTED);
        collapsedCloseBtn.setOnClickListener(v -> hide());
        collapsedPill.addView(collapsedCloseBtn);

        attachDragListener(collapsedPill, false);
    }

    private TextView makeCompactButton(String label, int textColor) {
        TextView btn = new TextView(ctx);
        btn.setText(label);
        btn.setTextColor(textColor);
        btn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
        btn.setTypeface(Typeface.DEFAULT_BOLD);
        btn.setGravity(Gravity.CENTER);
        btn.setSingleLine(true);
        btn.setBackground(Theme.rounded(ctx, Theme.SURFACE_2, 0, 99));
        btn.setPadding(Theme.dp(ctx, 8), Theme.dp(ctx, 3), Theme.dp(ctx, 8), Theme.dp(ctx, 3));
        return btn;
    }

    private void attachDragListener(View target, final boolean supportDoubleTap) {
        final int touchSlop = ViewConfiguration.get(ctx).getScaledTouchSlop();
        target.setOnTouchListener(new View.OnTouchListener() {
            private float downRawX;
            private float downRawY;
            private int startX;
            private int startY;
            private boolean dragging;

            @Override
            public boolean onTouch(View v, MotionEvent ev) {
                if (lp == null || wm == null || root == null) return false;
                switch (ev.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        downRawX = ev.getRawX();
                        downRawY = ev.getRawY();
                        startX = lp.x;
                        startY = lp.y;
                        dragging = false;
                        return true;
                    case MotionEvent.ACTION_MOVE:
                        float dx = ev.getRawX() - downRawX;
                        float dy = ev.getRawY() - downRawY;
                        if (!dragging && Math.hypot(dx, dy) > touchSlop) {
                            dragging = true;
                        }
                        if (dragging) {
                            lp.x = startX + Math.round(dx);
                            lp.y = startY + Math.round(dy);
                            clampWindowPosition(false);
                            try {
                                wm.updateViewLayout(root, lp);
                            } catch (Exception ignored) {
                            }
                        }
                        return true;
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        if (dragging) {
                            clampWindowPosition(true);
                            return true;
                        }
                        if (supportDoubleTap && ev.getActionMasked() == MotionEvent.ACTION_UP) {
                            long now = SystemClock.uptimeMillis();
                            if (now - lastViewportTapMs <= 300L) {
                                lastViewportTapMs = 0L;
                                toggleSize();
                            } else {
                                lastViewportTapMs = now;
                            }
                        }
                        return true;
                    default:
                        return false;
                }
            }
        });
    }

    private void toggleSize() {
        largeSize = !largeSize;
        ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_LARGE, largeSize)
            .apply();
        if (sizeBtn != null) {
            sizeBtn.setText(largeSize ? "小" : "大");
        }
        updateViewportGeometry();
        if (wm != null && root != null && lp != null) {
            clampWindowPosition(true);
            try {
                wm.updateViewLayout(root, lp);
            } catch (Exception ignored) {
            }
        }
        forceRefreshNow();
    }

    private void setCollapsed(boolean nextCollapsed) {
        if (collapsed == nextCollapsed) return;
        collapsed = nextCollapsed;
        if (expandedCard != null) {
            expandedCard.setVisibility(collapsed ? View.GONE : View.VISIBLE);
        }
        if (collapsedPill != null) {
            collapsedPill.setVisibility(collapsed ? View.VISIBLE : View.GONE);
        }
        if (wm != null && root != null && lp != null) {
            clampWindowPosition(true);
            try {
                wm.updateViewLayout(root, lp);
            } catch (Exception ignored) {
            }
        }
        if (collapsed) {
            stopPoller();
        } else if (visible) {
            forceRefreshNow();
            startPollerIfNeeded();
        }
    }

    private void triggerStartVirtualDisplay() {
        if (startingVirtualDisplay) return;
        startingVirtualDisplay = true;
        if (startVdBtn != null) {
            startVdBtn.setEnabled(false);
            startVdBtn.setText("启动中…");
        }
        actionIo.execute(() -> {
            String err = null;
            try {
                JSONObject res = HarnessApi.controlVirtualDisplay("create", null, null, null);
                if (!res.optBoolean("ok", false)) {
                    err = res.optString("error", "创建失败");
                }
            } catch (Exception e) {
                err = e.getMessage() != null ? e.getMessage() : "请求失败";
            }
            final String finalErr = err;
            mainHandler.post(() -> {
                startingVirtualDisplay = false;
                if (startVdBtn != null) {
                    startVdBtn.setEnabled(true);
                    startVdBtn.setText("启动虚拟屏");
                }
                if (finalErr != null) {
                    Toast.makeText(ctx, "启动虚拟屏失败: " + finalErr, Toast.LENGTH_SHORT).show();
                } else {
                    forceRefreshNow();
                }
            });
        });
    }

    private void startPollerIfNeeded() {
        synchronized (pollLock) {
            if (!visible || collapsed || destroyed) return;
            if (pollThread != null && pollThread.isAlive()) {
                pollLock.notifyAll();
                return;
            }
            Thread t = new Thread(this::pollLoop, "mh-vd-preview");
            t.setDaemon(true);
            pollThread = t;
            t.start();
        }
    }

    private void stopPoller() {
        synchronized (pollLock) {
            pollThread = null;
            pendingNudgeAtMs = 0L;
            pollLock.notifyAll();
        }
    }

    private void pollLoop() {
        while (true) {
            boolean shouldRun;
            long seqToSend;
            boolean useLarge;
            synchronized (pollLock) {
                shouldRun = visible && !collapsed && !destroyed && pollThread == Thread.currentThread();
                if (!shouldRun) return;
                if (forceImmediatePoll) {
                    forceImmediatePoll = false;
                    seqToSend = 0L;
                } else {
                    seqToSend = lastFrameSeq;
                }
                useLarge = largeSize;
            }

            PowerManager pm = (PowerManager) ctx.getSystemService(Context.POWER_SERVICE);
            if (pm != null && !pm.isInteractive()) {
                waitPoller(3000L);
                continue;
            }

            int maxDim = useLarge ? 720 : 480;
            int quality = useLarge ? 68 : 58;
            HarnessApi.VDisplayFrame frame = HarnessApi.fetchVirtualDisplayPreviewFrame(maxDim, quality, seqToSend);

            synchronized (pollLock) {
                if (!visible || collapsed || destroyed || pollThread != Thread.currentThread()) {
                    return;
                }
                switch (frame.status) {
                    case FRAME:
                        lastFrameSeq = frame.frameSeq;
                        break;
                    case UNCHANGED:
                        if (frame.frameSeq > 0L) {
                            lastFrameSeq = frame.frameSeq;
                        }
                        break;
                    case WAITING_FRAME:
                    case INACTIVE:
                    case ERROR:
                        lastFrameSeq = 0L;
                        break;
                }
            }

            mainHandler.post(() -> applyFrameOnMain(frame));

            long delayMs;
            if (frame.status == HarnessApi.VDisplayFrame.Status.INACTIVE
                || frame.status == HarnessApi.VDisplayFrame.Status.ERROR) {
                delayMs = 2500L;
            } else if (taskRunning) {
                delayMs = 500L;
            } else {
                delayMs = 1400L;
            }
            waitPoller(delayMs);
        }
    }

    private void waitPoller(long baseDelayMs) {
        long deadline = SystemClock.elapsedRealtime() + baseDelayMs;
        synchronized (pollLock) {
            while (visible && !collapsed && !destroyed && pollThread == Thread.currentThread()) {
                if (forceImmediatePoll) return;
                long now = SystemClock.elapsedRealtime();
                if (pendingNudgeAtMs > 0L) {
                    if (now >= pendingNudgeAtMs) {
                        pendingNudgeAtMs = 0L;
                        return;
                    }
                    long rem = Math.min(pendingNudgeAtMs - now, Math.max(1L, deadline - now));
                    try {
                        pollLock.wait(rem);
                    } catch (InterruptedException ignored) {
                        return;
                    }
                    continue;
                }
                long rem = deadline - now;
                if (rem <= 0L) return;
                try {
                    pollLock.wait(rem);
                } catch (InterruptedException ignored) {
                    return;
                }
            }
        }
    }

    private void applyFrameOnMain(HarnessApi.VDisplayFrame frame) {
        if (!visible || root == null || frame == null) return;
        lastStatus = frame.status;
        if (frame.displayId > 0) {
            virtualDisplayId = frame.displayId;
        } else if (frame.status == HarnessApi.VDisplayFrame.Status.INACTIVE) {
            virtualDisplayId = 0;
        }

        boolean sizeChanged = false;
        if (frame.width > 0 && frame.height > 0
            && (frame.width != virtualW || frame.height != virtualH)) {
            virtualW = frame.width;
            virtualH = frame.height;
            sizeChanged = true;
        } else if (frame.status == HarnessApi.VDisplayFrame.Status.INACTIVE
            && (virtualW != 0 || virtualH != 0)) {
            virtualW = 0;
            virtualH = 0;
            sizeChanged = true;
        }
        if (sizeChanged) {
            updateViewportGeometry();
        }

        if (frame.status == HarnessApi.VDisplayFrame.Status.FRAME && frame.bitmap != null) {
            // Never recycle a bitmap previously assigned to ImageView (can race with HWUI).
            currentBitmap = frame.bitmap;
            if (previewImage != null) {
                previewImage.setImageBitmap(currentBitmap);
            }
            if (placeholderBox != null) {
                placeholderBox.setVisibility(View.GONE);
            }
        } else if (frame.status == HarnessApi.VDisplayFrame.Status.WAITING_FRAME
            || frame.status == HarnessApi.VDisplayFrame.Status.INACTIVE
            || frame.status == HarnessApi.VDisplayFrame.Status.ERROR) {
            currentBitmap = null;
            if (previewImage != null) {
                previewImage.setImageBitmap(null);
            }
        }
        applyStatusViews();
    }

    private void applyStatusViews() {
        int dotColor;
        if (lastStatus == HarnessApi.VDisplayFrame.Status.ERROR) {
            dotColor = Theme.RED;
        } else if (lastStatus == HarnessApi.VDisplayFrame.Status.FRAME
            || lastStatus == HarnessApi.VDisplayFrame.Status.UNCHANGED) {
            dotColor = Theme.BRAND;
        } else if (lastStatus == HarnessApi.VDisplayFrame.Status.WAITING_FRAME) {
            dotColor = Theme.AMBER;
        } else {
            dotColor = Theme.MUTED;
        }

        GradientDrawable dotDrawable = Theme.circle(dotColor);
        if (headerDot != null) headerDot.setBackground(dotDrawable);
        if (collapsedDot != null) collapsedDot.setBackground(Theme.circle(dotColor));

        String titleText = virtualDisplayId > 0 ? ("虚拟屏 #" + virtualDisplayId) : "虚拟屏";
        if (headerTitle != null) headerTitle.setText(titleText);
        if (collapsedTitle != null) collapsedTitle.setText(titleText);

        if (placeholderBox != null && placeholderText != null) {
            if (lastStatus == HarnessApi.VDisplayFrame.Status.FRAME
                || lastStatus == HarnessApi.VDisplayFrame.Status.UNCHANGED) {
                if (currentBitmap != null) {
                    placeholderBox.setVisibility(View.GONE);
                }
            } else {
                placeholderBox.setVisibility(View.VISIBLE);
                if (lastStatus == HarnessApi.VDisplayFrame.Status.WAITING_FRAME) {
                    placeholderText.setText("虚拟屏已就绪\n等待应用渲染画面…");
                    if (startVdBtn != null) startVdBtn.setVisibility(View.GONE);
                } else if (lastStatus == HarnessApi.VDisplayFrame.Status.ERROR) {
                    placeholderText.setText("引擎未连接");
                    if (startVdBtn != null) startVdBtn.setVisibility(View.GONE);
                } else {
                    placeholderText.setText("后台虚拟屏未启动");
                    if (startVdBtn != null) startVdBtn.setVisibility(View.VISIBLE);
                }
            }
        }
        if (activityText != null) {
            activityText.setText(currentActivityText);
        }
        if (stopBtn != null) {
            stopBtn.setVisibility(taskRunning ? View.VISIBLE : View.GONE);
        }
    }

    private int[] computeViewportSize() {
        int targetW = Theme.dp(ctx, largeSize ? 226 : 152);
        int maxW = Math.max(Theme.dp(ctx, 120), Math.round(screenW * 0.72f));
        int vpW = Math.min(targetW, maxW);

        float ratio = (virtualW > 0 && virtualH > 0)
            ? ((float) virtualH / (float) virtualW)
            : (20f / 9f);
        if (ratio < 0.45f) ratio = 0.45f;
        if (ratio > 2.5f) ratio = 2.5f;

        int maxH = Math.max(Theme.dp(ctx, 140), Math.round(screenH * 0.58f));
        int vpH = Math.min(maxH, Math.max(Theme.dp(ctx, 96), Math.round(vpW * ratio)));
        return new int[]{vpW, vpH};
    }

    private void updateViewportGeometry() {
        if (viewport == null) return;
        int[] vpSize = computeViewportSize();
        ViewOutlineProvider provider = viewport.getOutlineProvider();
        LinearLayout.LayoutParams vLp = (LinearLayout.LayoutParams) viewport.getLayoutParams();
        if (vLp == null) {
            vLp = new LinearLayout.LayoutParams(vpSize[0], vpSize[1]);
        } else if (vLp.width == vpSize[0] && vLp.height == vpSize[1]) {
            return;
        } else {
            vLp.width = vpSize[0];
            vLp.height = vpSize[1];
        }
        viewport.setLayoutParams(vLp);
        if (provider != null) {
            viewport.invalidateOutline();
        }
        if (wm != null && root != null && lp != null) {
            clampWindowPosition(false);
            try {
                wm.updateViewLayout(root, lp);
            } catch (Exception ignored) {
            }
        }
    }

    private int[] estimateWindowSize() {
        if (collapsed) {
            int cw = collapsedPill != null && collapsedPill.getWidth() > 0
                ? collapsedPill.getWidth() : Theme.dp(ctx, 156);
            int ch = collapsedPill != null && collapsedPill.getHeight() > 0
                ? collapsedPill.getHeight() : Theme.dp(ctx, 36);
            return new int[]{cw, ch};
        }
        int[] vpSize = computeViewportSize();
        int estW = vpSize[0] + Theme.dp(ctx, 16);
        int estH = vpSize[1] + Theme.dp(ctx, 68);
        if (expandedCard != null && expandedCard.getWidth() > 0 && expandedCard.getHeight() > 0) {
            estW = Math.max(estW, expandedCard.getWidth());
            estH = Math.max(estH, expandedCard.getHeight());
        }
        return new int[]{estW, estH};
    }

    private void clampWindowPosition(boolean persist) {
        if (lp == null) return;
        int[] size = estimateWindowSize();
        int margin = Theme.dp(ctx, 6);
        int minX = margin;
        int maxX = Math.max(minX, screenW - size[0] - margin);
        int minY = topSafePx + Theme.dp(ctx, 4);
        int maxY = Math.max(minY, screenH - size[1] - Theme.dp(ctx, 16));
        lp.x = Math.max(minX, Math.min(maxX, lp.x));
        lp.y = Math.max(minY, Math.min(maxY, lp.y));
        savedX = lp.x;
        savedY = lp.y;
        if (persist) {
            ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .edit()
                .putInt(KEY_POS_X, savedX)
                .putInt(KEY_POS_Y, savedY)
                .apply();
        }
    }

    private void computeScreenMetrics() {
        DisplayMetrics dm = ctx.getResources().getDisplayMetrics();
        screenW = dm.widthPixels;
        screenH = dm.heightPixels;
        int statusBarH = readStatusBarHeightPx();
        int cutoutBottom = 0;

        if (Build.VERSION.SDK_INT >= 30 && wm != null) {
            try {
                WindowMetrics metrics = wm.getMaximumWindowMetrics();
                Rect bounds = metrics.getBounds();
                if (bounds != null && bounds.width() > 0 && bounds.height() > 0) {
                    screenW = bounds.width();
                    screenH = bounds.height();
                }
                WindowInsets wi = metrics.getWindowInsets();
                if (wi != null) {
                    android.graphics.Insets sb = wi.getInsetsIgnoringVisibility(WindowInsets.Type.statusBars());
                    if (sb != null && sb.top > 0) {
                        statusBarH = sb.top;
                    }
                    DisplayCutout dc = wi.getDisplayCutout();
                    if (dc != null) {
                        Rect top = dc.getBoundingRectTop();
                        if (top != null && top.bottom > cutoutBottom) {
                            cutoutBottom = top.bottom;
                        }
                    }
                }
            } catch (Throwable ignored) {
            }
        } else if (wm != null) {
            try {
                @SuppressWarnings("deprecation")
                Display d = wm.getDefaultDisplay();
                if (d != null) {
                    DisplayCutout dc = d.getCutout();
                    if (dc != null) {
                        Rect top = dc.getBoundingRectTop();
                        if (top != null && top.bottom > cutoutBottom) {
                            cutoutBottom = top.bottom;
                        }
                    }
                }
            } catch (Throwable ignored) {
            }
        }

        if (screenW <= 0) screenW = 1080;
        if (screenH <= 0) screenH = 2400;
        if (statusBarH <= 0) statusBarH = Theme.dp(ctx, 28);
        topSafePx = Math.max(statusBarH, cutoutBottom);
    }

    private int readStatusBarHeightPx() {
        int resId = ctx.getResources().getIdentifier("status_bar_height", "dimen", "android");
        if (resId > 0) {
            int px = ctx.getResources().getDimensionPixelSize(resId);
            if (px > 0) return px;
        }
        return Theme.dp(ctx, 28);
    }
}
