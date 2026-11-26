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

public final class HarnessApi {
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
        return saveConfig(baseUrl, model, apiKey, mode, maxSteps, captureScreenshots, null, null, null, null, null, null);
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
        return saveConfig(baseUrl, model, apiKey, mode, maxSteps, captureScreenshots, includeShellTool, enableVolumeKillswitch, null, null, null, null);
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
        return saveConfig(baseUrl, model, apiKey, mode, maxSteps, captureScreenshots, includeShellTool, enableVolumeKillswitch, reasoningEffort, null, null, null);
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
        if (githubProxy != null) body.put("github_proxy", githubProxy.trim());
        return postJson("/api/config", body, 5000);
    }

    public static JSONObject observe() throws Exception {
        return getJson("/api/observe", 15000);
    }

    public static JSONObject startTask(String task, String model, String mode) throws Exception {
        return startTask(task, model, mode, null, null);
    }

    public static JSONObject startTask(String task, String model, String mode, String reasoningEffort) throws Exception {
        return startTask(task, model, mode, reasoningEffort, null);
    }

    public static JSONObject startTask(
        String task,
        String model,
        String mode,
        String reasoningEffort,
        String continueSessionId
    ) throws Exception {
        JSONObject body = new JSONObject();
        body.put("task", task);
        if (continueSessionId != null && !continueSessionId.trim().isEmpty()) {
            body.put("session_id", continueSessionId.trim());
        }
        if (model != null && !model.trim().isEmpty()) body.put("model", model.trim());
        if (mode != null && !mode.trim().isEmpty()) body.put("mode", mode.trim());
        if (reasoningEffort != null && !reasoningEffort.trim().isEmpty()) body.put("reasoning_effort", reasoningEffort.trim());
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
            opts.inSampleSize = 4; // Light thumbnail RAM footprint (prevents OOM on 25-step replays)
            return BitmapFactory.decodeByteArray(bytes, 0, bytes.length, opts);
        } catch (Exception e) {
            return null;
        } finally {
            if (conn != null) conn.disconnect();
        }
    }

    /** Blocking SSE loop; run on a dedicated background thread. */
    public static void streamEvents(EventCallback cb, AtomicBoolean running) {
        while (running.get()) {
            HttpURLConnection conn = null;
            try {
                conn = (HttpURLConnection) new URL(DaemonManager.BASE_URL + "/api/events").openConnection();
                attachAuth(conn);
                conn.setConnectTimeout(3000);
                conn.setReadTimeout(0);
                conn.setRequestProperty("Accept", "text/event-stream");
                int code = conn.getResponseCode();
                if (code != 200) {
                    cb.onConnectionState(false);
                    sleepQuietly(1500);
                    continue;
                }
                cb.onConnectionState(true);
                try (BufferedReader br = new BufferedReader(
                    new InputStreamReader(conn.getInputStream(), StandardCharsets.UTF_8)
                )) {
                    String line;
                    while (running.get() && (line = br.readLine()) != null) {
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
                if (conn != null) conn.disconnect();
                cb.onConnectionState(false);
            }
            if (running.get()) {
                sleepQuietly(1500);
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
