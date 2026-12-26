package com.minharness.app;

import android.content.Context;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;
import org.json.JSONObject;

/**
 * Pure approval risk styling, step formatting, and event-to-copy mapping for
 * {@link FloatingControlService}.
 */
final class OverlayEventFormatter {
    private OverlayEventFormatter() {}

    static final class StatusSpec {
        final boolean running;
        final String fullLabel;
        final String leftTag;
        final String rightDetail;
        final String shortChip;
        final String notifTitle;
        final String notifDetail;

        StatusSpec(
            boolean running,
            String fullLabel,
            String leftTag,
            String rightDetail,
            String shortChip,
            String notifTitle,
            String notifDetail
        ) {
            this.running = running;
            this.fullLabel = fullLabel;
            this.leftTag = leftTag;
            this.rightDetail = rightDetail;
            this.shortChip = shortChip;
            this.notifTitle = notifTitle;
            this.notifDetail = notifDetail;
        }
    }

    static StatusSpec idle() {
        return new StatusSpec(
            false, "MinHarness", "就绪", "", "AI",
            "MinHarness 悬浮助手", "点击返回对话 · 连按 3 次音量下键物理急停"
        );
    }

    static StatusSpec offline() {
        return new StatusSpec(
            false, "引擎离线", "已离线", "等待重连", "已离线",
            "MinHarness · 引擎离线", "正在等待本机 Rust 引擎重连…"
        );
    }

    static StatusSpec chooseTask() {
        return new StatusSpec(
            true, "选择任务", "选择任务", "", "待选择",
            "MinHarness · 选择任务", "请展开悬浮窗或在主界面选择任务"
        );
    }

    static StatusSpec sessionSwitched(String taskText) {
        return new StatusSpec(
            true, "执行中…", "执行中", "", "运行中",
            "MinHarness · 执行中", taskText
        );
    }

    static StatusSpec runningRestored(int currentStep) {
        return new StatusSpec(
            true,
            "执行中…",
            currentStep > 0 ? ("第 " + currentStep + " 步") : "执行中",
            "运行中",
            currentStep > 0 ? ("第" + currentStep + "步") : "执行中",
            "MinHarness · 执行中",
            "正在后台运行任务…"
        );
    }

    static StatusSpec afterApprovalDecision(int currentStep, boolean approved, boolean scopeAllow) {
        return new StatusSpec(
            true,
            "执行中…",
            currentStep > 0 ? ("第 " + currentStep + " 步") : "执行中",
            approved ? (scopeAllow ? "同类免确认" : "已批准") : "已取消",
            currentStep > 0 ? ("第" + currentStep + "步") : "执行中",
            "MinHarness · 执行中",
            approved ? (scopeAllow ? "已放行本轮同类操作，继续执行" : "已批准继续执行") : "已取消操作"
        );
    }

    static StatusSpec approvalResolved(int currentStep) {
        return new StatusSpec(
            true,
            "执行中…",
            currentStep > 0 ? ("第 " + currentStep + " 步") : "执行中",
            "继续执行",
            currentStep > 0 ? ("第" + currentStep + "步") : "执行中",
            "MinHarness · 执行中",
            "人工确认完成，继续执行…"
        );
    }

    static StatusSpec sessionStarted(String task) {
        return new StatusSpec(
            true, "正在思考…", "思考中", truncateLabel(task, "准备中"), "思考中",
            "MinHarness · 任务开始", task.isEmpty() ? "正在思考并感知屏幕…" : task
        );
    }

    static StatusSpec turnStarted(String task) {
        return new StatusSpec(
            true, "正在思考…", "思考中", truncateLabel(task, "追问中"), "思考中",
            "MinHarness · 继续对话", task.isEmpty() ? "正在处理新指令…" : task
        );
    }

    static StatusSpec stepObserved(int step, String pkg) {
        String app = ChatActionFormatter.shortAppLabel(pkg);
        return new StatusSpec(
            true,
            "第 " + step + " 步 · " + app,
            "第 " + step + " 步",
            app,
            "第" + step + "步",
            "MinHarness · 第 " + step + " 步",
            "正在观察「" + app + "」界面"
        );
    }

    static StatusSpec actionResponded(int currentStep, String lastHuman) {
        String leftTag = currentStep > 0 ? ("第 " + currentStep + " 步") : "执行中";
        String chip = currentStep > 0 ? ("第" + currentStep + "步") : "执行中";
        return new StatusSpec(
            true, lastHuman, leftTag, lastHuman, chip,
            "MinHarness · 第 " + Math.max(1, currentStep) + " 步", lastHuman
        );
    }

    static StatusSpec todoUpdated(int todoCompleted, int todoTotal, String todoActiveTitle) {
        String chip = todoTotal > 0 ? (todoCompleted + "/" + todoTotal) : "推进中";
        String label = todoTotal > 0 ? ("清单 " + chip) : "执行清单";
        String right = todoActiveTitle.isEmpty() ? label : truncateLabel(todoActiveTitle, chip);
        String detail = todoActiveTitle.isEmpty() ? ("任务清单进度 " + chip) : todoActiveTitle;
        return new StatusSpec(
            true, label, chip, right, chip, "MinHarness · " + label, detail
        );
    }

    static StatusSpec maxStepsReached(String pausedNoticeText) {
        return new StatusSpec(
            false, "已达步数上限", "已暂停", "点此继续", "已暂停",
            "MinHarness · 已达步数上限", pausedNoticeText
        );
    }

