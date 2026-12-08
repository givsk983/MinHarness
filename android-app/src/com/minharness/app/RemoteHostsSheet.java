package com.minharness.app;

import android.app.Activity;
import android.graphics.Typeface;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.concurrent.ExecutorService;

/**
 * Dedicated native bottom-sheet manager for v0.5.2 M2 Desktop / NAS cooperation:
 * External HTTP/SSE MCP Fleet (groups, tags, allowlists, batch probe) and
 * key-only BatchMode SSH hosts (strictly forbids passwords).
 */
public final class RemoteHostsSheet {
    public interface ToastCallback {
        void onToast(String msg);
    }

    private RemoteHostsSheet() {}

    public static void show(Activity activity, ExecutorService io, ToastCallback toastCb) {
        if (activity == null) return;
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(activity);
        UiSheets.addHandle(activity, host.sheet);
        UiSheets.addSheetTitle(activity, host.sheet, "桌面 / NAS 协同主机（MCP + SSH）");

        // Top Tab Bar + Batch Probe button
        LinearLayout topBar = new LinearLayout(activity);
        topBar.setOrientation(LinearLayout.HORIZONTAL);
        topBar.setGravity(Gravity.CENTER_VERTICAL);

        TextView tabMcp = Theme.pillChip(activity, "外部 MCP Fleet", Theme.GREEN_BG, Theme.BRAND, Theme.BRAND);
        TextView tabSsh = Theme.pillChip(activity, "受控 SSH 主机", Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
        TextView probeAllBtn = Theme.pillChip(activity, "⚡ 批量探测", Theme.SURFACE_2, Theme.HAIRLINE, Theme.TEXT);

        LinearLayout.LayoutParams tLp1 = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        tLp1.rightMargin = Theme.dp(activity, 8);
        LinearLayout.LayoutParams tLp2 = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
        );
        View spacer = new View(activity);
        LinearLayout.LayoutParams spLp = new LinearLayout.LayoutParams(0, 1, 1f);
        topBar.addView(tabMcp, tLp1);
        topBar.addView(tabSsh, tLp2);
        topBar.addView(spacer, spLp);
        topBar.addView(probeAllBtn);
        UiSheets.addWithTopMargin(host.sheet, topBar, 4);

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(activity);
        LinearLayout root = new LinearLayout(activity);
        root.setOrientation(LinearLayout.VERTICAL);

        int cp = Theme.dp(activity, 12);

        // === Tab 1: External MCP Fleet ===
        LinearLayout mcpPane = new LinearLayout(activity);
        mcpPane.setOrientation(LinearLayout.VERTICAL);

        TextView mcpBanner = new TextView(activity);
        mcpBanner.setText("正在加载外部 MCP 服务列表...");
        mcpBanner.setTextColor(Theme.TEXT_SOFT);
        mcpBanner.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        mcpBanner.setLineSpacing(0f, 1.25f);
        mcpBanner.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
        mcpBanner.setPadding(cp, cp, cp, cp);
        UiSheets.addWithTopMargin(mcpPane, mcpBanner, 6);

        TextView mcpToggleFormBtn = UiSheets.makeSecondaryAction(activity, "+ 添加 / 编辑外部 MCP 服务");
        UiSheets.addWithTopMargin(mcpPane, mcpToggleFormBtn, 10);

        LinearLayout mcpForm = new LinearLayout(activity);
        mcpForm.setOrientation(LinearLayout.VERTICAL);
        mcpForm.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
        mcpForm.setPadding(cp, cp, cp, cp);
        mcpForm.setVisibility(View.GONE);
        UiSheets.addWithTopMargin(mcpPane, mcpForm, 8);

        mcpToggleFormBtn.setOnClickListener(v ->
            mcpForm.setVisibility(mcpForm.getVisibility() == View.VISIBLE ? View.GONE : View.VISIBLE)
        );

        EditText mcpIdEt = UiSheets.addDarkField(activity, mcpForm, "Server ID（2..48 英文/数字/_/-）", "", "例如：mac_studio", InputType.TYPE_CLASS_TEXT);
        EditText mcpNameEt = UiSheets.addDarkField(activity, mcpForm, "显示名称", "", "例如：Mac Studio 本地工具", InputType.TYPE_CLASS_TEXT);
        EditText mcpEndpointEt = UiSheets.addDarkField(activity, mcpForm, "Endpoint URL", "", "http://192.168.1.20:8080/mcp", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        EditText mcpTokenEt = UiSheets.addDarkField(activity, mcpForm, "Bearer Token（编辑留空保持原值）", "", "可选鉴权令牌", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);

        UiSheets.addSectionLabel(activity, mcpForm, "主机分组");
        final String[] mcpGroup = {"desktop"};
        LinearLayout mcpGroupRow = new LinearLayout(activity);
        mcpGroupRow.setOrientation(LinearLayout.HORIZONTAL);
        UiSheets.addWithTopMargin(mcpForm, mcpGroupRow, 6);
        String[] groupKeys = {"desktop", "nas", "server"};
        TextView[] mcpGroupChips = makeGroupChips(activity, mcpGroupRow, groupKeys, mcpGroup);

        EditText mcpTagsEt = UiSheets.addDarkField(activity, mcpForm, "标签（逗号分隔）", "", "work,macos,local", InputType.TYPE_CLASS_TEXT);
        EditText mcpAllowEt = UiSheets.addDarkField(activity, mcpForm, "工具白名单（逗号分隔，支持 prefix*，留空不限制）", "", "fs_*,git_status", InputType.TYPE_CLASS_TEXT);
        EditText mcpDescEt = UiSheets.addDarkField(activity, mcpForm, "用途说明", "", "桌面文件与构建工具服务", InputType.TYPE_CLASS_TEXT);

        final boolean[] mcpEnabled = {true};
        UiSheets.ToggleRowHolder mcpEnabledRow = UiSheets.makeToggleRow(activity, "启用此 MCP 服务", "关闭后 Agent 不会自动探测或调用该节点", true);
        mcpEnabledRow.row.setOnClickListener(v -> {
            mcpEnabled[0] = !mcpEnabled[0];
            mcpEnabledRow.setChecked(mcpEnabled[0]);
        });
        UiSheets.addWithTopMargin(mcpForm, mcpEnabledRow.row, 10);

        TextView mcpSaveBtn = UiSheets.makePrimaryAction(activity, "保存 MCP 服务");
        UiSheets.addWithTopMargin(mcpForm, mcpSaveBtn, 12);

        UiSheets.addSectionLabel(activity, mcpPane, "已接入 MCP 节点");
        LinearLayout mcpListBox = new LinearLayout(activity);
        mcpListBox.setOrientation(LinearLayout.VERTICAL);
        UiSheets.addWithTopMargin(mcpPane, mcpListBox, 6);

        // === Tab 2: Controlled SSH Hosts ===
        LinearLayout sshPane = new LinearLayout(activity);
        sshPane.setOrientation(LinearLayout.VERTICAL);
        sshPane.setVisibility(View.GONE);

        TextView sshBanner = new TextView(activity);
        sshBanner.setText("安全护栏：强制公钥 BatchMode=yes（严禁密码登录）；只读诊断支持本会话放行，写操作/提权强制人工审批，高危命令直接阻断。");
        sshBanner.setTextColor(Theme.AMBER);
        sshBanner.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        sshBanner.setLineSpacing(0f, 1.25f);
        sshBanner.setBackground(Theme.rounded(activity, Theme.AMBER_BG, Theme.AMBER, 14));
        sshBanner.setPadding(cp, cp, cp, cp);
        UiSheets.addWithTopMargin(sshPane, sshBanner, 6);

        TextView sshToggleFormBtn = UiSheets.makeSecondaryAction(activity, "+ 登记 / 编辑公钥 SSH 主机");
        UiSheets.addWithTopMargin(sshPane, sshToggleFormBtn, 10);

        LinearLayout sshForm = new LinearLayout(activity);
        sshForm.setOrientation(LinearLayout.VERTICAL);
        sshForm.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
        sshForm.setPadding(cp, cp, cp, cp);
        sshForm.setVisibility(View.GONE);
        UiSheets.addWithTopMargin(sshPane, sshForm, 8);

        sshToggleFormBtn.setOnClickListener(v ->
            sshForm.setVisibility(sshForm.getVisibility() == View.VISIBLE ? View.GONE : View.VISIBLE)
        );

        EditText sshIdEt = UiSheets.addDarkField(activity, sshForm, "Host ID（2..48 英文/数字/_/-）", "", "例如：nas_main", InputType.TYPE_CLASS_TEXT);
        EditText sshNameEt = UiSheets.addDarkField(activity, sshForm, "显示名称", "", "例如：群晖 NAS", InputType.TYPE_CLASS_TEXT);
        EditText sshHostEt = UiSheets.addDarkField(activity, sshForm, "主机 IP 或域名", "", "192.168.1.50", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        EditText sshPortEt = UiSheets.addDarkField(activity, sshForm, "SSH 端口", "22", "22", InputType.TYPE_CLASS_NUMBER);
        EditText sshUserEt = UiSheets.addDarkField(activity, sshForm, "登录用户名", "", "admin", InputType.TYPE_CLASS_TEXT);
        EditText sshKeyEt = UiSheets.addDarkField(activity, sshForm, "本机私钥路径（不可填私钥正文）", "", "/data/local/tmp/.ssh/id_ed25519", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);

        UiSheets.addSectionLabel(activity, sshForm, "主机分组");
        final String[] sshGroup = {"nas"};
        LinearLayout sshGroupRow = new LinearLayout(activity);
        sshGroupRow.setOrientation(LinearLayout.HORIZONTAL);
        UiSheets.addWithTopMargin(sshForm, sshGroupRow, 6);
        TextView[] sshGroupChips = makeGroupChips(activity, sshGroupRow, groupKeys, sshGroup);

        EditText sshTagsEt = UiSheets.addDarkField(activity, sshForm, "标签（逗号分隔）", "", "docker,storage", InputType.TYPE_CLASS_TEXT);
        EditText sshKnownHostsEt = UiSheets.addDarkField(activity, sshForm, "known_hosts 路径（可选）", "", "/data/local/tmp/.ssh/known_hosts", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        EditText sshTimeoutEt = UiSheets.addDarkField(activity, sshForm, "默认命令超时（秒，3..300）", "30", "30", InputType.TYPE_CLASS_NUMBER);
        EditText sshDescEt = UiSheets.addDarkField(activity, sshForm, "用途说明", "", "家庭 NAS 容器与存储诊断", InputType.TYPE_CLASS_TEXT);

        final boolean[] sshVerify = {true};
        UiSheets.ToggleRowHolder sshVerifyRow = UiSheets.makeToggleRow(activity, "校验 known_hosts 主机指纹", "开启时强制 StrictHostKeyChecking=yes", true);
        sshVerifyRow.row.setOnClickListener(v -> {
            sshVerify[0] = !sshVerify[0];
            sshVerifyRow.setChecked(sshVerify[0]);
        });
        UiSheets.addWithTopMargin(sshForm, sshVerifyRow.row, 10);

        final boolean[] sshEnabled = {true};
        UiSheets.ToggleRowHolder sshEnabledRow = UiSheets.makeToggleRow(activity, "启用此 SSH 主机", "关闭后拒绝远程执行并跳过批量探测", true);
        sshEnabledRow.row.setOnClickListener(v -> {
            sshEnabled[0] = !sshEnabled[0];
            sshEnabledRow.setChecked(sshEnabled[0]);
        });
        UiSheets.addWithTopMargin(sshForm, sshEnabledRow.row, 8);

        TextView sshSaveBtn = UiSheets.makePrimaryAction(activity, "保存公钥 SSH 主机");
        UiSheets.addWithTopMargin(sshForm, sshSaveBtn, 12);

        UiSheets.addSectionLabel(activity, sshPane, "已登记 SSH 主机");
        LinearLayout sshListBox = new LinearLayout(activity);
        sshListBox.setOrientation(LinearLayout.VERTICAL);
        UiSheets.addWithTopMargin(sshPane, sshListBox, 6);

        root.addView(mcpPane);
        root.addView(sshPane);
        sv.addView(root, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 8);

        final int[] activeTab = {0};
        Runnable syncTabs = () -> {
            boolean isMcp = activeTab[0] == 0;
            mcpPane.setVisibility(isMcp ? View.VISIBLE : View.GONE);
            sshPane.setVisibility(isMcp ? View.GONE : View.VISIBLE);
            tabMcp.setBackground(Theme.rounded(activity, isMcp ? Theme.GREEN_BG : Theme.CODE_BG, isMcp ? Theme.BRAND : Theme.HAIRLINE, 99));
            tabMcp.setTextColor(isMcp ? Theme.BRAND : Theme.TEXT_SOFT);
            tabSsh.setBackground(Theme.rounded(activity, !isMcp ? Theme.GREEN_BG : Theme.CODE_BG, !isMcp ? Theme.BRAND : Theme.HAIRLINE, 99));
            tabSsh.setTextColor(!isMcp ? Theme.BRAND : Theme.TEXT_SOFT);
        };
        tabMcp.setOnClickListener(v -> {
            activeTab[0] = 0;
            syncTabs.run();
        });
        tabSsh.setOnClickListener(v -> {
            activeTab[0] = 1;
            syncTabs.run();
        });

        final Runnable[] refreshHolder = new Runnable[1];
        refreshHolder[0] = () -> io.execute(() -> {
            try {
                JSONArray mcpArr = HarnessApi.listMcpClients();
                JSONArray sshArr = HarnessApi.listSshHosts();
                activity.runOnUiThread(() -> {
                    renderMcpList(
                        activity, io, toastCb, mcpBanner, mcpListBox, mcpArr,
                        mcpForm, mcpIdEt, mcpNameEt, mcpEndpointEt, mcpTokenEt,
                        mcpGroup, mcpGroupChips, groupKeys, mcpTagsEt, mcpAllowEt, mcpDescEt,
                        mcpEnabled, mcpEnabledRow, refreshHolder[0]
                    );
                    renderSshList(
                        activity, io, toastCb, sshListBox, sshArr,
                        sshForm, sshIdEt, sshNameEt, sshHostEt, sshPortEt, sshUserEt, sshKeyEt,
                        sshGroup, sshGroupChips, groupKeys, sshTagsEt, sshKnownHostsEt, sshTimeoutEt, sshDescEt,
                        sshVerify, sshVerifyRow, sshEnabled, sshEnabledRow, refreshHolder[0]
                    );
                });
            } catch (Exception e) {
                activity.runOnUiThread(() -> {
                    mcpBanner.setText("读取协同主机失败: " + e.getMessage());
                    mcpBanner.setTextColor(Theme.RED);
                });
            }
        });

        probeAllBtn.setOnClickListener(v -> {
            boolean isMcp = activeTab[0] == 0;
            if (toastCb != null) toastCb.onToast(isMcp ? "正在并发探测全部 MCP 节点..." : "正在并发探测全部 SSH 主机...");
            io.execute(() -> {
                try {
                    JSONObject res = isMcp ? HarnessApi.probeAllMcpClients(null) : HarnessApi.probeAllSshHosts(null);
                    int total = res.optInt("total", 0);
                    int online = res.optInt("online", 0);
                    JSONArray reports = res.optJSONArray("reports");
                    StringBuilder sb = new StringBuilder();
                    sb.append(isMcp ? "MCP Fleet " : "SSH Fleet ")
                      .append("在线：").append(online).append(" / ").append(total).append("\n\n");
                    if (reports != null) {
                        for (int i = 0; i < reports.length(); i++) {
                            JSONObject r = reports.optJSONObject(i);
                            if (r == null) continue;
                            boolean ok = r.optBoolean("ok", false);
                            String id = isMcp ? r.optString("server_id") : r.optString("host_id");
                            String grp = r.optString("group", "server");
                            long ms = r.optLong("latency_ms", 0);
                            sb.append(ok ? "[在线] " : "[失败] ")
                              .append(id).append(" [").append(grp).append("] ");
                            if (ok) {
                                if (isMcp) {
                                    sb.append(r.optInt("tools_count", 0)).append(" 个工具 · ").append(ms).append("ms");
                                } else {
                                    sb.append(r.optString("remote_banner", "")).append(" · ").append(ms).append("ms");
                                }
                            } else {
                                sb.append(r.optString("error", "探测失败"));
                            }
                            sb.append("\n");
                        }
                    }
                    String reportText = sb.toString().trim();
                    activity.runOnUiThread(() -> {
                        UiSheets.showTextSheet(activity, isMcp ? "MCP Fleet 探测结果" : "SSH 主机探测结果", reportText);
                        refreshHolder[0].run();
                    });
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("批量探测失败: " + e.getMessage());
                    });
                }
            });
        });

        mcpSaveBtn.setOnClickListener(v -> {
            String id = textOf(mcpIdEt);
            String endpoint = textOf(mcpEndpointEt);
            if (id.isEmpty() || endpoint.isEmpty()) {
                if (toastCb != null) toastCb.onToast("请填写 Server ID 与 Endpoint URL");
                return;
            }
            JSONObject body = new JSONObject();
            try {
                body.put("id", id);
                body.put("name", textOf(mcpNameEt));
                body.put("endpoint", endpoint);
                String tok = textOf(mcpTokenEt);
                if (!tok.isEmpty()) body.put("bearer_token", tok);
                body.put("group", mcpGroup[0]);
                body.put("tags", splitCsv(textOf(mcpTagsEt)));
                body.put("tool_allowlist", splitCsv(textOf(mcpAllowEt)));
                body.put("description", textOf(mcpDescEt));
                body.put("enabled", mcpEnabled[0]);
            } catch (Exception ignored) {
                return;
            }
            io.execute(() -> {
                try {
                    JSONObject res = HarnessApi.saveMcpClient(body);
                    boolean ok = res.optBoolean("ok", false);
                    activity.runOnUiThread(() -> {
                        if (ok) {
                            mcpTokenEt.setText("");
                            mcpForm.setVisibility(View.GONE);
                            if (toastCb != null) toastCb.onToast("已保存 MCP 服务 " + id);
                            refreshHolder[0].run();
                        } else if (toastCb != null) {
                            toastCb.onToast(res.optString("error", "保存失败"));
                        }
                    });
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("保存失败: " + e.getMessage());
                    });
                }
            });
        });

