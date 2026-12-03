package com.minharness.app;

import android.Manifest;
import android.animation.Animator;
import android.animation.AnimatorListenerAdapter;
import android.animation.ObjectAnimator;
import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import android.text.Editable;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.util.Base64;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.WindowInsets;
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
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Consumer-grade conversational mobile AI interface inspired by ChatGPT / Claude / Gemini.
 */
public class MainActivity extends Activity {
    private static final int REQ_OVERLAY = 2001;
    private static final int REQ_NOTIF = 2002;

    private final ExecutorService io = Executors.newFixedThreadPool(4);
    private final List<Bitmap> trackedBitmaps = new ArrayList<>();
    private final HashSet<String> appliedEventKeys = new HashSet<>();

    // Top bar
    private View statusDot;
    private TextView modelPillText;
    private ImageView overlayHeaderIcon;

    // Main content layers
    private ScrollView welcomeScroll;
    private LinearLayout welcomeLayer;
    private TextView deviceSubtext;
    private ScrollView chatScroll;
    private LinearLayout chatContainer;

    // Bottom composer pill
    private EditText composerInput;
    private TextView modeChip;
    private TextView thinkingChip;
    private TextView skillChip;
    private TextView kvmChip;
    private TextView overlayChip;
    private FrameLayout sendBtnCircle;
    private ImageView sendBtnIcon;

    // Persistent top USB-C KVM safety banner
    private LinearLayout kvmActiveBanner;
    private TextView kvmBannerText;
    private boolean kvmActive = false;
    private String kvmProfileSummary = "";

    // Slide-over drawer (conversation-focused + unified Settings entry)
    private View drawerScrim;
    private LinearLayout drawerPanel;
    private LinearLayout historyContainer;
    private View drawerStatusDot;
    private TextView drawerStatusBadge;
    private boolean drawerOpen = false;
    private int drawerWidthPx;

