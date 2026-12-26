package com.minharness.app;

import android.app.Activity;
import android.app.AlertDialog;
import android.graphics.Typeface;
import android.text.InputType;
import android.util.TypedValue;
import android.view.View;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.Locale;
import java.util.concurrent.ExecutorService;

/**
 * Dedicated bottom-sheet manager for v0.5.5 M2 zero-bloat external local inference engines
 * (`llama-server` / compatible OpenAI server) and `.gguf` model directory management.
 */
public final class LocalLlmSheet {
    public interface ToastCallback {
        void onToast(String msg);
    }

    private LocalLlmSheet() {}

    public static void show(Activity activity, ExecutorService io, ToastCallback toastCb) {
        if (activity == null) return;
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(activity);
        UiSheets.addHandle(activity, host.sheet);
        UiSheets.addSheetTitle(activity, host.sheet, "端侧本地推理引擎（llama-server / .gguf）");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(activity);
        LinearLayout body = new LinearLayout(activity);
        body.setOrientation(LinearLayout.VERTICAL);

        int cp = Theme.dp(activity, 12);
        final TextView statusBanner = new TextView(activity);
        statusBanner.setText("正在读取外置本地引擎与 .gguf 模型状态…");
        statusBanner.setTextColor(Theme.TEXT_SOFT);
        statusBanner.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        statusBanner.setLineSpacing(0f, 1.3f);
        statusBanner.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
        statusBanner.setPadding(cp, cp, cp, cp);
        UiSheets.addWithTopMargin(body, statusBanner, 6);

        // Action Buttons Row 1: Start / Stop / Probe
        LinearLayout ctrlRow = new LinearLayout(activity);
        ctrlRow.setOrientation(LinearLayout.HORIZONTAL);
        final TextView startBtn = UiSheets.makePrimaryAction(activity, "启动引擎");
        final TextView stopBtn = UiSheets.makeSecondaryAction(activity, "停止引擎");
        final TextView probeBtn = UiSheets.makeSecondaryAction(activity, "健康探针");
        LinearLayout.LayoutParams lp1 = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.15f);
        lp1.rightMargin = Theme.dp(activity, 6);
        LinearLayout.LayoutParams lp2 = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        lp2.rightMargin = Theme.dp(activity, 6);
        LinearLayout.LayoutParams lp3 = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        ctrlRow.addView(startBtn, lp1);
        ctrlRow.addView(stopBtn, lp2);
        ctrlRow.addView(probeBtn, lp3);
        UiSheets.addWithTopMargin(body, ctrlRow, 10);

