package com.minharness.app;

import android.Manifest;
import android.app.Notification;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.provider.Settings;
import android.speech.RecognitionListener;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;
import android.text.Editable;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.transition.ChangeBounds;
import android.transition.Fade;
import android.transition.TransitionManager;
import android.transition.TransitionSet;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Display;
import android.view.DisplayCutout;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.view.WindowMetrics;
import android.view.animation.DecelerateInterpolator;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Deque;
import java.util.concurrent.CopyOnWriteArraySet;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Dual-mode floating control over any app:
 * 1. Draggable Floating Capsule ("capsule")
 * 2. Cutout-aware Top Dynamic Island ("island")
 * Plus optional Android 16 (API 36+) Live Updates promoted ongoing status-bar pill.
 * Automatically ghosts (FLAG_NOT_TOUCHABLE + low alpha) during touch actions so it never intercepts taps.
 */
public class FloatingControlService extends Service {
    public static final String ACTION_REFRESH_THEME = "com.minharness.app.ACTION_REFRESH_THEME";
    public static final String ACTION_REFRESH_CONFIG = "com.minharness.app.ACTION_REFRESH_CONFIG";
    public static final String ACTION_STOP_TASK = "com.minharness.app.ACTION_STOP_TASK";
    public static final String ACTION_SHOW_VDISPLAY_PREVIEW = "com.minharness.app.ACTION_SHOW_VDISPLAY_PREVIEW";
    public static final String ACTION_HIDE_VDISPLAY_PREVIEW = "com.minharness.app.ACTION_HIDE_VDISPLAY_PREVIEW";
    public static final String ACTION_TOGGLE_VDISPLAY_PREVIEW = "com.minharness.app.ACTION_TOGGLE_VDISPLAY_PREVIEW";
    public static final String STYLE_CAPSULE = "capsule";
    public static final String STYLE_ISLAND = "island";
    public static volatile boolean isRunning = false;
    private static volatile boolean vdisplayPreviewVisible = false;
    private static final CopyOnWriteArraySet<Runnable> previewStateListeners = new CopyOnWriteArraySet<>();

    private static final String PREFS = "minharness_prefs";
    private static final String KEY_OVERLAY_STYLE = "overlay_style";
    private static final String KEY_LIVE_UPDATES = "live_updates_enabled";
    private static final String KEY_ISLAND_OFFSET_X = "island_offset_x";
    private static final String KEY_VDISPLAY_AUTO_PREVIEW = "vdisplay_auto_preview";

    private WindowManager wm;
    private WindowManager.LayoutParams lp;
    private LinearLayout root;

    // Mode 1: Draggable Capsule
    private LinearLayout capsule;
    private View capsuleDot;
    private TextView capsuleText;
    private FrameLayout capsuleStopBtn;

    // Mode 2: Top Cutout-Aware Dynamic Island
    private LinearLayout islandBar;
    private LinearLayout islandLeftWing;
    private View islandDot;
    private TextView islandLeftText;
    private View islandCutoutSpacer;
    private LinearLayout islandRightWing;
    private TextView islandRightText;
    private ImageView islandIdleBrand;
    private FrameLayout islandStopBtn;

    // Shared Expandable Mini Assistant Sheet
    private LinearLayout miniSheet;
    private TextView statusFeed;
    private EditText taskInput;
    private TextView askScreenChip;
    private TextView voiceMicChip;
    private TextView vdisplayPreviewChip;
    private VirtualDisplayPreviewOverlay vdisplayPreview;
    private SpeechRecognizer speechRecognizer;
    private boolean voiceListening = false;
    private final Runnable restoreAskOverlayTask = () -> {
        if (root != null && root.getVisibility() != View.VISIBLE) {
            root.setVisibility(View.VISIBLE);
        }
    };
    private FrameLayout sheetActionCircle;
    private ImageView sheetActionIcon;

    private LinearLayout approvalBox;
    private TextView approvalRiskPill;
    private TextView approvalText;
    private ScrollView approvalDetailScroll;
    private TextView approvalActionDetail;
    private TextView approvalDetailToggle;
    private LinearLayout approvalOptionsBox;
    private EditText approvalNote;
    private TextView approvalScopeBtn;
    private String currentApprovalId = null;
    private String currentApprovalRisk = "";
    private String currentApprovalDetail = "";
    private String currentApprovalScopeKey = null;
    private boolean approvalDetailExpanded = false;

    private LinearLayout maxStepsBox;
    private TextView maxStepsText;
    private String lastSessionId = null;
    private String pausedSessionId = null;
    private String pausedNoticeText = "";

    private String overlayStyle = STYLE_CAPSULE;
    private boolean liveUpdatesEnabled = false;
    private int islandOffsetX = 0;
    private CutoutGeometry geom;

    private boolean taskRunning = false;
    private boolean engineOnline = true;
    private boolean expanded = false;
    private boolean ghostedForTouch = false;
    private boolean islandCompletedFlash = false;
    private int currentStep = 0;
    private int maxSteps = 40;
    private int todoCompleted = 0;
    private int todoTotal = 0;
    private String todoActiveTitle = "";
    private String currentFullLabel = "MinHarness";
    private String currentLeftTag = "就绪";
    private String currentRightDetail = "";
    private String currentShortChip = "AI";
    private String currentNotifTitle = "MinHarness 悬浮助手";
    private String currentNotifDetail = "点击返回对话 · 连按 3 次音量下键物理急停";
    private String lastNotifSignature = "";

    private int savedCapsuleX = 0;
    private int savedCapsuleY = 0;
    private int sheetWidthPx = 0;
    private final Deque<String> recentSteps = new ArrayDeque<>();
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final Runnable restoreGhostTask = this::restoreFromGhost;
    private final Runnable islandIdleCollapseTask = () -> {
        islandCompletedFlash = false;
        if (!taskRunning && currentApprovalId == null) {
            currentFullLabel = "MinHarness";
            currentLeftTag = "就绪";
            currentRightDetail = "";
            currentShortChip = "AI";
            currentNotifTitle = "MinHarness 悬浮助手";
            currentNotifDetail = "点击返回对话 · 连按 3 次音量下键物理急停";
            if (capsuleText != null) {
                capsuleText.setText("MinHarness");
            }
            if (STYLE_ISLAND.equals(overlayStyle) && islandBar != null && !expanded) {
                applyIslandPresentation(true);
            }
            refreshNotification(false);
        }
    };
    private final ExecutorService io = Executors.newFixedThreadPool(3);
    private final TaskControls controls = new TaskControls(io, this::refreshInitialStatus,
        message -> Toast.makeText(this, message, Toast.LENGTH_SHORT).show());
    private final HarnessApi.EventCallback sseListener = new HarnessApi.EventCallback() {
        @Override
        public void onConnectionState(boolean connected) {
            if (connected) {
                engineOnline = true;
                refreshInitialStatus();
            } else {
                mainHandler.post(() -> {
                    controls.selection.disconnect();
                    controls.draw();
                    engineOnline = false;
                    if (!taskRunning && currentApprovalId == null) {
                        islandCompletedFlash = false;
                        setStatusLabels(
                            false,
                            "引擎离线",
                            "已离线",
                            "等待重连",
                            "已离线",
                            "MinHarness · 引擎离线",
                            "正在等待本机 Rust 引擎重连…",
                            false
                        );
                    } else {
                        updateDotColors();
                    }
                });
            }
        }

        @Override
        public void onEvent(JSONObject ev) {
            mainHandler.post(() -> handleEvent(ev));
        }
    };

    public static String getOverlayStyle(Context ctx) {
        if (ctx == null) return STYLE_CAPSULE;
        SharedPreferences sp = ctx.getSharedPreferences(PREFS, MODE_PRIVATE);
        String s = sp.getString(KEY_OVERLAY_STYLE, STYLE_CAPSULE);
        return STYLE_ISLAND.equals(s) ? STYLE_ISLAND : STYLE_CAPSULE;
    }

    public static void setOverlayStyle(Context ctx, String style) {
        if (ctx == null) return;
        String normalized = STYLE_ISLAND.equals(style) ? STYLE_ISLAND : STYLE_CAPSULE;
        ctx.getSharedPreferences(PREFS, MODE_PRIVATE)
            .edit()
            .putString(KEY_OVERLAY_STYLE, normalized)
            .apply();
    }

    public static boolean isIslandStyle(Context ctx) {
        return STYLE_ISLAND.equals(resolveEffectiveStyle(ctx));
    }

    /**
     * The self-drawn top island and the Android 16+ system Live Update chip both live in the status bar
     * and would overlap each other. When both are requested, fall back to the side capsule.
     */
    public static String resolveEffectiveStyle(Context ctx) {
        String stored = getOverlayStyle(ctx);
        if (STYLE_ISLAND.equals(stored) && LiveUpdateNotifier.isSupported() && isLiveUpdatesEnabled(ctx)) {
            return STYLE_CAPSULE;
        }
        return stored;
    }

    private static int getIslandOffsetX(Context ctx) {
        if (ctx == null) return 0;
        return ctx.getSharedPreferences(PREFS, MODE_PRIVATE).getInt(KEY_ISLAND_OFFSET_X, 0);
    }

    public static boolean isLiveUpdatesEnabled(Context ctx) {
        if (ctx == null) return false;
        return ctx.getSharedPreferences(PREFS, MODE_PRIVATE).getBoolean(KEY_LIVE_UPDATES, false);
    }

    public static void setLiveUpdatesEnabled(Context ctx, boolean enabled) {
        if (ctx == null) return;
        ctx.getSharedPreferences(PREFS, MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_LIVE_UPDATES, enabled)
            .apply();
    }

    public static boolean isVirtualDisplayAutoPreview(Context ctx) {
        if (ctx == null) return true;
        return ctx.getSharedPreferences(PREFS, MODE_PRIVATE).getBoolean(KEY_VDISPLAY_AUTO_PREVIEW, true);
    }

    public static void setVirtualDisplayAutoPreview(Context ctx, boolean enabled) {
        if (ctx == null) return;
        ctx.getSharedPreferences(PREFS, MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_VDISPLAY_AUTO_PREVIEW, enabled)
            .apply();
    }

    public static boolean isVDisplayPreviewVisible() {
        return vdisplayPreviewVisible;
    }

    public static void addPreviewStateListener(Runnable r) {
        if (r != null) previewStateListeners.add(r);
    }

    public static void removePreviewStateListener(Runnable r) {
        if (r != null) previewStateListeners.remove(r);
    }

