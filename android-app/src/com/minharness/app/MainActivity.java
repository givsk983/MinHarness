package com.minharness.app;

import android.Manifest;
import android.animation.Animator;
import android.animation.AnimatorListenerAdapter;
import android.animation.ObjectAnimator;
import android.app.Activity;
import android.content.ContentValues;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.provider.MediaStore;
import android.provider.Settings;
import android.text.TextUtils;
import android.util.Base64;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.WindowInsets;
import android.view.animation.DecelerateInterpolator;
import android.widget.EditText;
import android.widget.FrameLayout;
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
    private static final int REQ_LOCAL_NETWORK = 2003;
    private static final int REQ_PICK_ATTACHMENT = 2004;
    private static final int REQ_AUDIO = 2005;
    private static final int REQ_CAMERA_ATTACH_PERM = 2006;
    private static final int REQ_CAPTURE_PHOTO = 2007;
    private static final int REQ_PICK_IMAGE = 2008;
    private static final int REQ_OVERLAY_VDISPLAY_PREVIEW = 2009;
    private static final String PERM_ACCESS_LOCAL_NETWORK = "android.permission.ACCESS_LOCAL_NETWORK";
    public static final String ACTION_QUICK_ASK = "com.minharness.app.ACTION_QUICK_ASK";
    public static final String EXTRA_QUICK_ASK = "extra_quick_ask";
    public static final String EXTRA_REQUEST_AUDIO_PERM = "extra_request_audio_perm";

    private final ExecutorService io = Executors.newFixedThreadPool(4);
    private final List<Bitmap> trackedBitmaps = new ArrayList<>();
    private final HashSet<String> appliedEventKeys = new HashSet<>();

    // Top bar
    private View topBar;
    private View statusDot;
    private TextView modelPillText;
    private ImageView overlayHeaderIcon;

    // Main content layers
    private ScrollView welcomeScroll;
    private LinearLayout welcomeLayer;
    private TextView welcomeGreetingTitle;
    private TextView welcomeGreetingSub;
    private TextView deviceSubtext;
    private ScrollView chatScroll;
    private LinearLayout chatContainer;

    // Bottom composer pill
    private ComposerController composer;
    private Uri pendingCameraUri = null;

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
    private final AssistantTurnView.Host turnHost = new AssistantTurnView.Host() {
        @Override
        public void scrollToBottom(boolean delayed) {
            MainActivity.this.scrollToBottom();
            if (delayed) {
                chatScroll.postDelayed(() -> chatScroll.fullScroll(View.FOCUS_DOWN), 80);
            }
        }

        @Override
        public boolean isTaskRunning() {
            return taskRunning;
        }

        @Override
        public void onToast(String msg) {
            toast(msg);
        }

        @Override
        public void onSendActionCardPrompt(String prompt) {
            sendTask(prompt);
        }

        @Override
        public void onContinuePausedSession(String sessionId, Integer overrideMaxSteps) {
            continuePausedSession(sessionId, overrideMaxSteps);
        }

        @Override
        public void onOpenSkillCultivate(String sessionId) {
            openSkillCultivate(sessionId);
        }
    };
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
    private int greetingSeed = new java.util.Random().nextInt(100000);
    private String selectedSkillId = null;
    private String selectedSkillName = null;
    private final Runnable previewStateListener = () -> runOnUiThread(this::syncVirtualDisplayComposerChip);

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
        FloatingControlService.addPreviewStateListener(previewStateListener);
        syncVirtualDisplayComposerChip();
        Theme.applySystemBars(getWindow(), false);
        refreshModelModePills();
        requestNotifPermissionIfNeeded();
        SentinelMonitor.start(getApplicationContext());
        bootDaemonAndConnect();
        if (savedInstanceState != null && activeSessionId != null && !activeSessionId.isEmpty()) {
            final String restoreSid = activeSessionId;
            chatScroll.postDelayed(() -> replaySessionInChat(restoreSid), 350);
        }
        handleIncomingIntent(getIntent());
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        handleIncomingIntent(intent);
    }

    private void handleIncomingIntent(Intent intent) {
        if (intent == null) return;
        if (intent.getBooleanExtra(EXTRA_REQUEST_AUDIO_PERM, false)) {
            intent.removeExtra(EXTRA_REQUEST_AUDIO_PERM);
            if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, REQ_AUDIO);
            }
            return;
        }
        if (ACTION_QUICK_ASK.equals(intent.getAction()) || intent.getBooleanExtra(EXTRA_QUICK_ASK, false)) {
            intent.removeExtra(EXTRA_QUICK_ASK);
            if (composer != null) {
                composer.focusInput();
            }
            return;
        }
        if (ShareIntentRouter.isShareOrProcessIntent(intent)) {
            ShareIntentRouter.handleIncoming(this, intent, io, new ShareIntentRouter.Callbacks() {
                @Override
                public void onRunShareTask(String prompt, JSONArray attachments, boolean preferAssistantProfile) {
                    if (taskRunning) {
                        toast("已有任务运行中，内容已填入输入框可供插话或稍后发送");
                        if (composer != null) {
                            composer.setInputText(prompt);
                        }
                        return;
                    }
                    String prof = preferAssistantProfile ? "assistant" : null;
                    String obs = preferAssistantProfile ? "lazy" : null;
                    sendTaskWithPractice(prompt, null, null, attachments, prof, obs);
                }

                @Override
                public void onFillComposer(String text, JSONArray attachments) {
                    if (composer != null) {
                        if (text != null && !text.isEmpty()) {
                            composer.setInputText(text);
                        }
                        if (attachments != null) {
                            for (int i = 0; i < attachments.length(); i++) {
                                composer.addAttachment(attachments.optJSONObject(i));
                            }
                        }
                        composer.focusInput();
                    }
                }

                @Override
                public void onToast(String msg) {
                    toast(msg);
                }
            });
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == REQ_AUDIO) {
            boolean granted = grantResults != null && grantResults.length > 0
                && grantResults[0] == PackageManager.PERMISSION_GRANTED;
            toast(granted ? "已授予麦克风权限，可长按悬浮窗说话按钮输入" : "未授予麦克风权限，语音输入不可用");
        } else if (requestCode == REQ_CAMERA_ATTACH_PERM) {
            boolean granted = grantResults != null && grantResults.length > 0
                && grantResults[0] == PackageManager.PERMISSION_GRANTED;
            if (granted) {
                launchCameraCapture();
            } else {
                toast("未授予相机权限，无法拍照");
            }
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
        syncVirtualDisplayComposerChip();
        if (welcomeScroll != null && welcomeScroll.getVisibility() == View.VISIBLE) {
            refreshHomeGreeting();
        }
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
        FloatingControlService.removePreviewStateListener(previewStateListener);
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
        } else if (requestCode == REQ_OVERLAY_VDISPLAY_PREVIEW) {
            if (Settings.canDrawOverlays(this)) {
                showVirtualDisplayPreview();
            } else {
                toast("未授予悬浮窗权限，无法开启虚拟屏预览小窗");
            }
        } else if (requestCode == REQ_CAPTURE_PHOTO) {
            final Uri capturedUri = pendingCameraUri;
            pendingCameraUri = null;
            if (resultCode == RESULT_OK) {
                io.execute(() -> {
                    JSONObject att = null;
                    if (capturedUri != null) {
                        att = AttachmentHelper.fromUri(this, capturedUri);
                    }
                    if (att == null && data != null && data.getExtras() != null) {
                        Object thumb = data.getExtras().get("data");
                        if (thumb instanceof Bitmap) {
                            att = AttachmentHelper.fromBitmap((Bitmap) thumb, "camera_photo.jpg");
                        }
                    }
                    if (att != null) {
                        final JSONObject finalAtt = att;
                        runOnUiThread(() -> {
                            if (composer != null) composer.addAttachment(finalAtt);
                        });
                    } else {
                        runOnUiThread(() -> toast("未能读取拍摄的照片"));
                    }
                });
            } else if (capturedUri != null) {
                try {
                    getContentResolver().delete(capturedUri, null, null);
                } catch (Exception ignored) {
                }
            }
        } else if ((requestCode == REQ_PICK_ATTACHMENT || requestCode == REQ_PICK_IMAGE)
            && resultCode == RESULT_OK && data != null) {
            List<Uri> picked = new ArrayList<>();
            if (data.getClipData() != null) {
                for (int i = 0; i < data.getClipData().getItemCount(); i++) {
                    Uri u = data.getClipData().getItemAt(i).getUri();
                    if (u != null) picked.add(u);
                }
            } else if (data.getData() != null) {
                picked.add(data.getData());
            }
            if (!picked.isEmpty()) {
                io.execute(() -> {
                    int added = 0;
                    for (Uri u : picked) {
                        JSONObject att = AttachmentHelper.fromUri(this, u);
                        if (att != null) {
                            added++;
                            final JSONObject finalAtt = att;
                            runOnUiThread(() -> {
                                if (composer != null) composer.addAttachment(finalAtt);
                            });
                        }
                    }
                    if (added == 0) {
                        runOnUiThread(() -> toast("所选文件暂不支持读取（支持图片与文本/代码/日志）"));
                    }
                });
            }
        }
    }

    private void showAttachmentPickerSheet() {
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(this);
        UiSheets.addHandle(this, host.sheet);
        UiSheets.addSheetTitle(this, host.sheet, "添加附件");

        LinearLayout body = new LinearLayout(this);
        body.setOrientation(LinearLayout.VERTICAL);

        View cameraRow = UiSheets.makeActionRow(this, "拍照", "调用系统相机拍摄照片并附带发送");
        cameraRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            capturePhotoClicked();
        });
        body.addView(cameraRow);

        View imageRow = UiSheets.makeActionRow(this, "图片", "从相册选择一张或多张图片");
        imageRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            pickImagesClicked();
        });
        UiSheets.addWithTopMargin(body, imageRow, 8);

        View fileRow = UiSheets.makeActionRow(this, "文件", "选择文档、代码、日志等本机文件");
        fileRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            pickFilesClicked();
        });
        UiSheets.addWithTopMargin(body, fileRow, 8);

        UiSheets.addWithTopMargin(host.sheet, body, 12);
        host.show();
    }

    private void capturePhotoClicked() {
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{Manifest.permission.CAMERA}, REQ_CAMERA_ATTACH_PERM);
            return;
        }
        launchCameraCapture();
    }

    private void launchCameraCapture() {
        Intent cam = new Intent(MediaStore.ACTION_IMAGE_CAPTURE);
        pendingCameraUri = null;
        try {
            ContentValues cv = new ContentValues();
            cv.put(MediaStore.Images.Media.DISPLAY_NAME, "minharness_" + System.currentTimeMillis() + ".jpg");
            cv.put(MediaStore.Images.Media.MIME_TYPE, "image/jpeg");
            cv.put(MediaStore.Images.Media.RELATIVE_PATH, Environment.DIRECTORY_PICTURES + "/MinHarness");
            Uri uri = getContentResolver().insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, cv);
            if (uri != null) {
                pendingCameraUri = uri;
                cam.putExtra(MediaStore.EXTRA_OUTPUT, uri);
                cam.addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION | Intent.FLAG_GRANT_READ_URI_PERMISSION);
            }
        } catch (Exception ignored) {
        }
        try {
            startActivityForResult(cam, REQ_CAPTURE_PHOTO);
        } catch (Exception e) {
            if (pendingCameraUri != null) {
                try {
                    getContentResolver().delete(pendingCameraUri, null, null);
                } catch (Exception ignored) {
                }
                pendingCameraUri = null;
            }
            toast("无法打开系统相机: " + e.getMessage());
        }
    }

    private void pickImagesClicked() {
        if (Build.VERSION.SDK_INT >= 33) {
            try {
                Intent pick = new Intent(MediaStore.ACTION_PICK_IMAGES);
                pick.setType("image/*");
                pick.putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX, 6);
                startActivityForResult(pick, REQ_PICK_IMAGE);
                return;
            } catch (Exception ignored) {
            }
        }
        Intent i = new Intent(Intent.ACTION_GET_CONTENT);
        i.addCategory(Intent.CATEGORY_OPENABLE);
        i.setType("image/*");
        i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        try {
            startActivityForResult(i, REQ_PICK_IMAGE);
        } catch (Exception e) {
            toast("无法打开图片选择器: " + e.getMessage());
        }
    }

    private void pickFilesClicked() {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        i.addCategory(Intent.CATEGORY_OPENABLE);
        i.setType("*/*");
        i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        try {
            startActivityForResult(i, REQ_PICK_ATTACHMENT);
        } catch (Exception e) {
            toast("无法打开文件选择器: " + e.getMessage());
        }
    }

    private void buildUi() {
        FrameLayout rootFrame = new FrameLayout(this);
        rootFrame.setBackgroundColor(Theme.BG);

        // === Main Vertical Column ===
        LinearLayout mainCol = new LinearLayout(this);
        mainCol.setOrientation(LinearLayout.VERTICAL);
        mainCol.setBackgroundColor(Theme.BG);

        // Edge-to-edge Android 16/17 insets (status bar + nav bar + cutout + keyboard)
        mainCol.setOnApplyWindowInsetsListener((v, insets) -> {
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets sb = insets.getInsets(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.ime() | WindowInsets.Type.displayCutout()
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

        composer = new ComposerController(this, new ComposerController.Callbacks() {
            @Override public void onPickAttachment() { showAttachmentPickerSheet(); }
            @Override public void onOpenModelMode() { openModelModeSheet(); }
            @Override public void onToggleVirtualDisplayPreview() { toggleVirtualDisplayPreview(); }
            @Override public void onSendText(String text) { sendTask(text); }
            @Override public void onSteerText(String text) { steerCurrentTask(text); }
            @Override public void onStopTask() { stopCurrentTask(); }
        });
        mainCol.addView(composer.getView());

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
        topBar = bar;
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

        welcomeGreetingTitle = new TextView(this);
        welcomeGreetingTitle.setTextColor(Theme.TEXT);
        welcomeGreetingTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 24);
        welcomeGreetingTitle.setTypeface(Typeface.DEFAULT_BOLD);
        welcomeGreetingTitle.setGravity(Gravity.CENTER);
        welcomeGreetingTitle.setLineSpacing(0f, 1.2f);
        LinearLayout.LayoutParams gLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        gLp.topMargin = Theme.dp(this, 20);
        box.addView(welcomeGreetingTitle, gLp);

        welcomeGreetingSub = new TextView(this);
        welcomeGreetingSub.setTextColor(Theme.TEXT_SOFT);
        welcomeGreetingSub.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        welcomeGreetingSub.setGravity(Gravity.CENTER);
        welcomeGreetingSub.setLineSpacing(0f, 1.35f);
        int subHPad = Theme.dp(this, 12);
        welcomeGreetingSub.setPadding(subHPad, 0, subHPad, 0);
        LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        subLp.topMargin = Theme.dp(this, 10);
        box.addView(welcomeGreetingSub, subLp);

        deviceSubtext = new TextView(this);
        deviceSubtext.setText("正在连接本机 Rust Root 引擎…");
        deviceSubtext.setTextColor(Theme.MUTED);
        deviceSubtext.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        deviceSubtext.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams sLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        sLp.topMargin = Theme.dp(this, 18);
        sLp.bottomMargin = Theme.dp(this, 8);
        box.addView(deviceSubtext, sLp);

        refreshHomeGreeting();

        return box;
    }

    private void refreshHomeGreeting() {
        if (welcomeGreetingTitle == null || welcomeGreetingSub == null) return;
        HomeGreeting.Greeting g = HomeGreeting.resolve(java.util.Calendar.getInstance(), greetingSeed);
        welcomeGreetingTitle.setText(g.title);
        welcomeGreetingSub.setText(g.subtitle);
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
        greetingSeed++;
        refreshHomeGreeting();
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

    private void requestLocalNetworkPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= 37) {
            try {
                if (checkSelfPermission(PERM_ACCESS_LOCAL_NETWORK) != PackageManager.PERMISSION_GRANTED) {
                    requestPermissions(new String[]{PERM_ACCESS_LOCAL_NETWORK}, REQ_LOCAL_NETWORK);
                }
            } catch (Throwable ignored) {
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
            boolean runningAny = status.optBoolean("running", false);
            JSONArray runningTasks = status.optJSONArray("running_tasks");
            String runningSid = status.optString("active_session_id", "");
            String lastSid = status.optString("last_session_id", "");
            String activeChatSid = (activeSessionId != null && !activeSessionId.isEmpty() && !"null".equals(activeSessionId))
                ? activeSessionId
                : null;
            boolean sessionRunning = false;
            if (runningTasks != null && runningTasks.length() > 0) {
                for (int i = 0; i < runningTasks.length(); i++) {
                    JSONObject rt = runningTasks.optJSONObject(i);
                    if (rt == null) continue;
                    String rsid = rt.optString("session_id", "");
                    if (activeChatSid != null && activeChatSid.equals(rsid)) {
                        sessionRunning = true;
                        break;
                    }
                }
                if (activeChatSid == null && !runningSid.isEmpty() && !"null".equals(runningSid)) {
                    sessionRunning = runningAny;
                }
            } else {
                sessionRunning = runningAny && (activeChatSid == null || activeChatSid.equals(runningSid));
            }
            final boolean running = sessionRunning;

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
                    if (running && !runningSid.isEmpty() && !"null".equals(runningSid)
                        && (activeChatSid == null || activeChatSid.equals(runningSid))) {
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
        if (composer != null) {
            composer.updateModeChip(formatModeDisplay(currentMode));
            boolean isOff = "off".equals(currentThinking) || "none".equals(currentThinking);
            composer.updateThinkingChip(formatThinkingChip(currentThinking), isOff);
        }
        updateKvmIndicators();
    }

    private void updateSendButtonState() {
        if (composer != null) {
            composer.updateSendButtonState();
        }
    }

    private void setTaskRunning(boolean running) {
        taskRunning = running;
        if (composer != null) {
            composer.setTaskRunning(running);
        }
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
        JSONArray composerAtts = composer != null ? composer.consumeAttachments() : new JSONArray();
        sendTaskWithPractice(task, practiceSkillId, overrideMaxSteps, composerAtts, null, null);
    }

    private void sendTaskWithPractice(
        String task,
        String practiceSkillId,
        Integer overrideMaxSteps,
        JSONArray explicitAttachments,
        String overrideProfile,
        String overrideObserveMode
    ) {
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
        final JSONArray attsToSend = (explicitAttachments != null && explicitAttachments.length() > 0)
            ? explicitAttachments
            : null;
        StringBuilder bubbleText = new StringBuilder(task);
        if (attsToSend != null) {
            bubbleText.append("\n");
            for (int i = 0; i < attsToSend.length(); i++) {
                bubbleText.append(i == 0 ? "附件：" : " · ")
                    .append(AttachmentHelper.formatChipLabel(attsToSend.optJSONObject(i)));
            }
        }
        showChatLayer();
        appendUserBubble(bubbleText.toString());
        activeTurn = appendAssistantTurn();
        activeTurnHasEvents = false;
        pendingLaunchTask = task;
        taskLaunchInFlight = true;
        final boolean useVDisplay = isVirtualDisplayMode();
        activeTurn.setRunningStatus(
            useVDisplay
                ? ("正在后台虚拟屏连接 " + UiSheets.shortProviderLabel(currentProviderName) + "…")
                : ("正在连接 " + UiSheets.shortProviderLabel(currentProviderName) + "…")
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
        if (useVDisplay
            && FloatingControlService.isVirtualDisplayAutoPreview(this)
            && Settings.canDrawOverlays(this)) {
            showVirtualDisplayPreview();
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
                    useVDisplay,
                    overrideProfile,
                    overrideObserveMode,
                    attsToSend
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
                    String returnedSid = r.optString("session_id", "");
                    if (!returnedSid.isEmpty() && !"null".equals(returnedSid)) {
                        runOnUiThread(() -> {
                            if (activeTurn == launchedTurn) {
                                activeSessionId = returnedSid;
                            }
                        });
                    }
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

    private void steerCurrentTask(String text) {
        if (text == null || text.trim().isEmpty()) return;
        String sid = activeSessionId;
        if (sid == null || sid.isEmpty() || "null".equals(sid)) {
            toast("当前会话尚未分配 ID，请稍等一秒再插话");
            return;
        }
        final String clean = text.trim();
        appendUserBubble("💬 " + clean);
        scrollToBottom();
        io.execute(() -> {
            try {
                JSONObject r = HarnessApi.steerTask(sid, clean);
                if (!r.optBoolean("ok", false)) {
                    String err = r.optString("error", "插话发送失败");
                    runOnUiThread(() -> toast(err));
                }
            } catch (Exception e) {
                runOnUiThread(() -> toast("插话失败: " + e.getMessage()));
            }
        });
    }

    private void stopCurrentTask() {
        final String targetSid = (activeSessionId != null && !activeSessionId.isEmpty() && !"null".equals(activeSessionId))
            ? activeSessionId
            : null;
        io.execute(() -> {
            try {
                HarnessApi.stopTask(targetSid);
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
            String chSummary = "配置远程聊天入口、运行中 steer 插话与主动汇报";
            try {
                JSONObject r = HarnessApi.getConfig();
                if (r.optJSONObject("config") != null) cur = r.getJSONObject("config");
                cachedSkills = HarnessApi.listSkills();
                JSONArray chs = HarnessApi.listChannels();
                if (chs.length() > 0) {
                    int runningCh = 0;
                    for (int i = 0; i < chs.length(); i++) {
                        JSONObject c = chs.optJSONObject(i);
                        JSONObject rt = c != null ? c.optJSONObject("runtime") : null;
                        if (rt != null && "running".equals(rt.optString("status"))) runningCh++;
                    }
                    chSummary = "已配置 " + chs.length() + " 个通道 · " + runningCh + " 个运行中";
                }
            } catch (Exception ignored) {
            }
            final JSONObject cfg = cur;
            final String finalChSummary = chSummary;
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
                st.overlayStyle = FloatingControlService.resolveEffectiveStyle(this);
                st.liveUpdatesEnabled = FloatingControlService.isLiveUpdatesEnabled(this);
                st.liveUpdatesSupported = LiveUpdateNotifier.isSupported();
                st.liveUpdatesGranted = LiveUpdateNotifier.canPostPromoted(this);
                st.geekToolsEnabled = cfg.optBoolean("include_shell_tool", true);
                st.visionEnabled = cfg.optBoolean("enable_vision", false);
                st.volumeKillswitchEnabled = cfg.optBoolean("enable_volume_killswitch", true);
                st.virtualDisplayMode = isVirtualDisplayMode();
                st.virtualDisplayAutoPreview = FloatingControlService.isVirtualDisplayAutoPreview(this);
                st.serverBindAddr = DaemonManager.getBindAddr(this);
                String pModel = cfg.optString("planner_model", "").trim();
                String eModel = cfg.optString("executor_model", "").trim();
                String vModel = cfg.optString("vision_model", "").trim();
                boolean somOn = cfg.optBoolean("enable_som_overlay", true);
                if (!pModel.isEmpty() || !eModel.isEmpty() || !vModel.isEmpty()) {
                    st.routingSummary = "异构分工已启用" + (somOn ? " · SoM 已开启" : " · SoM 已关闭");
                } else {
                    st.routingSummary = "单模型模式（可配规划/执行/视觉脑）" + (somOn ? " · SoM 已开启" : "");
                }
                st.channelsSummary = finalChSummary;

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
                    public void onOpenScheduler() {
                        SchedulerSheet.show(MainActivity.this, io, MainActivity.this::toast);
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
                    public void onOpenModelRouting() {
                        ModelRoutingSheet.show(MainActivity.this, io, MainActivity.this::toast);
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
                    public void onToggleVirtualDisplayAutoPreview(boolean enabled) {
                        FloatingControlService.setVirtualDisplayAutoPreview(MainActivity.this, enabled);
                        toast(enabled ? "已开启虚拟屏任务自动弹出预览小窗" : "已关闭自动弹出预览小窗");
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
                    public void onOpenRemoteHosts() {
                        RemoteHostsSheet.show(MainActivity.this, io, MainActivity.this::toast);
                    }

                    @Override
                    public void onOpenChannels() {
                        ChannelsSheet.show(MainActivity.this, io, MainActivity.this::toast);
                    }

                    @Override
                    public void onOpenServerPortSettings() {
                        openServerPortSheet();
                    }

                    @Override
                    public void onOpenPrivacyWebSettings() {
                        openPrivacyWebSettingsSheet();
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
                        boolean isIsland = FloatingControlService.STYLE_ISLAND.equals(style);
                        // Island and system Live Update chip both occupy the status bar: keep them mutually exclusive
                        boolean liveAutoOff = isIsland
                            && LiveUpdateNotifier.isSupported()
                            && FloatingControlService.isLiveUpdatesEnabled(MainActivity.this);
                        if (liveAutoOff) {
                            FloatingControlService.setLiveUpdatesEnabled(MainActivity.this, false);
                        }
                        syncOverlayIndicators();
                        String suffix = liveAutoOff ? "（已自动关闭系统实况胶囊，避免顶部重叠）" : "";
                        if (FloatingControlService.isRunning) {
                            Intent i = new Intent(MainActivity.this, FloatingControlService.class);
                            i.setAction(FloatingControlService.ACTION_REFRESH_CONFIG);
                            startService(i);
                            toast((isIsland ? "已切换为顶部灵动岛" : "已切换为悬浮胶囊") + suffix);
                        } else {
                            toast((isIsland ? "已设为顶部灵动岛，开启悬浮控制后生效" : "已设为悬浮胶囊，开启悬浮控制后生效") + suffix);
                        }
                    }

                    @Override
                    public void onToggleLiveUpdates(boolean enabled) {
                        FloatingControlService.setLiveUpdatesEnabled(MainActivity.this, enabled);
                        boolean islandAutoOff = enabled
                            && LiveUpdateNotifier.isSupported()
                            && FloatingControlService.STYLE_ISLAND.equals(FloatingControlService.getOverlayStyle(MainActivity.this));
                        if (islandAutoOff) {
                            FloatingControlService.setOverlayStyle(MainActivity.this, FloatingControlService.STYLE_CAPSULE);
                            syncOverlayIndicators();
                        }
                        if (FloatingControlService.isRunning) {
                            Intent i = new Intent(MainActivity.this, FloatingControlService.class);
                            i.setAction(FloatingControlService.ACTION_REFRESH_CONFIG);
                            startService(i);
                        }
                        if (enabled && LiveUpdateNotifier.isSupported() && !LiveUpdateNotifier.canPostPromoted(MainActivity.this)) {
                            toast("已开启，请在系统设置中允许「实时更新」通知");
                            LiveUpdateNotifier.openPromotionSettings(MainActivity.this);
                        } else if (islandAutoOff) {
                            toast("已开启系统实况胶囊，悬浮窗自动改为侧边胶囊（避免与顶部灵动岛重叠）");
                        } else {
                            toast(enabled ? "已开启 Android 16+ 系统实况胶囊" : "已关闭系统实况胶囊");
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

    private void openPrivacyWebSettingsSheet() {
        io.execute(() -> {
            JSONObject cfgObj;
            try {
                JSONObject res = HarnessApi.getConfig();
                cfgObj = res.optJSONObject("config");
            } catch (Exception e) {
                cfgObj = null;
            }
            final JSONObject cfg = cfgObj != null ? cfgObj : new JSONObject();
            runOnUiThread(() -> {
                UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(this);
                UiSheets.addHandle(this, host.sheet);
                UiSheets.addSheetTitle(this, host.sheet, "隐私护栏与联网搜索");

                UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(this);
                LinearLayout body = new LinearLayout(this);
                body.setOrientation(LinearLayout.VERTICAL);

                final boolean[] redactOn = {cfg.optBoolean("redact_pii_before_llm", false)};
                UiSheets.ToggleRowHolder redactRow = UiSheets.makeToggleRow(
                    this,
                    "上云前自动脱敏 PII 与密钥",
                    "隐藏 sk-/ghp_/Bearer 令牌、银行卡号、身份证号及短信验证码",
                    redactOn[0]
                );
                redactRow.row.setOnClickListener(v -> {
                    redactOn[0] = !redactOn[0];
                    redactRow.setChecked(redactOn[0]);
                });
                UiSheets.addWithTopMargin(body, redactRow.row, 10);

                JSONArray pkgArr = cfg.optJSONArray("privacy_blocked_packages");
                StringBuilder pkgSb = new StringBuilder();
                if (pkgArr != null) {
                    for (int i = 0; i < pkgArr.length(); i++) {
                        String p = pkgArr.optString(i, "").trim();
                        if (!p.isEmpty()) {
                            if (pkgSb.length() > 0) pkgSb.append('\n');
                            pkgSb.append(p);
                        }
                    }
                }
                EditText pkgsEt = UiSheets.addDarkMultilineField(
                    this,
                    body,
                    "隐私黑名单包名（每行一个，支持通配 *；命中时阻断 UI 树与截屏上云）",
                    pkgSb.toString(),
                    "com.agilebits.onepassword\ncom.icbc",
                    4
                );

                EditText searchProvEt = UiSheets.addDarkField(
                    this,
                    body,
                    "联网搜索提供商（留空默认 DuckDuckGo 免 Key；可选 tavily / brave / searxng）",
                    cfg.optString("web_search_provider", ""),
                    "duckduckgo / tavily / brave / searxng",
                    android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_VARIATION_URI
                );
                EditText searchEndpointEt = UiSheets.addDarkField(
                    this,
                    body,
                    "SearXNG 实例地址（仅 provider=searxng 时填写）",
                    cfg.optString("web_search_endpoint", ""),
                    "https://search.example.com",
                    android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_VARIATION_URI
                );
                boolean hasSearchKey = cfg.optBoolean("has_web_search_api_key", false);
                EditText searchKeyEt = UiSheets.addDarkField(
                    this,
                    body,
                    "搜索 API Key（Tavily / Brave）",
                    "",
                    hasSearchKey ? "已保存（留空保持不变）" : "留空则使用免 Key 搜索",
                    android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD
                );
                EditText visionModelEt = UiSheets.addDarkField(
                    this,
                    body,
                    "视觉兜底模型（主模型不支持识图时自动切换，如 openai:gpt-5.4 / gemini-2.5-pro）",
                    cfg.optString("vision_model", ""),
                    "留空则仅用当前主模型",
                    android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_VARIATION_URI
                );

                sv.addView(body, new FrameLayout.LayoutParams(
                    FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
                ));
                host.setScrollBody(sv, 0);

                TextView saveBtn = UiSheets.makePrimaryAction(this, "保存设置");
                saveBtn.setOnClickListener(v -> {
                    try {
                        JSONObject req = new JSONObject();
                        req.put("redact_pii_before_llm", redactOn[0]);
                        JSONArray outPkgs = new JSONArray();
                        String rawPkgs = pkgsEt.getText() != null ? pkgsEt.getText().toString() : "";
                        for (String part : rawPkgs.split("[,\\n\\r]+")) {
                            String trimmed = part.trim();
                            if (!trimmed.isEmpty()) outPkgs.put(trimmed);
                        }
                        req.put("privacy_blocked_packages", outPkgs);
                        req.put("web_search_provider", searchProvEt.getText() != null ? searchProvEt.getText().toString().trim() : "");
                        req.put("web_search_endpoint", searchEndpointEt.getText() != null ? searchEndpointEt.getText().toString().trim() : "");
                        String rawKey = searchKeyEt.getText() != null ? searchKeyEt.getText().toString().trim() : "";
                        if (!rawKey.isEmpty()) {
                            req.put("web_search_api_key", rawKey);
                        }
                        req.put("vision_model", visionModelEt.getText() != null ? visionModelEt.getText().toString().trim() : "");
                        host.dialog.dismiss();
                        io.execute(() -> {
                            try {
                                JSONObject r = HarnessApi.saveConfigJson(req);
                                runOnUiThread(() -> toast(r.optBoolean("ok", false) ? "已保存隐私与联网设置" : r.optString("error", "保存失败")));
                            } catch (Exception ex) {
                                runOnUiThread(() -> toast("保存失败: " + ex.getMessage()));
                            }
                        });
                    } catch (Exception ex) {
                        toast("参数错误: " + ex.getMessage());
                    }
                });
                UiSheets.addWithTopMargin(host.sheet, saveBtn, 14);
                host.show();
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
                info.appVersion = "0.5.2";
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
        syncVirtualDisplayComposerChip();
    }

    private void syncVirtualDisplayComposerChip() {
        if (composer != null) {
            composer.updateVirtualDisplayChip(
                isVirtualDisplayMode(),
                FloatingControlService.isVDisplayPreviewVisible()
            );
        }
    }

    private void toggleVirtualDisplayPreview() {
        if (FloatingControlService.isVDisplayPreviewVisible()) {
            hideVirtualDisplayPreview();
        } else {
            showVirtualDisplayPreview();
        }
    }

    private void showVirtualDisplayPreview() {
        if (!Settings.canDrawOverlays(this)) {
            Intent intent = new Intent(
                Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                Uri.parse("package:" + getPackageName())
            );
            startActivityForResult(intent, REQ_OVERLAY_VDISPLAY_PREVIEW);
            toast("请允许悬浮窗权限以显示虚拟屏预览小窗");
            return;
        }
        Intent svc = new Intent(this, FloatingControlService.class);
        svc.setAction(FloatingControlService.ACTION_SHOW_VDISPLAY_PREVIEW);
        if (Build.VERSION.SDK_INT >= 26) {
            startForegroundService(svc);
        } else {
            startService(svc);
        }
        if (overlayHeaderIcon != null) {
            overlayHeaderIcon.postDelayed(this::syncOverlayIndicators, 220);
        }
    }

    private void hideVirtualDisplayPreview() {
        if (!FloatingControlService.isRunning) {
            syncVirtualDisplayComposerChip();
            return;
        }
        Intent svc = new Intent(this, FloatingControlService.class);
        svc.setAction(FloatingControlService.ACTION_HIDE_VDISPLAY_PREVIEW);
        startService(svc);
    }

    private void openVirtualDisplaySheet() {
        io.execute(() -> {
            try {
                JSONObject st = HarnessApi.getVirtualDisplay();
                Bitmap preview = st.optBoolean("active", false)
                    ? HarnessApi.fetchVirtualDisplayScreenshot()
                    : null;
                final boolean previewVisible = FloatingControlService.isVDisplayPreviewVisible();
                runOnUiThread(() -> UiSheets.showVirtualDisplaySheet(this, st, preview, previewVisible, op -> {
                    if ("refresh".equals(op)) {
                        openVirtualDisplaySheet();
                        return;
                    }
                    if ("show_preview".equals(op)) {
                        showVirtualDisplayPreview();
                        return;
                    }
                    if ("hide_preview".equals(op)) {
                        hideVirtualDisplayPreview();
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
            (host, port) -> {
                if ("0.0.0.0".equals(host)) {
                    runOnUiThread(this::requestLocalNetworkPermissionIfNeeded);
                }
                io.execute(() -> {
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
            });
            }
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
            if (overlayHeaderIcon != null) {
                overlayHeaderIcon.postDelayed(this::syncOverlayIndicators, 220);
            }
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
        if (overlayHeaderIcon != null) {
            overlayHeaderIcon.postDelayed(this::syncOverlayIndicators, 220);
        }
    }

    private void syncOverlayIndicators() {
        boolean on = FloatingControlService.isRunning;
        boolean island = FloatingControlService.isIslandStyle(this);
        if (overlayHeaderIcon != null) {
            overlayHeaderIcon.setAlpha(on ? 1.0f : 0.55f);
        }
        if (topBar != null) {
            int extraTop = (on && island) ? Theme.dp(this, 36) : 0;
            topBar.setPadding(Theme.dp(this, 10), Theme.dp(this, 8) + extraTop, Theme.dp(this, 10), Theme.dp(this, 8));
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
        String sid = ev.optString("session_id", "");
        if ("null".equals(sid)) sid = "";
        if (activeSessionId != null && !activeSessionId.isEmpty() && !"null".equals(activeSessionId)) {
            if (!sid.isEmpty() && !sid.equals(activeSessionId)) {
                return;
            }
        } else if (!sid.isEmpty()) {
            if (taskLaunchInFlight || activeTurn != null) {
                activeSessionId = sid;
            } else {
                return;
            }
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
            String modelRole = ev.optString("model_role", "");
            String routedModel = ev.optString("model", "");
            String roleSuffix = "";
            if ("planner".equals(modelRole)) {
                roleSuffix = " · 规划";
            } else if ("executor".equals(modelRole)) {
                roleSuffix = " · 执行";
            } else if ("vision".equals(modelRole)) {
                roleSuffix = " · 视觉";
            }
            if (!roleSuffix.isEmpty() && !routedModel.isEmpty() && !"null".equals(routedModel)) {
                roleSuffix = roleSuffix + "(" + formatModelDisplay(routedModel) + ")";
            }
            String latencyMeta = ev.optLong("latency_ms") + "ms" + roleSuffix;
            String reasoning = ev.optString("reasoning", "");
            if (!reasoning.isEmpty() && !"null".equals(reasoning)) {
                activeTurn.addStepRow("深度思考 #" + step, latencyMeta, reasoning);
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
                        activeTurn.addStepRow("执行动作 #" + step + " · " + human, latencyMeta, inspect);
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
            if ("scheduler".equals(ev.optString("kind"))) {
                String st = ev.optString("status");
                if ("completed".equals(st) || "failed".equals(st) || "max_steps".equals(st) || "cancelled".equals(st)) {
                    LiveUpdateNotifier.postAutonomyResultNotification(
                        this,
                        "[" + st + "] " + ev.optString("label"),
                        ev.optString("output_preview", "")
                    );
                }
            }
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
        } else if ("user_steered".equals(type)) {
            if (activeTurn != null) {
                activeTurnHasEvents = true;
                activeTurn.addStepRow(
                    "💬 运行中插话 #" + ev.optInt("step"),
                    "已注入",
                    ev.optString("text", "")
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
        AssistantTurnView turn = new AssistantTurnView(this, io, turnHost);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        lp.bottomMargin = Theme.dp(this, 22);
        chatContainer.addView(turn.root, lp);
        return turn;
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
                case "observe_screen": return "按需查看当前屏幕";
                case "inspect_screen_visual": return "视觉识别当前屏幕";
                case "web_fetch": return "抓取网页 " + a.optString("url");
                case "web_search": return "联网搜索「" + a.optString("query") + "」";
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
