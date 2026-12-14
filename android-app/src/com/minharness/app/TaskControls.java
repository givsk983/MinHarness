package com.minharness.app;

import android.app.AlertDialog;
import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.view.View;
import android.view.WindowManager;
import android.widget.TextView;
import android.widget.Toast;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.concurrent.Executor;
import java.util.function.Consumer;

final class TaskControls {
    final TaskSelection selection = new TaskSelection();
    private final Handler ui = new Handler(Looper.getMainLooper());
    private final Executor io;
    private final Runnable refresh;
    private final Consumer<String> report;
    private TextView chip;
    private boolean closed;
    private String virtualTask;
    private AlertDialog dialog;

    TaskControls(Executor io, Runnable refresh, Consumer<String> report) {
        this.io = io;
        this.refresh = refresh;
        this.report = report;
    }

    TextView build(Context context, boolean overlay, Consumer<String> switchTo) {
        chip = Theme.pillChip(context, "", Theme.SURFACE_2, 0, Theme.TEXT);
        chip.setSingleLine(true);
        chip.setOnClickListener(v -> {
            if (overlay && !Settings.canDrawOverlays(context)) return;
            ArrayList<String> ids = new ArrayList<>(selection.tasks.keySet());
            String[] labels = new String[ids.size() + 1];
            for (int i = 0; i < ids.size(); i++) {
                String id = ids.get(i);
                labels[i] = selection.tasks.get(id) + "\n" + id;
            }
            labels[ids.size()] = "全部急停";
            show(context, overlay, new AlertDialog.Builder(context)
                .setTitle("选择运行任务")
                .setItems(labels, (d, i) -> {
                    if (i == ids.size()) {
                        show(context, overlay, new AlertDialog.Builder(context)
                            .setMessage("停止全部正在运行的任务？")
                            .setPositiveButton("全部急停", (confirm, which) -> stopAll())
                            .setNegativeButton("取消", null).create());
                    } else if (selection.tasks.containsKey(ids.get(i))) {
                        switchTo.accept(ids.get(i));
                    } else {
                        report.accept("任务已结束，请重新选择");
                        refresh.run();
                    }
                }).create());
        });
        draw();
        return chip;
    }

    private void show(Context context, boolean overlay, AlertDialog next) {
        if (dialog != null) dialog.dismiss();
        dialog = next;
        if (overlay) dialog.getWindow().setType(WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY);
        try {
            dialog.show();
        } catch (WindowManager.BadTokenException | SecurityException e) {
            Toast.makeText(context, "请在主界面选择任务", Toast.LENGTH_SHORT).show();
        }
    }

    void close() {
        closed = true;
        ui.removeCallbacksAndMessages(null);
        if (dialog != null) dialog.dismiss();
        dialog = null;
    }

    void draw() {
        if (chip == null || closed) return;
        chip.setVisibility(selection.tasks.isEmpty() ? View.GONE : View.VISIBLE);
        String id = selection.target();
        chip.setText(id == null ? "选择任务 (" + selection.tasks.size() + ")"
            : "切换 · " + id.substring(Math.max(0, id.length() - 8)) + " · " + selection.tasks.get(id));
    }

    boolean restore(long ticket, JSONObject status) {
        Map<String, String> tasks = new LinkedHashMap<>();
        JSONArray list = status.optJSONArray("running_tasks");
        String virtualId = null;
        for (int i = 0; list != null && i < list.length(); i++) {
            JSONObject item = list.optJSONObject(i);
            if (item == null) continue;
            String id = item.optString("session_id");
            tasks.put(id, item.optString("task"));
            if ("virtual_display".equals(item.optString("gui_lane"))) virtualId = id;
        }
        if (closed || !selection.restore(ticket, tasks)) return false;
        virtualTask = virtualId;
        draw();
        return true;
    }

    JSONObject approval(JSONObject status) {
        JSONArray list = status.optJSONArray("pending_approvals");
        for (int i = 0; list != null && i < list.length(); i++) {
            JSONObject item = list.optJSONObject(i);
            if (item != null && selection.accepts(item.optString("session_id"))) return item;
        }
        return null;
    }

    boolean accepts(JSONObject event) {
        if (closed) return false;
        String sid = event.optString("session_id");
        String type = event.optString("type");
        boolean selected = selection.accepts(sid);
        if ("session_started".equals(type) || "turn_started".equals(type)) {
            selection.starting(sid);
            refresh.run();
        } else if ("session_finished".equals(type)) {
            selection.finish(sid);
            draw();
            ui.postDelayed(() -> { if (!closed) refresh.run(); }, 250);
        }
        return selected;
    }

    String terminal(JSONObject event, boolean replay) {
        String state = "user_steered".equals(event.optString("type")) ? "已应用" : "未送达";
        String id = event.optString("steer_id", "");
        return replay ? "插话" + state + " · " + id
            : selection.receipt(event.optString("session_id"), id, state);
    }

    private String requireTarget() {
        String sid = selection.target();
        if (sid == null) {
            report.accept("请先选择运行任务");
            if (chip != null && chip.isShown()) chip.performClick();
            refresh.run();
        }
        return sid;
    }

    boolean steer(String text) {
        String sid = requireTarget();
        if (sid == null || text.trim().isEmpty()) return false;
        io.execute(() -> {
            try {
                JSONObject response = HarnessApi.steerTask(sid, text.trim());
                ui.post(() -> {
                    if (closed || !selection.accepts(sid)) return;
                    if (sid.equals(response.optString("session_id")) && "queued".equals(response.optString("status"))) {
                        String msg = selection.receipt(sid, response.optString("steer_id"), "已排队");
                        if (msg != null) report.accept(msg);
                    } else {
                        report.accept("插话未送达");
                        refresh.run();
                    }
                });
            } catch (Exception e) {
                ui.post(() -> {
                    if (closed) return;
                    if (selection.accepts(sid)) report.accept("插话结果未知，请核对轨迹");
                    refresh.run();
                });
            }
        });
        return true;
    }

    void stopPreview() {
        if (selection.accepts(virtualTask)) stop(virtualTask);
        else report.accept("请在悬浮窗选择虚拟屏任务");
    }

    void stop() {
        String id = requireTarget();
        if (id != null) stop(id);
    }

    void stop(String id) {
        if (!selection.accepts(id)) {
            report.accept("任务已变化，请重新选择");
            refresh.run();
            return;
        }
        sendStop(id, false);
    }

    private void stopAll() { sendStop(null, true); }

    private void sendStop(String id, boolean all) {
        io.execute(() -> {
            String result;
            try {
                JSONObject r = all ? HarnessApi.stopAllTasks() : HarnessApi.stopTask(id);
                result = r.optBoolean("stopped") ? (all ? "已请求全部停止" : "已请求停止") : "任务已结束";
            } catch (Exception e) {
                result = "停止结果未知，请检查运行列表";
            }
            String message = result;
            ui.post(() -> {
                if (closed) return;
                if (all || selection.accepts(id)) report.accept(message);
                refresh.run();
            });
        });
    }
}
