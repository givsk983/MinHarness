package com.minharness.app;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import org.json.JSONArray;
import org.json.JSONObject;
import java.io.BufferedReader;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.cert.CertificateException;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;
import javax.net.ssl.HttpsURLConnection;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLSocketFactory;
import javax.net.ssl.TrustManager;
import javax.net.ssl.X509TrustManager;

public final class HarnessApi {
    /**
     * Bounded SSE socket read timeout. The daemon emits a keep-alive comment every 10s
     * (15s on older builds); timing out after 28s prevents half-open zombie TCP sockets
     * (e.g. caused by OEM background firewalls dropping loopback ACKs) from hanging forever.
     */
    public static final int SSE_READ_TIMEOUT_MS = 28_000;
    private static volatile String authToken = "";
    private static volatile File tlsCertFile = null;
    private static volatile File tlsFingerprintFile = null;
    private static volatile File tlsActiveFingerprintFile = null;
    private static volatile byte[] pinnedLeafSha256 = null;
    private static volatile SSLSocketFactory pinnedSocketFactory = null;

    public interface EventCallback {
        void onConnectionState(boolean connected);
        void onEvent(JSONObject event);
    }

    public static void setAuthToken(String token) {
        authToken = token != null ? token.trim() : "";
    }

    /**
     * Clear any cached TLS certificate pin so the next HTTPS request reloads the active file.
     */
    public static synchronized void invalidateTlsPin() {
        pinnedLeafSha256 = null;
        pinnedSocketFactory = null;
    }

    /**
     * Configure strict SHA-256 certificate pinning for local loopback HTTPS connections.
     * Never installs a global trust-all manager; fails closed if pin is missing or mismatched.
     */
    public static synchronized void configureTlsPin(Context ctx) {
        if (ctx == null) return;
        tlsActiveFingerprintFile = DaemonManager.getTlsActiveFingerprintFile(ctx);
        tlsFingerprintFile = DaemonManager.getTlsFingerprintFile(ctx);
        tlsCertFile = DaemonManager.getTlsCertFile(ctx);
        pinnedLeafSha256 = null;
        pinnedSocketFactory = null;
        reloadTlsPinLocked();
    }

    private static synchronized SSLSocketFactory getLoopbackPinnedFactory() throws Exception {
        reloadTlsPinLocked();
        if (pinnedSocketFactory == null || pinnedLeafSha256 == null) {
            throw new CertificateException("local TLS certificate SHA-256 pin unavailable");
        }
        return pinnedSocketFactory;
    }

    private static byte[] readFingerprintHexFile(File f) {
        if (f == null || !f.exists()) return null;
        try (FileInputStream fis = new FileInputStream(f)) {
            String hex = new String(readAllBytes(fis), StandardCharsets.UTF_8)
                .replace(":", "")
                .replaceAll("\\s+", "");
            return decodeHex32(hex);
        } catch (Exception ignored) {
            return null;
        }
    }

    private static byte[] readCertSha256File(File f) {
        if (f == null || !f.exists()) return null;
        try (FileInputStream fis = new FileInputStream(f)) {
            CertificateFactory cf = CertificateFactory.getInstance("X.509");
            X509Certificate cert = (X509Certificate) cf.generateCertificate(fis);
            return MessageDigest.getInstance("SHA-256").digest(cert.getEncoded());
        } catch (Exception ignored) {
            return null;
        }
    }

    private static void reloadTlsPinLocked() {
        byte[] expected = readFingerprintHexFile(tlsActiveFingerprintFile);
        if (expected == null) {
            expected = readFingerprintHexFile(tlsFingerprintFile);
        }
        if (expected == null) {
            expected = readCertSha256File(tlsCertFile);
        }
        if (expected == null || expected.length != 32) {
            pinnedLeafSha256 = null;
            pinnedSocketFactory = null;
            return;
        }
        if (pinnedLeafSha256 != null && pinnedSocketFactory != null
            && MessageDigest.isEqual(expected, pinnedLeafSha256)) {
            return;
        }
        final byte[] pin = expected;
        try {
            SSLContext sc = SSLContext.getInstance("TLS");
            sc.init(null, new TrustManager[]{new X509TrustManager() {
                @Override
                public void checkClientTrusted(X509Certificate[] chain, String authType) throws CertificateException {
                    throw new CertificateException("client certs unsupported");
                }

                @Override
                public void checkServerTrusted(X509Certificate[] chain, String authType) throws CertificateException {
                    if (chain == null || chain.length == 0) {
                        throw new CertificateException("empty server certificate chain");
                    }
                    try {
                        byte[] actual = MessageDigest.getInstance("SHA-256").digest(chain[0].getEncoded());
                        if (!MessageDigest.isEqual(pin, actual)) {
                            throw new CertificateException("local daemon TLS certificate fingerprint mismatch");
                        }
                    } catch (CertificateException ce) {
                        throw ce;
                    } catch (Exception e) {
                        throw new CertificateException("failed to verify certificate fingerprint", e);
                    }
                }

                @Override
                public X509Certificate[] getAcceptedIssuers() {
                    return new X509Certificate[0];
                }
            }}, null);
            pinnedLeafSha256 = pin;
            pinnedSocketFactory = sc.getSocketFactory();
        } catch (Exception ignored) {
            pinnedLeafSha256 = null;
            pinnedSocketFactory = null;
        }
    }

    private static byte[] decodeHex32(String hex) {
        if (hex == null || hex.length() != 64) return null;
        byte[] out = new byte[32];
        for (int i = 0; i < 32; i++) {
            int hi = Character.digit(hex.charAt(i * 2), 16);
            int lo = Character.digit(hex.charAt(i * 2 + 1), 16);
            if (hi < 0 || lo < 0) return null;
            out[i] = (byte) ((hi << 4) | lo);
        }
        return out;
    }

    private static HttpURLConnection openConn(String fullUrl) throws Exception {
        URL parsedUrl = new URL(fullUrl);
        HttpURLConnection conn = (HttpURLConnection) parsedUrl.openConnection();
        conn.setInstanceFollowRedirects(false);
        if (conn instanceof HttpsURLConnection
            && "https".equalsIgnoreCase(parsedUrl.getProtocol())
            && "127.0.0.1".equals(parsedUrl.getHost())) {
            HttpsURLConnection https = (HttpsURLConnection) conn;
            https.setSSLSocketFactory(getLoopbackPinnedFactory());
            https.setHostnameVerifier((hostname, session) -> "127.0.0.1".equals(hostname));
        }
        return conn;
    }

    private static void attachAuth(HttpURLConnection conn) {
        String tok = authToken;
        if (tok != null && !tok.isEmpty()) {
            conn.setRequestProperty("Authorization", "Bearer " + tok);
        }
    }