        sshSaveBtn.setOnClickListener(v -> {
            String id = textOf(sshIdEt);
            String hostAddr = textOf(sshHostEt);
            String user = textOf(sshUserEt);
            String keyFile = textOf(sshKeyEt);
            if (id.isEmpty() || hostAddr.isEmpty() || user.isEmpty() || keyFile.isEmpty()) {
                if (toastCb != null) toastCb.onToast("请填写 Host ID、主机、用户名与私钥路径");
                return;
            }
            int port = parsePositiveInt(textOf(sshPortEt), 22);
            int timeoutSecs = Math.max(3, Math.min(300, parsePositiveInt(textOf(sshTimeoutEt), 30)));
            JSONObject body = new JSONObject();
            try {
                body.put("id", id);
                body.put("name", textOf(sshNameEt));
                body.put("host", hostAddr);
                body.put("port", port);
                body.put("user", user);
                body.put("identity_file", keyFile);
                body.put("group", sshGroup[0]);
                body.put("tags", splitCsv(textOf(sshTagsEt)));
                body.put("known_hosts_file", textOf(sshKnownHostsEt));
                body.put("timeout_secs", timeoutSecs);
                body.put("description", textOf(sshDescEt));
                body.put("verify_host_key", sshVerify[0]);
                body.put("enabled", sshEnabled[0]);
            } catch (Exception ignored) {
                return;
            }
            io.execute(() -> {
                try {
                    JSONObject res = HarnessApi.saveSshHost(body);
                    boolean ok = res.optBoolean("ok", false);
                    activity.runOnUiThread(() -> {
                        if (ok) {
                            sshForm.setVisibility(View.GONE);
                            if (toastCb != null) toastCb.onToast("已保存公钥 SSH 主机 " + id);
                            refreshHolder[0].run();
                        } else if (toastCb != null) {
                            toastCb.onToast(res.optString("error", "保存失败"));
                        }
                    });
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("保存失败: " + e.getMessage());
                    });
                }
            });
        });

        syncTabs.run();
        refreshHolder[0].run();
        host.show();
    }

    private static TextView[] makeGroupChips(
        Activity activity,
        LinearLayout row,
        String[] groupKeys,
        String[] selectedHolder
    ) {
        TextView[] chips = new TextView[groupKeys.length];
        for (int i = 0; i < groupKeys.length; i++) {
            final String key = groupKeys[i];
            TextView c = Theme.pillChip(activity, key, Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            if (i > 0) lp.leftMargin = Theme.dp(activity, 8);
            c.setOnClickListener(v -> {
                selectedHolder[0] = key;
                syncGroupChips(activity, chips, groupKeys, key);
            });
            chips[i] = c;
            row.addView(c, lp);
        }
        syncGroupChips(activity, chips, groupKeys, selectedHolder[0]);
        return chips;
    }

    private static void syncGroupChips(Activity activity, TextView[] chips, String[] keys, String selected) {
        for (int i = 0; i < keys.length; i++) {
            boolean active = keys[i].equalsIgnoreCase(selected);
            chips[i].setBackground(Theme.rounded(
                activity,
                active ? Theme.GREEN_BG : Theme.CODE_BG,
                active ? Theme.BRAND : Theme.HAIRLINE,
                99
            ));
            chips[i].setTextColor(active ? Theme.BRAND : Theme.TEXT_SOFT);
        }
    }

    private static void renderMcpList(
        Activity activity,
        ExecutorService io,
        ToastCallback toastCb,
        TextView banner,
        LinearLayout box,
        JSONArray arr,
        LinearLayout form,
        EditText idEt,
        EditText nameEt,
        EditText endpointEt,
        EditText tokenEt,
        String[] groupHolder,
        TextView[] groupChips,
        String[] groupKeys,
        EditText tagsEt,
        EditText allowEt,
        EditText descEt,
        boolean[] enabledHolder,
        UiSheets.ToggleRowHolder enabledRow,
        Runnable refresh
    ) {
        int count = arr != null ? arr.length() : 0;
        banner.setText("已登记 " + count + " 个外部 MCP 节点（支持按 desktop / nas / server 分组探测与 tool_allowlist 过滤）");
        banner.setTextColor(Theme.TEXT_SOFT);
        box.removeAllViews();
        if (count == 0) {
            TextView empty = new TextView(activity);
            empty.setText("暂无外部 MCP 节点，可点击上方“+ 添加 / 编辑外部 MCP 服务”接入桌面或 NAS 工具。");
            empty.setTextColor(Theme.MUTED);
            empty.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            box.addView(empty);
            return;
        }
        int cp = Theme.dp(activity, 12);
        for (int i = 0; i < count; i++) {
            JSONObject c = arr.optJSONObject(i);
            if (c == null) continue;
            String id = c.optString("id");
            String name = c.optString("name", id);
            String grp = c.optString("group", "server");
            String endpoint = c.optString("endpoint");
            boolean enabled = c.optBoolean("enabled", true);
            String tagsStr = joinArray(c.optJSONArray("tags"));
            String allowStr = joinArray(c.optJSONArray("tool_allowlist"));

            LinearLayout card = new LinearLayout(activity);
            card.setOrientation(LinearLayout.VERTICAL);
            card.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
            card.setPadding(cp, cp, cp, cp);

            TextView title = new TextView(activity);
            title.setText("[" + grp + "] " + name + " (" + id + ")" + (enabled ? "" : " · 已停用"));
            title.setTextColor(enabled ? Theme.TEXT : Theme.MUTED);
            title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
            title.setTypeface(Typeface.DEFAULT_BOLD);
            card.addView(title);

            StringBuilder sub = new StringBuilder();
            sub.append(endpoint);
            if (c.optBoolean("has_token", false)) {
                sub.append(" · Token:").append(c.optString("token_preview", "***"));
            }
            if (!tagsStr.isEmpty()) sub.append("\n标签: ").append(tagsStr);
            if (!allowStr.isEmpty()) sub.append("\n白名单: ").append(allowStr);
            if (c.has("cached_tools_count") && !c.isNull("cached_tools_count")) {
                sub.append("\n缓存: ").append(c.optInt("cached_tools_count", 0))
                   .append(" 工具 · ").append(c.optLong("last_probe_latency_ms", 0)).append("ms");
            }
            TextView metaTv = new TextView(activity);
            metaTv.setText(sub.toString());
            metaTv.setTextColor(Theme.MUTED);
            metaTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            UiSheets.addWithTopMargin(card, metaTv, 4);

            LinearLayout actions = new LinearLayout(activity);
            actions.setOrientation(LinearLayout.HORIZONTAL);
            TextView probeBtn = Theme.pillChip(activity, "探测", Theme.GREEN_BG, Theme.BRAND, Theme.BRAND);
            TextView editBtn = Theme.pillChip(activity, "编辑", Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
            TextView delBtn = Theme.pillChip(activity, "删除", Theme.RED_BG, Theme.RED, Theme.RED);
            LinearLayout.LayoutParams blp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            blp.rightMargin = Theme.dp(activity, 8);
            actions.addView(probeBtn, blp);
            actions.addView(editBtn, blp);
            actions.addView(delBtn);
            UiSheets.addWithTopMargin(card, actions, 8);

            probeBtn.setOnClickListener(v -> io.execute(() -> {
                try {
                    JSONObject r = HarnessApi.probeMcpClient(id);
                    JSONArray tools = r.optJSONArray("tools");
                    StringBuilder out = new StringBuilder();
                    out.append("节点 ").append(id).append(" 探测成功，共 ")
                       .append(tools != null ? tools.length() : 0).append(" 个可用工具：\n\n");
                    if (tools != null) {
                        for (int j = 0; j < tools.length(); j++) {
                            JSONObject t = tools.optJSONObject(j);
                            if (t == null) continue;
                            out.append("• ").append(t.optString("name"))
                               .append("：").append(t.optString("description", "-")).append("\n");
                        }
                    }
                    String text = out.toString().trim();
                    activity.runOnUiThread(() -> {
                        UiSheets.showTextSheet(activity, "MCP 工具清单: " + id, text);
                        refresh.run();
                    });
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("探测失败: " + e.getMessage());
                    });
                }
            }));

            editBtn.setOnClickListener(v -> {
                idEt.setText(id);
                nameEt.setText(name);
                endpointEt.setText(endpoint);
                tokenEt.setText("");
                groupHolder[0] = grp;
                syncGroupChips(activity, groupChips, groupKeys, grp);
                tagsEt.setText(tagsStr);
                allowEt.setText(allowStr);
                descEt.setText(c.optString("description", ""));
                enabledHolder[0] = enabled;
                enabledRow.setChecked(enabled);
                form.setVisibility(View.VISIBLE);
            });

            delBtn.setOnClickListener(v -> io.execute(() -> {
                try {
                    HarnessApi.deleteMcpClient(id);
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("已删除 MCP 服务 " + id);
                        refresh.run();
                    });
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("删除失败: " + e.getMessage());
                    });
                }
            }));

            UiSheets.addWithTopMargin(box, card, 8);
        }
    }

    private static void renderSshList(
        Activity activity,
        ExecutorService io,
        ToastCallback toastCb,
        LinearLayout box,
        JSONArray arr,
        LinearLayout form,
        EditText idEt,
        EditText nameEt,
        EditText hostEt,
        EditText portEt,
        EditText userEt,
        EditText keyEt,
        String[] groupHolder,
        TextView[] groupChips,
        String[] groupKeys,
        EditText tagsEt,
        EditText khEt,
        EditText timeoutEt,
        EditText descEt,
        boolean[] verifyHolder,
        UiSheets.ToggleRowHolder verifyRow,
        boolean[] enabledHolder,
        UiSheets.ToggleRowHolder enabledRow,
        Runnable refresh
    ) {
        int count = arr != null ? arr.length() : 0;
        box.removeAllViews();
        if (count == 0) {
            TextView empty = new TextView(activity);
            empty.setText("暂无已登记 SSH 主机，可点击上方“+ 登记 / 编辑公钥 SSH 主机”配置。");
            empty.setTextColor(Theme.MUTED);
            empty.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            box.addView(empty);
            return;
        }
        int cp = Theme.dp(activity, 12);
        for (int i = 0; i < count; i++) {
            JSONObject h = arr.optJSONObject(i);
            if (h == null) continue;
            String id = h.optString("id");
            String name = h.optString("name", id);
            String hostAddr = h.optString("host");
            int port = h.optInt("port", 22);
            String user = h.optString("user");
            String keyFile = h.optString("identity_file");
            String grp = h.optString("group", "server");
            boolean verify = h.optBoolean("verify_host_key", true);
            boolean enabled = h.optBoolean("enabled", true);
            String tagsStr = joinArray(h.optJSONArray("tags"));
            String kh = h.optString("known_hosts_file", "");
            int timeoutSecs = h.optInt("timeout_secs", 30);

            LinearLayout card = new LinearLayout(activity);
            card.setOrientation(LinearLayout.VERTICAL);
            card.setBackground(Theme.rounded(activity, Theme.SURFACE, Theme.HAIRLINE, 14));
            card.setPadding(cp, cp, cp, cp);

            TextView title = new TextView(activity);
            title.setText("[" + grp + "] " + name + " (" + id + ")" + (enabled ? "" : " · 已停用"));
            title.setTextColor(enabled ? Theme.TEXT : Theme.MUTED);
            title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
            title.setTypeface(Typeface.DEFAULT_BOLD);
            card.addView(title);

            StringBuilder sub = new StringBuilder();
            sub.append(user).append("@").append(hostAddr).append(":").append(port)
               .append("\nkey=").append(keyFile)
               .append(" · 指纹校验=").append(verify ? "开启" : "关闭");
            if (!tagsStr.isEmpty()) sub.append("\n标签: ").append(tagsStr);

            TextView metaTv = new TextView(activity);
            metaTv.setText(sub.toString());
            metaTv.setTextColor(Theme.MUTED);
            metaTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            UiSheets.addWithTopMargin(card, metaTv, 4);

            LinearLayout actions = new LinearLayout(activity);
            actions.setOrientation(LinearLayout.HORIZONTAL);
            TextView probeBtn = Theme.pillChip(activity, "连通探测", Theme.GREEN_BG, Theme.BRAND, Theme.BRAND);
            TextView editBtn = Theme.pillChip(activity, "编辑", Theme.CODE_BG, Theme.HAIRLINE, Theme.TEXT_SOFT);
            TextView delBtn = Theme.pillChip(activity, "删除", Theme.RED_BG, Theme.RED, Theme.RED);
            LinearLayout.LayoutParams blp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT
            );
            blp.rightMargin = Theme.dp(activity, 8);
            actions.addView(probeBtn, blp);
            actions.addView(editBtn, blp);
            actions.addView(delBtn);
            UiSheets.addWithTopMargin(card, actions, 8);

            probeBtn.setOnClickListener(v -> io.execute(() -> {
                try {
                    JSONObject r = HarnessApi.probeSshHost(id);
                    JSONObject rep = r.optJSONObject("report");
                    String msg = rep != null
                        ? ("SSH 探测成功 (" + rep.optLong("latency_ms", 0) + "ms)\n目标: "
                            + rep.optString("target") + "\n远端信息: " + rep.optString("remote_banner"))
                        : r.toString(2);
                    activity.runOnUiThread(() -> UiSheets.showTextSheet(activity, "SSH 连通探测: " + id, msg));
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("SSH 探测失败: " + e.getMessage());
                    });
                }
            }));

            editBtn.setOnClickListener(v -> {
                idEt.setText(id);
                nameEt.setText(name);
                hostEt.setText(hostAddr);
                portEt.setText(String.valueOf(port));
                userEt.setText(user);
                keyEt.setText(keyFile);
                groupHolder[0] = grp;
                syncGroupChips(activity, groupChips, groupKeys, grp);
                tagsEt.setText(tagsStr);
                khEt.setText(kh);
                timeoutEt.setText(String.valueOf(timeoutSecs));
                descEt.setText(h.optString("description", ""));
                verifyHolder[0] = verify;
                verifyRow.setChecked(verify);
                enabledHolder[0] = enabled;
                enabledRow.setChecked(enabled);
                form.setVisibility(View.VISIBLE);
            });

            delBtn.setOnClickListener(v -> io.execute(() -> {
                try {
                    HarnessApi.deleteSshHost(id);
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("已删除 SSH 主机 " + id);
                        refresh.run();
                    });
                } catch (Exception e) {
                    activity.runOnUiThread(() -> {
                        if (toastCb != null) toastCb.onToast("删除失败: " + e.getMessage());
                    });
                }
            }));

            UiSheets.addWithTopMargin(box, card, 8);
        }
    }

    private static String textOf(EditText et) {
        return et.getText() != null ? et.getText().toString().trim() : "";
    }

    private static int parsePositiveInt(String raw, int fallback) {
        try {
            int val = Integer.parseInt(raw.trim());
            return val > 0 ? val : fallback;
        } catch (Exception e) {
            return fallback;
        }
    }

    private static JSONArray splitCsv(String raw) {
        JSONArray arr = new JSONArray();
        if (raw == null || raw.trim().isEmpty()) return arr;
        for (String part : raw.split(",")) {
            String t = part.trim();
            if (!t.isEmpty()) arr.put(t);
        }
        return arr;
    }

    private static String joinArray(JSONArray arr) {
        if (arr == null || arr.length() == 0) return "";
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < arr.length(); i++) {
            String s = arr.optString(i, "").trim();
            if (s.isEmpty()) continue;
            if (sb.length() > 0) sb.append(", ");
            sb.append(s);
        }
        return sb.toString();
    }
}