        // Action Buttons Row 2: Refresh / Logs
        LinearLayout utilRow = new LinearLayout(activity);
        utilRow.setOrientation(LinearLayout.HORIZONTAL);
        TextView refreshBtn = UiSheets.makeSecondaryAction(activity, "刷新状态与模型");
        TextView logsBtn = UiSheets.makeSecondaryAction(activity, "查看引擎日志");
        LinearLayout.LayoutParams u1 = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        u1.rightMargin = Theme.dp(activity, 6);
        utilRow.addView(refreshBtn, u1);
        utilRow.addView(logsBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        UiSheets.addWithTopMargin(body, utilRow, 8);

        final TextView hintTv = new TextView(activity);
        hintTv.setText("零 APK 膨胀模式：MinHarness 不内置 C++/llama.cpp，请将外置 ARM64 llama-server 与 .gguf 放入 /data/local/tmp/minharness/。");
        hintTv.setTextColor(Theme.MUTED);
        hintTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        hintTv.setLineSpacing(0f, 1.25f);
        UiSheets.addWithTopMargin(body, hintTv, 8);

        // Model List Section
        UiSheets.addSectionLabel(activity, body, ".gguf 模型目录（点按选用，长按删除）");
        final LinearLayout modelsContainer = new LinearLayout(activity);
        modelsContainer.setOrientation(LinearLayout.VERTICAL);
        UiSheets.addWithTopMargin(body, modelsContainer, 6);

        // Config Form Section
        UiSheets.addSectionLabel(activity, body, "引擎路径与安全运行参数");
        final EditText binEt = UiSheets.addDarkField(
            activity, body,
            "外置 llama-server 绝对路径（留空自动探测）",
            "",
            "/data/local/tmp/minharness/bin/llama-server",
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI
        );
        final EditText modelsDirEt = UiSheets.addDarkField(
            activity, body,
            ".gguf 模型目录（留空使用 <data_dir>/models）",
            "",
            "/data/local/tmp/minharness/models",
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI
        );
        final EditText selectedModelEt = UiSheets.addDarkField(
            activity, body,
            "当前选用模型（相对路径，须为 .gguf）",
            "",
            "qwen2.5-3b-instruct-q4_k_m.gguf",
            InputType.TYPE_CLASS_TEXT
        );
        final EditText hostEt = UiSheets.addDarkField(
            activity, body,
            "监听地址（默认仅回环 127.0.0.1）",
            "127.0.0.1",
            "127.0.0.1 或 ::1",
            InputType.TYPE_CLASS_TEXT
        );
        final EditText portEt = UiSheets.addDarkField(
            activity, body,
            "端口（1024–65535）",
            "8080",
            "8080",
            InputType.TYPE_CLASS_NUMBER
        );
        final EditText ctxEt = UiSheets.addDarkField(
            activity, body,
            "上下文长度 ctx_size（512–131072）",
            "4096",
            "4096",
            InputType.TYPE_CLASS_NUMBER
        );
        final EditText threadsEt = UiSheets.addDarkField(
            activity, body,
            "CPU 线程数 threads（0=默认，最大 64）",
            "4",
            "4",
            InputType.TYPE_CLASS_NUMBER
        );
        final EditText nglEt = UiSheets.addDarkField(
            activity, body,
            "GPU 卸载层数 gpu_layers（0–256）",
            "0",
            "0",
            InputType.TYPE_CLASS_NUMBER
        );
        final EditText batchEt = UiSheets.addDarkField(
            activity, body,
            "Prompt 批大小 batch_size（64–4096）",
            "512",
            "512",
            InputType.TYPE_CLASS_NUMBER
        );
        final EditText extraArgsEt = UiSheets.addDarkField(
            activity, body,
            "安全扩展参数（仅白名单，空格分隔，禁 shell）",
            "",
            "如 --flash-attn --mlock --temp=0.7",
            InputType.TYPE_CLASS_TEXT
        );
        final EditText apiKeyEt = UiSheets.addDarkField(
            activity, body,
            "可选 API Key（经 LLAMA_API_KEY 注入，留空保持不变）",
            "",
            "留空免密或保持现有密钥",
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD
        );

        final boolean[] flags = {true, false}; // [autoSync, allowNonLoopback]
        final UiSheets.ToggleRowHolder autoSyncRow = UiSheets.makeToggleRow(
            activity,
            "自动同步到 local_fallback 兜底端点",
            "仅在严格回环地址时自动将离线兜底指向本机引擎",
            flags[0]
        );
        autoSyncRow.row.setOnClickListener(v -> {
            flags[0] = !flags[0];
            autoSyncRow.setChecked(flags[0]);
        });
        UiSheets.addWithTopMargin(body, autoSyncRow.row, 8);

        final UiSheets.ToggleRowHolder nonLoopbackRow = UiSheets.makeToggleRow(
            activity,
            "显式允许非回环地址绑定",
            "默认关闭以确保仅本机可访问；谨慎开启",
            flags[1]
        );
        nonLoopbackRow.row.setOnClickListener(v -> {
            flags[1] = !flags[1];
            nonLoopbackRow.setChecked(flags[1]);
        });
        UiSheets.addWithTopMargin(body, nonLoopbackRow.row, 8);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 8);

