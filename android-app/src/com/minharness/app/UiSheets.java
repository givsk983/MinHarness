package com.minharness.app;

import android.app.Dialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.res.ColorStateList;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.ColorDrawable;
import android.net.Uri;
import android.os.Build;
import android.text.InputType;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.widget.CheckBox;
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

/**
 * Custom dark obsidian bottom-sheet modals replacing stock Android AlertDialogs.
 * Uses a full-width non-floating transparent dialog window so OEM/Android 16 floating-dialog
 * min/wrap width quirks can never squish sheet content into a narrow strip.
 */
public final class UiSheets {
    public interface ModelsRefreshResult {
        void onSuccess(JSONArray models);
        void onError(String error);
    }

    public interface ModelModeCallback {
        void onSelected(String providerId, String model, String mode, String thinkingEffort);
        void onThinkingChanged(String thinkingEffort);
        void onRefreshModels(String providerId, ModelsRefreshResult result);
        void onOpenProviderManager();
        void onOpenFullSettings();
    }

    public interface SaveConfigCallback {
        void onSave(
            String baseUrl,
            String model,
            String apiKey,
            int maxSteps,
            boolean captureScreenshots,
            String githubProxy,
            String providerDialect
        );
    }

    public static final class SettingsHubState {
        public String providerName;
        public String modelLabel;
        public String thinkingLabel;
        public String modeLabel;
        public String apiKeySummary;
        public String maxStepsLabel;
        public int skillsCount;
        public boolean skillsEnabled;
        public boolean daemonAlive;
        public boolean overlayRunning;
        public String overlayStyle;
        public boolean liveUpdatesEnabled;
        public boolean liveUpdatesSupported;
        public boolean liveUpdatesGranted;
        public boolean geekToolsEnabled;
        public boolean visionEnabled;
        public boolean volumeKillswitchEnabled;
        public boolean virtualDisplayMode;
        public boolean virtualDisplayAutoPreview;
        public String serverBindAddr;
        public String routingSummary;
        public String localLlmSummary;
        public String channelsSummary;
    }

    public interface SettingsHubCallback {
        void onOpenProviderManager();
        void onOpenSkillsHub();
        void onToggleSkills(boolean enabled);
        void onOpenScheduler();
        void onOpenApiSettings();
        void onOpenModelMode();
        void onOpenModelRouting();
        void onOpenLocalLlm();
        void onOpenAnalytics();
        void onToggleGeekTools(boolean enabled);
        void onToggleVision(boolean enabled);
        void onToggleVolumeKillswitch(boolean enabled);
        void onToggleVirtualDisplayMode(boolean enabled);
        void onToggleVirtualDisplayAutoPreview(boolean enabled);
        void onOpenVirtualDisplayManager();
        void onOpenForensics();
        void onOpenMcpAndSdk();
        void onOpenRemoteHosts();
        void onOpenChannels();
        void onOpenServerPortSettings();
        void onOpenPairingSecurity();
        void onOpenPrivacyWebSettings();
        void onOpenKvm();
        void onOpenPilot();
        void onThemeSelected(String themeMode);
        void onToggleOverlay();
        void onOverlayStyleSelected(String style);
        void onToggleLiveUpdates(boolean enabled);
        void onOpenLiveUpdatesPermission();
        void onRestartDaemon();
        void onOpenLogs();
        void onRunObserve();
        void onOpenAbout();
    }

    public static final class AboutInfo {
        public String appVersion;
        public String packageName;
        public String deviceModel;
        public String androidVersion;
        public String abi;
        public String screenResolution;
        public String kernelVersion;
        public String daemonStatus;
        public String rootStatus;
        public String bridgeStatus;
    }

    public static final String GITHUB_REPO_GIT_URL = "https://github.com/givsk983/MinHarness.git";
    public static final String GITHUB_REPO_WEB_URL = "https://github.com/givsk983/MinHarness";
    public static final String TELEGRAM_CHANNEL_URL = "https://t.me/mbazhuan";

