package com.minharness.app;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Typeface;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;

/**
 * M5 cross-network security, TLS certificate fingerprint, Origin allowlist,
 * and one-time pairing code bottom-sheet modal.
 */
public final class PairingSecuritySheet {
    private PairingSecuritySheet() {}

    public interface HostCallbacks {
        void onRestartEngine(String notice, Runnable onFailureRollback);
        void toast(String msg);
    }

    public static void show(Activity activity, ExecutorService io, HostCallbacks callbacks) {
        UiSheets.BottomSheetHost host = new UiSheets.BottomSheetHost(activity);
        UiSheets.addHandle(activity, host.sheet);
        UiSheets.addSheetTitle(activity, host.sheet, "跨网安全互联与一次性配对");

        UiSheets.BoundedScrollView sv = new UiSheets.BoundedScrollView(activity);
        LinearLayout body = new LinearLayout(activity);
        body.setOrientation(LinearLayout.VERTICAL);

        final TextView statusTv = new TextView(activity);
        statusTv.setText("正在读取 TLS 与跨网安全策略…");
        statusTv.setTextColor(Theme.TEXT_SOFT);
        statusTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        statusTv.setLineSpacing(0f, 1.35f);
        statusTv.setBackground(Theme.rounded(activity, Theme.CODE_BG, Theme.HAIRLINE, 12));
        int pad = Theme.dp(activity, 12);
        statusTv.setPadding(pad, pad, pad, pad);
        UiSheets.addWithTopMargin(body, statusTv, 8);

        // One-time Pairing Code Display Card
        LinearLayout pairCard = new LinearLayout(activity);
        pairCard.setOrientation(LinearLayout.VERTICAL);
        pairCard.setBackground(Theme.rounded(activity, Theme.CODE_BG, Theme.HAIRLINE, 12));
        pairCard.setPadding(pad, pad, pad, pad);

        TextView pairTitle = new TextView(activity);
        pairTitle.setText("一次性配对码（12 位 · 默认 120 秒单次有效）");
        pairTitle.setTextColor(Theme.TEXT);
        pairTitle.setTypeface(Typeface.DEFAULT_BOLD);
        pairTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        pairCard.addView(pairTitle);

        TextView codeTv = new TextView(activity);
        codeTv.setText("---- ---- ----");
        codeTv.setTextColor(Theme.ACCENT);
        codeTv.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        codeTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 24);
        codeTv.setGravity(Gravity.CENTER);
        codeTv.setPadding(0, Theme.dp(activity, 10), 0, Theme.dp(activity, 4));
        pairCard.addView(codeTv);

        TextView countdownTv = new TextView(activity);
        countdownTv.setText("点击下方按钮生成（配对链接使用 #pair= 片段，不含主 Auth Token）");
        countdownTv.setTextColor(Theme.MUTED);
        countdownTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        countdownTv.setGravity(Gravity.CENTER);
        pairCard.addView(countdownTv);

        LinearLayout qrWrap = new LinearLayout(activity);
        qrWrap.setOrientation(LinearLayout.VERTICAL);
        qrWrap.setGravity(Gravity.CENTER_HORIZONTAL);
        qrWrap.setVisibility(View.GONE);

