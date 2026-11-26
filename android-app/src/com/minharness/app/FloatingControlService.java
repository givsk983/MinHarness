package com.minharness.app;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.graphics.Color;
import android.graphics.PixelFormat;
import android.graphics.Typeface;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.ArrayDeque;
import java.util.Deque;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Dynamic-Island style floating pill & expandable mini AI assistant sheet over any app.
 * Automatically ghosts (FLAG_NOT_TOUCHABLE + low alpha) during touch actions so it never intercepts taps.
 */
public class FloatingControlService extends Service {
    public static final String ACTION_REFRESH_THEME = "com.minharness.app.ACTION_REFRESH_THEME";
    public static volatile boolean isRunning = false;

    private static final String CHANNEL_ID = "minharness_overlay_channel";
    private static final int NOTIF_ID = 1001;

    private WindowManager wm;
    private WindowManager.LayoutParams lp;
    private LinearLayout root;

    private LinearLayout capsule;
    private View capsuleDot;
    private TextView capsuleText;
    private FrameLayout capsuleStopBtn;

    private LinearLayout miniSheet;
    private TextView statusFeed;
    private EditText taskInput;
    private FrameLayout sheetActionCircle;
    private ImageView sheetActionIcon;

    private LinearLayout approvalBox;
    private TextView approvalRiskPill;
    private TextView approvalText;
    private ScrollView approvalDetailScroll;
    private TextView approvalActionDetail;
    private TextView approvalDetailToggle;
    private EditText approvalNote;
    private String currentApprovalId = null;
    private String currentApprovalRisk = "";
    private String currentApprovalDetail = "";
    private boolean approvalDetailExpanded = false;