    public static boolean isAlive() {
        try {
            JSONObject obj = getJson("/api/health", 1500);
            return obj.optBoolean("ok", false);
        } catch (Exception e) {
            return false;
        }
    }

    public static JSONObject getDevice() throws Exception {
        return getJson("/api/device", 8000);
    }

    public static JSONObject getDevStatus() throws Exception {
        return getJson("/api/dev/status", 6000);
    }

    public static JSONObject getVirtualDisplay() throws Exception {
        return getJson("/api/vdisplay", 4000);
    }

    public static JSONObject createPairingCode(int ttlSecs, int sessionTtlSecs, String label) throws Exception {
        JSONObject body = new JSONObject();
        body.put("ttl_secs", ttlSecs);
        body.put("session_ttl_secs", sessionTtlSecs);
        if (label != null && !label.trim().isEmpty()) {
            body.put("label", label.trim());
        }
        return postJson("/api/pair/create", body, 5000);
    }

    public static JSONObject listPairedSessions() throws Exception {
        return getJson("/api/pair/sessions", 5000);
    }

    public static JSONObject revokePairedSession(String sessionId) throws Exception {
        String enc = URLEncoder.encode(sessionId == null ? "" : sessionId.trim(), "UTF-8");
        return deleteJson("/api/pair/sessions/" + enc, 5000);
    }

    public static JSONObject revokeAllPairedSessions() throws Exception {
        return postJson("/api/pair/sessions/revoke-all", new JSONObject(), 5000);
    }

    public static JSONObject regenerateTlsCert() throws Exception {
        return postJson("/api/tls/regenerate", new JSONObject(), 10000);
    }

    public static JSONObject getAnalyticsSummary(String range, int tzOffsetMins) throws Exception {
        String r = (range == null || range.trim().isEmpty()) ? "30d" : range.trim();
        String path = "/api/analytics/summary?range=" + URLEncoder.encode(r, "UTF-8")
            + "&tz_offset_mins=" + tzOffsetMins;
        return getJson(path, 8000);
    }

    public static JSONObject getAnalyticsPricing() throws Exception {
        return getJson("/api/analytics/pricing", 5000);
    }

    public static JSONObject saveAnalyticsPricing(JSONObject body) throws Exception {
        return postJson("/api/analytics/pricing", body != null ? body : new JSONObject(), 6000);
    }

    public static JSONObject deleteAnalyticsRate(String pattern) throws Exception {
        String enc = URLEncoder.encode(pattern == null ? "" : pattern.trim(), "UTF-8");
        return deleteJson("/api/analytics/pricing/rates/" + enc, 5000);
    }

    public static JSONObject getSkillMacro(String skillId) throws Exception {
        String enc = URLEncoder.encode(skillId == null ? "" : skillId.trim(), "UTF-8");
        return getJson("/api/skills/" + enc + "/macro", 5000);
    }

    public static JSONObject crystallizeSkillMacro(String skillId, String sessionId, boolean allowEarly) throws Exception {
        String enc = URLEncoder.encode(skillId == null ? "" : skillId.trim(), "UTF-8");
        JSONObject body = new JSONObject();
        if (sessionId != null && !sessionId.trim().isEmpty()) {
            body.put("session_id", sessionId.trim());
        }
        body.put("allow_early", allowEarly);
        return postJson("/api/skills/" + enc + "/macro/crystallize", body, 8000);
    }

    public static JSONObject toggleSkillMacro(String skillId, boolean enabled) throws Exception {
        String enc = URLEncoder.encode(skillId == null ? "" : skillId.trim(), "UTF-8");
        JSONObject body = new JSONObject();
        body.put("enabled", enabled);
        return postJson("/api/skills/" + enc + "/macro/toggle", body, 5000);
    }

    public static JSONObject deleteSkillMacro(String skillId) throws Exception {
        String enc = URLEncoder.encode(skillId == null ? "" : skillId.trim(), "UTF-8");
        return deleteJson("/api/skills/" + enc + "/macro", 5000);
    }

    public static JSONObject listSchedulerJobs() throws Exception {
        return getJson("/api/scheduler/jobs", 5000);
    }

    public static JSONObject upsertSchedulerJob(JSONObject payload) throws Exception {
        return postJson("/api/scheduler/jobs", payload, 6000);
    }

    public static JSONObject deleteSchedulerJob(String id) throws Exception {
        String enc = URLEncoder.encode(id, "UTF-8");
        return deleteJson("/api/scheduler/jobs/" + enc, 5000);
    }

    public static JSONObject toggleSchedulerJob(String id, boolean enabled) throws Exception {
        JSONObject body = new JSONObject();
        body.put("enabled", enabled);
        String enc = URLEncoder.encode(id, "UTF-8");
        return postJson("/api/scheduler/jobs/" + enc + "/toggle", body, 5000);
    }

    public static JSONObject listSchedulerRuns(String jobId, int limit) throws Exception {
        StringBuilder path = new StringBuilder("/api/scheduler/runs?limit=").append(Math.max(1, limit));
        if (jobId != null && !jobId.trim().isEmpty()) {
            path.append("&job_id=").append(URLEncoder.encode(jobId.trim(), "UTF-8"));
        }
        return getJson(path.toString(), 5000);
    }

    public static JSONObject postSentinelEvent(JSONObject payload) throws Exception {
        return postJson("/api/sentinel/event", payload, 3000);
    }

    public static JSONObject triggerSchedulerTick() throws Exception {
        return postJson("/api/scheduler/tick", new JSONObject(), 5000);
    }

    public static JSONObject controlVirtualDisplay(String operation, Integer width, Integer height, Integer dpi) throws Exception {
        JSONObject body = new JSONObject();
        body.put("operation", operation);
        if (width != null) body.put("width", width);
        if (height != null) body.put("height", height);
        if (dpi != null) body.put("dpi", dpi);
        return postJson("/api/vdisplay", body, 8000);
    }

    public static final class VDisplayFrame {
        public enum Status {
            FRAME,
            UNCHANGED,
            WAITING_FRAME,
            INACTIVE,
            ERROR
        }

        public final Status status;
        public final Bitmap bitmap;
        public final long frameSeq;
        public final int displayId;
        public final int width;
        public final int height;
        public final String error;

        VDisplayFrame(
            Status status,
            Bitmap bitmap,
            long frameSeq,
            int displayId,
            int width,
            int height,
            String error
        ) {
            this.status = status;
            this.bitmap = bitmap;
            this.frameSeq = frameSeq;
            this.displayId = displayId;
            this.width = width;
            this.height = height;
            this.error = error;
        }
    }