    private void notifyPreviewStateListeners() {
        for (Runnable r : previewStateListeners) {
            try {
                r.run();
            } catch (Throwable ignored) {
            }
        }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public void onCreate() {
        super.onCreate();
        Theme.apply(this);
        DaemonManager.init(this);
        HarnessApi.setAuthToken(DaemonManager.getOrCreateAuthToken(this));
        overlayStyle = resolveEffectiveStyle(this);
        liveUpdatesEnabled = isLiveUpdatesEnabled(this);
        islandOffsetX = getIslandOffsetX(this);
        isRunning = true;
        startForegroundSafe();
        vdisplayPreview = new VirtualDisplayPreviewOverlay(this, new VirtualDisplayPreviewOverlay.Callbacks() {
            @Override
            public void onVisibilityChanged(boolean vis) {
                vdisplayPreviewVisible = vis;
                mainHandler.post(() -> {
                    syncMiniSheetVDisplayChip();
                    notifyPreviewStateListeners();
                });
            }

            @Override
            public void onStopTaskRequested() {
                controls.stopPreview();
            }
        });
        createOverlay();
        HarnessEventHub.addListener(sseListener);
        refreshInitialStatus();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null) {
            String action = intent.getAction();
            if (ACTION_STOP_TASK.equals(action)) {
                controls.stop(intent.getData() == null ? null : intent.getData().getSchemeSpecificPart());
                return START_STICKY;
            }
            if (ACTION_SHOW_VDISPLAY_PREVIEW.equals(action)) {
                if (vdisplayPreview != null) {
                    vdisplayPreview.show();
                }
                return START_STICKY;
            }
            if (ACTION_HIDE_VDISPLAY_PREVIEW.equals(action)) {
                if (vdisplayPreview != null) {
                    vdisplayPreview.hide();
                }
                return START_STICKY;
            }
            if (ACTION_TOGGLE_VDISPLAY_PREVIEW.equals(action)) {
                if (vdisplayPreview != null) {
                    vdisplayPreview.toggle();
                }
                return START_STICKY;
            }
            if (ACTION_REFRESH_THEME.equals(action) || ACTION_REFRESH_CONFIG.equals(action)) {
                int oldPort = DaemonManager.getPort();
                Theme.apply(this);
                DaemonManager.init(this);
                overlayStyle = resolveEffectiveStyle(this);
                liveUpdatesEnabled = isLiveUpdatesEnabled(this);
                islandOffsetX = getIslandOffsetX(this);
                rebuildOverlayPreservingState();
                if (vdisplayPreview != null) {
                    vdisplayPreview.refreshTheme();
                }
                refreshNotification(true);
                if (DaemonManager.getPort() != oldPort) {
                    HarnessEventHub.forceReconnect();
                }
                refreshInitialStatus();
            }
        }
        return START_STICKY;
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        Theme.apply(this);
        if (vdisplayPreview != null) {
            vdisplayPreview.onConfigurationChanged();
        }
        if (wm == null || root == null || lp == null) return;
        geom = CutoutGeometry.compute(this, wm);
        sheetWidthPx = Math.min(Theme.dp(this, 324), Math.max(Theme.dp(this, 240), geom.screenW - Theme.dp(this, 28)));
        if (expanded) {
            applyExpandedLayoutParams();
        } else if (STYLE_ISLAND.equals(overlayStyle)) {
            applyCollapsedWindowLayout();
            applyIslandPresentation(false);
        } else {
            int capW = (capsule != null && capsule.getWidth() > 0) ? capsule.getWidth() : Theme.dp(this, 110);
            int capH = (capsule != null && capsule.getHeight() > 0) ? capsule.getHeight() : Theme.dp(this, 40);
            int margin = Theme.dp(this, 8);
            int topMin = Theme.dp(this, 44);
            int botMax = Math.max(topMin, geom.screenH - capH - Theme.dp(this, 48));
            savedCapsuleX = clamp(savedCapsuleX, margin, Math.max(margin, geom.screenW - capW - margin));
            savedCapsuleY = clamp(savedCapsuleY, topMin, botMax);
            lp.x = savedCapsuleX;
            lp.y = savedCapsuleY;
        }
        try {
            wm.updateViewLayout(root, lp);
        } catch (Exception ignored) {
        }
    }

    @Override
    public void onDestroy() {
        controls.close();
        isRunning = false;
        vdisplayPreviewVisible = false;
        notifyPreviewStateListeners();
        HarnessEventHub.removeListener(sseListener);
        mainHandler.removeCallbacks(restoreGhostTask);
        mainHandler.removeCallbacks(islandIdleCollapseTask);
        mainHandler.removeCallbacks(restoreAskOverlayTask);
        destroyVoiceRecognizerOnMain();
        if (vdisplayPreview != null) {
            vdisplayPreview.destroy();
            vdisplayPreview = null;
        }
        io.shutdownNow();
        if (wm != null && root != null) {
            try {
                wm.removeView(root);
            } catch (Exception ignored) {
            }
        }
        super.onDestroy();
    }

    private void startForegroundSafe() {
        boolean useTodoProgress = todoTotal > 0 && taskRunning && currentApprovalId == null;
        int notifCur = useTodoProgress ? todoCompleted : currentStep;
        int notifMax = useTodoProgress ? todoTotal : maxSteps;
        Notification notif = LiveUpdateNotifier.buildNotification(
            this,
            liveUpdatesEnabled,
            controls.selection.target(),
            taskRunning,
            currentApprovalId != null,
            notifCur,
            notifMax,
            currentShortChip,
            currentNotifTitle,
            currentNotifDetail
        );
        lastNotifSignature = computeNotifSignature();
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(LiveUpdateNotifier.NOTIF_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
        } else {
            startForeground(LiveUpdateNotifier.NOTIF_ID, notif);
        }
    }

    private String computeNotifSignature() {
        boolean awaiting = currentApprovalId != null;
        return liveUpdatesEnabled
            + "|" + controls.selection.target()
            + "|" + taskRunning
            + "|" + awaiting
            + "|" + currentStep
            + "|" + maxSteps
            + "|" + todoCompleted
            + "|" + todoTotal
            + "|" + currentShortChip
            + "|" + currentNotifTitle
            + "|" + currentNotifDetail;
    }

    private void refreshNotification(boolean force) {
        String sig = computeNotifSignature();
        if (!force && sig.equals(lastNotifSignature)) {
            return;
        }
        lastNotifSignature = sig;
        boolean useTodoProgress = todoTotal > 0 && taskRunning && currentApprovalId == null;
        int notifCur = useTodoProgress ? todoCompleted : currentStep;
        int notifMax = useTodoProgress ? todoTotal : maxSteps;
        Notification notif = LiveUpdateNotifier.buildNotification(
            this,
            liveUpdatesEnabled,
            controls.selection.target(),
            taskRunning,
            currentApprovalId != null,
            notifCur,
            notifMax,
            currentShortChip,
            currentNotifTitle,
            currentNotifDetail
        );
        LiveUpdateNotifier.notifyUpdate(this, notif);
    }

    private void createOverlay() {
        if (!Settings.canDrawOverlays(this)) {
            root = null;
            capsule = null;
            islandBar = null;
            miniSheet = null;
            return;
        }

        wm = (WindowManager) getSystemService(WINDOW_SERVICE);
        geom = CutoutGeometry.compute(this, wm);
        sheetWidthPx = Math.min(Theme.dp(this, 324), Math.max(Theme.dp(this, 240), geom.screenW - Theme.dp(this, 28)));

        boolean isIsland = STYLE_ISLAND.equals(overlayStyle);
        if (savedCapsuleX == 0 && savedCapsuleY == 0) {
            savedCapsuleX = Theme.dp(this, 16);
            savedCapsuleY = Theme.dp(this, 120);
        }

        lp = new WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                | WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH
                | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT
        );

        root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setGravity(isIsland ? Gravity.CENTER_HORIZONTAL : Gravity.NO_GRAVITY);
        // Critical: mh-android ui_tree.rs skips subtrees starting with "minharness_overlay"
        root.setContentDescription("minharness_overlay_root");
        root.setOnTouchListener((v, event) -> {
            if (expanded && currentApprovalId == null && event.getAction() == MotionEvent.ACTION_OUTSIDE) {
                setExpanded(false);
                return true;
            }
            return false;
        });

        capsule = null;
        islandBar = null;
        if (isIsland) {
            buildIsland();
            root.addView(islandBar);
        } else {
            buildCapsule();
            root.addView(capsule);
        }

        buildMiniSheet();
        root.addView(miniSheet);
        miniSheet.setVisibility(View.GONE);

        applyCollapsedWindowLayout();
        if (isIsland) {
            applyIslandPresentation(false);
        }