    private boolean taskRunning = false;
    private boolean expanded = false;
    private boolean ghostedForTouch = false;
    private int savedCapsuleX = 0;
    private int savedCapsuleY = 0;
    private int sheetWidthPx = 0;
    private final Deque<String> recentSteps = new ArrayDeque<>();
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final Runnable restoreGhostTask = this::restoreFromGhost;
    private final ExecutorService io = Executors.newFixedThreadPool(3);
    private final HarnessApi.EventCallback sseListener = new HarnessApi.EventCallback() {
        @Override
        public void onConnectionState(boolean connected) {
            if (connected) {
                refreshInitialStatus();
            } else {
                mainHandler.post(() -> {
                    if (!taskRunning) {
                        capsuleDot.setBackground(Theme.circle(Theme.RED));
                        capsuleText.setText("引擎离线");
                    }
                });
            }
        }

        @Override
        public void onEvent(JSONObject ev) {
            mainHandler.post(() -> handleEvent(ev));
        }
    };

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public void onCreate() {
        super.onCreate();
        Theme.apply(this);
        HarnessApi.setAuthToken(DaemonManager.getOrCreateAuthToken(this));
        isRunning = true;
        startForegroundSafe();
        createOverlay();
        HarnessEventHub.addListener(sseListener);
        refreshInitialStatus();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && ACTION_REFRESH_THEME.equals(intent.getAction())) {
            Theme.apply(this);
            rebuildOverlayForTheme();
        }
        return START_STICKY;
    }

    @Override
    public void onDestroy() {
        isRunning = false;
        HarnessEventHub.removeListener(sseListener);
        mainHandler.removeCallbacks(restoreGhostTask);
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
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (Build.VERSION.SDK_INT >= 26 && nm != null) {
            NotificationChannel ch = new NotificationChannel(
                CHANNEL_ID,
                "MinHarness 悬浮助手",
                NotificationManager.IMPORTANCE_LOW
            );
            nm.createNotificationChannel(ch);
        }

        Intent openIntent = new Intent(this, MainActivity.class);
        openIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent pi = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT
        );

        Notification.Builder nb = Build.VERSION.SDK_INT >= 26
            ? new Notification.Builder(this, CHANNEL_ID)
            : new Notification.Builder(this);
        Notification notif = nb
            .setContentTitle("MinHarness 悬浮助手")
            .setContentText("点击返回对话 · 连按 3 次音量下键物理急停")
            .setSmallIcon(R.drawable.ic_notif)
            .setContentIntent(pi)
            .setOngoing(true)
            .build();

        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(NOTIF_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
        } else {
            startForeground(NOTIF_ID, notif);
        }
    }

    private void createOverlay() {
        wm = (WindowManager) getSystemService(WINDOW_SERVICE);
        int screenW = getResources().getDisplayMetrics().widthPixels;
        sheetWidthPx = Math.min(Theme.dp(this, 324), Math.max(Theme.dp(this, 240), screenW - Theme.dp(this, 28)));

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
        lp.gravity = Gravity.TOP | Gravity.START;
        lp.x = Theme.dp(this, 16);
        lp.y = Theme.dp(this, 120);
        savedCapsuleX = lp.x;
        savedCapsuleY = lp.y;

        root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        // Critical: mh-android ui_tree.rs skips subtrees starting with "minharness_overlay"
        root.setContentDescription("minharness_overlay_root");
        root.setOnTouchListener((v, event) -> {
            if (expanded && currentApprovalId == null && event.getAction() == MotionEvent.ACTION_OUTSIDE) {
                setExpanded(false);
                return true;
            }
            return false;
        });

        buildCapsule();
        buildMiniSheet();

        root.addView(capsule);
        root.addView(miniSheet);
        miniSheet.setVisibility(View.GONE);

        wm.addView(root, lp);
    }

    private void rebuildOverlayForTheme() {
        String prevLabel = capsuleText != null ? capsuleText.getText().toString() : "MinHarness";
        String prevFeed = statusFeed != null ? statusFeed.getText().toString() : "随时在这里给 AI 下指令";
        String prevInput = taskInput != null ? taskInput.getText().toString() : "";
        String prevApprovalText = approvalText != null ? approvalText.getText().toString() : "";
        String prevApprovalDetail = approvalActionDetail != null ? approvalActionDetail.getText().toString() : "";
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
        createOverlay();
        savedCapsuleX = prevX;
        savedCapsuleY = prevY;
        lp.x = prevX;
        lp.y = prevY;
        updateRunningUi(taskRunning, prevLabel);
        statusFeed.setText(prevFeed);
        taskInput.setText(prevInput);
        if (currentApprovalId != null) {
            applyApprovalRiskStyle(currentApprovalRisk);
            approvalText.setText(prevApprovalText);
            currentApprovalDetail = prevApprovalDetail;
            approvalDetailExpanded = false;
            updateApprovalDetailView();
            approvalBox.setVisibility(View.VISIBLE);
        }
        if (wasExpanded) {
            setExpanded(true);
        } else {
            try {
                wm.updateViewLayout(root, lp);
            } catch (Exception ignored) {
            }
        }
    }

    /**
     * Temporarily make the overlay touch-passthrough (FLAG_NOT_TOUCHABLE) before an automated tap/swipe
     * so `input tap` NEVER gets intercepted by the floating capsule!
     */
    private void ghostForAutomatedTouch() {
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
        capsuleText.setText("MinHarness");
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
        capsuleStopBtn.setOnClickListener(v -> stopCurrentTask());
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
        miniSheet.addView(approvalBox, aLp);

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
                stopCurrentTask();
            } else {
                launchQuickTask();
            }
        });
        inputPill.addView(sheetActionCircle, new LinearLayout.LayoutParams(Theme.dp(this, 32), Theme.dp(this, 32)));
        miniSheet.addView(inputPill, ipLp);
    }

    private void setExpanded(boolean exp) {
        if (exp) restoreFromGhost();
        int screenW = getResources().getDisplayMetrics().widthPixels;
        int screenH = getResources().getDisplayMetrics().heightPixels;
        if (exp && !expanded) {
            savedCapsuleX = lp.x;
            savedCapsuleY = lp.y;
        }
        expanded = exp;
        capsule.setVisibility(exp ? View.GONE : View.VISIBLE);
        miniSheet.setVisibility(exp ? View.VISIBLE : View.GONE);
        if (exp) {
            sheetWidthPx = Math.min(Theme.dp(this, 324), Math.max(Theme.dp(this, 240), screenW - Theme.dp(this, 28)));
            LinearLayout.LayoutParams mlp = (LinearLayout.LayoutParams) miniSheet.getLayoutParams();
            if (mlp != null && mlp.width != sheetWidthPx) {
                mlp.width = sheetWidthPx;
                miniSheet.setLayoutParams(mlp);
            }
            lp.width = sheetWidthPx;
            lp.x = Math.max(Theme.dp(this, 12), (screenW - sheetWidthPx) / 2);
            int topSafe = Theme.dp(this, 56);
            int maxTop = Math.max(topSafe, screenH / 3);
            lp.y = Math.max(topSafe, Math.min(maxTop, savedCapsuleY));
            lp.flags &= ~WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE;
            lp.flags |= WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                | WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH;
        } else {
            lp.width = WindowManager.LayoutParams.WRAP_CONTENT;
            lp.x = savedCapsuleX;
            lp.y = savedCapsuleY;
            lp.flags |= WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE;
        }
        try {
            wm.updateViewLayout(root, lp);
        } catch (Exception ignored) {
        }
    }

    private void launchQuickTask() {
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
                }
            } catch (Exception e) {
                mainHandler.post(() -> Toast.makeText(this, "引擎未连接", Toast.LENGTH_SHORT).show());
            }
        });
    }

    private void stopCurrentTask() {
        io.execute(() -> {
            try {
                HarnessApi.stopTask();
                mainHandler.post(() -> appendStep("已触发急停"));
            } catch (Exception ignored) {
            }
        });
    }

    private void sendApproval(boolean approved) {
        String id = currentApprovalId;
        if (id == null) return;
        String note = approvalNote.getText().toString().trim();
        currentApprovalId = null;
        approvalBox.setVisibility(View.GONE);
        setExpanded(false);
        io.execute(() -> {
            try {
                HarnessApi.resolveApproval(id, approved, note);
            } catch (Exception ignored) {
            }
        });
    }

    private void refreshInitialStatus() {
        io.execute(() -> {
            try {
                JSONObject s = HarnessApi.getStatus();
                boolean running = s.optBoolean("running", false);
                JSONArray pending = s.optJSONArray("pending_approvals");
                mainHandler.post(() -> {
                    if (running) {
                        if (!taskRunning) {
                            updateRunningUi(true, "执行中…");
                        }
                    } else {
                        String cur = capsuleText != null ? capsuleText.getText().toString() : "";
                        String idleLabel = "已完成".equals(cur) ? "已完成" : "MinHarness";
                        updateRunningUi(false, idleLabel);
                    }
                    if (pending != null && pending.length() > 0) {
                        JSONObject p = pending.optJSONObject(0);
                        if (p != null) {
                            showApprovalOverlay(
                                p.optString("request_id"),
                                p.optInt("step"),
                                p.optString("reason"),
                                p.optString("risk", ""),
                                p.optJSONObject("action")
                            );
                        }
                    }
                });
            } catch (Exception ignored) {
            }
        });
    }

    private void handleEvent(JSONObject ev) {
        String type = ev.optString("type");
        if ("session_started".equals(type)) {
            recentSteps.clear();
            appendStep("开始：" + ev.optString("task"));
            updateRunningUi(true, "正在思考…");
        } else if ("turn_started".equals(type)) {
            appendStep("追问：" + ev.optString("task"));
            updateRunningUi(true, "正在思考…");
        } else if ("step_observed".equals(type)) {
            int step = ev.optInt("step");
            String app = MainActivity.shortAppLabel(ev.optString("foreground_package"));
            updateRunningUi(true, "第 " + step + " 步 · " + app);
        } else if ("model_delta".equals(type)) {
            if (taskRunning) {
                capsuleText.setText("正在推理…");
            }
        } else if ("action_starting".equals(type)) {
            ghostForAutomatedTouch();
        } else if ("action_executed".equals(type)) {
            restoreFromGhost();
        } else if ("model_responded".equals(type)) {
            int step = ev.optInt("step");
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
                    updateRunningUi(true, lastHuman);
                }
            }
        } else if ("approval_requested".equals(type)) {
            showApprovalOverlay(
                ev.optString("request_id"),
                ev.optInt("step"),
                ev.optString("reason"),
                ev.optString("risk", ""),
                ev.optJSONObject("action")
            );
        } else if ("approval_resolved".equals(type)) {
            currentApprovalId = null;
            approvalBox.setVisibility(View.GONE);
        } else if ("session_finished".equals(type)) {
            restoreFromGhost();
            String status = ev.optString("status");
            appendStep("完成：" + ev.optString("summary"));
            updateRunningUi(false, "completed".equals(status) ? "已完成" : "MinHarness");
        }
    }

    private void applyApprovalRiskStyle(String risk) {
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
        restoreFromGhost();
        currentApprovalId = reqId;
        currentApprovalRisk = risk == null ? "" : risk;
        applyApprovalRiskStyle(currentApprovalRisk);
        approvalText.setText("第 " + step + " 步：" + reason);
        currentApprovalDetail = MainActivity.formatApprovalActionPreview(actionObj);
        approvalDetailExpanded = false;
        updateApprovalDetailView();
        approvalNote.setText("");
        approvalBox.setVisibility(View.VISIBLE);
        String r = currentApprovalRisk.toLowerCase();
        capsuleDot.setBackground(Theme.circle("low".equals(r) ? Theme.GREEN : ("critical".equals(r) ? Theme.RED : Theme.AMBER)));
        capsuleText.setText("low".equals(r) ? "只读确认" : "需要确认");
        // Avoid popping a duplicate expanded sheet on top of MainActivity when user is already viewing it
        if (!MainActivity.isInForeground) {
            setExpanded(true);
        }
    }

    private void updateRunningUi(boolean running, String label) {
        taskRunning = running;
        capsuleText.setText(label);
        capsuleDot.setBackground(Theme.circle(running ? Theme.ACCENT : Theme.GREEN));
        capsuleStopBtn.setVisibility(running ? View.VISIBLE : View.GONE);
        sheetActionCircle.setBackground(Theme.circle(running ? Theme.RED : Theme.PRIMARY_BTN));
        sheetActionIcon.setImageResource(running ? R.drawable.ic_stop : R.drawable.ic_send);
        sheetActionIcon.setColorFilter(running ? Color.WHITE : Theme.PRIMARY_BTN_TEXT);
    }

    private void appendStep(String line) {
        if (line.length() > 64) line = line.substring(0, 63) + "…";
        recentSteps.addLast("• " + line);
        while (recentSteps.size() > 3) recentSteps.removeFirst();
        StringBuilder sb = new StringBuilder();
        for (String s : recentSteps) {
            if (sb.length() > 0) sb.append('\n');
            sb.append(s);
        }
        statusFeed.setText(sb.toString());
    }
}