    public static void showSettingsHub(Context ctx, SettingsHubState st, SettingsHubCallback cb) {
        BottomSheetHost host = new BottomSheetHost(ctx);
        addHandle(ctx, host.sheet);
        addSheetTitle(ctx, host.sheet, "设置");

        BoundedScrollView sv = new BoundedScrollView(ctx);
        LinearLayout body = new LinearLayout(ctx);
        body.setOrientation(LinearLayout.VERTICAL);

        // === Section 1: Model & API ===
        addSectionLabel(ctx, body, "AI 接入与模型切换");
        View provRow = makeActionRow(
            ctx,
            "AI 接入管理（Codex / Claude / Gemini / DeepSeek）",
            safeStr(st.providerName, "DeepSeek") + " · " + st.apiKeySummary
        );
        provRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenProviderManager();
        });
        addWithTopMargin(body, provRow, 8);

        View modeRow = makeActionRow(
            ctx,
            "切换模型、思考深度与护栏",
            st.modelLabel + " · " + st.thinkingLabel + " · " + st.modeLabel
        );
        modeRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenModelMode();
        });
        addWithTopMargin(body, modeRow, 8);

        View routingRow = makeActionRow(
            ctx,
            "快慢模型路由与 SoM 视觉标注",
            safeStr(st.routingSummary, "单模型模式（可配置规划/执行/视觉脑）")
        );
        routingRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenModelRouting();
        });
        addWithTopMargin(body, routingRow, 8);

        View localLlmRow = makeActionRow(
            ctx,
            "端侧本地推理引擎（llama-server / .gguf）",
            safeStr(st.localLlmSummary, "零 APK 膨胀外置引擎管理、模型目录与回环兜底联动")
        );
        localLlmRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenLocalLlm();
        });
        addWithTopMargin(body, localLlmRow, 8);

        View analyticsRow = makeActionRow(
            ctx,
            "个人成本、Token 与效率仪表盘",
            "按日趋势、缓存省钱统计、快慢路由耗时与自定义模型单价"
        );
        analyticsRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenAnalytics();
        });
        addWithTopMargin(body, analyticsRow, 8);

        View apiRow = makeActionRow(
            ctx,
            "高级参数与 GitHub 镜像",
            "步数上限：" + safeStr(st.maxStepsLabel, "40 步") + " · 截屏留存与下载镜像"
        );
        apiRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenApiSettings();
        });
        addWithTopMargin(body, apiRow, 8);

        // === Section 1.5: Skills & Proactive Autonomy ===
        addSectionLabel(ctx, body, "Skill 与主动自治管理");
        View skillRow = makeActionRow(
            ctx,
            "Skill 工坊（共 " + st.skillsCount + " 个技能）",
            "管理技能、一句话培育、从历史轨迹提炼与迭代升级"
        );
        skillRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenSkillsHub();
        });
        addWithTopMargin(body, skillRow, 8);

        View schedRow = makeActionRow(
            ctx,
            "定时任务与前哨自治",
            "管理 Cron 定时例行任务与通知 / 电量 / USB / Wi-Fi 零 Token 本地前哨（聊天中可直接创建）"
        );
        schedRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenScheduler();
        });
        addWithTopMargin(body, schedRow, 8);

        final boolean[] skOn = {st.skillsEnabled};
        ToggleRowHolder skToggleRow = makeToggleRow(
            ctx,
            "启用 Skill 技能与自主记忆",
            "任务执行时自动匹配已培养技能，并积累实战经验与 XP",
            skOn[0]
        );
        skToggleRow.row.setOnClickListener(v -> {
            skOn[0] = !skOn[0];
            skToggleRow.setChecked(skOn[0]);
            cb.onToggleSkills(skOn[0]);
        });
        addWithTopMargin(body, skToggleRow.row, 8);

        // === Section 2: Geek & Root Capabilities ===
        addSectionLabel(ctx, body, "极客与 Root 能力");
        final boolean[] geekOn = {st.geekToolsEnabled};
        ToggleRowHolder geekRow = makeToggleRow(
            ctx,
            "Root 极客工具链",
            "内核电量计/硬件直读、定制打包 KSU 模块、GitHub 刷入与 Shell",
            geekOn[0]
        );
        geekRow.row.setOnClickListener(v -> {
            geekOn[0] = !geekOn[0];
            geekRow.setChecked(geekOn[0]);
            cb.onToggleGeekTools(geekOn[0]);
        });
        addWithTopMargin(body, geekRow.row, 8);

        final boolean[] visOn = {st.visionEnabled};
        ToggleRowHolder visRow = makeToggleRow(
            ctx,
            "按需多模态视觉兜底",
            "遇到小程序、游戏或无标签图标时自动附加截屏（需多模态模型）",
            visOn[0]
        );
        visRow.row.setOnClickListener(v -> {
            visOn[0] = !visOn[0];
            visRow.setChecked(visOn[0]);
            cb.onToggleVision(visOn[0]);
        });
        addWithTopMargin(body, visRow.row, 8);

        final boolean[] ksOn = {st.volumeKillswitchEnabled};
        ToggleRowHolder ksRow = makeToggleRow(
            ctx,
            "音量下键 3 连按急停",
            "1.5 秒内连按 3 次音量下键硬件中止运行中任务",
            ksOn[0]
        );
        ksRow.row.setOnClickListener(v -> {
            ksOn[0] = !ksOn[0];
            ksRow.setChecked(ksOn[0]);
            cb.onToggleVolumeKillswitch(ksOn[0]);
        });
        addWithTopMargin(body, ksRow.row, 8);

        // === Section 2.5: v0.3 Geek Flagship Capabilities ===
        addSectionLabel(ctx, body, "v0.3 极客进阶（虚拟屏 · LSPosed · 诊断 · MCP）");
        final boolean[] vdOn = {st.virtualDisplayMode};
        ToggleRowHolder vdToggleRow = makeToggleRow(
            ctx,
            "后台虚拟屏无感并发执行",
            "开启后任务在不可见 VirtualDisplay 中运行，不抢占当前前台屏幕",
            vdOn[0]
        );
        vdToggleRow.row.setOnClickListener(v -> {
            vdOn[0] = !vdOn[0];
            vdToggleRow.setChecked(vdOn[0]);
            cb.onToggleVirtualDisplayMode(vdOn[0]);
        });
        addWithTopMargin(body, vdToggleRow.row, 8);

        final boolean[] vdAutoOn = {st.virtualDisplayAutoPreview};
        ToggleRowHolder vdAutoPrevRow = makeToggleRow(
            ctx,
            "虚拟屏任务自动弹出悬浮预览小窗",
            "在后台虚拟屏执行时自动显示可拖拽 PiP 小窗，随时查看 AI 操作画面",
            vdAutoOn[0]
        );
        vdAutoPrevRow.row.setOnClickListener(v -> {
            vdAutoOn[0] = !vdAutoOn[0];
            vdAutoPrevRow.setChecked(vdAutoOn[0]);
            cb.onToggleVirtualDisplayAutoPreview(vdAutoOn[0]);
        });
        addWithTopMargin(body, vdAutoPrevRow.row, 8);

        View vdMgrRow = makeActionRow(
            ctx,
            "虚拟副屏管理与实时画面预览",
            "创建 / 销毁 VirtualDisplay，开关悬浮小窗实时预览并查看副屏截图"
        );
        vdMgrRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenVirtualDisplayManager();
        });
        addWithTopMargin(body, vdMgrRow, 8);

        View forensicsRow = makeActionRow(
            ctx,
            "功耗 / 唤醒 / 帧率法医级诊断",
            "直读实时瓦数、内核唤醒源、gfxinfo 帧率与温控降频状态"
        );
        forensicsRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenForensics();
        });
        addWithTopMargin(body, forensicsRow, 8);

        View mcpRow = makeActionRow(
            ctx,
            "MCP Server & 本机 LSPosed SDK 状态",
            "查看电脑端 MCP 接入配置 JSON 与 Xposed API 82 编译链状态"
        );
        mcpRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenMcpAndSdk();
        });
        addWithTopMargin(body, mcpRow, 8);

        View remoteHostsRow = makeActionRow(
            ctx,
            "桌面 / NAS 协同主机（MCP + 受控 SSH）",
            "管理外部 MCP Fleet（分组/白名单/批量探测）与公钥 SSH 主机"
        );
        remoteHostsRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenRemoteHosts();
        });
        addWithTopMargin(body, remoteHostsRow, 8);

        View channelsRow = makeActionRow(
            ctx,
            "远程消息通道（Telegram / 飞书 / Matrix / Webhook）",
            safeStr(st.channelsSummary, "配置远程聊天入口、运行中 steer 插话与主动汇报")
        );
        channelsRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenChannels();
        });
        addWithTopMargin(body, channelsRow, 8);

        View portRow = makeActionRow(
            ctx,
            "自定义服务端口与监听地址",
            "当前：" + safeStr(st.serverBindAddr, "127.0.0.1:18080") + "（支持自定义 1024–65535 端口）"
        );
        portRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenServerPortSettings();
        });
        addWithTopMargin(body, portRow, 8);

        View pairRow = makeActionRow(
            ctx,
            "跨网安全互联与配对 (TLS / Tailscale)",
            "可选 tokio-rustls 加密、Origin 白名单、一次性配对码与会话吊销"
        );
        pairRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenPairingSecurity();
        });
        addWithTopMargin(body, pairRow, 8);

        View privacyWebRow = makeActionRow(
            ctx,
            "隐私护栏与联网搜索 (M2)",
            "隐私敏感 App 黑名单、PII 脱敏开关、Tavily/Brave/SearXNG 配置"
        );
        privacyWebRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenPrivacyWebSettings();
        });
        addWithTopMargin(body, privacyWebRow, 8);

        View kvmRow = makeActionRow(
            ctx,
            "L3 物理 AI KVM（相机视觉 · HID · ISO）",
            "通过 USB-C 模拟键鼠与急救光驱，配合摄像头操控外接电脑/BIOS"
        );
        kvmRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenKvm();
        });
        addWithTopMargin(body, kvmRow, 8);

        View pilotRow = makeActionRow(
            ctx,
            "LSPilot · Root AI 逆向与动态 Hook 副驾",
            "AI 领航纯 Rust APK/DEX 反汇编、免重编译热规则与单文件 DEX 调试"
        );
        pilotRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenPilot();
        });
        addWithTopMargin(body, pilotRow, 8);

        // === Section 3: Appearance & Interaction ===
        addSectionLabel(ctx, body, "外观与交互");
        LinearLayout themeSeg = new LinearLayout(ctx);
        themeSeg.setOrientation(LinearLayout.HORIZONTAL);
        themeSeg.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 14));
        int segPad = Theme.dp(ctx, 4);
        themeSeg.setPadding(segPad, segPad, segPad, segPad);
        String activeTheme = Theme.getMode(ctx);
        String[][] themeOpts = {
            {Theme.MODE_LIGHT, "浅色"},
            {Theme.MODE_DARK, "深色"},
            {Theme.MODE_SYSTEM, "跟随系统"}
        };
        for (String[] opt : themeOpts) {
            boolean isSel = opt[0].equals(activeTheme);
            TextView tab = new TextView(ctx);
            tab.setText(opt[1]);
            tab.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            tab.setGravity(Gravity.CENTER);
            tab.setSingleLine(true);
            tab.setPadding(Theme.dp(ctx, 8), Theme.dp(ctx, 8), Theme.dp(ctx, 8), Theme.dp(ctx, 8));
            if (isSel) {
                tab.setTextColor(Theme.PRIMARY_BTN_TEXT);
                tab.setTypeface(Typeface.DEFAULT_BOLD);
                tab.setBackground(Theme.rounded(ctx, Theme.PRIMARY_BTN, 0, 10));
            } else {
                tab.setTextColor(Theme.MUTED);
                tab.setBackground(null);
            }
            tab.setOnClickListener(v -> {
                host.dialog.dismiss();
                cb.onThemeSelected(opt[0]);
            });
            themeSeg.addView(tab, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        }
        addWithTopMargin(body, themeSeg, 8);

        final boolean[] ovOn = {st.overlayRunning};
        ToggleRowHolder ovRow = makeToggleRow(
            ctx,
            "悬浮控制",
            "跨应用显示实时步骤进度、快捷指令与一键急停",
            ovOn[0]
        );
        ovRow.row.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onToggleOverlay();
        });
        addWithTopMargin(body, ovRow.row, 8);

        final String[] currentStyle = {
            FloatingControlService.STYLE_ISLAND.equals(st.overlayStyle)
                ? FloatingControlService.STYLE_ISLAND
                : FloatingControlService.STYLE_CAPSULE
        };
        LinearLayout styleSeg = new LinearLayout(ctx);
        styleSeg.setOrientation(LinearLayout.HORIZONTAL);
        styleSeg.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 14));
        styleSeg.setPadding(segPad, segPad, segPad, segPad);
        String[][] styleOpts = {
            {FloatingControlService.STYLE_CAPSULE, "悬浮胶囊"},
            {FloatingControlService.STYLE_ISLAND, "顶部灵动岛"}
        };
        final TextView[] styleTabs = new TextView[styleOpts.length];
        final ToggleRowHolder[] liveRowRef = new ToggleRowHolder[1];
        final boolean[] liveOn = {st.liveUpdatesSupported && st.liveUpdatesEnabled};
        final TextView styleDesc = new TextView(ctx);
        styleDesc.setTextColor(Theme.MUTED);
        styleDesc.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        styleDesc.setLineSpacing(0f, 1.2f);

        Runnable syncStyleUi = () -> {
            for (int i = 0; i < styleOpts.length; i++) {
                boolean isSel = styleOpts[i][0].equals(currentStyle[0]);
                TextView tab = styleTabs[i];
                if (isSel) {
                    tab.setTextColor(Theme.PRIMARY_BTN_TEXT);
                    tab.setTypeface(Typeface.DEFAULT_BOLD);
                    tab.setBackground(Theme.rounded(ctx, Theme.PRIMARY_BTN, 0, 10));
                } else {
                    tab.setTextColor(Theme.MUTED);
                    tab.setTypeface(Typeface.DEFAULT);
                    tab.setBackground(null);
                }
            }
            styleDesc.setText(
                FloatingControlService.STYLE_ISLAND.equals(currentStyle[0])
                    ? "紧贴状态栏下方的极简灵动岛，不遮挡系统实况胶囊，支持左右拖动；与系统实况胶囊互斥"
                    : "自由拖拽到屏幕任意位置，点击展开快捷面板"
            );
        };

        for (int i = 0; i < styleOpts.length; i++) {
            final String styleVal = styleOpts[i][0];
            TextView tab = new TextView(ctx);
            tab.setText(styleOpts[i][1]);
            tab.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            tab.setGravity(Gravity.CENTER);
            tab.setSingleLine(true);
            tab.setPadding(Theme.dp(ctx, 8), Theme.dp(ctx, 8), Theme.dp(ctx, 8), Theme.dp(ctx, 8));
            tab.setOnClickListener(v -> {
                if (!styleVal.equals(currentStyle[0])) {
                    currentStyle[0] = styleVal;
                    syncStyleUi.run();
                    if (FloatingControlService.STYLE_ISLAND.equals(styleVal) && liveOn[0]) {
                        liveOn[0] = false;
                        if (liveRowRef[0] != null) liveRowRef[0].setChecked(false);
                    }
                    cb.onOverlayStyleSelected(styleVal);
                }
            });
            styleTabs[i] = tab;
            styleSeg.addView(tab, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        }
        syncStyleUi.run();
        addWithTopMargin(body, styleSeg, 8);
        addWithTopMargin(body, styleDesc, 5);

        String liveSub;
        if (!st.liveUpdatesSupported) {
            liveSub = "需 Android 16 及以上系统支持；当前系统可使用上方顶部灵动岛";
        } else if (!st.liveUpdatesGranted) {
            liveSub = "将进度同步到系统状态栏原生实况胶囊（需在系统设置授权）";
        } else {
            liveSub = "将运行步骤与进度条同步到 Android 16+ 系统原生实况胶囊";
        }
        ToggleRowHolder liveRow = makeToggleRow(
            ctx,
            "Android 16+ 系统实况胶囊",
            liveSub,
            liveOn[0]
        );
        liveRow.row.setOnClickListener(v -> {
            if (!st.liveUpdatesSupported) {
                liveOn[0] = false;
                liveRow.setChecked(false);
                Toast.makeText(
                    ctx,
                    "当前系统低于 Android 16，暂不支持原生实况胶囊（可使用上方顶部灵动岛）",
                    Toast.LENGTH_LONG
                ).show();
                return;
            }
            liveOn[0] = !liveOn[0];
            liveRow.setChecked(liveOn[0]);
            if (liveOn[0] && FloatingControlService.STYLE_ISLAND.equals(currentStyle[0])) {
                currentStyle[0] = FloatingControlService.STYLE_CAPSULE;
                syncStyleUi.run();
            }
            cb.onToggleLiveUpdates(liveOn[0]);
        });
        liveRowRef[0] = liveRow;
        addWithTopMargin(body, liveRow.row, 8);

        if (st.liveUpdatesSupported && !st.liveUpdatesGranted) {
            View permRow = makeActionRow(
                ctx,
                "前往系统授权「实时更新」通知",
                "在系统设置中开启后，状态栏即可原生显示实况胶囊"
            );
            permRow.setOnClickListener(v -> {
                host.dialog.dismiss();
                cb.onOpenLiveUpdatesPermission();
            });
            addWithTopMargin(body, permRow, 8);
        }

        // === Section 4: Rust Engine & Diagnostics ===
        addSectionLabel(ctx, body, "Rust 引擎与诊断");
        LinearLayout engRow = new LinearLayout(ctx);
        engRow.setOrientation(LinearLayout.HORIZONTAL);
        engRow.setGravity(Gravity.CENTER_VERTICAL);
        engRow.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 14));
        int ep = Theme.dp(ctx, 14);
        engRow.setPadding(ep, Theme.dp(ctx, 11), Theme.dp(ctx, 11), Theme.dp(ctx, 11));

        View dot = new View(ctx);
        dot.setBackground(Theme.circle(st.daemonAlive ? Theme.GREEN : Theme.RED));
        LinearLayout.LayoutParams dotLp = new LinearLayout.LayoutParams(Theme.dp(ctx, 8), Theme.dp(ctx, 8));
        dotLp.rightMargin = Theme.dp(ctx, 9);
        engRow.addView(dot, dotLp);

        LinearLayout engTexts = new LinearLayout(ctx);
        engTexts.setOrientation(LinearLayout.VERTICAL);
        TextView et1 = new TextView(ctx);
        et1.setText(st.daemonAlive ? "本机 Rust Root 引擎在线" : "Rust 引擎离线");
        et1.setTextColor(Theme.TEXT);
        et1.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        et1.setTypeface(Typeface.DEFAULT_BOLD);
        engTexts.addView(et1);
        TextView et2 = new TextView(ctx);
        et2.setText("内置于 App 的 libminharness.so · 无需额外 KSU 模块");
        et2.setTextColor(Theme.MUTED);
        et2.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        engTexts.addView(et2);
        LinearLayout.LayoutParams etLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        etLp.rightMargin = Theme.dp(ctx, 8);
        engRow.addView(engTexts, etLp);

        TextView restartBtn = Theme.pillChip(ctx, "重启", Theme.SURFACE_2, Theme.HAIRLINE, Theme.TEXT);
        restartBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onRestartDaemon();
        });
        engRow.addView(restartBtn);
        addWithTopMargin(body, engRow, 8);

        View logRow = makeActionRow(ctx, "查看 Rust 引擎日志", "排查本机守护进程与 API 通信详情");
        logRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenLogs();
        });
        addWithTopMargin(body, logRow, 8);

        View obsRow = makeActionRow(ctx, "透视当前屏幕（0 Token 诊断）", "本地抓取 UI 元素树与截屏，验证 Root 感知能力");
        obsRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onRunObserve();
        });
        addWithTopMargin(body, obsRow, 8);

        // === Section 5: About ===
        addSectionLabel(ctx, body, "关于");
        View aboutRow = makeActionRow(ctx, "关于 MinHarness", "软件版本、本机硬件信息、GitHub 仓库与 Telegram 频道");
        aboutRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenAbout();
        });
        addWithTopMargin(body, aboutRow, 8);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 0);

        TextView doneBtn = makeSecondaryAction(ctx, "完成");
        doneBtn.setOnClickListener(v -> host.dialog.dismiss());
        addWithTopMargin(host.sheet, doneBtn, 14);

        host.show();
    }

    public static void showModelModeSheet(
        Context ctx,
        JSONArray providers,
        String currentProviderId,
        String currentModel,
        String currentThinking,
        String currentMode,
        ModelModeCallback cb
    ) {
        BottomSheetHost host = new BottomSheetHost(ctx);
        addHandle(ctx, host.sheet);
        addSheetTitle(ctx, host.sheet, "切换 AI 模型、思考深度与护栏");

        BoundedScrollView sv = new BoundedScrollView(ctx);
        LinearLayout body = new LinearLayout(ctx);
        body.setOrientation(LinearLayout.VERTICAL);

        final String[] activeThinking = {normalizeThinking(currentThinking)};
        final String[] selectedProviderId = {safeStr(currentProviderId, "deepseek")};

        // Fallback list when daemon hasn't returned providers yet
        final JSONArray provList = (providers != null && providers.length() > 0)
            ? providers
            : buildFallbackProvidersJson();

        addSectionLabel(ctx, body, "选择 AI 接入提供商（左右滑动切换）");
        HorizontalScrollView provScroll = new HorizontalScrollView(ctx);
        provScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout provRow = new LinearLayout(ctx);
        provRow.setOrientation(LinearLayout.HORIZONTAL);
        provScroll.addView(provRow);
        addWithTopMargin(body, provScroll, 8);

        addSectionLabel(ctx, body, "选择模型（点击立即切换）");
        LinearLayout modelsContainer = new LinearLayout(ctx);
        modelsContainer.setOrientation(LinearLayout.VERTICAL);
        addWithTopMargin(body, modelsContainer, 4);

        final Runnable[] renderProvidersAndModels = new Runnable[1];
        renderProvidersAndModels[0] = () -> {
            provRow.removeAllViews();
            modelsContainer.removeAllViews();
            JSONObject selectedObj = null;

            for (int i = 0; i < provList.length(); i++) {
                JSONObject p = provList.optJSONObject(i);
                if (p == null) continue;
                String pid = p.optString("id");
                String pname = p.optString("name", pid);
                boolean ready = p.optBoolean("has_credentials", false);
                boolean isSel = pid.equals(selectedProviderId[0]);
                if (isSel) selectedObj = p;

                String label = (ready ? "● " : "○ ") + shortProviderLabel(pname);
                TextView chip = Theme.pillChip(
                    ctx,
                    label,
                    isSel ? Theme.PRIMARY_BTN : Theme.CODE_BG,
                    isSel ? 0 : Theme.HAIRLINE,
                    isSel ? Theme.PRIMARY_BTN_TEXT : Theme.TEXT_SOFT
                );
                if (isSel) chip.setTypeface(Typeface.DEFAULT_BOLD);
                chip.setOnClickListener(v -> {
                    selectedProviderId[0] = pid;
                    renderProvidersAndModels[0].run();
                });
                LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                lp.rightMargin = Theme.dp(ctx, 8);
                provRow.addView(chip, lp);
            }

            if (selectedObj == null && provList.length() > 0) {
                selectedObj = provList.optJSONObject(0);
                if (selectedObj != null) selectedProviderId[0] = selectedObj.optString("id", "deepseek");
            }
            if (selectedObj == null) return;

            final String pid = selectedObj.optString("id", "deepseek");
            String kindLabel = selectedObj.optString("kind_label", selectedObj.optString("kind", ""));
            boolean ready = selectedObj.optBoolean("has_credentials", false);
            String keyPrev = selectedObj.optString("api_key_preview", "");

            LinearLayout metaRow = new LinearLayout(ctx);
            metaRow.setOrientation(LinearLayout.HORIZONTAL);
            metaRow.setGravity(Gravity.CENTER_VERTICAL);

            TextView metaInfo = new TextView(ctx);
            metaInfo.setText(kindLabel + " · " + (ready ? ("已就绪 " + keyPrev) : "未配置凭证（请点下方管理接入配置）"));
            metaInfo.setTextColor(ready ? Theme.GREEN : Theme.AMBER);
            metaInfo.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
            metaRow.addView(metaInfo, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

            final JSONObject curProvObj = selectedObj;
            TextView refreshChip = Theme.pillChip(ctx, "🔄 刷新模型", Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
            refreshChip.setOnClickListener(v -> {
                if (!ready) {
                    Toast.makeText(ctx, "请先在下方「管理 AI 接入」配置 Key / 凭证", Toast.LENGTH_SHORT).show();
                    return;
                }
                refreshChip.setText("刷新中…");
                refreshChip.setEnabled(false);
                cb.onRefreshModels(pid, new ModelsRefreshResult() {
                    @Override
                    public void onSuccess(JSONArray models) {
                        try {
                            curProvObj.put("models", models);
                        } catch (Exception ignored) {
                        }
                        renderProvidersAndModels[0].run();
                    }

                    @Override
                    public void onError(String error) {
                        refreshChip.setText("🔄 刷新模型");
                        refreshChip.setEnabled(true);
                    }
                });
            });
            LinearLayout.LayoutParams rcLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            rcLp.leftMargin = Theme.dp(ctx, 8);
            metaRow.addView(refreshChip, rcLp);
            addWithTopMargin(modelsContainer, metaRow, 2);

            JSONArray mArr = selectedObj.optJSONArray("models");
            String defM = selectedObj.optString("default_model", currentModel);
            java.util.List<String> modelIds = new java.util.ArrayList<>();
            if (mArr != null) {
                for (int j = 0; j < mArr.length(); j++) {
                    String m = mArr.optString(j, "").trim();
                    if (!m.isEmpty() && !modelIds.contains(m)) modelIds.add(m);
                }
            }
            if (!defM.isEmpty() && !modelIds.contains(defM)) modelIds.add(0, defM);

            for (String mId : modelIds) {
                boolean isCur = pid.equals(currentProviderId) && mId.equals(currentModel);
                View row = makeOptionRow(ctx, mId, selectedObj.optString("name", pid), isCur);
                row.setOnClickListener(v -> {
                    host.dialog.dismiss();
                    cb.onSelected(pid, mId, currentMode, activeThinking[0]);
                });
                addWithTopMargin(modelsContainer, row, 7);
            }

            // Inline custom model input
            LinearLayout customRow = new LinearLayout(ctx);
            customRow.setOrientation(LinearLayout.HORIZONTAL);
            customRow.setGravity(Gravity.CENTER_VERTICAL);
            EditText customEt = new EditText(ctx);
            customEt.setHint("或输入任意自定义模型 ID…");
            customEt.setHintTextColor(Theme.DIM);
            customEt.setTextColor(Theme.TEXT);
            customEt.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            customEt.setSingleLine(true);
            customEt.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 12));
            customEt.setPadding(Theme.dp(ctx, 12), Theme.dp(ctx, 9), Theme.dp(ctx, 12), Theme.dp(ctx, 9));
            customRow.addView(customEt, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

            TextView useBtn = Theme.pillChip(ctx, "切换", Theme.PRIMARY_BTN, 0, Theme.PRIMARY_BTN_TEXT);
            useBtn.setTypeface(Typeface.DEFAULT_BOLD);
            useBtn.setOnClickListener(v -> {
                String cm = customEt.getText().toString().trim();
                if (cm.isEmpty()) cm = defM;
                host.dialog.dismiss();
                cb.onSelected(pid, cm, currentMode, activeThinking[0]);
            });
            LinearLayout.LayoutParams uLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            uLp.leftMargin = Theme.dp(ctx, 8);
            customRow.addView(useBtn, uLp);
            addWithTopMargin(modelsContainer, customRow, 8);
        };
        renderProvidersAndModels[0].run();

        // === Thinking Depth 4-level segmented switcher ===
        addSectionLabel(ctx, body, "思考深度（Thinking Effort）");
        String[][] efforts = {
            {"off", "关闭", "关闭思考链，最快响应、最省 Token（适合简单点击与查询）"},
            {"low", "浅度", "轻量快速思考（low），兼顾速度与常规多步判断"},
            {"high", "深度", "标准深度思考（high，默认），适合日常自动化与系统排障"},
            {"max", "极限", "最大深度推理（max），适合编写复杂调度模块与疑难排错"}
        };
        LinearLayout thinkSeg = new LinearLayout(ctx);
        thinkSeg.setOrientation(LinearLayout.HORIZONTAL);
        thinkSeg.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 14));
        int sp = Theme.dp(ctx, 4);
        thinkSeg.setPadding(sp, sp, sp, sp);

        final TextView[] thinkTabs = new TextView[efforts.length];
        final TextView thinkDesc = new TextView(ctx);
        thinkDesc.setTextColor(Theme.MUTED);
        thinkDesc.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        thinkDesc.setLineSpacing(0f, 1.2f);

        Runnable syncThinkUi = () -> {
            for (int i = 0; i < efforts.length; i++) {
                boolean sel = efforts[i][0].equals(activeThinking[0]);
                TextView tab = thinkTabs[i];
                if (sel) {
                    tab.setTextColor(Theme.PRIMARY_BTN_TEXT);
                    tab.setTypeface(Typeface.DEFAULT_BOLD);
                    tab.setBackground(Theme.rounded(ctx, Theme.PRIMARY_BTN, 0, 10));
                    thinkDesc.setText(efforts[i][2]);
                } else {
                    tab.setTextColor(Theme.MUTED);
                    tab.setTypeface(Typeface.DEFAULT);
                    tab.setBackground(null);
                }
            }
        };

        for (int i = 0; i < efforts.length; i++) {
            final String effKey = efforts[i][0];
            TextView tab = new TextView(ctx);
            tab.setText(efforts[i][1]);
            tab.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            tab.setGravity(Gravity.CENTER);
            tab.setSingleLine(true);
            tab.setPadding(Theme.dp(ctx, 6), Theme.dp(ctx, 9), Theme.dp(ctx, 6), Theme.dp(ctx, 9));
            tab.setOnClickListener(v -> {
                if (!effKey.equals(activeThinking[0])) {
                    activeThinking[0] = effKey;
                    syncThinkUi.run();
                    cb.onThinkingChanged(effKey);
                }
            });
            thinkTabs[i] = tab;
            thinkSeg.addView(tab, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        }
        syncThinkUi.run();
        addWithTopMargin(body, thinkSeg, 8);
        addWithTopMargin(body, thinkDesc, 6);

        addSectionLabel(ctx, body, "安全护栏模式");
        String[][] modes = {
            {"safe_gui", "安全模式", "支付、转账、密码、卸载与敏感应用自动暂停确认"},
            {"full_auto", "全自动模式", "自动完成点击与输入（刷入模块与破坏命令仍拦截）"},
            {"observe_only", "只读观察", "仅分析屏幕与硬件探测，不执行任何写入或点击"}
        };
        for (String[] md : modes) {
            boolean selected = md[0].equals(currentMode);
            View row = makeOptionRow(ctx, md[1], md[2], selected);
            row.setOnClickListener(v -> {
                host.dialog.dismiss();
                cb.onSelected(currentProviderId, currentModel, md[0], activeThinking[0]);
            });
            addWithTopMargin(body, row, 8);
        }

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 0);

        TextView moreBtn = makeSecondaryAction(ctx, "🤖 管理 AI 接入 / 配置 Key / 导入 Codex  ›");
        moreBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenProviderManager();
        });
        addWithTopMargin(host.sheet, moreBtn, 14);

        host.show();
    }

    static String shortProviderLabel(String name) {
        if (name == null) return "AI";
        if (name.contains("Codex OAuth") || name.contains("ChatGPT OAuth")) return "Codex OAuth";
        if (name.contains("Codex")) return "Codex API";
        if (name.contains("Claude")) return "Claude";
        if (name.contains("Gemini")) return "Gemini";
        if (name.contains("Ollama")) return "Ollama";
        return name;
    }

    private static JSONArray buildFallbackProvidersJson() {
        JSONArray arr = new JSONArray();
        try {
            JSONObject ds = new JSONObject();
            ds.put("id", "deepseek");
            ds.put("name", "DeepSeek");
            ds.put("kind_label", "OpenAI Chat 兼容");
            ds.put("default_model", "deepseek-flash");
            ds.put("models", new JSONArray(new String[]{"deepseek-flash", "deepseek-v4-pro"}));
            arr.put(ds);
        } catch (Exception ignored) {
        }
        return arr;
    }

    private static String normalizeThinking(String raw) {
        if (raw == null) return "high";
        String s = raw.trim().toLowerCase();
        if ("off".equals(s) || "none".equals(s) || "disabled".equals(s)) return "off";
        if ("low".equals(s) || "minimal".equals(s)) return "low";
        if ("max".equals(s) || "ultra".equals(s)) return "max";
        return "high";
    }

    public static void showSettingsSheet(Context ctx, JSONObject cfg, SaveConfigCallback cb) {
        BottomSheetHost host = new BottomSheetHost(ctx);
        addHandle(ctx, host.sheet);
        addSheetTitle(ctx, host.sheet, "模型与引擎配置");

        BoundedScrollView sv = new BoundedScrollView(ctx);
        LinearLayout form = new LinearLayout(ctx);
        form.setOrientation(LinearLayout.VERTICAL);

        String preview = cfg.optString("api_key_preview", "");
        String keyHint = preview.isEmpty() ? "输入 DeepSeek API Key (sk-...)" : "已配置 " + preview + "（留空保持不变）";
        EditText keyEt = addDarkField(ctx, form, "API Key", "", keyHint,
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);

        EditText urlEt = addDarkField(ctx, form, "API Base URL",
            cfg.optString("base_url", "https://api.deepseek.com"),
            "https://api.deepseek.com",
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);

        EditText modelEt = addDarkField(ctx, form, "模型 ID（支持 deepseek-flash / deepseek-v4-pro）",
            cfg.optString("model", "deepseek-flash"),
            "deepseek-flash",
            InputType.TYPE_CLASS_TEXT);

        int curMaxSteps = cfg.has("max_steps") ? cfg.optInt("max_steps", 40) : 40;
        if (curMaxSteps < 0) curMaxSteps = 0;
        final int[] lastPositiveSteps = {curMaxSteps > 0 ? curMaxSteps : 40};

        EditText stepsEt = addDarkField(ctx, form, "单次任务最大步数（填 0 或留空 = 无限制，不设上限）",
            curMaxSteps > 0 ? String.valueOf(curMaxSteps) : "",
            "无限制（填正整数如 40 / 100 可设上限）",
            InputType.TYPE_CLASS_NUMBER);

        CheckBox unlimitedStepsCheck = new CheckBox(ctx);
        unlimitedStepsCheck.setText("不限制单次任务步数（无上限，急停可连按 3 次音量下键）");
        unlimitedStepsCheck.setTextColor(Theme.TEXT_SOFT);
        unlimitedStepsCheck.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        unlimitedStepsCheck.setButtonTintList(ColorStateList.valueOf(Theme.PRIMARY_BTN));
        unlimitedStepsCheck.setPadding(Theme.dp(ctx, 4), Theme.dp(ctx, 4), 0, Theme.dp(ctx, 4));
        unlimitedStepsCheck.setChecked(curMaxSteps == 0);
        if (curMaxSteps == 0) {
            stepsEt.setEnabled(false);
            stepsEt.setAlpha(0.55f);
            stepsEt.setHint("当前：无限制");
        }
        unlimitedStepsCheck.setOnCheckedChangeListener((buttonView, isChecked) -> {
            if (isChecked) {
                try {
                    int parsed = Integer.parseInt(stepsEt.getText().toString().trim());
                    if (parsed > 0) lastPositiveSteps[0] = parsed;
                } catch (Exception ignored) {
                }
                stepsEt.setText("");
                stepsEt.setHint("当前：无限制");
                stepsEt.setEnabled(false);
                stepsEt.setAlpha(0.55f);
            } else {
                stepsEt.setEnabled(true);
                stepsEt.setAlpha(1f);
                stepsEt.setHint("输入任意正整数（如 40 / 100），填 0 表示无限制");
                if (stepsEt.getText().toString().trim().isEmpty()) {
                    stepsEt.setText(String.valueOf(lastPositiveSteps[0]));
                }
            }
        });
        addWithTopMargin(form, unlimitedStepsCheck, 8);

        EditText dialectEt = addDarkField(ctx, form, "模型协议方言（auto / deepseek / openai / generic）",
            cfg.optString("provider_dialect", "auto"),
            "auto",
            InputType.TYPE_CLASS_TEXT);

        EditText ghProxyEt = addDarkField(ctx, form, "GitHub 下载镜像前缀（可选，国内加速）",
            cfg.optString("github_proxy", ""),
            "例如 https://gh-proxy.com（留空直连）",
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);

        CheckBox ssCheck = new CheckBox(ctx);
        ssCheck.setText("保留每步屏幕截图（用于历史轨迹回放）");
        ssCheck.setTextColor(Theme.TEXT_SOFT);
        ssCheck.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        ssCheck.setButtonTintList(ColorStateList.valueOf(Theme.PRIMARY_BTN));
        ssCheck.setChecked(cfg.optBoolean("capture_screenshots", true));
        ssCheck.setPadding(Theme.dp(ctx, 4), Theme.dp(ctx, 4), 0, Theme.dp(ctx, 4));
        addWithTopMargin(form, ssCheck, 12);

        sv.addView(form, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 0);

        TextView saveBtn = new TextView(ctx);
        saveBtn.setText("保存并立即生效");
        saveBtn.setTextColor(Theme.PRIMARY_BTN_TEXT);
        saveBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        saveBtn.setTypeface(Typeface.DEFAULT_BOLD);
        saveBtn.setGravity(Gravity.CENTER);
        saveBtn.setSingleLine(true);
        saveBtn.setEllipsize(TextUtils.TruncateAt.END);
        saveBtn.setBackground(Theme.rounded(ctx, Theme.PRIMARY_BTN, 0, 14));
        saveBtn.setPadding(Theme.dp(ctx, 16), Theme.dp(ctx, 13), Theme.dp(ctx, 16), Theme.dp(ctx, 13));
        final int fallbackMaxSteps = curMaxSteps;
        saveBtn.setOnClickListener(v -> {
            int maxSteps;
            if (unlimitedStepsCheck.isChecked()) {
                maxSteps = 0;
            } else {
                String rawSteps = stepsEt.getText().toString().trim();
                if (rawSteps.isEmpty()) {
                    maxSteps = 0;
                } else {
                    try {
                        int parsed = Integer.parseInt(rawSteps);
                        maxSteps = parsed <= 0 ? 0 : parsed;
                    } catch (Exception ignored) {
                        maxSteps = Math.max(0, fallbackMaxSteps);
                    }
                }
            }
            host.dialog.dismiss();
            cb.onSave(
                urlEt.getText().toString().trim(),
                modelEt.getText().toString().trim(),
                keyEt.getText().toString().trim(),
                maxSteps,
                ssCheck.isChecked(),
                ghProxyEt.getText().toString().trim(),
                dialectEt.getText().toString().trim()
            );
        });
        addWithTopMargin(host.sheet, saveBtn, 16);

        host.show();
    }

    public static void showAboutSheet(Context ctx, AboutInfo info) {
        BottomSheetHost host = new BottomSheetHost(ctx);
        addHandle(ctx, host.sheet);
        addSheetTitle(ctx, host.sheet, "关于 MinHarness");

        BoundedScrollView sv = new BoundedScrollView(ctx);
        LinearLayout body = new LinearLayout(ctx);
        body.setOrientation(LinearLayout.VERTICAL);

        // === Software Brand Card ===
        LinearLayout brandCard = new LinearLayout(ctx);
        brandCard.setOrientation(LinearLayout.HORIZONTAL);
        brandCard.setGravity(Gravity.CENTER_VERTICAL);
        brandCard.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 16));
        int bp = Theme.dp(ctx, 14);
        brandCard.setPadding(bp, bp, bp, bp);

        FrameLayout logoWrap = new FrameLayout(ctx);
        logoWrap.setBackground(Theme.rounded(ctx, Theme.SURFACE, Theme.HAIRLINE, 14));
        ImageView logo = new ImageView(ctx);
        logo.setImageResource(Theme.brandIconRes());
        int lpPad = Theme.dp(ctx, 9);
        logo.setPadding(lpPad, lpPad, lpPad, lpPad);
        logoWrap.addView(logo, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT
        ));
        LinearLayout.LayoutParams lwLp = new LinearLayout.LayoutParams(Theme.dp(ctx, 48), Theme.dp(ctx, 48));
        lwLp.rightMargin = Theme.dp(ctx, 12);
        brandCard.addView(logoWrap, lwLp);

        LinearLayout brandTexts = new LinearLayout(ctx);
        brandTexts.setOrientation(LinearLayout.VERTICAL);

        LinearLayout nameRow = new LinearLayout(ctx);
        nameRow.setOrientation(LinearLayout.HORIZONTAL);
        nameRow.setGravity(Gravity.CENTER_VERTICAL);

        TextView appName = new TextView(ctx);
        appName.setText("MinHarness");
        appName.setTextColor(Theme.TEXT);
        appName.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        appName.setTypeface(Typeface.DEFAULT_BOLD);
        nameRow.addView(appName);

        TextView verChip = Theme.pillChip(ctx, "v" + safeStr(info.appVersion, "0.5.3"), Theme.GREEN_BG, Theme.BRAND, Theme.BRAND);
        LinearLayout.LayoutParams vcLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        vcLp.leftMargin = Theme.dp(ctx, 8);
        nameRow.addView(verChip, vcLp);
        brandTexts.addView(nameRow);

        TextView desc = new TextView(ctx);
        desc.setText("轻量级 Rust Android Root AI GUI 自动化引擎，内置安全护栏、多轮记忆与物理急停。");
        desc.setTextColor(Theme.MUTED);
        desc.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        desc.setLineSpacing(0f, 1.25f);
        LinearLayout.LayoutParams dLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        dLp.topMargin = Theme.dp(ctx, 4);
        brandTexts.addView(desc, dLp);

        brandCard.addView(brandTexts, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        addWithTopMargin(body, brandCard, 12);

        // === Local Device & Engine Info ===
        addSectionLabel(ctx, body, "本机与运行环境信息（长按可复制）");
        LinearLayout infoCard = new LinearLayout(ctx);
        infoCard.setOrientation(LinearLayout.VERTICAL);
        infoCard.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 14));
        int ip = Theme.dp(ctx, 14);
        infoCard.setPadding(ip, Theme.dp(ctx, 10), ip, Theme.dp(ctx, 10));

        String[][] rows = {
            {"设备型号", safeStr(info.deviceModel, Build.MANUFACTURER + " " + Build.MODEL)},
            {"系统版本", safeStr(info.androidVersion, "Android " + Build.VERSION.RELEASE + " (SDK " + Build.VERSION.SDK_INT + ")")},
            {"指令架构", safeStr(info.abi, "arm64-v8a")},
            {"屏幕分辨率", safeStr(info.screenResolution, "未知")},
            {"内核版本", safeStr(info.kernelVersion, "未知")},
            {"引擎状态", safeStr(info.daemonStatus, "未知")},
            {"Root 权限", safeStr(info.rootStatus, "未知")},
            {"高速桥接", safeStr(info.bridgeStatus, "按需启动")},
            {"应用包名", safeStr(info.packageName, ctx.getPackageName())}
        };
        StringBuilder copyBuf = new StringBuilder("MinHarness v").append(safeStr(info.appVersion, "0.5.3")).append('\n');
        for (int i = 0; i < rows.length; i++) {
            addInfoRow(ctx, infoCard, rows[i][0], rows[i][1], i > 0);
            copyBuf.append(rows[i][0]).append(": ").append(rows[i][1]).append('\n');
        }
        final String deviceSummary = copyBuf.toString().trim();
        infoCard.setOnLongClickListener(v -> {
            copyToClipboard(ctx, "MinHarness 设备信息", deviceSummary, "已复制本机信息");
            return true;
        });
        addWithTopMargin(body, infoCard, 8);

        // === Open Source & Community Links ===
        addSectionLabel(ctx, body, "开源与社区（点击打开 · 长按复制）");

        View ghRow = makeActionRow(ctx, "GitHub 仓库", GITHUB_REPO_GIT_URL);
        ghRow.setOnClickListener(v -> openExternalUrl(ctx, GITHUB_REPO_WEB_URL));
        ghRow.setOnLongClickListener(v -> {
            copyToClipboard(ctx, "GitHub 仓库", GITHUB_REPO_GIT_URL, "已复制 GitHub 仓库地址");
            return true;
        });
        addWithTopMargin(body, ghRow, 8);

        View tgRow = makeActionRow(ctx, "Telegram 频道", TELEGRAM_CHANNEL_URL);
        tgRow.setOnClickListener(v -> openExternalUrl(ctx, TELEGRAM_CHANNEL_URL));
        tgRow.setOnLongClickListener(v -> {
            copyToClipboard(ctx, "Telegram 频道", TELEGRAM_CHANNEL_URL, "已复制 Telegram 频道链接");
            return true;
        });
        addWithTopMargin(body, tgRow, 8);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 0);

        TextView closeBtn = makeSecondaryAction(ctx, "关闭");
        closeBtn.setOnClickListener(v -> host.dialog.dismiss());
        addWithTopMargin(host.sheet, closeBtn, 14);

        host.show();
    }

    private static void addInfoRow(Context ctx, LinearLayout parent, String label, String value, boolean withDivider) {
        if (withDivider) {
            View div = new View(ctx);
            div.setBackgroundColor(Theme.HAIRLINE);
            LinearLayout.LayoutParams dlp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, Math.max(1, Theme.dp(ctx, 1) / 2)
            );
            dlp.topMargin = Theme.dp(ctx, 7);
            dlp.bottomMargin = Theme.dp(ctx, 7);
            parent.addView(div, dlp);
        }
        LinearLayout row = new LinearLayout(ctx);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);

        TextView k = new TextView(ctx);
        k.setText(label);
        k.setTextColor(Theme.MUTED);
        k.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        LinearLayout.LayoutParams kLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        kLp.rightMargin = Theme.dp(ctx, 12);
        row.addView(k, kLp);

        TextView v = new TextView(ctx);
        v.setText(value);
        v.setTextColor(Theme.TEXT_SOFT);
        v.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        v.setGravity(Gravity.END);
        v.setMaxLines(2);
        v.setEllipsize(TextUtils.TruncateAt.END);
        row.addView(v, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        parent.addView(row);
    }

    static String safeStr(String val, String fallback) {
        return (val != null && !val.trim().isEmpty()) ? val.trim() : fallback;
    }

    private static void openExternalUrl(Context ctx, String url) {
        try {
            Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(url));
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            ctx.startActivity(intent);
        } catch (Exception e) {
            copyToClipboard(ctx, "链接", url, "未找到浏览器，已复制链接");
        }
    }

    static void copyToClipboard(Context ctx, String label, String text, String toastMsg) {
        try {
            ClipboardManager cm = (ClipboardManager) ctx.getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm != null) {
                cm.setPrimaryClip(ClipData.newPlainText(label, text));
                Toast.makeText(ctx, toastMsg, Toast.LENGTH_SHORT).show();
            }
        } catch (Exception ignored) {
        }
    }

    public static void showTextSheet(Context ctx, String title, String content) {
        showTextSheetWithActions(ctx, title, content, null, null, null, null);
    }

    public static void showTextSheetWithActions(
        Context ctx,
        String title,
        String content,
        String aiBtn1Label,
        Runnable aiBtn1Action,
        String aiBtn2Label,
        Runnable aiBtn2Action
    ) {
        BottomSheetHost host = new BottomSheetHost(ctx);
        addHandle(ctx, host.sheet);
        addSheetTitle(ctx, host.sheet, title);

        BoundedScrollView sv = new BoundedScrollView(ctx);
        int screenH = ctx.getResources().getDisplayMetrics().heightPixels;
        sv.setPreferredCapPx(Math.min(Theme.dp(ctx, 420), (int) (screenH * 0.56f)));

        TextView tv = new TextView(ctx);
        tv.setText(content != null ? content : "");
        tv.setTextColor(Theme.TEXT_SOFT);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        tv.setLineSpacing(0f, 1.3f);
        tv.setTypeface(Typeface.MONOSPACE);
        tv.setTextIsSelectable(true);
        tv.setMinHeight(Theme.dp(ctx, 140));
        tv.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 12));
        int p = Theme.dp(ctx, 12);
        tv.setPadding(p, p, p, p);
        sv.addView(tv, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 12);

        boolean hasBtn1 = aiBtn1Label != null && !aiBtn1Label.isEmpty() && aiBtn1Action != null;
        boolean hasBtn2 = aiBtn2Label != null && !aiBtn2Label.isEmpty() && aiBtn2Action != null;
        if (hasBtn1 || hasBtn2) {
            LinearLayout aiRow = new LinearLayout(ctx);
            aiRow.setOrientation(LinearLayout.HORIZONTAL);
            if (hasBtn1) {
                TextView b1 = makePrimaryAction(ctx, aiBtn1Label);
                b1.setOnClickListener(v -> {
                    host.dialog.dismiss();
                    aiBtn1Action.run();
                });
                aiRow.addView(b1, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
            }
            if (hasBtn2) {
                TextView b2 = makeSecondaryAction(ctx, aiBtn2Label);
                b2.setTextColor(Theme.BRAND);
                b2.setOnClickListener(v -> {
                    host.dialog.dismiss();
                    aiBtn2Action.run();
                });
                LinearLayout.LayoutParams b2Lp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
                if (hasBtn1) b2Lp.leftMargin = Theme.dp(ctx, 8);
                aiRow.addView(b2, b2Lp);
            }
            addWithTopMargin(host.sheet, aiRow, 10);
        }

        LinearLayout actions = new LinearLayout(ctx);
        actions.setOrientation(LinearLayout.HORIZONTAL);

        TextView copyBtn = makeSecondaryAction(ctx, "复制全部");
        copyBtn.setOnClickListener(v -> {
            ClipboardManager cm = (ClipboardManager) ctx.getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm != null) {
                cm.setPrimaryClip(ClipData.newPlainText(title, content != null ? content : ""));
                Toast.makeText(ctx, "已复制内容到剪贴板", Toast.LENGTH_SHORT).show();
            }
        });
        LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        cLp.rightMargin = Theme.dp(ctx, 8);
        actions.addView(copyBtn, cLp);

        TextView closeBtn = (hasBtn1 || hasBtn2) ? makeSecondaryAction(ctx, "关闭") : makePrimaryAction(ctx, "关闭");
        closeBtn.setOnClickListener(v -> host.dialog.dismiss());
        actions.addView(closeBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        addWithTopMargin(host.sheet, actions, 8);

        host.show();
    }

    static final class BottomSheetHost {
        final Dialog dialog;
        final FrameLayout backdrop;
        final SheetLayout sheet;

        BottomSheetHost(Context ctx) {
            dialog = new Dialog(ctx, Theme.bottomSheetStyleRes());
            dialog.requestWindowFeature(Window.FEATURE_NO_TITLE);
            dialog.setCancelable(true);
            dialog.setCanceledOnTouchOutside(true);

            final int hPad = Theme.dp(ctx, 20);
            final int topPad = Theme.dp(ctx, 10);
            final int baseBottomPad = Theme.dp(ctx, 22);
            final int topClearance = Theme.dp(ctx, 48);

            backdrop = new FrameLayout(ctx);
            backdrop.setBackgroundColor(Color.TRANSPARENT);
            backdrop.setPadding(0, topClearance, 0, 0);
            backdrop.setOnClickListener(v -> dialog.dismiss());

            sheet = new SheetLayout(ctx);
            sheet.setBackground(Theme.sheetBg(ctx));
            sheet.setPadding(hPad, topPad, hPad, baseBottomPad);
            sheet.setClickable(true);

            backdrop.addView(sheet, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.BOTTOM
            ));

            backdrop.setOnApplyWindowInsetsListener((v, insets) -> {
                if (Build.VERSION.SDK_INT >= 30) {
                    android.graphics.Insets sys = insets.getInsets(WindowInsets.Type.systemBars());
                    android.graphics.Insets ime = insets.getInsets(WindowInsets.Type.ime());
                    int imeBottom = ime.bottom;
                    int sheetBottom = baseBottomPad + (imeBottom > 0 ? 0 : sys.bottom);
                    v.setPadding(sys.left, sys.top + topClearance, sys.right, imeBottom);
                    sheet.setPadding(hPad, topPad, hPad, sheetBottom);
                    return WindowInsets.CONSUMED;
                } else {
                    int bottom = insets.getSystemWindowInsetBottom();
                    v.setPadding(
                        insets.getSystemWindowInsetLeft(),
                        insets.getSystemWindowInsetTop() + topClearance,
                        insets.getSystemWindowInsetRight(),
                        bottom
                    );
                    return insets.consumeSystemWindowInsets();
                }
            });
        }

        void setScrollBody(BoundedScrollView sv, int topMarginDp) {
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            if (topMarginDp > 0) {
                lp.topMargin = Theme.dp(sheet.getContext(), topMarginDp);
            }
            sheet.setScrollBody(sv);
            sheet.addView(sv, lp);
        }

        void show() {
            dialog.setContentView(backdrop, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
            ));
            Window w = dialog.getWindow();
            if (w != null) {
                w.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
                w.setGravity(Gravity.FILL);
                w.setSoftInputMode(
                    WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE
                        | WindowManager.LayoutParams.SOFT_INPUT_STATE_HIDDEN
                );
                if (Build.VERSION.SDK_INT >= 30) {
                    w.setDecorFitsSystemWindows(false);
                }
            }
            dialog.show();
            if (w != null) {
                w.getDecorView().setPadding(0, 0, 0, 0);
                w.setLayout(
                    WindowManager.LayoutParams.MATCH_PARENT,
                    WindowManager.LayoutParams.MATCH_PARENT
                );
                Theme.applySystemBars(w, true);
            }
            backdrop.requestApplyInsets();
        }
    }

    /**
     * Vertical LinearLayout that reserves space for pinned header/footer views and bounds its
     * scrollable body so bottom CTA buttons stay visible even when the soft keyboard opens.
     */
    private static final class SheetLayout extends LinearLayout {
        private BoundedScrollView scrollBody;

        SheetLayout(Context ctx) {
            super(ctx);
            setOrientation(VERTICAL);
        }

        void setScrollBody(BoundedScrollView body) {
            this.scrollBody = body;
        }

        @Override
        protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
            int heightMode = MeasureSpec.getMode(heightMeasureSpec);
            int heightSize = MeasureSpec.getSize(heightMeasureSpec);
            if (scrollBody != null && heightMode != MeasureSpec.UNSPECIFIED && heightSize > 0) {
                int fixedHeight = getPaddingTop() + getPaddingBottom();
                int count = getChildCount();
                for (int i = 0; i < count; i++) {
                    View child = getChildAt(i);
                    if (child.getVisibility() == GONE) continue;
                    LayoutParams lp = (LayoutParams) child.getLayoutParams();
                    if (child == scrollBody) {
                        fixedHeight += lp.topMargin + lp.bottomMargin;
                        continue;
                    }
                    measureChildWithMargins(
                        child,
                        widthMeasureSpec,
                        0,
                        MeasureSpec.makeMeasureSpec(heightSize, MeasureSpec.AT_MOST),
                        0
                    );
                    fixedHeight += child.getMeasuredHeight() + lp.topMargin + lp.bottomMargin;
                }
                int maxBody = Math.max(Theme.dp(getContext(), 96), heightSize - fixedHeight);
                scrollBody.setMaxHeightPx(maxBody);
            }
            super.onMeasure(widthMeasureSpec, heightMeasureSpec);
        }
    }

    static final class BoundedScrollView extends ScrollView {
        private int maxHeightPx = Integer.MAX_VALUE;
        private int preferredCapPx = Integer.MAX_VALUE;

        BoundedScrollView(Context ctx) {
            super(ctx);
            setVerticalScrollBarEnabled(false);
            setOverScrollMode(OVER_SCROLL_IF_CONTENT_SCROLLS);
        }

        void setMaxHeightPx(int px) {
            this.maxHeightPx = px;
        }

        void setPreferredCapPx(int px) {
            this.preferredCapPx = px;
        }

        @Override
        protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
            int cap = Math.min(maxHeightPx, preferredCapPx);
            if (cap < Integer.MAX_VALUE) {
                int hMode = MeasureSpec.getMode(heightMeasureSpec);
                int hSize = MeasureSpec.getSize(heightMeasureSpec);
                if (hMode == MeasureSpec.UNSPECIFIED) {
                    heightMeasureSpec = MeasureSpec.makeMeasureSpec(cap, MeasureSpec.AT_MOST);
                } else {
                    heightMeasureSpec = MeasureSpec.makeMeasureSpec(Math.min(hSize, cap), MeasureSpec.AT_MOST);
                }
            }
            super.onMeasure(widthMeasureSpec, heightMeasureSpec);
        }
    }

    static void addHandle(Context ctx, LinearLayout parent) {
        View handle = new View(ctx);
        handle.setBackground(Theme.rounded(ctx, Theme.DIM, 0, 99));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(Theme.dp(ctx, 36), Theme.dp(ctx, 4));
        lp.gravity = Gravity.CENTER_HORIZONTAL;
        lp.bottomMargin = Theme.dp(ctx, 14);
        parent.addView(handle, lp);
    }

    static void addSheetTitle(Context ctx, LinearLayout parent, String title) {
        TextView tv = new TextView(ctx);
        tv.setText(title);
        tv.setTextColor(Theme.TEXT);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 17);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setMaxLines(2);
        tv.setEllipsize(TextUtils.TruncateAt.END);
        parent.addView(tv, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        ));
    }

    static void addSectionLabel(Context ctx, LinearLayout parent, String text) {
        TextView tv = new TextView(ctx);
        tv.setText(text);
        tv.setTextColor(Theme.MUTED);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        lp.topMargin = Theme.dp(ctx, 14);
        parent.addView(tv, lp);
    }

    static View makeOptionRow(Context ctx, String title, String desc, boolean selected) {
        LinearLayout row = new LinearLayout(ctx);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setBackground(Theme.rounded(
            ctx,
            selected ? Theme.SURFACE_2 : Theme.CODE_BG,
            selected ? Theme.BRAND : Theme.HAIRLINE,
            14
        ));
        int p = Theme.dp(ctx, 14);
        row.setPadding(p, Theme.dp(ctx, 12), p, Theme.dp(ctx, 12));

        LinearLayout texts = new LinearLayout(ctx);
        texts.setOrientation(LinearLayout.VERTICAL);

        TextView t1 = new TextView(ctx);
        t1.setText(title);
        t1.setTextColor(Theme.TEXT);
        t1.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        t1.setTypeface(Typeface.DEFAULT_BOLD);
        texts.addView(t1, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        ));

        TextView t2 = new TextView(ctx);
        t2.setText(desc);
        t2.setTextColor(Theme.MUTED);
        t2.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        t2.setLineSpacing(0f, 1.25f);
        LinearLayout.LayoutParams t2Lp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        t2Lp.topMargin = Theme.dp(ctx, 3);
        texts.addView(t2, t2Lp);

        row.addView(texts, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        if (selected) {
            TextView chk = new TextView(ctx);
            chk.setText("✓");
            chk.setTextColor(Theme.BRAND);
            chk.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
            chk.setTypeface(Typeface.DEFAULT_BOLD);
            LinearLayout.LayoutParams chkLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            chkLp.leftMargin = Theme.dp(ctx, 12);
            row.addView(chk, chkLp);
        }
        return row;
    }

    static EditText addDarkField(
        Context ctx,
        LinearLayout parent,
        String label,
        String value,
        String hint,
        int inputType
    ) {
        TextView tv = new TextView(ctx);
        tv.setText(label);
        tv.setTextColor(Theme.MUTED);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        addWithTopMargin(parent, tv, 12);

        EditText et = new EditText(ctx);
        et.setText(value);
        et.setHint(hint);
        et.setHintTextColor(Theme.DIM);
        et.setTextColor(Theme.TEXT);
        et.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        et.setInputType(inputType);
        et.setSingleLine(true);
        et.setGravity(Gravity.CENTER_VERTICAL);
        et.setMinHeight(Theme.dp(ctx, 44));
        et.setBackground(Theme.rounded(ctx, Theme.SURFACE_2, Theme.HAIRLINE, 12));
        et.setPadding(Theme.dp(ctx, 12), Theme.dp(ctx, 10), Theme.dp(ctx, 12), Theme.dp(ctx, 10));
        addWithTopMargin(parent, et, 6);
        return et;
    }

    static EditText addDarkMultilineField(
        Context ctx,
        LinearLayout parent,
        String label,
        String value,
        String hint,
        int minLines
    ) {
        TextView tv = new TextView(ctx);
        tv.setText(label);
        tv.setTextColor(Theme.MUTED);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        addWithTopMargin(parent, tv, 12);

        EditText et = new EditText(ctx);
        et.setText(value);
        et.setHint(hint);
        et.setHintTextColor(Theme.DIM);
        et.setTextColor(Theme.TEXT);
        et.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        et.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE);
        et.setMinLines(minLines);
        et.setMaxLines(Math.max(minLines + 4, 8));
        et.setGravity(Gravity.TOP | Gravity.START);
        et.setBackground(Theme.rounded(ctx, Theme.SURFACE_2, Theme.HAIRLINE, 12));
        et.setPadding(Theme.dp(ctx, 12), Theme.dp(ctx, 10), Theme.dp(ctx, 12), Theme.dp(ctx, 10));
        addWithTopMargin(parent, et, 6);
        return et;
    }

    static View makeActionRow(Context ctx, String title, String subtitle) {
        LinearLayout row = new LinearLayout(ctx);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 14));
        int p = Theme.dp(ctx, 14);
        row.setPadding(p, Theme.dp(ctx, 11), p, Theme.dp(ctx, 11));

        LinearLayout texts = new LinearLayout(ctx);
        texts.setOrientation(LinearLayout.VERTICAL);

        TextView t1 = new TextView(ctx);
        t1.setText(title);
        t1.setTextColor(Theme.TEXT);
        t1.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        t1.setTypeface(Typeface.DEFAULT_BOLD);
        texts.addView(t1, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        ));

        TextView t2 = new TextView(ctx);
        t2.setText(subtitle);
        t2.setTextColor(Theme.MUTED);
        t2.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        t2.setLineSpacing(0f, 1.2f);
        LinearLayout.LayoutParams t2Lp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        t2Lp.topMargin = Theme.dp(ctx, 2);
        texts.addView(t2, t2Lp);

        row.addView(texts, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        TextView chevron = new TextView(ctx);
        chevron.setText("›");
        chevron.setTextColor(Theme.MUTED);
        chevron.setTextSize(TypedValue.COMPLEX_UNIT_SP, 18);
        LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        cLp.leftMargin = Theme.dp(ctx, 10);
        row.addView(chevron, cLp);
        return row;
    }

    static final class ToggleRowHolder {
        final LinearLayout row;
        final TextView badge;
        final Context ctx;

        ToggleRowHolder(Context ctx, LinearLayout row, TextView badge) {
            this.ctx = ctx;
            this.row = row;
            this.badge = badge;
        }

        void setChecked(boolean on) {
            badge.setText(on ? "已开启" : "已关闭");
            badge.setTextColor(on ? Theme.GREEN : Theme.MUTED);
            badge.setBackground(Theme.rounded(ctx, on ? Theme.GREEN_BG : Theme.SURFACE_2, on ? Theme.GREEN : Theme.HAIRLINE, 99));
        }
    }

    static ToggleRowHolder makeToggleRow(Context ctx, String title, String subtitle, boolean checked) {
        LinearLayout row = new LinearLayout(ctx);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 14));
        int p = Theme.dp(ctx, 14);
        row.setPadding(p, Theme.dp(ctx, 11), Theme.dp(ctx, 12), Theme.dp(ctx, 11));

        LinearLayout texts = new LinearLayout(ctx);
        texts.setOrientation(LinearLayout.VERTICAL);

        TextView t1 = new TextView(ctx);
        t1.setText(title);
        t1.setTextColor(Theme.TEXT);
        t1.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        t1.setTypeface(Typeface.DEFAULT_BOLD);
        texts.addView(t1, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        ));

        TextView t2 = new TextView(ctx);
        t2.setText(subtitle);
        t2.setTextColor(Theme.MUTED);
        t2.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        t2.setLineSpacing(0f, 1.2f);
        LinearLayout.LayoutParams t2Lp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        t2Lp.topMargin = Theme.dp(ctx, 2);
        texts.addView(t2, t2Lp);

        LinearLayout.LayoutParams txtLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        txtLp.rightMargin = Theme.dp(ctx, 10);
        row.addView(texts, txtLp);

        TextView badge = Theme.pillChip(ctx, "", Theme.SURFACE_2, Theme.HAIRLINE, Theme.MUTED);
        row.addView(badge);

        ToggleRowHolder holder = new ToggleRowHolder(ctx, row, badge);
        holder.setChecked(checked);
        return holder;
    }

    static TextView makeSecondaryAction(Context ctx, String label) {
        TextView tv = new TextView(ctx);
        tv.setText(label);
        tv.setTextColor(Theme.TEXT_SOFT);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        tv.setGravity(Gravity.CENTER);
        tv.setSingleLine(true);
        tv.setEllipsize(TextUtils.TruncateAt.END);
        tv.setBackground(Theme.rounded(ctx, Theme.SURFACE_2, Theme.HAIRLINE, 14));
        tv.setPadding(Theme.dp(ctx, 16), Theme.dp(ctx, 12), Theme.dp(ctx, 16), Theme.dp(ctx, 12));
        return tv;
    }

    static TextView makePrimaryAction(Context ctx, String label) {
        TextView tv = new TextView(ctx);
        tv.setText(label);
        tv.setTextColor(Theme.PRIMARY_BTN_TEXT);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setGravity(Gravity.CENTER);
        tv.setSingleLine(true);
        tv.setEllipsize(TextUtils.TruncateAt.END);
        tv.setBackground(Theme.rounded(ctx, Theme.PRIMARY_BTN, 0, 14));
        tv.setPadding(Theme.dp(ctx, 16), Theme.dp(ctx, 12), Theme.dp(ctx, 16), Theme.dp(ctx, 12));
        return tv;
    }

    static void addWithTopMargin(LinearLayout parent, View child, int topDp) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        lp.topMargin = Theme.dp(parent.getContext(), topDp);
        parent.addView(child, lp);
    }
}