    public static VDisplayFrame fetchVirtualDisplayPreviewFrame(int maxDim, int quality, long sinceSeq) {
        HttpURLConnection conn = null;
        try {
            int effMaxDim = Math.max(240, Math.min(2160, maxDim));
            int effQuality = Math.max(30, Math.min(95, quality));
            StringBuilder url = new StringBuilder(DaemonManager.getClientBaseUrl())
                .append("/api/vdisplay/screenshot?max_dim=").append(effMaxDim)
                .append("&quality=").append(effQuality);
            if (sinceSeq > 0) {
                url.append("&since_seq=").append(sinceSeq);
            }
            conn = openConn(url.toString());
            attachAuth(conn);
            conn.setConnectTimeout(2000);
            conn.setReadTimeout(3500);
            int code = conn.getResponseCode();

            long seq = parseHeaderLong(conn.getHeaderField("X-VDisplay-Frame-Seq"), 0L);
            int dispId = (int) parseHeaderLong(conn.getHeaderField("X-VDisplay-Id"), 0L);
            int[] dims = parseSizeHeader(conn.getHeaderField("X-VDisplay-Size"));
            int w = dims[0];
            int h = dims[1];
            String stateHdr = conn.getHeaderField("X-VDisplay-State");

            if (code == 200) {
                byte[] bytes = readAllBytes(conn.getInputStream());
                Bitmap bmp = BitmapFactory.decodeByteArray(bytes, 0, bytes.length);
                if (bmp == null) {
                    return new VDisplayFrame(
                        VDisplayFrame.Status.ERROR, null, seq, dispId, w, h, "decode failed"
                    );
                }
                return new VDisplayFrame(VDisplayFrame.Status.FRAME, bmp, seq, dispId, w, h, null);
            }
            if (code == 304) {
                return new VDisplayFrame(
                    VDisplayFrame.Status.UNCHANGED, null, seq > 0 ? seq : sinceSeq, dispId, w, h, null
                );
            }

            InputStream errStream = conn.getErrorStream();
            String errBody = errStream != null
                ? new String(readAllBytes(errStream), StandardCharsets.UTF_8)
                : "";
            String errState = stateHdr != null ? stateHdr.trim() : "";
            String errMsg = "HTTP " + code;
            if (!errBody.isEmpty()) {
                try {
                    JSONObject obj = new JSONObject(errBody);
                    if (errState.isEmpty()) errState = obj.optString("state", "");
                    if (dispId <= 0) dispId = obj.optInt("display_id", 0);
                    if (w <= 0) w = obj.optInt("width", 0);
                    if (h <= 0) h = obj.optInt("height", 0);
                    String msg = obj.optString("error", "");
                    if (!msg.isEmpty()) errMsg = msg;
                } catch (Exception ignored) {
                }
            }
            if (code == 404 && "waiting_frame".equalsIgnoreCase(errState)) {
                return new VDisplayFrame(
                    VDisplayFrame.Status.WAITING_FRAME, null, 0L, dispId, w, h, errMsg
                );
            }
            if (code == 404 && "inactive".equalsIgnoreCase(errState)) {
                return new VDisplayFrame(
                    VDisplayFrame.Status.INACTIVE, null, 0L, 0, 0, 0, errMsg
                );
            }
            return new VDisplayFrame(VDisplayFrame.Status.ERROR, null, 0L, dispId, w, h, errMsg);
        } catch (Exception e) {
            return new VDisplayFrame(
                VDisplayFrame.Status.ERROR,
                null,
                0L,
                0,
                0,
                0,
                e.getMessage() != null ? e.getMessage() : "network error"
            );
        } finally {
            if (conn != null) conn.disconnect();
        }
    }

    private static long parseHeaderLong(String raw, long fallback) {
        if (raw == null || raw.trim().isEmpty()) return fallback;
        try {
            return Long.parseLong(raw.trim());
        } catch (Exception e) {
            return fallback;
        }
    }

    private static int[] parseSizeHeader(String raw) {
        int[] out = new int[]{0, 0};
        if (raw == null) return out;
        int idx = raw.indexOf('x');
        if (idx <= 0 || idx >= raw.length() - 1) return out;
        try {
            out[0] = Integer.parseInt(raw.substring(0, idx).trim());
            out[1] = Integer.parseInt(raw.substring(idx + 1).trim());
        } catch (Exception ignored) {
        }
        return out;
    }

    public static Bitmap fetchVirtualDisplayScreenshot() {
        HttpURLConnection conn = null;
        try {
            conn = openConn(DaemonManager.getClientBaseUrl() + "/api/vdisplay/screenshot");
            attachAuth(conn);
            conn.setConnectTimeout(3000);
            conn.setReadTimeout(6000);
            if (conn.getResponseCode() != 200) return null;
            byte[] bytes = readAllBytes(conn.getInputStream());
            return BitmapFactory.decodeByteArray(bytes, 0, bytes.length);
        } catch (Exception e) {
            return null;
        } finally {
            if (conn != null) conn.disconnect();
        }
    }

    public static JSONObject runForensics(String focus, String packageName, int sampleSecs) throws Exception {
        StringBuilder path = new StringBuilder("/api/forensics?focus=");
        path.append(URLEncoder.encode(focus != null ? focus : "all", "UTF-8"));
        path.append("&sample_secs=").append(Math.max(1, Math.min(8, sampleSecs)));
        if (packageName != null && !packageName.trim().isEmpty()) {
            path.append("&package_name=").append(URLEncoder.encode(packageName.trim(), "UTF-8"));
        }
        return getJson(path.toString(), 25000);
    }

    public static JSONObject getMcpInfo() throws Exception {
        return getJson("/api/mcp/info", 4000);
    }

    // === L3 Physical AI KVM APIs ===

    public static JSONObject getKvmStatus() throws Exception {
        return getJson("/api/kvm/status", 8000);
    }

    public static JSONObject controlKvmGadget(
        String profile,
        boolean keepAdb,
        String mouseMode,
        String isoPath,
        boolean cdrom,
        boolean readOnly
    ) throws Exception {
        JSONObject body = new JSONObject();
        body.put("profile", profile);
        body.put("keep_adb", keepAdb);
        if (mouseMode != null && !mouseMode.isEmpty()) body.put("mouse_mode", mouseMode);
        if (isoPath != null && !isoPath.trim().isEmpty()) body.put("iso_path", isoPath.trim());
        body.put("cdrom", cdrom);
        body.put("read_only", readOnly);
        return postJson("/api/kvm/gadget", body, 15000);
    }

