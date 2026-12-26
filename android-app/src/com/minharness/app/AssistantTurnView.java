package com.minharness.app;

import android.app.Activity;
import android.graphics.Bitmap;
import android.graphics.Typeface;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.EditText;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.concurrent.ExecutorService;

/**
 * One ChatGPT/Claude-style Assistant turn:
 * - Minimal spark header
 * - Collapsible "Agent Steps / 思考轨迹" accordion pill
 * - Optional inline HITL approval card
 * - Spacious clean Markdown-like final response text
 */
final class AssistantTurnView {
    interface Host {
        void scrollToBottom(boolean delayed);
        boolean isTaskRunning();
        void onToast(String msg);
        void onSendActionCardPrompt(String prompt);
        void onContinuePausedSession(String sessionId, Integer overrideMaxSteps);
        void onOpenSkillCultivate(String sessionId);
    }

    private final Activity activity;
    private final ExecutorService io;
    private final Host host;

    final LinearLayout root;
    final View liveDot;
    final TextView accordionTitle;
    final TextView accordionArrow;
    final LinearLayout stepsContainer;
    final LinearLayout todoCard;
    final TextView todoHeader;
    final LinearLayout todoList;
    final HorizontalScrollView screenshotStrip;
    final LinearLayout screenshotRow;
    final LinearLayout approvalCard;
    final ImageView approvalShield;
    final TextView approvalTitle;
    final TextView approvalRiskPill;
    final TextView approvalText;
    final TextView approvalActionDetail;
    final TextView approvalExpandHint;
    final LinearLayout approvalOptionsBox;
    final EditText approvalNote;
    final TextView approvalScopeBtn;
    final TextView streamPreview;
    final TextView answerView;
    final LinearLayout actionCardsContainer;
    final LinearLayout continueCard;
    final TextView continueText;
    final TextView continueBtn;
    final TextView continueUnlimitedBtn;
    final TextView cultivateBtn;

    boolean stepsExpanded = false;
    String pendingReqId = null;
    String pendingFullReason = "";
    String pendingFullActionDetail = "";
    String pendingScopeKey = null;
    long promptTokens = 0;
    long cacheHitTokens = 0;
    int thumbCount = 0;
    final StringBuilder streamBuf = new StringBuilder();