        FrameLayout qrFrame = new FrameLayout(activity);
        qrFrame.setBackground(Theme.rounded(activity, Color.WHITE, Theme.HAIRLINE, 10));
        int qrPad = Theme.dp(activity, 6);
        qrFrame.setPadding(qrPad, qrPad, qrPad, qrPad);
        ImageView qrImage = new ImageView(activity);
        qrImage.setScaleType(ImageView.ScaleType.FIT_CENTER);
        qrImage.setAdjustViewBounds(true);
        qrImage.setContentDescription("MinHarness 配对二维码");
        int qrBoxSize = Theme.dp(activity, 208);
        qrFrame.addView(qrImage, new FrameLayout.LayoutParams(qrBoxSize, qrBoxSize));
        qrWrap.addView(qrFrame, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ));

        TextView qrHintTv = new TextView(activity);
        qrHintTv.setTextColor(Theme.MUTED);
        qrHintTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
        qrHintTv.setGravity(Gravity.CENTER);
        UiSheets.addWithTopMargin(qrWrap, qrHintTv, 6);
        UiSheets.addWithTopMargin(pairCard, qrWrap, 10);

        LinearLayout pairBtnRow = new LinearLayout(activity);
        pairBtnRow.setOrientation(LinearLayout.HORIZONTAL);
        TextView genBtn = UiSheets.makePrimaryAction(activity, "生成配对码");
        TextView copyCodeBtn = UiSheets.makeSecondaryAction(activity, "复制码");
        TextView copyUrlBtn = UiSheets.makeSecondaryAction(activity, "复制链接");
        LinearLayout.LayoutParams lpGen = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.3f);
        lpGen.rightMargin = Theme.dp(activity, 6);
        LinearLayout.LayoutParams lpC1 = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 0.9f);
        lpC1.rightMargin = Theme.dp(activity, 6);
        LinearLayout.LayoutParams lpC2 = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1.0f);
        pairBtnRow.addView(genBtn, lpGen);
        pairBtnRow.addView(copyCodeBtn, lpC1);
        pairBtnRow.addView(copyUrlBtn, lpC2);
        UiSheets.addWithTopMargin(pairCard, pairBtnRow, 10);
        UiSheets.addWithTopMargin(body, pairCard, 10);

        final String[] lastCode = {""};
        final String[] lastPairUrl = {""};
        final String[] lastFingerprint = {""};
        final long[] expiresAtMs = {0L};
        final Bitmap[] lastQrBitmap = {null};
        final boolean[] dismissed = {false};
        final Runnable clearQr = () -> {
            qrImage.setImageDrawable(null);
            if (lastQrBitmap[0] != null) {
                lastQrBitmap[0].recycle();
                lastQrBitmap[0] = null;
            }
            qrWrap.setVisibility(View.GONE);
            qrHintTv.setText("");
        };
        final Handler timer = new Handler(Looper.getMainLooper());
        final Runnable tick = new Runnable() {
            @Override
            public void run() {
                long rem = (expiresAtMs[0] - System.currentTimeMillis()) / 1000L;
                if (rem <= 0) {
                    countdownTv.setText("当前配对码已过期，请重新生成");
                    clearQr.run();
                    return;
                }
                countdownTv.setText("剩余有效时间：" + rem + " 秒 · 单次兑换后立即作废");
                timer.postDelayed(this, 1000L);
            }
        };
        host.dialog.setOnDismissListener(d -> {
            dismissed[0] = true;
            timer.removeCallbacks(tick);
            clearQr.run();
        });

        genBtn.setOnClickListener(v -> io.execute(() -> {
            try {
                JSONObject r = HarnessApi.createPairingCode(120, 3600, "Android 签发");
                if (!r.optBoolean("ok", false)) {
                    String err = optStr(r, "error", "生成失败");
                    activity.runOnUiThread(() -> Toast.makeText(activity, err, Toast.LENGTH_SHORT).show());
                    return;
                }
                String code = optStr(r, "code", "");
                String url = optStr(r, "pair_url", "");
                int ttl = r.optInt("ttl_secs", 120);
                Bitmap renderedBmp = null;
                String renderedMeta = "";
                String qrError = "";
                if (!url.isEmpty()) {
                    try {
                        QrCodeRenderer.QrMatrix matrix = QrCodeRenderer.encodeAuto(url);
                        renderedBmp = QrCodeRenderer.renderMatrix(matrix, Math.max(220, Theme.dp(activity, 208)));
                        renderedMeta = "V" + matrix.version + " · ECC-" + matrix.ecc + " · 扫码打开 #pair= 配对（含 4 模块静区）";
                    } catch (RuntimeException qrEx) {
                        qrError = "无法渲染二维码：" + (qrEx.getMessage() == null ? qrEx.getClass().getSimpleName() : qrEx.getMessage());
                    }
                } else {
                    qrError = "服务端未返回配对链接，无法生成二维码";
                }
                final Bitmap nextQrBmp = renderedBmp;
                final String nextQrMeta = renderedMeta;
                final String nextQrError = qrError;
                lastCode[0] = code;
                lastPairUrl[0] = url;
                expiresAtMs[0] = System.currentTimeMillis() + ttl * 1000L;
                activity.runOnUiThread(() -> {
                    if (dismissed[0]) {
                        if (nextQrBmp != null) {
                            nextQrBmp.recycle();
                        }
                        return;
                    }
                    codeTv.setText(code);
                    clearQr.run();
                    if (nextQrBmp != null) {
                        lastQrBitmap[0] = nextQrBmp;
                        qrImage.setImageBitmap(nextQrBmp);
                        qrHintTv.setText(nextQrMeta);
                        qrWrap.setVisibility(View.VISIBLE);
                    } else if (!nextQrError.isEmpty()) {
                        qrHintTv.setText(nextQrError);
                        qrWrap.setVisibility(View.VISIBLE);
                        qrFrame.setVisibility(View.GONE);
                    }
                    if (nextQrBmp != null) {
                        qrFrame.setVisibility(View.VISIBLE);
                    }
                    timer.removeCallbacks(tick);
                    timer.post(tick);
                    Toast.makeText(activity, "已生成一次性配对码", Toast.LENGTH_SHORT).show();
                });
            } catch (Exception e) {
                activity.runOnUiThread(() -> Toast.makeText(activity, "生成失败: " + e.getMessage(), Toast.LENGTH_SHORT).show());
            }
        }));
        copyCodeBtn.setOnClickListener(v -> copyText(activity, "MinHarness 配对码", lastCode[0]));
        copyUrlBtn.setOnClickListener(v -> copyText(activity, "MinHarness 配对链接", lastPairUrl[0]));

        // Active Paired Sessions Section
        TextView sessTitle = new TextView(activity);
        sessTitle.setText("活跃配对会话");
        sessTitle.setTextColor(Theme.TEXT);
        sessTitle.setTypeface(Typeface.DEFAULT_BOLD);
        sessTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        UiSheets.addWithTopMargin(body, sessTitle, 14);

        LinearLayout sessContainer = new LinearLayout(activity);
        sessContainer.setOrientation(LinearLayout.VERTICAL);
        UiSheets.addWithTopMargin(body, sessContainer, 6);

        TextView revokeAllBtn = UiSheets.makeSecondaryAction(activity, "一键吊销全部配对会话");
        UiSheets.addWithTopMargin(body, revokeAllBtn, 6);

        // TLS & Origin Security Policy Controls
        TextView cfgTitle = new TextView(activity);
        cfgTitle.setText("TLS 与 Origin 白名单策略（保存后按需重启生效）");
        cfgTitle.setTextColor(Theme.TEXT);
        cfgTitle.setTypeface(Typeface.DEFAULT_BOLD);
        cfgTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        UiSheets.addWithTopMargin(body, cfgTitle, 16);

        final boolean[] flags = new boolean[5]; // tls, lan, tailscale, wireguard, legacy
        UiSheets.ToggleRowHolder tlsRow = UiSheets.makeToggleRow(
            activity,
            "启用 HTTPS/WSS 加密监听 (tokio-rustls)",
            "留空证书路径时自动离线生成 P-256 自签名证书；本机回环严格按 SHA-256 指纹固定校验",
            false
        );
        tlsRow.row.setOnClickListener(v -> {
            flags[0] = !flags[0];
            tlsRow.setChecked(flags[0]);
        });
        UiSheets.addWithTopMargin(body, tlsRow.row, 8);

        UiSheets.ToggleRowHolder lanRow = UiSheets.makeToggleRow(
            activity,
            "允许局域网私网 Origin (RFC 1918)",
            "默认关闭（仅允许 Localhost）；开启后仍需同 Host 权威匹配",
            false
        );
        lanRow.row.setOnClickListener(v -> {
            flags[1] = !flags[1];
            lanRow.setChecked(flags[1]);
        });
        UiSheets.addWithTopMargin(body, lanRow.row, 8);

        UiSheets.ToggleRowHolder tsRow = UiSheets.makeToggleRow(
            activity,
            "允许 Tailscale Origin (100.64.0.0/10 · .ts.net)",
            "默认关闭；支持 Tailscale IPv4/IPv6 与 MagicDNS 同域访问",
            false
        );
        tsRow.row.setOnClickListener(v -> {
            flags[2] = !flags[2];
            tsRow.setChecked(flags[2]);
        });
        UiSheets.addWithTopMargin(body, tsRow.row, 8);

        UiSheets.ToggleRowHolder wgRow = UiSheets.makeToggleRow(
            activity,
            "允许 WireGuard Origin",
            "默认关闭；仅放行下方显式填写的 CIDR 网段（拒绝 /0 等过宽网段）",
            false
        );
        wgRow.row.setOnClickListener(v -> {
            flags[3] = !flags[3];
            wgRow.setChecked(flags[3]);
        });
        UiSheets.addWithTopMargin(body, wgRow.row, 8);

        EditText wgCidrsEt = UiSheets.addDarkField(
            activity, body,
            "WireGuard CIDRs（逗号分隔）",
            "",
            "例如 10.8.0.0/24, fd00::/64",
            InputType.TYPE_CLASS_TEXT
        );
        EditText extraSansEt = UiSheets.addDarkField(
            activity, body,
            "自签名 TLS 额外 SAN（逗号分隔 IP / MagicDNS）",
            "",
            "例如 100.64.1.2, phone.tailnet.ts.net",
            InputType.TYPE_CLASS_TEXT
        );
        EditText certPathEt = UiSheets.addDarkField(
            activity, body,
            "自定义 TLS Cert PEM 路径（可选，留空自动自签名）",
            "",
            "/data/local/tmp/fullchain.pem",
            InputType.TYPE_CLASS_TEXT
        );
        EditText keyPathEt = UiSheets.addDarkField(
            activity, body,
            "自定义 TLS Key PEM 路径（可选，须与 Cert 成对）",
            "",
            "/data/local/tmp/privkey.pem",
            InputType.TYPE_CLASS_TEXT
        );
        EditText allowedOriginsEt = UiSheets.addDarkField(
            activity, body,
            "显式 allowed_origins 白名单（逗号分隔）",
            "",
            "例如 https://phone.tailnet.ts.net:18080",
            InputType.TYPE_CLASS_TEXT
        );

        UiSheets.ToggleRowHolder legacyRow = UiSheets.makeToggleRow(
            activity,
            "兼容旧版 URL ?token= 参数（不推荐）",
            "默认关闭以杜绝长期令牌泄漏到 URL/日志/历史；仅旧脚本需要时临时开启",
            false
        );
        legacyRow.row.setOnClickListener(v -> {
            flags[4] = !flags[4];
            legacyRow.setChecked(flags[4]);
        });
        UiSheets.addWithTopMargin(body, legacyRow.row, 8);

        LinearLayout tlsUtilRow = new LinearLayout(activity);
        tlsUtilRow.setOrientation(LinearLayout.HORIZONTAL);
        TextView copyFpBtn = UiSheets.makeSecondaryAction(activity, "复制 TLS 指纹");
        TextView regenBtn = UiSheets.makeSecondaryAction(activity, "重生成自签名证书");
        LinearLayout.LayoutParams fpLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        fpLp.rightMargin = Theme.dp(activity, 8);
        tlsUtilRow.addView(copyFpBtn, fpLp);
        tlsUtilRow.addView(regenBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        UiSheets.addWithTopMargin(body, tlsUtilRow, 10);

        copyFpBtn.setOnClickListener(v -> copyText(activity, "MinHarness TLS SHA-256", lastFingerprint[0]));
        regenBtn.setOnClickListener(v -> io.execute(() -> {
            try {
                JSONObject r = HarnessApi.regenerateTlsCert();
                if (!r.optBoolean("ok", false)) {
                    String err = optStr(r, "error", "生成失败");
                    activity.runOnUiThread(() -> Toast.makeText(activity, err, Toast.LENGTH_LONG).show());
                    return;
                }
                String fp = optStr(r, "tls_fingerprint_sha256", "");
                lastFingerprint[0] = fp;
                activity.runOnUiThread(() -> {
                    Toast.makeText(activity, "新自签名证书已生成，重启引擎后生效", Toast.LENGTH_LONG).show();
                    host.dialog.dismiss();
                    callbacks.onRestartEngine("正在应用新 TLS 证书并重启引擎…", null);
                });
            } catch (Exception e) {
                activity.runOnUiThread(() -> Toast.makeText(activity, "失败: " + e.getMessage(), Toast.LENGTH_LONG).show());
            }
        }));

        final Runnable[] reloadSessions = new Runnable[1];
        reloadSessions[0] = () -> io.execute(() -> {
            try {
                JSONObject r = HarnessApi.listPairedSessions();
                if (!r.optBoolean("ok", false)) return;
                JSONArray arr = r.optJSONArray("sessions");
                activity.runOnUiThread(() -> {
                    sessContainer.removeAllViews();
                    if (arr == null || arr.length() == 0) {
                        TextView empty = new TextView(activity);
                        empty.setText("暂无活跃配对会话");
                        empty.setTextColor(Theme.MUTED);
                        empty.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
                        sessContainer.addView(empty);
                        return;
                    }
                    for (int i = 0; i < arr.length(); i++) {
                        JSONObject s = arr.optJSONObject(i);
                        if (s == null) continue;
                        String sid = optStr(s, "session_id", "");
                        String label = optStr(s, "label", "Paired Client");
                        String ip = optStr(s, "client_ip", "-");
                        String exp = optStr(s, "expires_at", "");
                        View row = UiSheets.makeActionRow(
                            activity,
                            label + " · " + ip,
                            "点击吊销此会话 · 到期：" + exp
                        );
                        row.setOnClickListener(v -> io.execute(() -> {
                            try {
                                HarnessApi.revokePairedSession(sid);
                                reloadSessions[0].run();
                                activity.runOnUiThread(() -> Toast.makeText(activity, "已吊销会话 " + label, Toast.LENGTH_SHORT).show());
                            } catch (Exception ignored) {
                            }
                        }));
                        UiSheets.addWithTopMargin(sessContainer, row, 6);
                    }
                });
            } catch (Exception ignored) {
            }
        });

        revokeAllBtn.setOnClickListener(v -> io.execute(() -> {
            try {
                JSONObject r = HarnessApi.revokeAllPairedSessions();
                int n = r.optInt("revoked_count", 0);
                reloadSessions[0].run();
                activity.runOnUiThread(() -> Toast.makeText(activity, "已吊销 " + n + " 个配对会话", Toast.LENGTH_SHORT).show());
            } catch (Exception e) {
                activity.runOnUiThread(() -> Toast.makeText(activity, "吊销失败: " + e.getMessage(), Toast.LENGTH_SHORT).show());
            }
        }));

        // Initial load
        io.execute(() -> {
            try {
                JSONObject r = HarnessApi.getConfig();
                JSONObject c = r.optJSONObject("config");
                if (c != null) {
                    boolean tlsOn = c.optBoolean("tls_enabled", false);
                    boolean tlsRunning = c.optBoolean("tls_running", false);
                    String fp = optStr(c, "tls_fingerprint_sha256", "");
                    lastFingerprint[0] = fp;
                    String summary =
                        "监听地址：" + optStr(c, "running_bind", "127.0.0.1:18080") + "\n" +
                        "TLS 运行状态：" + (tlsRunning ? "HTTPS/WSS 已启用 (TLS 1.2/1.3)" : "HTTP 明文（默认零配置）") + "\n" +
                        "SHA-256 指纹：" + (fp.isEmpty() ? "(未启用 TLS)" : fp);
                    activity.runOnUiThread(() -> {
                        statusTv.setText(summary);
                        flags[0] = tlsOn;
                        flags[1] = c.optBoolean("allow_lan_origins", false);
                        flags[2] = c.optBoolean("allow_tailscale_origins", false);
                        flags[3] = c.optBoolean("allow_wireguard_origins", false);
                        flags[4] = c.optBoolean("allow_legacy_query_token", false);
                        tlsRow.setChecked(flags[0]);
                        lanRow.setChecked(flags[1]);
                        tsRow.setChecked(flags[2]);
                        wgRow.setChecked(flags[3]);
                        legacyRow.setChecked(flags[4]);
                        wgCidrsEt.setText(joinCsv(c.optJSONArray("wireguard_cidrs")));
                        extraSansEt.setText(joinCsv(c.optJSONArray("tls_extra_sans")));
                        certPathEt.setText(optStr(c, "tls_cert_path", ""));
                        keyPathEt.setText(optStr(c, "tls_key_path", ""));
                        allowedOriginsEt.setText(joinCsv(c.optJSONArray("allowed_origins")));
                    });
                }
            } catch (Exception e) {
                activity.runOnUiThread(() -> statusTv.setText("读取配置失败: " + e.getMessage()));
            }
            reloadSessions[0].run();
        });

        sv.addView(body, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT
        ));
        host.setScrollBody(sv, 6);

        TextView saveBtn = UiSheets.makePrimaryAction(activity, "保存安全策略并应用");
        saveBtn.setOnClickListener(v -> {
            String certPath = certPathEt.getText().toString().trim();
            String keyPath = keyPathEt.getText().toString().trim();
            if (certPath.isEmpty() != keyPath.isEmpty()) {
                Toast.makeText(activity, "自定义 Cert 与 Key PEM 路径必须同时填写或同时留空", Toast.LENGTH_LONG).show();
                return;
            }
            io.execute(() -> {
                try {
                    JSONObject payload = new JSONObject();
                    payload.put("tls_enabled", flags[0]);
                    payload.put("tls_self_signed", certPath.isEmpty());
                    payload.put("tls_cert_path", certPath);
                    payload.put("tls_key_path", keyPath);
                    payload.put("tls_extra_sans", splitCsv(extraSansEt.getText().toString()));
                    payload.put("allow_lan_origins", flags[1]);
                    payload.put("allow_tailscale_origins", flags[2]);
                    payload.put("allow_wireguard_origins", flags[3]);
                    payload.put("wireguard_cidrs", splitCsv(wgCidrsEt.getText().toString()));
                    payload.put("allowed_origins", splitCsv(allowedOriginsEt.getText().toString()));
                    payload.put("allow_legacy_query_token", flags[4]);
                    JSONObject resp = HarnessApi.saveConfigJson(payload);
                    if (!resp.optBoolean("ok", false)) {
                        String err = optStr(resp, "error", "保存失败");
                        activity.runOnUiThread(() -> Toast.makeText(activity, err, Toast.LENGTH_LONG).show());
                        return;
                    }
                    boolean needRestart = resp.optBoolean("restart_required", false);
                    final boolean prevTls = DaemonManager.isTlsEnabled();
                    final String prevCert = DaemonManager.getTlsCertPath();
                    if (needRestart) {
                        DaemonManager.setTlsConfig(activity, flags[0], certPath);
                    }
                    activity.runOnUiThread(() -> {
                        host.dialog.dismiss();
                        if (needRestart) {
                            callbacks.onRestartEngine(
                                "正在应用 TLS / 安全配置并重启引擎…",
                                () -> DaemonManager.setTlsConfig(activity, prevTls, prevCert)
                            );
                        } else {
                            callbacks.toast("跨网安全策略已保存并即时生效");
                        }
                    });
                } catch (Exception e) {
                    activity.runOnUiThread(() -> Toast.makeText(activity, "保存失败: " + e.getMessage(), Toast.LENGTH_LONG).show());
                }
            });
        });
        UiSheets.addWithTopMargin(host.sheet, saveBtn, 12);
        host.show();
    }

    private static String optStr(JSONObject o, String key, String fallback) {
        if (o == null || o.isNull(key)) return fallback;
        String v = o.optString(key, fallback);
        return v == null ? fallback : v;
    }

    private static JSONArray splitCsv(String raw) {
        JSONArray arr = new JSONArray();
        if (raw == null) return arr;
        for (String part : raw.split("[,\\n]")) {
            String t = part.trim();
            if (!t.isEmpty()) arr.put(t);
        }
        return arr;
    }

    private static String joinCsv(JSONArray arr) {
        if (arr == null || arr.length() == 0) return "";
        List<String> list = new ArrayList<>();
        for (int i = 0; i < arr.length(); i++) {
            String s = arr.optString(i, "").trim();
            if (!s.isEmpty()) list.add(s);
        }
        return String.join(", ", list);
    }

    private static void copyText(Context ctx, String label, String text) {
        if (text == null || text.trim().isEmpty()) {
            Toast.makeText(ctx, "暂无可复制内容", Toast.LENGTH_SHORT).show();
            return;
        }
        ClipboardManager cm = (ClipboardManager) ctx.getSystemService(Context.CLIPBOARD_SERVICE);
        if (cm != null) {
            cm.setPrimaryClip(ClipData.newPlainText(label, text));
            Toast.makeText(ctx, "已复制" + label, Toast.LENGTH_SHORT).show();
        }
    }
}