    public static JSONObject controlKvmIso(String operation, String path, boolean cdrom, boolean readOnly, Integer sizeMb) throws Exception {
        JSONObject body = new JSONObject();
        body.put("operation", operation);
        if (path != null && !path.trim().isEmpty()) body.put("path", path.trim());
        body.put("cdrom", cdrom);
        body.put("read_only", readOnly);
        if (sizeMb != null) body.put("size_mb", sizeMb);
        return postJson("/api/kvm/iso", body, 15000);
    }

    public static JSONObject sendKvmHidKey(String keys, int repeat) throws Exception {
        JSONObject body = new JSONObject();
        body.put("kind", "key");
        body.put("keys", keys);
        body.put("repeat", repeat);
        return postJson("/api/kvm/hid", body, 8000);
    }

    public static JSONObject sendKvmHidType(String text, boolean pressEnter) throws Exception {
        JSONObject body = new JSONObject();
        body.put("kind", "type");
        body.put("text", text);
        body.put("press_enter", pressEnter);
        return postJson("/api/kvm/hid", body, 15000);
    }

    public static JSONObject sendKvmHidMouse(String operation, Integer dx, Integer dy, String button, Integer wheel) throws Exception {
        JSONObject body = new JSONObject();
        body.put("kind", "mouse");
        body.put("operation", operation);
        if (dx != null) body.put("dx", dx);
        if (dy != null) body.put("dy", dy);
        if (button != null) body.put("button", button);
        if (wheel != null) body.put("wheel", wheel);
        return postJson("/api/kvm/hid", body, 8000);
    }

    public static Bitmap fetchKvmCameraFrame(String lens) {
        HttpURLConnection conn = null;
        try {
            String l = URLEncoder.encode(lens != null ? lens : "back", "UTF-8");
            conn = openConn(DaemonManager.getClientBaseUrl() + "/api/kvm/camera?lens=" + l + "&quality=82");
            attachAuth(conn);
            conn.setConnectTimeout(4000);
            conn.setReadTimeout(12000);
            if (conn.getResponseCode() != 200) return null;
            byte[] bytes = readAllBytes(conn.getInputStream());
            return BitmapFactory.decodeByteArray(bytes, 0, bytes.length);
        } catch (Exception e) {
            return null;
        } finally {
            if (conn != null) conn.disconnect();
        }
    }

    // === LSPilot Analysis & Dynamic Hook APIs ===

    public static JSONObject pilotStatus() throws Exception {
        return getJson("/api/pilot/status", 12000);
    }

    public static JSONObject pilotAnalyzeApk(String packageName, String mode, String query, String className, String methodName, int limit) throws Exception {
        JSONObject body = new JSONObject();
        body.put("package_name", packageName);
        body.put("mode", mode != null ? mode : "summary");
        if (query != null && !query.trim().isEmpty()) body.put("query", query.trim());
        if (className != null && !className.trim().isEmpty()) body.put("class_name", className.trim());
        if (methodName != null && !methodName.trim().isEmpty()) body.put("method_name", methodName.trim());
        body.put("limit", limit);
        return postJson("/api/pilot/analyze", body, 45000);
    }

    public static JSONObject pilotGetRules(String packageName) throws Exception {
        String enc = URLEncoder.encode(packageName, "UTF-8");
        return getJson("/api/pilot/rules/" + enc, 8000);
    }

    public static JSONObject pilotManageRules(String operation, String packageName, String ruleJson, String ruleId, Boolean enabled, boolean restartTarget) throws Exception {
        JSONObject body = new JSONObject();
        body.put("operation", operation);
        body.put("package_name", packageName);
        if (ruleJson != null && !ruleJson.trim().isEmpty()) body.put("rule_json", ruleJson.trim());
        if (ruleId != null && !ruleId.trim().isEmpty()) body.put("rule_id", ruleId.trim());
        if (enabled != null) body.put("enabled", enabled);
        body.put("restart_target", restartTarget);
        return postJson("/api/pilot/rules", body, 15000);
    }

    public static JSONObject pilotDeployScript(String packageName, String scriptId, String className, String javaSource, boolean restartTarget) throws Exception {
        JSONObject body = new JSONObject();
        body.put("package_name", packageName);
        body.put("script_id", scriptId);
        if (className != null && !className.trim().isEmpty()) body.put("class_name", className.trim());
        body.put("java_source", javaSource);
        body.put("restart_target", restartTarget);
        return postJson("/api/pilot/script", body, 60000);
    }

    public static JSONObject pilotReadLogs(String packageName, int lines) throws Exception {
        String enc = URLEncoder.encode(packageName, "UTF-8");
        return getJson("/api/pilot/logs/" + enc + "?lines=" + Math.max(10, Math.min(400, lines)), 10000);
    }

    public static JSONObject pilotManageScripts(String operation, String packageName, String scriptId, boolean restartTarget) throws Exception {
        JSONObject body = new JSONObject();
        body.put("operation", operation);
        body.put("package_name", packageName);
        if (scriptId != null && !scriptId.trim().isEmpty()) body.put("script_id", scriptId.trim());
        body.put("restart_target", restartTarget);
        return postJson("/api/pilot/scripts", body, 15000);
    }

    public static JSONObject pilotCleanupPackage(String packageName, boolean forceStop) throws Exception {
        JSONObject body = new JSONObject();
        body.put("package_name", packageName);
        body.put("force_stop", forceStop);
        return postJson("/api/pilot/cleanup", body, 15000);
    }

    public static JSONObject getStatus() throws Exception {
        return getJson("/api/status", 3000);
    }

    public static JSONObject getConfig() throws Exception {
        return getJson("/api/config", 3000);
    }

    public static JSONObject saveConfig(
        String baseUrl,
        String model,
        String apiKey,
        String mode,
        Integer maxSteps,
        Boolean captureScreenshots
    ) throws Exception {
        return saveConfig(baseUrl, model, apiKey, mode, maxSteps, captureScreenshots, null, null, null, null, null, null, null);
    }

    public static JSONObject saveConfig(
        String baseUrl,
        String model,
        String apiKey,
        String mode,
        Integer maxSteps,
        Boolean captureScreenshots,
        Boolean includeShellTool,
        Boolean enableVolumeKillswitch
    ) throws Exception {
        return saveConfig(baseUrl, model, apiKey, mode, maxSteps, captureScreenshots, includeShellTool, enableVolumeKillswitch, null, null, null, null, null);
    }

    public static JSONObject saveConfig(
        String baseUrl,
        String model,
        String apiKey,
        String mode,
        Integer maxSteps,
        Boolean captureScreenshots,
        Boolean includeShellTool,
        Boolean enableVolumeKillswitch,
        String reasoningEffort
    ) throws Exception {
        return saveConfig(baseUrl, model, apiKey, mode, maxSteps, captureScreenshots, includeShellTool, enableVolumeKillswitch, reasoningEffort, null, null, null, null);
    }

