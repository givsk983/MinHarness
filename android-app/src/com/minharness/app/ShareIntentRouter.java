package com.minharness.app;

import android.app.Activity;
import android.content.ClipData;
import android.content.Intent;
import android.net.Uri;
import android.util.TypedValue;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;

/**
 * Handles Android system share intents (ACTION_SEND, ACTION_SEND_MULTIPLE) and
 * text selection menu intents (ACTION_PROCESS_TEXT) with one-tap prompt routing.
 */
final class ShareIntentRouter {
    interface Callbacks {
        void onRunShareTask(String prompt, JSONArray attachments, boolean preferAssistantProfile);
        void onFillComposer(String text, JSONArray attachments);
        void onToast(String msg);
    }

    private ShareIntentRouter() {}

    static boolean isShareOrProcessIntent(Intent intent) {
        if (intent == null) return false;
        String act = intent.getAction();
        return Intent.ACTION_SEND.equals(act)
            || Intent.ACTION_SEND_MULTIPLE.equals(act)
            || Intent.ACTION_PROCESS_TEXT.equals(act);
    }

    static void handleIncoming(Activity act, Intent intent, ExecutorService io, Callbacks cb) {
        if (!isShareOrProcessIntent(intent)) return;
        final String action = intent.getAction();
        final String subject = intent.getStringExtra(Intent.EXTRA_SUBJECT);
        String rawText = null;
        if (Intent.ACTION_PROCESS_TEXT.equals(action)) {
            CharSequence cs = intent.getCharSequenceExtra(Intent.EXTRA_PROCESS_TEXT);
            if (cs != null) rawText = cs.toString();
        } else {
            CharSequence cs = intent.getCharSequenceExtra(Intent.EXTRA_TEXT);
            if (cs != null) {
                rawText = cs.toString();
            } else {
                rawText = intent.getStringExtra(Intent.EXTRA_TEXT);
            }
        }
        final String sharedText = buildCombinedSharedText(subject, rawText);

        final List<Uri> uris = new ArrayList<>();
        if (Intent.ACTION_SEND.equals(action)) {
            @SuppressWarnings("deprecation")
            Uri single = intent.getParcelableExtra(Intent.EXTRA_STREAM);
            if (single != null) uris.add(single);
        } else if (Intent.ACTION_SEND_MULTIPLE.equals(action)) {
            @SuppressWarnings("deprecation")
            ArrayList<Uri> multi = intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
            if (multi != null) uris.addAll(multi);
        }
        if (uris.isEmpty() && intent.getClipData() != null) {
            ClipData clip = intent.getClipData();
            for (int i = 0; i < clip.getItemCount(); i++) {
                Uri u = clip.getItemAt(i).getUri();
                if (u != null) uris.add(u);
            }
        }

        if (sharedText.isEmpty() && uris.isEmpty()) {
            return;
        }

        io.execute(() -> {
            JSONArray atts = new JSONArray();
            for (Uri u : uris) {
                if (atts.length() >= 6) break;
                JSONObject att = AttachmentHelper.fromUri(act, u);
                if (att != null) atts.put(att);
            }
            if (!uris.isEmpty() && atts.length() == 0 && sharedText.isEmpty()) {
                act.runOnUiThread(() -> cb.onToast("无法读取分享的文件（仅支持常见图片与文本/代码/日志）"));
                return;
            }
            act.runOnUiThread(() -> showShareRouterSheet(act, sharedText, atts, cb));
        });
    }

    private static String buildCombinedSharedText(String subject, String body) {
        String s = subject != null ? subject.trim() : "";
        String b = body != null ? body.trim() : "";
        if (!s.isEmpty() && !b.isEmpty() && !b.contains(s)) {
            return s + "\n" + b;
        }
        return !b.isEmpty() ? b : s;
    }

