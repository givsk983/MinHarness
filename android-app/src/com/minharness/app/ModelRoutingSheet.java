package com.minharness.app;

import android.app.Activity;
import android.graphics.Typeface;
import android.text.InputType;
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
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;

/**
 * Dedicated bottom-sheet manager for v0.5.2 M1 Heterogeneous Fast/Slow Model Routing
 * (Planner / Executor / Vision Eye) and native Set-of-Mark (SoM) screenshot numbering.
 */
public final class ModelRoutingSheet {
    public interface ToastCallback {
        void onToast(String msg);
    }

    private ModelRoutingSheet() {}

    public static void show(Activity activity, ExecutorService io, ToastCallback toastCb) {
        if (activity == null) return;
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(activity);
        UiSheets.addHandle(activity, host.sheet);
        UiSheets.addSheetTitle(activity, host.sheet, "快慢模型路由与 SoM 视觉标注");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(activity);
        LinearLayout body = new LinearLayout(activity);
        body.setOrientation(LinearLayout.VERTICAL);

        int cp = Theme.dp(activity, 12);
        TextView statusBanner = new TextView(activity);
        statusBanner.setText("正在加载路由配置与可用模型...");
        statusBanner.setTextColor(Theme.TEXT_SOFT);
        statusBanner.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        statusBanner.setLineSpacing(0f, 1.25f);
        statusBanner.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
        statusBanner.setPadding(cp, cp, cp, cp);
        UiSheets.addWithTopMargin(body, statusBanner, 6);

        EditText plannerEt = UiSheets.addDarkField(
            activity,
            body,
            "规划脑 Planner（首轮任务拆解 / 卡死纠偏 / 复杂工具分析）",
            "",
            "留空则沿用主模型（如 deepseek:deepseek-v4-pro）",
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI
        );
        LinearLayout plannerChips = addChipStrip(activity, body);

        EditText executorEt = UiSheets.addDarkField(
            activity,
            body,
            "执行脑 Executor（常规 GUI 点击 / 输入 / 滚动推进）",
            "",
            "留空则沿用主模型（如 deepseek:deepseek-flash）",
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI
        );
        LinearLayout executorChips = addChipStrip(activity, body);

        EditText visionEt = UiSheets.addDarkField(
            activity,
            body,
            "视觉眼 Vision（识图附件 / 视觉兜底 / SoM 截图看图）",
            "",
            "留空则仅用主模型（如 gemini:gemini-4-neon）",
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI
        );
        LinearLayout visionChips = addChipStrip(activity, body);

        UiSheets.addSectionLabel(activity, body, "视觉兜底与 SoM 截图标注");
        final boolean[] visOn = {false};
        UiSheets.ToggleRowHolder visRow = UiSheets.makeToggleRow(
            activity,
            "启用按需多模态视觉兜底",
            "遇到小程序、Canvas、稀疏节点或卡死时自动附加截屏",
            visOn[0]
        );
        visRow.row.setOnClickListener(v -> {
            visOn[0] = !visOn[0];
            visRow.setChecked(visOn[0]);
        });
        UiSheets.addWithTopMargin(body, visRow.row, 8);

        final boolean[] somOn = {true};
        UiSheets.ToggleRowHolder somRow = UiSheets.makeToggleRow(
            activity,
            "启用 Set-of-Mark (SoM) 截图编号标注",
            "在截屏上绘制高对比度 [1] [2] 编号框，直接对齐 tap(element_id)",
            somOn[0]
        );
        somRow.row.setOnClickListener(v -> {
            somOn[0] = !somOn[0];
            somRow.setChecked(somOn[0]);
        });
        UiSheets.addWithTopMargin(body, somRow.row, 8);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 8);