    static StatusSpec finishedSuccess(String summary) {
        return new StatusSpec(
            false, "已完成", "已完成", "点击查看", "已完成",
            "MinHarness · 已完成", summary.isEmpty() ? "任务已完成 · 点击返回对话" : summary
        );
    }

    static StatusSpec finishedOther(String humanFinish) {
        return new StatusSpec(
            false, "MinHarness", "就绪", "", "AI",
            "MinHarness 悬浮助手", humanFinish.isEmpty() ? "任务已结束 · 点击返回对话" : humanFinish
        );
    }

    static String approvalFullLabel(String risk) {
        String r = risk == null ? "" : risk.toLowerCase();
        return "low".equals(r) ? "只读确认" : "需要确认";
    }

    static String approvalRightLabel(String risk) {
        String r = risk == null ? "" : risk.toLowerCase();
        return "low".equals(r) ? "只读确认" : ("critical".equals(r) ? "高危确认" : "点击查看");
    }

    static String formatApprovalNotifTitle(String full, int step) {
        return "MinHarness · " + full + " (第 " + step + " 步)";
    }

    static String formatApprovalNotifDetail(String reason) {
        return (reason != null && !reason.trim().isEmpty())
            ? reason.trim()
            : "请在悬浮窗或主界面确认操作";
    }

    static void applyApprovalRiskStyle(
        Context ctx,
        LinearLayout approvalBox,
        TextView approvalRiskPill,
        String risk
    ) {
        if (approvalBox == null || approvalRiskPill == null) return;
        String r = risk == null ? "" : risk.toLowerCase();
        if ("low".equals(r)) {
            approvalBox.setBackground(Theme.rounded(ctx, Theme.GREEN_BG, Theme.GREEN, 16));
            approvalRiskPill.setText("低危 · 只读探测");
            approvalRiskPill.setTextColor(Theme.GREEN);
            approvalRiskPill.setBackground(Theme.rounded(ctx, Theme.SURFACE, Theme.GREEN, 99));
            approvalRiskPill.setVisibility(View.VISIBLE);
        } else if ("critical".equals(r)) {
            approvalBox.setBackground(Theme.rounded(ctx, Theme.RED_BG, Theme.RED, 16));
            approvalRiskPill.setText("极高危 · 需仔细核对");
            approvalRiskPill.setTextColor(Theme.RED);
            approvalRiskPill.setBackground(Theme.rounded(ctx, Theme.SURFACE, Theme.RED, 99));
            approvalRiskPill.setVisibility(View.VISIBLE);
        } else if ("high".equals(r)) {
            approvalBox.setBackground(Theme.rounded(ctx, Theme.AMBER_BG, Theme.AMBER, 16));
            approvalRiskPill.setText("高危 · 需确认");
            approvalRiskPill.setTextColor(Theme.AMBER);
            approvalRiskPill.setBackground(Theme.rounded(ctx, Theme.SURFACE, Theme.AMBER, 99));
            approvalRiskPill.setVisibility(View.VISIBLE);
        } else if ("medium".equals(r)) {
            approvalBox.setBackground(Theme.rounded(ctx, Theme.AMBER_BG, Theme.AMBER, 16));
            approvalRiskPill.setText("中危 · 需确认");
            approvalRiskPill.setTextColor(Theme.AMBER);
            approvalRiskPill.setBackground(Theme.rounded(ctx, Theme.SURFACE, Theme.AMBER, 99));
            approvalRiskPill.setVisibility(View.VISIBLE);
        } else {
            approvalBox.setBackground(Theme.rounded(ctx, Theme.AMBER_BG, Theme.AMBER, 16));
            approvalRiskPill.setVisibility(View.GONE);
        }
    }

    static int resolveDotColor(
        boolean hasApproval,
        String approvalRisk,
        boolean paused,
        boolean engineOnline,
        boolean taskRunning
    ) {
        if (hasApproval) {
            String r = approvalRisk == null ? "" : approvalRisk.toLowerCase();
            return "low".equals(r) ? Theme.GREEN : ("critical".equals(r) ? Theme.RED : Theme.AMBER);
        }
        if (paused) return Theme.AMBER;
        if (!engineOnline && !taskRunning) return Theme.RED;
        if (taskRunning) return Theme.ACCENT;
        return Theme.GREEN;
    }

    static String formatStepLine(String line) {
        if (line.length() > 64) line = line.substring(0, 63) + "…";
        return "• " + line;
    }

    static String formatTodoStep(int todoCompleted, int todoTotal, String todoActiveTitle) {
        return "清单 " + todoCompleted + "/" + todoTotal
            + (todoActiveTitle.isEmpty() ? "" : (" · " + todoActiveTitle));
    }

    static String formatActionHuman(String name, String argsJson) {
        return ChatActionFormatter.formatActionHuman(name, argsJson);
    }

    static String formatApprovalDetailToggle(boolean expanded, int length) {
        return expanded
            ? "收起命令 ▲"
            : ("展开完整命令（共 " + length + " 字）▼");
    }

    static String truncateLabel(String raw, String fallback) {
        if (raw == null) return fallback;
        String t = raw.trim();
        if (t.isEmpty()) return fallback;
        return t.length() > 14 ? (t.substring(0, 13) + "…") : t;
    }

    static String formatApprovalPreview(JSONObject actionObj) {
        return ChatActionFormatter.formatApprovalActionPreview(actionObj);
    }

    static String formatMaxStepsNotice(String summary, int totalSteps) {
        return ChatActionFormatter.formatMaxStepsNotice(summary, totalSteps);
    }

    static String formatStatusErrorNotice(String status, String summary) {
        return ChatActionFormatter.formatStatusErrorNotice(status, summary);
    }
}