    private static void showShareRouterSheet(
        Activity act,
        String sharedText,
        JSONArray attachments,
        Callbacks cb
    ) {
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(act);
        UiSheets.addHandle(act, host.sheet);
        UiSheets.addSheetTitle(act, host.sheet, "已接收系统分享 / 划词内容");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(act);
        LinearLayout body = new LinearLayout(act);
        body.setOrientation(LinearLayout.VERTICAL);

        StringBuilder preview = new StringBuilder();
        if (attachments != null && attachments.length() > 0) {
            preview.append("附件 (").append(attachments.length()).append(")：");
            for (int i = 0; i < attachments.length(); i++) {
                if (i > 0) preview.append(" · ");
                preview.append(AttachmentHelper.formatChipLabel(attachments.optJSONObject(i)));
            }
            if (!sharedText.isEmpty()) preview.append("\n\n");
        }
        if (!sharedText.isEmpty()) {
            preview.append(sharedText.length() > 320 ? (sharedText.substring(0, 320) + "…") : sharedText);
        }

        TextView pv = new TextView(act);
        pv.setText(preview.toString());
        pv.setTextColor(Theme.TEXT_SOFT);
        pv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        pv.setLineSpacing(0f, 1.3f);
        pv.setBackground(Theme.rounded(act, Theme.SURFACE_2, Theme.HAIRLINE, 12));
        pv.setPadding(Theme.dp(act, 12), Theme.dp(act, 10), Theme.dp(act, 12), Theme.dp(act, 10));
        UiSheets.addWithTopMargin(body, pv, 8);

        boolean hasUrl = sharedText.contains("http://") || sharedText.contains("https://");
        View askRow = UiSheets.makeActionRow(
            act,
            "💬 直接提问 / 解答",
            hasUrl ? "自动联网抓取链接或解答当前内容（assistant 免抓屏档位）" : "结合分享的文字或图片立即向 AI 提问"
        );
        askRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            String prompt = sharedText.isEmpty()
                ? "请查看我分享的附件并帮我解答其中的核心信息"
                : ("请帮我分析或解答以下内容：\n\n" + sharedText);
            cb.onRunShareTask(prompt, attachments, true);
        });
        UiSheets.addWithTopMargin(body, askRow, 10);

        View sumRow = UiSheets.makeActionRow(
            act,
            "📝 总结核心要点",
            hasUrl ? "抓取网页正文并提炼结构化摘要" : "提炼关键结论与可执行要点"
        );
        sumRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            String prompt = sharedText.isEmpty()
                ? "请总结我分享的附件核心内容，条理清晰"
                : ("请帮我提炼并总结以下内容的核心要点（若包含网页链接请用 web_fetch 获取正文后总结）：\n\n" + sharedText);
            cb.onRunShareTask(prompt, attachments, true);
        });
        UiSheets.addWithTopMargin(body, sumRow, 8);

        View memRow = UiSheets.makeActionRow(
            act,
            "🧠 记入小本本（长期记忆）",
            "保存到 MinHarness 本地记忆库，后续任务自动检索回忆"
        );
        memRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            String prompt = sharedText.isEmpty()
                ? "请读取我分享的附件关键信息，并使用 memory_save 存入长期记忆后简要确认"
                : ("请将以下内容整理并调用 memory_save 长期记住，完成后简要确认：\n\n" + sharedText);
            cb.onRunShareTask(prompt, attachments, true);
        });
        UiSheets.addWithTopMargin(body, memRow, 8);

        View fillRow = UiSheets.makeActionRow(
            act,
            "✏️ 填入输入框继续补充",
            "带上分享文字和附件回到对话输入框，自己补充问题"
        );
        fillRow.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onFillComposer(sharedText, attachments);
        });
        UiSheets.addWithTopMargin(body, fillRow, 8);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 0);

        TextView cancelBtn = UiSheets.makeSecondaryAction(act, "取消");
        cancelBtn.setOnClickListener(v -> host.dialog.dismiss());
        UiSheets.addWithTopMargin(host.sheet, cancelBtn, 12);
        host.show();
    }
}