        try {
            wm.addView(root, lp);
        } catch (Exception ignored) {
            root = null;
        }
    }

    private void applyCollapsedWindowLayout() {
        if (lp == null) return;
        boolean isIsland = STYLE_ISLAND.equals(overlayStyle);
        lp.width = WindowManager.LayoutParams.WRAP_CONTENT;
        lp.height = WindowManager.LayoutParams.WRAP_CONTENT;
        int baseFlags = WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
            | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
            | WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH
            | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN;
        if (ghostedForTouch) {
            baseFlags |= WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE;
        }
        if (isIsland) {
            lp.flags = baseFlags;
            lp.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
            lp.x = clampIslandX(geom.cutoutCenterOffsetX + islandOffsetX, currentIslandWidthEstimate());
            lp.y = geom.islandTopYPx;
            if (Build.VERSION.SDK_INT >= 30) {
                lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
                Api30.clearFitInsets(lp);
            } else if (Build.VERSION.SDK_INT >= 28) {
                lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            }
        } else {
            lp.flags = baseFlags;
            lp.gravity = Gravity.TOP | Gravity.START;
            lp.x = savedCapsuleX;
            lp.y = savedCapsuleY;
            if (Build.VERSION.SDK_INT >= 28) {
                lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_DEFAULT;
            }
        }
    }

    private void rebuildOverlayPreservingState() {
        String prevFeed = statusFeed != null ? statusFeed.getText().toString() : "随时在这里给 AI 下指令";
        String prevInput = taskInput != null ? taskInput.getText().toString() : "";
        String prevApprovalText = approvalText != null ? approvalText.getText().toString() : "";
        String prevApprovalDetail = currentApprovalDetail;
        boolean prevApprovalExpanded = approvalDetailExpanded;
        String prevPausedSid = pausedSessionId;
        String prevPausedNotice = pausedNoticeText;
        boolean wasExpanded = expanded;
        int prevX = savedCapsuleX;
        int prevY = savedCapsuleY;

        if (wm != null && root != null) {
            try {
                wm.removeView(root);
            } catch (Exception ignored) {
            }
        }
        expanded = false;
        savedCapsuleX = prevX;
        savedCapsuleY = prevY;
        createOverlay();
        if (root == null) {
            return;
        }

        if (statusFeed != null) {
            statusFeed.setText(prevFeed);
        }
        if (taskInput != null) {
            taskInput.setText(prevInput);
        }
        applyUiToViews(false);

        if (currentApprovalId != null && approvalBox != null) {
            applyApprovalRiskStyle(currentApprovalRisk);
            approvalText.setText(prevApprovalText);
            currentApprovalDetail = prevApprovalDetail;
            approvalDetailExpanded = prevApprovalExpanded;
            updateApprovalDetailView();
            approvalBox.setVisibility(View.VISIBLE);
            updateDotColors();
        }
        if (prevPausedSid != null && maxStepsBox != null && maxStepsText != null) {
            pausedSessionId = prevPausedSid;
            pausedNoticeText = prevPausedNotice;
            maxStepsText.setText(prevPausedNotice);
            maxStepsBox.setVisibility(View.VISIBLE);
            updateDotColors();
        }
        if (wasExpanded) {
            setExpanded(true);
        } else {
            try {
                wm.updateViewLayout(root, lp);
            } catch (Exception ignored) {
            }
        }
        syncMiniSheetVDisplayChip();
    }

    /**
     * Temporarily make the overlay touch-passthrough (FLAG_NOT_TOUCHABLE) before an automated tap/swipe
     * so `input tap` NEVER gets intercepted by the floating control!
     */
    private void ghostForAutomatedTouch() {
        if (vdisplayPreview != null) {
            vdisplayPreview.setGhost(true);
        }
        if (root == null || lp == null || wm == null || currentApprovalId != null) return;
        mainHandler.removeCallbacks(restoreGhostTask);
        if (expanded) {
            setExpanded(false);
        }
        if (!ghostedForTouch) {
            ghostedForTouch = true;
            lp.flags |= WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE;
            root.setAlpha(0.25f);
            try {
                wm.updateViewLayout(root, lp);
            } catch (Exception ignored) {
            }
        }
        mainHandler.postDelayed(restoreGhostTask, 950);
    }

    private void restoreFromGhost() {
        if (vdisplayPreview != null) {
            vdisplayPreview.setGhost(false);
        }
        if (!ghostedForTouch || root == null || lp == null || wm == null) return;
        ghostedForTouch = false;
        lp.flags &= ~WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE;
        root.setAlpha(1.0f);
        try {
            wm.updateViewLayout(root, lp);
        } catch (Exception ignored) {
        }
    }

    private void buildCapsule() {
        capsule = new LinearLayout(this);
        capsule.setOrientation(LinearLayout.HORIZONTAL);
        capsule.setGravity(Gravity.CENTER_VERTICAL);
        capsule.setBackground(Theme.rounded(this, Theme.OVERLAY_BG, Theme.OVERLAY_STROKE, 99));
        capsule.setPadding(Theme.dp(this, 12), Theme.dp(this, 8), Theme.dp(this, 10), Theme.dp(this, 8));

        capsuleDot = new View(this);
        capsuleDot.setBackground(Theme.circle(Theme.GREEN));
        LinearLayout.LayoutParams dlp = new LinearLayout.LayoutParams(Theme.dp(this, 7), Theme.dp(this, 7));
        dlp.rightMargin = Theme.dp(this, 8);
        capsule.addView(capsuleDot, dlp);

        capsuleText = new TextView(this);
        capsuleText.setText(currentFullLabel);
        capsuleText.setTextColor(Theme.TEXT);
        capsuleText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        capsuleText.setTypeface(Typeface.DEFAULT_BOLD);
        capsuleText.setMaxWidth(Theme.dp(this, 190));
        capsuleText.setSingleLine(true);
        capsuleText.setEllipsize(TextUtils.TruncateAt.END);
        capsule.addView(capsuleText);

        capsuleStopBtn = new FrameLayout(this);
        capsuleStopBtn.setBackground(Theme.circle(Theme.RED));
        ImageView stopIcon = new ImageView(this);
        stopIcon.setImageResource(R.drawable.ic_stop);
        stopIcon.setColorFilter(Color.WHITE);
        int sp = Theme.dp(this, 5);
        stopIcon.setPadding(sp, sp, sp, sp);
        capsuleStopBtn.addView(stopIcon, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT
        ));
        LinearLayout.LayoutParams sLp = new LinearLayout.LayoutParams(Theme.dp(this, 24), Theme.dp(this, 24));
        sLp.leftMargin = Theme.dp(this, 9);
        capsuleStopBtn.setVisibility(View.GONE);
        capsuleStopBtn.setOnClickListener(v -> controls.stop());
        capsule.addView(capsuleStopBtn, sLp);

        capsule.setOnTouchListener(new View.OnTouchListener() {
            private int startX, startY;
            private float touchX, touchY;
            private boolean dragged;

            @Override
            public boolean onTouch(View v, MotionEvent event) {
                switch (event.getAction()) {
                    case MotionEvent.ACTION_DOWN:
                        startX = lp.x;
                        startY = lp.y;
                        touchX = event.getRawX();
                        touchY = event.getRawY();
                        dragged = false;
                        return true;
                    case MotionEvent.ACTION_MOVE:
                        int dx = Math.round(event.getRawX() - touchX);
                        int dy = Math.round(event.getRawY() - touchY);
                        if (Math.abs(dx) > 10 || Math.abs(dy) > 10) {
                            dragged = true;
                            int screenW = getResources().getDisplayMetrics().widthPixels;
                            int screenH = getResources().getDisplayMetrics().heightPixels;
                            int capW = Math.max(capsule.getWidth(), Theme.dp(FloatingControlService.this, 110));
                            int capH = Math.max(capsule.getHeight(), Theme.dp(FloatingControlService.this, 40));
                            int margin = Theme.dp(FloatingControlService.this, 8);
                            int topMin = Theme.dp(FloatingControlService.this, 44);
                            int botMax = Math.max(topMin, screenH - capH - Theme.dp(FloatingControlService.this, 48));
                            lp.x = Math.max(margin, Math.min(screenW - capW - margin, startX + dx));
                            lp.y = Math.max(topMin, Math.min(botMax, startY + dy));
                            savedCapsuleX = lp.x;
                            savedCapsuleY = lp.y;
                            wm.updateViewLayout(root, lp);
                        }
                        return true;
                    case MotionEvent.ACTION_UP:
                        if (!dragged) {
                            setExpanded(true);
                        }
                        return true;
                }
                return false;
            }
        });
    }

    private void buildIsland() {
        islandBar = new LinearLayout(this);
        islandBar.setOrientation(LinearLayout.HORIZONTAL);
        islandBar.setGravity(Gravity.CENTER_VERTICAL);

        GradientDrawable islandBg = new GradientDrawable();
        islandBg.setColor(Color.parseColor("#FA050507"));
        islandBg.setCornerRadius(Theme.dp(this, 99));
        islandBg.setStroke(Theme.dp(this, 1), Color.parseColor("#2A2A34"));
        islandBar.setBackground(islandBg);
        islandBar.setElevation(Theme.dp(this, 6));
        islandBar.setLayoutParams(new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, geom.islandHeightPx
        ));

        islandLeftWing = new LinearLayout(this);
        islandLeftWing.setOrientation(LinearLayout.HORIZONTAL);
        islandLeftWing.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);

        islandDot = new View(this);
        islandDot.setBackground(Theme.circle(Theme.GREEN));
        LinearLayout.LayoutParams dotLp = new LinearLayout.LayoutParams(Theme.dp(this, 7), Theme.dp(this, 7));
        islandLeftWing.addView(islandDot, dotLp);

        islandLeftText = new TextView(this);
        islandLeftText.setTextColor(Color.parseColor("#F4F4F6"));
        islandLeftText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        islandLeftText.setTypeface(Typeface.DEFAULT_BOLD);
        islandLeftText.setSingleLine(true);
        islandLeftText.setEllipsize(TextUtils.TruncateAt.END);
        LinearLayout.LayoutParams ltLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        ltLp.leftMargin = Theme.dp(this, 6);
        islandLeftWing.addView(islandLeftText, ltLp);
        islandBar.addView(islandLeftWing);

        islandCutoutSpacer = new View(this);
        islandBar.addView(islandCutoutSpacer, new LinearLayout.LayoutParams(
            Math.max(0, geom.cutoutGapPx), Theme.dp(this, 1)
        ));

        islandRightWing = new LinearLayout(this);
        islandRightWing.setOrientation(LinearLayout.HORIZONTAL);
        islandRightWing.setGravity(Gravity.CENTER_VERTICAL | Gravity.END);

        islandRightText = new TextView(this);
        islandRightText.setTextColor(Color.parseColor("#DCDCE6"));
        islandRightText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        islandRightText.setSingleLine(true);
        islandRightText.setEllipsize(TextUtils.TruncateAt.END);
        islandRightText.setGravity(Gravity.END | Gravity.CENTER_VERTICAL);
        islandRightWing.addView(islandRightText, new LinearLayout.LayoutParams(
            0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f
        ));

        islandIdleBrand = new ImageView(this);
        islandIdleBrand.setImageResource(R.drawable.ic_notif);
        islandIdleBrand.setColorFilter(Color.parseColor("#B0B0BE"));
        islandIdleBrand.setAlpha(0.78f);
        int brandSize = Theme.dp(this, 13);
        islandRightWing.addView(islandIdleBrand, new LinearLayout.LayoutParams(brandSize, brandSize));

        islandStopBtn = new FrameLayout(this);
        islandStopBtn.setBackground(Theme.circle(Theme.RED));
        ImageView stopIcon = new ImageView(this);
        stopIcon.setImageResource(R.drawable.ic_stop);
        stopIcon.setColorFilter(Color.WHITE);
        int sp = Theme.dp(this, 4);
        stopIcon.setPadding(sp, sp, sp, sp);
        islandStopBtn.addView(stopIcon, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT
        ));
        LinearLayout.LayoutParams sLp = new LinearLayout.LayoutParams(Theme.dp(this, 22), Theme.dp(this, 22));
        sLp.leftMargin = Theme.dp(this, 6);
        islandStopBtn.setVisibility(View.GONE);
        islandStopBtn.setOnClickListener(v -> controls.stop());
        islandRightWing.addView(islandStopBtn, sLp);

        islandBar.addView(islandRightWing);

        islandBar.setOnTouchListener(new View.OnTouchListener() {
            private float downX, downY;
            private int startLpX;
            private boolean swipeConsumed;
            private boolean draggingX;

            @Override
            public boolean onTouch(View v, MotionEvent event) {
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
                        int slop = Theme.dp(FloatingControlService.this, 14);
                        if (draggingX) {
                            moveIslandHorizontally(startLpX + Math.round(dx));
                            return true;
                        }
                        if (swipeConsumed) {
                            return true;
                        }
                        if (dy > Theme.dp(FloatingControlService.this, 18) && Math.abs(dy) > Math.abs(dx)) {
                            swipeConsumed = true;
                            setExpanded(true);
                        } else if (Math.abs(dx) > slop && Math.abs(dx) > Math.abs(dy)) {
                            // Horizontal drag: let the user slide the island away from system status-bar chips
                            draggingX = true;
                            swipeConsumed = true;
                            moveIslandHorizontally(startLpX + Math.round(dx));
                        } else if (Math.abs(dx) > slop || Math.abs(dy) > slop) {
                            swipeConsumed = true;
                        }
                        return true;
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        if (draggingX) {
                            commitIslandOffset();
                        } else if (!swipeConsumed && event.getAction() == MotionEvent.ACTION_UP) {
                            setExpanded(true);
                        }
                        return true;
                }
                return false;
            }
        });
    }

    private boolean useCutoutWings() {
        // The island sits strictly below topSafe/StatusBar so TYPE_APPLICATION_OVERLAY never sits
        // beneath StatusBar icons or StatusBar touch interception, making a center cutout gap unneeded.
        return false;
    }

    private int islandActiveWidthPx() {
        return Math.min(
            Theme.dp(this, 248),
            Math.max(Theme.dp(this, 200), Math.round(geom.screenW * 0.6f))
        );
    }

    private int currentIslandWidthEstimate() {
        if (islandBar != null && islandBar.getWidth() > 0) {
            return islandBar.getWidth();
        }
        return Theme.dp(this, 96);
    }

    private int clampIslandX(int x, int barWidthPx) {
        if (geom == null) return x;
        int maxOff = Math.max(0, geom.screenW / 2 - barWidthPx / 2 - Theme.dp(this, 6));
        return clamp(x, -maxOff, maxOff);
    }

    private void moveIslandHorizontally(int targetX) {
        if (lp == null || wm == null || root == null || geom == null || expanded) return;
        lp.x = clampIslandX(targetX, currentIslandWidthEstimate());
        try {
            wm.updateViewLayout(root, lp);
        } catch (Exception ignored) {
        }
    }

    private void commitIslandOffset() {
        if (lp == null || geom == null) return;
        int off = lp.x - geom.cutoutCenterOffsetX;
        // Snap back to the centered (cutout-wrapping) position when released near the middle
        if (Math.abs(off) < Theme.dp(this, 24)) {
            off = 0;
        }
        islandOffsetX = off;
        getSharedPreferences(PREFS, MODE_PRIVATE).edit().putInt(KEY_ISLAND_OFFSET_X, off).apply();
        lp.x = clampIslandX(geom.cutoutCenterOffsetX + off, currentIslandWidthEstimate());
        applyIslandPresentation(true);
        if (wm != null && root != null && root.isAttachedToWindow()) {
            try {
                wm.updateViewLayout(root, lp);
            } catch (Exception ignored) {
            }
        }
    }

    private void applyIslandPresentation(boolean animate) {
        if (islandBar == null || root == null) return;
        if (animate && !expanded && root.isAttachedToWindow()) {
            TransitionSet ts = new TransitionSet();
            ts.setOrdering(TransitionSet.ORDERING_TOGETHER);
            ts.addTransition(new ChangeBounds());
            ts.addTransition(new Fade(Fade.IN | Fade.OUT));
            ts.setDuration(220);
            ts.setInterpolator(new DecelerateInterpolator());
            TransitionManager.beginDelayedTransition(root, ts);
        }

        boolean active = taskRunning || currentApprovalId != null || islandCompletedFlash;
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
                barLp.width = geom.cutoutGapPx + Theme.dp(this, 56);
                barLp.height = geom.islandHeightPx;
                islandBar.setPadding(Theme.dp(this, 9), 0, Theme.dp(this, 9), 0);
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
                islandBar.setPadding(Theme.dp(this, 12), 0, Theme.dp(this, 8), 0);
                islandLeftWing.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);
                islandRightWing.setGravity(Gravity.CENTER_VERTICAL | Gravity.END);

                LinearLayout.LayoutParams dotLp = (LinearLayout.LayoutParams) islandDot.getLayoutParams();
                dotLp.rightMargin = 0;
                islandDot.setLayoutParams(dotLp);

                LinearLayout.LayoutParams ltLp = new LinearLayout.LayoutParams(
                    0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f
                );
                ltLp.leftMargin = Theme.dp(this, 6);
                islandLeftText.setLayoutParams(ltLp);
                islandLeftText.setMaxWidth(Integer.MAX_VALUE);
                islandLeftText.setText(currentLeftTag);
                islandLeftText.setVisibility(View.VISIBLE);

                LinearLayout.LayoutParams rtLp = (LinearLayout.LayoutParams) islandRightText.getLayoutParams();
                rtLp.width = 0;
                rtLp.weight = 1f;
                rtLp.rightMargin = taskRunning ? Theme.dp(this, 2) : Theme.dp(this, 4);
                islandRightText.setLayoutParams(rtLp);
                islandRightText.setText(currentRightDetail);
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
                islandBar.setPadding(Theme.dp(this, 11), 0, Theme.dp(this, 11), 0);

                LinearLayout.LayoutParams dotLp = (LinearLayout.LayoutParams) islandDot.getLayoutParams();
                dotLp.rightMargin = Theme.dp(this, 7);
                islandDot.setLayoutParams(dotLp);

                islandLeftText.setVisibility(View.GONE);
                islandRightText.setVisibility(View.GONE);
                islandStopBtn.setVisibility(View.GONE);
                islandIdleBrand.setVisibility(View.VISIBLE);
            } else {
                barLp.width = LinearLayout.LayoutParams.WRAP_CONTENT;
                barLp.height = geom.islandActiveHeightPx;
                islandBar.setPadding(Theme.dp(this, 12), 0, Theme.dp(this, 8), 0);

                LinearLayout.LayoutParams dotLp = (LinearLayout.LayoutParams) islandDot.getLayoutParams();
                dotLp.rightMargin = 0;
                islandDot.setLayoutParams(dotLp);

                LinearLayout.LayoutParams ltLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                ltLp.leftMargin = Theme.dp(this, 7);
                ltLp.rightMargin = taskRunning ? 0 : Theme.dp(this, 4);
                islandLeftText.setLayoutParams(ltLp);
                islandLeftText.setMaxWidth(Math.min(Theme.dp(this, 160), Math.max(Theme.dp(this, 110), geom.screenW - Theme.dp(this, 120))));
                islandLeftText.setText(currentFullLabel);
                islandLeftText.setVisibility(View.VISIBLE);

                islandRightText.setVisibility(View.GONE);
                islandIdleBrand.setVisibility(View.GONE);
                islandStopBtn.setVisibility(taskRunning ? View.VISIBLE : View.GONE);
            }
        }

        islandBar.setLayoutParams(barLp);
        updateDotColors();
        if (lp != null && !expanded) {
            // Keep a horizontally-dragged island fully on screen when it widens for a running task
            int estW = barLp.width > 0
                ? barLp.width
                : (active ? Theme.dp(this, 210) : currentIslandWidthEstimate());
            lp.x = clampIslandX(geom.cutoutCenterOffsetX + islandOffsetX, estW);
        }
        if (wm != null && lp != null && root.isAttachedToWindow() && !expanded) {
            try {
                wm.updateViewLayout(root, lp);
            } catch (Exception ignored) {
            }
        }
    }

    private void buildMiniSheet() {
        miniSheet = new LinearLayout(this);
        miniSheet.setOrientation(LinearLayout.VERTICAL);
        miniSheet.setBackground(Theme.rounded(this, Theme.OVERLAY_SHEET_BG, Theme.OVERLAY_STROKE, 24));
        int p = Theme.dp(this, 14);
        miniSheet.setPadding(p, p, p, p);
        miniSheet.setLayoutParams(new LinearLayout.LayoutParams(
            sheetWidthPx, LinearLayout.LayoutParams.WRAP_CONTENT
        ));

        LinearLayout top = new LinearLayout(this);
        top.setOrientation(LinearLayout.HORIZONTAL);
        top.setGravity(Gravity.CENTER_VERTICAL);

        ImageView brandMark = new ImageView(this);
        brandMark.setImageResource(Theme.brandIconRes());
        LinearLayout.LayoutParams spLp = new LinearLayout.LayoutParams(Theme.dp(this, 18), Theme.dp(this, 18));
        spLp.rightMargin = Theme.dp(this, 7);
        top.addView(brandMark, spLp);

        TextView title = new TextView(this);
        title.setText("MinHarness");
        title.setTextColor(Theme.TEXT);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        top.addView(title, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        TextView openApp = Theme.pillChip(this, "主界面", Theme.SURFACE_2, 0, Theme.TEXT_SOFT);
        openApp.setOnClickListener(v -> {
            setExpanded(false);
            Intent i = new Intent(this, MainActivity.class);
            i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
            startActivity(i);
        });
        top.addView(openApp);

        TextView collapse = Theme.pillChip(this, "收起", Theme.SURFACE_2, 0, Theme.MUTED);
        collapse.setOnClickListener(v -> setExpanded(false));
        LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        cLp.leftMargin = Theme.dp(this, 6);
        top.addView(collapse, cLp);
        miniSheet.addView(top);
        miniSheet.addView(controls.build(this, true, sid -> {
            controls.selection.prefer(sid);
            controls.draw();
            switchSession(sid);
            refreshInitialStatus();
        }));

        // Inline HITL approval card (with clear risk badge + collapsible bounded action preview)
        approvalBox = new LinearLayout(this);
        approvalBox.setOrientation(LinearLayout.VERTICAL);
        approvalBox.setBackground(Theme.rounded(this, Theme.AMBER_BG, Theme.AMBER, 16));
        approvalBox.setPadding(Theme.dp(this, 12), Theme.dp(this, 10), Theme.dp(this, 12), Theme.dp(this, 10));
        approvalBox.setVisibility(View.GONE);
        LinearLayout.LayoutParams aLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        aLp.topMargin = Theme.dp(this, 10);

        approvalRiskPill = Theme.pillChip(this, "", Theme.SURFACE_2, Theme.AMBER, Theme.AMBER);
        approvalRiskPill.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
        approvalRiskPill.setTypeface(Typeface.DEFAULT_BOLD);
        approvalRiskPill.setPadding(Theme.dp(this, 8), Theme.dp(this, 3), Theme.dp(this, 8), Theme.dp(this, 3));
        approvalRiskPill.setVisibility(View.GONE);
        LinearLayout.LayoutParams rpLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        rpLp.bottomMargin = Theme.dp(this, 5);
        approvalBox.addView(approvalRiskPill, rpLp);

        approvalText = new TextView(this);
        approvalText.setTextColor(Theme.TEXT);
        approvalText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        approvalText.setLineSpacing(0f, 1.28f);
        approvalText.setMaxLines(6);
        approvalText.setEllipsize(TextUtils.TruncateAt.END);
        approvalBox.addView(approvalText);

        final int maxDetailScrollH = Theme.dp(this, 150);
        approvalDetailScroll = new ScrollView(this) {
            @Override
            protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
                super.onMeasure(
                    widthMeasureSpec,
                    MeasureSpec.makeMeasureSpec(maxDetailScrollH, MeasureSpec.AT_MOST)
                );
            }
        };
        approvalDetailScroll.setBackground(Theme.rounded(this, Theme.CODE_BG, Theme.HAIRLINE, 8));
        approvalDetailScroll.setVisibility(View.GONE);

        approvalActionDetail = new TextView(this);
        approvalActionDetail.setTextColor(Theme.TEXT_SOFT);
        approvalActionDetail.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
        approvalActionDetail.setTypeface(Typeface.MONOSPACE);
        approvalActionDetail.setPadding(Theme.dp(this, 8), Theme.dp(this, 6), Theme.dp(this, 8), Theme.dp(this, 6));
        approvalActionDetail.setMaxLines(4);
        approvalActionDetail.setEllipsize(TextUtils.TruncateAt.END);
        approvalDetailScroll.addView(approvalActionDetail);

        LinearLayout.LayoutParams adLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        adLp.topMargin = Theme.dp(this, 6);
        approvalBox.addView(approvalDetailScroll, adLp);

        approvalDetailToggle = new TextView(this);
        approvalDetailToggle.setTextColor(Theme.BRAND);
        approvalDetailToggle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        approvalDetailToggle.setPadding(0, Theme.dp(this, 4), 0, 0);
        approvalDetailToggle.setVisibility(View.GONE);
        View.OnClickListener toggleListener = v -> {
            if (currentApprovalDetail.isEmpty()) return;
            approvalDetailExpanded = !approvalDetailExpanded;
            updateApprovalDetailView();
        };
        approvalActionDetail.setOnClickListener(toggleListener);
        approvalDetailToggle.setOnClickListener(toggleListener);
        approvalBox.addView(approvalDetailToggle);

        approvalOptionsBox = new LinearLayout(this);
        approvalOptionsBox.setOrientation(LinearLayout.VERTICAL);
        approvalOptionsBox.setVisibility(View.GONE);
        LinearLayout.LayoutParams optLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        optLp.topMargin = Theme.dp(this, 6);
        approvalBox.addView(approvalOptionsBox, optLp);

        approvalNote = new EditText(this);
        approvalNote.setHint("可选说明…");
        approvalNote.setHintTextColor(Theme.MUTED);
        approvalNote.setTextColor(Theme.TEXT);
        approvalNote.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        approvalNote.setBackground(Theme.rounded(this, Theme.CODE_BG, Theme.HAIRLINE, 10));
        approvalNote.setPadding(Theme.dp(this, 10), Theme.dp(this, 6), Theme.dp(this, 10), Theme.dp(this, 6));
        LinearLayout.LayoutParams nLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        nLp.topMargin = Theme.dp(this, 8);
        approvalBox.addView(approvalNote, nLp);

        LinearLayout abRow = new LinearLayout(this);
        abRow.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams abLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        abLp.topMargin = Theme.dp(this, 8);

        TextView okBtn = Theme.pillChip(this, "批准继续", Theme.PRIMARY_BTN, 0, Theme.PRIMARY_BTN_TEXT);
        okBtn.setTypeface(Typeface.DEFAULT_BOLD);
        okBtn.setOnClickListener(v -> sendApproval(true));
        TextView noBtn = Theme.pillChip(this, "取消", Theme.SURFACE_2, Theme.HAIRLINE, Theme.TEXT_SOFT);
        noBtn.setOnClickListener(v -> sendApproval(false));

        abRow.addView(okBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        LinearLayout.LayoutParams noLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        noLp.leftMargin = Theme.dp(this, 8);
        abRow.addView(noBtn, noLp);
        approvalBox.addView(abRow, abLp);

        approvalScopeBtn = Theme.pillChip(this, "本轮同类放行", Theme.SURFACE_2, Theme.ACCENT, Theme.ACCENT);
        approvalScopeBtn.setTypeface(Typeface.DEFAULT_BOLD);
        approvalScopeBtn.setGravity(Gravity.CENTER);
        approvalScopeBtn.setVisibility(View.GONE);
        approvalScopeBtn.setOnClickListener(v -> sendApproval(true, true, null));
        LinearLayout.LayoutParams scBtnLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        scBtnLp.topMargin = Theme.dp(this, 6);
        approvalBox.addView(approvalScopeBtn, scBtnLp);

        miniSheet.addView(approvalBox, aLp);

        // Inline Max-Steps Pause Card with Continue buttons
        maxStepsBox = new LinearLayout(this);
        maxStepsBox.setOrientation(LinearLayout.VERTICAL);
        maxStepsBox.setBackground(Theme.rounded(this, Theme.AMBER_BG, Theme.AMBER, 16));
        maxStepsBox.setPadding(Theme.dp(this, 12), Theme.dp(this, 10), Theme.dp(this, 12), Theme.dp(this, 10));
        maxStepsBox.setVisibility(View.GONE);
        LinearLayout.LayoutParams msLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        msLp.topMargin = Theme.dp(this, 10);

        TextView msTitle = new TextView(this);
        msTitle.setText("⏸ 已达到步数上限");
        msTitle.setTextColor(Theme.AMBER);
        msTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        msTitle.setTypeface(Typeface.DEFAULT_BOLD);
        maxStepsBox.addView(msTitle);

        maxStepsText = new TextView(this);
        maxStepsText.setTextColor(Theme.TEXT);
        maxStepsText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        maxStepsText.setLineSpacing(0f, 1.3f);
        LinearLayout.LayoutParams mstLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        mstLp.topMargin = Theme.dp(this, 4);
        maxStepsBox.addView(maxStepsText, mstLp);

        LinearLayout msRow = new LinearLayout(this);
        msRow.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams msrLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        msrLp.topMargin = Theme.dp(this, 8);

        TextView contBtn = Theme.pillChip(this, "▶ 继续执行", Theme.PRIMARY_BTN, 0, Theme.PRIMARY_BTN_TEXT);
        contBtn.setTypeface(Typeface.DEFAULT_BOLD);
        contBtn.setGravity(Gravity.CENTER);
        contBtn.setOnClickListener(v -> continueFromOverlay(null));

        TextView unlimBtn = Theme.pillChip(this, "∞ 无限制继续", Theme.SURFACE_2, Theme.AMBER, Theme.AMBER);
        unlimBtn.setTypeface(Typeface.DEFAULT_BOLD);
        unlimBtn.setGravity(Gravity.CENTER);
        unlimBtn.setOnClickListener(v -> continueFromOverlay(0));

        msRow.addView(contBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        LinearLayout.LayoutParams uLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        uLp.leftMargin = Theme.dp(this, 8);
        msRow.addView(unlimBtn, uLp);
        maxStepsBox.addView(msRow, msrLp);
        miniSheet.addView(maxStepsBox, msLp);

        statusFeed = new TextView(this);
        statusFeed.setText("随时在这里给 AI 下指令");
        statusFeed.setTextColor(Theme.MUTED);
        statusFeed.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        statusFeed.setLineSpacing(0f, 1.3f);
        statusFeed.setMaxLines(6);
        statusFeed.setEllipsize(TextUtils.TruncateAt.END);
        LinearLayout.LayoutParams sfLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        sfLp.topMargin = Theme.dp(this, 10);
        miniSheet.addView(statusFeed, sfLp);

        HorizontalScrollView quickChipScroll = new HorizontalScrollView(this);
        quickChipScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout quickChipRow = new LinearLayout(this);
        quickChipRow.setOrientation(LinearLayout.HORIZONTAL);
        quickChipRow.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams qcrLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        qcrLp.topMargin = Theme.dp(this, 8);

        askScreenChip = Theme.pillChip(this, "🖥️ 问当前屏", Theme.SURFACE_2, 0, Theme.TEXT_SOFT);
        askScreenChip.setOnClickListener(v -> askAboutCurrentScreen());
        quickChipRow.addView(askScreenChip);

        voiceMicChip = Theme.pillChip(this, "🎤 按住说话", Theme.SURFACE_2, 0, Theme.TEXT_SOFT);
        voiceMicChip.setOnTouchListener((v, ev) -> {
            switch (ev.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    startVoiceHold();
                    return true;
                case MotionEvent.ACTION_UP:
                case MotionEvent.ACTION_CANCEL:
                    stopVoiceHold();
                    return true;
            }
            return false;
        });
        LinearLayout.LayoutParams vmLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        vmLp.leftMargin = Theme.dp(this, 8);
        quickChipRow.addView(voiceMicChip, vmLp);

        vdisplayPreviewChip = Theme.pillChip(this, "虚拟屏小窗", Theme.SURFACE_2, 0, Theme.TEXT_SOFT);
        vdisplayPreviewChip.setOnClickListener(v -> {
            if (vdisplayPreview != null) {
                vdisplayPreview.toggle();
            }
        });
        LinearLayout.LayoutParams vdChipLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        vdChipLp.leftMargin = Theme.dp(this, 8);
        quickChipRow.addView(vdisplayPreviewChip, vdChipLp);
        syncMiniSheetVDisplayChip();

        quickChipScroll.addView(quickChipRow);
        miniSheet.addView(quickChipScroll, qcrLp);

        LinearLayout inputPill = new LinearLayout(this);
        inputPill.setOrientation(LinearLayout.HORIZONTAL);
        inputPill.setGravity(Gravity.CENTER_VERTICAL);
        inputPill.setBackground(Theme.rounded(this, Theme.SURFACE_2, Theme.HAIRLINE, 22));
        inputPill.setPadding(Theme.dp(this, 14), Theme.dp(this, 5), Theme.dp(this, 6), Theme.dp(this, 5));
        LinearLayout.LayoutParams ipLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        ipLp.topMargin = Theme.dp(this, 10);

        taskInput = new EditText(this);
        taskInput.setHint("让 AI 替你操作当前 App…");
        taskInput.setHintTextColor(Theme.MUTED);
        taskInput.setTextColor(Theme.TEXT);
        taskInput.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        taskInput.setBackground(null);
        taskInput.setMaxLines(3);
        taskInput.setPadding(0, Theme.dp(this, 4), Theme.dp(this, 8), Theme.dp(this, 4));
        taskInput.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int a, int b, int c) {}
            @Override public void onTextChanged(CharSequence s, int a, int b, int c) { updateSheetActionButton(); }
            @Override public void afterTextChanged(Editable s) {}
        });
        inputPill.addView(taskInput, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        sheetActionCircle = new FrameLayout(this);
        sheetActionCircle.setBackground(Theme.circle(Theme.PRIMARY_BTN));
        sheetActionIcon = new ImageView(this);
        sheetActionIcon.setImageResource(R.drawable.ic_send);
        sheetActionIcon.setColorFilter(Theme.PRIMARY_BTN_TEXT);
        int ip = Theme.dp(this, 6);
        sheetActionIcon.setPadding(ip, ip, ip, ip);
        sheetActionCircle.addView(sheetActionIcon, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT
        ));
        sheetActionCircle.setOnClickListener(v -> {
            if (taskRunning) {
                String txt = taskInput.getText().toString().trim();
                if (!txt.isEmpty()) {
                    if (controls.steer(txt)) taskInput.setText("");
                } else {
                    controls.stop();
                }
            } else {
                launchQuickTask();
            }
        });
        inputPill.addView(sheetActionCircle, new LinearLayout.LayoutParams(Theme.dp(this, 32), Theme.dp(this, 32)));
        miniSheet.addView(inputPill, ipLp);
    }

    private void applyExpandedLayoutParams() {
        if (lp == null || miniSheet == null) return;
        boolean isIsland = STYLE_ISLAND.equals(overlayStyle);
        if (geom == null) {
            geom = CutoutGeometry.compute(this, wm);
        }
        sheetWidthPx = Math.min(Theme.dp(this, 324), Math.max(Theme.dp(this, 240), geom.screenW - Theme.dp(this, 28)));
        LinearLayout.LayoutParams mlp = (LinearLayout.LayoutParams) miniSheet.getLayoutParams();
        if (mlp != null && mlp.width != sheetWidthPx) {
            mlp.width = sheetWidthPx;
            miniSheet.setLayoutParams(mlp);
        }
        lp.width = sheetWidthPx;
        if (isIsland) {
            lp.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
            lp.x = 0;
            int topSafe = Math.max(geom.statusBarH, geom.hasTopCutout ? geom.cutoutRect.bottom : 0);
            lp.y = topSafe + Theme.dp(this, 8);
        } else {
            lp.gravity = Gravity.TOP | Gravity.START;
            lp.x = Math.max(Theme.dp(this, 12), (geom.screenW - sheetWidthPx) / 2);
            int topSafe = Theme.dp(this, 56);
            int maxTop = Math.max(topSafe, geom.screenH / 3);
            lp.y = Math.max(topSafe, Math.min(maxTop, savedCapsuleY));
        }
        lp.flags &= ~WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE;
        lp.flags |= WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
            | WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH;
    }

    private void setExpanded(boolean exp) {
        if (root == null || lp == null || wm == null) return;
        if (exp) restoreFromGhost();
        boolean isIsland = STYLE_ISLAND.equals(overlayStyle);
        geom = CutoutGeometry.compute(this, wm);
        if (!isIsland && exp && !expanded) {
            savedCapsuleX = lp.x;
            savedCapsuleY = lp.y;
        }
        expanded = exp;
        if (capsule != null) {
            capsule.setVisibility(exp ? View.GONE : View.VISIBLE);
        }
        if (islandBar != null) {
            islandBar.setVisibility(exp ? View.GONE : View.VISIBLE);
        }
        miniSheet.setVisibility(exp ? View.VISIBLE : View.GONE);
        if (exp) {
            applyExpandedLayoutParams();
            if (isIsland) {
                miniSheet.animate().cancel();
                miniSheet.setPivotX(sheetWidthPx / 2f);
                miniSheet.setPivotY(0f);
                miniSheet.setScaleY(0.90f);
                miniSheet.setAlpha(0f);
                miniSheet.animate()
                    .scaleY(1f)
                    .alpha(1f)
                    .setDuration(170)
                    .setInterpolator(new DecelerateInterpolator())
                    .start();
            }
        } else {
            miniSheet.animate().cancel();
            miniSheet.setScaleY(1f);
            miniSheet.setAlpha(1f);
            applyCollapsedWindowLayout();
            if (isIsland) {
                applyIslandPresentation(false);
            }
        }
        try {
            wm.updateViewLayout(root, lp);
        } catch (Exception ignored) {
        }
    }

    private void launchQuickTask() {
        if (taskInput == null) return;
        String text = taskInput.getText().toString().trim();
        if (text.isEmpty()) return;
        taskInput.setText("");
        setExpanded(false);
        HarnessEventHub.ensureHealthy();
        io.execute(() -> {
            try {
                JSONObject res = HarnessApi.startTask(text, null, null);
                if (!res.optBoolean("ok", false)) {
                    String err = res.optString("error", "启动失败");
                    mainHandler.post(() -> Toast.makeText(this, err, Toast.LENGTH_LONG).show());
                } else {
                    String sid = res.optString("session_id", "");
                    if (!sid.isEmpty() && !"null".equals(sid)) {
                        mainHandler.post(() -> bindLaunch(sid));
                    }
                }
            } catch (Exception e) {
                mainHandler.post(() -> Toast.makeText(this, "引擎未连接", Toast.LENGTH_SHORT).show());
            }
        });
    }

    private void askAboutCurrentScreen() {
        if (taskRunning) {
            Toast.makeText(this, "当前有任务在运行，可直接输入框插话或先停止", Toast.LENGTH_SHORT).show();
            return;
        }
        String custom = taskInput != null && taskInput.getText() != null
            ? taskInput.getText().toString().trim()
            : "";
        final String prompt = !custom.isEmpty()
            ? custom
            : "请查看我当前的手机屏幕截图和界面元素，帮我理解当前页面内容并回答我的疑问（若暂无操作要求请直接回答）。";
        if (taskInput != null) taskInput.setText("");
        setExpanded(false);
        if (root != null) {
            root.setVisibility(View.INVISIBLE);
        }
        HarnessEventHub.ensureHealthy();
        mainHandler.removeCallbacks(restoreAskOverlayTask);
        mainHandler.postDelayed(restoreAskOverlayTask, 1400);
        mainHandler.postDelayed(() -> io.execute(() -> {
            try {
                JSONObject res = HarnessApi.startTask(
                    prompt, null, null, null, null, null, null, null, null, false, "assistant", "always", null
                );
                if (!res.optBoolean("ok", false)) {
                    String err = res.optString("error", "启动失败");
                    mainHandler.post(() -> {
                        mainHandler.removeCallbacks(restoreAskOverlayTask);
                        restoreAskOverlayTask.run();
                        Toast.makeText(this, err, Toast.LENGTH_LONG).show();
                    });
                } else {
                    String sid = res.optString("session_id", "");
                    if (!sid.isEmpty() && !"null".equals(sid)) {
                        mainHandler.post(() -> bindLaunch(sid));
                    }
                }
            } catch (Exception e) {
                mainHandler.post(() -> {
                    mainHandler.removeCallbacks(restoreAskOverlayTask);
                    restoreAskOverlayTask.run();
                    Toast.makeText(this, "引擎未连接", Toast.LENGTH_SHORT).show();
                });
            }
        }), 220);
    }

    private void startVoiceHold() {
        mainHandler.post(() -> {
            if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                Toast.makeText(this, "请先授予麦克风权限", Toast.LENGTH_SHORT).show();
                Intent i = new Intent(this, MainActivity.class);
                i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
                i.putExtra(MainActivity.EXTRA_REQUEST_AUDIO_PERM, true);
                startActivity(i);
                return;
            }
            if (!SpeechRecognizer.isRecognitionAvailable(this)) {
                Toast.makeText(this, "当前系统未安装本地语音识别服务", Toast.LENGTH_SHORT).show();
                return;
            }
            try {
                if (speechRecognizer == null) {
                    speechRecognizer = SpeechRecognizer.createSpeechRecognizer(this);
                    speechRecognizer.setRecognitionListener(new RecognitionListener() {
                        @Override public void onReadyForSpeech(Bundle params) {}
                        @Override public void onBeginningOfSpeech() {}
                        @Override public void onRmsChanged(float rmsdB) {}
                        @Override public void onBufferReceived(byte[] buffer) {}
                        @Override public void onEndOfSpeech() {}
                        @Override
                        public void onError(int error) {
                            voiceListening = false;
                            refreshVoiceChipUi();
                        }
                        @Override
                        public void onResults(Bundle results) {
                            voiceListening = false;
                            refreshVoiceChipUi();
                            applyVoiceMatches(results);
                        }
                        @Override
                        public void onPartialResults(Bundle partialResults) {
                            applyVoiceMatches(partialResults);
                        }
                        @Override public void onEvent(int eventType, Bundle params) {}
                    });
                }
                Intent recog = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH);
                recog.putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM);
                recog.putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true);
                recog.putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1);
                voiceListening = true;
                refreshVoiceChipUi();
                speechRecognizer.startListening(recog);
            } catch (Exception e) {
                voiceListening = false;
                refreshVoiceChipUi();
                Toast.makeText(this, "语音识别启动失败: " + e.getMessage(), Toast.LENGTH_SHORT).show();
            }
        });
    }

    private void stopVoiceHold() {
        mainHandler.post(() -> {
            voiceListening = false;
            refreshVoiceChipUi();
            if (speechRecognizer != null) {
                try {
                    speechRecognizer.stopListening();
                } catch (Exception ignored) {
                }
            }
        });
    }

    private void applyVoiceMatches(Bundle b) {
        if (b == null || taskInput == null) return;
        ArrayList<String> list = b.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
        if (list != null && !list.isEmpty()) {
            String best = list.get(0);
            if (best != null && !best.trim().isEmpty()) {
                taskInput.setText(best.trim());
                if (taskInput.getText() != null) {
                    taskInput.setSelection(taskInput.getText().length());
                }
                updateSheetActionButton();
            }
        }
    }

    private void refreshVoiceChipUi() {
        if (voiceMicChip == null) return;
        voiceMicChip.setText(voiceListening ? "🎙️ 松开识别…" : "🎤 按住说话");
        voiceMicChip.setTextColor(voiceListening ? Theme.BRAND : Theme.TEXT_SOFT);
        voiceMicChip.setBackground(Theme.rounded(
            this,
            voiceListening ? Theme.GREEN_BG : Theme.SURFACE_2,
            voiceListening ? Theme.BRAND : 0,
            99
        ));
    }

    private void destroyVoiceRecognizerOnMain() {
        Runnable r = () -> {
            if (speechRecognizer != null) {
                try {
                    speechRecognizer.cancel();
                    speechRecognizer.destroy();
                } catch (Exception ignored) {
                }
                speechRecognizer = null;
            }
        };
        if (Looper.myLooper() == Looper.getMainLooper()) {
            r.run();
        } else {
            mainHandler.post(r);
        }
    }

    private void bindLaunch(String sid) {
        controls.selection.launched(sid);
        controls.draw();
        switchSession(sid);
        refreshInitialStatus();
    }

    private void switchSession(String sid) {
        lastSessionId = sid;
        currentApprovalId = currentApprovalScopeKey = null;
        if (approvalBox != null) approvalBox.setVisibility(View.GONE);
        recentSteps.clear();
        if (statusFeed != null) statusFeed.setText("");
        currentStep = todoCompleted = todoTotal = 0;
        todoActiveTitle = "";
        if (sid != null) {
            setStatusLabels(true, "执行中…", "执行中", "", "运行中",
                "MinHarness · 执行中", controls.selection.tasks.get(sid), true);
        }
    }

    private void sendApproval(boolean approved) {
        sendApproval(approved, false, null);
    }

    private void sendApproval(boolean approved, boolean allowSessionScope, String overrideNote) {
        String id = currentApprovalId;
        if (id == null) return;
        String inputNote = approvalNote != null ? approvalNote.getText().toString().trim() : "";
        final String effectiveNote = overrideNote != null ? overrideNote.trim() : inputNote;
        final boolean scopeAllow = approved && allowSessionScope && currentApprovalScopeKey != null;
        currentApprovalId = null;
        currentApprovalScopeKey = null;
        if (approvalBox != null) {
            approvalBox.setVisibility(View.GONE);
        }
        setExpanded(false);
        if (taskRunning) {
            setStatusLabels(
                true,
                "执行中…",
                currentStep > 0 ? ("第 " + currentStep + " 步") : "执行中",
                approved ? (scopeAllow ? "同类免确认" : "已批准") : "已取消",
                currentStep > 0 ? ("第" + currentStep + "步") : "执行中",
                "MinHarness · 执行中",
                approved ? (scopeAllow ? "已放行本轮同类操作，继续执行" : "已批准继续执行") : "已取消操作",
                true
            );
        } else {
            refreshNotification(false);
        }
        io.execute(() -> {
            try {
                HarnessApi.resolveApproval(id, approved, effectiveNote, scopeAllow);
            } catch (Exception ignored) {
            }
        });
    }

    private void continueFromOverlay(Integer overrideMaxSteps) {
        String sid = (pausedSessionId != null && !pausedSessionId.isEmpty() && !"null".equals(pausedSessionId))
            ? pausedSessionId
            : lastSessionId;
        pausedSessionId = null;
        if (maxStepsBox != null) {
            maxStepsBox.setVisibility(View.GONE);
        }
        setExpanded(false);
        HarnessEventHub.ensureHealthy();
        String prompt = (overrideMaxSteps != null && overrideMaxSteps == 0)
            ? "继续执行（不限步数），请接着当前进度完成未完成的任务"
            : "继续执行，请接着当前进度完成未完成的任务";
        io.execute(() -> {
            try {
                JSONObject res = HarnessApi.startTask(
                    prompt, null, null, null, null, sid, null, null, overrideMaxSteps
                );
                if (!res.optBoolean("ok", false)) {
                    String err = res.optString("error", "继续执行失败");
                    mainHandler.post(() -> Toast.makeText(this, err, Toast.LENGTH_LONG).show());
                } else {
                    mainHandler.post(() -> bindLaunch(res.optString("session_id")));
                }
            } catch (Exception e) {
                mainHandler.post(() -> Toast.makeText(this, "引擎未连接", Toast.LENGTH_SHORT).show());
            }
        });
    }

    private void refreshInitialStatus() {
        long ticket = controls.selection.ticket();
        io.execute(() -> {
            try {
                JSONObject cfgResp = HarnessApi.getConfig();
                JSONObject cfg = cfgResp.optJSONObject("config");
                if (cfg != null) {
                    int ms = cfg.has("max_steps") ? cfg.optInt("max_steps", 40) : 40;
                    maxSteps = Math.max(0, ms);
                }
            } catch (Exception ignored) {
            }
            try {
                JSONObject s = HarnessApi.getStatus();
                mainHandler.post(() -> {
                    if (!controls.restore(ticket, s)) return;
                    engineOnline = true;
                    String id = controls.selection.target();
                    if (!java.util.Objects.equals(lastSessionId, id)) switchSession(id);
                    boolean running = id != null;
                    if (!running && !controls.selection.tasks.isEmpty()) {
                        setStatusLabels(true, "选择任务", "选择任务", "", "待选择",
                            "MinHarness · 选择任务", "请展开悬浮窗或在主界面选择任务", false);
                        return;
                    }
                    if (running) {
                        pausedSessionId = null;
                        if (maxStepsBox != null) {
                            maxStepsBox.setVisibility(View.GONE);
                        }
                        if (!taskRunning) {
                            setStatusLabels(
                                true,
                                "执行中…",
                                currentStep > 0 ? ("第 " + currentStep + " 步") : "执行中",
                                "运行中",
                                currentStep > 0 ? ("第" + currentStep + "步") : "执行中",
                                "MinHarness · 执行中",
                                "正在后台运行任务…",
                                true
                            );
                        }
                    } else {
                        boolean keepCompleted = ("已完成".equals(currentFullLabel) && islandCompletedFlash)
                            || pausedSessionId != null;
                        if (!keepCompleted) {
                            setStatusLabels(
                                false,
                                "MinHarness",
                                "就绪",
                                "",
                                "AI",
                                "MinHarness 悬浮助手",
                                "点击返回对话 · 连按 3 次音量下键物理急停",
                                false
                            );
                        } else {
                            updateDotColors();
                        }
                    }
                    JSONObject p = controls.approval(s);
                    if (p != null) {
                        showApprovalOverlay(
                            p.optString("request_id"),
                            p.optInt("step"),
                            p.optString("reason"),
                            p.optString("risk", ""),
                            p.optJSONObject("action"),
                            p.optJSONArray("options"),
                            p.optString("scope_key", "")
                        );
                    }
                });
            } catch (Exception ignored) {
            }
        });
    }

    private void handleEvent(JSONObject ev) {
        String type = ev.optString("type");
        String evSid = ev.optString("session_id", "");
        if (!controls.accepts(ev)) return;
        if ("session_started".equals(type)) {
            recentSteps.clear();
            currentStep = 0;
            todoCompleted = 0;
            todoTotal = 0;
            todoActiveTitle = "";
            currentApprovalScopeKey = null;
            islandCompletedFlash = false;
            pausedSessionId = null;
            if (maxStepsBox != null) {
                maxStepsBox.setVisibility(View.GONE);
            }
            String task = ev.optString("task", "");
            appendStep("开始：" + task);
            setStatusLabels(
                true,
                "正在思考…",
                "思考中",
                truncateLabel(task, "准备中"),
                "思考中",
                "MinHarness · 任务开始",
                task.isEmpty() ? "正在思考并感知屏幕…" : task,
                true
            );
        } else if ("turn_started".equals(type)) {
            todoCompleted = 0;
            todoTotal = 0;
            todoActiveTitle = "";
            currentApprovalScopeKey = null;
            islandCompletedFlash = false;
            pausedSessionId = null;
            if (maxStepsBox != null) {
                maxStepsBox.setVisibility(View.GONE);
            }
            String task = ev.optString("task", "");
            appendStep("追问：" + task);
            setStatusLabels(
                true,
                "正在思考…",
                "思考中",
                truncateLabel(task, "追问中"),
                "思考中",
                "MinHarness · 继续对话",
                task.isEmpty() ? "正在处理新指令…" : task,
                true
            );
        } else if ("step_observed".equals(type)) {
            mainHandler.removeCallbacks(restoreAskOverlayTask);
            if (root != null && root.getVisibility() != View.VISIBLE) {
                root.setVisibility(View.VISIBLE);
            }
            int step = ev.optInt("step");
            currentStep = step;
            String app = MainActivity.shortAppLabel(ev.optString("foreground_package"));
            setStatusLabels(
                true,
                "第 " + step + " 步 · " + app,
                "第 " + step + " 步",
                app,
                "第" + step + "步",
                "MinHarness · 第 " + step + " 步",
                "正在观察「" + app + "」界面",
                true
            );
            if (vdisplayPreview != null) {
                vdisplayPreview.nudgeRefresh();
            }
        } else if ("model_delta".equals(type)) {
            if (taskRunning && currentApprovalId == null) {
                currentFullLabel = "正在推理…";
                currentLeftTag = currentStep > 0 ? ("第 " + currentStep + " 步") : "思考中";
                currentRightDetail = "推理中…";
                if (capsuleText != null) {
                    capsuleText.setText("正在推理…");
                }
                if (islandLeftText != null && islandLeftText.getVisibility() == View.VISIBLE) {
                    islandLeftText.setText(geom != null && geom.isCenteredCutout ? currentLeftTag : currentFullLabel);
                }
                if (islandRightText != null && islandRightText.getVisibility() == View.VISIBLE) {
                    islandRightText.setText(currentRightDetail);
                }
            }
        } else if ("action_starting".equals(type)) {
            ghostForAutomatedTouch();
        } else if ("action_executed".equals(type)) {
            restoreFromGhost();
            JSONObject actObj = ev.optJSONObject("action");
            if (actObj != null && "virtual_display".equals(actObj.optString("action", ""))) {
                String vdOp = actObj.optString("operation", "").trim().toLowerCase();
                if ("destroy".equals(vdOp) && vdisplayPreview != null) {
                    vdisplayPreview.notifyVirtualDisplayDestroyed();
                } else if (("create".equals(vdOp) || "use_virtual".equals(vdOp))
                    && ev.optBoolean("ok", true)
                    && vdisplayPreview != null
                    && isVirtualDisplayAutoPreview(this)
                    && Settings.canDrawOverlays(this)
                    && !vdisplayPreview.isVisible()) {
                    vdisplayPreview.show();
                }
            }
            if (vdisplayPreview != null) {
                vdisplayPreview.nudgeRefresh();
            }
        } else if ("model_responded".equals(type)) {
            int step = ev.optInt("step");
            currentStep = Math.max(currentStep, step);
            JSONArray calls = ev.optJSONArray("tool_calls");
            if (calls != null && calls.length() > 0) {
                String lastHuman = null;
                for (int i = 0; i < calls.length(); i++) {
                    JSONObject c = calls.optJSONObject(i);
                    JSONObject fn = c != null ? c.optJSONObject("function") : null;
                    if (fn != null) {
                        String human = MainActivity.formatActionHuman(fn.optString("name"), fn.optString("arguments"));
                        appendStep("#" + step + " " + human);
                        lastHuman = human;
                    }
                }
                if (lastHuman != null) {
                    String leftTag = currentStep > 0 ? ("第 " + currentStep + " 步") : "执行中";
                    String chip = currentStep > 0 ? ("第" + currentStep + "步") : "执行中";
                    setStatusLabels(
                        true,
                        lastHuman,
                        leftTag,
                        lastHuman,
                        chip,
                        "MinHarness · 第 " + Math.max(1, currentStep) + " 步",
                        lastHuman,
                        true
                    );
                }
            }
            if (vdisplayPreview != null) {
                vdisplayPreview.nudgeRefresh();
            }
        } else if ("todo_updated".equals(type)) {
            todoCompleted = Math.max(0, ev.optInt("completed", 0));
            todoTotal = Math.max(0, ev.optInt("total", 0));
            todoActiveTitle = ev.optString("active_title", "");
            if ("null".equals(todoActiveTitle)) todoActiveTitle = "";
            appendStep("清单 " + todoCompleted + "/" + todoTotal + (todoActiveTitle.isEmpty() ? "" : (" · " + todoActiveTitle)));
            if (taskRunning && currentApprovalId == null) {
                String chip = todoTotal > 0 ? (todoCompleted + "/" + todoTotal) : "推进中";
                String label = todoTotal > 0 ? ("清单 " + chip) : "执行清单";
                String right = todoActiveTitle.isEmpty() ? label : truncateLabel(todoActiveTitle, chip);
                String detail = todoActiveTitle.isEmpty() ? ("任务清单进度 " + chip) : todoActiveTitle;
                setStatusLabels(
                    true,
                    label,
                    chip,
                    right,
                    chip,
                    "MinHarness · " + label,
                    detail,
                    true
                );
            }
        } else if ("output_spilled".equals(type)) {
            appendStep("长输出溢写 · " + ev.optString("tool_name") + " (" + ev.optInt("total_lines") + "行)");
        } else if ("memory_updated".equals(type)) {
            appendStep("记忆小本本[" + ev.optString("action") + "] " + ev.optString("key"));
        } else if ("job_updated".equals(type)) {
            appendStep("后台任务[" + ev.optString("status") + "] " + ev.optString("label"));
        } else if ("subagent_event".equals(type)) {
            appendStep("子Agent[" + ev.optString("status") + "] " + ev.optString("summary"));
            if (ev.optBoolean("virtual_display", false)) {
                String subStatus = ev.optString("status", "").trim().toLowerCase();
                if (("started".equals(subStatus) || "running".equals(subStatus))
                    && vdisplayPreview != null
                    && isVirtualDisplayAutoPreview(this)
                    && Settings.canDrawOverlays(this)
                    && !vdisplayPreview.isVisible()) {
                    vdisplayPreview.show();
                }
                if (vdisplayPreview != null) {
                    vdisplayPreview.nudgeRefresh();
                }
            }
        } else if ("user_steered".equals(type) || "steer_undelivered".equals(type)) {
            appendStep(controls.terminal(ev, false));
        } else if ("session_forked".equals(type)) {
            appendStep("检查点分叉 #" + ev.optInt("forked_from_step"));
        } else if ("approval_requested".equals(type)) {
            showApprovalOverlay(
                ev.optString("request_id"),
                ev.optInt("step"),
                ev.optString("reason"),
                ev.optString("risk", ""),
                ev.optJSONObject("action"),
                ev.optJSONArray("options"),
                ev.optString("scope_key", "")
            );
        } else if ("approval_resolved".equals(type)) {
            currentApprovalId = null;
            if (approvalBox != null) {
                approvalBox.setVisibility(View.GONE);
            }
            if (taskRunning) {
                setStatusLabels(
                    true,
                    "执行中…",
                    currentStep > 0 ? ("第 " + currentStep + " 步") : "执行中",
                    "继续执行",
                    currentStep > 0 ? ("第" + currentStep + "步") : "执行中",
                    "MinHarness · 执行中",
                    "人工确认完成，继续执行…",
                    true
                );
            } else {
                refreshNotification(false);
            }
        } else if ("session_finished".equals(type)) {
            restoreFromGhost();
            currentApprovalId = null;
            currentApprovalScopeKey = null;
            todoCompleted = 0;
            todoTotal = 0;
            todoActiveTitle = "";
            if (approvalBox != null) {
                approvalBox.setVisibility(View.GONE);
            }
            String status = ev.optString("status");
            String summary = ev.optString("summary", "");
            int totalSteps = ev.optInt("total_steps", currentStep);
            mainHandler.removeCallbacks(islandIdleCollapseTask);
            if ("max_steps_reached".equals(status)) {
                pausedSessionId = (!evSid.isEmpty() && !"null".equals(evSid)) ? evSid : lastSessionId;
                pausedNoticeText = MainActivity.formatMaxStepsNotice(summary, totalSteps);
                appendStep("暂停：已达步数上限（" + totalSteps + " 步）");
                if (maxStepsBox != null && maxStepsText != null) {
                    maxStepsText.setText(pausedNoticeText);
                    maxStepsBox.setVisibility(View.VISIBLE);
                }
                islandCompletedFlash = false;
                setStatusLabels(
                    false,
                    "已达步数上限",
                    "已暂停",
                    "点此继续",
                    "已暂停",
                    "MinHarness · 已达步数上限",
                    pausedNoticeText,
                    true
                );
                if (!MainActivity.isInForeground && root != null) {
                    setExpanded(true);
                }
            } else {
                pausedSessionId = null;
                if (maxStepsBox != null) {
                    maxStepsBox.setVisibility(View.GONE);
                }
                boolean ok = "completed".equals(status);
                String humanFinish = ok
                    ? summary
                    : MainActivity.formatStatusErrorNotice(status, summary);
                appendStep((ok ? "完成：" : "结束：") + humanFinish);
                if (ok) {
                    islandCompletedFlash = true;
                    setStatusLabels(
                        false,
                        "已完成",
                        "已完成",
                        "点击查看",
                        "已完成",
                        "MinHarness · 已完成",
                        summary.isEmpty() ? "任务已完成 · 点击返回对话" : summary,
                        true
                    );
                    mainHandler.postDelayed(islandIdleCollapseTask, 4500);
                } else {
                    islandCompletedFlash = false;
                    setStatusLabels(
                        false,
                        "MinHarness",
                        "就绪",
                        "",
                        "AI",
                        "MinHarness 悬浮助手",
                        humanFinish.isEmpty() ? "任务已结束 · 点击返回对话" : humanFinish,
                        true
                    );
                }
            }
        }
    }

    private void applyApprovalRiskStyle(String risk) {
        if (approvalBox == null || approvalRiskPill == null) return;
        String r = risk == null ? "" : risk.toLowerCase();
        if ("low".equals(r)) {
            approvalBox.setBackground(Theme.rounded(this, Theme.GREEN_BG, Theme.GREEN, 16));
            approvalRiskPill.setText("低危 · 只读探测");
            approvalRiskPill.setTextColor(Theme.GREEN);
            approvalRiskPill.setBackground(Theme.rounded(this, Theme.SURFACE, Theme.GREEN, 99));
            approvalRiskPill.setVisibility(View.VISIBLE);
        } else if ("critical".equals(r)) {
            approvalBox.setBackground(Theme.rounded(this, Theme.RED_BG, Theme.RED, 16));
            approvalRiskPill.setText("极高危 · 需仔细核对");
            approvalRiskPill.setTextColor(Theme.RED);
            approvalRiskPill.setBackground(Theme.rounded(this, Theme.SURFACE, Theme.RED, 99));
            approvalRiskPill.setVisibility(View.VISIBLE);
        } else if ("high".equals(r)) {
            approvalBox.setBackground(Theme.rounded(this, Theme.AMBER_BG, Theme.AMBER, 16));
            approvalRiskPill.setText("高危 · 需确认");
            approvalRiskPill.setTextColor(Theme.AMBER);
            approvalRiskPill.setBackground(Theme.rounded(this, Theme.SURFACE, Theme.AMBER, 99));
            approvalRiskPill.setVisibility(View.VISIBLE);
        } else if ("medium".equals(r)) {
            approvalBox.setBackground(Theme.rounded(this, Theme.AMBER_BG, Theme.AMBER, 16));
            approvalRiskPill.setText("中危 · 需确认");
            approvalRiskPill.setTextColor(Theme.AMBER);
            approvalRiskPill.setBackground(Theme.rounded(this, Theme.SURFACE, Theme.AMBER, 99));
            approvalRiskPill.setVisibility(View.VISIBLE);
        } else {
            approvalBox.setBackground(Theme.rounded(this, Theme.AMBER_BG, Theme.AMBER, 16));
            approvalRiskPill.setVisibility(View.GONE);
        }
    }

    private void updateApprovalDetailView() {
        if (approvalDetailScroll == null || approvalDetailToggle == null || approvalActionDetail == null) return;
        if (currentApprovalDetail == null || currentApprovalDetail.isEmpty()) {
            approvalDetailScroll.setVisibility(View.GONE);
            approvalDetailToggle.setVisibility(View.GONE);
            return;
        }
        approvalActionDetail.setText(currentApprovalDetail);
        boolean isLong = currentApprovalDetail.length() > 110 || currentApprovalDetail.indexOf('\n') >= 0;
        if (approvalDetailExpanded) {
            approvalActionDetail.setMaxLines(Integer.MAX_VALUE);
            approvalActionDetail.setEllipsize(null);
            approvalDetailToggle.setText("收起命令 ▲");
        } else {
            approvalActionDetail.setMaxLines(4);
            approvalActionDetail.setEllipsize(TextUtils.TruncateAt.END);
            approvalDetailToggle.setText("展开完整命令（共 " + currentApprovalDetail.length() + " 字）▼");
        }
        approvalDetailScroll.setVisibility(View.VISIBLE);
        approvalDetailToggle.setVisibility(isLong ? View.VISIBLE : View.GONE);
    }

    private void showApprovalOverlay(String reqId, int step, String reason, String risk, JSONObject actionObj) {
        showApprovalOverlay(reqId, step, reason, risk, actionObj, null, null);
    }

    private void showApprovalOverlay(
        String reqId,
        int step,
        String reason,
        String risk,
        JSONObject actionObj,
        JSONArray options,
        String scopeKey
    ) {
        restoreFromGhost();
        mainHandler.removeCallbacks(islandIdleCollapseTask);
        islandCompletedFlash = false;
        currentApprovalId = reqId;
        currentApprovalRisk = risk == null ? "" : risk;
        currentApprovalScopeKey = (scopeKey != null && !scopeKey.trim().isEmpty() && !"null".equals(scopeKey.trim()))
            ? scopeKey.trim()
            : null;
        currentStep = Math.max(currentStep, step);

        if (approvalBox != null) {
            applyApprovalRiskStyle(currentApprovalRisk);
            approvalText.setText("第 " + step + " 步：" + reason);
            currentApprovalDetail = MainActivity.formatApprovalActionPreview(actionObj);
            approvalDetailExpanded = false;
            updateApprovalDetailView();
            if (approvalOptionsBox != null) {
                approvalOptionsBox.removeAllViews();
                int optCount = options != null ? options.length() : 0;
                int added = 0;
                for (int i = 0; i < optCount; i++) {
                    String opt = options.optString(i, "").trim();
                    if (opt.isEmpty()) continue;
                    TextView chip = Theme.pillChip(this, opt, Theme.SURFACE_2, Theme.ACCENT, Theme.TEXT);
                    chip.setSingleLine(false);
                    chip.setPadding(Theme.dp(this, 10), Theme.dp(this, 6), Theme.dp(this, 10), Theme.dp(this, 6));
                    LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(
                        LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
                    );
                    if (added > 0) cLp.topMargin = Theme.dp(this, 5);
                    final String picked = opt;
                    chip.setOnClickListener(v -> sendApproval(true, false, picked));
                    approvalOptionsBox.addView(chip, cLp);
                    added++;
                }
                approvalOptionsBox.setVisibility(added > 0 ? View.VISIBLE : View.GONE);
            }
            if (approvalScopeBtn != null) {
                approvalScopeBtn.setVisibility(currentApprovalScopeKey != null ? View.VISIBLE : View.GONE);
            }
            approvalNote.setText("");
            approvalBox.setVisibility(View.VISIBLE);
        }

        String r = currentApprovalRisk.toLowerCase();
        String full = "low".equals(r) ? "只读确认" : "需要确认";
        String right = "low".equals(r) ? "只读确认" : ("critical".equals(r) ? "高危确认" : "点击查看");
        currentFullLabel = full;
        currentLeftTag = "需确认";
        currentRightDetail = right;
        currentShortChip = "需确认";
        currentNotifTitle = "MinHarness · " + full + " (第 " + step + " 步)";
        currentNotifDetail = (reason != null && !reason.trim().isEmpty())
            ? reason.trim()
            : "请在悬浮窗或主界面确认操作";

        if (capsuleText != null) {
            capsuleText.setText(full);
        }
        if (STYLE_ISLAND.equals(overlayStyle) && islandBar != null) {
            applyIslandPresentation(true);
        } else {
            updateDotColors();
        }
        refreshNotification(false);

        // Avoid popping a duplicate expanded sheet on top of MainActivity when user is already viewing it
        if (!MainActivity.isInForeground && root != null) {
            setExpanded(true);
        }
    }

    private void setStatusLabels(
        boolean running,
        String fullLabel,
        String leftTag,
        String rightDetail,
        String shortChip,
        String notifTitle,
        String notifDetail,
        boolean animateIsland
    ) {
        if (running) {
            mainHandler.removeCallbacks(islandIdleCollapseTask);
            islandCompletedFlash = false;
        }
        taskRunning = running;
        currentFullLabel = fullLabel;
        currentLeftTag = leftTag;
        currentRightDetail = rightDetail;
        currentShortChip = shortChip;
        currentNotifTitle = notifTitle;
        currentNotifDetail = notifDetail;
        applyUiToViews(animateIsland);
        refreshNotification(false);
        if (vdisplayPreview != null) {
            vdisplayPreview.updateAgentStatus(running, running ? fullLabel : "等待任务");
        }
    }

    private void syncMiniSheetVDisplayChip() {
        if (vdisplayPreviewChip == null) return;
        boolean active = vdisplayPreview != null && vdisplayPreview.isVisible();
        vdisplayPreviewChip.setText(active ? "虚拟屏小窗 · 开" : "虚拟屏小窗");
        vdisplayPreviewChip.setTextColor(active ? Theme.BRAND : Theme.TEXT_SOFT);
        vdisplayPreviewChip.setBackground(Theme.rounded(
            this,
            active ? Theme.GREEN_BG : Theme.SURFACE_2,
            active ? Theme.BRAND : 0,
            99
        ));
    }

    private void applyUiToViews(boolean animateIsland) {
        if (capsuleText != null) {
            capsuleText.setText(currentFullLabel);
        }
        if (capsuleStopBtn != null) {
            capsuleStopBtn.setVisibility(taskRunning ? View.VISIBLE : View.GONE);
        }
        updateSheetActionButton();
        if (STYLE_ISLAND.equals(overlayStyle) && islandBar != null) {
            applyIslandPresentation(animateIsland);
        } else {
            updateDotColors();
        }
    }

    private void updateSheetActionButton() {
        if (sheetActionCircle == null || sheetActionIcon == null) return;
        boolean hasText = taskInput != null && taskInput.getText() != null
            && !taskInput.getText().toString().trim().isEmpty();
        if (taskRunning) {
            if (hasText) {
                sheetActionCircle.setBackground(Theme.circle(Theme.BRAND));
                sheetActionIcon.setImageResource(R.drawable.ic_send);
                sheetActionIcon.setColorFilter(Color.WHITE);
            } else {
                sheetActionCircle.setBackground(Theme.circle(Theme.RED));
                sheetActionIcon.setImageResource(R.drawable.ic_stop);
                sheetActionIcon.setColorFilter(Color.WHITE);
            }
            if (taskInput != null) {
                taskInput.setHint("运行中可输入插话纠偏…");
            }
        } else {
            sheetActionCircle.setBackground(Theme.circle(Theme.PRIMARY_BTN));
            sheetActionIcon.setImageResource(R.drawable.ic_send);
            sheetActionIcon.setColorFilter(Theme.PRIMARY_BTN_TEXT);
            if (taskInput != null) {
                taskInput.setHint("让 AI 替你操作当前 App…");
            }
        }
    }

    private void updateDotColors() {
        int color;
        if (currentApprovalId != null) {
            String r = currentApprovalRisk.toLowerCase();
            color = "low".equals(r) ? Theme.GREEN : ("critical".equals(r) ? Theme.RED : Theme.AMBER);
        } else if (pausedSessionId != null) {
            color = Theme.AMBER;
        } else if (!engineOnline && !taskRunning) {
            color = Theme.RED;
        } else if (taskRunning) {
            color = Theme.ACCENT;
        } else {
            color = Theme.GREEN;
        }
        if (capsuleDot != null) {
            capsuleDot.setBackground(Theme.circle(color));
        }
        if (islandDot != null) {
            islandDot.setBackground(Theme.circle(color));
        }
    }

    private void appendStep(String line) {
        if (line.length() > 64) line = line.substring(0, 63) + "…";
        recentSteps.addLast("• " + line);
        while (recentSteps.size() > 3) recentSteps.removeFirst();
        if (statusFeed == null) return;
        StringBuilder sb = new StringBuilder();
        for (String s : recentSteps) {
            if (sb.length() > 0) sb.append('\n');
            sb.append(s);
        }
        statusFeed.setText(sb.toString());
    }

    private static String truncateLabel(String raw, String fallback) {
        if (raw == null) return fallback;
        String t = raw.trim();
        if (t.isEmpty()) return fallback;
        return t.length() > 14 ? (t.substring(0, 13) + "…") : t;
    }

    private static int clamp(int val, int min, int max) {
        if (max < min) return min;
        return Math.max(min, Math.min(max, val));
    }

    private static final class CutoutGeometry {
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

        static CutoutGeometry compute(Context ctx, WindowManager wm) {
            CutoutGeometry g = new CutoutGeometry();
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

        private static int readStatusBarHeightPx(Context ctx) {
            int resId = ctx.getResources().getIdentifier("status_bar_height", "dimen", "android");
            if (resId > 0) {
                int px = ctx.getResources().getDimensionPixelSize(resId);
                if (px > 0) return px;
            }
            return Theme.dp(ctx, 28);
        }
    }

    /**
     * Nested class isolating Android 11+ (API 30) WindowMetrics / Insets calls.
     */
    private static final class Api30 {
        static void populateGeometry(Context ctx, WindowManager wm, CutoutGeometry g) {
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
