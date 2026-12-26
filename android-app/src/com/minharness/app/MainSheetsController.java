package com.minharness.app;

import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.graphics.Bitmap;
import android.os.Build;
import android.text.InputType;
import android.util.DisplayMetrics;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.concurrent.ExecutorService;

/**
 * Orchestrates secondary bottom-sheet panels launched from {@link MainActivity}
 * (model/provider, skills, privacy/web, about, settings, logs, VirtualDisplay,
 * forensics, MCP/SDK, server port, L3 KVM, and LSPilot).
 */
final class MainSheetsController {
    interface Host {
        boolean isDaemonAlive();
        String getCurrentProviderId();
        String getCurrentProviderName();
        String getCurrentModel();
        String getCurrentThinking();
        String getCurrentMode();
        void applyModelSelection(String providerId, String model, String mode, String thinkingEffort);
        void applyThinkingOnly(String thinkingEffort);
        JSONArray getCachedProviders();
        void setCachedProviders(JSONArray providers);
        String getCachedCodexAuthPath();
        void setCachedCodexAuthPath(String path);
        JSONArray getCachedSkills();
        void setCachedSkills(JSONArray skills);
        String getSelectedSkillId();
        void setSelectedSkill(String skillId, String skillName);
        void refreshModelModePills();
        void syncDaemonState();
        void updateEngineStatus(boolean healthy, String subtitle);
        void requestLocalNetworkPermissionIfNeeded();
        void showVirtualDisplayPreview();
        void hideVirtualDisplayPreview();
        void sendTask(String prompt);
        void startNewChatAndPractice(String prompt, String skillId);
        void toast(String msg);
    }

    private final Activity activity;
    private final ExecutorService io;
    private final Host host;

    MainSheetsController(Activity activity, ExecutorService io, Host host) {
        this.activity = activity;
        this.io = io;
        this.host = host;
    }

    void openModelModeSheet() {
        io.execute(() -> {
            try {
                JSONObject provResp = HarnessApi.listProviders();
                if (provResp.optJSONArray("providers") != null) {
                    host.setCachedProviders(provResp.getJSONArray("providers"));
                }
                host.setCachedCodexAuthPath(provResp.optString("codex_auth_path", ""));
            } catch (Exception ignored) {
            }
            activity.runOnUiThread(() -> UiSheets.showModelModeSheet(
                activity,
                host.getCachedProviders(),
                host.getCurrentProviderId(),
                host.getCurrentModel(),
                host.getCurrentThinking(),
                host.getCurrentMode(),
                new UiSheets.ModelModeCallback() {
                    @Override
                    public void onSelected(String providerId, String model, String mode, String thinkingEffort) {
                        host.applyModelSelection(providerId, model, mode, thinkingEffort);
                        io.execute(() -> {
                            try {
                                HarnessApi.switchProvider(providerId, model, thinkingEffort);
                                HarnessApi.saveConfig(null, null, null, mode, null, null);
                                host.syncDaemonState();
                            } catch (Exception ignored) {
                            }
                        });
                    }

                    @Override
                    public void onThinkingChanged(String thinkingEffort) {
                        host.applyThinkingOnly(thinkingEffort);
                        io.execute(() -> {
                            try {
                                HarnessApi.saveConfig(null, null, null, null, null, null, null, null, thinkingEffort);
                            } catch (Exception ignored) {
                            }
                        });
                    }

                    @Override
                    public void onRefreshModels(String providerId, UiSheets.ModelsRefreshResult result) {
                        io.execute(() -> {
                            try {
                                JSONObject res = HarnessApi.fetchProviderModels(providerId);
                                if (res.optBoolean("ok", false) && res.optJSONArray("models") != null) {
                                    JSONArray models = res.getJSONArray("models");
                                    try {
                                        JSONObject provResp = HarnessApi.listProviders();
                                        if (provResp.optJSONArray("providers") != null) {
                                            JSONArray updated = provResp.getJSONArray("providers");
                                            host.setCachedProviders(updated);
                                            for (int i = 0; i < updated.length(); i++) {
                                                JSONObject p = updated.optJSONObject(i);
                                                if (p != null && providerId.equals(p.optString("id")) && p.optJSONArray("models") != null) {
                                                    models = p.getJSONArray("models");
                                                    break;
                                                }
                                            }
                                        }
                                    } catch (Exception ignored) {
                                    }
                                    final JSONArray finalModels = models;
                                    activity.runOnUiThread(() -> {
                                        result.onSuccess(finalModels);
                                        host.toast("已同步 " + finalModels.length() + " 个最新模型");
                                    });
                                } else {
                                    String err = res.optString("error", "拉取失败");
                                    activity.runOnUiThread(() -> {
                                        result.onError(err);
                                        host.toast("刷新失败: " + err);
                                    });
                                }
                            } catch (Exception e) {
                                String err = e.getMessage() != null ? e.getMessage() : "网络或接口异常";
                                activity.runOnUiThread(() -> {
                                    result.onError(err);
                                    host.toast("刷新失败: " + err);
                                });
                            }
                        });
                    }

                    @Override
                    public void onOpenProviderManager() {
                        openProviderManager();
                    }

                    @Override
                    public void onOpenFullSettings() {
                        openFullSettings();
                    }
                }
            ));
        });
    }