    public static JSONObject saveConfig(
        String baseUrl,
        String model,
        String apiKey,
        String mode,
        Integer maxSteps,
        Boolean captureScreenshots,
        Boolean includeShellTool,
        Boolean enableVolumeKillswitch,
        String reasoningEffort,
        Boolean enableVision,
        String githubProxy,
        String providerDialect
    ) throws Exception {
        return saveConfig(baseUrl, model, apiKey, mode, maxSteps, captureScreenshots, includeShellTool, enableVolumeKillswitch, reasoningEffort, enableVision, githubProxy, providerDialect, null);
    }

    public static JSONObject saveConfig(
        String baseUrl,
        String model,
        String apiKey,
        String mode,
        Integer maxSteps,
        Boolean captureScreenshots,
        Boolean includeShellTool,
        Boolean enableVolumeKillswitch,
        String reasoningEffort,
        Boolean enableVision,
        String githubProxy,
        String providerDialect,
        Boolean enableSkills
    ) throws Exception {
        JSONObject body = new JSONObject();
        if (baseUrl != null && !baseUrl.trim().isEmpty()) body.put("base_url", baseUrl.trim());
        if (model != null && !model.trim().isEmpty()) body.put("model", model.trim());
        if (reasoningEffort != null && !reasoningEffort.trim().isEmpty()) body.put("reasoning_effort", reasoningEffort.trim());
        if (providerDialect != null && !providerDialect.trim().isEmpty()) body.put("provider_dialect", providerDialect.trim());
        if (apiKey != null && !apiKey.trim().isEmpty()) body.put("api_key", apiKey.trim());
        if (mode != null && !mode.trim().isEmpty()) body.put("mode", mode.trim());
        if (maxSteps != null) body.put("max_steps", maxSteps);
        if (captureScreenshots != null) body.put("capture_screenshots", captureScreenshots);
        if (includeShellTool != null) body.put("include_shell_tool", includeShellTool);
        if (enableVolumeKillswitch != null) body.put("enable_volume_killswitch", enableVolumeKillswitch);
        if (enableVision != null) body.put("enable_vision", enableVision);
        if (enableSkills != null) body.put("enable_skills", enableSkills);
        if (githubProxy != null) body.put("github_proxy", githubProxy.trim());
        return postJson("/api/config", body, 5000);
    }

    public static JSONObject saveConfigJson(JSONObject body) throws Exception {
        return postJson("/api/config", body != null ? body : new JSONObject(), 5000);
    }

    // === Multi-AI Provider APIs ===

    public static JSONObject listProviders() throws Exception {
        return getJson("/api/providers", 5000);
    }

    public static JSONObject saveProvider(JSONObject payload) throws Exception {
        return postJson("/api/providers", payload, 12000);
    }

    public static JSONObject deleteProvider(String id) throws Exception {
        String enc = URLEncoder.encode(id, "UTF-8");
        return deleteJson("/api/providers/" + enc, 5000);
    }

    public static JSONObject switchProvider(String providerId, String model, String reasoningEffort) throws Exception {
        JSONObject body = new JSONObject();
        body.put("provider_id", providerId);
        if (model != null && !model.trim().isEmpty()) body.put("model", model.trim());
        if (reasoningEffort != null && !reasoningEffort.trim().isEmpty()) body.put("reasoning_effort", reasoningEffort.trim());
        return postJson("/api/providers/active", body, 5000);
    }

    public static JSONObject importCodexAuth(String rawJson, String authPath, boolean setActive) throws Exception {
        JSONObject body = new JSONObject();
        if (rawJson != null && !rawJson.trim().isEmpty()) body.put("raw_json", rawJson.trim());
        if (authPath != null && !authPath.trim().isEmpty()) body.put("auth_path", authPath.trim());
        body.put("set_active", setActive);
        return postJson("/api/providers/codex/import", body, 14000);
    }

    public static JSONObject fetchProviderModels(String providerId) throws Exception {
        return fetchProviderModels(providerId, null);
    }

    public static JSONObject fetchProviderModels(String providerId, JSONObject overridesOrNull) throws Exception {
        String enc = URLEncoder.encode(providerId, "UTF-8");
        JSONObject body = overridesOrNull != null ? overridesOrNull : new JSONObject();
        return postJson("/api/providers/" + enc + "/models", body, 20000);
    }

    public static JSONObject resetProviderModels(String providerId) throws Exception {
        String enc = URLEncoder.encode(providerId, "UTF-8");
        return postJson("/api/providers/" + enc + "/reset-models", new JSONObject(), 5000);
    }

    // === Skill Workshop & Cultivation APIs ===

    public static JSONArray listSkills() throws Exception {
        JSONObject obj = getJson("/api/skills", 5000);
        return obj.optJSONArray("skills") != null ? obj.getJSONArray("skills") : new JSONArray();
    }

    public static JSONObject getSkill(String skillId) throws Exception {
        String enc = URLEncoder.encode(skillId, "UTF-8");
        return getJson("/api/skills/" + enc, 5000);
    }

    public static JSONObject saveSkill(JSONObject payload) throws Exception {
        return postJson("/api/skills", payload, 6000);
    }

    public static JSONObject deleteSkill(String skillId) throws Exception {
        String enc = URLEncoder.encode(skillId, "UTF-8");
        return deleteJson("/api/skills/" + enc, 5000);
    }

    public static JSONObject toggleSkill(String skillId, boolean enabled) throws Exception {
        JSONObject body = new JSONObject();
        body.put("enabled", enabled);
        String enc = URLEncoder.encode(skillId, "UTF-8");
        return postJson("/api/skills/" + enc + "/toggle", body, 5000);
    }

    public static JSONObject addSkillLesson(String skillId, String lesson, String kind) throws Exception {
        JSONObject body = new JSONObject();
        body.put("lesson", lesson);
        if (kind != null && !kind.isEmpty()) body.put("kind", kind);
        String enc = URLEncoder.encode(skillId, "UTF-8");
        return postJson("/api/skills/" + enc + "/lesson", body, 5000);
    }

    public static JSONObject cultivateSkill(JSONObject payload) throws Exception {
        return postJson("/api/skills/cultivate", payload, 90000);
    }

    public static JSONObject importSkillMd(String skillMd, String idOverride) throws Exception {
        JSONObject body = new JSONObject();
        body.put("skill_md", skillMd);
        if (idOverride != null && !idOverride.trim().isEmpty()) body.put("id", idOverride.trim());
        return postJson("/api/skills/import", body, 6000);
    }