        LinearLayout btnRow = new LinearLayout(activity);
        btnRow.setOrientation(LinearLayout.HORIZONTAL);
        TextView resetBtn = UiSheets.makeSecondaryAction(activity, "清空退回单模型");
        TextView saveBtn = UiSheets.makePrimaryAction(activity, "保存路由与 SoM 配置");
        LinearLayout.LayoutParams rLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        rLp.rightMargin = Theme.dp(activity, 8);
        LinearLayout.LayoutParams sLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.35f);
        btnRow.addView(resetBtn, rLp);
        btnRow.addView(saveBtn, sLp);
        UiSheets.addWithTopMargin(host.sheet, btnRow, 12);

        io.execute(() -> {
            try {
                JSONObject cfgResp = HarnessApi.getConfig();
                JSONObject provResp = HarnessApi.listProviders();
                JSONObject cfg = cfgResp.optJSONObject("config");
                if (cfg == null) cfg = new JSONObject();

                String activeProv = cfg.optString("active_provider", "deepseek");
                String activeModel = cfg.optString("model", "");
                String pModel = cfg.optString("planner_model", "");
                String eModel = cfg.optString("executor_model", "");
                String vModel = cfg.optString("vision_model", "");
                boolean curVis = cfg.optBoolean("enable_vision", false);
                boolean curSom = cfg.optBoolean("enable_som_overlay", true);

                List<String> generalSpecs = collectProviderSpecs(provResp, false);
                List<String> visionSpecs = collectProviderSpecs(provResp, true);

                activity.runOnUiThread(() -> {
                    plannerEt.setText(pModel);
                    executorEt.setText(eModel);
                    visionEt.setText(vModel);
                    visOn[0] = curVis;
                    visRow.setChecked(curVis);
                    somOn[0] = curSom;
                    somRow.setChecked(curSom);

                    updateBanner(activity, statusBanner, activeProv, activeModel, pModel, eModel, vModel, curSom);
                    populateChips(activity, plannerChips, plannerEt, generalSpecs);
                    populateChips(activity, executorChips, executorEt, generalSpecs);
                    populateChips(activity, visionChips, visionEt, visionSpecs);
                });
            } catch (Exception e) {
                activity.runOnUiThread(() -> {
                    statusBanner.setText("读取路由配置失败: " + e.getMessage());
                    statusBanner.setTextColor(Theme.RED);
                });
            }
        });

        saveBtn.setOnClickListener(v -> {
            JSONObject req = new JSONObject();
            try {
                req.put("planner_model", textOf(plannerEt));
                req.put("executor_model", textOf(executorEt));
                req.put("vision_model", textOf(visionEt));
                req.put("enable_vision", visOn[0]);
                req.put("enable_som_overlay", somOn[0]);
            } catch (Exception ignored) {
                return;
            }
            host.dialog.dismiss();
            io.execute(() -> {
                try {
                    JSONObject r = HarnessApi.saveConfigJson(req);
                    boolean ok = r.optBoolean("ok", false);
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) {
                            toastCb.onToast(ok ? "已保存快慢模型路由与 SoM 配置" : r.optString("error", "保存失败"));
                        }
                    });
                } catch (Exception ex) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("保存失败: " + ex.getMessage());
                    });
                }
            });
        });

        resetBtn.setOnClickListener(v -> {
            JSONObject req = new JSONObject();
            try {
                req.put("planner_model", "");
                req.put("executor_model", "");
                req.put("vision_model", "");
            } catch (Exception ignored) {
                return;
            }
            host.dialog.dismiss();
            io.execute(() -> {
                try {
                    JSONObject r = HarnessApi.saveConfigJson(req);
                    boolean ok = r.optBoolean("ok", false);
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) {
                            toastCb.onToast(ok ? "已清空角色配置，退回单模型模式" : r.optString("error", "重置失败"));
                        }
                    });
                } catch (Exception ex) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("重置失败: " + ex.getMessage());
                    });
                }
            });
        });

        host.show();
    }

    private static String textOf(EditText et) {
        return et.getText() != null ? et.getText().toString().trim() : "";
    }

    private static LinearLayout addChipStrip(Activity activity, LinearLayout parent) {
        HorizontalScrollView scroll = new HorizontalScrollView(activity);
        scroll.setHorizontalScrollBarEnabled(false);
        LinearLayout row = new LinearLayout(activity);
        row.setOrientation(LinearLayout.HORIZONTAL);
        scroll.addView(row);
        UiSheets.addWithTopMargin(parent, scroll, 6);
        return row;
    }

    private static void populateChips(
        Activity activity,
        LinearLayout row,
        EditText target,
        List<String> specs
    ) {
        row.removeAllViews();
        addChip(activity, row, "留空(跟随主模型)", "", target);
        for (String spec : specs) {
            addChip(activity, row, spec, spec, target);
        }
    }

    private static void addChip(
        Activity activity,
        LinearLayout row,
        String label,
        String value,
        EditText target
    ) {
        TextView chip = Theme.pillChip(activity, label, Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
        chip.setOnClickListener(v -> target.setText(value));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        lp.rightMargin = Theme.dp(activity, 6);
        row.addView(chip, lp);
    }

    private static List<String> collectProviderSpecs(JSONObject provResp, boolean visionOnlyFirst) {
        List<String> preferred = new ArrayList<>();
        List<String> fallback = new ArrayList<>();
        if (provResp == null) return preferred;
        JSONArray arr = provResp.optJSONArray("providers");
        if (arr == null) return preferred;

        for (int i = 0; i < arr.length(); i++) {
            JSONObject p = arr.optJSONObject(i);
            if (p == null || !p.optBoolean("enabled", true)) continue;
            String pid = p.optString("id", "").trim();
            if (pid.isEmpty()) continue;
            boolean hasCred = p.optBoolean("has_credentials", false);
            boolean visSup = p.optBoolean("vision_supported", false);
            if (visionOnlyFirst && !visSup) continue;

            JSONArray models = p.optJSONArray("models");
            String defModel = p.optString("default_model", "").trim();
            List<String> names = new ArrayList<>();
            if (models != null) {
                for (int j = 0; j < models.length(); j++) {
                    String m = models.optString(j, "").trim();
                    if (!m.isEmpty() && !names.contains(m)) names.add(m);
                }
            }
            if (!defModel.isEmpty() && !names.contains(defModel)) {
                names.add(0, defModel);
            }
            int limit = Math.min(names.size(), 3);
            for (int j = 0; j < limit; j++) {
                String spec = pid + ":" + names.get(j);
                if (hasCred) {
                    if (!preferred.contains(spec)) preferred.add(spec);
                } else {
                    if (!fallback.contains(spec)) fallback.add(spec);
                }
            }
        }
        List<String> result = new ArrayList<>(preferred.isEmpty() ? fallback : preferred);
        if (result.size() > 14) {
            return result.subList(0, 14);
        }
        return result;
    }

    private static void updateBanner(
        Activity activity,
        TextView banner,
        String activeProv,
        String activeModel,
        String pModel,
        String eModel,
        String vModel,
        boolean somOn
    ) {
        boolean hetero = !pModel.isEmpty() || !eModel.isEmpty() || !vModel.isEmpty();
        String primaryLabel = activeProv + ":" + activeModel;
        StringBuilder sb = new StringBuilder();
        sb.append("当前主模型：").append(primaryLabel).append('\n');
        if (hetero) {
            sb.append("快慢路由已激活 · ");
            sb.append("规划=").append(pModel.isEmpty() ? "主模型" : pModel);
            sb.append(" · 执行=").append(eModel.isEmpty() ? "主模型" : eModel);
            sb.append(" · 视觉=").append(vModel.isEmpty() ? "主模型" : vModel);
            banner.setBackground(Theme.rounded(activity, Theme.GREEN_BG, Theme.GREEN, 14));
            banner.setTextColor(Theme.GREEN);
        } else {
            sb.append("当前为单模型无感模式（任一角色留空即 100% 沿用主模型）");
            banner.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
            banner.setTextColor(Theme.TEXT_SOFT);
        }
        sb.append("\nSoM 截图编号标注：").append(somOn ? "已开启" : "已关闭");
        banner.setText(sb.toString());
        banner.setTypeface(Typeface.DEFAULT);
    }
}
