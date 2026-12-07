package com.minharness.app;

import android.app.Activity;
import android.content.Context;
import android.graphics.Typeface;
import android.text.InputType;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;
import java.util.concurrent.ExecutorService;

/**
 * Dedicated native bottom-sheet manager for Cron scheduled routines, zero-token local Sentinels
 * (notification, battery, USB, Wi-Fi), and recent autonomous execution logs.
 */
public final class SchedulerSheet {
    public interface ToastCallback {
        void onToast(String msg);
    }

    private SchedulerSheet() {}

    public static void show(Activity activity, ExecutorService io, ToastCallback toastCb) {
        if (activity == null) return;
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(activity);
        UiSheets.addHandle(activity, host.sheet);
        UiSheets.addSheetTitle(activity, host.sheet, "定时任务与零 Token 本地前哨");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(activity);
        LinearLayout body = new LinearLayout(activity);
        body.setOrientation(LinearLayout.VERTICAL);

        // 1. Notification Sentinel permission banner
        boolean notifEnabled = MinHarnessNotificationListener.isEnabled(activity);
        LinearLayout permCard = new LinearLayout(activity);
        permCard.setOrientation(LinearLayout.HORIZONTAL);
        permCard.setGravity(Gravity.CENTER_VERTICAL);
        permCard.setBackground(Theme.rounded(
            activity,
            notifEnabled ? Theme.GREEN_BG : Theme.AMBER_BG,
            notifEnabled ? Theme.GREEN : Theme.AMBER,
            14
        ));
        int cp = Theme.dp(activity, 12);
        permCard.setPadding(cp, cp, cp, cp);

        TextView permTv = new TextView(activity);
        permTv.setText(notifEnabled
            ? "通知前哨已就绪（自动忽略自身及银行/密码器隐私包）"
            : "通知前哨未授权：开启后可在息屏/日常零 Token 本地过滤快递/验证码/群通知");
        permTv.setTextColor(notifEnabled ? Theme.GREEN : Theme.AMBER);
        permTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        permCard.addView(permTv, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        if (!notifEnabled) {
            TextView grantBtn = Theme.pillChip(activity, "去开启", Theme.AMBER, 0, Theme.PRIMARY_BTN_TEXT);
            grantBtn.setOnClickListener(v -> MinHarnessNotificationListener.openSettings(activity));
            LinearLayout.LayoutParams glp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            glp.leftMargin = Theme.dp(activity, 8);
            permCard.addView(grantBtn, glp);
        }
        UiSheets.addWithTopMargin(body, permCard, 6);

        // 2. Toggleable Create New Job Form
        TextView toggleFormBtn = UiSheets.makeSecondaryAction(activity, "+ 新建定时 / 前哨自治任务");
        UiSheets.addWithTopMargin(body, toggleFormBtn, 10);

        LinearLayout formCard = new LinearLayout(activity);
        formCard.setOrientation(LinearLayout.VERTICAL);
        formCard.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
        formCard.setPadding(cp, cp, cp, cp);
        formCard.setVisibility(View.GONE);
        UiSheets.addWithTopMargin(body, formCard, 8);

        toggleFormBtn.setOnClickListener(v -> {
            boolean show = formCard.getVisibility() != View.VISIBLE;
            formCard.setVisibility(show ? View.VISIBLE : View.GONE);
        });

        final String[] selectedTrigger = {"cron"};
        final String[] selectedDisplay = {"virtual"};

        EditText nameEt = UiSheets.addDarkField(
            activity, formCard, "任务名称", "", "例如：早间日程简报 / 快递取件码提醒", InputType.TYPE_CLASS_TEXT
        );

        UiSheets.addSectionLabel(activity, formCard, "触发器类型");
        HorizontalScrollView trigScroll = new HorizontalScrollView(activity);
        trigScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout trigRow = new LinearLayout(activity);
        trigRow.setOrientation(LinearLayout.HORIZONTAL);
        trigScroll.addView(trigRow);
        UiSheets.addWithTopMargin(formCard, trigScroll, 6);

        EditText triggerParamEt = UiSheets.addDarkField(
            activity, formCard,
            "Cron 表达式或事件规则（5 字段 Cron 或 JSON / 关键词）",
            "0 8 * * *",
            "Cron: 0 8 * * * | 通知规则 JSON 或关键词",
            InputType.TYPE_CLASS_TEXT
        );

        EditText promptEt = UiSheets.addDarkMultilineField(
            activity, formCard,
            "触发后执行的任务指令（受安全审计与 Token 预算保护）",
            "",
            "例如：查看今天日历日程并推送简要待办",
            3
        );

        UiSheets.addSectionLabel(activity, formCard, "执行载体（默认隔离虚拟副屏）");
        LinearLayout dispRow = new LinearLayout(activity);
        dispRow.setOrientation(LinearLayout.HORIZONTAL);
        UiSheets.addWithTopMargin(formCard, dispRow, 6);

        EditText quietEt = UiSheets.addDarkField(
            activity, formCard, "夜间静默时段（可选 HH:MM-HH:MM）", "23:00-07:30", "23:00-07:30", InputType.TYPE_CLASS_TEXT
        );
        EditText capEt = UiSheets.addDarkField(
            activity, formCard, "每日最大执行次数", "8", "1..200", InputType.TYPE_CLASS_NUMBER
        );

        String[][] triggers = {
            {"cron", "定时 Cron"},
            {"notification", "通知前哨"},
            {"battery", "电量/温控"},
            {"usb", "USB 插拔"},
            {"wifi", "Wi-Fi 变化"}
        };
        TextView[] trigChips = new TextView[triggers.length];
        Runnable syncFormChips = () -> {
            for (int i = 0; i < triggers.length; i++) {
                boolean active = triggers[i][0].equals(selectedTrigger[0]);
                trigChips[i].setBackground(Theme.rounded(
                    activity,
                    active ? Theme.GREEN_BG : Theme.CODE_BG,
                    active ? Theme.BRAND : Theme.HAIRLINE,
                    99
                ));
                trigChips[i].setTextColor(active ? Theme.BRAND : Theme.TEXT_SOFT);
            }
        };
        for (int i = 0; i < triggers.length; i++) {
            final int idx = i;
            TextView c = Theme.pillChip(activity, triggers[i][1], Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
            LinearLayout.LayoutParams clp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            clp.rightMargin = Theme.dp(activity, 6);
            c.setOnClickListener(v -> {
                selectedTrigger[0] = triggers[idx][0];
                syncFormChips.run();
                if ("cron".equals(selectedTrigger[0])) {
                    triggerParamEt.setText("0 8 * * *");
                } else if ("notification".equals(selectedTrigger[0])) {
                    triggerParamEt.setText("{\"keywords\":[\"取件码\"]}");
                } else if ("battery".equals(selectedTrigger[0])) {
                    triggerParamEt.setText("{\"battery_below\":15,\"charging\":false}");
                } else if ("usb".equals(selectedTrigger[0])) {
                    triggerParamEt.setText("{\"usb_action\":\"add\"}");
                } else {
                    triggerParamEt.setText("{\"wifi_state\":\"connected\",\"wifi_ssid\":\"Home5G\"}");
                }
            });
            trigChips[i] = c;
            trigRow.addView(c, clp);
        }
        syncFormChips.run();

        String[][] displays = {
            {"virtual", "虚拟副屏"},
            {"none", "纯对话(零触屏)"},
            {"main", "主屏"}
        };
        TextView[] dispChips = new TextView[displays.length];
        Runnable syncDispChips = () -> {
            for (int i = 0; i < displays.length; i++) {
                boolean active = displays[i][0].equals(selectedDisplay[0]);
                dispChips[i].setBackground(Theme.rounded(
                    activity,
                    active ? Theme.GREEN_BG : Theme.CODE_BG,
                    active ? Theme.BRAND : Theme.HAIRLINE,
                    99
                ));
                dispChips[i].setTextColor(active ? Theme.BRAND : Theme.TEXT_SOFT);
            }
        };
        for (int i = 0; i < displays.length; i++) {
            final int idx = i;
            TextView c = Theme.pillChip(activity, displays[i][1], Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
            LinearLayout.LayoutParams clp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            clp.rightMargin = Theme.dp(activity, 6);
            c.setOnClickListener(v -> {
                selectedDisplay[0] = displays[idx][0];
                syncDispChips.run();
            });
            dispChips[i] = c;
            dispRow.addView(c, clp);
        }
        syncDispChips.run();

        TextView saveJobBtn = UiSheets.makePrimaryAction(activity, "保存并启用任务");
        UiSheets.addWithTopMargin(formCard, saveJobBtn, 12);

        // 3. Jobs & Runs Containers
        LinearLayout headerRow = new LinearLayout(activity);
        headerRow.setOrientation(LinearLayout.HORIZONTAL);
        headerRow.setGravity(Gravity.CENTER_VERTICAL);
        TextView listTitle = new TextView(activity);
        listTitle.setText("已配置的定时与前哨任务");
        listTitle.setTextColor(Theme.MUTED);
        listTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        headerRow.addView(listTitle, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        TextView tickChip = Theme.pillChip(activity, "立即检查 Tick", Theme.SURFACE_2, Theme.HAIRLINE, Theme.TEXT_SOFT);
        headerRow.addView(tickChip);
        UiSheets.addWithTopMargin(body, headerRow, 14);

        LinearLayout jobsContainer = new LinearLayout(activity);
        jobsContainer.setOrientation(LinearLayout.VERTICAL);
        UiSheets.addWithTopMargin(body, jobsContainer, 6);

        UiSheets.addSectionLabel(activity, body, "最近自动执行历史");
        LinearLayout runsContainer = new LinearLayout(activity);
        runsContainer.setOrientation(LinearLayout.VERTICAL);
        UiSheets.addWithTopMargin(body, runsContainer, 6);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 8);

        Runnable refreshData = new Runnable() {
            @Override
            public void run() {
                final Runnable self = this;
                io.execute(() -> {
                    try {
                        JSONObject jobsResp = HarnessApi.listSchedulerJobs();
                        JSONObject runsResp = HarnessApi.listSchedulerRuns(null, 15);
                        long nextWakeMs = jobsResp.optLong("next_wake_at_ms", 0L);
                        SentinelMonitor.scheduleNextAlarmFallback(activity, nextWakeMs);
                        JSONArray jobs = jobsResp.optJSONArray("jobs");
                        JSONArray runs = runsResp.optJSONArray("runs");

                        activity.runOnUiThread(() -> {
                            renderJobs(activity, jobsContainer, jobs, io, self, toastCb);
                            renderRuns(activity, runsContainer, runs);
                        });
                    } catch (Exception e) {
                        activity.runOnUiThread(() -> {
                            jobsContainer.removeAllViews();
                            TextView errTv = new TextView(activity);
                            errTv.setText("加载失败: " + e.getMessage());
                            errTv.setTextColor(Theme.RED);
                            errTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
                            jobsContainer.addView(errTv);
                        });
                    }
                });
            }
        };

        tickChip.setOnClickListener(v -> io.execute(() -> {
            try {
                JSONObject r = HarnessApi.triggerSchedulerTick();
                int n = r.optInt("triggered_count", 0);
                activity.runOnUiThread(() -> {
                    if (toastCb != null) toastCb.onToast("检查完成，触发了 " + n + " 个到期任务");
                });
                refreshData.run();
            } catch (Exception e) {
                activity.runOnUiThread(() -> {
                    if (toastCb != null) toastCb.onToast("Tick 失败: " + e.getMessage());
                });
            }
        }));

        saveJobBtn.setOnClickListener(v -> {
            String name = nameEt.getText().toString().trim();
            String param = triggerParamEt.getText().toString().trim();
            String prompt = promptEt.getText().toString().trim();
            String quiet = quietEt.getText().toString().trim();
            int cap = 10;
            try {
                cap = Math.max(1, Integer.parseInt(capEt.getText().toString().trim()));
            } catch (Exception ignored) {
            }
            if (name.isEmpty() || prompt.isEmpty()) {
                if (toastCb != null) toastCb.onToast("请填写任务名称与执行指令");
                return;
            }
            final int finalCap = cap;
            io.execute(() -> {
                try {
                    JSONObject payload = new JSONObject();
                    payload.put("name", name);
                    payload.put("enabled", true);
                    payload.put("trigger_type", selectedTrigger[0]);
                    payload.put("display_target", selectedDisplay[0]);
                    payload.put("profile", "assistant");
                    payload.put("max_runs_per_day", finalCap);
                    if (!quiet.isEmpty()) payload.put("quiet_hours", quiet);
                    if ("cron".equals(selectedTrigger[0])) {
                        payload.put("cron_expr", param);
                    } else {
                        payload.put("event_rule_json", param.startsWith("{") ? param : ("{\"keywords\":[\"" + param.replace("\"", "") + "\"]}"));
                    }
                    payload.put("prompt", prompt);
                    JSONObject resp = HarnessApi.upsertSchedulerJob(payload);
                    boolean ok = resp.optBoolean("ok", false);
                    String err = resp.optString("error", "保存失败");
                    activity.runOnUiThread(() -> {
                        if (ok) {
                            if (toastCb != null) toastCb.onToast("已保存并启用「" + name + "」");
                            formCard.setVisibility(View.GONE);
                            nameEt.setText("");
                            promptEt.setText("");
                        } else {
                            if (toastCb != null) toastCb.onToast(err);
                        }
                    });
                    if (ok) refreshData.run();
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("保存失败: " + e.getMessage());
                    });
                }
            });
        });

        refreshData.run();
        host.show();
    }

    private static void renderJobs(
        Activity activity,
        LinearLayout container,
        JSONArray jobs,
        ExecutorService io,
        Runnable refreshData,
        ToastCallback toastCb
    ) {
        container.removeAllViews();
        if (jobs == null || jobs.length() == 0) {
            TextView empty = new TextView(activity);
            empty.setText("暂无定时或前哨任务，可点击上方「+ 新建」或在对话中让 AI 为你创建。");
            empty.setTextColor(Theme.MUTED);
            empty.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
            container.addView(empty);
            return;
        }
        int pad = Theme.dp(activity, 12);
        for (int i = 0; i < jobs.length(); i++) {
            JSONObject j = jobs.optJSONObject(i);
            if (j == null) continue;
            String id = j.optString("id");
            String name = j.optString("name", id);
            boolean enabled = j.optBoolean("enabled", true);
            String trig = j.optString("trigger_type", "cron");
            String cronExpr = j.optString("cron_expr", "");
            String disp = j.optString("display_target", "virtual");
            String lastStatus = j.optString("last_status", "idle");
            int runsToday = j.optInt("runs_today", 0);
            int maxDaily = j.optInt("max_runs_per_day", 10);

            LinearLayout card = new LinearLayout(activity);
            card.setOrientation(LinearLayout.VERTICAL);
            card.setBackground(Theme.rounded(activity, Theme.CODE_BG, enabled ? Theme.HAIRLINE : Theme.DIM, 14));
            card.setPadding(pad, pad, pad, pad);

            LinearLayout top = new LinearLayout(activity);
            top.setOrientation(LinearLayout.HORIZONTAL);
            top.setGravity(Gravity.CENTER_VERTICAL);

            TextView title = new TextView(activity);
            title.setText(name);
            title.setTextColor(Theme.TEXT);
            title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
            title.setTypeface(Typeface.DEFAULT_BOLD);
            title.setSingleLine(true);
            title.setEllipsize(TextUtils.TruncateAt.END);
            top.addView(title, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

            TextView togBtn = Theme.pillChip(
                activity,
                enabled ? "已启用" : "已暂停",
                enabled ? Theme.GREEN_BG : Theme.SURFACE_2,
                enabled ? Theme.GREEN : Theme.HAIRLINE,
                enabled ? Theme.GREEN : Theme.MUTED
            );
            togBtn.setOnClickListener(v -> io.execute(() -> {
                try {
                    HarnessApi.toggleSchedulerJob(id, !enabled);
                    refreshData.run();
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("切换失败: " + e.getMessage());
                    });
                }
            }));
            top.addView(togBtn);

            TextView delBtn = Theme.pillChip(activity, "删除", Theme.RED_BG, Theme.RED, Theme.RED);
            delBtn.setOnClickListener(v -> io.execute(() -> {
                try {
                    HarnessApi.deleteSchedulerJob(id);
                    refreshData.run();
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("删除失败: " + e.getMessage());
                    });
                }
            }));
            LinearLayout.LayoutParams dlp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            dlp.leftMargin = Theme.dp(activity, 6);
            top.addView(delBtn, dlp);
            card.addView(top);