        TextView saveBtn = UiSheets.makePrimaryAction(activity, "保存本地引擎配置");
        UiSheets.addWithTopMargin(host.sheet, saveBtn, 12);

        final boolean[] formLoaded = {false};
        final Runnable[] reloadRef = new Runnable[1];
        reloadRef[0] = () -> io.execute(() -> {
            try {
                JSONObject stResp = HarnessApi.getLocalLlmStatus();
                JSONObject modelsResp = HarnessApi.listLocalLlmModels();
                final JSONObject st = stResp.optJSONObject("status");
                activity.runOnUiThread(() -> {
                    if (st != null) {
                        updateStatusBanner(activity, statusBanner, st);
                        String hint = optStr(st, "install_hint", "");
                        if (!hint.isEmpty()) hintTv.setText(hint);
                        boolean running = st.optBoolean("running", false);
                        startBtn.setAlpha(running ? 0.5f : 1f);
                        stopBtn.setAlpha(running ? 1f : 0.5f);
                        if (!formLoaded[0]) {
                            JSONObject cfg = st.optJSONObject("config");
                            if (cfg != null) {
                                fillForm(cfg, binEt, modelsDirEt, selectedModelEt, hostEt, portEt,
                                    ctxEt, threadsEt, nglEt, batchEt, extraArgsEt, apiKeyEt,
                                    flags, autoSyncRow, nonLoopbackRow);
                                formLoaded[0] = true;
                            }
                        }
                    } else {
                        statusBanner.setText("读取失败: " + optStr(stResp, "error", "unknown"));
                        statusBanner.setTextColor(Theme.RED);
                    }
                    renderModelsList(activity, io, toastCb, modelsContainer, modelsResp, selectedModelEt, reloadRef[0]);
                });
            } catch (Exception e) {
                activity.runOnUiThread(() -> {
                    statusBanner.setText("读取本地引擎状态失败: " + e.getMessage());
                    statusBanner.setTextColor(Theme.RED);
                });
            }
        });

        refreshBtn.setOnClickListener(v -> {
            formLoaded[0] = false;
            reloadRef[0].run();
        });

        probeBtn.setOnClickListener(v -> io.execute(() -> {
            try {
                JSONObject r = HarnessApi.probeLocalLlm(true);
                JSONObject h = r.optJSONObject("health");
                final String msg;
                if (r.optBoolean("ok", false) && h != null) {
                    if (h.optBoolean("healthy", false)) {
                        msg = "探针连通 (" + h.optLong("latency_ms", 0) + "ms)：" + optStr(h, "endpoint_url", "");
                    } else {
                        msg = "探针未连通：" + optStr(h, "error", "unavailable");
                    }
                } else {
                    msg = "探针失败：" + optStr(r, "error", "unknown");
                }
                activity.runOnUiThread(() -> notifyToast(toastCb, msg));
                reloadRef[0].run();
            } catch (Exception e) {
                activity.runOnUiThread(() -> notifyToast(toastCb, "探针异常: " + e.getMessage()));
            }
        }));

        startBtn.setOnClickListener(v -> {
            String model = textOf(selectedModelEt);
            io.execute(() -> {
                try {
                    JSONObject r = HarnessApi.startLocalLlm(model.isEmpty() ? null : model);
                    boolean ok = r.optBoolean("ok", false);
                    JSONObject st = r.optJSONObject("status");
                    String msg = ok
                        ? ("已启动本地引擎 PID " + (st != null ? st.optLong("pid", 0) : 0))
                        : ("启动失败: " + optStr(r, "error", "unknown"));
                    activity.runOnUiThread(() -> notifyToast(toastCb, msg));
                    reloadRef[0].run();
                } catch (Exception e) {
                    activity.runOnUiThread(() -> notifyToast(toastCb, "启动异常: " + e.getMessage()));
                }
            });
        });

