package com.minharness.app;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Typeface;
import android.text.InputType;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Native bottom-sheet modals for Multi-AI Provider Management (Codex, Claude, Gemini, OpenAI,
 * DeepSeek, OpenRouter, Ollama, Custom) and Skill Workshop / Self-Cultivation.
 */
public final class FeatureSheets {

    // === Multi-AI Provider Callbacks ===

    public interface ProviderManagerCallback {
        void onEditProvider(JSONObject provider);
        void onAddCustomProvider();
        void onImportCodexAuto();
        void onImportCodexRaw(String rawJson);
    }

    public interface ProviderEditCallback {
        void onSave(JSONObject payload, boolean setActive);
        void onFetchModels(String providerId, JSONObject formOverrides, EditText modelsEt);
        void onResetModels(String providerId, EditText defModelEt, EditText modelsEt);
        void onDelete(String providerId);
    }

    // === Skill Workshop & Cultivation Callbacks ===

    public interface SkillsHubCallback {
        void onSelectSkillForChat(String skillId, String skillName);
        void onOpenSkillDetail(String skillId);
        void onOpenCultivateNew();
        void onOpenManualEditor(JSONObject existingSkillOrNull, String instructionsOrNull);
        void onImportSkillMd(String rawMd);
    }

    public interface SkillDetailCallback {
        void onPracticeSkill(String skillId, String skillName);
        void onOpenSkillMacro(String skillId, String skillName);
        void onEvolveWithFeedback(String skillId, String feedback);
        void onEditSkill(JSONObject skillMeta, String instructions);
        void onToggleEnabled(String skillId, boolean enabled);
        void onDeleteSkill(String skillId);
    }

    public interface SkillCultivateCallback {
        void onCultivate(String sessionIdOrNull, String targetSkillIdOrNull, String goal, String feedback);
    }

    public interface SkillEditorCallback {
        void onSaveSkill(JSONObject payload);
    }

    // === 1. Multi-AI Provider Manager Sheet ===