            TextView meta = new TextView(activity);
            String trigLabel = "cron".equals(trig) ? ("Cron: " + cronExpr) : ("前哨: " + trig);
            meta.setText(trigLabel + " · 屏幕=" + disp + " · 今日 " + runsToday + "/" + maxDaily + " · 状态=" + lastStatus);
            meta.setTextColor(Theme.MUTED);
            meta.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
            UiSheets.addWithTopMargin(card, meta, 5);

            String prompt = j.optString("prompt", "");
            if (!prompt.isEmpty()) {
                TextView pTv = new TextView(activity);
                pTv.setText(prompt);
                pTv.setTextColor(Theme.TEXT_SOFT);
                pTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
                pTv.setMaxLines(2);
                pTv.setEllipsize(TextUtils.TruncateAt.END);
                UiSheets.addWithTopMargin(card, pTv, 4);
            }
            UiSheets.addWithTopMargin(container, card, 8);
        }
    }

    private static void renderRuns(Context ctx, LinearLayout container, JSONArray runs) {
        container.removeAllViews();
        if (runs == null || runs.length() == 0) {
            TextView empty = new TextView(ctx);
            empty.setText("尚无自动执行记录。");
            empty.setTextColor(Theme.MUTED);
            empty.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            container.addView(empty);
            return;
        }
        SimpleDateFormat fmt = new SimpleDateFormat("MM-dd HH:mm", Locale.getDefault());
        int pad = Theme.dp(ctx, 10);
        for (int i = 0; i < runs.length(); i++) {
            JSONObject r = runs.optJSONObject(i);
            if (r == null) continue;
            LinearLayout card = new LinearLayout(ctx);
            card.setOrientation(LinearLayout.VERTICAL);
            card.setBackground(Theme.rounded(ctx, Theme.SURFACE, Theme.HAIRLINE, 12));
            card.setPadding(pad, pad, pad, pad);

            String status = r.optString("status", "unknown");
            String src = r.optString("trigger_source", "");
            long tokens = r.optLong("tokens_used", 0L);
            String startedStr = formatIsoShort(r.optString("started_at", ""), fmt);
            TextView head = new TextView(ctx);
            head.setText(r.optString("job_id") + " [" + status + "] · " + src + " · " + tokens + " tok · " + startedStr);
            head.setTextColor("completed".equals(status) ? Theme.GREEN : ("failed".equals(status) ? Theme.RED : Theme.TEXT));
            head.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            head.setTypeface(Typeface.DEFAULT_BOLD);
            card.addView(head);

            String sum = r.optString("summary", r.optString("error", ""));
            if (!sum.isEmpty() && !"null".equals(sum)) {
                TextView body = new TextView(ctx);
                body.setText(sum);
                body.setTextColor(Theme.MUTED);
                body.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
                body.setMaxLines(2);
                body.setEllipsize(TextUtils.TruncateAt.END);
                UiSheets.addWithTopMargin(card, body, 3);
            }
            UiSheets.addWithTopMargin(container, card, 6);
        }
    }

    private static String formatIsoShort(String iso, SimpleDateFormat fmt) {
        if (iso == null || iso.isEmpty()) return "";
        try {
            java.time.Instant inst = java.time.Instant.parse(iso);
            return fmt.format(Date.from(inst));
        } catch (Exception ignored) {
            return iso.length() > 16 ? iso.substring(5, 16) : iso;
        }
    }
}