    public static JSONObject observe() throws Exception {
        return getJson("/api/observe", 15000);
    }

    public static JSONObject startTask(String task, String model, String mode) throws Exception {
        return startTask(task, null, model, mode, null, null, null, null);
    }

    public static JSONObject startTask(String task, String model, String mode, String reasoningEffort) throws Exception {
        return startTask(task, null, model, mode, reasoningEffort, null, null, null);
    }

    public static JSONObject startTask(
        String task,
        String model,
        String mode,
        String reasoningEffort,
        String continueSessionId
    ) throws Exception {
        return startTask(task, null, model, mode, reasoningEffort, continueSessionId, null, null);
    }

    public static JSONObject startTask(
        String task,
        String providerId,
        String model,
        String mode,
        String reasoningEffort,
        String continueSessionId,
        String skillId,
        String practiceSkillId
    ) throws Exception {
        return startTask(task, providerId, model, mode, reasoningEffort, continueSessionId, skillId, practiceSkillId, null);
    }

    public static JSONObject startTask(
        String task,
        String providerId,
        String model,
        String mode,
        String reasoningEffort,
        String continueSessionId,
        String skillId,
        String practiceSkillId,
        Integer maxSteps
    ) throws Exception {
        return startTask(task, providerId, model, mode, reasoningEffort, continueSessionId, skillId, practiceSkillId, maxSteps, null);
    }

    public static JSONObject startTask(
        String task,
        String providerId,
        String model,
        String mode,
        String reasoningEffort,
        String continueSessionId,
        String skillId,
        String practiceSkillId,
        Integer maxSteps,
        Boolean virtualDisplay
    ) throws Exception {
        return startTask(
            task, providerId, model, mode, reasoningEffort, continueSessionId,
            skillId, practiceSkillId, maxSteps, virtualDisplay, null, null, null
        );
    }

    public static JSONObject startTask(
        String task,
        String providerId,
        String model,
        String mode,
        String reasoningEffort,
        String continueSessionId,
        String skillId,
        String practiceSkillId,
        Integer maxSteps,
        Boolean virtualDisplay,
        String profile,
        String observeMode,
        JSONArray attachments
    ) throws Exception {
        JSONObject body = new JSONObject();
        body.put("task", task);
        if (continueSessionId != null && !continueSessionId.trim().isEmpty()) {
            body.put("session_id", continueSessionId.trim());
        }
        if (providerId != null && !providerId.trim().isEmpty()) body.put("provider_id", providerId.trim());
        if (model != null && !model.trim().isEmpty()) body.put("model", model.trim());
        if (mode != null && !mode.trim().isEmpty()) body.put("mode", mode.trim());
        if (reasoningEffort != null && !reasoningEffort.trim().isEmpty()) body.put("reasoning_effort", reasoningEffort.trim());
        if (skillId != null && !skillId.trim().isEmpty()) {
            JSONArray arr = new JSONArray();
            arr.put(skillId.trim());
            body.put("skill_ids", arr);
        }
        if (practiceSkillId != null && !practiceSkillId.trim().isEmpty()) {
            body.put("practice_skill_id", practiceSkillId.trim());
        }
        if (maxSteps != null) {
            body.put("max_steps", maxSteps);
        }
        if (virtualDisplay != null && virtualDisplay) {
            body.put("virtual_display", true);
        }
        if (profile != null && !profile.trim().isEmpty()) {
            body.put("profile", profile.trim());
        }
        if (observeMode != null && !observeMode.trim().isEmpty()) {
            body.put("observe_mode", observeMode.trim());
        }
        if (attachments != null && attachments.length() > 0) {
            body.put("attachments", attachments);
        }
        return postJson("/api/tasks", body, 5000);
    }

    public static JSONObject steerTask(String sessionId, String text) throws Exception {
        if (sessionId == null || sessionId.trim().isEmpty()) {
            throw new IllegalArgumentException("missing session_id");
        }
        JSONObject body = new JSONObject();
        body.put("text", text != null ? text.trim() : "");
        String enc = URLEncoder.encode(sessionId.trim(), "UTF-8");
        return postJson("/api/tasks/" + enc + "/steer", body, 4000);
    }

    public static JSONObject stopAllTasks() throws Exception {
        return postJson("/api/tasks/stop", new JSONObject().put("all", true), 4000);
    }

    public static JSONObject stopTask(String sessionId) throws Exception {
        if (!TaskSelection.valid(sessionId)) throw new IllegalArgumentException("missing session_id");
        return postJson("/api/tasks/stop", new JSONObject().put("session_id", sessionId), 4000);
    }


    public static JSONObject resolveApproval(String requestId, boolean approved, String note) throws Exception {
        return resolveApproval(requestId, approved, note, false);
    }

    public static JSONObject resolveApproval(
        String requestId,
        boolean approved,
        String note,
        boolean allowSessionScope
    ) throws Exception {
        JSONObject body = new JSONObject();
        body.put("approved", approved);
        if (note != null && !note.trim().isEmpty()) {
            body.put("note", note.trim());
        }
        if (allowSessionScope) {
            body.put("allow_session_scope", true);
        }
        String enc = URLEncoder.encode(requestId, "UTF-8");
        return postJson("/api/approvals/" + enc, body, 5000);
    }

    // === Phase 1-3: Memories, Fork/Compact, Jobs & External MCP Clients ===

    public static JSONArray listMemories(String category, String query) throws Exception {
        StringBuilder path = new StringBuilder("/api/memories");
        String sep = "?";
        if (category != null && !category.trim().isEmpty()) {
            path.append(sep).append("category=").append(URLEncoder.encode(category.trim(), "UTF-8"));
            sep = "&";
        }
        if (query != null && !query.trim().isEmpty()) {
            path.append(sep).append("q=").append(URLEncoder.encode(query.trim(), "UTF-8"));
        }
        JSONObject obj = getJson(path.toString(), 5000);
        return obj.optJSONArray("memories") != null ? obj.getJSONArray("memories") : new JSONArray();
    }

    public static JSONObject saveMemory(String category, String key, String content, String tagsCsv) throws Exception {
        JSONObject body = new JSONObject();
        body.put("category", (category == null || category.trim().isEmpty()) ? "note" : category.trim());
        body.put("key", key == null ? "" : key.trim());
        body.put("content", content == null ? "" : content.trim());
        JSONArray tags = new JSONArray();
        if (tagsCsv != null && !tagsCsv.trim().isEmpty()) {
            for (String part : tagsCsv.split(",")) {
                String t = part.trim();
                if (!t.isEmpty()) tags.put(t);
            }
        }
        body.put("tags", tags);
        return postJson("/api/memories", body, 5000);
    }