    public static void showProviderManagerSheet(
        Context ctx,
        JSONArray providers,
        String activeProviderId,
        String codexAuthPath,
        ProviderManagerCallback cb
    ) {
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(ctx);
        UiSheets.addHandle(ctx, host.sheet);
        UiSheets.addSheetTitle(ctx, host.sheet, "AI 接入与多模型管理");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(ctx);
        LinearLayout body = new LinearLayout(ctx);
        body.setOrientation(LinearLayout.VERTICAL);

        UiSheets.addSectionLabel(ctx, body, "已支持的 AI 接入方式（点击配置 Key / 模型 / 切换）");
        if (providers != null) {
            for (int i = 0; i < providers.length(); i++) {
                JSONObject p = providers.optJSONObject(i);
                if (p == null) continue;
                String pid = p.optString("id");
                String name = p.optString("name", pid);
                String kindLabel = p.optString("kind_label", p.optString("kind", ""));
                boolean active = pid.equals(activeProviderId) || p.optBoolean("active", false);
                boolean ready = p.optBoolean("has_credentials", false);
                String defModel = p.optString("default_model", "");
                String prev = p.optString("api_key_preview", "");

                String title = name + (active ? "  [当前]" : "");
                String sub = kindLabel + " · " + defModel + "\n"
                    + (ready ? ("已就绪 " + prev) : "未配置 Key / 凭证");
                View row = UiSheets.makeOptionRow(ctx, title, sub, active);
                row.setOnClickListener(v -> {
                    host.dialog.dismiss();
                    cb.onEditProvider(p);
                });
                UiSheets.addWithTopMargin(body, row, 8);
            }
        }

        // Quick Codex CLI / ChatGPT OAuth Import Card
        UiSheets.addSectionLabel(ctx, body, "⚡ Codex CLI / ChatGPT OAuth 快捷导入");
        LinearLayout codexCard = new LinearLayout(ctx);
        codexCard.setOrientation(LinearLayout.VERTICAL);
        codexCard.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 14));
        int cp = Theme.dp(ctx, 12);
        codexCard.setPadding(cp, cp, cp, cp);

        TextView codexHint = new TextView(ctx);
        codexHint.setText(
            (codexAuthPath != null && !codexAuthPath.isEmpty() && !"null".equals(codexAuthPath))
                ? ("已检测到本机 Codex 凭证：" + codexAuthPath)
                : "可自动读取 Termux ~/.codex/auth.json 或 /sdcard/Download/codex_auth.json，也可直接粘贴 auth.json 内容"
        );
        codexHint.setTextColor(Theme.MUTED);
        codexHint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        codexCard.addView(codexHint);

        TextView autoBtn = UiSheets.makeSecondaryAction(ctx, "一键扫描导入本机 Codex auth.json");
        autoBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onImportCodexAuto();
        });
        UiSheets.addWithTopMargin(codexCard, autoBtn, 8);

        EditText pasteEt = new EditText(ctx);
        pasteEt.setHint("或粘贴 auth.json JSON / access_token…");
        pasteEt.setHintTextColor(Theme.DIM);
        pasteEt.setTextColor(Theme.TEXT);
        pasteEt.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        pasteEt.setMinLines(2);
        pasteEt.setMaxLines(4);
        pasteEt.setBackground(Theme.rounded(ctx, Theme.SURFACE_2, Theme.HAIRLINE, 10));
        pasteEt.setPadding(Theme.dp(ctx, 10), Theme.dp(ctx, 8), Theme.dp(ctx, 10), Theme.dp(ctx, 8));
        UiSheets.addWithTopMargin(codexCard, pasteEt, 8);

        TextView pasteBtn = UiSheets.makePrimaryAction(ctx, "导入粘贴的 Codex 凭证并切换");
        pasteBtn.setOnClickListener(v -> {
            String raw = pasteEt.getText().toString().trim();
            if (raw.isEmpty()) return;
            host.dialog.dismiss();
            cb.onImportCodexRaw(raw);
        });
        UiSheets.addWithTopMargin(codexCard, pasteBtn, 8);
        UiSheets.addWithTopMargin(body, codexCard, 8);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 0);

        TextView addBtn = UiSheets.makeSecondaryAction(ctx, "+ 添加自定义 AI 接入（中转站 / 本地模型）");
        addBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onAddCustomProvider();
        });
        UiSheets.addWithTopMargin(host.sheet, addBtn, 12);

        host.show();
    }

    // === 2. Provider Edit Sheet ===

    public static void showProviderEditSheet(
        Context ctx,
        JSONObject providerOrNull,
        ProviderEditCallback cb
    ) {
        boolean isNew = (providerOrNull == null);
        JSONObject p = isNew ? new JSONObject() : providerOrNull;
        final String[] selectedKind = {p.optString("kind", "openai_chat")};

        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(ctx);
        UiSheets.addHandle(ctx, host.sheet);
        UiSheets.addSheetTitle(ctx, host.sheet, isNew ? "新增自定义 AI 接入" : ("配置 " + p.optString("name", p.optString("id"))));

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(ctx);
        LinearLayout form = new LinearLayout(ctx);
        form.setOrientation(LinearLayout.VERTICAL);

        EditText idEt = UiSheets.addDarkField(
            ctx, form,
            "提供商 ID（英文标识，如 codex / claude-proxy / ollama）",
            p.optString("id", "custom-" + (System.currentTimeMillis() % 10000)),
            "custom-ai",
            InputType.TYPE_CLASS_TEXT
        );
        if (!isNew) idEt.setEnabled(false);

        EditText nameEt = UiSheets.addDarkField(
            ctx, form, "显示名称",
            p.optString("name", ""), "例如 OpenAI Codex / 我的中转站",
            InputType.TYPE_CLASS_TEXT
        );

        UiSheets.addSectionLabel(ctx, form, "协议接入类型");
        String[][] kinds = {
            {"openai_chat", "OpenAI Chat"},
            {"openai_responses", "Codex Responses"},
            {"codex_oauth", "Codex OAuth"},
            {"anthropic", "Anthropic Claude"},
            {"gemini", "Gemini Native"}
        };
        HorizontalScrollView kindScroll = new HorizontalScrollView(ctx);
        kindScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout kindRow = new LinearLayout(ctx);
        kindRow.setOrientation(LinearLayout.HORIZONTAL);
        kindScroll.addView(kindRow);
        UiSheets.addWithTopMargin(form, kindScroll, 6);

        EditText urlEt = UiSheets.addDarkField(
            ctx, form, "API Base URL",
            p.optString("base_url", "https://api.openai.com/v1"),
            "https://api.openai.com/v1",
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI
        );

        String keyPrev = p.optString("api_key_preview", "");
        EditText keyEt = UiSheets.addDarkField(
            ctx, form, "API Key / Access Token",
            "",
            keyPrev.isEmpty() ? "输入 API Key (sk-...)" : ("已配置 " + keyPrev + "（留空保持不变）"),
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD
        );

        EditText defModelEt = UiSheets.addDarkField(
            ctx, form, "默认模型 ID",
            p.optString("default_model", "gpt-6.1-sol"),
            "gpt-6.1-sol / claude-sonnet-5-5 / gemini-4-hydrogen / deepseek-flash",
            InputType.TYPE_CLASS_TEXT
        );

        StringBuilder modelsCsv = new StringBuilder();
        JSONArray mArr = p.optJSONArray("models");
        if (mArr != null) {
            for (int i = 0; i < mArr.length(); i++) {
                if (i > 0) modelsCsv.append(", ");
                modelsCsv.append(mArr.optString(i, ""));
            }
        }
        EditText modelsEt = UiSheets.addDarkField(
            ctx, form, "可选模型列表（逗号分隔）",
            modelsCsv.toString(),
            "model-1, model-2",
            InputType.TYPE_CLASS_TEXT
        );

        // OAuth extra fields (shown when kind == codex_oauth)
        LinearLayout oauthBox = new LinearLayout(ctx);
        oauthBox.setOrientation(LinearLayout.VERTICAL);
        EditText authFileEt = UiSheets.addDarkField(
            ctx, oauthBox, "Codex auth.json 路径（可选）",
            p.optString("auth_file", ""), "/sdcard/Download/codex_auth.json",
            InputType.TYPE_CLASS_TEXT
        );
        EditText acctEt = UiSheets.addDarkField(
            ctx, oauthBox, "ChatGPT Account ID（可选，自动从 JWT 提取）",
            p.optString("account_id", ""), "acct_...",
            InputType.TYPE_CLASS_TEXT
        );
        EditText rtEt = UiSheets.addDarkField(
            ctx, oauthBox, "Refresh Token（留空保持不变）",
            "", p.optBoolean("has_refresh_token", false) ? "已保存 Refresh Token" : "可选",
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD
        );
        oauthBox.setVisibility("codex_oauth".equals(selectedKind[0]) ? View.VISIBLE : View.GONE);

        LinearLayout modelActRow = new LinearLayout(ctx);
        modelActRow.setOrientation(LinearLayout.HORIZONTAL);
        TextView fetchBtn = UiSheets.makeSecondaryAction(ctx, "🔄 在线拉取模型");
        fetchBtn.setOnClickListener(v -> {
            String targetId = isNew ? idEt.getText().toString().trim() : p.optString("id");
            if (targetId.isEmpty()) targetId = "custom";
            JSONObject overrides = new JSONObject();
            try {
                overrides.put("base_url", urlEt.getText().toString().trim());
                overrides.put("kind", selectedKind[0]);
                String k = keyEt.getText().toString().trim();
                if (!k.isEmpty()) overrides.put("api_key", k);
                String af = authFileEt.getText().toString().trim();
                if (!af.isEmpty()) overrides.put("auth_file", af);
                String ac = acctEt.getText().toString().trim();
                if (!ac.isEmpty()) overrides.put("account_id", ac);
            } catch (Exception ignored) {
            }
            cb.onFetchModels(targetId, overrides, modelsEt);
        });
        modelActRow.addView(fetchBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        if (!isNew && isBuiltinProviderId(p.optString("id"))) {
            TextView resetBtn = UiSheets.makeSecondaryAction(ctx, "↺ 恢复最新预设");
            resetBtn.setOnClickListener(v -> cb.onResetModels(p.optString("id"), defModelEt, modelsEt));
            LinearLayout.LayoutParams rLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
            rLp.leftMargin = Theme.dp(ctx, 8);
            modelActRow.addView(resetBtn, rLp);
        }
        UiSheets.addWithTopMargin(form, modelActRow, 8);
        form.addView(oauthBox);

        final TextView[] kindTabs = new TextView[kinds.length];
        Runnable syncKinds = () -> {
            for (int i = 0; i < kinds.length; i++) {
                boolean sel = kinds[i][0].equals(selectedKind[0]);
                TextView tab = kindTabs[i];
                tab.setTextColor(sel ? Theme.PRIMARY_BTN_TEXT : Theme.TEXT_SOFT);
                tab.setTypeface(sel ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
                tab.setBackground(Theme.rounded(ctx, sel ? Theme.PRIMARY_BTN : Theme.CODE_BG, sel ? 0 : Theme.HAIRLINE, 99));
            }
            oauthBox.setVisibility("codex_oauth".equals(selectedKind[0]) ? View.VISIBLE : View.GONE);
        };
        for (int i = 0; i < kinds.length; i++) {
            final String kKey = kinds[i][0];
            TextView tab = Theme.pillChip(ctx, kinds[i][1], Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
            tab.setOnClickListener(v -> {
                selectedKind[0] = kKey;
                syncKinds.run();
            });
            kindTabs[i] = tab;
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            lp.rightMargin = Theme.dp(ctx, 8);
            kindRow.addView(tab, lp);
        }
        syncKinds.run();

        CheckBox visChk = makeStyledCheckBox(ctx, "支持视觉多模态截屏", p.optBoolean("vision_supported", false));
        UiSheets.addWithTopMargin(form, visChk, 10);
        CheckBox noKeyChk = makeStyledCheckBox(ctx, "本地免 API Key（Ollama / LM Studio）", p.optBoolean("api_key_optional", false));
        UiSheets.addWithTopMargin(form, noKeyChk, 4);

        sv.addView(form, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 0);

        LinearLayout btnRow = new LinearLayout(ctx);
        btnRow.setOrientation(LinearLayout.HORIZONTAL);

        TextView saveOnlyBtn = UiSheets.makeSecondaryAction(ctx, "仅保存");
        saveOnlyBtn.setOnClickListener(v -> {
            JSONObject out = collectProviderPayload(idEt, nameEt, selectedKind[0], urlEt, keyEt, defModelEt, modelsEt, authFileEt, acctEt, rtEt, visChk, noKeyChk, false);
            host.dialog.dismiss();
            cb.onSave(out, false);
        });
        TextView saveUseBtn = UiSheets.makePrimaryAction(ctx, "保存并切换");
        saveUseBtn.setOnClickListener(v -> {
            JSONObject out = collectProviderPayload(idEt, nameEt, selectedKind[0], urlEt, keyEt, defModelEt, modelsEt, authFileEt, acctEt, rtEt, visChk, noKeyChk, true);
            host.dialog.dismiss();
            cb.onSave(out, true);
        });
        btnRow.addView(saveOnlyBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        LinearLayout.LayoutParams rLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.3f);
        rLp.leftMargin = Theme.dp(ctx, 8);
        btnRow.addView(saveUseBtn, rLp);
        UiSheets.addWithTopMargin(host.sheet, btnRow, 12);

        if (!isNew) {
            TextView delBtn = new TextView(ctx);
            delBtn.setText("删除此 AI 接入");
            delBtn.setTextColor(Theme.RED);
            delBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            delBtn.setGravity(Gravity.CENTER);
            delBtn.setPadding(0, Theme.dp(ctx, 8), 0, Theme.dp(ctx, 2));
            delBtn.setOnClickListener(v -> {
                host.dialog.dismiss();
                cb.onDelete(p.optString("id"));
            });
            UiSheets.addWithTopMargin(host.sheet, delBtn, 4);
        }

        host.show();
    }

    private static boolean isBuiltinProviderId(String id) {
        return "deepseek".equals(id)
            || "codex".equals(id)
            || "codex-oauth".equals(id)
            || "openai".equals(id)
            || "anthropic".equals(id)
            || "gemini".equals(id)
            || "openrouter".equals(id)
            || "ollama".equals(id);
    }

    private static JSONObject collectProviderPayload(
        EditText idEt, EditText nameEt, String kind, EditText urlEt, EditText keyEt,
        EditText defModelEt, EditText modelsEt, EditText authFileEt, EditText acctEt, EditText rtEt,
        CheckBox visChk, CheckBox noKeyChk, boolean setActive
    ) {
        JSONObject out = new JSONObject();
        try {
            out.put("id", idEt.getText().toString().trim());
            out.put("name", nameEt.getText().toString().trim());
            out.put("kind", kind);
            out.put("base_url", urlEt.getText().toString().trim());
            String k = keyEt.getText().toString().trim();
            if (!k.isEmpty()) out.put("api_key", k);
            out.put("default_model", defModelEt.getText().toString().trim());
            JSONArray mArr = new JSONArray();
            for (String m : modelsEt.getText().toString().split("[,，\\n]")) {
                String t = m.trim();
                if (!t.isEmpty()) mArr.put(t);
            }
            out.put("models", mArr);
            out.put("auth_file", authFileEt.getText().toString().trim());
            out.put("account_id", acctEt.getText().toString().trim());
            String rt = rtEt.getText().toString().trim();
            if (!rt.isEmpty()) out.put("refresh_token", rt);
            out.put("vision_supported", visChk.isChecked());
            out.put("api_key_optional", noKeyChk.isChecked());
            out.put("set_active", setActive);
        } catch (Exception ignored) {
        }
        return out;
    }

    // === 3. Skill Workshop Hub Sheet ===

    public static void showSkillsHubSheet(
        Context ctx,
        JSONArray skills,
        String selectedSkillId,
        SkillsHubCallback cb
    ) {
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(ctx);
        UiSheets.addHandle(ctx, host.sheet);
        UiSheets.addSheetTitle(ctx, host.sheet, "🌱 Skill 工坊与自主培养");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(ctx);
        LinearLayout body = new LinearLayout(ctx);
        body.setOrientation(LinearLayout.VERTICAL);

        // Quick action buttons
        LinearLayout topBtns = new LinearLayout(ctx);
        topBtns.setOrientation(LinearLayout.HORIZONTAL);

        TextView cultBtn = UiSheets.makePrimaryAction(ctx, "✨ AI 培育新 Skill");
        cultBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenCultivateNew();
        });
        TextView manualBtn = UiSheets.makeSecondaryAction(ctx, "✏️ 手动编写");
        manualBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenManualEditor(null, null);
        });
        topBtns.addView(cultBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.3f));
        LinearLayout.LayoutParams mbLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        mbLp.leftMargin = Theme.dp(ctx, 8);
        topBtns.addView(manualBtn, mbLp);
        UiSheets.addWithTopMargin(body, topBtns, 10);

        if (selectedSkillId != null && !selectedSkillId.isEmpty()) {
            TextView clearSel = UiSheets.makeSecondaryAction(ctx, "取消当前指定 Skill（恢复自动匹配）");
            clearSel.setOnClickListener(v -> {
                host.dialog.dismiss();
                cb.onSelectSkillForChat(null, null);
            });
            UiSheets.addWithTopMargin(body, clearSel, 8);
        }

        UiSheets.addSectionLabel(ctx, body, "我的 Skill 技能库（点击查看详情与进化 · 点右侧选用）");
        if (skills == null || skills.length() == 0) {
            TextView empty = new TextView(ctx);
            empty.setText("还没有 Skill。点击上方「AI 培育新 Skill」，或在任意任务完成后点击「提炼为 Skill」开始培养！");
            empty.setTextColor(Theme.MUTED);
            empty.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            UiSheets.addWithTopMargin(body, empty, 8);
        } else {
            for (int i = 0; i < skills.length(); i++) {
                JSONObject s = skills.optJSONObject(i);
                if (s == null) continue;
                String sid = s.optString("id");
                String name = s.optString("name", sid);
                String stage = s.optString("stage_label", "萌芽 Lv.1");
                int ver = s.optInt("version", 1);
                int xp = s.optInt("xp", 0);
                int okCnt = s.optInt("success_count", 0);
                int useCnt = s.optInt("use_count", 0);
                boolean enabled = s.optBoolean("enabled", true);
                boolean isSelected = sid.equals(selectedSkillId);

                LinearLayout row = new LinearLayout(ctx);
                row.setOrientation(LinearLayout.HORIZONTAL);
                row.setGravity(Gravity.CENTER_VERTICAL);
                row.setBackground(Theme.rounded(
                    ctx,
                    isSelected ? Theme.SURFACE_2 : Theme.CODE_BG,
                    isSelected ? Theme.BRAND : Theme.HAIRLINE,
                    14
                ));
                int p = Theme.dp(ctx, 13);
                row.setPadding(p, Theme.dp(ctx, 11), Theme.dp(ctx, 10), Theme.dp(ctx, 11));

                LinearLayout texts = new LinearLayout(ctx);
                texts.setOrientation(LinearLayout.VERTICAL);

                TextView t1 = new TextView(ctx);
                t1.setText(name + (enabled ? "" : " (已停用)"));
                t1.setTextColor(enabled ? Theme.TEXT : Theme.MUTED);
                t1.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
                t1.setTypeface(Typeface.DEFAULT_BOLD);
                texts.addView(t1);

                TextView t2 = new TextView(ctx);
                t2.setText(stage + " · v" + ver + " · XP " + xp + " · 实战 " + okCnt + "/" + useCnt);
                t2.setTextColor(Theme.BRAND);
                t2.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
                texts.addView(t2);

                TextView t3 = new TextView(ctx);
                t3.setText(s.optString("description", ""));
                t3.setTextColor(Theme.MUTED);
                t3.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
                t3.setMaxLines(2);
                t3.setEllipsize(TextUtils.TruncateAt.END);
                texts.addView(t3);

                texts.setOnClickListener(v -> {
                    host.dialog.dismiss();
                    cb.onOpenSkillDetail(sid);
                });
                row.addView(texts, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

                TextView pickChip = Theme.pillChip(
                    ctx,
                    isSelected ? "已选用" : "选用",
                    isSelected ? Theme.GREEN_BG : Theme.SURFACE_2,
                    isSelected ? Theme.BRAND : Theme.HAIRLINE,
                    isSelected ? Theme.BRAND : Theme.TEXT_SOFT
                );
                pickChip.setOnClickListener(v -> {
                    host.dialog.dismiss();
                    cb.onSelectSkillForChat(isSelected ? null : sid, isSelected ? null : name);
                });
                LinearLayout.LayoutParams pcLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                pcLp.leftMargin = Theme.dp(ctx, 8);
                row.addView(pickChip, pcLp);

                UiSheets.addWithTopMargin(body, row, 8);
            }
        }

        // Quick SKILL.md import
        UiSheets.addSectionLabel(ctx, body, "导入标准 SKILL.md");
        EditText importEt = UiSheets.addDarkMultilineField(
            ctx, body, "粘贴 SKILL.md 内容直接导入", "", "---\nname: 我的技能\ndescription: ...\n---\n## 步骤...", 3
        );
        TextView importBtn = UiSheets.makeSecondaryAction(ctx, "📥 导入 SKILL.md");
        importBtn.setOnClickListener(v -> {
            String raw = importEt.getText().toString().trim();
            if (raw.isEmpty()) return;
            host.dialog.dismiss();
            cb.onImportSkillMd(raw);
        });
        UiSheets.addWithTopMargin(body, importBtn, 8);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 0);

        TextView closeBtn = UiSheets.makeSecondaryAction(ctx, "关闭");
        closeBtn.setOnClickListener(v -> host.dialog.dismiss());
        UiSheets.addWithTopMargin(host.sheet, closeBtn, 12);

        host.show();
    }

    // === 4. Skill Detail & Evolution Sheet ===

    public static void showSkillDetailSheet(
        Context ctx,
        JSONObject skillMeta,
        String instructions,
        String skillMd,
        SkillDetailCallback cb
    ) {
        String id = skillMeta.optString("id");
        String name = skillMeta.optString("name", id);
        String stage = skillMeta.optString("stage_label", "萌芽 Lv.1");
        int ver = skillMeta.optInt("version", 1);
        int xp = skillMeta.optInt("xp", 0);
        int okCnt = skillMeta.optInt("success_count", 0);
        int useCnt = skillMeta.optInt("use_count", 0);
        boolean enabled = skillMeta.optBoolean("enabled", true);

        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(ctx);
        UiSheets.addHandle(ctx, host.sheet);
        UiSheets.addSheetTitle(ctx, host.sheet, "🌱 " + name);

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(ctx);
        LinearLayout body = new LinearLayout(ctx);
        body.setOrientation(LinearLayout.VERTICAL);

        TextView stats = new TextView(ctx);
        stats.setText(stage + " · v" + ver + " · XP " + xp + " · 成功 " + okCnt + "/" + useCnt + " · ID: " + id);
        stats.setTextColor(Theme.BRAND);
        stats.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        UiSheets.addWithTopMargin(body, stats, 6);

        TextView desc = new TextView(ctx);
        desc.setText(skillMeta.optString("description", ""));
        desc.setTextColor(Theme.MUTED);
        desc.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        UiSheets.addWithTopMargin(body, desc, 4);

        // Quick action row: Practice + Edit
        LinearLayout actRow = new LinearLayout(ctx);
        actRow.setOrientation(LinearLayout.HORIZONTAL);
        TextView pracBtn = UiSheets.makePrimaryAction(ctx, "🎯 实战演练");
        pracBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onPracticeSkill(id, name);
        });
        TextView editBtn = UiSheets.makeSecondaryAction(ctx, "✏️ 编辑指令");
        editBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onEditSkill(skillMeta, instructions);
        });
        actRow.addView(pracBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        LinearLayout.LayoutParams eLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        eLp.leftMargin = Theme.dp(ctx, 8);
        actRow.addView(editBtn, eLp);
        UiSheets.addWithTopMargin(body, actRow, 10);

        TextView macroBtn = UiSheets.makeSecondaryAction(ctx, "⚡ 确定性步骤宏（零 Token 回放 / 异常回退）");
        macroBtn.setTextColor(Theme.BRAND);
        macroBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onOpenSkillMacro(id, name);
        });
        UiSheets.addWithTopMargin(body, macroBtn, 8);

        // Coaching feedback -> AI Evolve
        EditText fbEt = UiSheets.addDarkMultilineField(
            ctx, body,
            "🌱 喂经验 / 反馈迭代升级（AI 进化此 Skill）",
            "",
            "例如：第 2 步遇到弹窗要先点关闭；结果按表格汇总…",
            2
        );
        TextView evolveBtn = UiSheets.makeSecondaryAction(ctx, "✨ 让 AI 吸收反馈并进化升级");
        evolveBtn.setTextColor(Theme.BRAND);
        evolveBtn.setOnClickListener(v -> {
            String fb = fbEt.getText().toString().trim();
            if (fb.isEmpty()) return;
            host.dialog.dismiss();
            cb.onEvolveWithFeedback(id, fb);
        });
        UiSheets.addWithTopMargin(body, evolveBtn, 8);

        // Instructions preview
        UiSheets.addSectionLabel(ctx, body, "SKILL.md 执行指令");
        TextView instTv = new TextView(ctx);
        instTv.setText(instructions != null ? instructions : "");
        instTv.setTextColor(Theme.TEXT_SOFT);
        instTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        instTv.setTypeface(Typeface.MONOSPACE);
        instTv.setTextIsSelectable(true);
        instTv.setBackground(Theme.rounded(ctx, Theme.CODE_BG, Theme.HAIRLINE, 12));
        int ip = Theme.dp(ctx, 11);
        instTv.setPadding(ip, ip, ip, ip);
        UiSheets.addWithTopMargin(body, instTv, 6);

        // Accumulated field lessons
        JSONArray lessons = skillMeta.optJSONArray("lessons");
        if (lessons != null && lessons.length() > 0) {
            UiSheets.addSectionLabel(ctx, body, "积累的实战经验 (" + lessons.length() + ")");
            StringBuilder lsb = new StringBuilder();
            for (int i = 0; i < lessons.length(); i++) {
                JSONObject l = lessons.optJSONObject(i);
                if (l != null) {
                    if (lsb.length() > 0) lsb.append('\n');
                    lsb.append("• [").append(l.optString("kind", "tip")).append("] ")
                        .append(l.optString("note", ""));
                }
            }
            TextView lTv = new TextView(ctx);
            lTv.setText(lsb.toString());
            lTv.setTextColor(Theme.MUTED);
            lTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            UiSheets.addWithTopMargin(body, lTv, 6);
        }

        // Secondary controls
        LinearLayout utilRow = new LinearLayout(ctx);
        utilRow.setOrientation(LinearLayout.HORIZONTAL);
        TextView copyBtn = UiSheets.makeSecondaryAction(ctx, "复制 SKILL.md");
        copyBtn.setOnClickListener(v -> UiSheets.copyToClipboard(ctx, name, skillMd, "已复制 SKILL.md"));
        TextView toggleBtn = UiSheets.makeSecondaryAction(ctx, enabled ? "停用" : "启用");
        toggleBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onToggleEnabled(id, !enabled);
        });
        TextView delBtn = UiSheets.makeSecondaryAction(ctx, "删除");
        delBtn.setTextColor(Theme.RED);
        delBtn.setOnClickListener(v -> {
            host.dialog.dismiss();
            cb.onDeleteSkill(id);
        });
        utilRow.addView(copyBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.3f));
        LinearLayout.LayoutParams tLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 0.9f);
        tLp.leftMargin = Theme.dp(ctx, 6);
        utilRow.addView(toggleBtn, tLp);
        LinearLayout.LayoutParams dLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 0.8f);
        dLp.leftMargin = Theme.dp(ctx, 6);
        utilRow.addView(delBtn, dLp);
        UiSheets.addWithTopMargin(body, utilRow, 12);

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 0);

        TextView closeBtn = UiSheets.makeSecondaryAction(ctx, "关闭");
        closeBtn.setOnClickListener(v -> host.dialog.dismiss());
        UiSheets.addWithTopMargin(host.sheet, closeBtn, 10);

        host.show();
    }

    // === 5. AI Skill Cultivation Sheet (From Goal OR From Recorded Trajectory) ===

    public static void showSkillCultivateSheet(
        Context ctx,
        String preselectedSessionId,
        JSONArray existingSkills,
        SkillCultivateCallback cb
    ) {
        boolean fromSession = preselectedSessionId != null && !preselectedSessionId.isEmpty();
        final String[] targetSkillId = {null};

        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(ctx);
        UiSheets.addHandle(ctx, host.sheet);
        UiSheets.addSheetTitle(ctx, host.sheet, fromSession ? "🌱 从本次轨迹提炼培养 Skill" : "✨ AI 一句话培育新 Skill");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(ctx);
        LinearLayout body = new LinearLayout(ctx);
        body.setOrientation(LinearLayout.VERTICAL);

        if (fromSession) {
            TextView badge = new TextView(ctx);
            badge.setText("来源轨迹：" + preselectedSessionId + "\nAI 将自动分析本次操作步骤、界面控件与避坑经验，提炼为可复用 Skill。");
            badge.setTextColor(Theme.MUTED);
            badge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            UiSheets.addWithTopMargin(body, badge, 6);
        }

        EditText goalEt = UiSheets.addDarkMultilineField(
            ctx, body,
            fromSession ? "补充培养指导 / 期望名称（可选）" : "描述你想培养的 Skill 能力目标",
            "",
            fromSession
                ? "例如：命名为「每日领京豆」，以后遇到广告弹窗优先跳过"
                : "例如：每天帮我打开微信检查未读工作群消息并整理待办；或定期检测本机电池与温控",
            3
        );

        EditText feedbackEt = UiSheets.addDarkField(
            ctx, body,
            "避坑 / 安全约束（可选）",
            "",
            "例如：不要点击支付按钮、遇到登录请暂停交给我",
            InputType.TYPE_CLASS_TEXT
        );

        // Optional: choose an existing skill to evolve instead of creating new
        if (existingSkills != null && existingSkills.length() > 0) {
            UiSheets.addSectionLabel(ctx, body, "培养目标（默认新建；也可选择强化已有 Skill）");
            HorizontalScrollView skScroll = new HorizontalScrollView(ctx);
            skScroll.setHorizontalScrollBarEnabled(false);
            LinearLayout skRow = new LinearLayout(ctx);
            skRow.setOrientation(LinearLayout.HORIZONTAL);
            skScroll.addView(skRow);
            UiSheets.addWithTopMargin(body, skScroll, 6);

            final Runnable[] refreshChips = new Runnable[1];
            refreshChips[0] = () -> {
                skRow.removeAllViews();
                boolean isNewSel = (targetSkillId[0] == null);
                TextView newChip = Theme.pillChip(
                    ctx, "新建 Skill",
                    isNewSel ? Theme.PRIMARY_BTN : Theme.CODE_BG,
                    isNewSel ? 0 : Theme.HAIRLINE,
                    isNewSel ? Theme.PRIMARY_BTN_TEXT : Theme.TEXT_SOFT
                );
                newChip.setOnClickListener(v -> {
                    targetSkillId[0] = null;
                    refreshChips[0].run();
                });
                LinearLayout.LayoutParams nlp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                );
                nlp.rightMargin = Theme.dp(ctx, 8);
                skRow.addView(newChip, nlp);

                for (int i = 0; i < existingSkills.length(); i++) {
                    JSONObject s = existingSkills.optJSONObject(i);
                    if (s == null) continue;
                    String sid = s.optString("id");
                    String sname = s.optString("name", sid);
                    boolean sel = sid.equals(targetSkillId[0]);
                    TextView chip = Theme.pillChip(
                        ctx, "进化: " + sname,
                        sel ? Theme.PRIMARY_BTN : Theme.CODE_BG,
                        sel ? 0 : Theme.HAIRLINE,
                        sel ? Theme.PRIMARY_BTN_TEXT : Theme.TEXT_SOFT
                    );
                    chip.setOnClickListener(v -> {
                        targetSkillId[0] = sid;
                        refreshChips[0].run();
                    });
                    LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                        LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
                    );
                    lp.rightMargin = Theme.dp(ctx, 8);
                    skRow.addView(chip, lp);
                }
            };
            refreshChips[0].run();
        }

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 0);

        TextView goBtn = UiSheets.makePrimaryAction(ctx, "🌱 启动 AI 培养");
        goBtn.setOnClickListener(v -> {
            String goal = goalEt.getText().toString().trim();
            String fb = feedbackEt.getText().toString().trim();
            if (!fromSession && goal.isEmpty()) return;
            host.dialog.dismiss();
            cb.onCultivate(preselectedSessionId, targetSkillId[0], goal, fb);
        });
        UiSheets.addWithTopMargin(host.sheet, goBtn, 14);

        host.show();
    }

    // === 6. Manual Skill Authoring / Editing Sheet ===

    public static void showSkillEditorSheet(
        Context ctx,
        JSONObject existingMetaOrNull,
        String existingInstructionsOrNull,
        SkillEditorCallback cb
    ) {
        boolean isEdit = existingMetaOrNull != null;
        JSONObject m = isEdit ? existingMetaOrNull : new JSONObject();

        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(ctx);
        UiSheets.addHandle(ctx, host.sheet);
        UiSheets.addSheetTitle(ctx, host.sheet, isEdit ? ("编辑 Skill · " + m.optString("name")) : "✏️ 手动编写 Skill");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(ctx);
        LinearLayout form = new LinearLayout(ctx);
        form.setOrientation(LinearLayout.VERTICAL);

        EditText idEt = UiSheets.addDarkField(
            ctx, form, "Skill ID（英文 slug，留空自动生成）",
            m.optString("id", ""), "e.g. meituan-coupon", InputType.TYPE_CLASS_TEXT
        );
        if (isEdit) idEt.setEnabled(false);

        EditText nameEt = UiSheets.addDarkField(
            ctx, form, "技能名称", m.optString("name", ""), "例如：美团每日领券", InputType.TYPE_CLASS_TEXT
        );
        EditText descEt = UiSheets.addDarkField(
            ctx, form, "触发描述（何时调用）", m.optString("description", ""), "简述此技能用途", InputType.TYPE_CLASS_TEXT
        );
        EditText trigEt = UiSheets.addDarkField(
            ctx, form, "触发关键词（逗号分隔）", joinJsonArray(m.optJSONArray("triggers")), "美团, 领券, 外卖", InputType.TYPE_CLASS_TEXT
        );
        EditText tagEt = UiSheets.addDarkField(
            ctx, form, "标签（逗号分隔）", joinJsonArray(m.optJSONArray("tags")), "gui, daily", InputType.TYPE_CLASS_TEXT
        );
        EditText instEt = UiSheets.addDarkMultilineField(
            ctx, form, "SKILL.md 执行指令（Markdown）",
            existingInstructionsOrNull != null ? existingInstructionsOrNull : "",
            "## 执行步骤\n1. launch_app(\"...\")\n2. ...", 6
        );

        sv.addView(form, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 0);

        TextView saveBtn = UiSheets.makePrimaryAction(ctx, "💾 保存 Skill");
        saveBtn.setOnClickListener(v -> {
            JSONObject payload = new JSONObject();
            try {
                String idVal = idEt.getText().toString().trim();
                if (!idVal.isEmpty()) payload.put("id", idVal);
                payload.put("name", nameEt.getText().toString().trim());
                payload.put("description", descEt.getText().toString().trim());
                payload.put("instructions", instEt.getText().toString().trim());
                payload.put("triggers", splitCsvToJsonArray(trigEt.getText().toString()));
                payload.put("tags", splitCsvToJsonArray(tagEt.getText().toString()));
                payload.put("change_note", isEdit ? "移动端手动更新" : "移动端手动创建");
            } catch (Exception ignored) {
            }
            host.dialog.dismiss();
            cb.onSaveSkill(payload);
        });
        UiSheets.addWithTopMargin(host.sheet, saveBtn, 12);

        host.show();
    }

    private static CheckBox makeStyledCheckBox(Context ctx, String label, boolean checked) {
        CheckBox cb = new CheckBox(ctx);
        cb.setText(label);
        cb.setTextColor(Theme.TEXT_SOFT);
        cb.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        cb.setButtonTintList(ColorStateList.valueOf(Theme.PRIMARY_BTN));
        cb.setChecked(checked);
        return cb;
    }

    private static String joinJsonArray(JSONArray arr) {
        if (arr == null) return "";
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < arr.length(); i++) {
            if (i > 0) sb.append(", ");
            sb.append(arr.optString(i, ""));
        }
        return sb.toString();
    }

    private static JSONArray splitCsvToJsonArray(String raw) {
        JSONArray arr = new JSONArray();
        if (raw == null) return arr;
        for (String s : raw.split("[,，\\n]")) {
            String t = s.trim();
            if (!t.isEmpty()) arr.put(t);
        }
        return arr;
    }
}
