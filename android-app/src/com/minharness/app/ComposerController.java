package com.minharness.app;

import android.content.Context;
import android.graphics.Color;
import android.graphics.Typeface;
import android.text.Editable;
import android.text.TextWatcher;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.ArrayList;
import java.util.List;

/**
 * Bottom floating pill composer controller (+ attachment trigger, mode/thinking chips, send/stop button).
 */
final class ComposerController {
    interface Callbacks {
        void onPickAttachment();
        void onOpenModelMode();
        void onToggleVirtualDisplayPreview();
        void onSendText(String text);
        void onSteerText(String text);
        void onStopTask();
    }

    private final Context ctx;
    private final Callbacks callbacks;
    private final LinearLayout rootView;
    private final EditText composerInput;
    private final HorizontalScrollView attachmentScroll;
    private final LinearLayout attachmentRow;
    private final List<JSONObject> pendingAttachments = new ArrayList<>();
    private final TextView attachChip;
    private final TextView modeChip;
    private final TextView thinkingChip;
    private final TextView vdisplayChip;
    private final FrameLayout sendBtnCircle;
    private final ImageView sendBtnIcon;
    private boolean taskRunning = false;

    ComposerController(Context ctx, Callbacks callbacks) {
        this.ctx = ctx;
        this.callbacks = callbacks;

        rootView = new LinearLayout(ctx);
        rootView.setOrientation(LinearLayout.VERTICAL);
        rootView.setPadding(Theme.dp(ctx, 12), Theme.dp(ctx, 6), Theme.dp(ctx, 12), Theme.dp(ctx, 10));

        // Signature ChatGPT / Claude floating pill composer
        LinearLayout pill = new LinearLayout(ctx);
        pill.setOrientation(LinearLayout.VERTICAL);
        pill.setBackground(Theme.rounded(ctx, Theme.SURFACE, Theme.HAIRLINE, 26));
        pill.setPadding(Theme.dp(ctx, 16), Theme.dp(ctx, 10), Theme.dp(ctx, 10), Theme.dp(ctx, 8));

        attachmentScroll = new HorizontalScrollView(ctx);
        attachmentScroll.setHorizontalScrollBarEnabled(false);
        attachmentScroll.setVisibility(View.GONE);
        attachmentRow = new LinearLayout(ctx);
        attachmentRow.setOrientation(LinearLayout.HORIZONTAL);
        attachmentRow.setGravity(Gravity.CENTER_VERTICAL);
        attachmentScroll.addView(attachmentRow);
        LinearLayout.LayoutParams asLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        asLp.bottomMargin = Theme.dp(ctx, 6);
        pill.addView(attachmentScroll, asLp);

        composerInput = new EditText(ctx);
        composerInput.setHint("给 MinHarness 发消息，替你操作手机…");
        composerInput.setHintTextColor(Theme.MUTED);
        composerInput.setTextColor(Theme.TEXT);
        composerInput.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        composerInput.setBackground(null);
        composerInput.setMaxLines(4);
        composerInput.setPadding(0, Theme.dp(ctx, 4), Theme.dp(ctx, 6), Theme.dp(ctx, 8));
        composerInput.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int a, int b, int c) {}
            @Override public void onTextChanged(CharSequence s, int a, int b, int c) { updateSendButtonState(); }
            @Override public void afterTextChanged(Editable s) {}
        });
        pill.addView(composerInput);

        // Inner micro-toolbar inside the composer pill
        LinearLayout bar = new LinearLayout(ctx);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setGravity(Gravity.CENTER_VERTICAL);

        HorizontalScrollView chipScroll = new HorizontalScrollView(ctx);
        chipScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout chipRow = new LinearLayout(ctx);
        chipRow.setOrientation(LinearLayout.HORIZONTAL);
        chipRow.setGravity(Gravity.CENTER_VERTICAL);

        attachChip = new TextView(ctx);
        attachChip.setText("+");
        attachChip.setContentDescription("添加附件");
        attachChip.setGravity(Gravity.CENTER);
        attachChip.setTextSize(TypedValue.COMPLEX_UNIT_SP, 19);
        attachChip.setTypeface(Typeface.DEFAULT_BOLD);
        attachChip.setTextColor(Theme.TEXT);
        attachChip.setBackground(Theme.rounded(ctx, Theme.SURFACE_2, Theme.HAIRLINE, 99));
        attachChip.setPadding(0, 0, 0, Theme.dp(ctx, 1));
        attachChip.setOnClickListener(v -> callbacks.onPickAttachment());
        LinearLayout.LayoutParams atLp = new LinearLayout.LayoutParams(
            Theme.dp(ctx, 32), Theme.dp(ctx, 32)
        );
        atLp.rightMargin = Theme.dp(ctx, 6);
        chipRow.addView(attachChip, atLp);

        modeChip = Theme.pillChip(ctx, "安全模式", Theme.SURFACE_2, 0, Theme.TEXT_SOFT);
        modeChip.setOnClickListener(v -> callbacks.onOpenModelMode());
        chipRow.addView(modeChip);

        thinkingChip = Theme.pillChip(ctx, "思考:深", Theme.SURFACE_2, Theme.BRAND, Theme.BRAND);
        thinkingChip.setOnClickListener(v -> callbacks.onOpenModelMode());
        LinearLayout.LayoutParams tcLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        tcLp.leftMargin = Theme.dp(ctx, 6);
        chipRow.addView(thinkingChip, tcLp);

        vdisplayChip = Theme.pillChip(ctx, "虚拟屏小窗", Theme.SURFACE_2, 0, Theme.TEXT_SOFT);
        vdisplayChip.setVisibility(View.GONE);
        vdisplayChip.setOnClickListener(v -> callbacks.onToggleVirtualDisplayPreview());
        LinearLayout.LayoutParams vdLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        vdLp.leftMargin = Theme.dp(ctx, 6);
        chipRow.addView(vdisplayChip, vdLp);

        chipScroll.addView(chipRow);
        LinearLayout.LayoutParams csLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        csLp.rightMargin = Theme.dp(ctx, 8);
        bar.addView(chipScroll, csLp);

        // Iconic circular white Send / Stop button
        sendBtnCircle = new FrameLayout(ctx);
        sendBtnCircle.setBackground(Theme.circle(Theme.SURFACE_2));
        sendBtnIcon = new ImageView(ctx);
        sendBtnIcon.setImageResource(R.drawable.ic_send);
        int ip = Theme.dp(ctx, 7);
        sendBtnIcon.setPadding(ip, ip, ip, ip);
        sendBtnCircle.addView(sendBtnIcon, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT
        ));
        sendBtnCircle.setOnClickListener(v -> {
            String txt = composerInput.getText().toString().trim();
            if (taskRunning) {
                if (!txt.isEmpty()) {
                    composerInput.setText("");
                    callbacks.onSteerText(txt);
                } else {
                    callbacks.onStopTask();
                }
            } else {
                if (!txt.isEmpty() || !pendingAttachments.isEmpty()) {
                    String effectiveText = !txt.isEmpty() ? txt : "请分析附件内容";
                    composerInput.setText("");
                    callbacks.onSendText(effectiveText);
                }
            }
        });
        bar.addView(sendBtnCircle, new LinearLayout.LayoutParams(Theme.dp(ctx, 36), Theme.dp(ctx, 36)));

        pill.addView(bar);
        rootView.addView(pill);
    }

    View getView() {
        return rootView;
    }

    void setTaskRunning(boolean running) {
        this.taskRunning = running;
        if (composerInput != null) {
            composerInput.setHint(running ? "运行中可直接输入插话纠偏，或点停止…" : "给 MinHarness 发消息，替你操作手机…");
        }
        updateSendButtonState();
    }

    void updateSendButtonState() {
        boolean hasText = composerInput.getText() != null && !composerInput.getText().toString().trim().isEmpty();
        boolean canSend = hasText || !pendingAttachments.isEmpty();
        if (taskRunning) {
            if (hasText) {
                sendBtnCircle.setBackground(Theme.circle(Theme.BRAND));
                sendBtnIcon.setImageResource(R.drawable.ic_send);
                sendBtnIcon.setColorFilter(Color.WHITE);
                sendBtnIcon.setAlpha(1f);
            } else {
                sendBtnCircle.setBackground(Theme.circle(Theme.RED));
                sendBtnIcon.setImageResource(R.drawable.ic_stop);
                sendBtnIcon.setColorFilter(Color.WHITE);
                sendBtnIcon.setAlpha(1f);
            }
            return;
        }
        sendBtnCircle.setBackground(Theme.circle(canSend ? Theme.PRIMARY_BTN : Theme.SURFACE_2));
        sendBtnIcon.setImageResource(R.drawable.ic_send);
        if (canSend) {
            sendBtnIcon.setColorFilter(Theme.PRIMARY_BTN_TEXT);
            sendBtnIcon.setAlpha(1f);
        } else {
            sendBtnIcon.setColorFilter(Theme.MUTED);
            sendBtnIcon.setAlpha(0.8f);
        }
    }

    void addAttachment(JSONObject att) {
        if (att == null || pendingAttachments.size() >= 6) return;
        pendingAttachments.add(att);
        renderAttachmentChips();
        updateSendButtonState();
    }

    boolean hasAttachments() {
        return !pendingAttachments.isEmpty();
    }

    JSONArray consumeAttachments() {
        JSONArray out = new JSONArray();
        for (JSONObject o : pendingAttachments) {
            out.put(o);
        }
        pendingAttachments.clear();
        renderAttachmentChips();
        updateSendButtonState();
        return out;
    }

    void setInputText(String text) {
        if (composerInput != null) {
            composerInput.setText(text != null ? text : "");
            if (composerInput.getText() != null) {
                composerInput.setSelection(composerInput.getText().length());
            }
            updateSendButtonState();
        }
    }

    void focusInput() {
        if (composerInput == null) return;
        composerInput.requestFocus();
        composerInput.postDelayed(() -> {
            InputMethodManager imm = (InputMethodManager) ctx.getSystemService(Context.INPUT_METHOD_SERVICE);
            if (imm != null) {
                imm.showSoftInput(composerInput, InputMethodManager.SHOW_IMPLICIT);
            }
        }, 120);
    }

    private void renderAttachmentChips() {
        attachmentRow.removeAllViews();
        if (pendingAttachments.isEmpty()) {
            attachmentScroll.setVisibility(View.GONE);
            return;
        }
        attachmentScroll.setVisibility(View.VISIBLE);
        for (int i = 0; i < pendingAttachments.size(); i++) {
            final int idx = i;
            JSONObject att = pendingAttachments.get(i);
            TextView chip = Theme.pillChip(
                ctx,
                AttachmentHelper.formatChipLabel(att) + "  ×",
                Theme.SURFACE_2,
                Theme.BRAND,
                Theme.TEXT_SOFT
            );
            chip.setOnClickListener(v -> {
                if (idx >= 0 && idx < pendingAttachments.size()) {
                    pendingAttachments.remove(idx);
                    renderAttachmentChips();
                    updateSendButtonState();
                }
            });
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            if (i > 0) lp.leftMargin = Theme.dp(ctx, 6);
            attachmentRow.addView(chip, lp);
        }
    }

    void updateModeChip(String modeDisplay) {
        modeChip.setText(modeDisplay);
    }

    void updateThinkingChip(String label, boolean isOff) {
        if (thinkingChip != null) {
            thinkingChip.setText(label);
            thinkingChip.setTextColor(isOff ? Theme.MUTED : Theme.BRAND);
            thinkingChip.setBackground(Theme.rounded(
                ctx,
                isOff ? Theme.SURFACE_2 : Theme.GREEN_BG,
                isOff ? 0 : Theme.BRAND,
                99
            ));
        }
    }

    void updateVirtualDisplayChip(boolean vdisplayModeEnabled, boolean previewVisible) {
        if (vdisplayChip == null) return;
        if (!vdisplayModeEnabled && !previewVisible) {
            vdisplayChip.setVisibility(View.GONE);
            return;
        }
        vdisplayChip.setVisibility(View.VISIBLE);
        vdisplayChip.setText(previewVisible ? "小窗预览中" : "虚拟屏小窗");
        vdisplayChip.setTextColor(previewVisible ? Theme.BRAND : Theme.TEXT_SOFT);
        vdisplayChip.setBackground(Theme.rounded(
            ctx,
            previewVisible ? Theme.GREEN_BG : Theme.SURFACE_2,
            previewVisible ? Theme.BRAND : 0,
            99
        ));
    }
}
