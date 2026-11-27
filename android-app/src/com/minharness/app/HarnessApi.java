package com.minharness.app;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import org.json.JSONArray;
import org.json.JSONObject;
import java.io.BufferedReader;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

public final class HarnessApi {
    /**
     * Bounded SSE socket read timeout. The daemon emits a keep-alive comment every 10s
     * (15s on older builds); timing out after 28s prevents half-open zombie TCP sockets
     * (e.g. caused by OEM background firewalls dropping loopback ACKs) from hanging forever.
     */
    public static final int SSE_READ_TIMEOUT_MS = 28_000;
    private static volatile String authToken = "";

    public interface EventCallback {
        void onConnectionState(boolean connected);
        void onEvent(JSONObject event);
    }

    public static void setAuthToken(String token) {
        authToken = token != null ? token.trim() : "";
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

    public static JSONObject controlVirtualDisplay(String operation, Integer width, Integer height, Integer dpi) throws Exception {
        JSONObject body = new JSONObject();
        body.put("operation", operation);
        if (width != null) body.put("width", width);
        if (height != null) body.put("height", height);
        if (dpi != null) body.put("dpi", dpi);
        return postJson("/api/vdisplay", body, 8000);
    }

    public static Bitmap fetchVirtualDisplayScreenshot() {
        HttpURLConnection conn = null;
        try {
            conn = (HttpURLConnection) new URL(DaemonManager.BASE_URL + "/api/vdisplay/screenshot").openConnection();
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
        return postJson("/api/tasks", body, 5000);
    }

    public static JSONObject stopTask() throws Exception {
        return postJson("/api/tasks/stop", new JSONObject(), 4000);
    }

    public static JSONObject resolveApproval(String requestId, boolean approved, String note) throws Exception {
        JSONObject body = new JSONObject();
        body.put("approved", approved);
        if (note != null && !note.trim().isEmpty()) {
            body.put("note", note.trim());
        }
        String enc = URLEncoder.encode(requestId, "UTF-8");
        return postJson("/api/approvals/" + enc, body, 5000);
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
            conn = (HttpURLConnection) new URL(DaemonManager.BASE_URL + path).openConnection();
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
                conn = (HttpURLConnection) new URL(DaemonManager.BASE_URL + "/api/events").openConnection();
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

    private static JSONObject getJson(String path, int timeoutMs) throws Exception {
        HttpURLConnection conn = (HttpURLConnection) new URL(DaemonManager.BASE_URL + path).openConnection();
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
        HttpURLConnection conn = (HttpURLConnection) new URL(DaemonManager.BASE_URL + path).openConnection();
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
        HttpURLConnection conn = (HttpURLConnection) new URL(DaemonManager.BASE_URL + path).openConnection();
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