    AssistantTurnView(Activity activity, ExecutorService io, Host host) {
        this.activity = activity;
        this.io = io;
        this.host = host;

        root = new LinearLayout(activity);
        root.setOrientation(LinearLayout.VERTICAL);

        // Subtle header: MinHarness brand mark + name
        LinearLayout head = new LinearLayout(activity);
        head.setOrientation(LinearLayout.HORIZONTAL);
        head.setGravity(Gravity.CENTER_VERTICAL);
        ImageView icon = new ImageView(activity);
        icon.setImageResource(Theme.brandIconRes());
        LinearLayout.LayoutParams iLp = new LinearLayout.LayoutParams(Theme.dp(activity, 16), Theme.dp(activity, 16));
        iLp.rightMargin = Theme.dp(activity, 7);
        head.addView(icon, iLp);

        TextView name = new TextView(activity);
        name.setText("MinHarness");
        name.setTextColor(Theme.MUTED);
        name.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        name.setTypeface(Typeface.DEFAULT_BOLD);
        head.addView(name);
        root.addView(head);

        // Collapsible Thinking/Steps Accordion Pill (Claude/Gemini style!)
        LinearLayout accHead = new LinearLayout(activity);
        accHead.setOrientation(LinearLayout.HORIZONTAL);
        accHead.setGravity(Gravity.CENTER_VERTICAL);
        accHead.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
        accHead.setPadding(Theme.dp(activity, 12), Theme.dp(activity, 9), Theme.dp(activity, 12), Theme.dp(activity, 9));

        liveDot = new View(activity);
        liveDot.setBackground(Theme.circle(Theme.ACCENT));
        LinearLayout.LayoutParams dlp = new LinearLayout.LayoutParams(Theme.dp(activity, 7), Theme.dp(activity, 7));
        dlp.rightMargin = Theme.dp(activity, 8);
        accHead.addView(liveDot, dlp);

        accordionTitle = new TextView(activity);
        accordionTitle.setText("正在准备…");
        accordionTitle.setTextColor(Theme.TEXT_SOFT);
        accordionTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        accordionTitle.setSingleLine(true);
        accordionTitle.setEllipsize(TextUtils.TruncateAt.END);
        accHead.addView(accordionTitle, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        accordionArrow = new TextView(activity);
        accordionArrow.setText("›");
        accordionArrow.setTextColor(Theme.MUTED);
        accordionArrow.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        accHead.addView(accordionArrow);

        LinearLayout.LayoutParams accLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        accLp.topMargin = Theme.dp(activity, 8);
        root.addView(accHead, accLp);

        // Expandable steps detail container
        stepsContainer = new LinearLayout(activity);
        stepsContainer.setOrientation(LinearLayout.VERTICAL);
        stepsContainer.setBackground(Theme.rounded(activity, Theme.CODE_BG, Theme.HAIRLINE, 14));
        int sp = Theme.dp(activity, 12);
        stepsContainer.setPadding(sp, sp, sp, sp);
        stepsContainer.setVisibility(View.GONE);

        screenshotStrip = new HorizontalScrollView(activity);
        screenshotStrip.setHorizontalScrollBarEnabled(false);
        screenshotStrip.setVisibility(View.GONE);
        screenshotRow = new LinearLayout(activity);
        screenshotRow.setOrientation(LinearLayout.HORIZONTAL);
        screenshotStrip.addView(screenshotRow);
        LinearLayout.LayoutParams ssLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        ssLp.bottomMargin = Theme.dp(activity, 8);
        stepsContainer.addView(screenshotStrip, ssLp);

        LinearLayout.LayoutParams scLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        scLp.topMargin = Theme.dp(activity, 6);
        root.addView(stepsContainer, scLp);

        accHead.setOnClickListener(v -> {
            stepsExpanded = !stepsExpanded;
            stepsContainer.setVisibility(stepsExpanded ? View.VISIBLE : View.GONE);
            accordionArrow.setText(stepsExpanded ? "⌄" : "›");
        });

        // Inline Todo Checklist Card
        todoCard = new LinearLayout(activity);
        todoCard.setOrientation(LinearLayout.VERTICAL);
        todoCard.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
        todoCard.setPadding(sp, sp, sp, sp);
        todoCard.setVisibility(View.GONE);

        todoHeader = new TextView(activity);
        todoHeader.setTextColor(Theme.TEXT);
        todoHeader.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        todoHeader.setTypeface(Typeface.DEFAULT_BOLD);
        todoCard.addView(todoHeader);

        todoList = new LinearLayout(activity);
        todoList.setOrientation(LinearLayout.VERTICAL);
        LinearLayout.LayoutParams tlLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        tlLp.topMargin = Theme.dp(activity, 6);
        todoCard.addView(todoList, tlLp);

        LinearLayout.LayoutParams tdCardLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        tdCardLp.topMargin = Theme.dp(activity, 8);
        root.addView(todoCard, tdCardLp);

        // Inline HITL Approval Card
        approvalCard = new LinearLayout(activity);
        approvalCard.setOrientation(LinearLayout.VERTICAL);
        approvalCard.setBackground(Theme.rounded(activity, Theme.AMBER_BG, Theme.AMBER, 16));
        approvalCard.setPadding(sp, sp, sp, sp);
        approvalCard.setVisibility(View.GONE);

        LinearLayout apprHead = new LinearLayout(activity);
        apprHead.setOrientation(LinearLayout.HORIZONTAL);
        apprHead.setGravity(Gravity.CENTER_VERTICAL);
        approvalShield = new ImageView(activity);
        approvalShield.setImageResource(R.drawable.ic_shield);
        approvalShield.setColorFilter(Theme.AMBER);
        LinearLayout.LayoutParams shLp = new LinearLayout.LayoutParams(Theme.dp(activity, 18), Theme.dp(activity, 18));
        shLp.rightMargin = Theme.dp(activity, 8);
        apprHead.addView(approvalShield, shLp);

        approvalTitle = new TextView(activity);
        approvalTitle.setText("需要你确认或手动接管");
        approvalTitle.setTextColor(Theme.AMBER);
        approvalTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        approvalTitle.setTypeface(Typeface.DEFAULT_BOLD);
        apprHead.addView(approvalTitle, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        approvalRiskPill = Theme.pillChip(activity, "", Theme.SURFACE, Theme.AMBER, Theme.AMBER);
        approvalRiskPill.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
        approvalRiskPill.setTypeface(Typeface.DEFAULT_BOLD);
        approvalRiskPill.setPadding(Theme.dp(activity, 9), Theme.dp(activity, 3), Theme.dp(activity, 9), Theme.dp(activity, 3));
        approvalRiskPill.setVisibility(View.GONE);
        LinearLayout.LayoutParams rpLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        rpLp.leftMargin = Theme.dp(activity, 8);
        apprHead.addView(approvalRiskPill, rpLp);
        approvalCard.addView(apprHead);

        approvalText = new TextView(activity);
        approvalText.setTextColor(Theme.TEXT);
        approvalText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        approvalText.setLineSpacing(0f, 1.32f);
        approvalText.setMaxLines(8);
        approvalText.setEllipsize(TextUtils.TruncateAt.END);
        approvalText.setOnClickListener(v -> {
            if (pendingFullReason != null && pendingFullReason.length() > 160) {
                UiSheets.showTextSheet(activity, "操作确认说明", pendingFullReason);
            }
        });
        LinearLayout.LayoutParams atLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        atLp.topMargin = Theme.dp(activity, 7);
        approvalCard.addView(approvalText, atLp);

        approvalActionDetail = new TextView(activity);
        approvalActionDetail.setTextColor(Theme.TEXT_SOFT);
        approvalActionDetail.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        approvalActionDetail.setTypeface(Typeface.MONOSPACE);
        approvalActionDetail.setBackground(Theme.rounded(activity, Theme.CODE_BG, Theme.HAIRLINE, 10));
        approvalActionDetail.setPadding(Theme.dp(activity, 10), Theme.dp(activity, 7), Theme.dp(activity, 10), Theme.dp(activity, 7));
        approvalActionDetail.setMaxLines(5);
        approvalActionDetail.setEllipsize(TextUtils.TruncateAt.END);
        approvalActionDetail.setVisibility(View.GONE);
        View.OnClickListener openDetailSheet = v -> {
            if (pendingFullActionDetail != null && !pendingFullActionDetail.isEmpty()) {
                UiSheets.showTextSheet(activity, "完整操作命令 / 参数", pendingFullActionDetail);
            }
        };
        approvalActionDetail.setOnClickListener(openDetailSheet);
        LinearLayout.LayoutParams adLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        adLp.topMargin = Theme.dp(activity, 7);
        approvalCard.addView(approvalActionDetail, adLp);

        approvalExpandHint = new TextView(activity);
        approvalExpandHint.setTextColor(Theme.BRAND);
        approvalExpandHint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        approvalExpandHint.setPadding(Theme.dp(activity, 2), Theme.dp(activity, 4), 0, 0);
        approvalExpandHint.setVisibility(View.GONE);
        approvalExpandHint.setOnClickListener(openDetailSheet);
        approvalCard.addView(approvalExpandHint);

        approvalOptionsBox = new LinearLayout(activity);
        approvalOptionsBox.setOrientation(LinearLayout.VERTICAL);
        approvalOptionsBox.setVisibility(View.GONE);
        LinearLayout.LayoutParams optLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        optLp.topMargin = Theme.dp(activity, 7);
        approvalCard.addView(approvalOptionsBox, optLp);

        approvalNote = new EditText(activity);
        approvalNote.setHint("可选说明（如：已输入验证码，请继续）");
        approvalNote.setHintTextColor(Theme.MUTED);
        approvalNote.setTextColor(Theme.TEXT);
        approvalNote.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        approvalNote.setBackground(Theme.rounded(activity, Theme.CODE_BG, Theme.HAIRLINE, 10));
        approvalNote.setPadding(Theme.dp(activity, 10), Theme.dp(activity, 8), Theme.dp(activity, 10), Theme.dp(activity, 8));
        LinearLayout.LayoutParams anLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        anLp.topMargin = Theme.dp(activity, 8);
        approvalCard.addView(approvalNote, anLp);

        LinearLayout apprBtns = new LinearLayout(activity);
        apprBtns.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams abLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        abLp.topMargin = Theme.dp(activity, 10);

        TextView okBtn = Theme.pillChip(activity, "批准并继续", Theme.PRIMARY_BTN, 0, Theme.PRIMARY_BTN_TEXT);
        okBtn.setTypeface(Typeface.DEFAULT_BOLD);
        okBtn.setPadding(Theme.dp(activity, 10), Theme.dp(activity, 9), Theme.dp(activity, 10), Theme.dp(activity, 9));
        okBtn.setOnClickListener(v -> submitApproval(true));

        TextView noBtn = Theme.pillChip(activity, "取消", Theme.SURFACE_2, Theme.HAIRLINE, Theme.TEXT_SOFT);
        noBtn.setPadding(Theme.dp(activity, 10), Theme.dp(activity, 9), Theme.dp(activity, 10), Theme.dp(activity, 9));
        noBtn.setOnClickListener(v -> submitApproval(false));

        apprBtns.addView(okBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        LinearLayout.LayoutParams noLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        noLp.leftMargin = Theme.dp(activity, 8);
        apprBtns.addView(noBtn, noLp);
        approvalCard.addView(apprBtns, abLp);

        approvalScopeBtn = Theme.pillChip(activity, "本轮同类免确认", Theme.SURFACE_2, Theme.ACCENT, Theme.ACCENT);
        approvalScopeBtn.setTypeface(Typeface.DEFAULT_BOLD);
        approvalScopeBtn.setGravity(Gravity.CENTER);
        approvalScopeBtn.setPadding(Theme.dp(activity, 10), Theme.dp(activity, 8), Theme.dp(activity, 10), Theme.dp(activity, 8));
        approvalScopeBtn.setVisibility(View.GONE);
        approvalScopeBtn.setOnClickListener(v -> submitApproval(true, true, null));
        LinearLayout.LayoutParams scBtnLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        scBtnLp.topMargin = Theme.dp(activity, 8);
        approvalCard.addView(approvalScopeBtn, scBtnLp);

        LinearLayout.LayoutParams acLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        acLp.topMargin = Theme.dp(activity, 10);
        root.addView(approvalCard, acLp);

        // Live streaming thinking preview (hidden once turn completes)
        streamPreview = new TextView(activity);
        streamPreview.setTextColor(Theme.MUTED);
        streamPreview.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        streamPreview.setLineSpacing(0f, 1.3f);
        streamPreview.setMaxLines(4);
        streamPreview.setEllipsize(TextUtils.TruncateAt.START);
        streamPreview.setVisibility(View.GONE);
        LinearLayout.LayoutParams spLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        spLp.topMargin = Theme.dp(activity, 8);
        root.addView(streamPreview, spLp);

        // Clean final assistant text (Markdown rendered, borderless like ChatGPT / Claude / Gemini)
        answerView = new TextView(activity);
        answerView.setTextColor(Theme.TEXT);
        answerView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15.5f);
        answerView.setLineSpacing(0f, 1.38f);
        answerView.setTextIsSelectable(true);
        answerView.setVisibility(View.GONE);
        LinearLayout.LayoutParams ansLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        ansLp.topMargin = Theme.dp(activity, 10);
        root.addView(answerView, ansLp);

        // Follow-up Action Cards Container (Phase 2 done action_cards)
        actionCardsContainer = new LinearLayout(activity);
        actionCardsContainer.setOrientation(LinearLayout.VERTICAL);
        actionCardsContainer.setVisibility(View.GONE);
        LinearLayout.LayoutParams accsLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        accsLp.topMargin = Theme.dp(activity, 8);
        root.addView(actionCardsContainer, accsLp);

        // Inline Max-Steps Pause Card with Continue buttons
        continueCard = new LinearLayout(activity);
        continueCard.setOrientation(LinearLayout.VERTICAL);
        continueCard.setBackground(Theme.rounded(activity, Theme.AMBER_BG, Theme.AMBER, 16));
        continueCard.setPadding(sp, sp, sp, sp);
        continueCard.setVisibility(View.GONE);

        TextView contTitle = new TextView(activity);
        contTitle.setText("⏸ 已达到步数上限，任务已暂停");
        contTitle.setTextColor(Theme.AMBER);
        contTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        contTitle.setTypeface(Typeface.DEFAULT_BOLD);
        continueCard.addView(contTitle);

        continueText = new TextView(activity);
        continueText.setTextColor(Theme.TEXT);
        continueText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        continueText.setLineSpacing(0f, 1.35f);
        LinearLayout.LayoutParams ctLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        ctLp.topMargin = Theme.dp(activity, 6);
        continueCard.addView(continueText, ctLp);

        LinearLayout contBtns = new LinearLayout(activity);
        contBtns.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams cbsLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        cbsLp.topMargin = Theme.dp(activity, 10);

        continueBtn = Theme.pillChip(activity, "▶ 继续执行", Theme.PRIMARY_BTN, 0, Theme.PRIMARY_BTN_TEXT);
        continueBtn.setTypeface(Typeface.DEFAULT_BOLD);
        continueBtn.setGravity(Gravity.CENTER);
        continueBtn.setPadding(Theme.dp(activity, 10), Theme.dp(activity, 9), Theme.dp(activity, 10), Theme.dp(activity, 9));

        continueUnlimitedBtn = Theme.pillChip(activity, "∞ 无限制继续", Theme.SURFACE, Theme.AMBER, Theme.AMBER);
        continueUnlimitedBtn.setTypeface(Typeface.DEFAULT_BOLD);
        continueUnlimitedBtn.setGravity(Gravity.CENTER);
        continueUnlimitedBtn.setPadding(Theme.dp(activity, 10), Theme.dp(activity, 9), Theme.dp(activity, 10), Theme.dp(activity, 9));

        contBtns.addView(continueBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        LinearLayout.LayoutParams cuLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        cuLp.leftMargin = Theme.dp(activity, 8);
        contBtns.addView(continueUnlimitedBtn, cuLp);
        continueCard.addView(contBtns, cbsLp);

        TextView contHint = new TextView(activity);
        contHint.setText("也可直接在下方输入补充要求，或在「设置 → 高级参数」中开启无限制步数");
        contHint.setTextColor(Theme.MUTED);
        contHint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        contHint.setLineSpacing(0f, 1.25f);
        LinearLayout.LayoutParams chLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        chLp.topMargin = Theme.dp(activity, 7);
        continueCard.addView(contHint, chLp);

        LinearLayout.LayoutParams ccLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        ccLp.topMargin = Theme.dp(activity, 10);
        root.addView(continueCard, ccLp);

        // Subtle one-tap "Distill into Skill" action pill shown after task completion
        cultivateBtn = Theme.pillChip(activity, "🌱 提炼为可复用 Skill", Theme.SURFACE, Theme.HAIRLINE, Theme.BRAND);
        cultivateBtn.setVisibility(View.GONE);
        LinearLayout.LayoutParams cbLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        cbLp.topMargin = Theme.dp(activity, 10);
        root.addView(cultivateBtn, cbLp);
    }

    void setRunningStatus(String text) {
        liveDot.setBackground(Theme.circle(Theme.ACCENT));
        accordionTitle.setText(text);
    }

    void addUsage(long prompt, long cacheHit) {
        promptTokens += prompt;
        cacheHitTokens += cacheHit;
    }

    void updateTodo(JSONArray items, int completed, int total, String activeTitle) {
        String act = (activeTitle == null || "null".equals(activeTitle)) ? "" : activeTitle.trim();
        String header = "📋 任务清单 " + completed + "/" + total
            + (act.isEmpty() ? "" : (" · " + act));
        todoHeader.setText(header);
        todoList.removeAllViews();
        int len = items != null ? items.length() : 0;
        for (int i = 0; i < len; i++) {
            JSONObject it = items.optJSONObject(i);
            if (it == null) continue;
            String st = it.optString("status", "pending").toLowerCase();
            String icon;
            int color;
            if ("completed".equals(st)) {
                icon = "✅ ";
                color = Theme.GREEN;
            } else if ("in_progress".equals(st)) {
                icon = "🔄 ";
                color = Theme.ACCENT;
            } else if ("failed".equals(st) || "cancelled".equals(st)) {
                icon = "❌ ";
                color = Theme.RED;
            } else {
                icon = "⬜ ";
                color = Theme.MUTED;
            }
            TextView tv = new TextView(activity);
            tv.setText(icon + it.optString("title", ""));
            tv.setTextColor(color);
            tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
            tv.setLineSpacing(0f, 1.25f);
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            if (i > 0) lp.topMargin = Theme.dp(activity, 3);
            todoList.addView(tv, lp);
        }
        todoCard.setVisibility(len > 0 || total > 0 ? View.VISIBLE : View.GONE);
    }

    void addStepRow(String headline, String meta, String inspectableDetail) {
        LinearLayout row = new LinearLayout(activity);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(0, Theme.dp(activity, 4), 0, Theme.dp(activity, 4));

        TextView t1 = new TextView(activity);
        t1.setText("• " + headline);
        t1.setTextColor(Theme.TEXT_SOFT);
        t1.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        row.addView(t1, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        if (meta != null && !meta.isEmpty()) {
            TextView t2 = new TextView(activity);
            t2.setText(meta);
            t2.setTextColor(Theme.DIM);
            t2.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
            LinearLayout.LayoutParams t2Lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            t2Lp.leftMargin = Theme.dp(activity, 8);
            row.addView(t2, t2Lp);
        }

        if (inspectableDetail != null && !inspectableDetail.isEmpty()) {
            row.setOnClickListener(v -> UiSheets.showTextSheet(activity, headline, inspectableDetail));
        }
        stepsContainer.addView(row);
    }

    boolean canAddScreenshot() {
        return thumbCount < 12;
    }

    void addScreenshot(Bitmap bmp) {
        if (thumbCount >= 12) return;
        thumbCount++;
        screenshotStrip.setVisibility(View.VISIBLE);
        ImageView iv = new ImageView(activity);
        iv.setImageBitmap(bmp);
        iv.setAdjustViewBounds(true);
        iv.setMaxHeight(Theme.dp(activity, 120));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, Theme.dp(activity, 120)
        );
        lp.rightMargin = Theme.dp(activity, 8);
        screenshotRow.addView(iv, lp);
    }

    void appendStreamingDelta(String reasoningDelta, String contentDelta) {
        if (reasoningDelta != null && !reasoningDelta.isEmpty()) {
            streamBuf.append(reasoningDelta);
        }
        if (contentDelta != null && !contentDelta.isEmpty()) {
            streamBuf.append(contentDelta);
        }
        if (streamBuf.length() > 360) {
            streamBuf.delete(0, streamBuf.length() - 360);
        }
        if (streamBuf.length() > 0) {
            streamPreview.setText("思考中：" + streamBuf.toString().replace('\n', ' '));
            streamPreview.setVisibility(View.VISIBLE);
        }
    }

    void clearStreamingPreview() {
        streamBuf.setLength(0);
        streamPreview.setVisibility(View.GONE);
    }

    void showApproval(String reqId, int step, String reason, String risk, JSONObject actionObj) {
        showApproval(reqId, step, reason, risk, actionObj, null, null);
    }

    void showApproval(
        String reqId,
        int step,
        String reason,
        String risk,
        JSONObject actionObj,
        JSONArray options,
        String scopeKey
    ) {
        pendingReqId = reqId;
        pendingFullReason = reason == null ? "" : reason;
        pendingScopeKey = (scopeKey != null && !scopeKey.trim().isEmpty() && !"null".equals(scopeKey.trim()))
            ? scopeKey.trim()
            : null;
        String r = risk == null ? "" : risk.toLowerCase();
        if ("low".equals(r)) {
            liveDot.setBackground(Theme.circle(Theme.GREEN));
            approvalCard.setBackground(Theme.rounded(activity, Theme.GREEN_BG, Theme.GREEN, 16));
            approvalShield.setColorFilter(Theme.GREEN);
            approvalTitle.setText("只读探测 · 请确认");
            approvalTitle.setTextColor(Theme.GREEN);
            approvalRiskPill.setText("低危 · 只读");
            approvalRiskPill.setTextColor(Theme.GREEN);
            approvalRiskPill.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.GREEN, 99));
            approvalRiskPill.setVisibility(View.VISIBLE);
        } else if ("critical".equals(r)) {
            liveDot.setBackground(Theme.circle(Theme.RED));
            approvalCard.setBackground(Theme.rounded(activity, Theme.RED_BG, Theme.RED, 16));
            approvalShield.setColorFilter(Theme.RED);
            approvalTitle.setText("高权限变更 · 请仔细核对");
            approvalTitle.setTextColor(Theme.RED);
            approvalRiskPill.setText("极高危");
            approvalRiskPill.setTextColor(Theme.RED);
            approvalRiskPill.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.RED, 99));
            approvalRiskPill.setVisibility(View.VISIBLE);
        } else if ("high".equals(r) || "medium".equals(r)) {
            liveDot.setBackground(Theme.circle(Theme.AMBER));
            approvalCard.setBackground(Theme.rounded(activity, Theme.AMBER_BG, Theme.AMBER, 16));
            approvalShield.setColorFilter(Theme.AMBER);
            approvalTitle.setText("需要你确认后继续");
            approvalTitle.setTextColor(Theme.AMBER);
            approvalRiskPill.setText("high".equals(r) ? "高危" : "中危");
            approvalRiskPill.setTextColor(Theme.AMBER);
            approvalRiskPill.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.AMBER, 99));
            approvalRiskPill.setVisibility(View.VISIBLE);
        } else {
            liveDot.setBackground(Theme.circle(Theme.AMBER));
            approvalCard.setBackground(Theme.rounded(activity, Theme.AMBER_BG, Theme.AMBER, 16));
            approvalShield.setColorFilter(Theme.AMBER);
            approvalTitle.setText("需要你确认或手动接管");
            approvalTitle.setTextColor(Theme.AMBER);
            approvalRiskPill.setVisibility(View.GONE);
        }

        approvalText.setText("第 " + step + " 步：" + pendingFullReason);
        String detail = ChatActionFormatter.formatApprovalActionPreview(actionObj);
        pendingFullActionDetail = detail;
        if (!detail.isEmpty()) {
            approvalActionDetail.setText(detail);
            approvalActionDetail.setVisibility(View.VISIBLE);
            if (detail.length() > 110 || detail.indexOf('\n') >= 0) {
                approvalExpandHint.setText("点击查看完整命令（共 " + detail.length() + " 字）›");
                approvalExpandHint.setVisibility(View.VISIBLE);
            } else {
                approvalExpandHint.setVisibility(View.GONE);
            }
        } else {
            approvalActionDetail.setVisibility(View.GONE);
            approvalExpandHint.setVisibility(View.GONE);
        }
        approvalOptionsBox.removeAllViews();
        int optLen = options != null ? options.length() : 0;
        int added = 0;
        for (int i = 0; i < optLen; i++) {
            String opt = options.optString(i, "").trim();
            if (opt.isEmpty()) continue;
            TextView chip = Theme.pillChip(activity, opt, Theme.SURFACE_2, Theme.ACCENT, Theme.TEXT);
            chip.setSingleLine(false);
            chip.setPadding(Theme.dp(activity, 12), Theme.dp(activity, 8), Theme.dp(activity, 12), Theme.dp(activity, 8));
            LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            if (added > 0) cLp.topMargin = Theme.dp(activity, 6);
            final String picked = opt;
            chip.setOnClickListener(v -> submitApproval(true, false, picked));
            approvalOptionsBox.addView(chip, cLp);
            added++;
        }
        approvalOptionsBox.setVisibility(added > 0 ? View.VISIBLE : View.GONE);
        approvalScopeBtn.setVisibility(pendingScopeKey != null ? View.VISIBLE : View.GONE);

        approvalNote.setText("");
        approvalCard.setVisibility(View.VISIBLE);
        host.scrollToBottom(true);
    }

    void hideApproval() {
        pendingReqId = null;
        pendingScopeKey = null;
        approvalCard.setVisibility(View.GONE);
    }

    void submitApproval(boolean approved) {
        submitApproval(approved, false, null);
    }

    void submitApproval(boolean approved, boolean allowSessionScope, String overrideNote) {
        String id = pendingReqId;
        if (id == null) return;
        String inputNote = approvalNote.getText().toString().trim();
        final String effectiveNote = overrideNote != null ? overrideNote.trim() : inputNote;
        final boolean scopeAllow = approved && allowSessionScope && pendingScopeKey != null;
        hideApproval();
        io.execute(() -> {
            try {
                HarnessApi.resolveApproval(id, approved, effectiveNote, scopeAllow);
            } catch (Exception ignored) {
            }
        });
    }

    void finishSuccess(String summary, int steps, long totalPrompt, long totalCacheHit) {
        finishSuccess(summary, steps, totalPrompt, totalCacheHit, null, null);
    }

    void finishSuccess(String summary, int steps, long totalPrompt, long totalCacheHit, String sid) {
        finishSuccess(summary, steps, totalPrompt, totalCacheHit, sid, null);
    }

    void finishSuccess(
        String summary,
        int steps,
        long totalPrompt,
        long totalCacheHit,
        String sid,
        JSONArray actionCards
    ) {
        clearStreamingPreview();
        continueCard.setVisibility(View.GONE);
        long p = totalPrompt > 0 ? totalPrompt : promptTokens;
        long c = totalCacheHit > 0 ? totalCacheHit : cacheHitTokens;
        String cacheStr = p > 0 ? (" · 缓存命中 " + Math.round((c * 100.0) / p) + "%") : "";
        liveDot.setBackground(Theme.circle(Theme.GREEN));
        accordionTitle.setText("已完成 " + steps + " 步手机操作" + cacheStr);
        answerView.setText(MarkdownRenderer.render(summary));
        answerView.setTextColor(Theme.TEXT);
        answerView.setVisibility(View.VISIBLE);

        actionCardsContainer.removeAllViews();
        int cardLen = actionCards != null ? actionCards.length() : 0;
        int addedCards = 0;
        for (int i = 0; i < cardLen; i++) {
            JSONObject card = actionCards.optJSONObject(i);
            if (card == null) continue;
            String label = card.optString("label", "").trim();
            String prompt = card.optString("prompt", "").trim();
            if (label.isEmpty() || prompt.isEmpty()) continue;
            TextView pill = Theme.pillChip(activity, "✨ " + label, Theme.SURFACE_2, Theme.ACCENT, Theme.TEXT);
            pill.setSingleLine(false);
            pill.setPadding(Theme.dp(activity, 12), Theme.dp(activity, 8), Theme.dp(activity, 12), Theme.dp(activity, 8));
            LinearLayout.LayoutParams pLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            if (addedCards > 0) pLp.topMargin = Theme.dp(activity, 6);
            final String cardPrompt = prompt;
            pill.setOnClickListener(v -> {
                if (host.isTaskRunning()) {
                    host.onToast("已有任务运行中");
                } else {
                    host.onSendActionCardPrompt(cardPrompt);
                }
            });
            actionCardsContainer.addView(pill, pLp);
            addedCards++;
        }
        actionCardsContainer.setVisibility(addedCards > 0 ? View.VISIBLE : View.GONE);

        if (sid != null && !sid.isEmpty() && !"null".equals(sid)) {
            cultivateBtn.setVisibility(View.VISIBLE);
            cultivateBtn.setOnClickListener(v -> host.onOpenSkillCultivate(sid));
        }
    }

    void finishMaxStepsReached(String notice, int steps, long totalPrompt, long totalCacheHit, String sid) {
        clearStreamingPreview();
        long p = totalPrompt > 0 ? totalPrompt : promptTokens;
        long c = totalCacheHit > 0 ? totalCacheHit : cacheHitTokens;
        String cacheStr = p > 0 ? (" · 缓存命中 " + Math.round((c * 100.0) / p) + "%") : "";
        liveDot.setBackground(Theme.circle(Theme.AMBER));
        accordionTitle.setText("已执行 " + steps + " 步 · 达到步数上限（点击查看步骤）" + cacheStr);
        answerView.setVisibility(View.GONE);
        continueText.setText(notice);
        continueBtn.setOnClickListener(v -> host.onContinuePausedSession(sid, null));
        continueUnlimitedBtn.setOnClickListener(v -> host.onContinuePausedSession(sid, 0));
        continueCard.setVisibility(View.VISIBLE);
        if (sid != null && !sid.isEmpty() && !"null".equals(sid)) {
            cultivateBtn.setVisibility(View.VISIBLE);
            cultivateBtn.setOnClickListener(v -> host.onOpenSkillCultivate(sid));
        }
    }

    void hideContinueCard() {
        continueCard.setVisibility(View.GONE);
    }

    void finishError(String msg) {
        clearStreamingPreview();
        continueCard.setVisibility(View.GONE);
        liveDot.setBackground(Theme.circle(Theme.RED));
        accordionTitle.setText("任务未完成（点击查看步骤）");
        answerView.setText(msg);
        answerView.setTextColor(Theme.RED);
        answerView.setVisibility(View.VISIBLE);
    }
}
