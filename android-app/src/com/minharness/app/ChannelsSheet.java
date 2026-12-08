package com.minharness.app;

import android.app.Activity;
import android.graphics.Typeface;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.concurrent.ExecutorService;

/**
 * Dedicated native bottom-sheet manager for v0.5.2 M3 Remote Messaging Channels:
 * Telegram Bot, Feishu/Lark WS, Matrix /sync, and signed Webhook.
 */
public final class ChannelsSheet {
    public interface ToastCallback {
        void onToast(String msg);
    }

    private ChannelsSheet() {}

    public static void show(Activity activity, ExecutorService io, ToastCallback toastCb) {
        if (activity == null) return;
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(activity);
        UiSheets.addHandle(activity, host.sheet);
        UiSheets.addSheetTitle(activity, host.sheet, "远程消息通道（Telegram / 飞书 / Matrix / Webhook）");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(activity);
        LinearLayout body = new LinearLayout(activity);
        body.setOrientation(LinearLayout.VERTICAL);

        int cp = Theme.dp(activity, 12);
        TextView secBanner = new TextView(activity);
        secBanner.setText("安全护栏：默认拒绝未在允许列表中的任何 chat_id / user_id（严禁 * 通配符）；凭证保存后界面仅回显脱敏预览。支持 /new /stop /status /approve /reject 与运行中 steer 插话。");
        secBanner.setTextColor(Theme.AMBER);
        secBanner.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        secBanner.setLineSpacing(0f, 1.25f);
        secBanner.setBackground(Theme.rounded(activity, Theme.AMBER_BG, Theme.AMBER, 14));
        secBanner.setPadding(cp, cp, cp, cp);
        UiSheets.addWithTopMargin(body, secBanner, 6);

        TextView toggleFormBtn = UiSheets.makeSecondaryAction(activity, "+ 添加 / 编辑远程消息通道");
        UiSheets.addWithTopMargin(body, toggleFormBtn, 10);

        LinearLayout form = new LinearLayout(activity);
        form.setOrientation(LinearLayout.VERTICAL);
        form.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
        form.setPadding(cp, cp, cp, cp);
        form.setVisibility(View.GONE);
        UiSheets.addWithTopMargin(body, form, 8);

        toggleFormBtn.setOnClickListener(v ->
            form.setVisibility(form.getVisibility() == View.VISIBLE ? View.GONE : View.VISIBLE)
        );

        UiSheets.addSectionLabel(activity, form, "平台类型");
        final String[] kindKeys = {"telegram", "feishu", "matrix", "webhook"};
        final String[] kindLabels = {"Telegram", "飞书", "Matrix", "Webhook"};
        final String[] activeKind = {"telegram"};
        LinearLayout kindRow = new LinearLayout(activity);
        kindRow.setOrientation(LinearLayout.HORIZONTAL);
        UiSheets.addWithTopMargin(form, kindRow, 6);
        TextView[] kindChips = new TextView[kindKeys.length];

        EditText idEt = UiSheets.addDarkField(activity, form, "Channel ID（2..48 英文/数字/_/-）", "", "例如：tg_main", InputType.TYPE_CLASS_TEXT);
        EditText nameEt = UiSheets.addDarkField(activity, form, "显示名称", "", "例如：我的 Telegram 助手", InputType.TYPE_CLASS_TEXT);
        EditText chatsEt = UiSheets.addDarkField(activity, form, "允许会话 ID（逗号分隔，不可填 *）", "", "123456789 或 oc_xxx 或 !room:matrix.org", InputType.TYPE_CLASS_TEXT);
        EditText usersEt = UiSheets.addDarkField(activity, form, "允许用户 ID（逗号分隔，不可填 *）", "", "123456789 或 ou_xxx 或 @user:matrix.org", InputType.TYPE_CLASS_TEXT);

        // Telegram fields
        LinearLayout tgBox = new LinearLayout(activity);
        tgBox.setOrientation(LinearLayout.VERTICAL);
        EditText tgTokenEt = UiSheets.addDarkField(activity, tgBox, "Telegram Bot Token（编辑留空保持原值）", "", "123456:ABC-DEF...", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        EditText tgBaseEt = UiSheets.addDarkField(activity, tgBox, "Telegram API Base URL", "https://api.telegram.org", "https://api.telegram.org", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        form.addView(tgBox);

        // Feishu fields
        LinearLayout fsBox = new LinearLayout(activity);
        fsBox.setOrientation(LinearLayout.VERTICAL);
        fsBox.setVisibility(View.GONE);
        EditText fsAppIdEt = UiSheets.addDarkField(activity, fsBox, "飞书 App ID", "", "cli_xxx", InputType.TYPE_CLASS_TEXT);
        EditText fsSecretEt = UiSheets.addDarkField(activity, fsBox, "飞书 App Secret（编辑留空保持原值）", "", "应用密钥", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        EditText fsBaseEt = UiSheets.addDarkField(activity, fsBox, "飞书 OpenAPI Base（飞书国内 / Lark 国际）", "https://open.feishu.cn", "https://open.feishu.cn", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        form.addView(fsBox);

        // Matrix fields
        LinearLayout mxBox = new LinearLayout(activity);
        mxBox.setOrientation(LinearLayout.VERTICAL);
        mxBox.setVisibility(View.GONE);
        EditText mxHsEt = UiSheets.addDarkField(activity, mxBox, "Matrix Homeserver URL", "https://matrix.org", "https://matrix.org", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        EditText mxTokenEt = UiSheets.addDarkField(activity, mxBox, "Matrix Access Token（编辑留空保持原值）", "", "syt_xxx...", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        EditText mxUidEt = UiSheets.addDarkField(activity, mxBox, "Bot User ID（可选，留空自动 /whoami）", "", "@minharness:matrix.org", InputType.TYPE_CLASS_TEXT);
        form.addView(mxBox);

        // Webhook fields
        LinearLayout wbBox = new LinearLayout(activity);
        wbBox.setOrientation(LinearLayout.VERTICAL);
        wbBox.setVisibility(View.GONE);
        TextView wbHint = new TextView(activity);
        wbHint.setText("入站地址：POST http://" + DaemonManager.getBindAddr(activity) + "/api/channels/webhook/<id>/inbound");
        wbHint.setTextColor(Theme.TEXT_SOFT);
        wbHint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
        wbHint.setTypeface(Typeface.MONOSPACE);
        UiSheets.addWithTopMargin(wbBox, wbHint, 8);
        EditText wbInBearerEt = UiSheets.addDarkField(activity, wbBox, "入站 Bearer Token（编辑留空保持原值）", "", "可选与 HMAC 组合使用", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        EditText wbHmacEt = UiSheets.addDarkField(activity, wbBox, "HMAC-SHA256 Secret（编辑留空保持原值）", "", "用于 X-MinHarness-Signature 验签/签名", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        EditText wbOutUrlEt = UiSheets.addDarkField(activity, wbBox, "出站回调 URL（可选）", "", "https://example.com/hook", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        EditText wbOutBearerEt = UiSheets.addDarkField(activity, wbBox, "出站 Bearer Token（编辑留空保持原值）", "", "可选出站鉴权", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        final boolean[] wbAllowPrivate = {false};
        UiSheets.ToggleRowHolder wbPrivRow = UiSheets.makeToggleRow(activity, "允许局域网/私网出站回调", "关闭时严禁访问 10.x / 172.16-31.x / 192.168.x", false);
        wbPrivRow.row.setOnClickListener(v -> {
            wbAllowPrivate[0] = !wbAllowPrivate[0];
            wbPrivRow.setChecked(wbAllowPrivate[0]);
        });
        UiSheets.addWithTopMargin(wbBox, wbPrivRow.row, 8);
        form.addView(wbBox);

        Runnable syncKindUi = () -> {
            String k = activeKind[0];
            for (int i = 0; i < kindKeys.length; i++) {
                boolean sel = kindKeys[i].equals(k);
                kindChips[i].setBackground(Theme.rounded(activity, sel ? Theme.GREEN_BG : Theme.CODE_BG, sel ? Theme.BRAND : Theme.HAIRLINE, 99));
                kindChips[i].setTextColor(sel ? Theme.BRAND : Theme.TEXT_SOFT);
            }
            tgBox.setVisibility("telegram".equals(k) ? View.VISIBLE : View.GONE);
            fsBox.setVisibility("feishu".equals(k) ? View.VISIBLE : View.GONE);
            mxBox.setVisibility("matrix".equals(k) ? View.VISIBLE : View.GONE);
            wbBox.setVisibility("webhook".equals(k) ? View.VISIBLE : View.GONE);
        };

        for (int i = 0; i < kindKeys.length; i++) {
            final int idx = i;
            TextView chip = Theme.pillChip(activity, kindLabels[i], Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            lp.rightMargin = Theme.dp(activity, 6);
            chip.setOnClickListener(v -> {
                activeKind[0] = kindKeys[idx];
                syncKindUi.run();
            });
            kindChips[i] = chip;
            kindRow.addView(chip, lp);
        }
        syncKindUi.run();

        EditText reportChatsEt = UiSheets.addDarkField(activity, form, "主动汇报会话 ID（可选，留空回退到允许会话 ID）", "", "仅定时任务/前哨汇报使用", InputType.TYPE_CLASS_TEXT);

        final boolean[] chEnabled = {true};
        UiSheets.ToggleRowHolder enabledRow = UiSheets.makeToggleRow(activity, "启用此远程通道", "保存后自动启动后台监听与事件回推", true);
        enabledRow.row.setOnClickListener(v -> {
            chEnabled[0] = !chEnabled[0];
            enabledRow.setChecked(chEnabled[0]);
        });
        UiSheets.addWithTopMargin(form, enabledRow.row, 10);

        final boolean[] chVdisp = {false};
        UiSheets.ToggleRowHolder vdispRow = UiSheets.makeToggleRow(activity, "默认使用后台虚拟屏执行", "远程下发任务在 VirtualDisplay 运行，不打扰主屏", false);
        vdispRow.row.setOnClickListener(v -> {
            chVdisp[0] = !chVdisp[0];
            vdispRow.setChecked(chVdisp[0]);
        });
        UiSheets.addWithTopMargin(form, vdispRow.row, 8);

        final boolean[] chSnap = {true};
        UiSheets.ToggleRowHolder snapRow = UiSheets.makeToggleRow(activity, "审批/完成时回传关键截图", "隐私黑名单应用画面会自动拦截不外发", true);
        snapRow.row.setOnClickListener(v -> {
            chSnap[0] = !chSnap[0];
            snapRow.setChecked(chSnap[0]);
        });
        UiSheets.addWithTopMargin(form, snapRow.row, 8);

        final boolean[] chPro = {true};
        UiSheets.ToggleRowHolder proRow = UiSheets.makeToggleRow(activity, "接收定时任务与前哨主动汇报", "Cron 例行任务与本地哨兵触发后推送摘要", true);
        proRow.row.setOnClickListener(v -> {
            chPro[0] = !chPro[0];
            proRow.setChecked(chPro[0]);
        });
        UiSheets.addWithTopMargin(form, proRow.row, 8);

        TextView saveBtn = UiSheets.makePrimaryAction(activity, "保存远程消息通道");
        UiSheets.addWithTopMargin(form, saveBtn, 12);

        UiSheets.addSectionLabel(activity, body, "已配置远程通道");
        LinearLayout listBox = new LinearLayout(activity);
        listBox.setOrientation(LinearLayout.VERTICAL);
        UiSheets.addWithTopMargin(body, listBox, 6);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 8);

        final Runnable[] refreshHolder = new Runnable[1];
        refreshHolder[0] = () -> io.execute(() -> {
            try {
                JSONArray arr = HarnessApi.listChannels();
                activity.runOnUiThread(() -> renderChannelList(
                    activity, io, toastCb, listBox, arr, form,
                    activeKind, syncKindUi, idEt, nameEt, chatsEt, usersEt, reportChatsEt,
                    tgTokenEt, tgBaseEt, fsAppIdEt, fsSecretEt, fsBaseEt,
                    mxHsEt, mxTokenEt, mxUidEt, wbInBearerEt, wbHmacEt, wbOutUrlEt, wbOutBearerEt,
                    wbAllowPrivate, wbPrivRow, chEnabled, enabledRow, chVdisp, vdispRow,
                    chSnap, snapRow, chPro, proRow, refreshHolder[0]
                ));
            } catch (Exception e) {
                activity.runOnUiThread(() -> {
                    listBox.removeAllViews();
                    TextView tv = new TextView(activity);
                    tv.setText("读取远程通道失败: " + e.getMessage());
                    tv.setTextColor(Theme.RED);
                    tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
                    listBox.addView(tv);
                });
            }
        });

        saveBtn.setOnClickListener(v -> {
            String id = textOf(idEt);
            if (id.isEmpty()) {
                if (toastCb != null) toastCb.onToast("请填写 Channel ID");
                return;
            }
            JSONObject bodyJson = new JSONObject();
            try {
                String k = activeKind[0];
                bodyJson.put("id", id);
                bodyJson.put("kind", k);
                bodyJson.put("name", textOf(nameEt));
                bodyJson.put("enabled", chEnabled[0]);
                bodyJson.put("allowed_chat_ids", splitCsv(textOf(chatsEt)));
                bodyJson.put("allowed_user_ids", splitCsv(textOf(usersEt)));
                bodyJson.put("report_chat_ids", splitCsv(textOf(reportChatsEt)));
                bodyJson.put("virtual_display", chVdisp[0]);
                bodyJson.put("send_screenshots", chSnap[0]);
                bodyJson.put("proactive_reports", chPro[0]);
                if ("telegram".equals(k)) {
                    String t = textOf(tgTokenEt);
                    if (!t.isEmpty()) bodyJson.put("telegram_bot_token", t);
                    bodyJson.put("telegram_api_base", textOf(tgBaseEt));
                } else if ("feishu".equals(k)) {
                    bodyJson.put("feishu_app_id", textOf(fsAppIdEt));
                    String sec = textOf(fsSecretEt);
                    if (!sec.isEmpty()) bodyJson.put("feishu_app_secret", sec);
                    bodyJson.put("feishu_api_base", textOf(fsBaseEt));
                } else if ("matrix".equals(k)) {
                    bodyJson.put("matrix_homeserver_url", textOf(mxHsEt));
                    String tok = textOf(mxTokenEt);
                    if (!tok.isEmpty()) bodyJson.put("matrix_access_token", tok);
                    bodyJson.put("matrix_user_id", textOf(mxUidEt));
                } else if ("webhook".equals(k)) {
                    String ib = textOf(wbInBearerEt);
                    if (!ib.isEmpty()) bodyJson.put("webhook_inbound_bearer_token", ib);
                    String hm = textOf(wbHmacEt);
                    if (!hm.isEmpty()) bodyJson.put("webhook_hmac_secret", hm);
                    bodyJson.put("webhook_outbound_url", textOf(wbOutUrlEt));
                    String ob = textOf(wbOutBearerEt);
                    if (!ob.isEmpty()) bodyJson.put("webhook_outbound_bearer_token", ob);
                    bodyJson.put("webhook_allow_private_outbound", wbAllowPrivate[0]);
                }
            } catch (Exception ignored) {
                return;
            }
            io.execute(() -> {
                try {
                    JSONObject res = HarnessApi.saveChannel(bodyJson);
                    boolean ok = res.optBoolean("ok", false);
                    activity.runOnUiThread(() -> {
                        if (ok) {
                            tgTokenEt.setText("");
                            fsSecretEt.setText("");
                            mxTokenEt.setText("");
                            wbInBearerEt.setText("");
                            wbHmacEt.setText("");
                            wbOutBearerEt.setText("");
                            form.setVisibility(View.GONE);
                            if (toastCb != null) toastCb.onToast("已保存远程通道 " + id);
                            refreshHolder[0].run();
                        } else if (toastCb != null) {
                            toastCb.onToast(res.optString("error", "保存失败"));
                        }
                    });
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("保存失败: " + e.getMessage());
                    });
                }
            });
        });

        refreshHolder[0].run();
        host.show();
    }

    @SuppressWarnings("TooManyParameters")
    private static void renderChannelList(
        Activity activity,
        ExecutorService io,
        ToastCallback toastCb,
        LinearLayout box,
        JSONArray arr,
        LinearLayout form,
        String[] activeKind,
        Runnable syncKindUi,
        EditText idEt,
        EditText nameEt,
        EditText chatsEt,
        EditText usersEt,
        EditText reportChatsEt,
        EditText tgTokenEt,
        EditText tgBaseEt,
        EditText fsAppIdEt,
        EditText fsSecretEt,
        EditText fsBaseEt,
        EditText mxHsEt,
        EditText mxTokenEt,
        EditText mxUidEt,
        EditText wbInBearerEt,
        EditText wbHmacEt,
        EditText wbOutUrlEt,
        EditText wbOutBearerEt,
        boolean[] wbAllowPrivate,
        UiSheets.ToggleRowHolder wbPrivRow,
        boolean[] chEnabled,
        UiSheets.ToggleRowHolder enabledRow,
        boolean[] chVdisp,
        UiSheets.ToggleRowHolder vdispRow,
        boolean[] chSnap,
        UiSheets.ToggleRowHolder snapRow,
        boolean[] chPro,
        UiSheets.ToggleRowHolder proRow,
        Runnable refresh
    ) {
        box.removeAllViews();
        if (arr == null || arr.length() == 0) {
            TextView empty = new TextView(activity);
            empty.setText("暂未配置远程消息通道，点击上方「+ 添加 / 编辑远程消息通道」即可接入。");
            empty.setTextColor(Theme.MUTED);
            empty.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            box.addView(empty);
            return;
        }
        int cp = Theme.dp(activity, 12);
        for (int i = 0; i < arr.length(); i++) {
            JSONObject c = arr.optJSONObject(i);
            if (c == null) continue;
            String id = c.optString("id");
            String kind = c.optString("kind", "telegram");
            String name = c.optString("name", id);
            boolean enabled = c.optBoolean("enabled", true);
            JSONObject rt = c.optJSONObject("runtime");
            String status = rt != null ? rt.optString("status", "stopped") : "stopped";
            String lastErr = rt != null ? rt.optString("last_error", "") : "";
            long inCnt = rt != null ? rt.optLong("inbound_count", 0) : 0;
            long outCnt = rt != null ? rt.optLong("outbound_count", 0) : 0;
            int bindCnt = rt != null ? rt.optInt("active_bindings", 0) : 0;

            LinearLayout card = new LinearLayout(activity);
            card.setOrientation(LinearLayout.VERTICAL);
            card.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
            card.setPadding(cp, cp, cp, cp);

            LinearLayout top = new LinearLayout(activity);
            top.setOrientation(LinearLayout.HORIZONTAL);
            top.setGravity(Gravity.CENTER_VERTICAL);
            TextView title = new TextView(activity);
            title.setText("[" + kind.toUpperCase() + "] " + name + " (" + id + ")");
            title.setTextColor(Theme.TEXT);
            title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            title.setTypeface(Typeface.DEFAULT_BOLD);
            title.setLayoutParams(new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
            top.addView(title);

            boolean isRun = "running".equals(status);
            boolean isErr = "error".equals(status);
            String stLabel = isRun ? "运行中" : ("starting".equals(status) ? "连接中" : (isErr ? "异常" : "已停止"));
            int bg = isRun ? Theme.GREEN_BG : (isErr ? Theme.RED_BG : Theme.CODE_BG);
            int fg = isRun ? Theme.BRAND : (isErr ? Theme.RED : Theme.TEXT_SOFT);
            top.addView(Theme.pillChip(activity, stLabel, bg, fg, fg));
            card.addView(top);

            StringBuilder meta = new StringBuilder();
            meta.append("入站 ").append(inCnt).append(" · 出站 ").append(outCnt).append(" · 绑定会话 ").append(bindCnt);
            if (c.optBoolean("virtual_display", false)) meta.append(" · 虚拟屏");
            if (c.optBoolean("proactive_reports", true)) meta.append(" · 主动汇报");
            if (!enabled) meta.append(" · 已禁用");
            String allowChats = joinArray(c.optJSONArray("allowed_chat_ids"));
            String allowUsers = joinArray(c.optJSONArray("allowed_user_ids"));
            meta.append("\n白名单会话：").append(allowChats.isEmpty() ? "(空·拒绝全部)" : allowChats);
            if (!allowUsers.isEmpty()) meta.append(" · 用户：").append(allowUsers);
            if (!lastErr.isEmpty()) meta.append("\n最近错误：").append(lastErr);

            TextView sub = new TextView(activity);
            sub.setText(meta.toString());
            sub.setTextColor(isErr ? Theme.RED : Theme.TEXT_SOFT);
            sub.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
            sub.setLineSpacing(0f, 1.25f);
            UiSheets.addWithTopMargin(card, sub, 4);

            LinearLayout btnRow = new LinearLayout(activity);
            btnRow.setOrientation(LinearLayout.HORIZONTAL);
            UiSheets.addWithTopMargin(card, btnRow, 8);

            TextView testBtn = Theme.pillChip(activity, "测试", Theme.SURFACE_2, Theme.HAIRLINE, Theme.TEXT);
            TextView toggleRunBtn = Theme.pillChip(activity, isRun ? "停止" : "启动", Theme.SURFACE_2, Theme.HAIRLINE, Theme.TEXT);
            TextView editBtn = Theme.pillChip(activity, "编辑", Theme.SURFACE_2, Theme.HAIRLINE, Theme.TEXT);
            TextView delBtn = Theme.pillChip(activity, "删除", Theme.RED_BG, Theme.RED, Theme.RED);

            LinearLayout.LayoutParams bLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            bLp.rightMargin = Theme.dp(activity, 6);
            btnRow.addView(testBtn, bLp);
            btnRow.addView(toggleRunBtn, bLp);
            btnRow.addView(editBtn, bLp);
            btnRow.addView(delBtn);

            testBtn.setOnClickListener(v -> {
                if (toastCb != null) toastCb.onToast("正在测试通道 " + id + "...");
                io.execute(() -> {
                    try {
                        JSONObject res = HarnessApi.testChannel(id);
                        JSONObject rep = res.optJSONObject("report");
                        String msg = rep != null ? rep.optString("summary", res.optString("error")) : res.optString("error", "测试完成");
                        activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "通道测试：" + id, msg));
                    } catch (Exception e) {
                        activity.runOnUiThread(() -> {
                            if (toastCb != null) toastCb.onToast("测试失败: " + e.getMessage());
                        });
                    }
                });
            });

            toggleRunBtn.setOnClickListener(v -> io.execute(() -> {
                try {
                    JSONObject res = isRun ? HarnessApi.stopChannel(id) : HarnessApi.startChannel(id);
                    boolean ok = res.optBoolean("ok", false);
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast(ok ? (isRun ? "已停止 " + id : "已启动 " + id) : res.optString("error", "操作失败"));
                        refresh.run();
                    });
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("操作失败: " + e.getMessage());
                    });
                }
            }));

            editBtn.setOnClickListener(v -> {
                activeKind[0] = kind;
                syncKindUi.run();
                idEt.setText(id);
                nameEt.setText(name);
                chatsEt.setText(allowChats);
                usersEt.setText(allowUsers);
                reportChatsEt.setText(joinArray(c.optJSONArray("report_chat_ids")));
                tgTokenEt.setText("");
                tgBaseEt.setText(c.optString("telegram_api_base", "https://api.telegram.org"));
                fsAppIdEt.setText(c.optString("feishu_app_id", ""));
                fsSecretEt.setText("");
                fsBaseEt.setText(c.optString("feishu_api_base", "https://open.feishu.cn"));
                mxHsEt.setText(c.optString("matrix_homeserver_url", "https://matrix.org"));
                mxTokenEt.setText("");
                mxUidEt.setText(c.optString("matrix_user_id", ""));
                wbInBearerEt.setText("");
                wbHmacEt.setText("");
                wbOutUrlEt.setText(c.optString("webhook_outbound_url", ""));
                wbOutBearerEt.setText("");
                wbAllowPrivate[0] = c.optBoolean("webhook_allow_private_outbound", false);
                wbPrivRow.setChecked(wbAllowPrivate[0]);
                chEnabled[0] = enabled;
                enabledRow.setChecked(enabled);
                chVdisp[0] = c.optBoolean("virtual_display", false);
                vdispRow.setChecked(chVdisp[0]);
                chSnap[0] = c.optBoolean("send_screenshots", true);
                snapRow.setChecked(chSnap[0]);
                chPro[0] = c.optBoolean("proactive_reports", true);
                proRow.setChecked(chPro[0]);
                form.setVisibility(View.VISIBLE);
            });

            delBtn.setOnClickListener(v -> io.execute(() -> {
                try {
                    HarnessApi.deleteChannel(id);
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("已删除通道 " + id);
                        refresh.run();
                    });
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("删除失败: " + e.getMessage());
                    });
                }
            }));

            UiSheets.addWithTopMargin(box, card, 8);
        }
    }

    private static String textOf(EditText et) {
        return et.getText() != null ? et.getText().toString().trim() : "";
    }

    private static JSONArray splitCsv(String raw) {
        JSONArray arr = new JSONArray();
        if (raw == null || raw.trim().isEmpty()) return arr;
        for (String part : raw.split(",")) {
            String t = part.trim();
            if (!t.isEmpty()) arr.put(t);
        }
        return arr;
    }

    private static String joinArray(JSONArray arr) {
        if (arr == null || arr.length() == 0) return "";
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < arr.length(); i++) {
            String s = arr.optString(i, "").trim();
            if (s.isEmpty()) continue;
            if (sb.length() > 0) sb.append(", ");
            sb.append(s);
        }
        return sb.toString();
    }
}
