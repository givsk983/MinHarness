package com.minharness.app;

import android.app.Notification;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ServiceInfo;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.PixelFormat;
import android.graphics.Typeface;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.provider.Settings;
import android.text.Editable;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;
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
    private final OverlayIslandController island = new OverlayIslandController(
        this,
        new OverlayIslandController.Host() {
            @Override public WindowManager getWindowManager() { return wm; }
            @Override public WindowManager.LayoutParams getLayoutParams() { return lp; }
            @Override public LinearLayout getRoot() { return root; }
            @Override public OverlayCutoutGeometry getGeometry() { return geom; }
            @Override public boolean isExpanded() { return expanded; }
            @Override public boolean isActive() { return taskRunning || currentApprovalId != null || islandCompletedFlash; }
            @Override public boolean isTaskRunning() { return taskRunning; }
            @Override public String getFullLabel() { return currentFullLabel; }
            @Override public String getLeftTag() { return currentLeftTag; }
            @Override public String getRightDetail() { return currentRightDetail; }
            @Override public int getOffsetX() { return islandOffsetX; }
            @Override
            public void onOffsetCommitted(int off) {
                islandOffsetX = off;
                getSharedPreferences(PREFS, MODE_PRIVATE).edit().putInt(KEY_ISLAND_OFFSET_X, off).apply();
            }
            @Override public void onExpandRequested() { setExpanded(true); }
            @Override public void onStopRequested() { controls.stop(); }
            @Override public void onUpdateDotColors() { updateDotColors(); }
        }
    );

    // Shared Expandable Mini Assistant Sheet
    private LinearLayout miniSheet;
    private TextView statusFeed;
    private EditText taskInput;
    private TextView askScreenChip;
    private TextView voiceMicChip;
    private TextView vdisplayPreviewChip;
    private VirtualDisplayPreviewOverlay vdisplayPreview;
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
    private OverlayCutoutGeometry geom;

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
    private final OverlayVoiceController voiceController = new OverlayVoiceController(
        this,
        mainHandler,
        new OverlayVoiceController.Callbacks() {
            @Override public EditText getTaskInput() { return taskInput; }
            @Override public void onTextUpdated() { updateSheetActionButton(); }
        }
    );
    private final Runnable restoreGhostTask = this::restoreFromGhost;
    private final Runnable islandIdleCollapseTask = () -> {
        islandCompletedFlash = false;
        if (!taskRunning && currentApprovalId == null) {
            OverlayEventFormatter.StatusSpec idle = OverlayEventFormatter.idle();
            currentFullLabel = idle.fullLabel;
            currentLeftTag = idle.leftTag;
            currentRightDetail = idle.rightDetail;
            currentShortChip = idle.shortChip;
            currentNotifTitle = idle.notifTitle;
            currentNotifDetail = idle.notifDetail;
            if (capsuleText != null) {
                capsuleText.setText(idle.fullLabel);
            }
            if (STYLE_ISLAND.equals(overlayStyle) && island.isBuilt() && !expanded) {
                island.applyPresentation(true);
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
                        setStatusLabels(OverlayEventFormatter.offline(), false);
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
                boolean oldTls = DaemonManager.isTlsEnabled();
                String oldCert = DaemonManager.getTlsCertPath();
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
                if (DaemonManager.getPort() != oldPort
                    || DaemonManager.isTlsEnabled() != oldTls
                    || !oldCert.equals(DaemonManager.getTlsCertPath())) {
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
        geom = OverlayCutoutGeometry.compute(this, wm);
        sheetWidthPx = Math.min(Theme.dp(this, 324), Math.max(Theme.dp(this, 240), geom.screenW - Theme.dp(this, 28)));
        if (expanded) {
            applyExpandedLayoutParams();
        } else if (STYLE_ISLAND.equals(overlayStyle)) {
            applyCollapsedWindowLayout();
            island.applyPresentation(false);
        } else {
            int capW = (capsule != null && capsule.getWidth() > 0) ? capsule.getWidth() : Theme.dp(this, 110);
            int capH = (capsule != null && capsule.getHeight() > 0) ? capsule.getHeight() : Theme.dp(this, 40);
            int margin = Theme.dp(this, 8);
            int topMin = Theme.dp(this, 44);
            int botMax = Math.max(topMin, geom.screenH - capH - Theme.dp(this, 48));
            savedCapsuleX = OverlayCutoutGeometry.clamp(savedCapsuleX, margin, Math.max(margin, geom.screenW - capW - margin));
            savedCapsuleY = OverlayCutoutGeometry.clamp(savedCapsuleY, topMin, botMax);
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
        voiceController.destroyVoiceRecognizerOnMain();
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
            island.clear();
            miniSheet = null;
            return;
        }

        wm = (WindowManager) getSystemService(WINDOW_SERVICE);
        geom = OverlayCutoutGeometry.compute(this, wm);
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
        island.clear();
        if (isIsland) {
            root.addView(island.buildIsland());
        } else {
            buildCapsule();
            root.addView(capsule);
        }

        buildMiniSheet();
        root.addView(miniSheet);
        miniSheet.setVisibility(View.GONE);

        applyCollapsedWindowLayout();
        if (isIsland) {
            island.applyPresentation(false);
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
            lp.x = island.clampX(geom.cutoutCenterOffsetX + islandOffsetX, island.currentWidthEstimate());
            lp.y = geom.islandTopYPx;
            if (Build.VERSION.SDK_INT >= 30) {
                lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
                OverlayCutoutGeometry.clearFitInsets(lp);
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
            OverlayEventFormatter.applyApprovalRiskStyle(this, approvalBox, approvalRiskPill, currentApprovalRisk);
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
        voiceController.bindChip(voiceMicChip);
        voiceMicChip.setOnTouchListener((v, ev) -> {
            switch (ev.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    voiceController.startVoiceHold();
                    return true;
                case MotionEvent.ACTION_UP:
                case MotionEvent.ACTION_CANCEL:
                    voiceController.stopVoiceHold();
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
            geom = OverlayCutoutGeometry.compute(this, wm);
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
        geom = OverlayCutoutGeometry.compute(this, wm);
        if (!isIsland && exp && !expanded) {
            savedCapsuleX = lp.x;
            savedCapsuleY = lp.y;
        }
        expanded = exp;
        if (capsule != null) {
            capsule.setVisibility(exp ? View.GONE : View.VISIBLE);
        }
        island.setVisibility(exp ? View.GONE : View.VISIBLE);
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
                island.applyPresentation(false);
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
            setStatusLabels(OverlayEventFormatter.sessionSwitched(controls.selection.tasks.get(sid)), true);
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
            setStatusLabels(OverlayEventFormatter.afterApprovalDecision(currentStep, approved, scopeAllow), true);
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
                        setStatusLabels(OverlayEventFormatter.chooseTask(), false);
                        return;
                    }
                    if (running) {
                        pausedSessionId = null;
                        if (maxStepsBox != null) {
                            maxStepsBox.setVisibility(View.GONE);
                        }
                        if (!taskRunning) {
                            setStatusLabels(OverlayEventFormatter.runningRestored(currentStep), true);
                        }
                    } else {
                        boolean keepCompleted = ("已完成".equals(currentFullLabel) && islandCompletedFlash)
                            || pausedSessionId != null;
                        if (!keepCompleted) {
                            setStatusLabels(OverlayEventFormatter.idle(), false);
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
            setStatusLabels(OverlayEventFormatter.sessionStarted(task), true);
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
            setStatusLabels(OverlayEventFormatter.turnStarted(task), true);
        } else if ("step_observed".equals(type)) {
            mainHandler.removeCallbacks(restoreAskOverlayTask);
            if (root != null && root.getVisibility() != View.VISIBLE) {
                root.setVisibility(View.VISIBLE);
            }
            int step = ev.optInt("step");
            currentStep = step;
            setStatusLabels(OverlayEventFormatter.stepObserved(step, ev.optString("foreground_package")), true);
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
                island.setModelDeltaText(geom != null && geom.isCenteredCutout, currentLeftTag, currentFullLabel, currentRightDetail);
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
                        String human = OverlayEventFormatter.formatActionHuman(fn.optString("name"), fn.optString("arguments"));
                        appendStep("#" + step + " " + human);
                        lastHuman = human;
                    }
                }
                if (lastHuman != null) {
                    setStatusLabels(OverlayEventFormatter.actionResponded(currentStep, lastHuman), true);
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
            appendStep(OverlayEventFormatter.formatTodoStep(todoCompleted, todoTotal, todoActiveTitle));
            if (taskRunning && currentApprovalId == null) {
                setStatusLabels(OverlayEventFormatter.todoUpdated(todoCompleted, todoTotal, todoActiveTitle), true);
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
                setStatusLabels(OverlayEventFormatter.approvalResolved(currentStep), true);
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
                pausedNoticeText = OverlayEventFormatter.formatMaxStepsNotice(summary, totalSteps);
                appendStep("暂停：已达步数上限（" + totalSteps + " 步）");
                if (maxStepsBox != null && maxStepsText != null) {
                    maxStepsText.setText(pausedNoticeText);
                    maxStepsBox.setVisibility(View.VISIBLE);
                }
                islandCompletedFlash = false;
                setStatusLabels(OverlayEventFormatter.maxStepsReached(pausedNoticeText), true);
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
                    : OverlayEventFormatter.formatStatusErrorNotice(status, summary);
                appendStep((ok ? "完成：" : "结束：") + humanFinish);
                if (ok) {
                    islandCompletedFlash = true;
                    setStatusLabels(OverlayEventFormatter.finishedSuccess(summary), true);
                    mainHandler.postDelayed(islandIdleCollapseTask, 4500);
                } else {
                    islandCompletedFlash = false;
                    setStatusLabels(OverlayEventFormatter.finishedOther(humanFinish), true);
                }
            }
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
        } else {
            approvalActionDetail.setMaxLines(4);
            approvalActionDetail.setEllipsize(TextUtils.TruncateAt.END);
        }
        approvalDetailToggle.setText(
            OverlayEventFormatter.formatApprovalDetailToggle(approvalDetailExpanded, currentApprovalDetail.length())
        );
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
            OverlayEventFormatter.applyApprovalRiskStyle(this, approvalBox, approvalRiskPill, currentApprovalRisk);
            approvalText.setText("第 " + step + " 步：" + reason);
            currentApprovalDetail = OverlayEventFormatter.formatApprovalPreview(actionObj);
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

        String full = OverlayEventFormatter.approvalFullLabel(currentApprovalRisk);
        currentFullLabel = full;
        currentLeftTag = "需确认";
        currentRightDetail = OverlayEventFormatter.approvalRightLabel(currentApprovalRisk);
        currentShortChip = "需确认";
        currentNotifTitle = OverlayEventFormatter.formatApprovalNotifTitle(full, step);
        currentNotifDetail = OverlayEventFormatter.formatApprovalNotifDetail(reason);

        if (capsuleText != null) {
            capsuleText.setText(full);
        }
        if (STYLE_ISLAND.equals(overlayStyle) && island.isBuilt()) {
            island.applyPresentation(true);
        } else {
            updateDotColors();
        }
        refreshNotification(false);

        // Avoid popping a duplicate expanded sheet on top of MainActivity when user is already viewing it
        if (!MainActivity.isInForeground && root != null) {
            setExpanded(true);
        }
    }

    private void setStatusLabels(OverlayEventFormatter.StatusSpec spec, boolean animateIsland) {
        if (spec.running) {
            mainHandler.removeCallbacks(islandIdleCollapseTask);
            islandCompletedFlash = false;
        }
        taskRunning = spec.running;
        currentFullLabel = spec.fullLabel;
        currentLeftTag = spec.leftTag;
        currentRightDetail = spec.rightDetail;
        currentShortChip = spec.shortChip;
        currentNotifTitle = spec.notifTitle;
        currentNotifDetail = spec.notifDetail;
        applyUiToViews(animateIsland);
        refreshNotification(false);
        if (vdisplayPreview != null) {
            vdisplayPreview.updateAgentStatus(spec.running, spec.running ? spec.fullLabel : "等待任务");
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
        if (STYLE_ISLAND.equals(overlayStyle) && island.isBuilt()) {
            island.applyPresentation(animateIsland);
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
        int color = OverlayEventFormatter.resolveDotColor(
            currentApprovalId != null,
            currentApprovalRisk,
            pausedSessionId != null,
            engineOnline,
            taskRunning
        );
        if (capsuleDot != null) {
            capsuleDot.setBackground(Theme.circle(color));
        }
        island.setDotColor(color);
    }

    private void appendStep(String line) {
        recentSteps.addLast(OverlayEventFormatter.formatStepLine(line));
        while (recentSteps.size() > 3) recentSteps.removeFirst();
        if (statusFeed == null) return;
        StringBuilder sb = new StringBuilder();
        for (String s : recentSteps) {
            if (sb.length() > 0) sb.append('\n');
            sb.append(s);
        }
        statusFeed.setText(sb.toString());
    }
}