        stopBtn.setOnClickListener(v -> io.execute(() -> {
            try {
                JSONObject r = HarnessApi.stopLocalLlm();
                boolean ok = r.optBoolean("ok", false);
                String msg = ok
                    ? (r.optBoolean("stopped", false) ? "已停止本地引擎" : "当前未运行受管本地引擎")
                    : ("停止失败: " + optStr(r, "error", "unknown"));
                activity.runOnUiThread(() -> notifyToast(toastCb, msg));
                reloadRef[0].run();
            } catch (Exception e) {
                activity.runOnUiThread(() -> notifyToast(toastCb, "停止异常: " + e.getMessage()));
            }
        }));

        logsBtn.setOnClickListener(v -> io.execute(() -> {
            try {
                JSONObject r = HarnessApi.getLocalLlmLogs(8192);
                String content = r.optBoolean("ok", false)
                    ? optStr(r, "log", "(暂无日志输出)")
                    : ("读取失败: " + optStr(r, "error", "unknown"));
                if (content.trim().isEmpty()) content = "(暂无日志输出)";
                final String finalLog = content;
                activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "本地推理引擎日志", finalLog));
            } catch (Exception e) {
                activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "本地推理引擎日志", "读取异常: " + e.getMessage()));
            }
        }));

        saveBtn.setOnClickListener(v -> {
            JSONObject req = new JSONObject();
            try {
                req.put("binary_path", textOf(binEt));
                req.put("models_dir", textOf(modelsDirEt));
                req.put("selected_model", textOf(selectedModelEt));
                String h = textOf(hostEt);
                req.put("host", h.isEmpty() ? "127.0.0.1" : h);
                req.put("port", parseIntOr(textOf(portEt), 8080));
                req.put("ctx_size", parseIntOr(textOf(ctxEt), 4096));
                req.put("threads", parseIntOr(textOf(threadsEt), 4));
                req.put("gpu_layers", parseIntOr(textOf(nglEt), 0));
                req.put("batch_size", parseIntOr(textOf(batchEt), 512));
                JSONArray extra = new JSONArray();
                String rawExtra = textOf(extraArgsEt);
                if (!rawExtra.isEmpty()) {
                    for (String tok : rawExtra.split("\\s+")) {
                        String t = tok.trim();
                        if (!t.isEmpty()) extra.put(t);
                    }
                }
                req.put("extra_args", extra);
                String key = textOf(apiKeyEt);
                if (!key.isEmpty()) {
                    req.put("api_key", key);
                }
                req.put("auto_sync_fallback", flags[0]);
                req.put("allow_non_loopback", flags[1]);
            } catch (Exception e) {
                notifyToast(toastCb, "参数无效: " + e.getMessage());
                return;
            }
            io.execute(() -> {
                try {
                    JSONObject r = HarnessApi.saveLocalLlmConfig(req);
                    boolean ok = r.optBoolean("ok", false);
                    activity.runOnUiThread(() -> {
                        if (ok) {
                            apiKeyEt.setText("");
                            notifyToast(toastCb, "已保存本地引擎配置");
                        } else {
                            notifyToast(toastCb, "保存失败: " + optStr(r, "error", "unknown"));
                        }
                    });
                    if (ok) {
                        formLoaded[0] = false;
                        reloadRef[0].run();
                    }
                } catch (Exception e) {
                    activity.runOnUiThread(() -> notifyToast(toastCb, "保存异常: " + e.getMessage()));
                }
            });
        });

        host.show();
        reloadRef[0].run();
    }

    private static void fillForm(
        JSONObject cfg,
        EditText binEt,
        EditText modelsDirEt,
        EditText selectedModelEt,
        EditText hostEt,
        EditText portEt,
        EditText ctxEt,
        EditText threadsEt,
        EditText nglEt,
        EditText batchEt,
        EditText extraArgsEt,
        EditText apiKeyEt,
        boolean[] flags,
        UiSheets.ToggleRowHolder autoSyncRow,
        UiSheets.ToggleRowHolder nonLoopbackRow
    ) {
        binEt.setText(optStr(cfg, "binary_path", ""));
        modelsDirEt.setText(optStr(cfg, "models_dir", ""));
        selectedModelEt.setText(optStr(cfg, "selected_model", ""));
        hostEt.setText(optStr(cfg, "host", "127.0.0.1"));
        portEt.setText(String.valueOf(cfg.optInt("port", 8080)));
        ctxEt.setText(String.valueOf(cfg.optInt("ctx_size", 4096)));
        threadsEt.setText(String.valueOf(cfg.optInt("threads", 4)));
        nglEt.setText(String.valueOf(cfg.optInt("gpu_layers", 0)));
        batchEt.setText(String.valueOf(cfg.optInt("batch_size", 512)));
        JSONArray extra = cfg.optJSONArray("extra_args");
        StringBuilder sb = new StringBuilder();
        if (extra != null) {
            for (int i = 0; i < extra.length(); i++) {
                String tok = extra.optString(i, "").trim();
                if (!tok.isEmpty()) {
                    if (sb.length() > 0) sb.append(' ');
                    sb.append(tok);
                }
            }
        }
        extraArgsEt.setText(sb.toString());
        apiKeyEt.setText("");
        apiKeyEt.setHint(cfg.optBoolean("has_api_key", false)
            ? "已配置密钥（留空保持不变）"
            : "留空免密或输入 Bearer 密钥");
        flags[0] = cfg.optBoolean("auto_sync_fallback", true);
        flags[1] = cfg.optBoolean("allow_non_loopback", false);
        autoSyncRow.setChecked(flags[0]);
        nonLoopbackRow.setChecked(flags[1]);
    }

    private static void updateStatusBanner(Activity activity, TextView banner, JSONObject st) {
        boolean running = st.optBoolean("running", false);
        boolean binOk = st.optBoolean("binary_detected", false);
        String endpoint = optStr(st, "endpoint_url", "http://127.0.0.1:8080/v1");
        String activeModel = optStr(st, "active_model", "");
        if (activeModel.isEmpty()) {
            JSONObject cfg = st.optJSONObject("config");
            activeModel = optStr(cfg, "selected_model", "");
        }
        if (activeModel.isEmpty()) activeModel = "(未选择)";

        StringBuilder sb = new StringBuilder();
        sb.append(running ? ("状态：运行中 (PID " + st.optLong("pid", 0) + ")") : "状态：已停止");
        sb.append(" · ").append(endpoint).append('\n');
        sb.append("二进制：").append(binOk ? "已就绪" : "未检测到");
        String binPath = optStr(st, "binary_path", "");
        if (!binPath.isEmpty()) sb.append(" (").append(binPath).append(')');
        sb.append('\n');
        sb.append("模型：").append(activeModel)
            .append(" · 目录 ").append(st.optInt("models_count", 0)).append(" 个 .gguf");
        JSONObject health = st.optJSONObject("health");
        if (health != null) {
            sb.append("\n探针：").append(health.optBoolean("healthy", false)
                ? ("健康 (" + health.optLong("latency_ms", 0) + "ms)")
                : ("异常 (" + optStr(health, "error", "unavailable") + ")"));
        }
        String lastErr = optStr(st, "last_error", "");
        if (!lastErr.isEmpty()) {
            sb.append("\n错误：").append(lastErr);
        }
        banner.setText(sb.toString());
        banner.setTypeface(Typeface.DEFAULT);
        if (running) {
            banner.setBackground(Theme.rounded(activity, Theme.GREEN_BG, Theme.GREEN, 14));
            banner.setTextColor(Theme.GREEN);
        } else if (!binOk) {
            banner.setBackground(Theme.rounded(activity, Theme.AMBER_BG, Theme.AMBER, 14));
            banner.setTextColor(Theme.AMBER);
        } else {
            banner.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
            banner.setTextColor(Theme.TEXT_SOFT);
        }
    }

    private static void renderModelsList(
        Activity activity,
        ExecutorService io,
        ToastCallback toastCb,
        LinearLayout container,
        JSONObject modelsResp,
        EditText selectedModelEt,
        Runnable reload
    ) {
        container.removeAllViews();
        if (modelsResp == null || !modelsResp.optBoolean("ok", false)) {
            TextView tv = new TextView(activity);
            tv.setText("读取模型列表失败");
            tv.setTextColor(Theme.MUTED);
            tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            container.addView(tv);
            return;
        }
        JSONArray arr = modelsResp.optJSONArray("models");
        if (arr == null || arr.length() == 0) {
            TextView tv = new TextView(activity);
            int skipped = modelsResp.optInt("skipped_invalid", 0);
            String extra = skipped > 0 ? ("（已跳过 " + skipped + " 个软链/无效项）") : "";
            tv.setText("目录中暂无 .gguf 模型 " + extra + "\n" + optStr(modelsResp, "models_dir", ""));
            tv.setTextColor(Theme.MUTED);
            tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            tv.setLineSpacing(0f, 1.25f);
            container.addView(tv);
            return;
        }
        for (int i = 0; i < arr.length(); i++) {
            JSONObject m = arr.optJSONObject(i);
            if (m == null) continue;
            final String rel = m.optString("relative_path", "");
            boolean active = m.optBoolean("active", false);
            boolean magicOk = m.optBoolean("gguf_magic_ok", false);
            long sizeBytes = m.optLong("size_bytes", 0);
            String sub = formatBytes(sizeBytes)
                + (magicOk ? " · GGUF 头正常" : " · 文件头异常")
                + (active ? " · 运行中" : " · 点按选用 / 长按删除");
            View row = UiSheets.makeOptionRow(activity, rel, sub, active);
            row.setOnClickListener(v -> {
                selectedModelEt.setText(rel);
                notifyToast(toastCb, "已选中模型：" + rel);
            });
            if (!active) {
                row.setOnLongClickListener(v -> {
                    new AlertDialog.Builder(activity)
                        .setTitle("删除本地模型")
                        .setMessage("确认永久删除 " + rel + "？")
                        .setPositiveButton("删除", (d, w) -> io.execute(() -> {
                            try {
                                JSONObject res = HarnessApi.deleteLocalLlmModel(rel);
                                boolean ok = res.optBoolean("ok", false);
                                activity.runOnUiThread(() -> notifyToast(
                                    toastCb,
                                    ok ? ("已删除 " + rel) : ("删除失败: " + optStr(res, "error", "unknown"))
                                ));
                                if (ok) reload.run();
                            } catch (Exception e) {
                                activity.runOnUiThread(() -> notifyToast(toastCb, "删除异常: " + e.getMessage()));
                            }
                        }))
                        .setNegativeButton("取消", null)
                        .show();
                    return true;
                });
            }
            UiSheets.addWithTopMargin(container, row, 6);
        }
    }

    private static String formatBytes(long bytes) {
        if (bytes >= 1073741824L) {
            return String.format(Locale.US, "%.2f GiB", bytes / 1073741824.0);
        }
        if (bytes >= 1048576L) {
            return String.format(Locale.US, "%.1f MiB", bytes / 1048576.0);
        }
        if (bytes >= 1024L) {
            return String.format(Locale.US, "%.1f KiB", bytes / 1024.0);
        }
        return bytes + " B";
    }

    private static int parseIntOr(String raw, int fallback) {
        try {
            return Integer.parseInt(raw.trim());
        } catch (Exception ignored) {
            return fallback;
        }
    }

    private static String optStr(JSONObject o, String key, String fallback) {
        if (o == null || o.isNull(key)) return fallback;
        String v = o.optString(key, fallback);
        return v == null ? fallback : v;
    }

    private static String textOf(EditText et) {
        return et.getText() != null ? et.getText().toString().trim() : "";
    }

    private static void notifyToast(ToastCallback cb, String msg) {
        if (cb != null) cb.onToast(msg);
    }
}