    void openProviderManager() {
        io.execute(() -> {
            try {
                JSONObject r = HarnessApi.listProviders();
                if (r.optJSONArray("providers") != null) {
                    host.setCachedProviders(r.getJSONArray("providers"));
                }
                host.setCachedCodexAuthPath(r.optString("codex_auth_path", ""));
            } catch (Exception ignored) {
            }
            activity.runOnUiThread(() -> FeatureSheets.showProviderManagerSheet(
                activity,
                host.getCachedProviders(),
                host.getCurrentProviderId(),
                host.getCachedCodexAuthPath(),
                new FeatureSheets.ProviderManagerCallback() {
                    @Override
                    public void onEditProvider(JSONObject provider) {
                        openProviderEditor(provider);
                    }

                    @Override
                    public void onAddCustomProvider() {
                        openProviderEditor(null);
                    }

                    @Override
                    public void onImportCodexAuto() {
                        io.execute(() -> {
                            try {
                                JSONObject res = HarnessApi.importCodexAuth(null, null, true);
                                if (res.optBoolean("ok", false)) {
                                    host.syncDaemonState();
                                    int fetched = res.optInt("auto_fetched_models", 0);
                                    String extra = fetched > 0 ? ("（已自动同步 " + fetched + " 个最新可用模型）") : "";
                                    activity.runOnUiThread(() -> host.toast("已导入本机 Codex OAuth 并切换！" + extra));
                                } else {
                                    activity.runOnUiThread(() -> host.toast("导入失败: " + res.optString("error")));
                                }
                            } catch (Exception e) {
                                activity.runOnUiThread(() -> host.toast("导入失败: " + e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onImportCodexRaw(String rawJson) {
                        io.execute(() -> {
                            try {
                                JSONObject res = HarnessApi.importCodexAuth(rawJson, null, true);
                                if (res.optBoolean("ok", false)) {
                                    host.syncDaemonState();
                                    int fetched = res.optInt("auto_fetched_models", 0);
                                    String extra = fetched > 0 ? ("（已自动同步 " + fetched + " 个最新可用模型）") : "";
                                    activity.runOnUiThread(() -> host.toast("Codex 凭证导入成功并已切换！" + extra));
                                } else {
                                    activity.runOnUiThread(() -> host.toast("导入失败: " + res.optString("error")));
                                }
                            } catch (Exception e) {
                                activity.runOnUiThread(() -> host.toast("导入失败: " + e.getMessage()));
                            }
                        });
                    }
                }
            ));
        });
    }

    private void openProviderEditor(JSONObject providerOrNull) {
        FeatureSheets.showProviderEditSheet(activity, providerOrNull, new FeatureSheets.ProviderEditCallback() {
            @Override
            public void onSave(JSONObject payload, boolean setActive) {
                io.execute(() -> {
                    try {
                        JSONObject res = HarnessApi.saveProvider(payload);
                        if (res.optBoolean("ok", false)) {
                            host.syncDaemonState();
                            int fetched = res.optInt("auto_fetched_models", 0);
                            String extra = fetched > 0 ? ("（已自动同步 " + fetched + " 个最新可用模型）") : "";
                            activity.runOnUiThread(() -> host.toast((setActive ? "已保存并切换 AI 接入" : "AI 接入已保存") + extra));
                        } else {
                            activity.runOnUiThread(() -> host.toast("保存失败: " + res.optString("error")));
                        }
                    } catch (Exception e) {
                        activity.runOnUiThread(() -> host.toast("保存失败: " + e.getMessage()));
                    }
                });
            }

            @Override
            public void onFetchModels(String providerId, JSONObject formOverrides, EditText modelsEt) {
                host.toast("正在在线拉取模型列表…");
                io.execute(() -> {
                    try {
                        JSONObject res = HarnessApi.fetchProviderModels(providerId, formOverrides);
                        if (res.optBoolean("ok", false) && res.optJSONArray("models") != null) {
                            JSONArray arr = res.getJSONArray("models");
                            StringBuilder sb = new StringBuilder();
                            for (int i = 0; i < arr.length(); i++) {
                                if (i > 0) sb.append(", ");
                                sb.append(arr.optString(i));
                            }
                            host.syncDaemonState();
                            activity.runOnUiThread(() -> {
                                modelsEt.setText(sb.toString());
                                host.toast("成功拉取 " + arr.length() + " 个模型");
                            });
                        } else {
                            activity.runOnUiThread(() -> host.toast("拉取失败: " + res.optString("error")));
                        }
                    } catch (Exception e) {
                        activity.runOnUiThread(() -> host.toast("拉取失败: " + e.getMessage()));
                    }
                });
            }

            @Override
            public void onResetModels(String providerId, EditText defModelEt, EditText modelsEt) {
                io.execute(() -> {
                    try {
                        JSONObject res = HarnessApi.resetProviderModels(providerId);
                        if (res.optBoolean("ok", false) && res.optJSONArray("models") != null) {
                            JSONArray arr = res.getJSONArray("models");
                            String defModel = res.optString("default_model", "");
                            StringBuilder sb = new StringBuilder();
                            for (int i = 0; i < arr.length(); i++) {
                                if (i > 0) sb.append(", ");
                                sb.append(arr.optString(i));
                            }
                            host.syncDaemonState();
                            activity.runOnUiThread(() -> {
                                if (!defModel.isEmpty()) defModelEt.setText(defModel);
                                modelsEt.setText(sb.toString());
                                host.toast("已恢复内置最新模型预设（共 " + arr.length() + " 个）");
                            });
                        } else {
                            activity.runOnUiThread(() -> host.toast("恢复预设失败: " + res.optString("error")));
                        }
                    } catch (Exception e) {
                        activity.runOnUiThread(() -> host.toast("恢复预设失败: " + e.getMessage()));
                    }
                });
            }

            @Override
            public void onDelete(String providerId) {
                io.execute(() -> {
                    try {
                        JSONObject res = HarnessApi.deleteProvider(providerId);
                        if (res.optBoolean("ok", false)) {
                            host.syncDaemonState();
                            activity.runOnUiThread(() -> host.toast("已删除 AI 接入"));
                        } else {
                            activity.runOnUiThread(() -> host.toast("删除失败: " + res.optString("error")));
                        }
                    } catch (Exception e) {
                        activity.runOnUiThread(() -> host.toast("删除失败: " + e.getMessage()));
                    }
                });
            }
        });
    }

    void openSkillsHub() {
        io.execute(() -> {
            try {
                host.setCachedSkills(HarnessApi.listSkills());
            } catch (Exception ignored) {
            }
            activity.runOnUiThread(() -> {
                host.refreshModelModePills();
                FeatureSheets.showSkillsHubSheet(
                    activity,
                    host.getCachedSkills(),
                    host.getSelectedSkillId(),
                    new FeatureSheets.SkillsHubCallback() {
                        @Override
                        public void onSelectSkillForChat(String skillId, String skillName) {
                            host.setSelectedSkill(skillId, skillName);
                            host.refreshModelModePills();
                            host.toast(skillId != null ? ("已选用技能：" + skillName) : "已恢复自动匹配 Skill");
                        }

                        @Override
                        public void onOpenSkillDetail(String skillId) {
                            openSkillDetail(skillId);
                        }

                        @Override
                        public void onOpenCultivateNew() {
                            openSkillCultivate(null);
                        }

                        @Override
                        public void onOpenManualEditor(JSONObject existingOrNull, String instOrNull) {
                            openSkillEditor(existingOrNull, instOrNull);
                        }

                        @Override
                        public void onImportSkillMd(String rawMd) {
                            io.execute(() -> {
                                try {
                                    JSONObject res = HarnessApi.importSkillMd(rawMd, null);
                                    if (res.optBoolean("ok", false)) {
                                        host.setCachedSkills(HarnessApi.listSkills());
                                        activity.runOnUiThread(() -> {
                                            host.refreshModelModePills();
                                            host.toast("导入 SKILL.md 成功！");
                                        });
                                    } else {
                                        activity.runOnUiThread(() -> host.toast("导入失败: " + res.optString("error")));
                                    }
                                } catch (Exception e) {
                                    activity.runOnUiThread(() -> host.toast("导入失败: " + e.getMessage()));
                                }
                            });
                        }
                    }
                );
            });
        });
    }

    private void openSkillDetail(String skillId) {
        io.execute(() -> {
            try {
                JSONObject res = HarnessApi.getSkill(skillId);
                if (!res.optBoolean("ok", false)) {
                    activity.runOnUiThread(() -> host.toast("加载 Skill 失败: " + res.optString("error")));
                    return;
                }
                JSONObject meta = res.getJSONObject("skill");
                String inst = res.optString("instructions", "");
                String md = res.optString("skill_md", "");
                activity.runOnUiThread(() -> FeatureSheets.showSkillDetailSheet(activity, meta, inst, md, new FeatureSheets.SkillDetailCallback() {
                    @Override
                    public void onPracticeSkill(String sid, String sname) {
                        host.startNewChatAndPractice("按照技能「" + sname + "」执行一次实战演练验证", sid);
                    }

                    @Override
                    public void onOpenSkillMacro(String sid, String sname) {
                        SkillMacroSheet.show(activity, io, sid, sname, host::toast);
                    }

                    @Override
                    public void onEvolveWithFeedback(String sid, String feedback) {
                        host.toast("🌱 AI 正在吸收反馈并进化此 Skill…");
                        io.execute(() -> {
                            try {
                                JSONObject req = new JSONObject();
                                req.put("target_skill_id", sid);
                                req.put("goal", feedback);
                                JSONObject r = HarnessApi.cultivateSkill(req);
                                if (r.optBoolean("ok", false)) {
                                    host.setCachedSkills(HarnessApi.listSkills());
                                    JSONObject sk = r.optJSONObject("skill");
                                    activity.runOnUiThread(() -> {
                                        host.refreshModelModePills();
                                        host.toast("已进化至 v" + (sk != null ? sk.optInt("version", 2) : 2) + "！");
                                        openSkillDetail(sid);
                                    });
                                } else {
                                    activity.runOnUiThread(() -> host.toast("进化失败: " + r.optString("error")));
                                }
                            } catch (Exception e) {
                                activity.runOnUiThread(() -> host.toast("进化失败: " + e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onEditSkill(JSONObject skillMeta, String instructions) {
                        openSkillEditor(skillMeta, instructions);
                    }

                    @Override
                    public void onToggleEnabled(String sid, boolean enabled) {
                        io.execute(() -> {
                            try {
                                HarnessApi.toggleSkill(sid, enabled);
                                host.setCachedSkills(HarnessApi.listSkills());
                                activity.runOnUiThread(() -> {
                                    host.refreshModelModePills();
                                    host.toast(enabled ? "已启用 Skill" : "已停用 Skill");
                                });
                            } catch (Exception e) {
                                activity.runOnUiThread(() -> host.toast("操作失败: " + e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onDeleteSkill(String sid) {
                        io.execute(() -> {
                            try {
                                HarnessApi.deleteSkill(sid);
                                host.setCachedSkills(HarnessApi.listSkills());
                                if (sid.equals(host.getSelectedSkillId())) {
                                    host.setSelectedSkill(null, null);
                                }
                                activity.runOnUiThread(() -> {
                                    host.refreshModelModePills();
                                    host.toast("已删除 Skill");
                                });
                            } catch (Exception e) {
                                activity.runOnUiThread(() -> host.toast("删除失败: " + e.getMessage()));
                            }
                        });
                    }
                }));
            } catch (Exception e) {
                activity.runOnUiThread(() -> host.toast("加载失败: " + e.getMessage()));
            }
        });
    }

    void openSkillCultivate(String preselectedSessionId) {
        io.execute(() -> {
            try {
                host.setCachedSkills(HarnessApi.listSkills());
            } catch (Exception ignored) {
            }
            activity.runOnUiThread(() -> FeatureSheets.showSkillCultivateSheet(
                activity,
                preselectedSessionId,
                host.getCachedSkills(),
                (sessionIdOrNull, targetSkillIdOrNull, goal, feedback) -> {
                    host.toast("🌱 AI 正在培养 Skill，请稍候…");
                    io.execute(() -> {
                        try {
                            JSONObject req = new JSONObject();
                            if (sessionIdOrNull != null && !sessionIdOrNull.isEmpty()) req.put("session_id", sessionIdOrNull);
                            if (targetSkillIdOrNull != null && !targetSkillIdOrNull.isEmpty()) req.put("target_skill_id", targetSkillIdOrNull);
                            if (goal != null && !goal.isEmpty()) req.put("goal", goal);
                            if (feedback != null && !feedback.isEmpty()) req.put("feedback", feedback);
                            JSONObject res = HarnessApi.cultivateSkill(req);
                            if (res.optBoolean("ok", false)) {
                                host.setCachedSkills(HarnessApi.listSkills());
                                JSONObject sk = res.optJSONObject("skill");
                                String newId = sk != null ? sk.optString("id") : "";
                                String newName = sk != null ? sk.optString("name", newId) : "Skill";
                                activity.runOnUiThread(() -> {
                                    host.refreshModelModePills();
                                    host.toast("🌱 培育成功：「" + newName + "」");
                                    if (!newId.isEmpty()) openSkillDetail(newId);
                                });
                            } else {
                                activity.runOnUiThread(() -> host.toast("培育失败: " + res.optString("error")));
                            }
                        } catch (Exception e) {
                            activity.runOnUiThread(() -> host.toast("培育失败: " + e.getMessage()));
                        }
                    });
                }
            ));
        });
    }

    private void openSkillEditor(JSONObject existingMetaOrNull, String existingInstructionsOrNull) {
        FeatureSheets.showSkillEditorSheet(activity, existingMetaOrNull, existingInstructionsOrNull, payload -> {
            io.execute(() -> {
                try {
                    JSONObject res = HarnessApi.saveSkill(payload);
                    if (res.optBoolean("ok", false)) {
                        host.setCachedSkills(HarnessApi.listSkills());
                        activity.runOnUiThread(() -> {
                            host.refreshModelModePills();
                            host.toast("Skill 已保存");
                        });
                    } else {
                        activity.runOnUiThread(() -> host.toast("保存失败: " + res.optString("error")));
                    }
                } catch (Exception e) {
                    activity.runOnUiThread(() -> host.toast("保存失败: " + e.getMessage()));
                }
            });
        });
    }

    void openPrivacyWebSettingsSheet() {
        io.execute(() -> {
            JSONObject cfgObj;
            try {
                JSONObject res = HarnessApi.getConfig();
                cfgObj = res.optJSONObject("config");
            } catch (Exception e) {
                cfgObj = null;
            }
            final JSONObject cfg = cfgObj != null ? cfgObj : new JSONObject();
            activity.runOnUiThread(() -> {
                UiSheets.BottomSheetHost sheetHost = new UiSheets.BottomSheetHost(activity);
                UiSheets.addHandle(activity, sheetHost.sheet);
                UiSheets.addSheetTitle(activity, sheetHost.sheet, "隐私护栏与联网搜索");

                UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(activity);
                LinearLayout body = new LinearLayout(activity);
                body.setOrientation(LinearLayout.VERTICAL);

                final boolean[] redactOn = {cfg.optBoolean("redact_pii_before_llm", false)};
                UiSheets.ToggleRowHolder redactRow = UiSheets.makeToggleRow(
                    activity,
                    "上云前自动脱敏 PII 与密钥",
                    "隐藏 sk-/ghp_/Bearer 令牌、银行卡号、身份证号及短信验证码",
                    redactOn[0]
                );
                redactRow.row.setOnClickListener(v -> {
                    redactOn[0] = !redactOn[0];
                    redactRow.setChecked(redactOn[0]);
                });
                UiSheets.addWithTopMargin(body, redactRow.row, 10);

                JSONArray pkgArr = cfg.optJSONArray("privacy_blocked_packages");
                StringBuilder pkgSb = new StringBuilder();
                if (pkgArr != null) {
                    for (int i = 0; i < pkgArr.length(); i++) {
                        String p = pkgArr.optString(i, "").trim();
                        if (!p.isEmpty()) {
                            if (pkgSb.length() > 0) pkgSb.append('\n');
                            pkgSb.append(p);
                        }
                    }
                }
                EditText pkgsEt = UiSheets.addDarkMultilineField(
                    activity,
                    body,
                    "隐私黑名单包名（每行一个，支持通配 *；命中时阻断 UI 树与截屏上云）",
                    pkgSb.toString(),
                    "com.agilebits.onepassword\ncom.icbc",
                    4
                );

                EditText searchProvEt = UiSheets.addDarkField(
                    activity,
                    body,
                    "联网搜索提供商（留空默认 DuckDuckGo 免 Key；可选 tavily / brave / searxng）",
                    cfg.optString("web_search_provider", ""),
                    "duckduckgo / tavily / brave / searxng",
                    InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI
                );
                EditText searchEndpointEt = UiSheets.addDarkField(
                    activity,
                    body,
                    "SearXNG 实例地址（仅 provider=searxng 时填写）",
                    cfg.optString("web_search_endpoint", ""),
                    "https://search.example.com",
                    InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI
                );
                boolean hasSearchKey = cfg.optBoolean("has_web_search_api_key", false);
                EditText searchKeyEt = UiSheets.addDarkField(
                    activity,
                    body,
                    "搜索 API Key（Tavily / Brave）",
                    "",
                    hasSearchKey ? "已保存（留空保持不变）" : "留空则使用免 Key 搜索",
                    InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD
                );
                EditText visionModelEt = UiSheets.addDarkField(
                    activity,
                    body,
                    "视觉兜底模型（主模型不支持识图时自动切换，如 openai:gpt-5.4 / gemini-2.5-pro）",
                    cfg.optString("vision_model", ""),
                    "留空则仅用当前主模型",
                    InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI
                );

                sv.addView(body, new FrameLayout.LayoutParams(
                    FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
                ));
                sheetHost.setScrollBody(sv, 0);

                TextView saveBtn = UiSheets.makePrimaryAction(activity, "保存设置");
                saveBtn.setOnClickListener(v -> {
                    try {
                        JSONObject req = new JSONObject();
                        req.put("redact_pii_before_llm", redactOn[0]);
                        JSONArray outPkgs = new JSONArray();
                        String rawPkgs = pkgsEt.getText() != null ? pkgsEt.getText().toString() : "";
                        for (String part : rawPkgs.split("[,\\n\\r]+")) {
                            String trimmed = part.trim();
                            if (!trimmed.isEmpty()) outPkgs.put(trimmed);
                        }
                        req.put("privacy_blocked_packages", outPkgs);
                        req.put("web_search_provider", searchProvEt.getText() != null ? searchProvEt.getText().toString().trim() : "");
                        req.put("web_search_endpoint", searchEndpointEt.getText() != null ? searchEndpointEt.getText().toString().trim() : "");
                        String rawKey = searchKeyEt.getText() != null ? searchKeyEt.getText().toString().trim() : "";
                        if (!rawKey.isEmpty()) {
                            req.put("web_search_api_key", rawKey);
                        }
                        req.put("vision_model", visionModelEt.getText() != null ? visionModelEt.getText().toString().trim() : "");
                        sheetHost.dialog.dismiss();
                        io.execute(() -> {
                            try {
                                JSONObject r = HarnessApi.saveConfigJson(req);
                                activity.runOnUiThread(() -> host.toast(r.optBoolean("ok", false) ? "已保存隐私与联网设置" : r.optString("error", "保存失败")));
                            } catch (Exception ex) {
                                activity.runOnUiThread(() -> host.toast("保存失败: " + ex.getMessage()));
                            }
                        });
                    } catch (Exception ex) {
                        host.toast("参数错误: " + ex.getMessage());
                    }
                });
                UiSheets.addWithTopMargin(sheetHost.sheet, saveBtn, 14);
                sheetHost.show();
            });
        });
    }

    void openAboutSheet() {
        io.execute(() -> {
            UiSheets.AboutInfo info = new UiSheets.AboutInfo();
            info.packageName = activity.getPackageName();
            try {
                PackageInfo pi = activity.getPackageManager().getPackageInfo(activity.getPackageName(), 0);
                long verCode = Build.VERSION.SDK_INT >= 28 ? pi.getLongVersionCode() : pi.versionCode;
                info.appVersion = pi.versionName + " (" + verCode + ")";
            } catch (Exception e) {
                info.appVersion = "0.5.3";
            }

            String manufacturer = Build.MANUFACTURER != null ? Build.MANUFACTURER : "";
            String model = Build.MODEL != null ? Build.MODEL : "Android";
            info.deviceModel = model.toLowerCase().startsWith(manufacturer.toLowerCase())
                ? model
                : (manufacturer + " " + model).trim();
            info.androidVersion = "Android " + Build.VERSION.RELEASE + " (SDK " + Build.VERSION.SDK_INT + ")";
            info.abi = (Build.SUPPORTED_ABIS != null && Build.SUPPORTED_ABIS.length > 0)
                ? Build.SUPPORTED_ABIS[0]
                : "arm64-v8a";
            DisplayMetrics dm = activity.getResources().getDisplayMetrics();
            info.screenResolution = dm.widthPixels + " × " + dm.heightPixels;
            info.kernelVersion = System.getProperty("os.version", "unknown");
            String bindAddr = DaemonManager.getBindAddr(activity);
            info.daemonStatus = host.isDaemonAlive() ? ("在线 (" + bindAddr + ")") : "离线";
            info.rootStatus = "检测中 / 未连接引擎";
            info.bridgeStatus = "按需启动（Shell 自动回退）";

            try {
                JSONObject devResp = HarnessApi.getDevice();
                JSONObject dev = devResp.optJSONObject("device");
                if (dev != null) {
                    String m = dev.optString("model", "");
                    if (!m.isEmpty()) info.deviceModel = m;
                    String av = dev.optString("android_version", "");
                    int sdk = dev.optInt("sdk_int", Build.VERSION.SDK_INT);
                    if (!av.isEmpty()) info.androidVersion = "Android " + av + " (SDK " + sdk + ")";
                    String a = dev.optString("abi", "");
                    if (!a.isEmpty()) info.abi = a;
                    JSONObject sc = dev.optJSONObject("screen");
                    if (sc != null && sc.optInt("width") > 0 && sc.optInt("height") > 0) {
                        info.screenResolution = sc.optInt("width") + " × " + sc.optInt("height");
                    }
                    info.rootStatus = dev.optBoolean("is_root_available", false)
                        ? "Root 已就绪 (uid=0)"
                        : "Shell 模式（未授权 Root）";
                    info.bridgeStatus = dev.optBoolean("dex_bridge_active", false)
                        ? "常驻 DEX 高速桥接已连接"
                        : "按需启动（Shell 自动回退）";
                    info.daemonStatus = "在线 (" + dev.optString("transport", "local") + " · " + bindAddr + ")";
                }
            } catch (Exception ignored) {
            }

            activity.runOnUiThread(() -> UiSheets.showAboutSheet(activity, info));
        });
    }

    void openFullSettings() {
        io.execute(() -> {
            JSONObject cur = new JSONObject();
            try {
                JSONObject r = HarnessApi.getConfig();
                if (r.optJSONObject("config") != null) cur = r.getJSONObject("config");
            } catch (Exception ignored) {
            }
            final JSONObject cfg = cur;
            activity.runOnUiThread(() -> UiSheets.showSettingsSheet(activity, cfg, (url, model, key, maxSteps, capSs, ghProxy, dialect) -> {
                io.execute(() -> {
                    try {
                        JSONObject res = HarnessApi.saveConfig(
                            url, model, key, host.getCurrentMode(), maxSteps, capSs,
                            null, null, null, null, ghProxy, dialect
                        );
                        if (res.optBoolean("ok", false)) {
                            host.syncDaemonState();
                            activity.runOnUiThread(() -> {
                                if (FloatingControlService.isRunning) {
                                    Intent i = new Intent(activity, FloatingControlService.class);
                                    i.setAction(FloatingControlService.ACTION_REFRESH_CONFIG);
                                    activity.startService(i);
                                }
                                host.toast("配置已保存");
                            });
                        } else {
                            activity.runOnUiThread(() -> host.toast("保存失败: " + res.optString("error")));
                        }
                    } catch (Exception e) {
                        activity.runOnUiThread(() -> host.toast("保存失败: " + e.getMessage()));
                    }
                });
            }));
        });
    }

    void openLogsSheet() {
        io.execute(() -> {
            String log = DaemonManager.readLogTail(activity, 6000);
            activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "Rust 引擎日志", log));
        });
    }

    void openVirtualDisplaySheet() {
        io.execute(() -> {
            try {
                JSONObject st = HarnessApi.getVirtualDisplay();
                Bitmap preview = st.optBoolean("active", false)
                    ? HarnessApi.fetchVirtualDisplayScreenshot()
                    : null;
                final boolean previewVisible = FloatingControlService.isVDisplayPreviewVisible();
                activity.runOnUiThread(() -> GeekSheets.showVirtualDisplaySheet(activity, st, preview, previewVisible, op -> {
                    if ("refresh".equals(op)) {
                        openVirtualDisplaySheet();
                        return;
                    }
                    if ("show_preview".equals(op)) {
                        host.showVirtualDisplayPreview();
                        return;
                    }
                    if ("hide_preview".equals(op)) {
                        host.hideVirtualDisplayPreview();
                        return;
                    }
                    io.execute(() -> {
                        try {
                            JSONObject res = HarnessApi.controlVirtualDisplay(op, null, null, null);
                            activity.runOnUiThread(() -> {
                                host.toast("虚拟屏操作 " + op + " 完成");
                                if (res.optBoolean("ok", false)) {
                                    openVirtualDisplaySheet();
                                }
                            });
                        } catch (Exception e) {
                            activity.runOnUiThread(() -> host.toast("虚拟屏操作失败: " + e.getMessage()));
                        }
                    });
                }));
            } catch (Exception e) {
                activity.runOnUiThread(() -> host.toast("查询虚拟屏失败: " + e.getMessage()));
            }
        });
    }

    void openForensicsSheet() {
        host.toast("正在采样 3 秒功耗、唤醒与帧率数据…");
        io.execute(() -> {
            try {
                JSONObject res = HarnessApi.runForensics("all", null, 3);
                String text = res.optBoolean("ok", false)
                    ? res.optString("report", "(empty)")
                    : ("诊断失败: " + res.optString("error", "unknown"));
                activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "功耗 · 唤醒 · 帧率法医诊断", text));
            } catch (Exception e) {
                activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "诊断失败", e.getMessage()));
            }
        });
    }

    void openMcpAndSdkSheet() {
        io.execute(() -> {
            StringBuilder sb = new StringBuilder();
            try {
                JSONObject dev = HarnessApi.getDevStatus();
                sb.append("=== 本机原生编译链 & LSPosed SDK ===\n");
                sb.append("sdk_dir: ").append(dev.optString("sdk_dir", "/data/local/tmp/mh-sdk")).append("\n");
                sb.append("核心工具链 (aapt2/ecj/d8/apksigner): ").append(dev.optBoolean("ready", false) ? "已就绪" : "缺失").append("\n");
                sb.append("Xposed API 82 (compileOnly LSPosed): ").append(dev.optBoolean("xposed_ready", false) ? "已就绪" : "缺失").append("\n");
                JSONArray projs = dev.optJSONArray("projects");
                sb.append("已有工程数: ").append(projs != null ? projs.length() : 0).append("\n\n");
            } catch (Exception e) {
                sb.append("SDK 状态查询失败: ").append(e.getMessage()).append("\n\n");
            }
            try {
                JSONObject mcp = HarnessApi.getMcpInfo();
                sb.append("=== 标准 MCP Server 接入指南 ===\n");
                sb.append("协议版本: ").append(mcp.optString("protocol_version", "2024-11-05")).append("\n");
                sb.append("HTTP Endpoint: ").append(mcp.optString("endpoint")).append("\n");
                sb.append("ADB 端口转发: ").append(mcp.optString("adb_forward_cmd")).append("\n");
                sb.append("工具数: ").append(mcp.optInt("tools_count", 10)).append("\n\n");
                sb.append("可直接粘贴到 Cursor / Claude Code / Antigravity 的配置:\n");
                JSONObject cfg = mcp.optJSONObject("client_config");
                sb.append(cfg != null ? cfg.toString(2) : "{}").append("\n");
            } catch (Exception e) {
                sb.append("MCP 信息查询失败: ").append(e.getMessage()).append("\n");
            }
            final String out = sb.toString();
            activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "MCP Server & LSPosed SDK", out));
        });
    }

    void openServerPortSheet() {
        DaemonManager.init(activity);
        GeekSheets.showServerPortSheet(
            activity,
            DaemonManager.getBindHost(activity),
            DaemonManager.getPort(activity),
            (bindHost, port) -> {
                if ("0.0.0.0".equals(bindHost)) {
                    activity.runOnUiThread(host::requestLocalNetworkPermissionIfNeeded);
                }
                io.execute(() -> {
                    try {
                        DaemonManager.setServerBind(activity, bindHost, port);
                        host.updateEngineStatus(false, "正在切换端口至 " + DaemonManager.getBindAddr(activity) + " 并重启引擎…");
                        String msg = DaemonManager.startDaemon(activity);
                        HarnessEventHub.forceReconnect();
                        if (FloatingControlService.isRunning) {
                            Intent i = new Intent(activity, FloatingControlService.class);
                            i.setAction(FloatingControlService.ACTION_REFRESH_CONFIG);
                            activity.startService(i);
                        }
                        host.syncDaemonState();
                        activity.runOnUiThread(() -> host.toast("已切换端口为 " + DaemonManager.getBindAddr(activity) + " · " + msg));
                    } catch (Exception e) {
                        activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "端口切换失败", e.getMessage()));
                    }
                });
            }
        );
    }

    void openLocalLlmSheet() {
        LocalLlmSheet.show(activity, io, host::toast);
    }

    void openPairingSecuritySheet() {
        DaemonManager.init(activity);
        PairingSecuritySheet.show(activity, io, new PairingSecuritySheet.HostCallbacks() {
            @Override
            public void onRestartEngine(String notice, Runnable onFailureRollback) {
                io.execute(() -> {
                    try {
                        host.updateEngineStatus(false, notice);
                        String msg = DaemonManager.startDaemon(activity);
                        HarnessEventHub.forceReconnect();
                        if (FloatingControlService.isRunning) {
                            Intent i = new Intent(activity, FloatingControlService.class);
                            i.setAction(FloatingControlService.ACTION_REFRESH_CONFIG);
                            activity.startService(i);
                        }
                        host.syncDaemonState();
                        activity.runOnUiThread(() -> host.toast(msg));
                    } catch (Exception e) {
                        if (onFailureRollback != null) {
                            onFailureRollback.run();
                        }
                        activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "引擎重启失败", e.getMessage()));
                    }
                });
            }

            @Override
            public void toast(String msg) {
                host.toast(msg);
            }
        });
    }

    void openKvmSheet(boolean withCamera) {
        io.execute(() -> {
            try {
                JSONObject st = HarnessApi.getKvmStatus();
                Bitmap camBmp = withCamera ? HarnessApi.fetchKvmCameraFrame("back") : null;
                activity.runOnUiThread(() -> GeekSheets.showKvmSheet(activity, st, camBmp, new GeekSheets.KvmActionCallback() {
                    @Override
                    public void onRefresh(boolean cam) {
                        openKvmSheet(cam);
                    }

                    @Override
                    public void onStartAiPrompt(String prompt) {
                        host.sendTask(prompt);
                    }

                    @Override
                    public void onGadgetProfile(String profile, String isoPath) {
                        io.execute(() -> {
                            try {
                                JSONObject r = HarnessApi.controlKvmGadget(profile, false, "rel", isoPath, true, true);
                                boolean ok = r.optBoolean("ok", false);
                                String out = ok ? r.optString("output", "OK") : ("失败: " + r.optString("error"));
                                host.syncDaemonState();
                                activity.runOnUiThread(() -> {
                                    if (ok && "restore".equalsIgnoreCase(profile)) {
                                        host.toast("✅ 已安全恢复手机默认 USB（UDC 已重绑）");
                                    } else if (ok) {
                                        host.toast("USB Gadget 已更新");
                                        UiSheets.showTextSheet(activity, "USB Gadget (" + profile + ")", out);
                                    } else {
                                        host.toast("操作失败");
                                        UiSheets.showTextSheet(activity, "USB Gadget (" + profile + ") 失败", out);
                                    }
                                });
                            } catch (Exception e) {
                                activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "USB Gadget 失败", e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onIsoOp(String operation, String isoPath) {
                        io.execute(() -> {
                            try {
                                JSONObject r = HarnessApi.controlKvmIso(operation, isoPath, true, true, 256);
                                String out = r.optBoolean("ok", false) ? r.optString("output", "OK") : ("失败: " + r.optString("error"));
                                host.syncDaemonState();
                                activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "ISO 管理 (" + operation + ")", out));
                            } catch (Exception e) {
                                activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "ISO 操作失败", e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onSendKey(String keys, int repeat) {
                        io.execute(() -> {
                            try {
                                JSONObject r = HarnessApi.sendKvmHidKey(keys, repeat);
                                activity.runOnUiThread(() -> host.toast(r.optBoolean("ok", false) ? ("已发送: " + keys) : ("失败: " + r.optString("error"))));
                            } catch (Exception e) {
                                activity.runOnUiThread(() -> host.toast("HID 失败: " + e.getMessage()));
                            }
                        });
                    }

                    @Override
                    public void onTypeText(String text, boolean pressEnter) {
                        io.execute(() -> {
                            try {
                                JSONObject r = HarnessApi.sendKvmHidType(text, pressEnter);
                                activity.runOnUiThread(() -> host.toast(r.optBoolean("ok", false) ? "已物理输入命令" : ("失败: " + r.optString("error"))));
                            } catch (Exception e) {
                                activity.runOnUiThread(() -> host.toast("HID 输入失败: " + e.getMessage()));
                            }
                        });
                    }
                }));
            } catch (Exception e) {
                activity.runOnUiThread(() -> host.toast("查询 KVM 状态失败: " + e.getMessage()));
            }
        });
    }

    private static String clipForAiPrompt(String text, int maxChars) {
        if (text == null) return "";
        String t = text.trim();
        if (t.length() <= maxChars) return t;
        return t.substring(0, maxChars) + "\n...(已截断，其余部分可按需继续调用工具查询)";
    }

    void openPilotSheet() {
        io.execute(() -> {
            JSONObject st;
            try {
                st = HarnessApi.pilotStatus();
            } catch (Exception e) {
                st = new JSONObject();
            }
            final JSONObject finalSt = st;
            activity.runOnUiThread(() -> GeekSheets.showPilotSheet(activity, finalSt, new GeekSheets.PilotActionCallback() {
                @Override
                public void onRefresh() {
                    openPilotSheet();
                }

                @Override
                public void onStartAiPrompt(String prompt) {
                    host.sendTask(prompt);
                }

                @Override
                public void onAnalyze(String pkg, String mode, String query) {
                    host.toast("正在纯 Rust 离线解析 " + pkg + "…");
                    io.execute(() -> {
                        try {
                            String cls = null;
                            String mth = null;
                            String q = query;
                            if ("inspect_class".equals(mode)) {
                                cls = query;
                                q = null;
                            } else if ("disassemble_method".equals(mode)) {
                                int hash = query.indexOf('#');
                                if (hash > 0) {
                                    cls = query.substring(0, hash).trim();
                                    mth = query.substring(hash + 1).trim();
                                } else {
                                    cls = query;
                                    mth = "";
                                }
                                q = null;
                            }
                            JSONObject r = HarnessApi.pilotAnalyzeApk(pkg, mode, q, cls, mth, 35);
                            boolean ok = r.optBoolean("ok", false);
                            String out = ok ? r.optString("report", "") : ("分析失败: " + r.optString("error"));
                            activity.runOnUiThread(() -> {
                                if (!ok) {
                                    UiSheets.showTextSheet(activity, "LSPilot 分析失败: " + pkg, out);
                                    return;
                                }
                                String clipped = clipForAiPrompt(out, 5000);
                                UiSheets.showTextSheetWithActions(
                                    activity,
                                    "LSPilot 分析: " + pkg,
                                    out,
                                    "🤖 AI 解读/翻译",
                                    () -> host.sendTask(
                                        "请帮我用通俗易懂的中文解读下面这段针对 `" + pkg + "`（模式 `" + mode + "`）的 LSPilot 纯 Rust 静态分析/反汇编结果；如果是 Dalvik 字节码，请还原为等价 Java 伪代码并说明关键分支、参数和返回值：\n\n```\n"
                                            + clipped + "\n```"
                                    ),
                                    "⚡ AI 起草 Hook",
                                    () -> host.sendTask(
                                        "我刚对 `" + pkg + "` 运行了 LSPilot 静态分析（模式 `" + mode + "`），结果如下。请基于这些线索按需进一步调用 pilot_analyze_apk 查清完整类名、参数签名与真实逻辑，并用 ask_user 向我确认方案后，起草并部署安全的只读 Trace 或动态 Hook：\n\n```\n"
                                            + clipped + "\n```"
                                    )
                                );
                            });
                        } catch (Exception e) {
                            activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "LSPilot 分析失败", e.getMessage()));
                        }
                    });
                }

                @Override
                public void onListRulesAndScripts(String pkg) {
                    io.execute(() -> {
                        try {
                            JSONObject rulesResp = HarnessApi.pilotGetRules(pkg);
                            JSONObject scriptsResp;
                            try {
                                scriptsResp = HarnessApi.pilotManageScripts("list", pkg, null, false);
                            } catch (Exception ex) {
                                scriptsResp = new JSONObject().put("error", ex.getMessage());
                            }
                            JSONArray rulesArr = rulesResp.optJSONArray("rules");
                            JSONArray scriptsArr = scriptsResp.optJSONArray("scripts");
                            int rCnt = rulesArr != null ? rulesArr.length() : 0;
                            int sCnt = scriptsArr != null ? scriptsArr.length() : 0;

                            StringBuilder sb = new StringBuilder();
                            sb.append("应用包名: ").append(pkg)
                              .append("\n声明式热规则: ").append(rCnt).append(" 条 · 动态 DEX 脚本: ").append(sCnt).append(" 个\n\n");
                            sb.append("=== 声明式热 Hook 规则 (rules.json) ===\n");
                            sb.append(rulesResp.toString(2)).append("\n\n");
                            sb.append("=== 动态单文件 DEX 脚本 (scripts/*.dex) ===\n");
                            sb.append(scriptsResp.toString(2));
                            final String text = sb.toString();
                            final String clipped = clipForAiPrompt(text, 5000);
                            activity.runOnUiThread(() -> UiSheets.showTextSheetWithActions(
                                activity,
                                "Hook 规则与脚本: " + pkg,
                                text,
                                "🤖 AI 审查规则与脚本",
                                () -> host.sendTask(
                                    "请帮我审查目标应用 `" + pkg + "` 当前挂载的 LSPilot 规则与动态脚本，用通俗中文解释每条规则/脚本的作用、是否存在失效或冲突风险，并在需要时协助我调整或清理：\n\n```json\n"
                                        + clipped + "\n```"
                                ),
                                "🛡️ AI 协助调优/清理",
                                () -> host.sendTask(
                                    "请结合 `" + pkg + "` 当前的 LSPilot 规则、脚本和最近日志（可先调用 pilot_read_logs），帮我检查是否需要启停、修改或清理某条 Hook，并在动手前通过 ask_user 与我确认。"
                                )
                            ));
                        } catch (Exception e) {
                            activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "读取规则与脚本失败", e.getMessage()));
                        }
                    });
                }

                @Override
                public void onAddTraceRule(String pkg, String className, String methodName, boolean restart) {
                    io.execute(() -> {
                        try {
                            JSONObject rule = new JSONObject();
                            rule.put("id", "trace_" + (System.currentTimeMillis() % 100000));
                            rule.put("enabled", true);
                            rule.put("class_name", className);
                            rule.put("method_name", methodName);
                            rule.put("action", "trace");
                            rule.put("include_stack", true);
                            JSONObject r = HarnessApi.pilotManageRules("upsert", pkg, rule.toString(), null, null, restart);
                            final String text = r.toString(2);
                            activity.runOnUiThread(() -> UiSheets.showTextSheetWithActions(
                                activity,
                                "LSPilot 规则已同步",
                                text,
                                "📋 让 AI 查看并解读日志",
                                () -> host.sendTask(
                                    "我刚对 `" + pkg + "` 的 `" + className + "." + methodName + "` 下发了一条只读 Trace 规则。请调用 pilot_read_logs 读取运行日志，告诉我 Hook 是否已经成功触发并解释打印出的参数与调用栈。"
                                ),
                                null,
                                null
                            ));
                        } catch (Exception e) {
                            activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "同步规则失败", e.getMessage()));
                        }
                    });
                }

                @Override
                public void onReadLogs(String pkg) {
                    io.execute(() -> {
                        try {
                            JSONObject r = HarnessApi.pilotReadLogs(pkg, 120);
                            boolean ok = r.optBoolean("ok", false);
                            String out = ok ? r.optString("log", "") : ("读取失败: " + r.optString("error"));
                            activity.runOnUiThread(() -> {
                                if (!ok) {
                                    UiSheets.showTextSheet(activity, "LSPilot 日志读取失败", out);
                                    return;
                                }
                                String clipped = clipForAiPrompt(out, 5000);
                                UiSheets.showTextSheetWithActions(
                                    activity,
                                    "LSPilot 日志: " + pkg,
                                    out,
                                    "🩺 AI 诊断日志",
                                    () -> host.sendTask(
                                        "请帮我诊断下面这段 `" + pkg + "` 的 LSPilot 运行日志（必要时联查 pilot_status / pilot_rules / dev_read_logcat），判断 Hook 是否已加载命中、有没有报错或未勾作用域，并用大白话解读输出的参数/返回值：\n\n```\n"
                                            + clipped + "\n```"
                                    ),
                                    "🛡️ AI 协助修复/回滚",
                                    () -> host.sendTask(
                                        "下面是我读取到的 `" + pkg + "` LSPilot 日志，似乎存在异常或未生效情况。请调用 pilot_status / pilot_rules / pilot_scripts / dev_read_logcat 定位根因，并通过 ask_user 询问我是自动修复还是清空回滚：\n\n```\n"
                                            + clipped + "\n```"
                                    )
                                );
                            });
                        } catch (Exception e) {
                            activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "读取日志失败", e.getMessage()));
                        }
                    });
                }

                @Override
                public void onCleanupPackage(String pkg) {
                    host.toast("正在清空 " + pkg + " 的 Hook 规则与动态脚本…");
                    io.execute(() -> {
                        try {
                            JSONObject r = HarnessApi.pilotCleanupPackage(pkg, true);
                            boolean ok = r.optBoolean("ok", false);
                            activity.runOnUiThread(() -> {
                                if (ok) {
                                    host.toast("✅ 已彻底清空 " + pkg + " 的全部规则与动态脚本");
                                } else {
                                    UiSheets.showTextSheet(activity, "清空失败", r.optString("error", "unknown"));
                                }
                            });
                        } catch (Exception e) {
                            activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "清空失败", e.getMessage()));
                        }
                    });
                }
            }));
        });
    }
}
