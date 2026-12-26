package com.minharness.app;

import android.content.Context;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Geek / device-level bottom-sheet modals extracted from {@link UiSheets}:
 * VirtualDisplay manager, server port settings, L3 physical KVM, app picker, and LSPilot.
 */
public final class GeekSheets {
    private GeekSheets() {}

    public interface VirtualDisplayActionCallback {
        void onAction(String operation);
    }

    public static void showVirtualDisplaySheet(
        Context ctx,
        JSONObject status,
        android.graphics.Bitmap previewBmp,
        boolean previewOverlayVisible,
        VirtualDisplayActionCallback cb
    ) {
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(ctx);
        UiSheets.addHandle(ctx, host.sheet);
        UiSheets.addSheetTitle(ctx, host.sheet, "后台虚拟副屏 (VirtualDisplay)");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(ctx);
        LinearLayout body = new LinearLayout(ctx);
        body.setOrientation(LinearLayout.VERTICAL);

        boolean active = status != null && status.optBoolean("active", false);
        int dispId = status != null ? status.optInt("display_id", 0) : 0;
        int activeDisp = status != null ? status.optInt("active_display_id", 0) : 0;
        int w = status != null ? status.optInt("width", 0) : 0;
        int h = status != null ? status.optInt("height", 0) : 0;
        int dpi = status != null ? status.optInt("dpi", 0) : 0;
        int tier = status != null ? status.optInt("tier", 0) : 0;

        TextView infoTv = new TextView(ctx);
        infoTv.setText(
            active
                ? ("状态：已激活 VirtualDisplay #" + dispId + "\n分辨率：" + w + " × " + h + " @ " + dpi + "dpi (Tier " + tier + ")\n当前路由：" + (activeDisp > 0 ? "虚拟屏 #" + activeDisp : "主屏 Display 0"))
                : ("状态：未创建虚拟副屏\n当前路由：主屏 Display " + activeDisp)
        );
        infoTv.setTextColor(Theme.TEXT_SOFT);
        infoTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        infoTv.setLineSpacing(0f, 1.35f);
        infoTv.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 12));
        int p = Theme.dp(ctx, 12);
        infoTv.setPadding(p, p, p, p);
        UiSheets.addWithTopMargin(body, infoTv, 10);

        if (previewBmp != null) {
            ImageView iv = new ImageView(ctx);
            iv.setImageBitmap(previewBmp);
            iv.setAdjustViewBounds(true);
            iv.setMaxHeight(Theme.dp(ctx, 260));
            iv.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 12));
            UiSheets.addWithTopMargin(body, iv, 10);
        }

        View previewOverlayRow = UiSheets.makeActionRow(
            ctx,
            previewOverlayVisible ? "关闭悬浮小窗实时预览" : "开启悬浮小窗实时预览",
            previewOverlayVisible
                ? "当前正在屏幕上方悬浮展示虚拟屏画面，点击可关闭"
                : "在屏幕上方打开可拖拽缩放的画中画小窗，实时观看 AI 在虚拟屏的操作"
        );
        previewOverlayRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onAction(previewOverlayVisible ? "hide_preview" : "show_preview");
        });
        UiSheets.addWithTopMargin(body, previewOverlayRow, 10);

        View createRow = UiSheets.makeActionRow(ctx, "创建并切换到虚拟副屏", "建立 1080×2400 后台虚拟屏并接管后续任务");
        createRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onAction("create");
        });
        UiSheets.addWithTopMargin(body, createRow, 10);

        View mainRow = UiSheets.makeActionRow(ctx, "切换回手机主屏 (Display 0)", "保留虚拟屏但不占用主屏操作路由");
        mainRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onAction("use_main");
        });
        UiSheets.addWithTopMargin(body, mainRow, 8);

        View destroyRow = UiSheets.makeActionRow(ctx, "销毁虚拟副屏", "释放 VirtualDisplay 与 ImageReader 资源");
        destroyRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onAction("destroy");
        });
        UiSheets.addWithTopMargin(body, destroyRow, 8);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 6);

        LinearLayout footer = new LinearLayout(ctx);
        footer.setOrientation(LinearLayout.HORIZONTAL);
        TextView refBtn = UiSheets.makeSecondaryAction(ctx, "刷新预览");
        refBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onAction("refresh");
        });
        LinearLayout.LayoutParams rLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        rLp.rightMargin = Theme.dp(ctx, 8);
        footer.addView(refBtn, rLp);

        TextView closeBtn = UiSheets.makePrimaryAction(ctx, "关闭");
        closeBtn.setOnClickListener(v -> host.dialog.dismiss());
        footer.addView(closeBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        UiSheets.addWithTopMargin(host.sheet, footer, 12);

        host.show();
    }

    public interface ServerPortCallback {
        void onSaveAndRestart(String host, int port);
    }

    public static void showServerPortSheet(
        Context ctx,
        String currentHost,
        int currentPort,
        ServerPortCallback cb
    ) {
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(ctx);
        UiSheets.addHandle(ctx, host.sheet);
        UiSheets.addSheetTitle(ctx, host.sheet, "自定义本地服务端口");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(ctx);
        LinearLayout body = new LinearLayout(ctx);
        body.setOrientation(LinearLayout.VERTICAL);

        EditText portEt = UiSheets.addDarkField(
            ctx, body,
            "HTTP / WebSocket / MCP 监听端口（1024–65535）",
            String.valueOf(currentPort),
            "默认 18080，例如 28080",
            InputType.TYPE_CLASS_NUMBER
        );

        HorizontalScrollView presetScroll = new HorizontalScrollView(ctx);
        presetScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout presetRow = new LinearLayout(ctx);
        presetRow.setOrientation(LinearLayout.HORIZONTAL);
        for (int p : new int[]{18080, 28080, 38080, 8088}) {
            TextView chip = Theme.pillChip(ctx, String.valueOf(p), Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
            chip.setOnClickListener(v -> portEt.setText(String.valueOf(p)));
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            lp.rightMargin = Theme.dp(ctx, 8);
            presetRow.addView(chip, lp);
        }
        presetScroll.addView(presetRow);
        UiSheets.addWithTopMargin(body, presetScroll, 10);

        final boolean[] lanOn = {"0.0.0.0".equals(currentHost)};
        UiSheets.ToggleRowHolder lanRow = UiSheets.makeToggleRow(
            ctx,
            "允许局域网接入 (0.0.0.0)",
            "开启后同局域网设备可通过 Bearer Token 访问 Web UI 与 MCP；关闭仅监听 127.0.0.1",
            lanOn[0]
        );
        lanRow.row.setOnClickListener(v -> {
            lanOn[0] = !lanOn[0];
            lanRow.setChecked(lanOn[0]);
        });
        UiSheets.addWithTopMargin(body, lanRow.row, 12);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 6);

        TextView saveBtn = UiSheets.makePrimaryAction(ctx, "保存端口并重启引擎");
        saveBtn.setOnClickListener(v -> {
            int port;
            try {
                port = Integer.parseInt(portEt.getText().toString().trim());
            } catch (Exception e) {
                Toast.makeText(ctx, "请输入有效端口号（1024–65535）", Toast.LENGTH_SHORT).show();
                return;
            }
            if (port < DaemonManager.MIN_PORT || port > DaemonManager.MAX_PORT) {
                Toast.makeText(ctx, "端口必须在 1024 ~ 65535 之间", Toast.LENGTH_SHORT).show();
                return;
            }
            host.dialog.dismiss();
            cb.onSaveAndRestart(lanOn[0] ? "0.0.0.0" : "127.0.0.1", port);
        });
        UiSheets.addWithTopMargin(host.sheet, saveBtn, 14);
        host.show();
    }

    public interface KvmActionCallback {
        void onRefresh(boolean withCamera);
        void onStartAiPrompt(String prompt);
        void onGadgetProfile(String profile, String isoPath);
        void onIsoOp(String operation, String isoPath);
        void onSendKey(String keys, int repeat);
        void onTypeText(String text, boolean pressEnter);
    }

    public static void showKvmSheet(
        Context ctx,
        JSONObject status,
        android.graphics.Bitmap camBmp,
        KvmActionCallback cb
    ) {
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(ctx);
        UiSheets.addHandle(ctx, host.sheet);
        UiSheets.addSheetTitle(ctx, host.sheet, "L3 物理 AI KVM · AI 物理协作者");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(ctx);
        LinearLayout body = new LinearLayout(ctx);
        body.setOrientation(LinearLayout.VERTICAL);

        boolean fHid = status != null && status.optBoolean("f_hid_supported", false);
        boolean fMass = status != null && status.optBoolean("f_mass_storage_supported", false);
        boolean hidReady = status != null && status.optBoolean("hid_ready", false);
        boolean kvmActive = status != null && status.optBoolean("kvm_active", false);
        boolean backupExists = status != null && status.optBoolean("backup_exists", false);
        String activeIso = status != null ? status.optString("active_iso", "") : "";
        String usbState = status != null ? status.optString("usb_state", "unknown") : "unknown";
        String udcState = status != null ? status.optString("udc_state", "unknown") : "unknown";
        String gadgetUdc = status != null ? status.optString("gadget_udc", "") : "";
        String linked = status != null ? status.optString("linked_functions", "") : "";

        String usbHuman;
        if (kvmActive && gadgetUdc.isEmpty() && backupExists) {
            usbHuman = "USB 控制器未绑定（待恢复）";
        } else if (hidReady) {
            usbHuman = "HID 物理键鼠已接管";
        } else if (kvmActive) {
            usbHuman = "KVM 虚拟设备已激活";
        } else {
            usbHuman = "正常默认 (" + UiSheets.safeStr(usbState, "-") + ")";
        }

        String udcHuman;
        if ("configured".equalsIgnoreCase(udcState)) {
            udcHuman = "configured（已连电脑）";
        } else if ("not attached".equalsIgnoreCase(udcState)) {
            udcHuman = "not attached（未接电脑或待恢复）";
        } else {
            udcHuman = UiSheets.safeStr(udcState, "-");
        }

        TextView infoTv = new TextView(ctx);
        infoTv.setText(
            "内核能力：f_hid " + (fHid ? "✅支持" : "⚠️未内置")
            + " · f_mass_storage " + (fMass ? "✅支持" : "⚠️未知")
            + "\nUSB 模式：" + usbHuman
            + "\n连接状态：" + udcHuman
            + (linked.isEmpty() ? "" : ("\n已挂载功能：" + linked))
        );
        infoTv.setTextColor(kvmActive ? Theme.AMBER : Theme.TEXT_SOFT);
        infoTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        infoTv.setLineSpacing(0f, 1.38f);
        infoTv.setBackground(Theme.rounded(
            ctx,
            kvmActive ? Theme.AMBER_BG : Theme.CODE_BG,
            kvmActive ? Theme.AMBER : Theme.HAIRLINE,
            12
        ));
        int pad = Theme.dp(ctx, 12);
        infoTv.setPadding(pad, pad, pad, pad);
        UiSheets.addWithTopMargin(body, infoTv, 10);

        UiSheets.addSectionLabel(ctx, body, "🤖 让 AI 带你玩（点击直接开聊）");

        String[][] scenarios = {
            {
                "👋 30 秒新手体验（体检 · 敲招呼 · 安全还原）",
                "AI 先体检硬件、带你确认光标并敲一段打字机问候，随后自动还原 USB",
                "我们一起做一个 30 秒 L3 物理 AI KVM 新手体验：\n"
                    + "1) 先调用 kvm_status 体检，用通俗中文告诉我本机内核 f_hid 是否支持、当前有没有连上电脑（udc_state）；\n"
                    + "2) 如果支持 HID，先用 ask_user 引导我在电脑上打开一个空白记事本/编辑器并把光标点进去（顺便提醒如果 Mac 弹出「键盘设置助理」直接关掉就行）；\n"
                    + "3) 经我确认后，调用 kvm_usb_gadget(profile=\"hid\") 启用物理键盘，再用 kvm_hid_type(char_delay_ms=45, press_enter=true) 以打字机节奏输入一句简短有趣的英文 MinHarness 问候；\n"
                    + "4) 完成后立刻调用 kvm_usb_gadget(profile=\"restore\") 安全恢复手机默认 USB 模式，并把核验后的 udc 和 udc_state 告诉我。"
            },
            {
                "⌨️ AI 隔空代打 / 跨端剪贴板",
                "把手机剪贴板或 AI 写的英文/命令/ASCII 彩蛋直接敲进电脑",
                "我想体验 L3 物理 KVM 隔空代打功能：\n"
                    + "1) 先调用 kvm_status 检查当前 USB 与 HID 状态并简短汇报；\n"
                    + "2) 用 ask_user 问我想往电脑里物理输入什么英文文本/命令（或要不要读取手机剪贴板再精简成 ASCII），并提醒我先把电脑光标点进目标窗口；\n"
                    + "3) 请注意物理键盘只支持 ASCII 字符，如实说明并在我确认后启用 HID、用自然打字节奏输入，完成后问我是否恢复默认 USB。"
            },
            {
                "📷 拍屏问 AI · 顺手敲修复命令",
                "后置镜头看电脑报错或终端，AI 先讲人话再代你执行",
                "请用 L3 物理 AI KVM 帮我看一下外接电脑屏幕：\n"
                    + "1) 先调用 kvm_status 和 kvm_capture_camera(lens=\"back\", reason=\"查看外接电脑屏幕当前画面\") 观察屏幕；\n"
                    + "2) 用大白话解释你在电脑屏幕上看到的内容、报错或菜单，并给出下一步建议；\n"
                    + "3) 如果需要向电脑发送按键或命令，先通过 ask_user 征求我同意并确保 HID 已启用后再执行。"
            },
            {
                "☕ 桌面防锁屏 / 轻量物理助手",
                "零漂移轻晃鼠标防休眠，或用对话触发轻量桌面快捷键",
                "我想使用 L3 物理 KVM 做轻量桌面助手：\n"
                    + "1) 先调用 kvm_status 检查硬件和连接状态；\n"
                    + "2) 问我是想执行几轮防锁屏轻晃鼠标（kvm_hid_mouse operation=\"jiggle\"），还是发一个轻量桌面快捷键（如 Mac 的 CMD+SPACE / CTRL+CMD+Q，或 Win 的 WIN+R / WIN+L）；\n"
                    + "3) 操作前确保启用 HID，结束后提醒我可以随时安全恢复默认 USB。"
            }
        };

        for (int i = 0; i < scenarios.length; i++) {
            final String[] sc = scenarios[i];
            View scRow = UiSheets.makeActionRow(ctx, sc[0], sc[1]);
            scRow.setOnClickListener(v -> {
                host.dialog.dismiss();
                cb.onStartAiPrompt(sc[2]);
            });
            UiSheets.addWithTopMargin(body, scRow, i == 0 ? 6 : 8);
        }

        LinearLayout restoreRow = (LinearLayout) UiSheets.makeActionRow(
            ctx,
            "🛡️ 安全恢复手机默认 USB 模式",
            "释放按键、清理 HID 并强制重绑 UDC，恢复后自动核验"
        );
        if (kvmActive) {
            restoreRow.setBackground(Theme.rounded(ctx, Theme.AMBER_BG, Theme.AMBER, 14));
        }
        restoreRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onGadgetProfile("restore", null);
        });
        UiSheets.addWithTopMargin(body, restoreRow, 10);

        if (camBmp != null) {
            ImageView iv = new ImageView(ctx);
            iv.setImageBitmap(camBmp);
            iv.setAdjustViewBounds(true);
            iv.setMaxHeight(Theme.dp(ctx, 220));
            iv.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 12));
            UiSheets.addWithTopMargin(body, iv, 10);
        }

        // Collapsible advanced manual debugging & ISO controls (collapsed by default)
        final LinearLayout advBox = new LinearLayout(ctx);
        advBox.setOrientation(LinearLayout.VERTICAL);
        advBox.setVisibility(camBmp != null ? View.VISIBLE : View.GONE);

        TextView advToggle = UiSheets.makeSecondaryAction(
            ctx,
            camBmp != null ? "⚙️ 高级手动调试与 ISO 管理（点击收起）" : "⚙️ 高级手动调试与 ISO 管理（点击展开）"
        );
        advToggle.setOnClickListener(v -> {
            boolean show = advBox.getVisibility() != View.VISIBLE;
            advBox.setVisibility(show ? View.VISIBLE : View.GONE);
            advToggle.setText(show ? "⚙️ 高级手动调试与 ISO 管理（点击收起）" : "⚙️ 高级手动调试与 ISO 管理（点击展开）");
        });
        UiSheets.addWithTopMargin(body, advToggle, 10);

        String defaultIso = !activeIso.isEmpty() ? activeIso : "/sdcard/Download/MinHarness/isos/ubuntu.iso";
        EditText isoEt = UiSheets.addDarkField(
            ctx, advBox,
            "ISO / IMG 镜像路径（/sdcard/Download/MinHarness/isos/）",
            defaultIso,
            "/sdcard/Download/MinHarness/isos/ubuntu.iso",
            InputType.TYPE_CLASS_TEXT
        );

        JSONArray isoArr = status != null ? status.optJSONArray("iso_files") : null;
        if (isoArr != null && isoArr.length() > 0) {
            HorizontalScrollView isoScroll = new HorizontalScrollView(ctx);
            isoScroll.setHorizontalScrollBarEnabled(false);
            LinearLayout isoChips = new LinearLayout(ctx);
            isoChips.setOrientation(LinearLayout.HORIZONTAL);
            for (int i = 0; i < Math.min(isoArr.length(), 8); i++) {
                String fn = isoArr.optString(i, "");
                if (fn.isEmpty()) continue;
                TextView c = Theme.pillChip(ctx, fn, Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
                c.setOnClickListener(v -> isoEt.setText("/sdcard/Download/MinHarness/isos/" + fn));
                LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                lp.rightMargin = Theme.dp(ctx, 6);
                isoChips.addView(c, lp);
            }
            isoScroll.addView(isoChips);
            UiSheets.addWithTopMargin(advBox, isoScroll, 8);
        }

        View hidBtn = UiSheets.makeActionRow(ctx, "手动启用 USB HID 物理键鼠", "配置 ConfigFS 纯净键盘与鼠标描述符（恢复后自动还原 ADB）");
        hidBtn.setOnClickListener(v -> { host.dialog.dismiss(); cb.onGadgetProfile("hid", null); });
        UiSheets.addWithTopMargin(advBox, hidBtn, 10);

        View comboBtn = UiSheets.makeActionRow(ctx, "手动启用 HID 键鼠 + ISO 虚拟光驱", "同时暴露键盘/鼠标与可启动 CD-ROM 镜像");
        comboBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onGadgetProfile("hid_storage", isoEt.getText().toString().trim());
        });
        UiSheets.addWithTopMargin(advBox, comboBtn, 8);

        View mountBtn = UiSheets.makeActionRow(ctx, "热挂载上方路径镜像", "在不断开连接的情况下挂载 ISO/IMG");
        mountBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onIsoOp("mount", isoEt.getText().toString().trim());
        });
        UiSheets.addWithTopMargin(advBox, mountBtn, 8);

        LinearLayout isoSubRow = new LinearLayout(ctx);
        isoSubRow.setOrientation(LinearLayout.HORIZONTAL);
        TextView ejectBtn = UiSheets.makeSecondaryAction(ctx, "⏏️ 弹出镜像");
        ejectBtn.setOnClickListener(v -> { host.dialog.dismiss(); cb.onIsoOp("eject", null); });
        LinearLayout.LayoutParams eLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        eLp.rightMargin = Theme.dp(ctx, 6);
        isoSubRow.addView(ejectBtn, eLp);
        TextView mkImgBtn = UiSheets.makeSecondaryAction(ctx, "💾 建256M镜像");
        mkImgBtn.setOnClickListener(v -> { host.dialog.dismiss(); cb.onIsoOp("create_img", null); });
        isoSubRow.addView(mkImgBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        UiSheets.addWithTopMargin(advBox, isoSubRow, 8);

        UiSheets.addSectionLabel(ctx, advBox, "手动快捷物理按键（直接发送到目标电脑）");
        HorizontalScrollView keyScroll = new HorizontalScrollView(ctx);
        keyScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout keyRow = new LinearLayout(ctx);
        keyRow.setOrientation(LinearLayout.HORIZONTAL);
        for (String k : new String[]{"CMD+SPACE", "F12", "DEL", "ESC", "ENTER", "TAB", "CTRL+ALT+DEL"}) {
            TextView kc = Theme.pillChip(ctx, k, Theme.SURFACE_2, Theme.HAIRLINE, Theme.TEXT);
            kc.setOnClickListener(v -> cb.onSendKey(k, 1));
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            lp.rightMargin = Theme.dp(ctx, 8);
            keyRow.addView(kc, lp);
        }
        keyScroll.addView(keyRow);
        UiSheets.addWithTopMargin(advBox, keyScroll, 8);

        EditText typeEt = UiSheets.addDarkField(
            ctx, advBox,
            "手动发送 ASCII 文本 / 命令",
            "",
            "例如 ls -la /var/log",
            InputType.TYPE_CLASS_TEXT
        );
        TextView sendTypeBtn = UiSheets.makeSecondaryAction(ctx, "⌨️ 物理输入并按 Enter");
        sendTypeBtn.setOnClickListener(v -> {
            String t = typeEt.getText().toString();
            if (!t.isEmpty()) {
                cb.onTypeText(t, true);
                typeEt.setText("");
            }
        });
        UiSheets.addWithTopMargin(advBox, sendTypeBtn, 8);

        UiSheets.addWithTopMargin(body, advBox, 8);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 6);

        LinearLayout footer = new LinearLayout(ctx);
        footer.setOrientation(LinearLayout.HORIZONTAL);
        TextView camBtn = UiSheets.makeSecondaryAction(ctx, "📷 抓拍屏幕");
        camBtn.setOnClickListener(v -> { host.dialog.dismiss(); cb.onRefresh(true); });
        LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        cLp.rightMargin = Theme.dp(ctx, 8);
        footer.addView(camBtn, cLp);
        TextView closeBtn = UiSheets.makePrimaryAction(ctx, "关闭");
        closeBtn.setOnClickListener(v -> host.dialog.dismiss());
        footer.addView(closeBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        UiSheets.addWithTopMargin(host.sheet, footer, 12);

        host.show();
    }

    public interface AppPickCallback {
        void onPick(String pkg, String label);
    }

    public static void showAppPickerSheet(
        Context ctx,
        JSONArray installedApps,
        AppPickCallback cb
    ) {
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(ctx);
        UiSheets.addHandle(ctx, host.sheet);
        UiSheets.addSheetTitle(ctx, host.sheet, "选择本机目标应用");

        EditText searchEt = UiSheets.addDarkField(
            ctx,
            host.sheet,
            "搜索应用名称或包名",
            "",
            "输入关键词过滤（如 微信 / settings / alipay）",
            InputType.TYPE_CLASS_TEXT
        );

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(ctx);
        int screenH = ctx.getResources().getDisplayMetrics().heightPixels;
        sv.setPreferredCapPx(Math.min(Theme.dp(ctx, 400), (int) (screenH * 0.52f)));
        LinearLayout listBody = new LinearLayout(ctx);
        listBody.setOrientation(LinearLayout.VERTICAL);

        Runnable renderList = () -> {
            listBody.removeAllViews();
            String q = searchEt.getText().toString().trim().toLowerCase(java.util.Locale.US);
            if (installedApps == null || installedApps.length() == 0) {
                TextView emptyTv = new TextView(ctx);
                emptyTv.setText("暂未获取到已安装应用列表，可直接返回手动填写包名。");
                emptyTv.setTextColor(Theme.MUTED);
                emptyTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
                UiSheets.addWithTopMargin(listBody, emptyTv, 8);
                return;
            }
            int shown = 0;
            for (int i = 0; i < installedApps.length(); i++) {
                JSONObject item = installedApps.optJSONObject(i);
                if (item == null) continue;
                String pkg = item.optString("package", "").trim();
                String label = item.optString("label", pkg).trim();
                if (pkg.isEmpty()) continue;
                if (!q.isEmpty()) {
                    String hay = (label + " " + pkg).toLowerCase(java.util.Locale.US);
                    if (!hay.contains(q)) continue;
                }
                if (shown >= 80) {
                    TextView moreTv = new TextView(ctx);
                    moreTv.setText("已显示前 80 条匹配项，请输入更精确的关键词缩小范围…");
                    moreTv.setTextColor(Theme.MUTED);
                    moreTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
                    UiSheets.addWithTopMargin(listBody, moreTv, 8);
                    break;
                }
                View row = UiSheets.makeOptionRow(ctx, label.isEmpty() ? pkg : label, pkg, false);
                row.setOnClickListener(v -> {
                    host.dialog.dismiss();
                    cb.onPick(pkg, label);
                });
                UiSheets.addWithTopMargin(listBody, row, shown == 0 ? 4 : 6);
                shown++;
            }
            if (shown == 0) {
                TextView noneTv = new TextView(ctx);
                noneTv.setText("没有找到匹配 \"" + q + "\" 的应用");
                noneTv.setTextColor(Theme.MUTED);
                noneTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
                UiSheets.addWithTopMargin(listBody, noneTv, 8);
            }
        };

        searchEt.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) {}
            @Override public void afterTextChanged(Editable s) { renderList.run(); }
        });
        renderList.run();

        sv.addView(listBody, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 8);

        TextView closeBtn = UiSheets.makeSecondaryAction(ctx, "取消");
        closeBtn.setOnClickListener(v -> host.dialog.dismiss());
        UiSheets.addWithTopMargin(host.sheet, closeBtn, 10);
        host.show();
    }

    public interface PilotActionCallback {
        void onRefresh();
        void onStartAiPrompt(String prompt);
        void onAnalyze(String pkg, String mode, String query);
        void onListRulesAndScripts(String pkg);
        void onAddTraceRule(String pkg, String className, String methodName, boolean restart);
        void onReadLogs(String pkg);
        void onCleanupPackage(String pkg);
    }

    public static void showPilotSheet(Context ctx, JSONObject status, PilotActionCallback cb) {
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(ctx);
        UiSheets.addHandle(ctx, host.sheet);
        UiSheets.addSheetTitle(ctx, host.sheet, "LSPilot · Root AI 逆向与动态 Hook 副驾");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(ctx);
        LinearLayout body = new LinearLayout(ctx);
        body.setOrientation(LinearLayout.VERTICAL);

        boolean rootReady = status != null && status.optBoolean("root_ready", false);
        String rootMgr = status != null ? status.optString("root_manager", "unknown") : "unknown";
        boolean zygisk = status != null && status.optBoolean("zygisk_detected", false);
        boolean lspInstalled = status != null && status.optBoolean("lsposed_installed", false);
        boolean lspActive = status != null && status.optBoolean("lsposed_active", false);
        boolean modSeen = status != null && status.optBoolean("minharness_module_seen", false);
        boolean sdkReady = status != null && status.optBoolean("sdk_ready", false);
        String fgPkg = status != null ? status.optString("foreground_package", "").trim() : "";
        JSONArray cfgPkgs = status != null ? status.optJSONArray("configured_packages") : null;
        JSONArray installedApps = status != null ? status.optJSONArray("installed_apps") : null;
        int cfgCount = cfgPkgs != null ? cfgPkgs.length() : 0;

        String lspLine;
        if (lspActive && modSeen) {
            lspLine = "✅ 已激活（已探测到 MinHarness LSPilot 模块）";
        } else if (lspActive) {
            lspLine = "🟡 LSPosed 运行中（请在 LSPosed 管理器启用 MinHarness 并勾作用域）";
        } else if (lspInstalled) {
            lspLine = "🟡 已安装 LSPosed（待激活或暂无目标触发日志）";
        } else {
            lspLine = "⚠️ 未检测到 LSPosed（纯 Rust DEX 分析仍可用，可让 AI 装模块）";
        }

        TextView statusTv = new TextView(ctx);
        statusTv.setText(
            "Root 运行时：" + (rootReady ? ("✅ 已就绪 (" + rootMgr + ")") : ("⚠️ 未就绪 (" + rootMgr + ")"))
            + " · Zygisk " + (zygisk ? "✅" : "⚠️")
            + "\nLSPosed 状态：" + lspLine
            + "\n端上 DEX SDK：" + (sdkReady ? "✅ 就绪（支持单文件 .dex 热编译）" : "⚠️ 未安装（热规则可用，脚本需先装 SDK）")
            + "\n已挂载 Hook 应用：" + cfgCount + " 个"
        );
        statusTv.setTextColor(cfgCount > 0 ? Theme.AMBER : Theme.TEXT_SOFT);
        statusTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.2f);
        statusTv.setLineSpacing(0f, 1.38f);
        statusTv.setBackground(Theme.rounded(
            ctx,
            cfgCount > 0 ? Theme.AMBER_BG : Theme.CODE_BG,
            cfgCount > 0 ? Theme.AMBER : Theme.HAIRLINE,
            12
        ));
        int pad = Theme.dp(ctx, 12);
        statusTv.setPadding(pad, pad, pad, pad);
        UiSheets.addWithTopMargin(body, statusTv, 8);

        String initialPkg = "com.android.settings";
        if (cfgPkgs != null && cfgPkgs.length() > 0) {
            JSONObject first = cfgPkgs.optJSONObject(0);
            String fp = first != null ? first.optString("package_name", "").trim() : "";
            if (!fp.isEmpty()) initialPkg = fp;
        } else if (!fgPkg.isEmpty() && !"com.minharness.app".equals(fgPkg)) {
            initialPkg = fgPkg;
        }

        EditText pkgEt = UiSheets.addDarkField(
            ctx, body,
            "目标应用包名（下方 AI 场景将围绕此应用执行）",
            initialPkg,
            "例如 com.example.app",
            InputType.TYPE_CLASS_TEXT
        );

        HorizontalScrollView chipScroll = new HorizontalScrollView(ctx);
        chipScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout chipRow = new LinearLayout(ctx);
        chipRow.setOrientation(LinearLayout.HORIZONTAL);

        TextView pickAppChip = Theme.pillChip(ctx, "🔎 选本机 App", Theme.SURFACE_2, Theme.BRAND, Theme.BRAND);
        pickAppChip.setOnClickListener(v -> showAppPickerSheet(ctx, installedApps, (pickedPkg, pickedLabel) -> {
            pkgEt.setText(pickedPkg);
            Toast.makeText(ctx, "已选定: " + pickedLabel, Toast.LENGTH_SHORT).show();
        }));
        LinearLayout.LayoutParams pkLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        pkLp.rightMargin = Theme.dp(ctx, 6);
        chipRow.addView(pickAppChip, pkLp);

        if (!fgPkg.isEmpty() && !"com.minharness.app".equals(fgPkg)) {
            TextView fgChip = Theme.pillChip(ctx, "📱 前台: " + fgPkg, Theme.GREEN_BG, Theme.BRAND, Theme.BRAND);
            fgChip.setOnClickListener(v -> pkgEt.setText(fgPkg));
            LinearLayout.LayoutParams fgLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            fgLp.rightMargin = Theme.dp(ctx, 6);
            chipRow.addView(fgChip, fgLp);
        }

        if (cfgPkgs != null) {
            for (int i = 0; i < Math.min(cfgPkgs.length(), 8); i++) {
                JSONObject item = cfgPkgs.optJSONObject(i);
                if (item == null) continue;
                String cp = item.optString("package_name", "").trim();
                if (cp.isEmpty()) continue;
                int rt = item.optInt("rules_total", 0);
                JSONArray scArr = item.optJSONArray("scripts");
                int sc = scArr != null ? scArr.length() : 0;
                TextView hc = Theme.pillChip(
                    ctx,
                    "🧬 " + cp + " (" + rt + "规/" + sc + "脚)",
                    Theme.AMBER_BG,
                    Theme.AMBER,
                    Theme.AMBER
                );
                hc.setOnClickListener(v -> pkgEt.setText(cp));
                LinearLayout.LayoutParams hLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                hLp.rightMargin = Theme.dp(ctx, 6);
                chipRow.addView(hc, hLp);
            }
        }
        chipScroll.addView(chipRow);
        UiSheets.addWithTopMargin(body, chipScroll, 8);

        UiSheets.addSectionLabel(ctx, body, "🤖 让 AI 领航 LSPilot（点击直接开聊）");

        String[][] scenarios = {
            {
                "🚀 LSPosed 体检 & 通道验通",
                "先查 Root/Zygisk/LSPosed/SDK 与模块日志，引导勾选作用域并用无害 Trace 验通链路",
                "check"
            },
            {
                "🎯 活体界面溯源 & 实时 Trace 调试",
                "结合界面控件与纯 Rust DEX 反汇编精准找方法，热下发 Trace 触发后翻译成大白话",
                "trace"
            },
            {
                "✨ 对话式动态 Hook 调教（热规则 / 单文件 DEX）",
                "先反汇编核实真实签名并征得同意，再用免重编译规则或单文件 .dex 实现安全定制",
                "hook"
            },
            {
                "🩺 Hook 排障急救 / 升级独立模块 APK",
                "联查 pilot.log 与 logcat 诊断失效/闪退并修复回滚，或固化打包为独立 LSPosed APK",
                "doctor"
            }
        };

        for (int i = 0; i < scenarios.length; i++) {
            final String[] sc = scenarios[i];
            View scRow = UiSheets.makeActionRow(ctx, sc[0], sc[1]);
            scRow.setOnClickListener(v -> {
                String pkg = pkgEt.getText().toString().trim();
                String targetDesc = pkg.isEmpty() ? "（请先通过 ask_user 向我确认目标应用包名）" : ("目标应用包名：`" + pkg + "`");
                String prompt;
                switch (sc[2]) {
                    case "check":
                        prompt = "请带我做一次 LSPilot Root/LSPosed 体检与通道验通（" + targetDesc + "）：\n"
                            + "1) 先调用 pilot_status 全面体检 Root 管理器、Zygisk、LSPosed 激活状态、MinHarness 模块加载日志、端上 DEX SDK 就绪度以及当前已挂载 Hook 的应用；\n"
                            + "2) 如果还没检测到 LSPosed，用通俗中文告诉我缺少什么，并询问我是否需要用 probe_system(scope=\"ksu\") + download_github_release 协助安装；\n"
                            + "3) 如果 LSPosed 已安装，先检查目标应用是否已经在 LSPosed 管理器中启用 MinHarness 模块与作用域，必要时用 ask_user 引导我勾选并强停应用；\n"
                            + "4) 通道确认后，如我同意验证目标应用，先用 pilot_analyze_apk(mode=\"summary\") 找一个安全的常见生命周期/界面入口方法，下发一条只读 trace 规则并触发一次，读取 pilot_read_logs 确认 Hook 100% 生效后清理该测试规则。";
                        break;
                    case "trace":
                        prompt = "请帮我对目标应用进行「活体界面溯源 & 实时 Trace 调试」（" + targetDesc + "）：\n"
                            + "1) 先调用 pilot_status 检查运行环境与目标包状态；\n"
                            + "2) 用 ask_user 问我想追踪目标应用的哪个页面/按钮或功能逻辑（如果需要，可先调用 dev_inspect_app 或观察前台界面获取真实 Activity 与控件 ID 线索）；\n"
                            + "3) 拿着真实线索调用 pilot_analyze_apk（search_strings / search_classes / inspect_class / disassemble_method）锁定真实混淆类名与方法签名，严禁盲猜；\n"
                            + "4) 下发只读 pilot_rules(action=\"trace\", include_stack=true) 并重启或触发对应界面（可按需使用后台 virtual_display），随后调用 pilot_read_logs 把参数、返回值与调用栈翻译成清晰中文解释给我听。";
                        break;
                    case "hook":
                        prompt = "我想用 LSPilot 对目标应用做「对话式动态 Hook 调教」（" + targetDesc + "）：\n"
                            + "1) 先调用 pilot_status 确认 LSPosed 与端上 SDK 状态；\n"
                            + "2) 通过 ask_user 了解我想定制的合法 UI/UX 体验优化或调试需求；\n"
                            + "3) 先用 pilot_analyze_apk 查清真实类/方法并反汇编核实返回值与参数类型，先用只读 trace 验证能稳定命中；\n"
                            + "4) 修改行为前（pilot_rules 的 replace_return/modify_args/nop，或 sdk_ready=true 时用 pilot_deploy_script 热编译单文件 .dex），用通俗中文向我说明改动点与影响并经我确认后再部署；\n"
                            + "5) 部署后重启目标应用并调用 pilot_read_logs 验效，如有异常立即回滚或修复。";
                        break;
                    default:
                        prompt = "请帮我进行「LSPilot Hook 排障急救或模块升级」（" + targetDesc + "）：\n"
                            + "1) 先调用 pilot_status、pilot_rules(operation=\"list\")、pilot_scripts(operation=\"list\") 与 pilot_read_logs(lines=150) 全面核查现状；\n"
                            + "2) 如果当前存在失效（如 class not found / 混淆变动 / 未勾选作用域）或目标应用闪退，联查 dev_read_logcat 定位根因，并用 ask_user 询问我是要让 AI 自动重定位修复，还是一键清空规则与脚本恢复纯净；\n"
                            + "3) 如果当前 Hook 已经调通且运行稳定，询问我是否需要将其固化升级为独立的 LSPosed 模块 APK（使用 dev_init_project(template=\"lsposed\") + dev_build_apk 编译安装）。";
                        break;
                }
                host.dialog.dismiss();
                cb.onStartAiPrompt(prompt);
            });
            UiSheets.addWithTopMargin(body, scRow, i == 0 ? 6 : 8);
        }

        LinearLayout cleanupRow = (LinearLayout) UiSheets.makeActionRow(
            ctx,
            "🛡️ 一键彻底清空当前应用 Hook（规则 + 动态 DEX）",
            "清除全部规则与热部署 .dex 脚本并强停目标应用，立刻恢复纯净状态"
        );
        if (cfgCount > 0) {
            cleanupRow.setBackground(Theme.rounded(ctx, Theme.AMBER_BG, Theme.AMBER, 14));
        }
        cleanupRow.setOnClickListener(v -> {
            String pkg = pkgEt.getText().toString().trim();
            if (pkg.isEmpty()) {
                Toast.makeText(ctx, "请先填写或选择目标应用包名", Toast.LENGTH_SHORT).show();
                return;
            }
            host.dialog.dismiss();
            cb.onCleanupPackage(pkg);
        });
        UiSheets.addWithTopMargin(body, cleanupRow, 10);

        final LinearLayout advBox = new LinearLayout(ctx);
        advBox.setOrientation(LinearLayout.VERTICAL);
        advBox.setVisibility(View.GONE);

        TextView advToggle = UiSheets.makeSecondaryAction(ctx, "⚙️ 高级手动分析与 Hook 调试（点击展开）");
        advToggle.setOnClickListener(v -> {
            boolean show = advBox.getVisibility() != View.VISIBLE;
            advBox.setVisibility(show ? View.VISIBLE : View.GONE);
            advToggle.setText(show ? "⚙️ 高级手动分析与 Hook 调试（点击收起）" : "⚙️ 高级手动分析与 Hook 调试（点击展开）");
        });
        UiSheets.addWithTopMargin(body, advToggle, 10);

        EditText queryEt = UiSheets.addDarkField(
            ctx, advBox,
            "搜索词 / 类名 / 类名#方法名（分析用）",
            "",
            "例如 login 或 com.demo.Auth#check",
            InputType.TYPE_CLASS_TEXT
        );

        final String[] selectedMode = {"summary"};
        String[][] modes = {
            {"summary", "APK摘要"},
            {"search_strings", "字符串引用"},
            {"search_classes", "搜类"},
            {"search_methods", "搜方法"},
            {"inspect_class", "类详情"},
            {"disassemble_method", "反汇编"},
            {"resources", "ARSC资源"}
        };
        HorizontalScrollView modeScroll = new HorizontalScrollView(ctx);
        modeScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout modeRow = new LinearLayout(ctx);
        modeRow.setOrientation(LinearLayout.HORIZONTAL);
        final TextView[] modeTabs = new TextView[modes.length];
        Runnable syncModes = () -> {
            for (int i = 0; i < modes.length; i++) {
                boolean sel = modes[i][0].equals(selectedMode[0]);
                modeTabs[i].setTextColor(sel ? Theme.PRIMARY_BTN_TEXT : Theme.TEXT_SOFT);
                modeTabs[i].setBackground(Theme.rounded(ctx, sel ? Theme.PRIMARY_BTN : Theme.CODE_BG, sel ? 0 : Theme.HAIRLINE, 99));
            }
        };
        for (int i = 0; i < modes.length; i++) {
            final String mKey = modes[i][0];
            TextView tab = Theme.pillChip(ctx, modes[i][1], Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
            tab.setOnClickListener(v -> {
                selectedMode[0] = mKey;
                syncModes.run();
            });
            modeTabs[i] = tab;
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            lp.rightMargin = Theme.dp(ctx, 6);
            modeRow.addView(tab, lp);
        }
        syncModes.run();
        modeScroll.addView(modeRow);
        UiSheets.addWithTopMargin(advBox, modeScroll, 10);

        TextView analyzeBtn = UiSheets.makePrimaryAction(ctx, "🔍 执行纯 Rust 离线分析");
        analyzeBtn.setOnClickListener(v -> {
            String pkg = pkgEt.getText().toString().trim();
            if (pkg.isEmpty()) {
                Toast.makeText(ctx, "请先填写目标应用包名", Toast.LENGTH_SHORT).show();
                return;
            }
            host.dialog.dismiss();
            cb.onAnalyze(pkg, selectedMode[0], queryEt.getText().toString().trim());
        });
        UiSheets.addWithTopMargin(advBox, analyzeBtn, 10);

        UiSheets.addSectionLabel(ctx, advBox, "免重编译快速 Trace Hook 规则");
        EditText clsEt = UiSheets.addDarkField(ctx, advBox, "Hook 完整类名", "", "com.example.TargetClass", InputType.TYPE_CLASS_TEXT);
        EditText mthEt = UiSheets.addDarkField(ctx, advBox, "Hook 方法名（或 <init>）", "", "targetMethod", InputType.TYPE_CLASS_TEXT);

        LinearLayout hookBtns = new LinearLayout(ctx);
        hookBtns.setOrientation(LinearLayout.HORIZONTAL);
        TextView addHookBtn = UiSheets.makeSecondaryAction(ctx, "⚡ 下发 Trace 规则");
        addHookBtn.setOnClickListener(v -> {
            String pkg = pkgEt.getText().toString().trim();
            String cls = clsEt.getText().toString().trim();
            String mth = mthEt.getText().toString().trim();
            if (pkg.isEmpty() || cls.isEmpty() || mth.isEmpty()) {
                Toast.makeText(ctx, "请填写包名、类名和方法名", Toast.LENGTH_SHORT).show();
                return;
            }
            host.dialog.dismiss();
            cb.onAddTraceRule(pkg, cls, mth, true);
        });
        LinearLayout.LayoutParams hLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        hLp.rightMargin = Theme.dp(ctx, 8);
        hookBtns.addView(addHookBtn, hLp);

        TextView rulesBtn = UiSheets.makeSecondaryAction(ctx, "📜 规则与脚本");
        rulesBtn.setOnClickListener(v -> {
            String pkg = pkgEt.getText().toString().trim();
            if (pkg.isEmpty()) {
                Toast.makeText(ctx, "请先填写目标应用包名", Toast.LENGTH_SHORT).show();
                return;
            }
            host.dialog.dismiss();
            cb.onListRulesAndScripts(pkg);
        });
        hookBtns.addView(rulesBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        UiSheets.addWithTopMargin(advBox, hookBtns, 10);

        UiSheets.addWithTopMargin(body, advBox, 8);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 6);

        LinearLayout footer = new LinearLayout(ctx);
        footer.setOrientation(LinearLayout.HORIZONTAL);
        TextView logsBtn = UiSheets.makeSecondaryAction(ctx, "📋 日志");
        logsBtn.setOnClickListener(v -> {
            String pkg = pkgEt.getText().toString().trim();
            if (pkg.isEmpty()) {
                Toast.makeText(ctx, "请先填写目标应用包名", Toast.LENGTH_SHORT).show();
                return;
            }
            host.dialog.dismiss();
            cb.onReadLogs(pkg);
        });
        LinearLayout.LayoutParams lLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        lLp.rightMargin = Theme.dp(ctx, 6);
        footer.addView(logsBtn, lLp);

        TextView refBtn = UiSheets.makeSecondaryAction(ctx, "🔄 刷新");
        refBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onRefresh();
        });
        LinearLayout.LayoutParams rLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        rLp.rightMargin = Theme.dp(ctx, 6);
        footer.addView(refBtn, rLp);

        TextView closeBtn = UiSheets.makePrimaryAction(ctx, "关闭");
        closeBtn.setOnClickListener(v -> host.dialog.dismiss());
        footer.addView(closeBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        UiSheets.addWithTopMargin(host.sheet, footer, 12);

        host.show();
    }
}