    // Active turn state
    private AssistantTurnView activeTurn;
    private AssistantTurnView lastPausedTurn = null;
    private boolean activeTurnHasEvents = false;
    private volatile boolean initialBootDone = false;
    private volatile boolean taskLaunchInFlight = false;
    private volatile String pendingLaunchTask = null;
    private boolean sseListenerRegistered = false;
    private boolean daemonAlive = false;
    private boolean taskRunning = false;
    private final HarnessApi.EventCallback sseListener = new HarnessApi.EventCallback() {
        @Override
        public void onConnectionState(boolean connected) {
            daemonAlive = connected;
            if (connected) {
                io.execute(MainActivity.this::syncDaemonState);
            } else {
                updateEngineStatus(false, "正在重连本机引擎…");
            }
        }

        @Override
        public void onEvent(JSONObject ev) {
            runOnUiThread(() -> handleLiveEvent(ev));
        }
    };
    private String currentProviderId = "deepseek";
    private String currentProviderName = "DeepSeek";
    private String currentModel = "deepseek-flash";
    private String currentThinking = "high";
    private String currentMode = "safe_gui";
    private String activeSessionId = null;
    private JSONArray cachedProviders = new JSONArray();
    private String cachedCodexAuthPath = "";
    private JSONArray cachedSkills = new JSONArray();
    private String selectedSkillId = null;
    private String selectedSkillName = null;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        Theme.applyActivityTheme(this);
        super.onCreate(savedInstanceState);
        DaemonManager.init(this);
        HarnessApi.setAuthToken(DaemonManager.getOrCreateAuthToken(this));
        if (savedInstanceState != null) {
            currentProviderId = savedInstanceState.getString("currentProviderId", currentProviderId);
            currentProviderName = savedInstanceState.getString("currentProviderName", currentProviderName);
            currentModel = savedInstanceState.getString("currentModel", currentModel);
            currentThinking = savedInstanceState.getString("currentThinking", currentThinking);
            currentMode = savedInstanceState.getString("currentMode", currentMode);
            activeSessionId = savedInstanceState.getString("activeSessionId", null);
        }
        drawerWidthPx = Theme.dp(this, 296);
        buildUi();
        Theme.applySystemBars(getWindow(), false);
        refreshModelModePills();
        requestNotifPermissionIfNeeded();
        bootDaemonAndConnect();
        if (savedInstanceState != null && activeSessionId != null && !activeSessionId.isEmpty()) {
            final String restoreSid = activeSessionId;
            chatScroll.postDelayed(() -> replaySessionInChat(restoreSid), 350);
        }
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        super.onSaveInstanceState(outState);
        outState.putString("currentProviderId", currentProviderId);
        outState.putString("currentProviderName", currentProviderName);
        outState.putString("currentModel", currentModel);
        outState.putString("currentThinking", currentThinking);
        outState.putString("currentMode", currentMode);
        if (activeSessionId != null) {
            outState.putString("activeSessionId", activeSessionId);
        }
    }

    public static volatile boolean isInForeground = false;

    @Override
    protected void onResume() {
        super.onResume();
        isInForeground = true;
        syncOverlayIndicators();
        if (initialBootDone) {
            HarnessEventHub.ensureHealthy();
            io.execute(this::syncDaemonState);
        }
    }

    @Override
    protected void onPause() {
        isInForeground = false;
        super.onPause();
    }

    @Override
    public void onBackPressed() {
        if (drawerOpen) {
            closeDrawer();
            return;
        }
        super.onBackPressed();
    }

    @Override
    protected void onDestroy() {
        if (sseListenerRegistered) {
            HarnessEventHub.removeListener(sseListener);
            sseListenerRegistered = false;
        }
        io.shutdownNow();
        recycleTrackedBitmaps();
        super.onDestroy();
    }

    private void recycleTrackedBitmaps() {
        for (Bitmap b : trackedBitmaps) {
            if (b != null && !b.isRecycled()) {
                b.recycle();
            }
        }
        trackedBitmaps.clear();
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_OVERLAY) {
            if (Settings.canDrawOverlays(this)) {
                startOverlayService();
            } else {
                toast("未授予悬浮窗权限");
            }
        }
    }

    private void buildUi() {
        FrameLayout rootFrame = new FrameLayout(this);
        rootFrame.setBackgroundColor(Theme.BG);

        // === Main Vertical Column ===
        LinearLayout mainCol = new LinearLayout(this);
        mainCol.setOrientation(LinearLayout.VERTICAL);
        mainCol.setBackgroundColor(Theme.BG);

        // Edge-to-edge Android 16 insets (status bar + nav bar + keyboard)
        mainCol.setOnApplyWindowInsetsListener((v, insets) -> {
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets sb = insets.getInsets(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.ime()
                );
                v.setPadding(sb.left, sb.top, sb.right, sb.bottom);
            }
            return insets;
        });

        mainCol.addView(buildTopBar());

        kvmActiveBanner = buildKvmActiveBanner();
        mainCol.addView(kvmActiveBanner);

        // Center content area (Welcome state OR Chat thread)
        FrameLayout centerFrame = new FrameLayout(this);
        welcomeScroll = new ScrollView(this);
        welcomeScroll.setFillViewport(true);
        welcomeScroll.setVerticalScrollBarEnabled(false);
        welcomeLayer = buildWelcomeLayer();
        welcomeScroll.addView(welcomeLayer, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));

        chatScroll = new ScrollView(this);
        chatScroll.setFillViewport(true);
        chatScroll.setVerticalScrollBarEnabled(false);

        chatContainer = new LinearLayout(this);
        chatContainer.setOrientation(LinearLayout.VERTICAL);
        int hPad = Theme.dp(this, 16);
        chatContainer.setPadding(hPad, Theme.dp(this, 12), hPad, Theme.dp(this, 20));
        chatScroll.addView(chatContainer, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        chatScroll.setVisibility(View.GONE);

        centerFrame.addView(welcomeScroll);
        centerFrame.addView(chatScroll);
        mainCol.addView(centerFrame, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f
        ));

        mainCol.addView(buildBottomComposer());

        rootFrame.addView(mainCol, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT
        ));

        // === Slide-over Navigation Drawer ===
        drawerScrim = new View(this);
        drawerScrim.setBackgroundColor(Theme.SCRIM);
        drawerScrim.setAlpha(0f);
        drawerScrim.setVisibility(View.GONE);
        drawerScrim.setOnClickListener(v -> closeDrawer());
        rootFrame.addView(drawerScrim, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT
        ));

        drawerPanel = buildDrawerPanel();
        drawerPanel.setTranslationX(-drawerWidthPx);
        drawerPanel.setVisibility(View.GONE);
        drawerPanel.setOnApplyWindowInsetsListener((v, insets) -> {
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets sb = insets.getInsets(WindowInsets.Type.systemBars());
                int pad = Theme.dp(this, 16);
                v.setPadding(pad + sb.left, pad + sb.top, pad, pad + sb.bottom);
            }
            return insets;
        });
        rootFrame.addView(drawerPanel, new FrameLayout.LayoutParams(
            drawerWidthPx, FrameLayout.LayoutParams.MATCH_PARENT
        ));

        setContentView(rootFrame);
        updateSendButtonState();
    }

    private View buildTopBar() {
        FrameLayout bar = new FrameLayout(this);
        bar.setPadding(Theme.dp(this, 10), Theme.dp(this, 8), Theme.dp(this, 10), Theme.dp(this, 8));

        ImageView menuBtn = Theme.iconButton(this, R.drawable.ic_menu, 40, 8);
        menuBtn.setOnClickListener(v -> openDrawer());
        bar.addView(menuBtn, new FrameLayout.LayoutParams(
            Theme.dp(this, 40), Theme.dp(this, 40), Gravity.START | Gravity.CENTER_VERTICAL
        ));

        // Pixel-centered Model Selector Pill (like ChatGPT / Claude)
        LinearLayout modelPill = new LinearLayout(this);
        modelPill.setOrientation(LinearLayout.HORIZONTAL);
        modelPill.setGravity(Gravity.CENTER_VERTICAL);
        modelPill.setBackground(Theme.rounded(this, Theme.SURFACE, Theme.HAIRLINE, 99));
        modelPill.setPadding(Theme.dp(this, 12), Theme.dp(this, 7), Theme.dp(this, 12), Theme.dp(this, 7));
        modelPill.setOnClickListener(v -> openModelModeSheet());

        statusDot = new View(this);
        statusDot.setBackground(Theme.circle(Theme.AMBER));
        LinearLayout.LayoutParams dotLp = new LinearLayout.LayoutParams(Theme.dp(this, 7), Theme.dp(this, 7));
        dotLp.rightMargin = Theme.dp(this, 7);
        modelPill.addView(statusDot, dotLp);

        modelPillText = new TextView(this);
        modelPillText.setText("DeepSeek V4 Flash  ▾");
        modelPillText.setTextColor(Theme.TEXT);
        modelPillText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        modelPillText.setTypeface(Typeface.DEFAULT_BOLD);
        modelPillText.setSingleLine(true);
        modelPillText.setEllipsize(TextUtils.TruncateAt.END);
        modelPillText.setMaxWidth(Theme.dp(this, 165));
        modelPill.addView(modelPillText);

        bar.addView(modelPill, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.CENTER
        ));

        // Right actions: Floating overlay + New Chat
        LinearLayout rightGroup = new LinearLayout(this);
        rightGroup.setOrientation(LinearLayout.HORIZONTAL);
        rightGroup.setGravity(Gravity.CENTER_VERTICAL);

        overlayHeaderIcon = Theme.iconButton(this, R.drawable.ic_overlay, 38, 8);
        overlayHeaderIcon.setOnClickListener(v -> toggleOverlay());
        rightGroup.addView(overlayHeaderIcon, new LinearLayout.LayoutParams(Theme.dp(this, 38), Theme.dp(this, 38)));

        ImageView newChatBtn = Theme.iconButton(this, R.drawable.ic_new_chat, 38, 8);
        newChatBtn.setOnClickListener(v -> startNewChat());
        LinearLayout.LayoutParams nLp = new LinearLayout.LayoutParams(Theme.dp(this, 38), Theme.dp(this, 38));
        nLp.leftMargin = Theme.dp(this, 2);
        rightGroup.addView(newChatBtn, nLp);

        bar.addView(rightGroup, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.END | Gravity.CENTER_VERTICAL
        ));

        return bar;
    }

    private LinearLayout buildKvmActiveBanner() {
        LinearLayout banner = new LinearLayout(this);
        banner.setOrientation(LinearLayout.HORIZONTAL);
        banner.setGravity(Gravity.CENTER_VERTICAL);
        banner.setBackground(Theme.rounded(this, Theme.AMBER_BG, Theme.AMBER, 12));
        banner.setPadding(Theme.dp(this, 12), Theme.dp(this, 7), Theme.dp(this, 10), Theme.dp(this, 7));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        lp.leftMargin = Theme.dp(this, 14);
        lp.rightMargin = Theme.dp(this, 14);
        lp.bottomMargin = Theme.dp(this, 6);
        banner.setLayoutParams(lp);
        banner.setVisibility(View.GONE);

        kvmBannerText = new TextView(this);
        kvmBannerText.setText("⌨️ 物理 KVM 已接管 USB-C");
        kvmBannerText.setTextColor(Theme.AMBER);
        kvmBannerText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        kvmBannerText.setTypeface(Typeface.DEFAULT_BOLD);
        kvmBannerText.setSingleLine(true);
        kvmBannerText.setEllipsize(TextUtils.TruncateAt.END);
        banner.addView(kvmBannerText, new LinearLayout.LayoutParams(
            0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f
        ));

        TextView restorePill = Theme.pillChip(this, "恢复默认 USB", Theme.AMBER, 0, Theme.PRIMARY_BTN_TEXT);
        restorePill.setOnClickListener(v -> restoreKvmUsbSafely());
        LinearLayout.LayoutParams rLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        rLp.leftMargin = Theme.dp(this, 8);
        banner.addView(restorePill, rLp);

        return banner;
    }

    private void updateKvmIndicators() {
        if (kvmActiveBanner != null) {
            kvmActiveBanner.setVisibility(kvmActive ? View.VISIBLE : View.GONE);
            if (kvmActive && kvmBannerText != null) {
                String desc = (kvmProfileSummary != null && !kvmProfileSummary.isEmpty())
                    ? kvmProfileSummary
                    : "KVM 已激活";
                kvmBannerText.setText("⌨️ 物理 KVM 已接管 USB-C · " + desc);
            }
        }
        if (kvmChip != null) {
            kvmChip.setText(kvmActive ? "⌨️ KVM·已接管" : "⌨️ 物理KVM");
            kvmChip.setTextColor(kvmActive ? Theme.AMBER : Theme.TEXT_SOFT);
            kvmChip.setBackground(Theme.rounded(
                this,
                kvmActive ? Theme.AMBER_BG : Theme.SURFACE_2,
                kvmActive ? Theme.AMBER : 0,
                99
            ));
        }
    }

    private void restoreKvmUsbSafely() {
        toast("正在安全释放按键并恢复默认 USB…");
        io.execute(() -> {
            try {
                JSONObject r = HarnessApi.controlKvmGadget("restore", true, "rel", null, true, true);
                boolean ok = r.optBoolean("ok", false);
                String out = ok ? r.optString("output", "OK") : r.optString("error", "恢复失败");
                syncDaemonState();
                runOnUiThread(() -> {
                    if (ok) {
                        toast("✅ 已安全恢复手机默认 USB（UDC 已重绑）");
                    } else {
                        UiSheets.showTextSheet(MainActivity.this, "恢复默认 USB 失败", out);
                    }
                });
            } catch (Exception e) {
                runOnUiThread(() -> UiSheets.showTextSheet(MainActivity.this, "恢复默认 USB 失败", e.getMessage()));
            }
        });
    }

    private LinearLayout buildWelcomeLayer() {
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setGravity(Gravity.CENTER);
        int h = Theme.dp(this, 22);
        box.setPadding(h, Theme.dp(this, 24), h, Theme.dp(this, 24));

        // Distinctive MinHarness geometric monogram emblem
        FrameLayout logoWrap = new FrameLayout(this);
        logoWrap.setBackground(Theme.rounded(this, Theme.SURFACE, Theme.HAIRLINE, 18));
        ImageView brandLogo = new ImageView(this);
        brandLogo.setImageResource(Theme.brandIconRes());
        int sp = Theme.dp(this, 12);
        brandLogo.setPadding(sp, sp, sp, sp);
        logoWrap.addView(brandLogo, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT
        ));
        box.addView(logoWrap, new LinearLayout.LayoutParams(Theme.dp(this, 58), Theme.dp(this, 58)));

        TextView greeting = new TextView(this);
        greeting.setText("今天想让手机做什么？");
        greeting.setTextColor(Theme.TEXT);
        greeting.setTextSize(TypedValue.COMPLEX_UNIT_SP, 23);
        greeting.setTypeface(Typeface.DEFAULT_BOLD);
        greeting.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams gLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        gLp.topMargin = Theme.dp(this, 18);
        box.addView(greeting, gLp);

        deviceSubtext = new TextView(this);
        deviceSubtext.setText("正在连接本机 Rust Root 引擎…");
        deviceSubtext.setTextColor(Theme.MUTED);
        deviceSubtext.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        deviceSubtext.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams sLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        sLp.topMargin = Theme.dp(this, 6);
        sLp.bottomMargin = Theme.dp(this, 28);
        box.addView(deviceSubtext, sLp);

        // 2x2 geek + everyday quick task cards
        String[][] cards = {
            {
                "真实电池寿命",
                "直读电量计与循环",
                "跨过厂商限制，直接探测内核电池电量计的真实满充容量、设计容量、循环次数、SOH 与当前电压温度，分析我这块电池的真实寿命"
            },
            {
                "定制调度模块",
                "按本机 SoC 生成 ZIP",
                "先探测本机 SoC、CPU 各丛集频点、GPU 与温控节点，然后针对我的硬件生成一份稳妥均衡的性能调度 KernelSU/Magisk 模块 ZIP（先只打包保存，不自动刷入）"
            },
            {
                "检查 KSU 模块",
                "查看 Zygisk 与模块",
                "检查我当前的 KernelSU 版本、已安装模块清单、Zygisk 与 LSPosed 状态，并总结当前环境与可优化项"
            },
            {
                "打开微信查消息",
                "读取最新未读聊天",
                "帮我打开微信，看看聊天列表里最新有哪些未读消息并总结"
            }
        };

        for (int r = 0; r < 2; r++) {
            LinearLayout row = new LinearLayout(this);
            row.setOrientation(LinearLayout.HORIZONTAL);
            for (int c = 0; c < 2; c++) {
                final String[] item = cards[r * 2 + c];
                LinearLayout card = new LinearLayout(this);
                card.setOrientation(LinearLayout.VERTICAL);
                card.setGravity(Gravity.CENTER_VERTICAL);
                card.setBackground(Theme.rounded(this, Theme.SURFACE, Theme.HAIRLINE, 18));
                int p = Theme.dp(this, 14);
                card.setPadding(p, Theme.dp(this, 13), p, Theme.dp(this, 13));
                card.setMinimumHeight(Theme.dp(this, 74));

                TextView t1 = new TextView(this);
                t1.setText(item[0]);
                t1.setTextColor(Theme.TEXT);
                t1.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
                t1.setTypeface(Typeface.DEFAULT_BOLD);
                card.addView(t1);

                TextView t2 = new TextView(this);
                t2.setText(item[1]);
                t2.setTextColor(Theme.MUTED);
                t2.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
                t2.setSingleLine(true);
                t2.setEllipsize(TextUtils.TruncateAt.END);
                LinearLayout.LayoutParams t2Lp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                t2Lp.topMargin = Theme.dp(this, 4);
                card.addView(t2, t2Lp);

                card.setOnClickListener(v -> {
                    if ("__OBSERVE__".equals(item[2])) {
                        runLiveObserveInChat();
                    } else {
                        sendTask(item[2]);
                    }
                });

                LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(
                    0, LinearLayout.LayoutParams.MATCH_PARENT, 1f
                );
                if (c == 1) cLp.leftMargin = Theme.dp(this, 10);
                row.addView(card, cLp);
            }
            LinearLayout.LayoutParams rLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            if (r == 1) rLp.topMargin = Theme.dp(this, 10);
            box.addView(row, rLp);
        }

        return box;
    }

    private View buildBottomComposer() {
        LinearLayout outer = new LinearLayout(this);
        outer.setOrientation(LinearLayout.VERTICAL);
        outer.setPadding(Theme.dp(this, 12), Theme.dp(this, 6), Theme.dp(this, 12), Theme.dp(this, 10));

        // Signature ChatGPT / Claude floating pill composer
        LinearLayout pill = new LinearLayout(this);
        pill.setOrientation(LinearLayout.VERTICAL);
        pill.setBackground(Theme.rounded(this, Theme.SURFACE, Theme.HAIRLINE, 26));
        pill.setPadding(Theme.dp(this, 16), Theme.dp(this, 10), Theme.dp(this, 10), Theme.dp(this, 8));

        composerInput = new EditText(this);
        composerInput.setHint("给 MinHarness 发消息，替你操作手机…");
        composerInput.setHintTextColor(Theme.MUTED);
        composerInput.setTextColor(Theme.TEXT);
        composerInput.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        composerInput.setBackground(null);
        composerInput.setMaxLines(4);
        composerInput.setPadding(0, Theme.dp(this, 4), Theme.dp(this, 6), Theme.dp(this, 8));
        composerInput.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int a, int b, int c) {}
            @Override public void onTextChanged(CharSequence s, int a, int b, int c) { updateSendButtonState(); }
            @Override public void afterTextChanged(Editable s) {}
        });
        pill.addView(composerInput);

        // Inner micro-toolbar inside the composer pill
        LinearLayout bar = new LinearLayout(this);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setGravity(Gravity.CENTER_VERTICAL);

        HorizontalScrollView chipScroll = new HorizontalScrollView(this);
        chipScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout chipRow = new LinearLayout(this);
        chipRow.setOrientation(LinearLayout.HORIZONTAL);
        chipRow.setGravity(Gravity.CENTER_VERTICAL);

        modeChip = Theme.pillChip(this, "安全模式", Theme.SURFACE_2, 0, Theme.TEXT_SOFT);
        modeChip.setOnClickListener(v -> openModelModeSheet());
        chipRow.addView(modeChip);

        thinkingChip = Theme.pillChip(this, "思考:深", Theme.SURFACE_2, Theme.BRAND, Theme.BRAND);
        thinkingChip.setOnClickListener(v -> openModelModeSheet());
        LinearLayout.LayoutParams tcLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        tcLp.leftMargin = Theme.dp(this, 6);
        chipRow.addView(thinkingChip, tcLp);

        skillChip = Theme.pillChip(this, "Skill", Theme.SURFACE_2, 0, Theme.TEXT_SOFT);
        skillChip.setOnClickListener(v -> openSkillsHub());
        LinearLayout.LayoutParams skLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        skLp.leftMargin = Theme.dp(this, 6);
        chipRow.addView(skillChip, skLp);

        kvmChip = Theme.pillChip(this, "⌨️ 物理KVM", Theme.SURFACE_2, 0, Theme.TEXT_SOFT);
        kvmChip.setOnClickListener(v -> openKvmSheet(false));
        LinearLayout.LayoutParams kvLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        kvLp.leftMargin = Theme.dp(this, 6);
        chipRow.addView(kvmChip, kvLp);

        overlayChip = Theme.pillChip(
            this,
            FloatingControlService.isIslandStyle(this) ? "灵动岛" : "悬浮控",
            Theme.SURFACE_2,
            0,
            Theme.MUTED
        );
        overlayChip.setOnClickListener(v -> toggleOverlay());
        LinearLayout.LayoutParams ocLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        ocLp.leftMargin = Theme.dp(this, 6);
        chipRow.addView(overlayChip, ocLp);

        chipScroll.addView(chipRow);
        LinearLayout.LayoutParams csLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        csLp.rightMargin = Theme.dp(this, 8);
        bar.addView(chipScroll, csLp);

        // Iconic circular white Send / Stop button
        sendBtnCircle = new FrameLayout(this);
        sendBtnCircle.setBackground(Theme.circle(Theme.SURFACE_2));
        sendBtnIcon = new ImageView(this);
        sendBtnIcon.setImageResource(R.drawable.ic_send);
        int ip = Theme.dp(this, 7);
        sendBtnIcon.setPadding(ip, ip, ip, ip);
        sendBtnCircle.addView(sendBtnIcon, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT
        ));
        sendBtnCircle.setOnClickListener(v -> {
            if (taskRunning) {
                stopCurrentTask();
            } else {
                String txt = composerInput.getText().toString().trim();
                if (!txt.isEmpty()) {
                    composerInput.setText("");
                    sendTask(txt);
                }
            }
        });
        bar.addView(sendBtnCircle, new LinearLayout.LayoutParams(Theme.dp(this, 36), Theme.dp(this, 36)));

        pill.addView(bar);
        outer.addView(pill);
        return outer;
    }

    private LinearLayout buildDrawerPanel() {
        LinearLayout panel = new LinearLayout(this);
        panel.setOrientation(LinearLayout.VERTICAL);
        panel.setBackgroundColor(Theme.DRAWER_BG);
        int pad = Theme.dp(this, 16);
        panel.setPadding(pad, pad, pad, pad);
        panel.setClickable(true);

        // New chat pill button
        TextView newBtn = new TextView(this);
        newBtn.setText("+  新建对话");
        newBtn.setTextColor(Theme.TEXT);
        newBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        newBtn.setTypeface(Typeface.DEFAULT_BOLD);
        newBtn.setBackground(Theme.rounded(this, Theme.SURFACE, Theme.HAIRLINE, 14));
        newBtn.setPadding(Theme.dp(this, 14), Theme.dp(this, 11), Theme.dp(this, 14), Theme.dp(this, 11));
        newBtn.setOnClickListener(v -> {
            closeDrawer();
            startNewChat();
        });
        panel.addView(newBtn);

        TextView histLabel = new TextView(this);
        histLabel.setText("最近任务");
        histLabel.setTextColor(Theme.MUTED);
        histLabel.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        LinearLayout.LayoutParams hlLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        hlLp.topMargin = Theme.dp(this, 18);
        hlLp.bottomMargin = Theme.dp(this, 8);
        panel.addView(histLabel, hlLp);

        ScrollView histScroll = new ScrollView(this);
        histScroll.setVerticalScrollBarEnabled(false);
        historyContainer = new LinearLayout(this);
        historyContainer.setOrientation(LinearLayout.VERTICAL);
        histScroll.addView(historyContainer);
        panel.addView(histScroll, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f
        ));

        // Footer divider
        View div = new View(this);
        div.setBackgroundColor(Theme.HAIRLINE);
        LinearLayout.LayoutParams divLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, Theme.dp(this, 1)
        );
        divLp.topMargin = Theme.dp(this, 10);
        divLp.bottomMargin = Theme.dp(this, 12);
        panel.addView(div, divLp);

        // Quick Skill Workshop entry in drawer
        TextView skillDrawerBtn = new TextView(this);
        skillDrawerBtn.setText("🌱  Skill 工坊与自主培养");
        skillDrawerBtn.setTextColor(Theme.TEXT);
        skillDrawerBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        skillDrawerBtn.setTypeface(Typeface.DEFAULT_BOLD);
        skillDrawerBtn.setBackground(Theme.rounded(this, Theme.SURFACE, Theme.HAIRLINE, 14));
        skillDrawerBtn.setPadding(Theme.dp(this, 14), Theme.dp(this, 11), Theme.dp(this, 14), Theme.dp(this, 11));
        skillDrawerBtn.setOnClickListener(v -> {
            closeDrawer();
            openSkillsHub();
        });
        LinearLayout.LayoutParams sdLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        sdLp.bottomMargin = Theme.dp(this, 8);
        panel.addView(skillDrawerBtn, sdLp);

        // Single clean Settings hub entry at drawer footer (all non-chat features live inside Settings)
        LinearLayout settingsEntry = new LinearLayout(this);
        settingsEntry.setOrientation(LinearLayout.HORIZONTAL);
        settingsEntry.setGravity(Gravity.CENTER_VERTICAL);
        settingsEntry.setBackground(Theme.rounded(this, Theme.SURFACE, Theme.HAIRLINE, 14));
        settingsEntry.setPadding(Theme.dp(this, 12), Theme.dp(this, 12), Theme.dp(this, 12), Theme.dp(this, 12));
        settingsEntry.setOnClickListener(v -> {
            closeDrawer();
            openSettingsHub();
        });

        ImageView gearIcon = new ImageView(this);
        gearIcon.setImageResource(R.drawable.ic_sliders);
        gearIcon.setColorFilter(Theme.ICON);
        LinearLayout.LayoutParams giLp = new LinearLayout.LayoutParams(Theme.dp(this, 18), Theme.dp(this, 18));
        giLp.rightMargin = Theme.dp(this, 10);
        settingsEntry.addView(gearIcon, giLp);

        TextView settingsLabel = new TextView(this);
        settingsLabel.setText("设置");
        settingsLabel.setTextColor(Theme.TEXT);
        settingsLabel.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14.5f);
        settingsLabel.setTypeface(Typeface.DEFAULT_BOLD);
        settingsEntry.addView(settingsLabel, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        drawerStatusDot = new View(this);
        drawerStatusDot.setBackground(Theme.circle(Theme.AMBER));
        LinearLayout.LayoutParams dLp = new LinearLayout.LayoutParams(Theme.dp(this, 7), Theme.dp(this, 7));
        dLp.rightMargin = Theme.dp(this, 6);
        settingsEntry.addView(drawerStatusDot, dLp);

        drawerStatusBadge = new TextView(this);
        drawerStatusBadge.setText("连接中");
        drawerStatusBadge.setTextColor(Theme.MUTED);
        drawerStatusBadge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        settingsEntry.addView(drawerStatusBadge);

        TextView chev = new TextView(this);
        chev.setText("›");
        chev.setTextColor(Theme.MUTED);
        chev.setTextSize(TypedValue.COMPLEX_UNIT_SP, 18);
        LinearLayout.LayoutParams chLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        chLp.leftMargin = Theme.dp(this, 8);
        settingsEntry.addView(chev, chLp);

        panel.addView(settingsEntry);

        return panel;
    }

    private void switchThemeMode(String mode) {
        if (mode.equals(Theme.getMode(this))) {
            return;
        }
        Theme.setMode(this, mode);
        if (FloatingControlService.isRunning) {
            Intent i = new Intent(this, FloatingControlService.class);
            i.setAction(FloatingControlService.ACTION_REFRESH_THEME);
            startService(i);
        }
        recreate();
    }

    private void openDrawer() {
        if (drawerOpen) return;
        drawerOpen = true;
        refreshHistoryList();
        drawerScrim.setVisibility(View.VISIBLE);
        drawerPanel.setVisibility(View.VISIBLE);
        ObjectAnimator.ofFloat(drawerScrim, "alpha", 0f, 1f).setDuration(200).start();
        ObjectAnimator anim = ObjectAnimator.ofFloat(drawerPanel, "translationX", -drawerWidthPx, 0f);
        anim.setDuration(220);
        anim.setInterpolator(new DecelerateInterpolator());
        anim.start();
    }

    private void closeDrawer() {
        if (!drawerOpen) return;
        drawerOpen = false;
        ObjectAnimator.ofFloat(drawerScrim, "alpha", 1f, 0f).setDuration(180).start();
        ObjectAnimator anim = ObjectAnimator.ofFloat(drawerPanel, "translationX", 0f, -drawerWidthPx);
        anim.setDuration(200);
        anim.setInterpolator(new DecelerateInterpolator());
        anim.addListener(new AnimatorListenerAdapter() {
            @Override public void onAnimationEnd(Animator animation) {
                if (!drawerOpen) {
                    drawerScrim.setVisibility(View.GONE);
                    drawerPanel.setVisibility(View.GONE);
                }
            }
        });
        anim.start();
    }

    private void startNewChat() {
        if (taskRunning) {
            toast("任务正在运行，请先点停止");
            return;
        }
        activeSessionId = null;
        activeTurn = null;
        lastPausedTurn = null;
        activeTurnHasEvents = false;
        pendingLaunchTask = null;
        appliedEventKeys.clear();
        chatContainer.removeAllViews();
        recycleTrackedBitmaps();
        chatScroll.setVisibility(View.GONE);
        welcomeScroll.setVisibility(View.VISIBLE);
    }

    private void showChatLayer() {
        if (welcomeScroll.getVisibility() == View.VISIBLE) {
            welcomeScroll.setVisibility(View.GONE);
            chatScroll.setVisibility(View.VISIBLE);
        }
    }

    private void scrollToBottom() {
        chatScroll.post(() -> chatScroll.fullScroll(View.FOCUS_DOWN));
    }

    // === Daemon & SSE ===

    private void requestNotifPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= 33) {
            if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS}, REQ_NOTIF);
            }
        }
    }

    private void bootDaemonAndConnect() {
        io.execute(() -> {
            try {
                if (!HarnessApi.isAlive()) {
                    updateEngineStatus(false, "正在拉起本机 Rust Root 引擎…");
                    DaemonManager.startDaemon(this);
                } else {
                    try {
                        JSONObject st = HarnessApi.getStatus();
                        boolean isRunning = st.optBoolean("running", false);
                        if (!isRunning && DaemonManager.isRunningDaemonOutdated(this, st)) {
                            updateEngineStatus(false, "检测到新版引擎，正在自动重启…");
                            DaemonManager.startDaemon(this);
                            HarnessEventHub.forceReconnect();
                        }
                    } catch (Exception ignored) {
                    }
                }
                syncDaemonState();
                initialBootDone = true;
                startSseListener();
            } catch (Exception e) {
                updateEngineStatus(false, "需要 KernelSU 授权 Root（点左上角菜单重启）");
            }
        });
    }

    private void restartDaemonClicked() {
        io.execute(() -> {
            try {
                updateEngineStatus(false, "正在重启引擎…");
                String msg = DaemonManager.startDaemon(this);
                HarnessEventHub.forceReconnect();
                syncDaemonState();
                runOnUiThread(() -> toast(msg));
            } catch (Exception e) {
                updateEngineStatus(false, "启动失败");
                runOnUiThread(() -> UiSheets.showTextSheet(this, "引擎启动失败", e.getMessage()));
            }
        });
    }

    private void syncDaemonState() {
        try {
            JSONObject status = HarnessApi.getStatus();
            JSONObject devResp = HarnessApi.getDevice();
            JSONObject dev = devResp.optJSONObject("device");
            try {
                JSONObject provResp = HarnessApi.listProviders();
                if (provResp.optJSONArray("providers") != null) {
                    cachedProviders = provResp.getJSONArray("providers");
                }
                cachedCodexAuthPath = provResp.optString("codex_auth_path", "");
            } catch (Exception ignored) {
            }
            try {
                cachedSkills = HarnessApi.listSkills();
            } catch (Exception ignored) {
            }
            daemonAlive = true;
            currentProviderId = status.optString("active_provider", currentProviderId);
            currentProviderName = status.optString("active_provider_name", currentProviderName);
            currentModel = status.optString("model", "deepseek-flash");
            currentThinking = status.optString("reasoning_effort", "high");
            currentMode = status.optString("mode", "safe_gui");
            kvmActive = status.optBoolean("kvm_active", false);
            kvmProfileSummary = status.optString("kvm_profile_summary", "");
            boolean hasKey = status.optBoolean("has_api_key", false);
            boolean running = status.optBoolean("running", false);
            String runningSid = status.optString("active_session_id", "");
            String lastSid = status.optString("last_session_id", "");

            String devLine = dev != null
                ? dev.optString("model") + " · Android " + dev.optString("android_version")
                    + (dev.optBoolean("is_root_available") ? " · Root 已就绪" : " · Shell 模式")
                    + (dev.optBoolean("dex_bridge_active") ? " · 高速桥接" : "")
                    + (hasKey ? "" : " · 未配置凭证")
                : "本机 Rust 引擎在线";

            updateEngineStatus(hasKey, devLine);
            runOnUiThread(() -> {
                refreshModelModePills();
                if (!taskLaunchInFlight) {
                    setTaskRunning(running);
                    // Re-hydrate active running session if UI reconnected/recreated mid-task or missed events
                    if (running && !runningSid.isEmpty() && !"null".equals(runningSid)) {
                        if (activeTurn == null || !runningSid.equals(activeSessionId) || !activeTurnHasEvents) {
                            activeSessionId = runningSid;
                            hydrateLiveSession(runningSid, true);
                        }
                    } else if (!running && activeTurn != null) {
                        // Task already finished while SSE was paused/reconnecting: reconcile from saved session events
                        String candidateSid = (activeSessionId != null && !activeSessionId.isEmpty() && !"null".equals(activeSessionId))
                            ? activeSessionId
                            : lastSid;
                        reconcileFinishedTurn(candidateSid, pendingLaunchTask);
                    }
                }
                JSONArray pending = status.optJSONArray("pending_approvals");
                if (pending != null && pending.length() > 0) {
                    JSONObject p = pending.optJSONObject(0);
                    if (p != null) {
                        if (activeTurn == null) {
                            showChatLayer();
                            activeTurn = appendAssistantTurn();
                            activeTurn.setRunningStatus("等待你确认敏感操作…");
                        }
                        activeTurn.showApproval(
                            p.optString("request_id"),
                            p.optInt("step"),
                            p.optString("reason"),
                            p.optString("risk", ""),
                            p.optJSONObject("action"),
                            p.optJSONArray("options"),
                            p.optString("scope_key", "")
                        );
                    }
                }
            });
        } catch (Exception e) {
            daemonAlive = false;
            updateEngineStatus(false, "引擎离线 · 打开左侧菜单点重启");
        }
    }

    private void hydrateLiveSession(String sessionId, boolean replaceStuckTurn) {
        io.execute(() -> {
            try {
                JSONArray events = HarnessApi.loadSessionEvents(sessionId);
                if (events.length() == 0) return;
                runOnUiThread(() -> {
                    if (!replaceStuckTurn && activeTurn != null) return;
                    if (replaceStuckTurn && activeTurn != null && activeTurnHasEvents && sessionId.equals(activeSessionId)) {
                        return;
                    }
                    activeSessionId = sessionId;
                    activeTurn = null;
                    lastPausedTurn = null;
                    activeTurnHasEvents = false;
                    appliedEventKeys.clear();
                    chatContainer.removeAllViews();
                    recycleTrackedBitmaps();
                    showChatLayer();
                    for (int i = 0; i < events.length(); i++) {
                        JSONObject ev = events.optJSONObject(i);
                        if (ev != null) applyEventToChat(ev, sessionId, true);
                    }
                    scrollToBottom();
                });
            } catch (Exception ignored) {
            }
        });
    }

    private void reconcileFinishedTurn(String candidateSid, String expectedTask) {
        io.execute(() -> {
            try {
                String sid = (candidateSid != null && !candidateSid.isEmpty() && !"null".equals(candidateSid))
                    ? candidateSid
                    : "";
                if (sid.isEmpty()) {
                    JSONArray sessions = HarnessApi.listSessions();
                    if (sessions.length() > 0) {
                        JSONObject latest = sessions.optJSONObject(0);
                        if (latest != null) {
                            String latestTask = latest.optString("task", "");
                            if (expectedTask == null || expectedTask.isEmpty() || expectedTask.equals(latestTask)) {
                                sid = latest.optString("session_id", "");
                            }
                        }
                    }
                }
                if (sid.isEmpty()) return;

                JSONArray events = HarnessApi.loadSessionEvents(sid);
                if (events.length() == 0) return;

                boolean matches = sid.equals(activeSessionId) || expectedTask == null || expectedTask.isEmpty();
                if (!matches) {
                    for (int i = 0; i < events.length(); i++) {
                        JSONObject ev = events.optJSONObject(i);
                        if (ev == null) continue;
                        String t = ev.optString("type");
                        if (("session_started".equals(t) || "turn_started".equals(t))
                            && expectedTask.equals(ev.optString("task", ""))) {
                            matches = true;
                            break;
                        }
                    }
                }
                if (!matches) return;

                final String finalSid = sid;
                runOnUiThread(() -> {
                    if (activeTurn == null) return;
                    activeSessionId = finalSid;
                    activeTurn = null;
                    lastPausedTurn = null;
                    activeTurnHasEvents = false;
                    pendingLaunchTask = null;
                    appliedEventKeys.clear();
                    chatContainer.removeAllViews();
                    recycleTrackedBitmaps();
                    showChatLayer();
                    for (int i = 0; i < events.length(); i++) {
                        JSONObject ev = events.optJSONObject(i);
                        if (ev != null) applyEventToChat(ev, finalSid, true);
                    }
                    setTaskRunning(false);
                    scrollToBottom();
                });
            } catch (Exception ignored) {
            }
        });
    }

    private void startSseListener() {
        if (sseListenerRegistered) return;
        sseListenerRegistered = true;
        HarnessEventHub.addListener(sseListener);
    }

    private void updateEngineStatus(boolean healthy, String subtitle) {
        runOnUiThread(() -> {
            int dotColor = healthy ? Theme.GREEN : (daemonAlive ? Theme.AMBER : Theme.RED);
            statusDot.setBackground(Theme.circle(dotColor));
            drawerStatusDot.setBackground(Theme.circle(dotColor));
            deviceSubtext.setText(subtitle);
            if (drawerStatusBadge != null) {
                drawerStatusBadge.setText(daemonAlive ? "在线" : "离线");
            }
        });
    }

    private String formatModelDisplay(String m) {
        if ("deepseek-flash".equals(m) || "deepseek-v4-flash".equals(m)) return "DeepSeek V4 Flash";
        if ("deepseek-v4-pro".equals(m)) return "DeepSeek V4 Pro";
        String shortProv = UiSheets.shortProviderLabel(currentProviderName);
        if (shortProv != null && !shortProv.isEmpty() && !m.toLowerCase().startsWith(shortProv.toLowerCase())) {
            return shortProv + " · " + m;
        }
        return m;
    }

    private String formatModeDisplay(String md) {
        if ("full_auto".equals(md)) return "全自动";
        if ("observe_only".equals(md)) return "只读";
        return "安全模式";
    }

    private String formatThinkingDisplay(String eff) {
        if ("off".equals(eff) || "none".equals(eff)) return "关闭思考";
        if ("low".equals(eff)) return "浅度思考";
        if ("max".equals(eff)) return "极限思考";
        return "深度思考";
    }

    private String formatThinkingChip(String eff) {
        if ("off".equals(eff) || "none".equals(eff)) return "思考:关";
        if ("low".equals(eff)) return "思考:浅";
        if ("max".equals(eff)) return "思考:极限";
        return "思考:深";
    }

    private void refreshModelModePills() {
        modelPillText.setText(formatModelDisplay(currentModel) + "  ▾");
        modeChip.setText(formatModeDisplay(currentMode));
        if (thinkingChip != null) {
            boolean isOff = "off".equals(currentThinking) || "none".equals(currentThinking);
            thinkingChip.setText(formatThinkingChip(currentThinking));
            thinkingChip.setTextColor(isOff ? Theme.MUTED : Theme.BRAND);
            thinkingChip.setBackground(Theme.rounded(
                this,
                isOff ? Theme.SURFACE_2 : Theme.GREEN_BG,
                isOff ? 0 : Theme.BRAND,
                99
            ));
        }
        if (skillChip != null) {
            boolean hasSel = selectedSkillId != null && !selectedSkillId.isEmpty();
            String label = hasSel
                ? ("🌱 " + (selectedSkillName != null ? selectedSkillName : selectedSkillId))
                : ("🌱 Skill" + (cachedSkills.length() > 0 ? ("·" + cachedSkills.length()) : ""));
            if (label.length() > 14) label = label.substring(0, 13) + "…";
            skillChip.setText(label);
            skillChip.setTextColor(hasSel ? Theme.BRAND : Theme.TEXT_SOFT);
            skillChip.setBackground(Theme.rounded(
                this,
                hasSel ? Theme.GREEN_BG : Theme.SURFACE_2,
                hasSel ? Theme.BRAND : 0,
                99
            ));
        }
        updateKvmIndicators();
    }

    private void updateSendButtonState() {
        if (taskRunning) {
            sendBtnCircle.setBackground(Theme.circle(Theme.RED));
            sendBtnIcon.setImageResource(R.drawable.ic_stop);
            sendBtnIcon.setColorFilter(Color.WHITE);
            sendBtnIcon.setAlpha(1f);
            return;
        }
        boolean hasText = composerInput.getText() != null && !composerInput.getText().toString().trim().isEmpty();
        sendBtnCircle.setBackground(Theme.circle(hasText ? Theme.PRIMARY_BTN : Theme.SURFACE_2));
        sendBtnIcon.setImageResource(R.drawable.ic_send);
        if (hasText) {
            sendBtnIcon.setColorFilter(Theme.PRIMARY_BTN_TEXT);
            sendBtnIcon.setAlpha(1f);
        } else {
            sendBtnIcon.setColorFilter(Theme.MUTED);
            sendBtnIcon.setAlpha(0.8f);
        }
    }

    private void setTaskRunning(boolean running) {
        taskRunning = running;
        updateSendButtonState();
    }

    // === Actions ===

    private void sendTask(String task) {
        sendTaskWithPractice(task, null, null);
    }

    private void sendTaskWithPractice(String task, String practiceSkillId) {
        sendTaskWithPractice(task, practiceSkillId, null);
    }

    private void sendTaskWithPractice(String task, String practiceSkillId, Integer overrideMaxSteps) {
        if (!daemonAlive) {
            toast("本机引擎未就绪，请打开左侧菜单点「重启」");
            return;
        }
        if (taskRunning) {
            toast("已有任务运行中");
            return;
        }
        if (lastPausedTurn != null) {
            lastPausedTurn.hideContinueCard();
            lastPausedTurn = null;
        }
        showChatLayer();
        appendUserBubble(task);
        activeTurn = appendAssistantTurn();
        activeTurnHasEvents = false;
        pendingLaunchTask = task;
        taskLaunchInFlight = true;
        final boolean useVDisplay = isVirtualDisplayMode();
        activeTurn.setRunningStatus(
            useVDisplay
                ? ("正在后台虚拟屏连接 " + UiSheets.shortProviderLabel(currentProviderName) + "…")
                : ("正在连接 " + UiSheets.shortProviderLabel(currentProviderName) + " 并感知屏幕…")
        );
        setTaskRunning(true);
        scrollToBottom();

        HarnessEventHub.ensureHealthy();

        // Auto-open floating control or Android 16 Live Updates service so user can watch/stop in other apps
        if (!FloatingControlService.isRunning
            && (Settings.canDrawOverlays(this)
                || (LiveUpdateNotifier.isSupported() && FloatingControlService.isLiveUpdatesEnabled(this)))) {
            startOverlayService();
        }

        final AssistantTurnView launchedTurn = activeTurn;
        final String continueSid = activeSessionId;
        final String chosenSkillId = selectedSkillId;
        io.execute(() -> {
            try {
                JSONObject r = HarnessApi.startTask(
                    task,
                    currentProviderId,
                    currentModel,
                    currentMode,
                    currentThinking,
                    continueSid,
                    chosenSkillId,
                    practiceSkillId,
                    overrideMaxSteps,
                    useVDisplay
                );
                taskLaunchInFlight = false;
                if (!r.optBoolean("ok", false)) {
                    String err = r.optString("error", "启动失败");
                    runOnUiThread(() -> {
                        setTaskRunning(false);
                        pendingLaunchTask = null;
                        if (activeTurn != null) {
                            activeTurn.finishError(err);
                            activeTurn = null;
                        }
                    });
                } else {
                    // Safety net: if SSE was momentarily reconnecting and missed initial events, reconcile automatically
                    chatScroll.postDelayed(() -> {
                        if (activeTurn == launchedTurn && !activeTurnHasEvents && !taskLaunchInFlight) {
                            HarnessEventHub.ensureHealthy();
                            io.execute(this::syncDaemonState);
                        }
                    }, 3500);
                }
            } catch (Exception e) {
                taskLaunchInFlight = false;
                runOnUiThread(() -> {
                    setTaskRunning(false);
                    pendingLaunchTask = null;
                    if (activeTurn != null) {
                        activeTurn.finishError("无法连接本机引擎：" + e.getMessage());
                        activeTurn = null;
                    }
                });
            }
        });
    }

    private void continuePausedSession(String sessionId, Integer overrideMaxSteps) {
        if (!daemonAlive) {
            toast("本机引擎未就绪，请打开左侧菜单点「重启」");
            return;
        }
        if (taskRunning) {
            toast("已有任务运行中");
            return;
        }
        if (sessionId != null && !sessionId.isEmpty() && !"null".equals(sessionId)) {
            activeSessionId = sessionId;
        }
        String prompt = (overrideMaxSteps != null && overrideMaxSteps == 0)
            ? "继续执行（不限步数），请接着当前进度完成未完成的任务"
            : "继续执行，请接着当前进度完成未完成的任务";
        sendTaskWithPractice(prompt, null, overrideMaxSteps);
    }

    private void stopCurrentTask() {
        io.execute(() -> {
            try {
                HarnessApi.stopTask();
                runOnUiThread(() -> toast("已发送急停"));
            } catch (Exception ignored) {
            }
        });
    }

    private void runLiveObserveInChat() {
        if (!daemonAlive) {
            toast("引擎未就绪");
            return;
        }
        showChatLayer();
        appendUserBubble("透视当前屏幕");
        AssistantTurnView turn = appendAssistantTurn();
        turn.setRunningStatus("正在抓取当前界面元素树与截图…");
        scrollToBottom();

        io.execute(() -> {
            try {
                JSONObject r = HarnessApi.observe();
                if (!r.optBoolean("ok", false)) {
                    runOnUiThread(() -> turn.finishError(r.optString("error", "抓取失败")));
                    return;
                }
                String b64 = r.optString("screenshot_b64", "");
                Bitmap bmp = null;
                if (!b64.isEmpty()) {
                    byte[] raw = Base64.decode(b64, Base64.DEFAULT);
                    BitmapFactory.Options opts = new BitmapFactory.Options();
                    opts.inSampleSize = 3;
                    bmp = BitmapFactory.decodeByteArray(raw, 0, raw.length, opts);
                }
                final Bitmap finalBmp = bmp;
                runOnUiThread(() -> {
                    turn.addStepRow("观察完成 · " + r.optString("foreground_package"), r.optInt("node_count") + " 个有效控件 · " + r.optLong("capture_ms") + "ms", r.optString("ui_text"));
                    if (finalBmp != null) turn.addScreenshot(finalBmp);
                    turn.finishSuccess("已捕获 `" + r.optString("foreground_package") + "` 当前屏幕，共提取 " + r.optInt("node_count") + " 个可交互/语义节点（耗时 " + r.optLong("capture_ms") + "ms，消耗 0 Token）。点上方步骤条可展开完整元素树。", 1, 0, 0);
                    scrollToBottom();
                });
            } catch (Exception e) {
                runOnUiThread(() -> turn.finishError(e.getMessage()));
            }
        });
    }

    private void openModelModeSheet() {
        io.execute(() -> {
            try {
                JSONObject provResp = HarnessApi.listProviders();
                if (provResp.optJSONArray("providers") != null) {
                    cachedProviders = provResp.getJSONArray("providers");
                }
                cachedCodexAuthPath = provResp.optString("codex_auth_path", "");
            } catch (Exception ignored) {
            }
            runOnUiThread(() -> UiSheets.showModelModeSheet(
                this,
                cachedProviders,
                currentProviderId,
                currentModel,
                currentThinking,
                currentMode,
                new UiSheets.ModelModeCallback() {
                    @Override
                    public void onSelected(String providerId, String model, String mode, String thinkingEffort) {
                        currentProviderId = providerId;
                        currentModel = model;
                        currentMode = mode;
                        currentThinking = thinkingEffort;
                        // Resolve display name from cache
                        for (int i = 0; i < cachedProviders.length(); i++) {
                            JSONObject p = cachedProviders.optJSONObject(i);
                            if (p != null && providerId.equals(p.optString("id"))) {
                                currentProviderName = p.optString("name", providerId);
                                break;
                            }
                        }
                        refreshModelModePills();
                        io.execute(() -> {
                            try {
                                HarnessApi.switchProvider(providerId, model, thinkingEffort);
                                HarnessApi.saveConfig(null, null, null, mode, null, null);
                                syncDaemonState();
                            } catch (Exception ignored) {
                            }
                        });
                    }

                    @Override
                    public void onThinkingChanged(String thinkingEffort) {
                        currentThinking = thinkingEffort;
                        refreshModelModePills();
                        io.execute(() -> {
                            try {
                                HarnessApi.saveConfig(null, null, null, null, null, null, null, null, thinkingEffort);
                            } catch (Exception ignored) {
                            }
                        });
                    }

                    @Override
                    public void onRefreshModels(String providerId, UiSheets.ModelsRefreshResult result) {
                        io.execute(() -> {
                            try {
                                JSONObject res = HarnessApi.fetchProviderModels(providerId);
                                if (res.optBoolean("ok", false) && res.optJSONArray("models") != null) {
                                    JSONArray models = res.getJSONArray("models");
                                    try {
                                        JSONObject provResp = HarnessApi.listProviders();
                                        if (provResp.optJSONArray("providers") != null) {
                                            cachedProviders = provResp.getJSONArray("providers");
                                            for (int i = 0; i < cachedProviders.length(); i++) {
                                                JSONObject p = cachedProviders.optJSONObject(i);
                                                if (p != null && providerId.equals(p.optString("id")) && p.optJSONArray("models") != null) {
                                                    models = p.getJSONArray("models");
                                                    break;
                                                }
                                            }
                                        }
                                    } catch (Exception ignored) {
                                    }
                                    final JSONArray finalModels = models;
                                    runOnUiThread(() -> {
                                        result.onSuccess(finalModels);
                                        toast("已同步 " + finalModels.length() + " 个最新模型");
                                    });
                                } else {
                                    String err = res.optString("error", "拉取失败");
                                    runOnUiThread(() -> {
                                        result.onError(err);
                                        toast("刷新失败: " + err);
                                    });
                                }
                            } catch (Exception e) {
                                String err = e.getMessage() != null ? e.getMessage() : "网络或接口异常";
                                runOnUiThread(() -> {
                                    result.onError(err);
                                    toast("刷新失败: " + err);
                                });
                            }
                        });
                    }

                    @Override
                    public void onOpenProviderManager() {
                        openProviderManager();
                    }

                    @Override
                    public void onOpenFullSettings() {
                        openFullSettings();
                    }
                }
            ));
        });
    }

    private void openProviderManager() {
        io.execute(() -> {
            try {
                JSONObject r = HarnessApi.listProviders();
                if (r.optJSONArray("providers") != null) {
                    cachedProviders = r.getJSONArray("providers");
                }
                cachedCodexAuthPath = r.optString("codex_auth_path", "");
            } catch (Exception ignored) {
            }
            runOnUiThread(() -> FeatureSheets.showProviderManagerSheet(
                this,
                cachedProviders,
                currentProviderId,
                cachedCodexAuthPath,
                new FeatureSheets.ProviderManagerCallback() {
                    @Override
                    public void onEditProvider(JSONObject provider) {
                        openProviderEditor(provider);
                    }

                    @Override
                    public void onAddCustomProvider() {
                        openProviderEditor(null);
                    }

                    @Override
                    public void onImportCodexAuto() {
                        io.execute(() -> {
                            try {
                                JSONObject res = HarnessApi.importCodexAuth(null, null, true);
                                if (res.optBoolean("ok", false)) {
                                    syncDaemonState();
                                    int fetched = res.optInt("auto_fetched_models", 0);
                                    String extra = fetched > 0 ? ("（已自动同步 " + fetched + " 个最新可用模型）") : "";
                                    runOnUiThread(() -> toast("已导入本机 Codex OAuth 并切换！" + extra));
                                } else {
                                    runOnUiThread(() -> toast("导入失败: " + res.optString("error")));
                                }
                            } catch (Exception e) {
                                runOnUiThread(() -> toast("导入失败: " + e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onImportCodexRaw(String rawJson) {
                        io.execute(() -> {
                            try {
                                JSONObject res = HarnessApi.importCodexAuth(rawJson, null, true);
                                if (res.optBoolean("ok", false)) {
                                    syncDaemonState();
                                    int fetched = res.optInt("auto_fetched_models", 0);
                                    String extra = fetched > 0 ? ("（已自动同步 " + fetched + " 个最新可用模型）") : "";
                                    runOnUiThread(() -> toast("Codex 凭证导入成功并已切换！" + extra));
                                } else {
                                    runOnUiThread(() -> toast("导入失败: " + res.optString("error")));
                                }
                            } catch (Exception e) {
                                runOnUiThread(() -> toast("导入失败: " + e.getMessage()));
                            }
                        });
                    }
                }
            ));
        });
    }

    private void openProviderEditor(JSONObject providerOrNull) {
        FeatureSheets.showProviderEditSheet(this, providerOrNull, new FeatureSheets.ProviderEditCallback() {
            @Override
            public void onSave(JSONObject payload, boolean setActive) {
                io.execute(() -> {
                    try {
                        JSONObject res = HarnessApi.saveProvider(payload);
                        if (res.optBoolean("ok", false)) {
                            syncDaemonState();
                            int fetched = res.optInt("auto_fetched_models", 0);
                            String extra = fetched > 0 ? ("（已自动同步 " + fetched + " 个最新可用模型）") : "";
                            runOnUiThread(() -> toast((setActive ? "已保存并切换 AI 接入" : "AI 接入已保存") + extra));
                        } else {
                            runOnUiThread(() -> toast("保存失败: " + res.optString("error")));
                        }
                    } catch (Exception e) {
                        runOnUiThread(() -> toast("保存失败: " + e.getMessage()));
                    }
                });
            }

            @Override
            public void onFetchModels(String providerId, JSONObject formOverrides, EditText modelsEt) {
                toast("正在在线拉取模型列表…");
                io.execute(() -> {
                    try {
                        JSONObject res = HarnessApi.fetchProviderModels(providerId, formOverrides);
                        if (res.optBoolean("ok", false) && res.optJSONArray("models") != null) {
                            JSONArray arr = res.getJSONArray("models");
                            StringBuilder sb = new StringBuilder();
                            for (int i = 0; i < arr.length(); i++) {
                                if (i > 0) sb.append(", ");
                                sb.append(arr.optString(i));
                            }
                            syncDaemonState();
                            runOnUiThread(() -> {
                                modelsEt.setText(sb.toString());
                                toast("成功拉取 " + arr.length() + " 个模型");
                            });
                        } else {
                            runOnUiThread(() -> toast("拉取失败: " + res.optString("error")));
                        }
                    } catch (Exception e) {
                        runOnUiThread(() -> toast("拉取失败: " + e.getMessage()));
                    }
                });
            }

            @Override
            public void onResetModels(String providerId, EditText defModelEt, EditText modelsEt) {
                io.execute(() -> {
                    try {
                        JSONObject res = HarnessApi.resetProviderModels(providerId);
                        if (res.optBoolean("ok", false) && res.optJSONArray("models") != null) {
                            JSONArray arr = res.getJSONArray("models");
                            String defModel = res.optString("default_model", "");
                            StringBuilder sb = new StringBuilder();
                            for (int i = 0; i < arr.length(); i++) {
                                if (i > 0) sb.append(", ");
                                sb.append(arr.optString(i));
                            }
                            syncDaemonState();
                            runOnUiThread(() -> {
                                if (!defModel.isEmpty()) defModelEt.setText(defModel);
                                modelsEt.setText(sb.toString());
                                toast("已恢复内置最新模型预设（共 " + arr.length() + " 个）");
                            });
                        } else {
                            runOnUiThread(() -> toast("恢复预设失败: " + res.optString("error")));
                        }
                    } catch (Exception e) {
                        runOnUiThread(() -> toast("恢复预设失败: " + e.getMessage()));
                    }
                });
            }

            @Override
            public void onDelete(String providerId) {
                io.execute(() -> {
                    try {
                        JSONObject res = HarnessApi.deleteProvider(providerId);
                        if (res.optBoolean("ok", false)) {
                            syncDaemonState();
                            runOnUiThread(() -> toast("已删除 AI 接入"));
                        } else {
                            runOnUiThread(() -> toast("删除失败: " + res.optString("error")));
                        }
                    } catch (Exception e) {
                        runOnUiThread(() -> toast("删除失败: " + e.getMessage()));
                    }
                });
            }
        });
    }

    private void openSkillsHub() {
        io.execute(() -> {
            try {
                cachedSkills = HarnessApi.listSkills();
            } catch (Exception ignored) {
            }
            runOnUiThread(() -> {
                refreshModelModePills();
                FeatureSheets.showSkillsHubSheet(this, cachedSkills, selectedSkillId, new FeatureSheets.SkillsHubCallback() {
                    @Override
                    public void onSelectSkillForChat(String skillId, String skillName) {
                        selectedSkillId = skillId;
                        selectedSkillName = skillName;
                        refreshModelModePills();
                        toast(skillId != null ? ("已选用技能：" + skillName) : "已恢复自动匹配 Skill");
                    }

                    @Override
                    public void onOpenSkillDetail(String skillId) {
                        openSkillDetail(skillId);
                    }

                    @Override
                    public void onOpenCultivateNew() {
                        openSkillCultivate(null);
                    }

                    @Override
                    public void onOpenManualEditor(JSONObject existingOrNull, String instOrNull) {
                        openSkillEditor(existingOrNull, instOrNull);
                    }

                    @Override
                    public void onImportSkillMd(String rawMd) {
                        io.execute(() -> {
                            try {
                                JSONObject res = HarnessApi.importSkillMd(rawMd, null);
                                if (res.optBoolean("ok", false)) {
                                    cachedSkills = HarnessApi.listSkills();
                                    runOnUiThread(() -> {
                                        refreshModelModePills();
                                        toast("导入 SKILL.md 成功！");
                                    });
                                } else {
                                    runOnUiThread(() -> toast("导入失败: " + res.optString("error")));
                                }
                            } catch (Exception e) {
                                runOnUiThread(() -> toast("导入失败: " + e.getMessage()));
                            }
                        });
                    }
                });
            });
        });
    }

    private void openSkillDetail(String skillId) {
        io.execute(() -> {
            try {
                JSONObject res = HarnessApi.getSkill(skillId);
                if (!res.optBoolean("ok", false)) {
                    runOnUiThread(() -> toast("加载 Skill 失败: " + res.optString("error")));
                    return;
                }
                JSONObject meta = res.getJSONObject("skill");
                String inst = res.optString("instructions", "");
                String md = res.optString("skill_md", "");
                runOnUiThread(() -> FeatureSheets.showSkillDetailSheet(this, meta, inst, md, new FeatureSheets.SkillDetailCallback() {
                    @Override
                    public void onPracticeSkill(String sid, String sname) {
                        startNewChat();
                        sendTaskWithPractice("按照技能「" + sname + "」执行一次实战演练验证", sid);
                    }

                    @Override
                    public void onEvolveWithFeedback(String sid, String feedback) {
                        toast("🌱 AI 正在吸收反馈并进化此 Skill…");
                        io.execute(() -> {
                            try {
                                JSONObject req = new JSONObject();
                                req.put("target_skill_id", sid);
                                req.put("goal", feedback);
                                JSONObject r = HarnessApi.cultivateSkill(req);
                                if (r.optBoolean("ok", false)) {
                                    cachedSkills = HarnessApi.listSkills();
                                    JSONObject sk = r.optJSONObject("skill");
                                    runOnUiThread(() -> {
                                        refreshModelModePills();
                                        toast("已进化至 v" + (sk != null ? sk.optInt("version", 2) : 2) + "！");
                                        openSkillDetail(sid);
                                    });
                                } else {
                                    runOnUiThread(() -> toast("进化失败: " + r.optString("error")));
                                }
                            } catch (Exception e) {
                                runOnUiThread(() -> toast("进化失败: " + e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onEditSkill(JSONObject skillMeta, String instructions) {
                        openSkillEditor(skillMeta, instructions);
                    }

                    @Override
                    public void onToggleEnabled(String sid, boolean enabled) {
                        io.execute(() -> {
                            try {
                                HarnessApi.toggleSkill(sid, enabled);
                                cachedSkills = HarnessApi.listSkills();
                                runOnUiThread(() -> {
                                    refreshModelModePills();
                                    toast(enabled ? "已启用 Skill" : "已停用 Skill");
                                });
                            } catch (Exception e) {
                                runOnUiThread(() -> toast("操作失败: " + e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onDeleteSkill(String sid) {
                        io.execute(() -> {
                            try {
                                HarnessApi.deleteSkill(sid);
                                cachedSkills = HarnessApi.listSkills();
                                if (sid.equals(selectedSkillId)) {
                                    selectedSkillId = null;
                                    selectedSkillName = null;
                                }
                                runOnUiThread(() -> {
                                    refreshModelModePills();
                                    toast("已删除 Skill");
                                });
                            } catch (Exception e) {
                                runOnUiThread(() -> toast("删除失败: " + e.getMessage()));
                            }
                        });
                    }
                }));
            } catch (Exception e) {
                runOnUiThread(() -> toast("加载失败: " + e.getMessage()));
            }
        });
    }

    private void openSkillCultivate(String preselectedSessionId) {
        io.execute(() -> {
            try {
                cachedSkills = HarnessApi.listSkills();
            } catch (Exception ignored) {
            }
            runOnUiThread(() -> FeatureSheets.showSkillCultivateSheet(
                this,
                preselectedSessionId,
                cachedSkills,
                (sessionIdOrNull, targetSkillIdOrNull, goal, feedback) -> {
                    toast("🌱 AI 正在培养 Skill，请稍候…");
                    io.execute(() -> {
                        try {
                            JSONObject req = new JSONObject();
                            if (sessionIdOrNull != null && !sessionIdOrNull.isEmpty()) req.put("session_id", sessionIdOrNull);
                            if (targetSkillIdOrNull != null && !targetSkillIdOrNull.isEmpty()) req.put("target_skill_id", targetSkillIdOrNull);
                            if (goal != null && !goal.isEmpty()) req.put("goal", goal);
                            if (feedback != null && !feedback.isEmpty()) req.put("feedback", feedback);
                            JSONObject res = HarnessApi.cultivateSkill(req);
                            if (res.optBoolean("ok", false)) {
                                cachedSkills = HarnessApi.listSkills();
                                JSONObject sk = res.optJSONObject("skill");
                                String newId = sk != null ? sk.optString("id") : "";
                                String newName = sk != null ? sk.optString("name", newId) : "Skill";
                                runOnUiThread(() -> {
                                    refreshModelModePills();
                                    toast("🌱 培育成功：「" + newName + "」");
                                    if (!newId.isEmpty()) openSkillDetail(newId);
                                });
                            } else {
                                runOnUiThread(() -> toast("培育失败: " + res.optString("error")));
                            }
                        } catch (Exception e) {
                            runOnUiThread(() -> toast("培育失败: " + e.getMessage()));
                        }
                    });
                }
            ));
        });
    }

    private void openSkillEditor(JSONObject existingMetaOrNull, String existingInstructionsOrNull) {
        FeatureSheets.showSkillEditorSheet(this, existingMetaOrNull, existingInstructionsOrNull, payload -> {
            io.execute(() -> {
                try {
                    JSONObject res = HarnessApi.saveSkill(payload);
                    if (res.optBoolean("ok", false)) {
                        cachedSkills = HarnessApi.listSkills();
                        runOnUiThread(() -> {
                            refreshModelModePills();
                            toast("Skill 已保存");
                        });
                    } else {
                        runOnUiThread(() -> toast("保存失败: " + res.optString("error")));
                    }
                } catch (Exception e) {
                    runOnUiThread(() -> toast("保存失败: " + e.getMessage()));
                }
            });
        });
    }

    private void openSettingsHub() {
        io.execute(() -> {
            JSONObject cur = new JSONObject();
            try {
                JSONObject r = HarnessApi.getConfig();
                if (r.optJSONObject("config") != null) cur = r.getJSONObject("config");
                cachedSkills = HarnessApi.listSkills();
            } catch (Exception ignored) {
            }
            final JSONObject cfg = cur;
            runOnUiThread(() -> {
                UiSheets.SettingsHubState st = new UiSheets.SettingsHubState();
                st.providerName = currentProviderName;
                st.modelLabel = formatModelDisplay(cfg.optString("model", currentModel));
                st.thinkingLabel = formatThinkingDisplay(cfg.optString("reasoning_effort", currentThinking));
                st.modeLabel = formatModeDisplay(cfg.optString("mode", currentMode));
                String keyPrev = cfg.optString("api_key_preview", "");
                st.apiKeySummary = keyPrev.isEmpty() ? "未配置凭证" : "已配置 " + keyPrev;
                int curMaxSteps = cfg.has("max_steps") ? cfg.optInt("max_steps", 40) : 40;
                st.maxStepsLabel = curMaxSteps <= 0 ? "无限制" : (curMaxSteps + " 步");
                st.skillsCount = cachedSkills.length();
                st.skillsEnabled = cfg.optBoolean("enable_skills", true);
                st.daemonAlive = daemonAlive;
                st.overlayRunning = FloatingControlService.isRunning;
                st.overlayStyle = FloatingControlService.getOverlayStyle(this);
                st.liveUpdatesEnabled = FloatingControlService.isLiveUpdatesEnabled(this);
                st.liveUpdatesSupported = LiveUpdateNotifier.isSupported();
                st.liveUpdatesGranted = LiveUpdateNotifier.canPostPromoted(this);
                st.geekToolsEnabled = cfg.optBoolean("include_shell_tool", true);
                st.visionEnabled = cfg.optBoolean("enable_vision", false);
                st.volumeKillswitchEnabled = cfg.optBoolean("enable_volume_killswitch", true);
                st.virtualDisplayMode = isVirtualDisplayMode();
                st.serverBindAddr = DaemonManager.getBindAddr(this);

                UiSheets.showSettingsHub(this, st, new UiSheets.SettingsHubCallback() {
                    @Override
                    public void onOpenProviderManager() {
                        openProviderManager();
                    }

                    @Override
                    public void onOpenSkillsHub() {
                        openSkillsHub();
                    }

                    @Override
                    public void onToggleSkills(boolean enabled) {
                        io.execute(() -> {
                            try {
                                HarnessApi.saveConfig(null, null, null, null, null, null, null, null, null, null, null, null, enabled);
                                runOnUiThread(() -> toast(enabled ? "已开启 Skill 技能库" : "已关闭 Skill 技能库"));
                            } catch (Exception e) {
                                runOnUiThread(() -> toast("保存失败: " + e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onOpenApiSettings() {
                        openFullSettings();
                    }

                    @Override
                    public void onOpenModelMode() {
                        openModelModeSheet();
                    }

                    @Override
                    public void onToggleGeekTools(boolean enabled) {
                        io.execute(() -> {
                            try {
                                HarnessApi.saveConfig(null, null, null, null, null, null, enabled, null);
                                runOnUiThread(() -> toast(enabled ? "已开启 Root 极客工具链" : "已关闭 Root 极客工具链"));
                            } catch (Exception e) {
                                runOnUiThread(() -> toast("保存失败: " + e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onToggleVision(boolean enabled) {
                        io.execute(() -> {
                            try {
                                HarnessApi.saveConfig(null, null, null, null, null, null, null, null, null, enabled, null, null);
                                runOnUiThread(() -> toast(enabled ? "已开启按需视觉兜底" : "已关闭视觉兜底"));
                            } catch (Exception e) {
                                runOnUiThread(() -> toast("保存失败: " + e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onToggleVolumeKillswitch(boolean enabled) {
                        io.execute(() -> {
                            try {
                                HarnessApi.saveConfig(null, null, null, null, null, null, null, enabled);
                                runOnUiThread(() -> toast(enabled ? "已开启音量键物理急停" : "已关闭音量键物理急停"));
                            } catch (Exception e) {
                                runOnUiThread(() -> toast("保存失败: " + e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onToggleVirtualDisplayMode(boolean enabled) {
                        setVirtualDisplayMode(enabled);
                        toast(enabled ? "已开启后台虚拟屏无感执行" : "已切回常规前台执行");
                    }

                    @Override
                    public void onOpenVirtualDisplayManager() {
                        openVirtualDisplaySheet();
                    }

                    @Override
                    public void onOpenForensics() {
                        openForensicsSheet();
                    }

                    @Override
                    public void onOpenMcpAndSdk() {
                        openMcpAndSdkSheet();
                    }

                    @Override
                    public void onOpenServerPortSettings() {
                        openServerPortSheet();
                    }

                    @Override
                    public void onOpenKvm() {
                        openKvmSheet(false);
                    }

                    @Override
                    public void onOpenPilot() {
                        openPilotSheet();
                    }

                    @Override
                    public void onThemeSelected(String themeMode) {
                        switchThemeMode(themeMode);
                    }

                    @Override
                    public void onToggleOverlay() {
                        toggleOverlay();
                    }

                    @Override
                    public void onOverlayStyleSelected(String style) {
                        FloatingControlService.setOverlayStyle(MainActivity.this, style);
                        syncOverlayIndicators();
                        boolean isIsland = FloatingControlService.STYLE_ISLAND.equals(style);
                        if (FloatingControlService.isRunning) {
                            Intent i = new Intent(MainActivity.this, FloatingControlService.class);
                            i.setAction(FloatingControlService.ACTION_REFRESH_CONFIG);
                            startService(i);
                            toast(isIsland ? "已切换为顶部灵动岛" : "已切换为悬浮胶囊");
                        } else {
                            toast(isIsland ? "已设为顶部灵动岛，开启悬浮控制后生效" : "已设为悬浮胶囊，开启悬浮控制后生效");
                        }
                    }

                    @Override
                    public void onToggleLiveUpdates(boolean enabled) {
                        FloatingControlService.setLiveUpdatesEnabled(MainActivity.this, enabled);
                        if (FloatingControlService.isRunning) {
                            Intent i = new Intent(MainActivity.this, FloatingControlService.class);
                            i.setAction(FloatingControlService.ACTION_REFRESH_CONFIG);
                            startService(i);
                        }
                        if (enabled && LiveUpdateNotifier.isSupported() && !LiveUpdateNotifier.canPostPromoted(MainActivity.this)) {
                            toast("已开启，请在系统设置中允许「实时更新」通知");
                            LiveUpdateNotifier.openPromotionSettings(MainActivity.this);
                        } else {
                            toast(enabled ? "已开启 Android 16 系统实况胶囊" : "已关闭系统实况胶囊");
                        }
                    }

                    @Override
                    public void onOpenLiveUpdatesPermission() {
                        LiveUpdateNotifier.openPromotionSettings(MainActivity.this);
                    }

                    @Override
                    public void onRestartDaemon() {
                        restartDaemonClicked();
                    }

                    @Override
                    public void onOpenLogs() {
                        openLogsSheet();
                    }

                    @Override
                    public void onRunObserve() {
                        runLiveObserveInChat();
                    }

                    @Override
                    public void onOpenAbout() {
                        openAboutSheet();
                    }
                });
            });
        });
    }

    private void openAboutSheet() {
        io.execute(() -> {
            UiSheets.AboutInfo info = new UiSheets.AboutInfo();
            info.packageName = getPackageName();
            try {
                android.content.pm.PackageInfo pi = getPackageManager().getPackageInfo(getPackageName(), 0);
                long verCode = Build.VERSION.SDK_INT >= 28 ? pi.getLongVersionCode() : pi.versionCode;
                info.appVersion = pi.versionName + " (" + verCode + ")";
            } catch (Exception e) {
                info.appVersion = "0.4.0";
            }

            String manufacturer = Build.MANUFACTURER != null ? Build.MANUFACTURER : "";
            String model = Build.MODEL != null ? Build.MODEL : "Android";
            info.deviceModel = model.toLowerCase().startsWith(manufacturer.toLowerCase())
                ? model
                : (manufacturer + " " + model).trim();
            info.androidVersion = "Android " + Build.VERSION.RELEASE + " (SDK " + Build.VERSION.SDK_INT + ")";
            info.abi = (Build.SUPPORTED_ABIS != null && Build.SUPPORTED_ABIS.length > 0)
                ? Build.SUPPORTED_ABIS[0]
                : "arm64-v8a";
            android.util.DisplayMetrics dm = getResources().getDisplayMetrics();
            info.screenResolution = dm.widthPixels + " × " + dm.heightPixels;
            info.kernelVersion = System.getProperty("os.version", "unknown");
            String bindAddr = DaemonManager.getBindAddr(this);
            info.daemonStatus = daemonAlive ? ("在线 (" + bindAddr + ")") : "离线";
            info.rootStatus = "检测中 / 未连接引擎";
            info.bridgeStatus = "按需启动（Shell 自动回退）";

            try {
                JSONObject devResp = HarnessApi.getDevice();
                JSONObject dev = devResp.optJSONObject("device");
                if (dev != null) {
                    String m = dev.optString("model", "");
                    if (!m.isEmpty()) info.deviceModel = m;
                    String av = dev.optString("android_version", "");
                    int sdk = dev.optInt("sdk_int", Build.VERSION.SDK_INT);
                    if (!av.isEmpty()) info.androidVersion = "Android " + av + " (SDK " + sdk + ")";
                    String a = dev.optString("abi", "");
                    if (!a.isEmpty()) info.abi = a;
                    JSONObject sc = dev.optJSONObject("screen");
                    if (sc != null && sc.optInt("width") > 0 && sc.optInt("height") > 0) {
                        info.screenResolution = sc.optInt("width") + " × " + sc.optInt("height");
                    }
                    info.rootStatus = dev.optBoolean("is_root_available", false)
                        ? "Root 已就绪 (uid=0)"
                        : "Shell 模式（未授权 Root）";
                    info.bridgeStatus = dev.optBoolean("dex_bridge_active", false)
                        ? "常驻 DEX 高速桥接已连接"
                        : "按需启动（Shell 自动回退）";
                    info.daemonStatus = "在线 (" + dev.optString("transport", "local") + " · " + bindAddr + ")";
                }
            } catch (Exception ignored) {
            }

            runOnUiThread(() -> UiSheets.showAboutSheet(this, info));
        });
    }

    private void openFullSettings() {
        io.execute(() -> {
            JSONObject cur = new JSONObject();
            try {
                JSONObject r = HarnessApi.getConfig();
                if (r.optJSONObject("config") != null) cur = r.getJSONObject("config");
            } catch (Exception ignored) {
            }
            final JSONObject cfg = cur;
            runOnUiThread(() -> UiSheets.showSettingsSheet(this, cfg, (url, model, key, maxSteps, capSs, ghProxy, dialect) -> {
                io.execute(() -> {
                    try {
                        JSONObject res = HarnessApi.saveConfig(
                            url, model, key, currentMode, maxSteps, capSs,
                            null, null, null, null, ghProxy, dialect
                        );
                        if (res.optBoolean("ok", false)) {
                            syncDaemonState();
                            runOnUiThread(() -> {
                                if (FloatingControlService.isRunning) {
                                    Intent i = new Intent(MainActivity.this, FloatingControlService.class);
                                    i.setAction(FloatingControlService.ACTION_REFRESH_CONFIG);
                                    startService(i);
                                }
                                toast("配置已保存");
                            });
                        } else {
                            runOnUiThread(() -> toast("保存失败: " + res.optString("error")));
                        }
                    } catch (Exception e) {
                        runOnUiThread(() -> toast("保存失败: " + e.getMessage()));
                    }
                });
            }));
        });
    }

    private void openLogsSheet() {
        io.execute(() -> {
            String log = DaemonManager.readLogTail(this, 6000);
            runOnUiThread(() -> UiSheets.showTextSheet(this, "Rust 引擎日志", log));
        });
    }

    private boolean isVirtualDisplayMode() {
        return getSharedPreferences("minharness_ui", MODE_PRIVATE)
            .getBoolean("virtual_display_mode", false);
    }

    private void setVirtualDisplayMode(boolean enabled) {
        getSharedPreferences("minharness_ui", MODE_PRIVATE)
            .edit()
            .putBoolean("virtual_display_mode", enabled)
            .apply();
    }

    private void openVirtualDisplaySheet() {
        io.execute(() -> {
            try {
                JSONObject st = HarnessApi.getVirtualDisplay();
                Bitmap preview = st.optBoolean("active", false)
                    ? HarnessApi.fetchVirtualDisplayScreenshot()
                    : null;
                runOnUiThread(() -> UiSheets.showVirtualDisplaySheet(this, st, preview, op -> {
                    if ("refresh".equals(op)) {
                        openVirtualDisplaySheet();
                        return;
                    }
                    io.execute(() -> {
                        try {
                            JSONObject res = HarnessApi.controlVirtualDisplay(op, null, null, null);
                            runOnUiThread(() -> {
                                toast("虚拟屏操作 " + op + " 完成");
                                if (res.optBoolean("ok", false)) {
                                    openVirtualDisplaySheet();
                                }
                            });
                        } catch (Exception e) {
                            runOnUiThread(() -> toast("虚拟屏操作失败: " + e.getMessage()));
                        }
                    });
                }));
            } catch (Exception e) {
                runOnUiThread(() -> toast("查询虚拟屏失败: " + e.getMessage()));
            }
        });
    }

    private void openForensicsSheet() {
        toast("正在采样 3 秒功耗、唤醒与帧率数据…");
        io.execute(() -> {
            try {
                JSONObject res = HarnessApi.runForensics("all", null, 3);
                String text = res.optBoolean("ok", false)
                    ? res.optString("report", "(empty)")
                    : ("诊断失败: " + res.optString("error", "unknown"));
                runOnUiThread(() -> UiSheets.showTextSheet(this, "功耗 · 唤醒 · 帧率法医诊断", text));
            } catch (Exception e) {
                runOnUiThread(() -> UiSheets.showTextSheet(this, "诊断失败", e.getMessage()));
            }
        });
    }

    private void openMcpAndSdkSheet() {
        io.execute(() -> {
            StringBuilder sb = new StringBuilder();
            try {
                JSONObject dev = HarnessApi.getDevStatus();
                sb.append("=== 本机原生编译链 & LSPosed SDK ===\n");
                sb.append("sdk_dir: ").append(dev.optString("sdk_dir", "/data/local/tmp/mh-sdk")).append("\n");
                sb.append("核心工具链 (aapt2/ecj/d8/apksigner): ").append(dev.optBoolean("ready", false) ? "已就绪" : "缺失").append("\n");
                sb.append("Xposed API 82 (compileOnly LSPosed): ").append(dev.optBoolean("xposed_ready", false) ? "已就绪" : "缺失").append("\n");
                JSONArray projs = dev.optJSONArray("projects");
                sb.append("已有工程数: ").append(projs != null ? projs.length() : 0).append("\n\n");
            } catch (Exception e) {
                sb.append("SDK 状态查询失败: ").append(e.getMessage()).append("\n\n");
            }
            try {
                JSONObject mcp = HarnessApi.getMcpInfo();
                sb.append("=== 标准 MCP Server 接入指南 ===\n");
                sb.append("协议版本: ").append(mcp.optString("protocol_version", "2024-11-05")).append("\n");
                sb.append("HTTP Endpoint: ").append(mcp.optString("endpoint")).append("\n");
                sb.append("ADB 端口转发: ").append(mcp.optString("adb_forward_cmd")).append("\n");
                sb.append("工具数: ").append(mcp.optInt("tools_count", 10)).append("\n\n");
                sb.append("可直接粘贴到 Cursor / Claude Code / Antigravity 的配置:\n");
                JSONObject cfg = mcp.optJSONObject("client_config");
                sb.append(cfg != null ? cfg.toString(2) : "{}").append("\n");
            } catch (Exception e) {
                sb.append("MCP 信息查询失败: ").append(e.getMessage()).append("\n");
            }
            final String out = sb.toString();
            runOnUiThread(() -> UiSheets.showTextSheet(this, "MCP Server & LSPosed SDK", out));
        });
    }

    private void openServerPortSheet() {
        DaemonManager.init(this);
        UiSheets.showServerPortSheet(
            this,
            DaemonManager.getBindHost(this),
            DaemonManager.getPort(this),
            (host, port) -> io.execute(() -> {
                try {
                    DaemonManager.setServerBind(this, host, port);
                    updateEngineStatus(false, "正在切换端口至 " + DaemonManager.getBindAddr(this) + " 并重启引擎…");
                    String msg = DaemonManager.startDaemon(this);
                    HarnessEventHub.forceReconnect();
                    if (FloatingControlService.isRunning) {
                        Intent i = new Intent(MainActivity.this, FloatingControlService.class);
                        i.setAction(FloatingControlService.ACTION_REFRESH_CONFIG);
                        startService(i);
                    }
                    syncDaemonState();
                    runOnUiThread(() -> toast("已切换端口为 " + DaemonManager.getBindAddr(this) + " · " + msg));
                } catch (Exception e) {
                    runOnUiThread(() -> UiSheets.showTextSheet(this, "端口切换失败", e.getMessage()));
                }
            })
        );
    }

    private void openKvmSheet(boolean withCamera) {
        io.execute(() -> {
            try {
                JSONObject st = HarnessApi.getKvmStatus();
                Bitmap camBmp = withCamera ? HarnessApi.fetchKvmCameraFrame("back") : null;
                runOnUiThread(() -> UiSheets.showKvmSheet(this, st, camBmp, new UiSheets.KvmActionCallback() {
                    @Override
                    public void onRefresh(boolean cam) {
                        openKvmSheet(cam);
                    }

                    @Override
                    public void onStartAiPrompt(String prompt) {
                        sendTask(prompt);
                    }

                    @Override
                    public void onGadgetProfile(String profile, String isoPath) {
                        io.execute(() -> {
                            try {
                                JSONObject r = HarnessApi.controlKvmGadget(profile, false, "rel", isoPath, true, true);
                                boolean ok = r.optBoolean("ok", false);
                                String out = ok ? r.optString("output", "OK") : ("失败: " + r.optString("error"));
                                syncDaemonState();
                                runOnUiThread(() -> {
                                    if (ok && "restore".equalsIgnoreCase(profile)) {
                                        toast("✅ 已安全恢复手机默认 USB（UDC 已重绑）");
                                    } else if (ok) {
                                        toast("USB Gadget 已更新");
                                        UiSheets.showTextSheet(MainActivity.this, "USB Gadget (" + profile + ")", out);
                                    } else {
                                        toast("操作失败");
                                        UiSheets.showTextSheet(MainActivity.this, "USB Gadget (" + profile + ") 失败", out);
                                    }
                                });
                            } catch (Exception e) {
                                runOnUiThread(() -> UiSheets.showTextSheet(MainActivity.this, "USB Gadget 失败", e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onIsoOp(String operation, String isoPath) {
                        io.execute(() -> {
                            try {
                                JSONObject r = HarnessApi.controlKvmIso(operation, isoPath, true, true, 256);
                                String out = r.optBoolean("ok", false) ? r.optString("output", "OK") : ("失败: " + r.optString("error"));
                                syncDaemonState();
                                runOnUiThread(() -> UiSheets.showTextSheet(MainActivity.this, "ISO 管理 (" + operation + ")", out));
                            } catch (Exception e) {
                                runOnUiThread(() -> UiSheets.showTextSheet(MainActivity.this, "ISO 操作失败", e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onSendKey(String keys, int repeat) {
                        io.execute(() -> {
                            try {
                                JSONObject r = HarnessApi.sendKvmHidKey(keys, repeat);
                                runOnUiThread(() -> toast(r.optBoolean("ok", false) ? ("已发送: " + keys) : ("失败: " + r.optString("error"))));
                            } catch (Exception e) {
                                runOnUiThread(() -> toast("HID 失败: " + e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onTypeText(String text, boolean pressEnter) {
                        io.execute(() -> {
                            try {
                                JSONObject r = HarnessApi.sendKvmHidType(text, pressEnter);
                                runOnUiThread(() -> toast(r.optBoolean("ok", false) ? "已物理输入命令" : ("失败: " + r.optString("error"))));
                            } catch (Exception e) {
                                runOnUiThread(() -> toast("HID 输入失败: " + e.getMessage()));
                            }
                        });
                    }
                }));
            } catch (Exception e) {
                runOnUiThread(() -> toast("查询 KVM 状态失败: " + e.getMessage()));
            }
        });
    }

    private static String clipForAiPrompt(String text, int maxChars) {
        if (text == null) return "";
        String t = text.trim();
        if (t.length() <= maxChars) return t;
        return t.substring(0, maxChars) + "\n...(已截断，其余部分可按需继续调用工具查询)";
    }

    private void openPilotSheet() {
        io.execute(() -> {
            JSONObject st;
            try {
                st = HarnessApi.pilotStatus();
            } catch (Exception e) {
                st = new JSONObject();
            }
            final JSONObject finalSt = st;
            runOnUiThread(() -> UiSheets.showPilotSheet(this, finalSt, new UiSheets.PilotActionCallback() {
                @Override
                public void onRefresh() {
                    openPilotSheet();
                }

                @Override
                public void onStartAiPrompt(String prompt) {
                    sendTask(prompt);
                }

                @Override
                public void onAnalyze(String pkg, String mode, String query) {
                    toast("正在纯 Rust 离线解析 " + pkg + "…");
                    io.execute(() -> {
                        try {
                            String cls = null;
                            String mth = null;
                            String q = query;
                            if ("inspect_class".equals(mode)) {
                                cls = query;
                                q = null;
                            } else if ("disassemble_method".equals(mode)) {
                                int hash = query.indexOf('#');
                                if (hash > 0) {
                                    cls = query.substring(0, hash).trim();
                                    mth = query.substring(hash + 1).trim();
                                } else {
                                    cls = query;
                                    mth = "";
                                }
                                q = null;
                            }
                            JSONObject r = HarnessApi.pilotAnalyzeApk(pkg, mode, q, cls, mth, 35);
                            boolean ok = r.optBoolean("ok", false);
                            String out = ok ? r.optString("report", "") : ("分析失败: " + r.optString("error"));
                            runOnUiThread(() -> {
                                if (!ok) {
                                    UiSheets.showTextSheet(MainActivity.this, "LSPilot 分析失败: " + pkg, out);
                                    return;
                                }
                                String clipped = clipForAiPrompt(out, 5000);
                                UiSheets.showTextSheetWithActions(
                                    MainActivity.this,
                                    "LSPilot 分析: " + pkg,
                                    out,
                                    "🤖 AI 解读/翻译",
                                    () -> sendTask(
                                        "请帮我用通俗易懂的中文解读下面这段针对 `" + pkg + "`（模式 `" + mode + "`）的 LSPilot 纯 Rust 静态分析/反汇编结果；如果是 Dalvik 字节码，请还原为等价 Java 伪代码并说明关键分支、参数和返回值：\n\n```\n"
                                            + clipped + "\n```"
                                    ),
                                    "⚡ AI 起草 Hook",
                                    () -> sendTask(
                                        "我刚对 `" + pkg + "` 运行了 LSPilot 静态分析（模式 `" + mode + "`），结果如下。请基于这些线索按需进一步调用 pilot_analyze_apk 查清完整类名、参数签名与真实逻辑，并用 ask_user 向我确认方案后，起草并部署安全的只读 Trace 或动态 Hook：\n\n```\n"
                                            + clipped + "\n```"
                                    )
                                );
                            });
                        } catch (Exception e) {
                            runOnUiThread(() -> UiSheets.showTextSheet(MainActivity.this, "LSPilot 分析失败", e.getMessage()));
                        }
                    });
                }

                @Override
                public void onListRulesAndScripts(String pkg) {
                    io.execute(() -> {
                        try {
                            JSONObject rulesResp = HarnessApi.pilotGetRules(pkg);
                            JSONObject scriptsResp;
                            try {
                                scriptsResp = HarnessApi.pilotManageScripts("list", pkg, null, false);
                            } catch (Exception ex) {
                                scriptsResp = new JSONObject().put("error", ex.getMessage());
                            }
                            JSONArray rulesArr = rulesResp.optJSONArray("rules");
                            JSONArray scriptsArr = scriptsResp.optJSONArray("scripts");
                            int rCnt = rulesArr != null ? rulesArr.length() : 0;
                            int sCnt = scriptsArr != null ? scriptsArr.length() : 0;

                            StringBuilder sb = new StringBuilder();
                            sb.append("应用包名: ").append(pkg)
                              .append("\n声明式热规则: ").append(rCnt).append(" 条 · 动态 DEX 脚本: ").append(sCnt).append(" 个\n\n");
                            sb.append("=== 声明式热 Hook 规则 (rules.json) ===\n");
                            sb.append(rulesResp.toString(2)).append("\n\n");
                            sb.append("=== 动态单文件 DEX 脚本 (scripts/*.dex) ===\n");
                            sb.append(scriptsResp.toString(2));
                            final String text = sb.toString();
                            final String clipped = clipForAiPrompt(text, 5000);
                            runOnUiThread(() -> UiSheets.showTextSheetWithActions(
                                MainActivity.this,
                                "Hook 规则与脚本: " + pkg,
                                text,
                                "🤖 AI 审查规则与脚本",
                                () -> sendTask(
                                    "请帮我审查目标应用 `" + pkg + "` 当前挂载的 LSPilot 规则与动态脚本，用通俗中文解释每条规则/脚本的作用、是否存在失效或冲突风险，并在需要时协助我调整或清理：\n\n```json\n"
                                        + clipped + "\n```"
                                ),
                                "🛡️ AI 协助调优/清理",
                                () -> sendTask(
                                    "请结合 `" + pkg + "` 当前的 LSPilot 规则、脚本和最近日志（可先调用 pilot_read_logs），帮我检查是否需要启停、修改或清理某条 Hook，并在动手前通过 ask_user 与我确认。"
                                )
                            ));
                        } catch (Exception e) {
                            runOnUiThread(() -> UiSheets.showTextSheet(MainActivity.this, "读取规则与脚本失败", e.getMessage()));
                        }
                    });
                }

                @Override
                public void onAddTraceRule(String pkg, String className, String methodName, boolean restart) {
                    io.execute(() -> {
                        try {
                            JSONObject rule = new JSONObject();
                            rule.put("id", "trace_" + (System.currentTimeMillis() % 100000));
                            rule.put("enabled", true);
                            rule.put("class_name", className);
                            rule.put("method_name", methodName);
                            rule.put("action", "trace");
                            rule.put("include_stack", true);
                            JSONObject r = HarnessApi.pilotManageRules("upsert", pkg, rule.toString(), null, null, restart);
                            final String text = r.toString(2);
                            runOnUiThread(() -> UiSheets.showTextSheetWithActions(
                                MainActivity.this,
                                "LSPilot 规则已同步",
                                text,
                                "📋 让 AI 查看并解读日志",
                                () -> sendTask(
                                    "我刚对 `" + pkg + "` 的 `" + className + "." + methodName + "` 下发了一条只读 Trace 规则。请调用 pilot_read_logs 读取运行日志，告诉我 Hook 是否已经成功触发并解释打印出的参数与调用栈。"
                                ),
                                null,
                                null
                            ));
                        } catch (Exception e) {
                            runOnUiThread(() -> UiSheets.showTextSheet(MainActivity.this, "同步规则失败", e.getMessage()));
                        }
                    });
                }

                @Override
                public void onReadLogs(String pkg) {
                    io.execute(() -> {
                        try {
                            JSONObject r = HarnessApi.pilotReadLogs(pkg, 120);
                            boolean ok = r.optBoolean("ok", false);
                            String out = ok ? r.optString("log", "") : ("读取失败: " + r.optString("error"));
                            runOnUiThread(() -> {
                                if (!ok) {
                                    UiSheets.showTextSheet(MainActivity.this, "LSPilot 日志读取失败", out);
                                    return;
                                }
                                String clipped = clipForAiPrompt(out, 5000);
                                UiSheets.showTextSheetWithActions(
                                    MainActivity.this,
                                    "LSPilot 日志: " + pkg,
                                    out,
                                    "🩺 AI 诊断日志",
                                    () -> sendTask(
                                        "请帮我诊断下面这段 `" + pkg + "` 的 LSPilot 运行日志（必要时联查 pilot_status / pilot_rules / dev_read_logcat），判断 Hook 是否已加载命中、有没有报错或未勾作用域，并用大白话解读输出的参数/返回值：\n\n```\n"
                                            + clipped + "\n```"
                                    ),
                                    "🛡️ AI 协助修复/回滚",
                                    () -> sendTask(
                                        "下面是我读取到的 `" + pkg + "` LSPilot 日志，似乎存在异常或未生效情况。请调用 pilot_status / pilot_rules / pilot_scripts / dev_read_logcat 定位根因，并通过 ask_user 询问我是自动修复还是清空回滚：\n\n```\n"
                                            + clipped + "\n```"
                                    )
                                );
                            });
                        } catch (Exception e) {
                            runOnUiThread(() -> UiSheets.showTextSheet(MainActivity.this, "读取日志失败", e.getMessage()));
                        }
                    });
                }

                @Override
                public void onCleanupPackage(String pkg) {
                    toast("正在清空 " + pkg + " 的 Hook 规则与动态脚本…");
                    io.execute(() -> {
                        try {
                            JSONObject r = HarnessApi.pilotCleanupPackage(pkg, true);
                            boolean ok = r.optBoolean("ok", false);
                            runOnUiThread(() -> {
                                if (ok) {
                                    toast("✅ 已彻底清空 " + pkg + " 的全部规则与动态脚本");
                                } else {
                                    UiSheets.showTextSheet(MainActivity.this, "清空失败", r.optString("error", "unknown"));
                                }
                            });
                        } catch (Exception e) {
                            runOnUiThread(() -> UiSheets.showTextSheet(MainActivity.this, "清空失败", e.getMessage()));
                        }
                    });
                }
            }));
        });
    }

    private void toggleOverlay() {
        if (FloatingControlService.isRunning) {
            stopService(new Intent(this, FloatingControlService.class));
            toast(FloatingControlService.isIslandStyle(this) ? "已关闭灵动岛" : "已关闭悬浮控");
            overlayChip.postDelayed(this::syncOverlayIndicators, 220);
            return;
        }
        if (!Settings.canDrawOverlays(this)) {
            Intent intent = new Intent(
                Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                Uri.parse("package:" + getPackageName())
            );
            startActivityForResult(intent, REQ_OVERLAY);
            toast("请允许悬浮窗权限");
            return;
        }
        startOverlayService();
    }

    private void startOverlayService() {
        Intent svc = new Intent(this, FloatingControlService.class);
        if (Build.VERSION.SDK_INT >= 26) {
            startForegroundService(svc);
        } else {
            startService(svc);
        }
        overlayChip.postDelayed(this::syncOverlayIndicators, 220);
    }

    private void syncOverlayIndicators() {
        boolean on = FloatingControlService.isRunning;
        boolean island = FloatingControlService.isIslandStyle(this);
        if (overlayChip != null) {
            if (island) {
                overlayChip.setText(on ? "灵动岛 · 开" : "灵动岛");
            } else {
                overlayChip.setText(on ? "悬浮控 · 开" : "悬浮控");
            }
            overlayChip.setTextColor(on ? Theme.GREEN : Theme.MUTED);
            overlayChip.setBackground(Theme.rounded(this, on ? Theme.GREEN_BG : Theme.SURFACE_2, 0, 99));
        }
        if (overlayHeaderIcon != null) {
            overlayHeaderIcon.setAlpha(on ? 1.0f : 0.55f);
        }
    }

    private void refreshHistoryList() {
        io.execute(() -> {
            try {
                JSONArray sessions = HarnessApi.listSessions();
                runOnUiThread(() -> {
                    historyContainer.removeAllViews();
                    if (sessions.length() == 0) {
                        TextView empty = new TextView(this);
                        empty.setText("暂无历史任务");
                        empty.setTextColor(Theme.DIM);
                        empty.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
                        empty.setPadding(Theme.dp(this, 8), Theme.dp(this, 6), 0, 0);
                        historyContainer.addView(empty);
                        return;
                    }
                    int count = Math.min(sessions.length(), 25);
                    for (int i = 0; i < count; i++) {
                        JSONObject s = sessions.optJSONObject(i);
                        if (s == null) continue;
                        final String sid = s.optString("session_id");
                        final String task = s.optString("task");
                        LinearLayout item = new LinearLayout(this);
                        item.setOrientation(LinearLayout.HORIZONTAL);
                        item.setGravity(Gravity.CENTER_VERTICAL);
                        item.setPadding(Theme.dp(this, 10), Theme.dp(this, 9), Theme.dp(this, 6), Theme.dp(this, 9));
                        if (sid.equals(activeSessionId)) {
                            item.setBackground(Theme.rounded(this, Theme.SURFACE, 0, 10));
                        }

                        LinearLayout texts = new LinearLayout(this);
                        texts.setOrientation(LinearLayout.VERTICAL);

                        TextView t = new TextView(this);
                        t.setText(task);
                        t.setTextColor(Theme.TEXT_SOFT);
                        t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
                        t.setSingleLine(true);
                        t.setEllipsize(TextUtils.TruncateAt.END);
                        texts.addView(t);

                        int turns = s.optInt("turns", 1);
                        TextView sub = new TextView(this);
                        sub.setText((turns > 1 ? turns + " 轮 · " : "") + s.optInt("total_steps") + " 步 · " + s.optString("model"));
                        sub.setTextColor(Theme.DIM);
                        sub.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
                        texts.addView(sub);

                        texts.setOnClickListener(v -> {
                            closeDrawer();
                            replaySessionInChat(sid);
                        });
                        item.addView(texts, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

                        TextView del = new TextView(this);
                        del.setText("×");
                        del.setTextColor(Theme.DIM);
                        del.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
                        del.setPadding(Theme.dp(this, 8), Theme.dp(this, 4), Theme.dp(this, 6), Theme.dp(this, 4));
                        del.setOnClickListener(v -> deleteSessionClicked(sid));
                        item.addView(del);

                        historyContainer.addView(item);
                    }
                });
            } catch (Exception ignored) {
            }
        });
    }

    private void deleteSessionClicked(String sid) {
        io.execute(() -> {
            try {
                HarnessApi.deleteSession(sid);
                runOnUiThread(() -> {
                    if (sid.equals(activeSessionId)) {
                        startNewChat();
                    }
                    refreshHistoryList();
                    toast("已删除历史记录");
                });
            } catch (Exception e) {
                runOnUiThread(() -> toast("删除失败: " + e.getMessage()));
            }
        });
    }

    private void replaySessionInChat(String sessionId) {
        if (taskRunning) {
            toast("请等待当前任务结束");
            return;
        }
        activeSessionId = sessionId;
        chatContainer.removeAllViews();
        recycleTrackedBitmaps();
        appliedEventKeys.clear();
        activeTurn = null;
        lastPausedTurn = null;
        activeTurnHasEvents = false;
        pendingLaunchTask = null;
        showChatLayer();

        io.execute(() -> {
            try {
                JSONArray events = HarnessApi.loadSessionEvents(sessionId);
                runOnUiThread(() -> {
                    for (int i = 0; i < events.length(); i++) {
                        JSONObject ev = events.optJSONObject(i);
                        if (ev != null) applyEventToChat(ev, sessionId, true);
                    }
                    scrollToBottom();
                });
            } catch (Exception e) {
                runOnUiThread(() -> toast("加载历史失败: " + e.getMessage()));
            }
        });
    }

    // === Conversational Event Mapping ===

    private void handleLiveEvent(JSONObject ev) {
        String sid = ev.optString("session_id");
        if (sid != null && !sid.isEmpty()) {
            activeSessionId = sid;
        }
        applyEventToChat(ev, sid, false);
    }

    private void applyEventToChat(JSONObject ev, String sessionId, boolean isReplay) {
        String type = ev.optString("type");
        boolean isTransient = "model_delta".equals(type) || "action_starting".equals(type);
        String ts = ev.optString("ts", "");
        if (!isTransient && !ts.isEmpty()) {
            String key = (sessionId != null ? sessionId : "") + "|" + ts + "|" + type;
            if (!appliedEventKeys.add(key)) {
                return;
            }
        }

        if ("session_started".equals(type) || "turn_started".equals(type)) {
            if (lastPausedTurn != null) {
                lastPausedTurn.hideContinueCard();
                lastPausedTurn = null;
            }
            showChatLayer();
            if (isReplay || activeTurn == null) {
                appendUserBubble(ev.optString("task"));
                activeTurn = appendAssistantTurn();
            }
            activeTurnHasEvents = true;
            if (!isReplay) setTaskRunning(true);
            activeTurn.setRunningStatus("正在感知手机屏幕…");
        } else if ("model_delta".equals(type)) {
            if (!isReplay && activeTurn != null) {
                activeTurnHasEvents = true;
                activeTurn.appendStreamingDelta(
                    ev.optString("reasoning_delta", ""),
                    ev.optString("content_delta", "")
                );
            }
            return;
        } else if ("action_starting".equals(type)) {
            return;
        } else if ("retry_notice".equals(type)) {
            if (activeTurn != null) {
                activeTurnHasEvents = true;
                activeTurn.addStepRow(
                    "网络重试 #" + ev.optInt("attempt"),
                    ev.optLong("wait_ms") + "ms",
                    ev.optString("reason")
                );
                activeTurn.setRunningStatus("网络波动，正在自动重试…");
            }
        } else if ("context_compacted".equals(type)) {
            if (activeTurn != null) {
                activeTurnHasEvents = true;
                activeTurn.addStepRow(
                    "上下文自动压缩",
                    "折叠 " + ev.optInt("compacted_messages") + " 页历史树",
                    null
                );
            }
        } else if ("step_observed".equals(type)) {
            if (activeTurn == null) return;
            activeTurnHasEvents = true;
            int step = ev.optInt("step");
            String pkg = ev.optString("foreground_package");
            String shortPkg = shortAppLabel(pkg);
            activeTurn.setRunningStatus("第 " + step + " 步 · 正在阅读「" + shortPkg + "」界面…");
            activeTurn.addStepRow(
                "观察屏幕 #" + step + " · " + shortPkg,
                ev.optInt("node_count") + " 节点 · " + ev.optLong("capture_ms") + "ms",
                ev.optString("ui_text")
            );
            String ssFile = ev.optString("screenshot_file", "");
            if (!ssFile.isEmpty() && !"null".equals(ssFile) && sessionId != null && !sessionId.isEmpty() && activeTurn.canAddScreenshot()) {
                final AssistantTurnView targetTurn = activeTurn;
                io.execute(() -> {
                    Bitmap bmp = HarnessApi.fetchScreenshot(sessionId, ssFile);
                    if (bmp != null) {
                        runOnUiThread(() -> {
                            trackedBitmaps.add(bmp);
                            targetTurn.addScreenshot(bmp);
                        });
                    }
                });
            }
        } else if ("model_responded".equals(type)) {
            if (activeTurn == null) return;
            activeTurnHasEvents = true;
            activeTurn.clearStreamingPreview();
            int step = ev.optInt("step");
            JSONObject usage = ev.optJSONObject("usage");
            if (usage != null) {
                activeTurn.addUsage(
                    usage.optLong("prompt_tokens", 0),
                    usage.optLong("prompt_cache_hit_tokens", 0)
                );
            }
            String reasoning = ev.optString("reasoning", "");
            if (!reasoning.isEmpty() && !"null".equals(reasoning)) {
                activeTurn.addStepRow("深度思考 #" + step, ev.optLong("latency_ms") + "ms", reasoning);
            }
            JSONArray calls = ev.optJSONArray("tool_calls");
            if (calls != null && calls.length() > 0) {
                for (int i = 0; i < calls.length(); i++) {
                    JSONObject callObj = calls.optJSONObject(i);
                    JSONObject fn = callObj != null ? callObj.optJSONObject("function") : null;
                    if (fn != null) {
                        String fnName = fn.optString("name");
                        String fnArgs = fn.optString("arguments");
                        String human = formatActionHuman(fnName, fnArgs);
                        String inspect = null;
                        if ("shell".equals(fnName)) {
                            try {
                                JSONObject sa = new JSONObject(fnArgs);
                                inspect = (sa.optBoolean("as_root", false) ? "[ROOT] $ " : "$ ")
                                    + sa.optString("command", "");
                            } catch (Exception ignored) {
                            }
                        }
                        activeTurn.setRunningStatus("第 " + step + " 步 · " + human);
                        activeTurn.addStepRow("执行动作 #" + step + " · " + human, ev.optLong("latency_ms") + "ms", inspect);
                    }
                }
            }
        } else if ("action_executed".equals(type)) {
            if (activeTurn == null) return;
            activeTurnHasEvents = true;
            boolean ok = ev.optBoolean("ok", true);
            String out = ev.optString("output", "");
            JSONObject actObj = ev.optJSONObject("action");
            String actKind = actObj != null ? actObj.optString("action", "") : "";
            boolean isSystemAct = "probe_system".equals(actKind)
                || "create_ksu_module".equals(actKind)
                || "ksu_module".equals(actKind)
                || "download_github_release".equals(actKind)
                || "read_notifications".equals(actKind)
                || "clipboard".equals(actKind)
                || "shell".equals(actKind)
                || actKind.startsWith("dev_")
                || actKind.startsWith("kvm_");
            if (!ok) {
                activeTurn.addStepRow("动作异常 #" + ev.optInt("step"), ev.optLong("duration_ms") + "ms", out);
            } else if (isSystemAct && !out.isEmpty()) {
                activeTurn.addStepRow("系统回执 #" + ev.optInt("step") + "（点击查看原始输出）", ev.optLong("duration_ms") + "ms", out);
            }
            if (!isReplay && "kvm_usb_gadget".equals(actKind)) {
                io.execute(this::syncDaemonState);
            }
            if (ok && "kvm_capture_camera".equals(actKind) && sessionId != null && !sessionId.isEmpty() && activeTurn.canAddScreenshot()) {
                int fIdx = out.indexOf("[frame=");
                if (fIdx >= 0) {
                    int fEnd = out.indexOf(']', fIdx + 7);
                    if (fEnd > fIdx + 7) {
                        final String fname = out.substring(fIdx + 7, fEnd).trim();
                        final String sid = sessionId;
                        final AssistantTurnView targetTurn = activeTurn;
                        if (!fname.isEmpty()) {
                            io.execute(() -> {
                                Bitmap bmp = HarnessApi.fetchScreenshot(sid, fname);
                                if (bmp != null) {
                                    runOnUiThread(() -> {
                                        trackedBitmaps.add(bmp);
                                        targetTurn.addScreenshot(bmp);
                                    });
                                }
                            });
                        }
                    }
                }
            }
        } else if ("todo_updated".equals(type)) {
            if (activeTurn == null) {
                showChatLayer();
                activeTurn = appendAssistantTurn();
            }
            activeTurnHasEvents = true;
            activeTurn.updateTodo(
                ev.optJSONArray("items"),
                ev.optInt("completed", 0),
                ev.optInt("total", 0),
                ev.optString("active_title", "")
            );
        } else if ("output_spilled".equals(type)) {
            if (activeTurn != null) {
                activeTurnHasEvents = true;
                activeTurn.addStepRow(
                    "长输出溢写 · " + ev.optString("tool_name"),
                    ev.optInt("total_lines") + "行/" + ev.optInt("total_chars") + "字",
                    "spill_id=" + ev.optString("spill_id")
                );
            }
        } else if ("memory_updated".equals(type)) {
            if (activeTurn != null) {
                activeTurnHasEvents = true;
                activeTurn.addStepRow(
                    "小本本记忆[" + ev.optString("action") + "] " + ev.optString("key"),
                    ev.optString("category"),
                    null
                );
            }
        } else if ("job_updated".equals(type)) {
            if (activeTurn != null) {
                activeTurnHasEvents = true;
                String preview = ev.optString("output_preview", "");
                activeTurn.addStepRow(
                    "后台任务[" + ev.optString("status") + "] " + ev.optString("label"),
                    ev.optString("job_id"),
                    preview.isEmpty() ? null : preview
                );
            }
        } else if ("subagent_event".equals(type)) {
            if (activeTurn != null) {
                activeTurnHasEvents = true;
                activeTurn.addStepRow(
                    "子Agent #" + ev.optInt("step") + " [" + ev.optString("status") + "]",
                    ev.optString("model") + " · " + ev.optString("profile"),
                    ev.optString("summary", "")
                );
            }
        } else if ("session_forked".equals(type)) {
            if (activeTurn != null) {
                activeTurnHasEvents = true;
                activeTurn.addStepRow(
                    "检查点分叉 #" + ev.optInt("forked_from_step"),
                    ev.optString("parent_session_id"),
                    null
                );
            }
        } else if ("approval_requested".equals(type)) {
            if (activeTurn == null) {
                showChatLayer();
                activeTurn = appendAssistantTurn();
            }
            activeTurnHasEvents = true;
            activeTurn.setRunningStatus("等待你确认敏感操作…");
            if (!isReplay) {
                activeTurn.showApproval(
                    ev.optString("request_id"),
                    ev.optInt("step"),
                    ev.optString("reason"),
                    ev.optString("risk", ""),
                    ev.optJSONObject("action"),
                    ev.optJSONArray("options"),
                    ev.optString("scope_key", "")
                );
            }
        } else if ("approval_resolved".equals(type)) {
            if (activeTurn != null) activeTurn.hideApproval();
        } else if ("stuck_warning".equals(type)) {
            if (activeTurn != null) {
                activeTurnHasEvents = true;
                activeTurn.addStepRow("防卡死修正", "界面连续无变化，正在切换操作策略", null);
            }
        } else if ("skill_activated".equals(type)) {
            if (activeTurn != null) {
                activeTurnHasEvents = true;
                activeTurn.addStepRow("载入 Skill · " + ev.optString("skill_name"), ev.optString("skill_id"), null);
            }
        } else if ("skill_cultivated".equals(type)) {
            if (activeTurn != null) {
                activeTurnHasEvents = true;
                activeTurn.addStepRow(
                    "🌱 Skill " + ev.optString("action") + " · " + ev.optString("skill_name"),
                    "v" + ev.optInt("version", 1),
                    null
                );
            }
            if (!isReplay) {
                io.execute(() -> {
                    try {
                        cachedSkills = HarnessApi.listSkills();
                        runOnUiThread(this::refreshModelModePills);
                    } catch (Exception ignored) {
                    }
                });
            }
        } else if ("session_finished".equals(type)) {
            if (!isReplay) setTaskRunning(false);
            if (activeTurn != null) {
                String st = ev.optString("status");
                String summary = ev.optString("summary");
                int steps = ev.optInt("total_steps");
                long pTok = ev.optLong("total_prompt_tokens");
                long cHit = ev.optLong("total_cache_hit_tokens");
                if ("completed".equals(st)) {
                    activeTurn.finishSuccess(summary, steps, pTok, cHit, sessionId, ev.optJSONArray("action_cards"));
                } else if ("max_steps_reached".equals(st)) {
                    String notice = formatMaxStepsNotice(summary, steps);
                    activeTurn.finishMaxStepsReached(notice, steps, pTok, cHit, sessionId);
                    lastPausedTurn = activeTurn;
                } else {
                    activeTurn.finishError(formatStatusErrorNotice(st, summary));
                }
            }
            activeTurn = null;
            activeTurnHasEvents = false;
            pendingLaunchTask = null;
        }
        if (!isReplay) scrollToBottom();
    }

    // === Conversational Bubble Builders ===

    private void appendUserBubble(String text) {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.END);

        TextView bubble = new TextView(this);
        bubble.setText(text);
        bubble.setTextColor(Theme.TEXT);
        bubble.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        bubble.setLineSpacing(0f, 1.32f);
        bubble.setBackground(Theme.userBubbleBg(this));
        bubble.setPadding(Theme.dp(this, 15), Theme.dp(this, 10), Theme.dp(this, 15), Theme.dp(this, 10));
        int maxW = (int) (getResources().getDisplayMetrics().widthPixels * 0.78f);
        bubble.setMaxWidth(maxW);

        row.addView(bubble);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        lp.topMargin = Theme.dp(this, 6);
        lp.bottomMargin = Theme.dp(this, 14);
        chatContainer.addView(row, lp);
    }

    private AssistantTurnView appendAssistantTurn() {
        AssistantTurnView turn = new AssistantTurnView();
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        lp.bottomMargin = Theme.dp(this, 22);
        chatContainer.addView(turn.root, lp);
        return turn;
    }

    /**
     * One ChatGPT/Claude-style Assistant turn:
     * - Minimal spark header
     * - Collapsible "Agent Steps / 思考轨迹" accordion pill
     * - Optional inline HITL approval card
     * - Spacious clean Markdown-like final response text
     */
    private final class AssistantTurnView {
        final LinearLayout root;
        final View liveDot;
        final TextView accordionTitle;
        final TextView accordionArrow;
        final LinearLayout stepsContainer;
        final LinearLayout todoCard;
        final TextView todoHeader;
        final LinearLayout todoList;
        final HorizontalScrollView screenshotStrip;
        final LinearLayout screenshotRow;
        final LinearLayout approvalCard;
        final ImageView approvalShield;
        final TextView approvalTitle;
        final TextView approvalRiskPill;
        final TextView approvalText;
        final TextView approvalActionDetail;
        final TextView approvalExpandHint;
        final LinearLayout approvalOptionsBox;
        final EditText approvalNote;
        final TextView approvalScopeBtn;
        final TextView streamPreview;
        final TextView answerView;
        final LinearLayout actionCardsContainer;
        final LinearLayout continueCard;
        final TextView continueText;
        final TextView continueBtn;
        final TextView continueUnlimitedBtn;
        final TextView cultivateBtn;

        boolean stepsExpanded = false;
        String pendingReqId = null;
        String pendingFullReason = "";
        String pendingFullActionDetail = "";
        String pendingScopeKey = null;
        long promptTokens = 0;
        long cacheHitTokens = 0;
        int thumbCount = 0;
        final StringBuilder streamBuf = new StringBuilder();

        AssistantTurnView() {
            root = new LinearLayout(MainActivity.this);
            root.setOrientation(LinearLayout.VERTICAL);

            // Subtle header: MinHarness brand mark + name
            LinearLayout head = new LinearLayout(MainActivity.this);
            head.setOrientation(LinearLayout.HORIZONTAL);
            head.setGravity(Gravity.CENTER_VERTICAL);
            ImageView icon = new ImageView(MainActivity.this);
            icon.setImageResource(Theme.brandIconRes());
            LinearLayout.LayoutParams iLp = new LinearLayout.LayoutParams(Theme.dp(MainActivity.this, 16), Theme.dp(MainActivity.this, 16));
            iLp.rightMargin = Theme.dp(MainActivity.this, 7);
            head.addView(icon, iLp);

            TextView name = new TextView(MainActivity.this);
            name.setText("MinHarness");
            name.setTextColor(Theme.MUTED);
            name.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            name.setTypeface(Typeface.DEFAULT_BOLD);
            head.addView(name);
            root.addView(head);

            // Collapsible Thinking/Steps Accordion Pill (Claude/Gemini style!)
            LinearLayout accHead = new LinearLayout(MainActivity.this);
            accHead.setOrientation(LinearLayout.HORIZONTAL);
            accHead.setGravity(Gravity.CENTER_VERTICAL);
            accHead.setBackground(Theme.rounded(MainActivity.this, Theme.SURFACE, Theme.HAIRLINE, 14));
            accHead.setPadding(Theme.dp(MainActivity.this, 12), Theme.dp(MainActivity.this, 9), Theme.dp(MainActivity.this, 12), Theme.dp(MainActivity.this, 9));

            liveDot = new View(MainActivity.this);
            liveDot.setBackground(Theme.circle(Theme.ACCENT));
            LinearLayout.LayoutParams dlp = new LinearLayout.LayoutParams(Theme.dp(MainActivity.this, 7), Theme.dp(MainActivity.this, 7));
            dlp.rightMargin = Theme.dp(MainActivity.this, 8);
            accHead.addView(liveDot, dlp);

            accordionTitle = new TextView(MainActivity.this);
            accordionTitle.setText("正在准备…");
            accordionTitle.setTextColor(Theme.TEXT_SOFT);
            accordionTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            accordionTitle.setSingleLine(true);
            accordionTitle.setEllipsize(TextUtils.TruncateAt.END);
            accHead.addView(accordionTitle, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

            accordionArrow = new TextView(MainActivity.this);
            accordionArrow.setText("›");
            accordionArrow.setTextColor(Theme.MUTED);
            accordionArrow.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
            accHead.addView(accordionArrow);

            LinearLayout.LayoutParams accLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            accLp.topMargin = Theme.dp(MainActivity.this, 8);
            root.addView(accHead, accLp);

            // Expandable steps detail container
            stepsContainer = new LinearLayout(MainActivity.this);
            stepsContainer.setOrientation(LinearLayout.VERTICAL);
            stepsContainer.setBackground(Theme.rounded(MainActivity.this, Theme.CODE_BG, Theme.HAIRLINE, 14));
            int sp = Theme.dp(MainActivity.this, 12);
            stepsContainer.setPadding(sp, sp, sp, sp);
            stepsContainer.setVisibility(View.GONE);

            screenshotStrip = new HorizontalScrollView(MainActivity.this);
            screenshotStrip.setHorizontalScrollBarEnabled(false);
            screenshotStrip.setVisibility(View.GONE);
            screenshotRow = new LinearLayout(MainActivity.this);
            screenshotRow.setOrientation(LinearLayout.HORIZONTAL);
            screenshotStrip.addView(screenshotRow);
            LinearLayout.LayoutParams ssLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            ssLp.bottomMargin = Theme.dp(MainActivity.this, 8);
            stepsContainer.addView(screenshotStrip, ssLp);

            LinearLayout.LayoutParams scLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            scLp.topMargin = Theme.dp(MainActivity.this, 6);
            root.addView(stepsContainer, scLp);

            accHead.setOnClickListener(v -> {
                stepsExpanded = !stepsExpanded;
                stepsContainer.setVisibility(stepsExpanded ? View.VISIBLE : View.GONE);
                accordionArrow.setText(stepsExpanded ? "⌄" : "›");
            });

            // Inline Todo Checklist Card
            todoCard = new LinearLayout(MainActivity.this);
            todoCard.setOrientation(LinearLayout.VERTICAL);
            todoCard.setBackground(Theme.rounded(MainActivity.this, Theme.SURFACE, Theme.HAIRLINE, 14));
            todoCard.setPadding(sp, sp, sp, sp);
            todoCard.setVisibility(View.GONE);

            todoHeader = new TextView(MainActivity.this);
            todoHeader.setTextColor(Theme.TEXT);
            todoHeader.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            todoHeader.setTypeface(Typeface.DEFAULT_BOLD);
            todoCard.addView(todoHeader);

            todoList = new LinearLayout(MainActivity.this);
            todoList.setOrientation(LinearLayout.VERTICAL);
            LinearLayout.LayoutParams tlLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            tlLp.topMargin = Theme.dp(MainActivity.this, 6);
            todoCard.addView(todoList, tlLp);

            LinearLayout.LayoutParams tdCardLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            tdCardLp.topMargin = Theme.dp(MainActivity.this, 8);
            root.addView(todoCard, tdCardLp);

            // Inline HITL Approval Card
            approvalCard = new LinearLayout(MainActivity.this);
            approvalCard.setOrientation(LinearLayout.VERTICAL);
            approvalCard.setBackground(Theme.rounded(MainActivity.this, Theme.AMBER_BG, Theme.AMBER, 16));
            approvalCard.setPadding(sp, sp, sp, sp);
            approvalCard.setVisibility(View.GONE);

            LinearLayout apprHead = new LinearLayout(MainActivity.this);
            apprHead.setOrientation(LinearLayout.HORIZONTAL);
            apprHead.setGravity(Gravity.CENTER_VERTICAL);
            approvalShield = new ImageView(MainActivity.this);
            approvalShield.setImageResource(R.drawable.ic_shield);
            approvalShield.setColorFilter(Theme.AMBER);
            LinearLayout.LayoutParams shLp = new LinearLayout.LayoutParams(Theme.dp(MainActivity.this, 18), Theme.dp(MainActivity.this, 18));
            shLp.rightMargin = Theme.dp(MainActivity.this, 8);
            apprHead.addView(approvalShield, shLp);

            approvalTitle = new TextView(MainActivity.this);
            approvalTitle.setText("需要你确认或手动接管");
            approvalTitle.setTextColor(Theme.AMBER);
            approvalTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
            approvalTitle.setTypeface(Typeface.DEFAULT_BOLD);
            apprHead.addView(approvalTitle, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

            approvalRiskPill = Theme.pillChip(MainActivity.this, "", Theme.SURFACE, Theme.AMBER, Theme.AMBER);
            approvalRiskPill.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
            approvalRiskPill.setTypeface(Typeface.DEFAULT_BOLD);
            approvalRiskPill.setPadding(Theme.dp(MainActivity.this, 9), Theme.dp(MainActivity.this, 3), Theme.dp(MainActivity.this, 9), Theme.dp(MainActivity.this, 3));
            approvalRiskPill.setVisibility(View.GONE);
            LinearLayout.LayoutParams rpLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            rpLp.leftMargin = Theme.dp(MainActivity.this, 8);
            apprHead.addView(approvalRiskPill, rpLp);
            approvalCard.addView(apprHead);

            approvalText = new TextView(MainActivity.this);
            approvalText.setTextColor(Theme.TEXT);
            approvalText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
            approvalText.setLineSpacing(0f, 1.32f);
            approvalText.setMaxLines(8);
            approvalText.setEllipsize(TextUtils.TruncateAt.END);
            approvalText.setOnClickListener(v -> {
                if (pendingFullReason != null && pendingFullReason.length() > 160) {
                    UiSheets.showTextSheet(MainActivity.this, "操作确认说明", pendingFullReason);
                }
            });
            LinearLayout.LayoutParams atLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            atLp.topMargin = Theme.dp(MainActivity.this, 7);
            approvalCard.addView(approvalText, atLp);

            approvalActionDetail = new TextView(MainActivity.this);
            approvalActionDetail.setTextColor(Theme.TEXT_SOFT);
            approvalActionDetail.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
            approvalActionDetail.setTypeface(Typeface.MONOSPACE);
            approvalActionDetail.setBackground(Theme.rounded(MainActivity.this, Theme.CODE_BG, Theme.HAIRLINE, 10));
            approvalActionDetail.setPadding(Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 7), Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 7));
            approvalActionDetail.setMaxLines(5);
            approvalActionDetail.setEllipsize(TextUtils.TruncateAt.END);
            approvalActionDetail.setVisibility(View.GONE);
            View.OnClickListener openDetailSheet = v -> {
                if (pendingFullActionDetail != null && !pendingFullActionDetail.isEmpty()) {
                    UiSheets.showTextSheet(MainActivity.this, "完整操作命令 / 参数", pendingFullActionDetail);
                }
            };
            approvalActionDetail.setOnClickListener(openDetailSheet);
            LinearLayout.LayoutParams adLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            adLp.topMargin = Theme.dp(MainActivity.this, 7);
            approvalCard.addView(approvalActionDetail, adLp);

            approvalExpandHint = new TextView(MainActivity.this);
            approvalExpandHint.setTextColor(Theme.BRAND);
            approvalExpandHint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            approvalExpandHint.setPadding(Theme.dp(MainActivity.this, 2), Theme.dp(MainActivity.this, 4), 0, 0);
            approvalExpandHint.setVisibility(View.GONE);
            approvalExpandHint.setOnClickListener(openDetailSheet);
            approvalCard.addView(approvalExpandHint);

            approvalOptionsBox = new LinearLayout(MainActivity.this);
            approvalOptionsBox.setOrientation(LinearLayout.VERTICAL);
            approvalOptionsBox.setVisibility(View.GONE);
            LinearLayout.LayoutParams optLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            optLp.topMargin = Theme.dp(MainActivity.this, 7);
            approvalCard.addView(approvalOptionsBox, optLp);

            approvalNote = new EditText(MainActivity.this);
            approvalNote.setHint("可选说明（如：已输入验证码，请继续）");
            approvalNote.setHintTextColor(Theme.MUTED);
            approvalNote.setTextColor(Theme.TEXT);
            approvalNote.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            approvalNote.setBackground(Theme.rounded(MainActivity.this, Theme.CODE_BG, Theme.HAIRLINE, 10));
            approvalNote.setPadding(Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 8), Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 8));
            LinearLayout.LayoutParams anLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            anLp.topMargin = Theme.dp(MainActivity.this, 8);
            approvalCard.addView(approvalNote, anLp);

            LinearLayout apprBtns = new LinearLayout(MainActivity.this);
            apprBtns.setOrientation(LinearLayout.HORIZONTAL);
            LinearLayout.LayoutParams abLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            abLp.topMargin = Theme.dp(MainActivity.this, 10);

            TextView okBtn = Theme.pillChip(MainActivity.this, "批准并继续", Theme.PRIMARY_BTN, 0, Theme.PRIMARY_BTN_TEXT);
            okBtn.setTypeface(Typeface.DEFAULT_BOLD);
            okBtn.setPadding(Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 9), Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 9));
            okBtn.setOnClickListener(v -> submitApproval(true));

            TextView noBtn = Theme.pillChip(MainActivity.this, "取消", Theme.SURFACE_2, Theme.HAIRLINE, Theme.TEXT_SOFT);
            noBtn.setPadding(Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 9), Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 9));
            noBtn.setOnClickListener(v -> submitApproval(false));

            apprBtns.addView(okBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
            LinearLayout.LayoutParams noLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
            noLp.leftMargin = Theme.dp(MainActivity.this, 8);
            apprBtns.addView(noBtn, noLp);
            approvalCard.addView(apprBtns, abLp);

            approvalScopeBtn = Theme.pillChip(MainActivity.this, "本轮同类免确认", Theme.SURFACE_2, Theme.ACCENT, Theme.ACCENT);
            approvalScopeBtn.setTypeface(Typeface.DEFAULT_BOLD);
            approvalScopeBtn.setGravity(Gravity.CENTER);
            approvalScopeBtn.setPadding(Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 8), Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 8));
            approvalScopeBtn.setVisibility(View.GONE);
            approvalScopeBtn.setOnClickListener(v -> submitApproval(true, true, null));
            LinearLayout.LayoutParams scBtnLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            scBtnLp.topMargin = Theme.dp(MainActivity.this, 8);
            approvalCard.addView(approvalScopeBtn, scBtnLp);

            LinearLayout.LayoutParams acLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            acLp.topMargin = Theme.dp(MainActivity.this, 10);
            root.addView(approvalCard, acLp);

            // Live streaming thinking preview (hidden once turn completes)
            streamPreview = new TextView(MainActivity.this);
            streamPreview.setTextColor(Theme.MUTED);
            streamPreview.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
            streamPreview.setLineSpacing(0f, 1.3f);
            streamPreview.setMaxLines(4);
            streamPreview.setEllipsize(TextUtils.TruncateAt.START);
            streamPreview.setVisibility(View.GONE);
            LinearLayout.LayoutParams spLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            spLp.topMargin = Theme.dp(MainActivity.this, 8);
            root.addView(streamPreview, spLp);

            // Clean final assistant text (Markdown rendered, borderless like ChatGPT / Claude / Gemini)
            answerView = new TextView(MainActivity.this);
            answerView.setTextColor(Theme.TEXT);
            answerView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15.5f);
            answerView.setLineSpacing(0f, 1.38f);
            answerView.setTextIsSelectable(true);
            answerView.setVisibility(View.GONE);
            LinearLayout.LayoutParams ansLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            ansLp.topMargin = Theme.dp(MainActivity.this, 10);
            root.addView(answerView, ansLp);

            // Follow-up Action Cards Container (Phase 2 done action_cards)
            actionCardsContainer = new LinearLayout(MainActivity.this);
            actionCardsContainer.setOrientation(LinearLayout.VERTICAL);
            actionCardsContainer.setVisibility(View.GONE);
            LinearLayout.LayoutParams accsLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            accsLp.topMargin = Theme.dp(MainActivity.this, 8);
            root.addView(actionCardsContainer, accsLp);

            // Inline Max-Steps Pause Card with Continue buttons
            continueCard = new LinearLayout(MainActivity.this);
            continueCard.setOrientation(LinearLayout.VERTICAL);
            continueCard.setBackground(Theme.rounded(MainActivity.this, Theme.AMBER_BG, Theme.AMBER, 16));
            continueCard.setPadding(sp, sp, sp, sp);
            continueCard.setVisibility(View.GONE);

            TextView contTitle = new TextView(MainActivity.this);
            contTitle.setText("⏸ 已达到步数上限，任务已暂停");
            contTitle.setTextColor(Theme.AMBER);
            contTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
            contTitle.setTypeface(Typeface.DEFAULT_BOLD);
            continueCard.addView(contTitle);

            continueText = new TextView(MainActivity.this);
            continueText.setTextColor(Theme.TEXT);
            continueText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
            continueText.setLineSpacing(0f, 1.35f);
            LinearLayout.LayoutParams ctLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            ctLp.topMargin = Theme.dp(MainActivity.this, 6);
            continueCard.addView(continueText, ctLp);

            LinearLayout contBtns = new LinearLayout(MainActivity.this);
            contBtns.setOrientation(LinearLayout.HORIZONTAL);
            LinearLayout.LayoutParams cbsLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            cbsLp.topMargin = Theme.dp(MainActivity.this, 10);

            continueBtn = Theme.pillChip(MainActivity.this, "▶ 继续执行", Theme.PRIMARY_BTN, 0, Theme.PRIMARY_BTN_TEXT);
            continueBtn.setTypeface(Typeface.DEFAULT_BOLD);
            continueBtn.setGravity(Gravity.CENTER);
            continueBtn.setPadding(Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 9), Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 9));

            continueUnlimitedBtn = Theme.pillChip(MainActivity.this, "∞ 无限制继续", Theme.SURFACE, Theme.AMBER, Theme.AMBER);
            continueUnlimitedBtn.setTypeface(Typeface.DEFAULT_BOLD);
            continueUnlimitedBtn.setGravity(Gravity.CENTER);
            continueUnlimitedBtn.setPadding(Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 9), Theme.dp(MainActivity.this, 10), Theme.dp(MainActivity.this, 9));

            contBtns.addView(continueBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
            LinearLayout.LayoutParams cuLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
            cuLp.leftMargin = Theme.dp(MainActivity.this, 8);
            contBtns.addView(continueUnlimitedBtn, cuLp);
            continueCard.addView(contBtns, cbsLp);

            TextView contHint = new TextView(MainActivity.this);
            contHint.setText("也可直接在下方输入补充要求，或在「设置 → 高级参数」中开启无限制步数");
            contHint.setTextColor(Theme.MUTED);
            contHint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
            contHint.setLineSpacing(0f, 1.25f);
            LinearLayout.LayoutParams chLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            chLp.topMargin = Theme.dp(MainActivity.this, 7);
            continueCard.addView(contHint, chLp);

            LinearLayout.LayoutParams ccLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            ccLp.topMargin = Theme.dp(MainActivity.this, 10);
            root.addView(continueCard, ccLp);

            // Subtle one-tap "Distill into Skill" action pill shown after task completion
            cultivateBtn = Theme.pillChip(MainActivity.this, "🌱 提炼为可复用 Skill", Theme.SURFACE, Theme.HAIRLINE, Theme.BRAND);
            cultivateBtn.setVisibility(View.GONE);
            LinearLayout.LayoutParams cbLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            cbLp.topMargin = Theme.dp(MainActivity.this, 10);
            root.addView(cultivateBtn, cbLp);
        }

        void setRunningStatus(String text) {
            liveDot.setBackground(Theme.circle(Theme.ACCENT));
            accordionTitle.setText(text);
        }

        void addUsage(long prompt, long cacheHit) {
            promptTokens += prompt;
            cacheHitTokens += cacheHit;
        }

        void updateTodo(JSONArray items, int completed, int total, String activeTitle) {
            String act = (activeTitle == null || "null".equals(activeTitle)) ? "" : activeTitle.trim();
            String header = "📋 任务清单 " + completed + "/" + total
                + (act.isEmpty() ? "" : (" · " + act));
            todoHeader.setText(header);
            todoList.removeAllViews();
            int len = items != null ? items.length() : 0;
            for (int i = 0; i < len; i++) {
                JSONObject it = items.optJSONObject(i);
                if (it == null) continue;
                String st = it.optString("status", "pending").toLowerCase();
                String icon;
                int color;
                if ("completed".equals(st)) {
                    icon = "✅ ";
                    color = Theme.GREEN;
                } else if ("in_progress".equals(st)) {
                    icon = "🔄 ";
                    color = Theme.ACCENT;
                } else if ("failed".equals(st) || "cancelled".equals(st)) {
                    icon = "❌ ";
                    color = Theme.RED;
                } else {
                    icon = "⬜ ";
                    color = Theme.MUTED;
                }
                TextView tv = new TextView(MainActivity.this);
                tv.setText(icon + it.optString("title", ""));
                tv.setTextColor(color);
                tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
                tv.setLineSpacing(0f, 1.25f);
                LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                if (i > 0) lp.topMargin = Theme.dp(MainActivity.this, 3);
                todoList.addView(tv, lp);
            }
            todoCard.setVisibility(len > 0 || total > 0 ? View.VISIBLE : View.GONE);
        }

        void addStepRow(String headline, String meta, String inspectableDetail) {
            LinearLayout row = new LinearLayout(MainActivity.this);
            row.setOrientation(LinearLayout.HORIZONTAL);
            row.setGravity(Gravity.CENTER_VERTICAL);
            row.setPadding(0, Theme.dp(MainActivity.this, 4), 0, Theme.dp(MainActivity.this, 4));

            TextView t1 = new TextView(MainActivity.this);
            t1.setText("• " + headline);
            t1.setTextColor(Theme.TEXT_SOFT);
            t1.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            row.addView(t1, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

            if (meta != null && !meta.isEmpty()) {
                TextView t2 = new TextView(MainActivity.this);
                t2.setText(meta);
                t2.setTextColor(Theme.DIM);
                t2.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
                LinearLayout.LayoutParams t2Lp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                t2Lp.leftMargin = Theme.dp(MainActivity.this, 8);
                row.addView(t2, t2Lp);
            }

            if (inspectableDetail != null && !inspectableDetail.isEmpty()) {
                row.setOnClickListener(v -> UiSheets.showTextSheet(MainActivity.this, headline, inspectableDetail));
            }
            stepsContainer.addView(row);
        }

        boolean canAddScreenshot() {
            return thumbCount < 12;
        }

        void addScreenshot(Bitmap bmp) {
            if (thumbCount >= 12) return;
            thumbCount++;
            screenshotStrip.setVisibility(View.VISIBLE);
            ImageView iv = new ImageView(MainActivity.this);
            iv.setImageBitmap(bmp);
            iv.setAdjustViewBounds(true);
            iv.setMaxHeight(Theme.dp(MainActivity.this, 120));
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, Theme.dp(MainActivity.this, 120)
            );
            lp.rightMargin = Theme.dp(MainActivity.this, 8);
            screenshotRow.addView(iv, lp);
        }

        void appendStreamingDelta(String reasoningDelta, String contentDelta) {
            if (reasoningDelta != null && !reasoningDelta.isEmpty()) {
                streamBuf.append(reasoningDelta);
            }
            if (contentDelta != null && !contentDelta.isEmpty()) {
                streamBuf.append(contentDelta);
            }
            if (streamBuf.length() > 360) {
                streamBuf.delete(0, streamBuf.length() - 360);
            }
            if (streamBuf.length() > 0) {
                streamPreview.setText("思考中：" + streamBuf.toString().replace('\n', ' '));
                streamPreview.setVisibility(View.VISIBLE);
            }
        }

        void clearStreamingPreview() {
            streamBuf.setLength(0);
            streamPreview.setVisibility(View.GONE);
        }

        void showApproval(String reqId, int step, String reason, String risk, JSONObject actionObj) {
            showApproval(reqId, step, reason, risk, actionObj, null, null);
        }

        void showApproval(
            String reqId,
            int step,
            String reason,
            String risk,
            JSONObject actionObj,
            JSONArray options,
            String scopeKey
        ) {
            pendingReqId = reqId;
            pendingFullReason = reason == null ? "" : reason;
            pendingScopeKey = (scopeKey != null && !scopeKey.trim().isEmpty() && !"null".equals(scopeKey.trim()))
                ? scopeKey.trim()
                : null;
            String r = risk == null ? "" : risk.toLowerCase();
            if ("low".equals(r)) {
                liveDot.setBackground(Theme.circle(Theme.GREEN));
                approvalCard.setBackground(Theme.rounded(MainActivity.this, Theme.GREEN_BG, Theme.GREEN, 16));
                approvalShield.setColorFilter(Theme.GREEN);
                approvalTitle.setText("只读探测 · 请确认");
                approvalTitle.setTextColor(Theme.GREEN);
                approvalRiskPill.setText("低危 · 只读");
                approvalRiskPill.setTextColor(Theme.GREEN);
                approvalRiskPill.setBackground(Theme.rounded(MainActivity.this, Theme.SURFACE, Theme.GREEN, 99));
                approvalRiskPill.setVisibility(View.VISIBLE);
            } else if ("critical".equals(r)) {
                liveDot.setBackground(Theme.circle(Theme.RED));
                approvalCard.setBackground(Theme.rounded(MainActivity.this, Theme.RED_BG, Theme.RED, 16));
                approvalShield.setColorFilter(Theme.RED);
                approvalTitle.setText("高权限变更 · 请仔细核对");
                approvalTitle.setTextColor(Theme.RED);
                approvalRiskPill.setText("极高危");
                approvalRiskPill.setTextColor(Theme.RED);
                approvalRiskPill.setBackground(Theme.rounded(MainActivity.this, Theme.SURFACE, Theme.RED, 99));
                approvalRiskPill.setVisibility(View.VISIBLE);
            } else if ("high".equals(r) || "medium".equals(r)) {
                liveDot.setBackground(Theme.circle(Theme.AMBER));
                approvalCard.setBackground(Theme.rounded(MainActivity.this, Theme.AMBER_BG, Theme.AMBER, 16));
                approvalShield.setColorFilter(Theme.AMBER);
                approvalTitle.setText("需要你确认后继续");
                approvalTitle.setTextColor(Theme.AMBER);
                approvalRiskPill.setText("high".equals(r) ? "高危" : "中危");
                approvalRiskPill.setTextColor(Theme.AMBER);
                approvalRiskPill.setBackground(Theme.rounded(MainActivity.this, Theme.SURFACE, Theme.AMBER, 99));
                approvalRiskPill.setVisibility(View.VISIBLE);
            } else {
                liveDot.setBackground(Theme.circle(Theme.AMBER));
                approvalCard.setBackground(Theme.rounded(MainActivity.this, Theme.AMBER_BG, Theme.AMBER, 16));
                approvalShield.setColorFilter(Theme.AMBER);
                approvalTitle.setText("需要你确认或手动接管");
                approvalTitle.setTextColor(Theme.AMBER);
                approvalRiskPill.setVisibility(View.GONE);
            }

            approvalText.setText("第 " + step + " 步：" + pendingFullReason);
            String detail = formatApprovalActionPreview(actionObj);
            pendingFullActionDetail = detail;
            if (!detail.isEmpty()) {
                approvalActionDetail.setText(detail);
                approvalActionDetail.setVisibility(View.VISIBLE);
                if (detail.length() > 110 || detail.indexOf('\n') >= 0) {
                    approvalExpandHint.setText("点击查看完整命令（共 " + detail.length() + " 字）›");
                    approvalExpandHint.setVisibility(View.VISIBLE);
                } else {
                    approvalExpandHint.setVisibility(View.GONE);
                }
            } else {
                approvalActionDetail.setVisibility(View.GONE);
                approvalExpandHint.setVisibility(View.GONE);
            }
            approvalOptionsBox.removeAllViews();
            int optLen = options != null ? options.length() : 0;
            int added = 0;
            for (int i = 0; i < optLen; i++) {
                String opt = options.optString(i, "").trim();
                if (opt.isEmpty()) continue;
                TextView chip = Theme.pillChip(MainActivity.this, opt, Theme.SURFACE_2, Theme.ACCENT, Theme.TEXT);
                chip.setSingleLine(false);
                chip.setPadding(Theme.dp(MainActivity.this, 12), Theme.dp(MainActivity.this, 8), Theme.dp(MainActivity.this, 12), Theme.dp(MainActivity.this, 8));
                LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                if (added > 0) cLp.topMargin = Theme.dp(MainActivity.this, 6);
                final String picked = opt;
                chip.setOnClickListener(v -> submitApproval(true, false, picked));
                approvalOptionsBox.addView(chip, cLp);
                added++;
            }
            approvalOptionsBox.setVisibility(added > 0 ? View.VISIBLE : View.GONE);
            approvalScopeBtn.setVisibility(pendingScopeKey != null ? View.VISIBLE : View.GONE);

            approvalNote.setText("");
            approvalCard.setVisibility(View.VISIBLE);
            scrollToBottom();
            chatScroll.postDelayed(() -> chatScroll.fullScroll(View.FOCUS_DOWN), 80);
        }

        void hideApproval() {
            pendingReqId = null;
            pendingScopeKey = null;
            approvalCard.setVisibility(View.GONE);
        }

        void submitApproval(boolean approved) {
            submitApproval(approved, false, null);
        }

        void submitApproval(boolean approved, boolean allowSessionScope, String overrideNote) {
            String id = pendingReqId;
            if (id == null) return;
            String inputNote = approvalNote.getText().toString().trim();
            final String effectiveNote = overrideNote != null ? overrideNote.trim() : inputNote;
            final boolean scopeAllow = approved && allowSessionScope && pendingScopeKey != null;
            hideApproval();
            io.execute(() -> {
                try {
                    HarnessApi.resolveApproval(id, approved, effectiveNote, scopeAllow);
                } catch (Exception ignored) {
                }
            });
        }

        void finishSuccess(String summary, int steps, long totalPrompt, long totalCacheHit) {
            finishSuccess(summary, steps, totalPrompt, totalCacheHit, null, null);
        }

        void finishSuccess(String summary, int steps, long totalPrompt, long totalCacheHit, String sid) {
            finishSuccess(summary, steps, totalPrompt, totalCacheHit, sid, null);
        }

        void finishSuccess(
            String summary,
            int steps,
            long totalPrompt,
            long totalCacheHit,
            String sid,
            JSONArray actionCards
        ) {
            clearStreamingPreview();
            continueCard.setVisibility(View.GONE);
            long p = totalPrompt > 0 ? totalPrompt : promptTokens;
            long c = totalCacheHit > 0 ? totalCacheHit : cacheHitTokens;
            String cacheStr = p > 0 ? (" · 缓存命中 " + Math.round((c * 100.0) / p) + "%") : "";
            liveDot.setBackground(Theme.circle(Theme.GREEN));
            accordionTitle.setText("已完成 " + steps + " 步手机操作" + cacheStr);
            answerView.setText(MarkdownRenderer.render(summary));
            answerView.setTextColor(Theme.TEXT);
            answerView.setVisibility(View.VISIBLE);

            actionCardsContainer.removeAllViews();
            int cardLen = actionCards != null ? actionCards.length() : 0;
            int addedCards = 0;
            for (int i = 0; i < cardLen; i++) {
                JSONObject card = actionCards.optJSONObject(i);
                if (card == null) continue;
                String label = card.optString("label", "").trim();
                String prompt = card.optString("prompt", "").trim();
                if (label.isEmpty() || prompt.isEmpty()) continue;
                TextView pill = Theme.pillChip(MainActivity.this, "✨ " + label, Theme.SURFACE_2, Theme.ACCENT, Theme.TEXT);
                pill.setSingleLine(false);
                pill.setPadding(Theme.dp(MainActivity.this, 12), Theme.dp(MainActivity.this, 8), Theme.dp(MainActivity.this, 12), Theme.dp(MainActivity.this, 8));
                LinearLayout.LayoutParams pLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                if (addedCards > 0) pLp.topMargin = Theme.dp(MainActivity.this, 6);
                final String cardPrompt = prompt;
                pill.setOnClickListener(v -> {
                    if (taskRunning) {
                        toast("已有任务运行中");
                    } else {
                        sendTask(cardPrompt);
                    }
                });
                actionCardsContainer.addView(pill, pLp);
                addedCards++;
            }
            actionCardsContainer.setVisibility(addedCards > 0 ? View.VISIBLE : View.GONE);

            if (sid != null && !sid.isEmpty() && !"null".equals(sid)) {
                cultivateBtn.setVisibility(View.VISIBLE);
                cultivateBtn.setOnClickListener(v -> openSkillCultivate(sid));
            }
        }

        void finishMaxStepsReached(String notice, int steps, long totalPrompt, long totalCacheHit, String sid) {
            clearStreamingPreview();
            long p = totalPrompt > 0 ? totalPrompt : promptTokens;
            long c = totalCacheHit > 0 ? totalCacheHit : cacheHitTokens;
            String cacheStr = p > 0 ? (" · 缓存命中 " + Math.round((c * 100.0) / p) + "%") : "";
            liveDot.setBackground(Theme.circle(Theme.AMBER));
            accordionTitle.setText("已执行 " + steps + " 步 · 达到步数上限（点击查看步骤）" + cacheStr);
            answerView.setVisibility(View.GONE);
            continueText.setText(notice);
            continueBtn.setOnClickListener(v -> continuePausedSession(sid, null));
            continueUnlimitedBtn.setOnClickListener(v -> continuePausedSession(sid, 0));
            continueCard.setVisibility(View.VISIBLE);
            if (sid != null && !sid.isEmpty() && !"null".equals(sid)) {
                cultivateBtn.setVisibility(View.VISIBLE);
                cultivateBtn.setOnClickListener(v -> openSkillCultivate(sid));
            }
        }

        void hideContinueCard() {
            continueCard.setVisibility(View.GONE);
        }

        void finishError(String msg) {
            clearStreamingPreview();
            continueCard.setVisibility(View.GONE);
            liveDot.setBackground(Theme.circle(Theme.RED));
            accordionTitle.setText("任务未完成（点击查看步骤）");
            answerView.setText(msg);
            answerView.setTextColor(Theme.RED);
            answerView.setVisibility(View.VISIBLE);
        }
    }

    static String formatMaxStepsNotice(String rawSummary, int totalSteps) {
        if (rawSummary == null || rawSummary.trim().isEmpty()
            || rawSummary.trim().startsWith("reached max_steps")) {
            return "已达到单次任务步数上限（已执行 " + totalSteps + " 步），任务已暂停。点击下方「继续执行」可接着当前进度继续运行，或选择「无限制继续」。";
        }
        return rawSummary.trim();
    }

    static String formatStatusErrorNotice(String status, String rawSummary) {
        String s = rawSummary == null ? "" : rawSummary.trim();
        if ("cancelled".equals(status)) {
            if (s.isEmpty() || "cancelled by user or hardware kill switch".equals(s)) {
                return "[已取消] 任务已被用户或硬件急停中断";
            }
            if (s.startsWith("cancelled")) {
                return "[已取消] 任务已取消";
            }
            return "[已取消] " + s;
        }
        if ("failed".equals(status)) {
            String base;
            if (s.startsWith("model call error:")) {
                base = "[执行失败] 模型调用失败：" + s.substring("model call error:".length()).trim();
            } else if (s.startsWith("initial screen observation failed:")) {
                base = "[执行失败] 初始屏幕观察失败：" + s.substring("initial screen observation failed:".length()).trim();
            } else if (s.startsWith("stopped: exceeded max_prompt_tokens budget")) {
                return "[已停止] 超出单次任务 Prompt Token 预算";
            } else {
                base = s.isEmpty() ? "[执行失败] 任务未能完成" : ("[执行失败] " + s);
            }
            String lower = s.toLowerCase();
            if (lower.contains("tool_call_id")
                || lower.contains("insufficient tool messages")
                || (lower.contains("tool_use") && lower.contains("tool_result"))) {
                return base + "\n\n提示：当前会话的工具调用上下文不完整，建议点击右上角「新建对话」后重试。";
            }
            return base;
        }
        if ("max_steps_reached".equals(status)) {
            return formatMaxStepsNotice(s, 0);
        }
        return s.isEmpty() ? "任务未完成" : ("[" + status + "] " + s);
    }

    // === Friendly Chinese Action Formatting ===

    static String formatRiskBadge(String risk) {
        if (risk == null || risk.isEmpty() || "null".equals(risk)) return "";
        String r = risk.toLowerCase();
        if ("critical".equals(r)) return " [极高危]";
        if ("high".equals(r)) return " [高危]";
        if ("medium".equals(r)) return " [中危]";
        if ("low".equals(r)) return " [低危·只读]";
        return "";
    }

    static String formatApprovalActionPreview(JSONObject actionObj) {
        if (actionObj == null) return "";
        String kind = actionObj.optString("action", "");
        if ("shell".equals(kind)) {
            return (actionObj.optBoolean("as_root", false) ? "[ROOT] $ " : "$ ")
                + actionObj.optString("command", "");
        }
        if ("ksu_module".equals(kind)) {
            return "ksud module " + actionObj.optString("operation", "")
                + " " + actionObj.optString("target", "");
        }
        if ("download_github_release".equals(kind)) {
            return "GitHub: " + actionObj.optString("repo", "")
                + (actionObj.has("asset_pattern") ? " (" + actionObj.optString("asset_pattern", "") + ")" : "");
        }
        if ("dev_install_sdk".equals(kind)) {
            String loc = actionObj.optString("local_archive", "").trim();
            if (!loc.isEmpty()) return "SDK Archive: " + loc;
            return "GitHub SDK: " + actionObj.optString("repo", "");
        }
        if ("dev_build_apk".equals(kind)) {
            return "Build & Install APK: " + actionObj.optString("project_id", "");
        }
        if ("open_uri".equals(kind)) {
            return "URI: " + actionObj.optString("uri", "");
        }
        if ("tap".equals(kind) || "double_tap".equals(kind) || "long_press".equals(kind)) {
            if (!actionObj.isNull("element_id")) {
                return kind + " element #" + actionObj.optInt("element_id");
            }
            return kind + " (" + actionObj.optInt("x") + ", " + actionObj.optInt("y") + ")";
        }
        if ("ask_user".equals(kind)) {
            return "";
        }
        return actionObj.toString();
    }

    static String formatActionHuman(String name, String argsJson) {
        try {
            JSONObject a = (argsJson == null || argsJson.isEmpty()) ? new JSONObject() : new JSONObject(argsJson);
            switch (name) {
                case "launch_app": return "打开应用「" + a.optString("query") + "」";
                case "open_uri": return "跳转链接 " + a.optString("uri");
                case "tap":
                    if (a.has("element_id")) return "点击元素 #" + a.optInt("element_id");
                    return "点击坐标 (" + a.optInt("x") + "," + a.optInt("y") + ")";
                case "double_tap":
                    if (a.has("element_id")) return "双击元素 #" + a.optInt("element_id");
                    return "双击坐标 (" + a.optInt("x") + "," + a.optInt("y") + ")";
                case "long_press": return "长按屏幕";
                case "scroll_element":
                    return "向" + a.optString("direction", "down") + "滚动"
                        + (a.has("element_id") ? "容器 #" + a.optInt("element_id") : "屏幕");
                case "swipe":
                    return a.optInt("y1") > a.optInt("y2") ? "向上滑动翻页" : "向下滑动屏幕";
                case "type_text": return "输入「" + a.optString("text") + "」";
                case "press_key":
                    String k = a.optString("key");
                    if ("BACK".equals(k)) return "返回上一页";
                    if ("HOME".equals(k)) return "回到桌面";
                    if ("ENTER".equals(k)) return "按下回车";
                    return "按键 " + k;
                case "wake_screen": return "唤醒手机屏幕";
                case "inspect_screen_visual": return "视觉识别当前屏幕";
                case "read_notifications": return "读取系统通知栏";
                case "clipboard":
                    return "get".equals(a.optString("operation")) ? "读取剪贴板" : "写入剪贴板";
                case "wait": return "等待页面加载";
                case "probe_system":
                    String sc = a.optString("scope", "all");
                    if ("battery".equals(sc)) return "直读内核电池电量计";
                    if ("hardware".equals(sc)) return "探测 SoC / CPU / GPU 硬件";
                    if ("ksu".equals(sc)) return "检查 KernelSU 与已装模块";
                    return "探测系统底层与 Root 环境";
                case "create_ksu_module":
                    return "打包 KSU 模块「" + a.optString("name", a.optString("id")) + "」";
                case "ksu_module":
                    return "KernelSU 模块 " + a.optString("operation") + " " + a.optString("target");
                case "download_github_release":
                    return "下载 GitHub Release (" + a.optString("repo") + ")";
                case "shell":
                    String purpose = a.optString("purpose", "").trim();
                    String prefix = a.optBoolean("as_root", false) ? "Root Shell：" : "Shell：";
                    if (!purpose.isEmpty()) {
                        return prefix + purpose;
                    }
                    String cmd = a.optString("command", "");
                    if (cmd.length() > 64) cmd = cmd.substring(0, 63) + "…";
                    return prefix + cmd;
                case "list_skills":
                    return "检索技能库";
                case "load_skill":
                    return "载入 Skill「" + a.optString("skill_id") + "」";
                case "save_skill":
                    return "保存/进化 Skill「" + a.optString("name", a.optString("id")) + "」";
                case "record_skill_lesson":
                    return "记录 Skill 避坑经验";
                case "dev_sdk_status":
                    return "检查本地 Android 编译工具链";
                case "dev_install_sdk":
                    return "安装本地原生编译 SDK";
                case "dev_init_project":
                    return "lsposed".equalsIgnoreCase(a.optString("template", ""))
                        ? "创建 LSPosed 模块「" + a.optString("project_id") + "」"
                        : "创建原生工程「" + a.optString("project_id") + "」";
                case "dev_list_files":
                    return "列出工程文件";
                case "dev_read_file":
                    return "读取代码 " + a.optString("path");
                case "dev_write_file":
                    return "写入代码 " + a.optString("path");
                case "dev_edit_file":
                    return "修改代码 " + a.optString("path");
                case "dev_build_apk":
                    return (a.optBoolean("install", false) ? "编译并安装 APK「" : "编译 APK「")
                        + a.optString("project_id") + "」";
                case "dev_read_logcat":
                    return "读取 Logcat 日志";
                case "dev_inspect_app":
                    return "探测目标应用与 LSPosed 日志";
                case "virtual_display":
                    return "虚拟屏控制 (" + a.optString("operation") + ")";
                case "probe_forensics":
                    return "功耗/唤醒/帧率采样 (" + a.optString("focus", "all") + ")";
                case "kvm_status":
                    return "探测 L3 物理 KVM 与 USB 状态";
                case "kvm_usb_gadget":
                    return "restore".equalsIgnoreCase(a.optString("profile"))
                        ? "安全恢复手机默认 USB 模式"
                        : "切换 USB Gadget 模式 (" + a.optString("profile") + ")";
                case "kvm_iso":
                    return "USB 虚拟光驱 (" + a.optString("operation") + ")";
                case "kvm_capture_camera":
                    return "拍照观察外接电脑屏幕";
                case "kvm_hid_key":
                    return "物理键盘按键 (" + a.optString("keys") + ")";
                case "kvm_hid_type":
                    return "物理键盘输入 ASCII 文本";
                case "kvm_hid_mouse":
                    return "jiggle".equalsIgnoreCase(a.optString("operation"))
                        ? "物理鼠标防锁屏轻晃"
                        : "物理鼠标 (" + a.optString("operation") + ")";
                case "read_spilled_output": return "分页检索长输出 (" + a.optString("spill_id") + ")";
                case "memory_save": return "写入小本本记忆「" + a.optString("key") + "」";
                case "memory_search": return "检索小本本记忆 (" + a.optString("query", "") + ")";
                case "memory_delete": return "删除记忆 (" + a.optString("id") + ")";
                case "update_todo": return "更新任务清单进度";
                case "job_start": return "启动后台长任务「" + a.optString("label", a.optString("kind")) + "」";
                case "job_status": return "查询后台任务进度";
                case "job_cancel": return "取消后台任务 (" + a.optString("job_id") + ")";
                case "delegate_subagent":
                    return (a.optBoolean("virtual_display", false) ? "后台虚拟屏委派子Agent：" : "委派子Agent：")
                        + a.optString("goal", "");
                case "mcp_list_tools": return "列出外部 MCP 服务工具";
                case "mcp_call_tool":
                    return "调用外部 MCP「" + a.optString("server_id") + "/" + a.optString("tool_name") + "」";
                case "ask_user": return "请求人工接管";
                case "done": return "整理结果并完成";
                case "fail": return "中止任务";
                default: return name;
            }
        } catch (Exception e) {
            return name;
        }
    }

    static String shortAppLabel(String pkg) {
        if (pkg == null) return "桌面";
        if (pkg.contains("settings")) return "系统设置";
        if (pkg.equals("com.tencent.mm")) return "微信";
        if (pkg.contains("Alipay")) return "支付宝";
        if (pkg.contains("meituan")) return "美团";
        if (pkg.contains("autonavi")) return "高德地图";
        if (pkg.contains("kernelsu")) return "KernelSU";
        if (pkg.contains("launcher") || pkg.contains("home")) return "桌面";
        int idx = pkg.lastIndexOf('.');
        return idx >= 0 ? pkg.substring(idx + 1) : pkg;
    }

    private void toast(String msg) {
        Toast.makeText(this, msg, Toast.LENGTH_SHORT).show();
    }
}
