package com.minharness.app;

import android.app.Activity;
import android.content.Context;
import android.graphics.Typeface;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.concurrent.ExecutorService;

/**
 * Standalone native bottom sheet for viewing, crystallizing, toggling, and deleting
 * deterministic Skill Macros (zero-token replay with seamless LLM fallback).
 */
public final class SkillMacroSheet {
    public interface ToastCallback {
        void onToast(String msg);
    }

    private SkillMacroSheet() {}

    public static void show(
        Activity activity,
        ExecutorService io,
        String skillId,
        String skillName,
        ToastCallback toastCb
    ) {
        if (activity == null || skillId == null || skillId.trim().isEmpty()) return;
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(activity);
        UiSheets.addHandle(activity, host.sheet);
        UiSheets.addSheetTitle(activity, host.sheet, "确定性步骤宏 · " + (skillName != null ? skillName : skillId));

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(activity);
        LinearLayout body = new LinearLayout(activity);
        body.setOrientation(LinearLayout.VERTICAL);
        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 8);

        TextView closeBtn = UiSheets.makeSecondaryAction(activity, "关闭");
        closeBtn.setOnClickListener(v -> host.dialog.dismiss());
        UiSheets.addWithTopMargin(host.sheet, closeBtn, 10);

        final Runnable[] reloadRef = new Runnable[1];
        reloadRef[0] = () -> {
            body.removeAllViews();
            TextView loading = label(activity, "正在加载步骤宏与最近轨迹...", Theme.MUTED, 12, false);
            loading.setPadding(0, Theme.dp(activity, 20), 0, Theme.dp(activity, 20));
            body.addView(loading);
            io.execute(() -> {
                try {
                    JSONObject resp = HarnessApi.getSkillMacro(skillId);
                    if (!resp.optBoolean("ok", false)) {
                        String err = resp.optString("error", "加载失败");
                        activity.runOnUiThread(() -> {
                            body.removeAllViews();
                            body.addView(label(activity, "加载失败: " + err, Theme.RED, 12, false));
                        });
                        return;
                    }
                    activity.runOnUiThread(() ->
                        renderContent(activity, io, body, skillId, resp, toastCb, reloadRef[0])
                    );
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        body.removeAllViews();
                        body.addView(label(activity, "加载失败: " + e.getMessage(), Theme.RED, 12, false));
                    });
                }
            });
        };

        reloadRef[0].run();
        host.show();
    }

    private static void renderContent(
        Activity activity,
        ExecutorService io,
        LinearLayout body,
        String skillId,
        JSONObject resp,
        ToastCallback toastCb,
        Runnable reload
    ) {
        body.removeAllViews();
        JSONObject skill = resp.optJSONObject("skill");
        if (skill == null) skill = new JSONObject();
        JSONObject mac = resp.optJSONObject("macro");
        JSONArray sessions = resp.optJSONArray("recent_sessions");
        int level = skill.optInt("level", 1);
        String stageLabel = skill.optString("stage_label", "萌芽 Lv.1");
        boolean canAutoCrystallize = level >= 3;

        // Status banner card
        LinearLayout statusCard = card(activity);
        LinearLayout head = new LinearLayout(activity);
        head.setOrientation(LinearLayout.HORIZONTAL);
        head.setGravity(Gravity.CENTER_VERTICAL);
        head.addView(label(activity, stageLabel, Theme.TEXT, 13, true),
            new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        if (mac != null) {
            boolean en = mac.optBoolean("enabled", true);
            head.addView(Theme.pillChip(
                activity,
                en ? "已启用" : "已停用",
                en ? Theme.GREEN_BG : Theme.CODE_BG,
                en ? Theme.GREEN : Theme.HAIRLINE,
                en ? Theme.GREEN : Theme.MUTED
            ));
        } else {
            head.addView(Theme.pillChip(activity, "未结晶", Theme.CODE_BG, Theme.HAIRLINE, Theme.MUTED));
        }
        statusCard.addView(head);

        if (mac != null) {
            boolean autoDone = mac.optBoolean("auto_complete", false);
            String modeText = autoDone ? "零 Token 直出" : "收集数据后交 LLM 汇总";
            String stats = "宏版本 m" + mac.optInt("version", 1)
                + " · " + modeText
                + " · 成功 " + mac.optInt("replay_success_count", 0)
                + " / 回退 " + mac.optInt("fallback_count", 0);
            UiSheets.addWithTopMargin(statusCard, label(activity, stats, Theme.BRAND, 11, false), 5);
        } else {
            String hint = canAutoCrystallize
                ? "已达 Lv.3+，可一键从轨迹结晶为确定性步骤宏（异常自动无缝回退 LLM）。"
                : "当前低于 Lv.3，仍可手动提前结晶测试（需勾选或确认提前结晶）。";
            UiSheets.addWithTopMargin(statusCard, label(activity, hint, Theme.MUTED, 11, false), 5);
        }
        UiSheets.addWithTopMargin(body, statusCard, 4);

        // Crystallize panel
        final String[] selectedSid = {""};
        final boolean[] allowEarly = {!canAutoCrystallize};
        UiSheets.addSectionLabel(activity, body, "从轨迹结晶宏（选择会话，留空用技能关联轨迹）");
        if (sessions != null && sessions.length() > 0) {
            HorizontalScrollView hsv = new HorizontalScrollView(activity);
            hsv.setHorizontalScrollBarEnabled(false);
            LinearLayout chipRow = new LinearLayout(activity);
            chipRow.setOrientation(LinearLayout.HORIZONTAL);
            int maxChips = Math.min(sessions.length(), 8);
            TextView[] chips = new TextView[maxChips + 1];

            TextView defChip = Theme.pillChip(activity, "默认关联轨迹", Theme.PRIMARY_BTN, Theme.HAIRLINE, Theme.PRIMARY_BTN_TEXT);
            chips[0] = defChip;
            LinearLayout.LayoutParams dLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            dLp.rightMargin = Theme.dp(activity, 6);
            chipRow.addView(defChip, dLp);
            defChip.setOnClickListener(v -> {
                selectedSid[0] = "";
                highlightChip(activity, chips, 0);
            });

            for (int i = 0; i < maxChips; i++) {
                JSONObject s = sessions.optJSONObject(i);
                if (s == null) continue;
                final int idx = i + 1;
                final String sid = s.optString("session_id", "");
                String title = s.optString("task", sid);
                if (title.length() > 14) title = title.substring(0, 14) + "…";
                TextView ch = Theme.pillChip(activity, title, Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
                chips[idx] = ch;
                ch.setOnClickListener(v -> {
                    selectedSid[0] = sid;
                    highlightChip(activity, chips, idx);
                });
                LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                cLp.rightMargin = Theme.dp(activity, 6);
                chipRow.addView(ch, cLp);
            }
            hsv.addView(chipRow);
            UiSheets.addWithTopMargin(body, hsv, 6);
        }

        if (!canAutoCrystallize) {
            UiSheets.ToggleRowHolder earlyRow = UiSheets.makeToggleRow(
                activity,
                "允许 Lv.1–2 提前结晶测试",
                "跳过 Lv.3 熟练度门槛，立即生成可验证宏",
                allowEarly[0]
            );
            earlyRow.row.setOnClickListener(v -> {
                allowEarly[0] = !allowEarly[0];
                earlyRow.setChecked(allowEarly[0]);
            });
            UiSheets.addWithTopMargin(body, earlyRow.row, 6);
        }

        TextView crystBtn = UiSheets.makePrimaryAction(activity, "从轨迹结晶宏");
        crystBtn.setOnClickListener(v -> io.execute(() -> {
            try {
                JSONObject r = HarnessApi.crystallizeSkillMacro(skillId, selectedSid[0], allowEarly[0]);
                boolean ok = r.optBoolean("ok", false);
                activity.runOnUiThread(() -> {
                    if (toastCb != null) {
                        toastCb.onToast(ok ? "已结晶确定性步骤宏" : ("结晶失败: " + r.optString("error")));
                    }
                    if (ok) reload.run();
                });
            } catch (Exception e) {
                activity.runOnUiThread(() -> {
                    if (toastCb != null) toastCb.onToast("结晶失败: " + e.getMessage());
                });
            }
        }));
        UiSheets.addWithTopMargin(body, crystBtn, 8);

        // Existing macro controls + steps
        if (mac != null) {
            final boolean currentlyEnabled = mac.optBoolean("enabled", true);
            LinearLayout opRow = new LinearLayout(activity);
            opRow.setOrientation(LinearLayout.HORIZONTAL);
            TextView toggleBtn = UiSheets.makeSecondaryAction(activity, currentlyEnabled ? "停用宏" : "启用宏");
            toggleBtn.setOnClickListener(v -> io.execute(() -> {
                try {
                    JSONObject r = HarnessApi.toggleSkillMacro(skillId, !currentlyEnabled);
                    activity.runOnUiThread(() -> {
                        if (r.optBoolean("ok", false)) {
                            if (toastCb != null) toastCb.onToast(!currentlyEnabled ? "已启用步骤宏" : "已停用步骤宏");
                            reload.run();
                        } else if (toastCb != null) {
                            toastCb.onToast("操作失败: " + r.optString("error"));
                        }
                    });
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("操作失败: " + e.getMessage());
                    });
                }
            }));
            TextView delBtn = UiSheets.makeSecondaryAction(activity, "删除宏");
            delBtn.setTextColor(Theme.RED);
            delBtn.setOnClickListener(v -> io.execute(() -> {
                try {
                    HarnessApi.deleteSkillMacro(skillId);
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("已删除步骤宏");
                        reload.run();
                    });
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("删除失败: " + e.getMessage());
                    });
                }
            }));
            opRow.addView(toggleBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
            LinearLayout.LayoutParams delLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
            delLp.leftMargin = Theme.dp(activity, 8);
            opRow.addView(delBtn, delLp);
            UiSheets.addWithTopMargin(body, opRow, 8);

            JSONArray steps = mac.optJSONArray("steps");
            if (steps != null && steps.length() > 0) {
                UiSheets.addSectionLabel(activity, body, "宏步骤明细（共 " + steps.length() + " 步）");
                for (int i = 0; i < steps.length(); i++) {
                    JSONObject step = steps.optJSONObject(i);
                    if (step == null) continue;
                    JSONObject action = step.optJSONObject("action");
                    String op = action != null ? action.optString("op", "?") : "?";
                    String lbl = step.optString("label", op);
                    String pkg = step.optString("expect_package", "");

                    LinearLayout row = card(activity);
                    TextView title = label(activity, (i + 1) + ". " + lbl, Theme.TEXT, 12, true);
                    title.setSingleLine(true);
                    title.setEllipsize(TextUtils.TruncateAt.END);
                    row.addView(title);

                    StringBuilder detail = new StringBuilder(op);
                    if (!pkg.isEmpty()) detail.append(" · app=").append(pkg);
                    if (action != null && action.has("selector")) {
                        JSONObject sel = action.optJSONObject("selector");
                        if (sel != null) {
                            String t = sel.optString("text", "");
                            String rid = sel.optString("resource_id", "");
                            if (!t.isEmpty()) detail.append(" · text=\"").append(t).append('"');
                            if (!rid.isEmpty()) detail.append(" · id=").append(rid);
                        }
                    }
                    TextView sub = label(activity, detail.toString(), Theme.MUTED, 11, false);
                    sub.setTypeface(Typeface.MONOSPACE);
                    UiSheets.addWithTopMargin(row, sub, 2);
                    UiSheets.addWithTopMargin(body, row, i == 0 ? 6 : 6);
                }
            }
        }
    }

    private static void highlightChip(Context ctx, TextView[] chips, int activeIdx) {
        for (int i = 0; i < chips.length; i++) {
            if (chips[i] == null) continue;
            boolean sel = (i == activeIdx);
            chips[i].setBackground(Theme.rounded(ctx, sel ? Theme.PRIMARY_BTN : Theme.CODE_BG, Theme.HAIRLINE, 999));
            chips[i].setTextColor(sel ? Theme.PRIMARY_BTN_TEXT : Theme.TEXT_SOFT);
        }
    }

    private static LinearLayout card(Context ctx) {
        LinearLayout ll = new LinearLayout(ctx);
        ll.setOrientation(LinearLayout.VERTICAL);
        int p = Theme.dp(ctx, 10);
        ll.setPadding(p, p, p, p);
        ll.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 12));
        return ll;
    }

    private static TextView label(Context ctx, String text, int color, int sp, boolean bold) {
        TextView tv = new TextView(ctx);
        tv.setText(text);
        tv.setTextColor(color);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
        tv.setTypeface(bold ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
        return tv;
    }
}