    public static JSONObject deleteMemory(String id) throws Exception {
        String enc = URLEncoder.encode(id, "UTF-8");
        return deleteJson("/api/memories/" + enc, 5000);
    }

    public static JSONObject forkSession(String sessionId, Integer step) throws Exception {
        JSONObject body = new JSONObject();
        if (step != null && step > 0) {
            body.put("step", step);
        }
        String enc = URLEncoder.encode(sessionId, "UTF-8");
        return postJson("/api/sessions/" + enc + "/fork", body, 8000);
    }

    public static JSONObject compactSession(String sessionId) throws Exception {
        String enc = URLEncoder.encode(sessionId, "UTF-8");
        return postJson("/api/sessions/" + enc + "/compact", new JSONObject(), 20000);
    }

    public static JSONArray listJobs() throws Exception {
        JSONObject obj = getJson("/api/jobs", 5000);
        return obj.optJSONArray("jobs") != null ? obj.getJSONArray("jobs") : new JSONArray();
    }

    public static JSONObject cancelJob(String jobId) throws Exception {
        String enc = URLEncoder.encode(jobId, "UTF-8");
        return postJson("/api/jobs/" + enc + "/cancel", new JSONObject(), 5000);
    }

    public static JSONArray listMcpClients() throws Exception {
        JSONObject obj = getJson("/api/mcp/clients", 5000);
        return obj.optJSONArray("clients") != null ? obj.getJSONArray("clients") : new JSONArray();
    }

    public static JSONObject saveMcpClient(JSONObject payload) throws Exception {
        return postJson("/api/mcp/clients", payload != null ? payload : new JSONObject(), 8000);
    }

    public static JSONObject deleteMcpClient(String id) throws Exception {
        String enc = URLEncoder.encode(id, "UTF-8");
        return deleteJson("/api/mcp/clients/" + enc, 5000);
    }

    public static JSONObject probeMcpClient(String id) throws Exception {
        String enc = URLEncoder.encode(id, "UTF-8");
        return postJson("/api/mcp/clients/" + enc + "/probe", new JSONObject(), 15000);
    }

    public static JSONObject probeAllMcpClients(String groupOrNull) throws Exception {
        JSONObject body = new JSONObject();
        if (groupOrNull != null && !groupOrNull.trim().isEmpty()) {
            body.put("group", groupOrNull.trim());
        }
        return postJson("/api/mcp/clients/probe-all", body, 25000);
    }

    public static JSONArray listSshHosts() throws Exception {
        JSONObject obj = getJson("/api/ssh/hosts", 5000);
        return obj.optJSONArray("hosts") != null ? obj.getJSONArray("hosts") : new JSONArray();
    }

    public static JSONObject saveSshHost(JSONObject payload) throws Exception {
        return postJson("/api/ssh/hosts", payload != null ? payload : new JSONObject(), 6000);
    }

    public static JSONObject deleteSshHost(String id) throws Exception {
        String enc = URLEncoder.encode(id, "UTF-8");
        return deleteJson("/api/ssh/hosts/" + enc, 5000);
    }

    public static JSONObject probeSshHost(String id) throws Exception {
        String enc = URLEncoder.encode(id, "UTF-8");
        return postJson("/api/ssh/hosts/" + enc + "/probe", new JSONObject(), 18000);
    }

    public static JSONObject probeAllSshHosts(String groupOrNull) throws Exception {
        JSONObject body = new JSONObject();
        if (groupOrNull != null && !groupOrNull.trim().isEmpty()) {
            body.put("group", groupOrNull.trim());
        }
        return postJson("/api/ssh/hosts/probe-all", body, 25000);
    }

    public static JSONArray listChannels() throws Exception {
        JSONObject obj = getJson("/api/channels", 5000);
        return obj.optJSONArray("channels") != null ? obj.getJSONArray("channels") : new JSONArray();
    }

    public static JSONObject saveChannel(JSONObject body) throws Exception {
        return postJson("/api/channels", body, 6000);
    }

    public static JSONObject deleteChannel(String id) throws Exception {
        String enc = URLEncoder.encode(id, "UTF-8");
        return deleteJson("/api/channels/" + enc, 5000);
    }

    public static JSONObject startChannel(String id) throws Exception {
        String enc = URLEncoder.encode(id, "UTF-8");
        return postJson("/api/channels/" + enc + "/start", new JSONObject(), 6000);
    }

    public static JSONObject stopChannel(String id) throws Exception {
        String enc = URLEncoder.encode(id, "UTF-8");
        return postJson("/api/channels/" + enc + "/stop", new JSONObject(), 6000);
    }

    public static JSONObject testChannel(String id) throws Exception {
        String enc = URLEncoder.encode(id, "UTF-8");
        return postJson("/api/channels/" + enc + "/test", new JSONObject(), 15000);
    }

    public static JSONArray listSessions() throws Exception {
        JSONObject obj = getJson("/api/sessions", 5000);
        return obj.optJSONArray("sessions") != null ? obj.getJSONArray("sessions") : new JSONArray();
    }

    public static JSONArray loadSessionEvents(String sessionId) throws Exception {
        String enc = URLEncoder.encode(sessionId, "UTF-8");
        JSONObject obj = getJson("/api/sessions/" + enc, 8000);
        return obj.optJSONArray("events") != null ? obj.getJSONArray("events") : new JSONArray();
    }

    public static JSONObject deleteSession(String sessionId) throws Exception {
        String enc = URLEncoder.encode(sessionId, "UTF-8");
        return deleteJson("/api/sessions/" + enc, 5000);
    }

    public static Bitmap fetchScreenshot(String sessionId, String file) {
        HttpURLConnection conn = null;
        try {
            String path = "/api/sessions/" + URLEncoder.encode(sessionId, "UTF-8")
                + "/screenshots/" + URLEncoder.encode(file, "UTF-8");
            conn = openConn(DaemonManager.getClientBaseUrl() + path);
            attachAuth(conn);
            conn.setConnectTimeout(3000);
            conn.setReadTimeout(8000);
            if (conn.getResponseCode() != 200) return null;
            byte[] bytes = readAllBytes(conn.getInputStream());
            BitmapFactory.Options opts = new BitmapFactory.Options();
            opts.inSampleSize = 4;
            return BitmapFactory.decodeByteArray(bytes, 0, bytes.length, opts);
        } catch (Exception e) {
            return null;
        } finally {
            if (conn != null) conn.disconnect();
        }
    }

