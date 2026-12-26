package com.minharness.app;

import android.app.Activity;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.text.InputType;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.Locale;
import java.util.TimeZone;
import java.util.concurrent.ExecutorService;

/**
 * Native Android Personal Cost, Token & Efficiency Dashboard.
 * Pure Android SDK + custom Canvas chart (zero Gradle / zero AndroidX / Java 11).
 */
public final class AnalyticsSheet {
    public interface ToastCallback {
        void onToast(String msg);
    }

    public interface SessionSelectCallback {
        void onOpenSession(String sessionId);
    }

    private static final class SheetState {
        String range = "30d";
        String chartMode = "cost";
        JSONObject report;
        JSONObject pricing;
        Runnable reload;
    }

    private AnalyticsSheet() {}

    public static void show(
        Activity activity,
        ExecutorService io,
        ToastCallback toastCb,
        SessionSelectCallback sessionCb
    ) {
        if (activity == null) return;
        SheetState st = new SheetState();
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(activity);
        UiSheets.addHandle(activity, host.sheet);
        UiSheets.addSheetTitle(activity, host.sheet, "个人成本、Token 与效率仪表盘");

        // Top controls: range tabs + pricing button
        LinearLayout topBar = new LinearLayout(activity);
        topBar.setOrientation(LinearLayout.HORIZONTAL);
        topBar.setGravity(Gravity.CENTER_VERTICAL);

        LinearLayout rangeSeg = new LinearLayout(activity);
        rangeSeg.setOrientation(LinearLayout.HORIZONTAL);
        rangeSeg.setBackground(Theme.rounded(activity, Theme.CODE_BG, Theme.HAIRLINE, 12));
        int sp = Theme.dp(activity, 3);
        rangeSeg.setPadding(sp, sp, sp, sp);

        String[][] rangeOpts = {
            {"today", "今日"},
            {"7d", "7天"},
            {"30d", "30天"},
            {"all", "全部"}
        };
        TextView[] rangeTabs = new TextView[rangeOpts.length];
        for (int i = 0; i < rangeOpts.length; i++) {
            final String rKey = rangeOpts[i][0];
            TextView tab = new TextView(activity);
            tab.setText(rangeOpts[i][1]);
            tab.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            tab.setGravity(Gravity.CENTER);
            tab.setSingleLine(true);
            tab.setPadding(Theme.dp(activity, 8), Theme.dp(activity, 6), Theme.dp(activity, 8), Theme.dp(activity, 6));
            tab.setOnClickListener(v -> {
                if (!rKey.equals(st.range)) {
                    st.range = rKey;
                    styleTabs(activity, rangeTabs, rangeOpts, st.range);
                    if (st.reload != null) st.reload.run();
                }
            });
            rangeTabs[i] = tab;
            rangeSeg.addView(tab, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        }
        styleTabs(activity, rangeTabs, rangeOpts, st.range);

        TextView pricingBtn = Theme.pillChip(activity, "费率/预算", Theme.SURFACE_2, Theme.HAIRLINE, Theme.TEXT_SOFT);
        pricingBtn.setPadding(Theme.dp(activity, 12), Theme.dp(activity, 8), Theme.dp(activity, 12), Theme.dp(activity, 8));
        pricingBtn.setOnClickListener(v -> showPricingEditor(activity, io, st, null, toastCb));

        topBar.addView(rangeSeg, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        LinearLayout.LayoutParams pbLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        pbLp.leftMargin = Theme.dp(activity, 8);
        topBar.addView(pricingBtn, pbLp);
        UiSheets.addWithTopMargin(host.sheet, topBar, 6);

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(activity);
        LinearLayout body = new LinearLayout(activity);
        body.setOrientation(LinearLayout.VERTICAL);
        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 8);

        TextView loading = new TextView(activity);
        loading.setText("正在聚合轨迹数据与成本...");
        loading.setTextColor(Theme.MUTED);
        loading.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        loading.setGravity(Gravity.CENTER);
        loading.setPadding(0, Theme.dp(activity, 28), 0, Theme.dp(activity, 28));
        body.addView(loading);

        st.reload = () -> {
            final String reqRange = st.range;
            final int tzMins = TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 60000;
            io.execute(() -> {
                try {
                    JSONObject r = HarnessApi.getAnalyticsSummary(reqRange, tzMins);
                    if (!r.optBoolean("ok", false)) {
                        String err = r.optString("error", "加载失败");
                        activity.runOnUiThread(() -> showErrorState(activity, body, err));
                        return;
                    }
                    JSONObject rep = r.optJSONObject("report");
                    JSONObject pr = r.optJSONObject("pricing");
                    activity.runOnUiThread(() -> {
                        if (!reqRange.equals(st.range)) return;
                        st.report = rep;
                        st.pricing = pr;
                        renderBody(activity, io, body, host, st, toastCb, sessionCb);
                    });
                } catch (Exception e) {
                    activity.runOnUiThread(() -> showErrorState(activity, body, String.valueOf(e.getMessage())));
                }
            });
        };

        st.reload.run();
        host.show();
    }

    private static void showErrorState(Activity activity, LinearLayout body, String err) {
        body.removeAllViews();
        TextView tv = new TextView(activity);
        tv.setText("加载仪表盘失败: " + err);
        tv.setTextColor(Theme.RED);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        tv.setPadding(Theme.dp(activity, 12), Theme.dp(activity, 20), Theme.dp(activity, 12), Theme.dp(activity, 20));
        body.addView(tv);
    }

    private static void styleTabs(Activity activity, TextView[] tabs, String[][] opts, String active) {
        for (int i = 0; i < tabs.length; i++) {
            boolean sel = opts[i][0].equals(active);
            if (sel) {
                tabs[i].setTextColor(Theme.PRIMARY_BTN_TEXT);
                tabs[i].setTypeface(Typeface.DEFAULT_BOLD);
                tabs[i].setBackground(Theme.rounded(activity, Theme.PRIMARY_BTN, 0, 9));
            } else {
                tabs[i].setTextColor(Theme.MUTED);
                tabs[i].setTypeface(Typeface.DEFAULT);
                tabs[i].setBackground(null);
            }
        }
    }

    private static void renderBody(
        Activity activity,
        ExecutorService io,
        LinearLayout body,
        UiSheets.BottomSheetHost host,
        SheetState st,
        ToastCallback toastCb,
        SessionSelectCallback sessionCb
    ) {
        body.removeAllViews();
        JSONObject rep = st.report;
        if (rep == null) return;
        JSONObject ov = rep.optJSONObject("overview");
        if (ov == null) ov = new JSONObject();
        JSONObject pricing = st.pricing != null ? st.pricing : new JSONObject();
        final boolean isCny = "CNY".equalsIgnoreCase(pricing.optString("currency", "USD"));
        final double fx = isCny ? pricing.optDouble("usd_to_cny", 7.25) : 1.0;
        final String sym = isCny ? "¥" : "$";

        // 1. Monthly Budget Card (visible when monthly_budget_usd > 0)
        double budgetUsd = pricing.optDouble("monthly_budget_usd", 0.0);
        if (budgetUsd > 0.0 && !Double.isNaN(budgetUsd)) {
            double mtdUsd = ov.optDouble("month_to_date_cost_usd", 0.0);
            double pct = (mtdUsd / budgetUsd) * 100.0;
            int barColor = pct >= 100.0 ? Theme.RED : (pct >= 80.0 ? Theme.AMBER : Theme.GREEN);

            LinearLayout bCard = card(activity);
            LinearLayout top = new LinearLayout(activity);
            top.setOrientation(LinearLayout.HORIZONTAL);
            TextView lbl = label(activity, "本月累计 / 月预算", Theme.TEXT_SOFT, 12, false);
            TextView val = label(
                activity,
                fmtMoney(mtdUsd, sym, fx) + " / " + fmtMoney(budgetUsd, sym, fx)
                    + String.format(Locale.US, " (%.1f%%)", pct),
                barColor, 12, true
            );
            top.addView(lbl, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
            top.addView(val);
            bCard.addView(top);
            UiSheets.addWithTopMargin(bCard, makeProgressBar(activity, pct, barColor), 8);
            UiSheets.addWithTopMargin(body, bCard, 6);
        }

        // 2. 2x2 KPI Grid
        int totalSessions = ov.optInt("total_sessions", 0);
        int zeroObs = ov.optInt("zero_observe_sessions", 0);
        String zeroObsText = totalSessions > 0 ? String.format(Locale.US, "%d 免抓屏", zeroObs) : "0 免抓屏";
        double costUsd = ov.optDouble("estimated_cost_usd", 0.0);
        double savedUsd = ov.optDouble("cache_saved_usd", 0.0);
        long totalTok = ov.optLong("total_tokens", 0L);
        double cachePct = ov.optDouble("cache_hit_percent", 0.0);
        long avgLat = ov.optLong("avg_model_latency_ms", 0L);
        long p95Lat = ov.optLong("p95_model_latency_ms", 0L);
        double actPct = ov.optDouble("action_success_percent", 0.0);
        double compPct = ov.optDouble("completion_percent", 0.0);
        long totalSteps = ov.optLong("total_steps", 0L);
        int modelCalls = ov.optInt("total_model_calls", 0);

        LinearLayout row1 = new LinearLayout(activity);
        row1.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout k1 = makeKpiCard(
            activity, "预估成本", fmtMoney(costUsd, sym, fx),
            "缓存已省 " + fmtMoney(savedUsd, sym, fx), Theme.GREEN_BG, Theme.GREEN
        );
        LinearLayout k2 = makeKpiCard(
            activity, "总 Token", fmtTok(totalTok),
            String.format(Locale.US, "缓存命中 %.1f%% · %d次", cachePct, modelCalls),
            Theme.CODE_BG, Theme.BRAND
        );
        LinearLayout.LayoutParams kLeft = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        kLeft.rightMargin = Theme.dp(activity, 4);
        LinearLayout.LayoutParams kRight = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        kRight.leftMargin = Theme.dp(activity, 4);
        row1.addView(k1, kLeft);
        row1.addView(k2, kRight);
        UiSheets.addWithTopMargin(body, row1, 8);

        LinearLayout row2 = new LinearLayout(activity);
        row2.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout k3 = makeKpiCard(
            activity, "延迟与动作", avgLat + "ms",
            String.format(Locale.US, "P95 %dms · 动作 %.0f%%", p95Lat, actPct),
            Theme.CODE_BG, Theme.ACCENT
        );
        LinearLayout k4 = makeKpiCard(
            activity, "任务表现", String.format(Locale.US, "%.1f%%", compPct),
            totalSteps + " 步 · " + zeroObsText,
            Theme.CODE_BG, Theme.TEXT_SOFT
        );
        LinearLayout.LayoutParams k2Left = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        k2Left.rightMargin = Theme.dp(activity, 4);
        LinearLayout.LayoutParams k2Right = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        k2Right.leftMargin = Theme.dp(activity, 4);
        row2.addView(k3, k2Left);
        row2.addView(k4, k2Right);
        UiSheets.addWithTopMargin(body, row2, 8);

        // 3. Daily Trend Card with custom Canvas chart
        LinearLayout chartCard = card(activity);
        LinearLayout chartHead = new LinearLayout(activity);
        chartHead.setOrientation(LinearLayout.HORIZONTAL);
        chartHead.setGravity(Gravity.CENTER_VERTICAL);
        TextView cTitle = label(activity, "按日趋势（点击柱子查看详情）", Theme.TEXT_SOFT, 12, true);
        LinearLayout modeRow = new LinearLayout(activity);
        modeRow.setOrientation(LinearLayout.HORIZONTAL);
        TextView caption = label(activity, "", Theme.MUTED, 11, false);
        caption.setSingleLine(false);

        JSONArray daily = rep.optJSONArray("daily");
        if (daily == null) daily = new JSONArray();
        DailyTrendChartView chartView = new DailyTrendChartView(activity, daily, st.chartMode, sym, fx, caption);

        TextView mCost = Theme.pillChip(activity, "成本",
            "cost".equals(st.chartMode) ? Theme.PRIMARY_BTN : Theme.CODE_BG,
            Theme.HAIRLINE,
            "cost".equals(st.chartMode) ? Theme.PRIMARY_BTN_TEXT : Theme.MUTED);
        TextView mTok = Theme.pillChip(activity, "Token",
            "tokens".equals(st.chartMode) ? Theme.PRIMARY_BTN : Theme.CODE_BG,
            Theme.HAIRLINE,
            "tokens".equals(st.chartMode) ? Theme.PRIMARY_BTN_TEXT : Theme.MUTED);
        View.OnClickListener modeSwitch = v -> {
            st.chartMode = (v == mTok) ? "tokens" : "cost";
            boolean tokActive = "tokens".equals(st.chartMode);
            mCost.setBackground(Theme.rounded(activity, tokActive ? Theme.CODE_BG : Theme.PRIMARY_BTN, Theme.HAIRLINE, 999));
            mCost.setTextColor(tokActive ? Theme.MUTED : Theme.PRIMARY_BTN_TEXT);
            mTok.setBackground(Theme.rounded(activity, tokActive ? Theme.PRIMARY_BTN : Theme.CODE_BG, Theme.HAIRLINE, 999));
            mTok.setTextColor(tokActive ? Theme.PRIMARY_BTN_TEXT : Theme.MUTED);
            chartView.setMode(st.chartMode);
        };
        mCost.setOnClickListener(modeSwitch);
        mTok.setOnClickListener(modeSwitch);
        LinearLayout.LayoutParams mcLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        mcLp.rightMargin = Theme.dp(activity, 6);
        modeRow.addView(mCost, mcLp);
        modeRow.addView(mTok);

        chartHead.addView(cTitle, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        chartHead.addView(modeRow);
        chartCard.addView(chartHead);
        chartCard.addView(chartView, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, Theme.dp(activity, 150)
        ));
        UiSheets.addWithTopMargin(chartCard, caption, 4);
        UiSheets.addWithTopMargin(body, chartCard, 10);

        // 4. Role Breakdown Card
        JSONArray roles = rep.optJSONArray("by_role");
        if (roles != null && roles.length() > 0) {
            UiSheets.addSectionLabel(activity, body, "快慢路由角色分工");
            LinearLayout rCard = card(activity);
            for (int i = 0; i < roles.length(); i++) {
                JSONObject r = roles.optJSONObject(i);
                if (r == null) continue;
                String role = r.optString("role", "primary");
                int calls = r.optInt("model_calls", 0);
                double share = r.optDouble("call_share_percent", 0.0);
                long lat = r.optLong("avg_latency_ms", 0L);
                double rCost = r.optDouble("estimated_cost_usd", 0.0);
                int col = roleColor(role);

                LinearLayout row = new LinearLayout(activity);
                row.setOrientation(LinearLayout.VERTICAL);
                LinearLayout top = new LinearLayout(activity);
                top.setOrientation(LinearLayout.HORIZONTAL);
                TextView rName = label(activity, roleLabelZh(role), Theme.TEXT, 12, true);
                TextView rMeta = label(
                    activity,
                    calls + "次 (" + String.format(Locale.US, "%.0f%%", share) + ") · " + lat + "ms · " + fmtMoney(rCost, sym, fx),
                    Theme.MUTED, 11, false
                );
                top.addView(rName, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
                top.addView(rMeta);
                row.addView(top);
                UiSheets.addWithTopMargin(row, makeProgressBar(activity, share, col), 4);
                UiSheets.addWithTopMargin(rCard, row, i == 0 ? 0 : 10);
            }
            UiSheets.addWithTopMargin(body, rCard, 6);
        }

        // 5. Model Breakdown Card (tap row to edit rate)
        JSONArray models = rep.optJSONArray("by_model");
        UiSheets.addSectionLabel(activity, body, "模型成本排行（点击条目自定义单价）");
        LinearLayout mCard = card(activity);
        if (models == null || models.length() == 0) {
            mCard.addView(label(activity, "当前时间窗暂无模型调用记录", Theme.MUTED, 12, false));
        } else {
            for (int i = 0; i < models.length(); i++) {
                JSONObject m = models.optJSONObject(i);
                if (m == null) continue;
                final String modelName = m.optString("model", "unknown");
                String src = m.optString("rate_source", "unpriced");
                int calls = m.optInt("model_calls", 0);
                long toks = m.optLong("total_tokens", 0L);
                double cPct = m.optDouble("cache_hit_percent", 0.0);
                double modelCost = m.optDouble("estimated_cost_usd", 0.0);

                LinearLayout item = new LinearLayout(activity);
                item.setOrientation(LinearLayout.VERTICAL);
                int ip = Theme.dp(activity, 9);
                item.setPadding(ip, ip, ip, ip);
                item.setBackground(Theme.rounded(activity, Theme.CODE_BG, Theme.HAIRLINE, 10));

                LinearLayout line1 = new LinearLayout(activity);
                line1.setOrientation(LinearLayout.HORIZONTAL);
                line1.setGravity(Gravity.CENTER_VERTICAL);
                TextView nameTv = label(activity, modelName, Theme.TEXT, 12, true);
                nameTv.setSingleLine(true);
                nameTv.setEllipsize(TextUtils.TruncateAt.MIDDLE);
                TextView badge = rateBadge(activity, src);
                TextView costTv = label(activity, fmtMoney(modelCost, sym, fx), Theme.GREEN, 12, true);
                costTv.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);

                line1.addView(nameTv, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
                LinearLayout.LayoutParams bLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                bLp.leftMargin = Theme.dp(activity, 6);
                bLp.rightMargin = Theme.dp(activity, 6);
                line1.addView(badge, bLp);
                line1.addView(costTv);

                TextView line2 = label(
                    activity,
                    calls + "次调用 · " + fmtTok(toks) + " tok · "
                        + String.format(Locale.US, "缓存 %.0f%%", cPct)
                        + " · 均耗 " + m.optLong("avg_latency_ms", 0L) + "ms",
                    Theme.MUTED, 11, false
                );
                item.addView(line1);
                UiSheets.addWithTopMargin(item, line2, 3);
                item.setOnClickListener(v -> showPricingEditor(activity, io, st, modelName, toastCb));
                UiSheets.addWithTopMargin(mCard, item, i == 0 ? 0 : 7);
            }
        }
        UiSheets.addWithTopMargin(body, mCard, 6);

        // 6. Profile & Scheduler / Sentinel Summary
        UiSheets.addSectionLabel(activity, body, "场景档位与后台调度前哨");
        LinearLayout psCard = card(activity);
        JSONArray profs = rep.optJSONArray("by_profile");
        if (profs != null && profs.length() > 0) {
            HorizontalScrollView hsv = new HorizontalScrollView(activity);
            hsv.setHorizontalScrollBarEnabled(false);
            LinearLayout chipRow = new LinearLayout(activity);
            chipRow.setOrientation(LinearLayout.HORIZONTAL);
            for (int i = 0; i < profs.length(); i++) {
                JSONObject p = profs.optJSONObject(i);
                if (p == null) continue;
                String txt = p.optString("profile", "full") + ": " + p.optInt("sessions", 0)
                    + "次 / " + fmtTok(p.optLong("total_tokens", 0L));
                TextView ch = Theme.pillChip(activity, txt, Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
                LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                cLp.rightMargin = Theme.dp(activity, 6);
                chipRow.addView(ch, cLp);
            }
            hsv.addView(chipRow);
            psCard.addView(hsv);
        }
        JSONObject sc = rep.optJSONObject("scheduler");
        if (sc == null) sc = new JSONObject();
        String scText = "调度触发 " + sc.optInt("total_runs", 0) + " 次（完成 "
            + sc.optInt("completed_runs", 0) + " / 失败 " + sc.optInt("failed_runs", 0)
            + " / 零 Token 跳过 " + sc.optInt("skipped_runs", 0) + "）\n"
            + "压缩 " + ov.optInt("compactions", 0)
            + " · 溢写 " + ov.optInt("spilled_outputs", 0)
            + " · 插话 " + ov.optInt("user_steered", 0)
            + " · 技能命中 " + ov.optInt("skill_activations", 0);
        TextView scTv = label(activity, scText, Theme.MUTED, 11, false);
        scTv.setLineSpacing(0f, 1.3f);
        UiSheets.addWithTopMargin(psCard, scTv, profs != null && profs.length() > 0 ? 8 : 0);
        UiSheets.addWithTopMargin(body, psCard, 6);

        // 7. Top 10 Costly Sessions
        JSONArray tops = rep.optJSONArray("top_sessions");
        UiSheets.addSectionLabel(activity, body, "高消耗任务 Top 10（点击回放对话）");
        LinearLayout tCard = card(activity);
        if (tops == null || tops.length() == 0) {
            tCard.addView(label(activity, "当前时间窗暂无会话记录", Theme.MUTED, 12, false));
        } else {
            for (int i = 0; i < tops.length(); i++) {
                JSONObject s = tops.optJSONObject(i);
                if (s == null) continue;
                final String sid = s.optString("session_id", "");
                LinearLayout row = new LinearLayout(activity);
                row.setOrientation(LinearLayout.HORIZONTAL);
                row.setGravity(Gravity.CENTER_VERTICAL);
                int rp = Theme.dp(activity, 9);
                row.setPadding(rp, rp, rp, rp);
                row.setBackground(Theme.rounded(activity, Theme.CODE_BG, Theme.HAIRLINE, 10));

                LinearLayout left = new LinearLayout(activity);
                left.setOrientation(LinearLayout.VERTICAL);
                String title = s.optString("task", sid);
                if (s.optBoolean("scheduled", false)) {
                    title = "[调度] " + title;
                }
                TextView titleTv = label(activity, title, Theme.TEXT, 12, true);
                titleTv.setMaxLines(2);
                titleTv.setEllipsize(TextUtils.TruncateAt.END);
                TextView subTv = label(
                    activity,
                    s.optString("model", "") + " · " + s.optString("profile", "")
                        + " · " + s.optInt("total_steps", 0) + "步 · "
                        + fmtTok(s.optLong("total_tokens", 0L))
                        + String.format(Locale.US, " · 缓存 %.0f%%", s.optDouble("cache_hit_percent", 0.0)),
                    Theme.MUTED, 11, false
                );
                left.addView(titleTv);
                UiSheets.addWithTopMargin(left, subTv, 2);

                TextView costTv = label(
                    activity, fmtMoney(s.optDouble("estimated_cost_usd", 0.0), sym, fx),
                    Theme.BRAND, 12, true
                );
                costTv.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);

                row.addView(left, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
                LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                cLp.leftMargin = Theme.dp(activity, 8);
                row.addView(costTv, cLp);
                if (sessionCb != null && !sid.isEmpty()) {
                    row.setOnClickListener(v -> {
                        host.dialog.dismiss();
                        sessionCb.onOpenSession(sid);
                    });
                }
                UiSheets.addWithTopMargin(tCard, row, i == 0 ? 0 : 7);
            }
        }
        UiSheets.addWithTopMargin(body, tCard, 6);
    }

    private static void showPricingEditor(
        Activity activity,
        ExecutorService io,
        SheetState st,
        String prefillModel,
        ToastCallback toastCb
    ) {
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(activity);
        UiSheets.addHandle(activity, host.sheet);
        UiSheets.addSheetTitle(activity, host.sheet, "费率、货币与月预算");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(activity);
        LinearLayout body = new LinearLayout(activity);
        body.setOrientation(LinearLayout.VERTICAL);

        final String[] cur = {"USD"};
        LinearLayout curSeg = new LinearLayout(activity);
        curSeg.setOrientation(LinearLayout.HORIZONTAL);
        curSeg.setBackground(Theme.rounded(activity, Theme.CODE_BG, Theme.HAIRLINE, 12));
        int sp = Theme.dp(activity, 3);
        curSeg.setPadding(sp, sp, sp, sp);
        String[][] curOpts = {{"USD", "USD ($)"}, {"CNY", "CNY (¥)"}};
        TextView[] curTabs = new TextView[2];
        for (int i = 0; i < 2; i++) {
            final String cKey = curOpts[i][0];
            TextView t = new TextView(activity);
            t.setText(curOpts[i][1]);
            t.setGravity(Gravity.CENTER);
            t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            t.setPadding(0, Theme.dp(activity, 7), 0, Theme.dp(activity, 7));
            t.setOnClickListener(v -> {
                cur[0] = cKey;
                styleTabs(activity, curTabs, curOpts, cur[0]);
            });
            curTabs[i] = t;
            curSeg.addView(t, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        }
        UiSheets.addSectionLabel(activity, body, "显示货币");
        UiSheets.addWithTopMargin(body, curSeg, 6);

        EditText fxEt = UiSheets.addDarkField(
            activity, body, "USD → CNY 汇率", "7.25", "例如 7.25",
            InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL
        );
        EditText budgetEt = UiSheets.addDarkField(
            activity, body, "每月预算（USD，留空或填 0 关闭）", "", "例如 10",
            InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL
        );

        UiSheets.addSectionLabel(activity, body, "新增 / 覆盖自定义模型单价（USD / 1M Tokens）");
        EditText patEt = UiSheets.addDarkField(
            activity, body, "模型匹配词（Pattern）", prefillModel == null ? "" : prefillModel,
            "例如 deepseek-flash 或 claude-sonnet",
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI
        );
        EditText inEt = UiSheets.addDarkField(
            activity, body, "未命中输入 ($/1M)", "", "例如 0.28",
            InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL
        );
        EditText hitEt = UiSheets.addDarkField(
            activity, body, "缓存命中 ($/1M)", "", "例如 0.028",
            InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL
        );
        EditText outEt = UiSheets.addDarkField(
            activity, body, "输出补全 ($/1M)", "", "例如 0.42",
            InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL
        );

        UiSheets.addSectionLabel(activity, body, "已配置的自定义单价（点击删除）");
        LinearLayout customBox = new LinearLayout(activity);
        customBox.setOrientation(LinearLayout.VERTICAL);
        UiSheets.addWithTopMargin(body, customBox, 6);

        UiSheets.addSectionLabel(activity, body, "内置参考单价（点击填入上方）");
        HorizontalScrollView bScroll = new HorizontalScrollView(activity);
        bScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout bRow = new LinearLayout(activity);
        bRow.setOrientation(LinearLayout.HORIZONTAL);
        bScroll.addView(bRow);
        UiSheets.addWithTopMargin(body, bScroll, 6);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 8);

        TextView saveBtn = UiSheets.makePrimaryAction(activity, "保存费率与预算");
        UiSheets.addWithTopMargin(host.sheet, saveBtn, 12);

        io.execute(() -> {
            try {
                JSONObject resp = HarnessApi.getAnalyticsPricing();
                JSONObject p = resp.optJSONObject("pricing");
                JSONArray builtins = resp.optJSONArray("builtin_rates");
                if (p == null) p = new JSONObject();
                final JSONObject pf = p;
                activity.runOnUiThread(() -> {
                    cur[0] = "CNY".equalsIgnoreCase(pf.optString("currency", "USD")) ? "CNY" : "USD";
                    styleTabs(activity, curTabs, curOpts, cur[0]);
                    fxEt.setText(String.valueOf(pf.optDouble("usd_to_cny", 7.25)));
                    double bUsd = pf.optDouble("monthly_budget_usd", 0.0);
                    budgetEt.setText(bUsd > 0.0 ? String.valueOf(bUsd) : "");

                    JSONArray custom = pf.optJSONArray("custom_rates");
                    customBox.removeAllViews();
                    if (custom == null || custom.length() == 0) {
                        customBox.addView(label(activity, "暂无自定义单价", Theme.MUTED, 11, false));
                    } else {
                        for (int i = 0; i < custom.length(); i++) {
                            JSONObject cr = custom.optJSONObject(i);
                            if (cr == null) continue;
                            final String pat = cr.optString("pattern", "");
                            String desc = pat + "  ·  "
                                + cr.optDouble("input_per_1m", 0) + " / "
                                + cr.optDouble("cache_hit_per_1m", 0) + " / "
                                + cr.optDouble("output_per_1m", 0) + "  ×";
                            TextView chip = Theme.pillChip(activity, desc, Theme.RED_BG, Theme.RED, Theme.RED);
                            chip.setOnClickListener(v -> io.execute(() -> {
                                try {
                                    JSONObject dr = HarnessApi.deleteAnalyticsRate(pat);
                                    if (dr.optBoolean("ok", false)) {
                                        activity.runOnUiThread(() -> {
                                            if (toastCb != null) toastCb.onToast("已删除自定义单价: " + pat);
                                            host.dialog.dismiss();
                                            if (st.reload != null) st.reload.run();
                                        });
                                    }
                                } catch (Exception ex) {
                                    activity.runOnUiThread(() -> {
                                        if (toastCb != null) toastCb.onToast("删除失败: " + ex.getMessage());
                                    });
                                }
                            }));
                            UiSheets.addWithTopMargin(customBox, chip, i == 0 ? 0 : 6);
                        }
                    }

                    bRow.removeAllViews();
                    if (builtins != null) {
                        int lim = Math.min(builtins.length(), 14);
                        for (int i = 0; i < lim; i++) {
                            JSONObject br = builtins.optJSONObject(i);
                            if (br == null) continue;
                            final String pat = br.optString("pattern", "");
                            final double ri = br.optDouble("input_per_1m", 0);
                            final double rh = br.optDouble("cache_hit_per_1m", 0);
                            final double ro = br.optDouble("output_per_1m", 0);
                            TextView chip = Theme.pillChip(
                                activity, pat + " (" + ri + "/" + ro + ")",
                                Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT
                            );
                            chip.setOnClickListener(v -> {
                                patEt.setText(pat);
                                inEt.setText(String.valueOf(ri));
                                hitEt.setText(String.valueOf(rh));
                                outEt.setText(String.valueOf(ro));
                            });
                            LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(
                                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                            );
                            cLp.rightMargin = Theme.dp(activity, 6);
                            bRow.addView(chip, cLp);
                        }
                    }
                    if (prefillModel != null && !prefillModel.isEmpty()) {
                        prefillRateFields(prefillModel, custom, builtins, inEt, hitEt, outEt);
                    }
                });
            } catch (Exception e) {
                activity.runOnUiThread(() -> {
                    if (toastCb != null) toastCb.onToast("读取费率失败: " + e.getMessage());
                });
            }
        });

        saveBtn.setOnClickListener(v -> {
            JSONObject bodyJson = new JSONObject();
            try {
                bodyJson.put("currency", cur[0]);
                bodyJson.put("usd_to_cny", parseDoubleOr(fxEt, 7.25));
                String bStr = textOf(budgetEt);
                if (bStr.isEmpty()) {
                    bodyJson.put("clear_budget", true);
                } else {
                    bodyJson.put("monthly_budget_usd", parseDoubleOr(budgetEt, 0.0));
                }
                String pat = textOf(patEt);
                if (!pat.isEmpty()) {
                    JSONObject rateObj = new JSONObject();
                    rateObj.put("pattern", pat);
                    rateObj.put("input_per_1m", parseDoubleOr(inEt, 0.0));
                    rateObj.put("cache_hit_per_1m", parseDoubleOr(hitEt, 0.0));
                    rateObj.put("output_per_1m", parseDoubleOr(outEt, 0.0));
                    bodyJson.put("upsert_rate", rateObj);
                }
            } catch (Exception e) {
                if (toastCb != null) toastCb.onToast("参数无效: " + e.getMessage());
                return;
            }
            host.dialog.dismiss();
            io.execute(() -> {
                try {
                    JSONObject r = HarnessApi.saveAnalyticsPricing(bodyJson);
                    boolean ok = r.optBoolean("ok", false);
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) {
                            toastCb.onToast(ok ? "已保存费率与预算" : r.optString("error", "保存失败"));
                        }
                        if (ok && st.reload != null) st.reload.run();
                    });
                } catch (Exception ex) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("保存失败: " + ex.getMessage());
                    });
                }
            });
        });

        host.show();
    }

    private static void prefillRateFields(
        String model,
        JSONArray custom,
        JSONArray builtins,
        EditText inEt,
        EditText hitEt,
        EditText outEt
    ) {
        String lower = model.toLowerCase(Locale.US);
        JSONObject hit = findRateMatch(lower, custom);
        if (hit == null) hit = findRateMatch(lower, builtins);
        if (hit != null) {
            inEt.setText(String.valueOf(hit.optDouble("input_per_1m", 0)));
            hitEt.setText(String.valueOf(hit.optDouble("cache_hit_per_1m", 0)));
            outEt.setText(String.valueOf(hit.optDouble("output_per_1m", 0)));
        }
    }

    private static JSONObject findRateMatch(String lowerModel, JSONArray arr) {
        if (arr == null) return null;
        JSONObject best = null;
        int bestLen = -1;
        for (int i = 0; i < arr.length(); i++) {
            JSONObject obj = arr.optJSONObject(i);
            if (obj == null) continue;
            String p = obj.optString("pattern", "").toLowerCase(Locale.US);
            if (p.isEmpty()) continue;
            if (lowerModel.equals(p)) return obj;
            if (lowerModel.contains(p) && p.length() > bestLen) {
                bestLen = p.length();
                best = obj;
            }
        }
        return best;
    }

    private static LinearLayout card(Context ctx) {
        LinearLayout ll = new LinearLayout(ctx);
        ll.setOrientation(LinearLayout.VERTICAL);
        int p = Theme.dp(ctx, 11);
        ll.setPadding(p, p, p, p);
        ll.setBackground(Theme.rounded(ctx, Theme.SURFACE, Theme.HAIRLINE, 14));
        return ll;
    }

    private static LinearLayout makeKpiCard(
        Context ctx,
        String title,
        String value,
        String sub,
        int pillBg,
        int pillFg
    ) {
        LinearLayout ll = card(ctx);
        ll.addView(label(ctx, title, Theme.MUTED, 11, false));
        TextView valTv = label(ctx, value, Theme.TEXT, 18, true);
        valTv.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        valTv.setSingleLine(true);
        UiSheets.addWithTopMargin(ll, valTv, 2);
        TextView pill = Theme.pillChip(ctx, sub, pillBg, 0, pillFg);
        pill.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10);
        pill.setSingleLine(true);
        pill.setEllipsize(TextUtils.TruncateAt.END);
        UiSheets.addWithTopMargin(ll, pill, 5);
        return ll;
    }

    private static View makeProgressBar(Context ctx, double pct, int fillColor) {
        FrameLayout track = new FrameLayout(ctx);
        track.setBackground(Theme.rounded(ctx, Theme.CODE_BG, 0, 99));
        LinearLayout.LayoutParams tLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, Theme.dp(ctx, 7)
        );
        track.setLayoutParams(tLp);
        float frac = (float) Math.max(0.0, Math.min(1.0, pct / 100.0));
        LinearLayout inner = new LinearLayout(ctx);
        inner.setOrientation(LinearLayout.HORIZONTAL);
        View fill = new View(ctx);
        fill.setBackground(Theme.rounded(ctx, fillColor, 0, 99));
        View rest = new View(ctx);
        if (frac > 0f) {
            inner.addView(fill, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.MATCH_PARENT, frac));
        }
        if (frac < 1f) {
            inner.addView(rest, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.MATCH_PARENT, 1f - frac));
        }
        track.addView(inner, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT
        ));
        return track;
    }

    private static TextView rateBadge(Context ctx, String source) {
        if ("custom".equals(source)) {
            return Theme.pillChip(ctx, "自定义", Theme.GREEN_BG, Theme.GREEN, Theme.GREEN);
        } else if ("builtin".equals(source)) {
            return Theme.pillChip(ctx, "内置", Theme.CODE_BG, Theme.HAIRLINE, Theme.MUTED);
        } else if ("local_free".equals(source)) {
            return Theme.pillChip(ctx, "免费", Theme.GREEN_BG, Theme.GREEN, Theme.GREEN);
        }
        return Theme.pillChip(ctx, "未定价", Theme.AMBER_BG, Theme.AMBER, Theme.AMBER);
    }

    private static TextView label(Context ctx, String text, int color, int sp, boolean bold) {
        TextView tv = new TextView(ctx);
        tv.setText(text);
        tv.setTextColor(color);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
        tv.setTypeface(bold ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
        return tv;
    }

    private static int roleColor(String role) {
        if ("planner".equals(role)) return Theme.ACCENT;
        if ("executor".equals(role)) return Theme.BRAND;
        if ("vision".equals(role)) return Theme.AMBER;
        return Theme.GREEN;
    }

    private static String roleLabelZh(String role) {
        if ("planner".equals(role)) return "规划脑 Planner";
        if ("executor".equals(role)) return "执行脑 Executor";
        if ("vision".equals(role)) return "视觉眼 Vision";
        return "主模型 Primary";
    }

    private static String fmtMoney(double usd, String sym, double fx) {
        double v = usd * fx;
        if (v >= 100.0) return sym + String.format(Locale.US, "%.2f", v);
        if (v >= 1.0) return sym + String.format(Locale.US, "%.3f", v);
        return sym + String.format(Locale.US, "%.4f", v);
    }

    private static String fmtTok(long n) {
        if (n >= 1_000_000L) return String.format(Locale.US, "%.2fM", n / 1_000_000.0);
        if (n >= 1_000L) return String.format(Locale.US, "%.1fK", n / 1_000.0);
        return String.valueOf(n);
    }

    private static String textOf(EditText et) {
        return et.getText() != null ? et.getText().toString().trim() : "";
    }

    private static double parseDoubleOr(EditText et, double fallback) {
        String s = textOf(et);
        if (s.isEmpty()) return fallback;
        return Double.parseDouble(s);
    }

    /**
     * Lightweight native Canvas bar chart for daily cost / stacked token usage with touch highlight.
     */
    private static final class DailyTrendChartView extends View {
        private final JSONArray days;
        private String mode;
        private final String sym;
        private final double fx;
        private final TextView captionView;
        private int selectedIdx = -1;

        private final Paint barPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint linePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint textPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint selPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final RectF rect = new RectF();

        DailyTrendChartView(
            Context ctx,
            JSONArray days,
            String mode,
            String sym,
            double fx,
            TextView captionView
        ) {
            super(ctx);
            this.days = days != null ? days : new JSONArray();
            this.mode = mode;
            this.sym = sym;
            this.fx = fx;
            this.captionView = captionView;
            this.selectedIdx = this.days.length() - 1;
            textPaint.setTextSize(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_SP, 9, ctx.getResources().getDisplayMetrics()
            ));
            updateCaption();
        }

        void setMode(String newMode) {
            this.mode = newMode;
            updateCaption();
            invalidate();
        }

        private void updateCaption() {
            if (captionView == null) return;
            if (days.length() == 0) {
                captionView.setText("暂无按日数据");
                return;
            }
            int idx = Math.max(0, Math.min(days.length() - 1, selectedIdx));
            JSONObject d = days.optJSONObject(idx);
            if (d == null) return;
            String legend = "tokens".equals(mode) ? "  [绿=命中 · 蓝=未命中 · 黄=输出]" : "";
            captionView.setText(
                d.optString("date", "") + "  ·  成本 " + fmtMoney(d.optDouble("estimated_cost_usd", 0.0), sym, fx)
                    + " (省 " + fmtMoney(d.optDouble("cache_saved_usd", 0.0), sym, fx) + ")  ·  "
                    + fmtTok(d.optLong("total_tokens", 0L)) + " tok  ·  "
                    + d.optInt("model_calls", 0) + "次" + legend
            );
        }

        @Override
        public boolean onTouchEvent(MotionEvent event) {
            if (days.length() == 0) return false;
            int action = event.getActionMasked();
            if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_MOVE) {
                float padL = dp(42);
                float padR = dp(6);
                float pw = Math.max(1f, getWidth() - padL - padR);
                float rel = (event.getX() - padL) / pw;
                int idx = (int) Math.floor(rel * days.length());
                idx = Math.max(0, Math.min(days.length() - 1, idx));
                if (idx != selectedIdx) {
                    selectedIdx = idx;
                    updateCaption();
                    invalidate();
                }
                if (getParent() != null) getParent().requestDisallowInterceptTouchEvent(true);
                return true;
            }
            return super.onTouchEvent(event);
        }

        private float dp(float v) {
            return v * getResources().getDisplayMetrics().density;
        }

        @Override
        protected void onDraw(Canvas canvas) {
            super.onDraw(canvas);
            int n = days.length();
            if (n == 0) {
                textPaint.setColor(Theme.MUTED);
                textPaint.setTextAlign(Paint.Align.CENTER);
                canvas.drawText("暂无按日数据", getWidth() / 2f, getHeight() / 2f, textPaint);
                return;
            }

            float padL = dp(42);
            float padR = dp(6);
            float padT = dp(10);
            float padB = dp(18);
            float pw = Math.max(1f, getWidth() - padL - padR);
            float ph = Math.max(1f, getHeight() - padT - padB);
            float baseline = padT + ph;

            double maxVal = 0.0;
            for (int i = 0; i < n; i++) {
                JSONObject d = days.optJSONObject(i);
                if (d == null) continue;
                double v = "tokens".equals(mode)
                    ? d.optDouble("total_tokens", 0.0)
                    : d.optDouble("estimated_cost_usd", 0.0);
                if (v > maxVal) maxVal = v;
            }
            if (maxVal <= 0.0) maxVal = 1.0;

            linePaint.setColor(Theme.HAIRLINE);
            linePaint.setStrokeWidth(dp(1));
            canvas.drawLine(padL, padT, padL + pw, padT, linePaint);
            canvas.drawLine(padL, baseline, padL + pw, baseline, linePaint);

            textPaint.setColor(Theme.MUTED);
            textPaint.setTextAlign(Paint.Align.RIGHT);
            String maxLbl = "tokens".equals(mode) ? fmtTok((long) maxVal) : fmtMoney(maxVal, sym, fx);
            canvas.drawText(maxLbl, padL - dp(4), padT + dp(8), textPaint);
            canvas.drawText("0", padL - dp(4), baseline, textPaint);

            float slotW = pw / n;
            float barW = Math.max(dp(2), slotW - dp(2));
            int labelStep = n > 14 ? 6 : (n > 7 ? 2 : 1);
            textPaint.setTextAlign(Paint.Align.CENTER);

            for (int i = 0; i < n; i++) {
                JSONObject d = days.optJSONObject(i);
                if (d == null) continue;
                float x = padL + i * slotW + (slotW - barW) / 2f;

                if (i == selectedIdx) {
                    selPaint.setColor(Theme.SURFACE_2);
                    rect.set(x - dp(1), padT, x + barW + dp(1), baseline);
                    canvas.drawRoundRect(rect, dp(2), dp(2), selPaint);
                }

                if ("tokens".equals(mode)) {
                    long prompt = d.optLong("prompt_tokens", 0L);
                    long hit = Math.min(prompt, d.optLong("cache_hit_tokens", 0L));
                    long miss = Math.max(0L, prompt - hit);
                    long comp = d.optLong("completion_tokens", 0L);
                    float y = baseline;
                    float hitH = (float) ((hit / maxVal) * ph);
                    float missH = (float) ((miss / maxVal) * ph);
                    float compH = (float) ((comp / maxVal) * ph);
                    if (hitH > 0f) {
                        barPaint.setColor(Theme.BRAND);
                        rect.set(x, y - hitH, x + barW, y);
                        canvas.drawRect(rect, barPaint);
                        y -= hitH;
                    }
                    if (missH > 0f) {
                        barPaint.setColor(Theme.ACCENT);
                        rect.set(x, y - missH, x + barW, y);
                        canvas.drawRect(rect, barPaint);
                        y -= missH;
                    }
                    if (compH > 0f) {
                        barPaint.setColor(Theme.AMBER);
                        rect.set(x, y - compH, x + barW, y);
                        canvas.drawRect(rect, barPaint);
                    }
                } else {
                    double v = d.optDouble("estimated_cost_usd", 0.0);
                    float h = (float) ((v / maxVal) * ph);
                    if (v > 0.0 && h < dp(2)) h = dp(2);
                    barPaint.setColor(i == selectedIdx ? Theme.BRAND : Theme.GREEN);
                    rect.set(x, baseline - h, x + barW, baseline);
                    canvas.drawRoundRect(rect, dp(2), dp(2), barPaint);
                }

                if (i % labelStep == 0 || i == n - 1) {
                    String dateStr = d.optString("date", "");
                    String shortLbl = dateStr.length() >= 10 ? dateStr.substring(5) : dateStr;
                    textPaint.setColor(i == selectedIdx ? Theme.TEXT : Theme.MUTED);
                    canvas.drawText(shortLbl, x + barW / 2f, getHeight() - dp(3), textPaint);
                }
            }
        }
    }
}