    /** Blocking SSE loop; run on a dedicated background thread. */
    public static void streamEvents(EventCallback cb, AtomicBoolean running) {
        streamEvents(cb, running, null, null);
    }

    /**
     * Blocking SSE loop with bounded read timeout, active connection tracking (for instant
     * force-reconnect), and per-line liveness notification (including SSE keep-alive comments).
     */
    public static void streamEvents(
        EventCallback cb,
        AtomicBoolean running,
        AtomicReference<HttpURLConnection> activeConnRef,
        Runnable onLineActivity
    ) {
        while (running.get()) {
            HttpURLConnection conn = null;
            try {
                conn = openConn(DaemonManager.getClientBaseUrl() + "/api/events");
                if (activeConnRef != null) {
                    activeConnRef.set(conn);
                }
                attachAuth(conn);
                conn.setConnectTimeout(3000);
                conn.setReadTimeout(SSE_READ_TIMEOUT_MS);
                conn.setRequestProperty("Accept", "text/event-stream");
                conn.setRequestProperty("Cache-Control", "no-cache");
                int code = conn.getResponseCode();
                if (code != 200) {
                    cb.onConnectionState(false);
                    sleepQuietly(1500);
                    continue;
                }
                if (onLineActivity != null) {
                    onLineActivity.run();
                }
                cb.onConnectionState(true);
                try (BufferedReader br = new BufferedReader(
                    new InputStreamReader(conn.getInputStream(), StandardCharsets.UTF_8)
                )) {
                    String line;
                    while (running.get() && (line = br.readLine()) != null) {
                        if (onLineActivity != null) {
                            onLineActivity.run();
                        }
                        if (line.startsWith("data:")) {
                            String payload = line.substring(5).trim();
                            if (!payload.isEmpty()) {
                                try {
                                    cb.onEvent(new JSONObject(payload));
                                } catch (Exception ignored) {
                                }
                            }
                        }
                    }
                }
            } catch (Exception ignored) {
            } finally {
                if (activeConnRef != null) {
                    activeConnRef.compareAndSet(conn, null);
                }
                if (conn != null) {
                    try {
                        conn.disconnect();
                    } catch (Exception ignored) {
                    }
                }
                cb.onConnectionState(false);
            }
            if (running.get()) {
                sleepQuietly(1200);
            }
        }
    }

    public static JSONObject getLocalLlmStatus() throws Exception {
        return getJson("/api/local-llm/status", 5000);
    }

    public static JSONObject listLocalLlmModels() throws Exception {
        return getJson("/api/local-llm/models", 5000);
    }

    public static JSONObject probeLocalLlm(boolean force) throws Exception {
        JSONObject body = new JSONObject();
        body.put("force", force);
        return postJson("/api/local-llm/probe", body, 6000);
    }

    public static JSONObject saveLocalLlmConfig(JSONObject payload) throws Exception {
        return postJson("/api/local-llm/config", payload != null ? payload : new JSONObject(), 6000);
    }

    public static JSONObject startLocalLlm(String modelOrNull) throws Exception {
        JSONObject body = new JSONObject();
        if (modelOrNull != null && !modelOrNull.trim().isEmpty()) {
            body.put("model", modelOrNull.trim());
        }
        return postJson("/api/local-llm/start", body, 10000);
    }

    public static JSONObject stopLocalLlm() throws Exception {
        return postJson("/api/local-llm/stop", new JSONObject(), 8000);
    }

    public static JSONObject deleteLocalLlmModel(String relativePath) throws Exception {
        String[] parts = relativePath.split("/");
        StringBuilder enc = new StringBuilder();
        for (int i = 0; i < parts.length; i++) {
            if (i > 0) enc.append('/');
            enc.append(URLEncoder.encode(parts[i], "UTF-8").replace("+", "%20"));
        }
        return deleteJson("/api/local-llm/models/" + enc, 6000);
    }

    public static JSONObject getLocalLlmLogs(int bytes) throws Exception {
        int clamped = Math.max(512, Math.min(32768, bytes));
        return getJson("/api/local-llm/logs?bytes=" + clamped, 5000);
    }

    private static JSONObject getJson(String path, int timeoutMs) throws Exception {
        HttpURLConnection conn = openConn(DaemonManager.getClientBaseUrl() + path);
        attachAuth(conn);
        conn.setConnectTimeout(timeoutMs);
        conn.setReadTimeout(timeoutMs);
        conn.setRequestMethod("GET");
        try {
            return readJsonResponse(conn);
        } finally {
            conn.disconnect();
        }
    }

    private static JSONObject deleteJson(String path, int timeoutMs) throws Exception {
        HttpURLConnection conn = openConn(DaemonManager.getClientBaseUrl() + path);
        attachAuth(conn);
        conn.setConnectTimeout(timeoutMs);
        conn.setReadTimeout(timeoutMs);
        conn.setRequestMethod("DELETE");
        try {
            return readJsonResponse(conn);
        } finally {
            conn.disconnect();
        }
    }

    private static JSONObject postJson(String path, JSONObject body, int timeoutMs) throws Exception {
        HttpURLConnection conn = openConn(DaemonManager.getClientBaseUrl() + path);
        attachAuth(conn);
        conn.setConnectTimeout(timeoutMs);
        conn.setReadTimeout(timeoutMs);
        conn.setRequestMethod("POST");
        conn.setDoOutput(true);
        conn.setRequestProperty("Content-Type", "application/json; charset=utf-8");
        byte[] payload = body.toString().getBytes(StandardCharsets.UTF_8);
        try (OutputStream os = conn.getOutputStream()) {
            os.write(payload);
        }
        try {
            return readJsonResponse(conn);
        } finally {
            conn.disconnect();
        }
    }

    private static JSONObject readJsonResponse(HttpURLConnection conn) throws Exception {
        int code = conn.getResponseCode();
        InputStream is = (code >= 200 && code < 400) ? conn.getInputStream() : conn.getErrorStream();
        String text = is != null ? new String(readAllBytes(is), StandardCharsets.UTF_8) : "{}";
        JSONObject json = new JSONObject(text.isEmpty() ? "{}" : text);
        if (code >= 400 && !json.has("error")) {
            json.put("error", "HTTP " + code);
        }
        return json;
    }

    private static byte[] readAllBytes(InputStream is) throws Exception {
        ByteArrayOutputStream bos = new ByteArrayOutputStream();
        byte[] buf = new byte[4096];
        int n;
        while ((n = is.read(buf)) != -1) {
            bos.write(buf, 0, n);
        }
        return bos.toByteArray();
    }

    private static void sleepQuietly(long ms) {
        try {
            Thread.sleep(ms);
        } catch (InterruptedException ignored) {
        }
    }
}
