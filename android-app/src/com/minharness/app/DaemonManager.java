package com.minharness.app;

import static com.minharness.app.DaemonProcess.q;

import android.content.Context;
import android.content.SharedPreferences;
import org.json.JSONObject;
import java.io.BufferedReader;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStreamReader;
import java.io.RandomAccessFile;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.util.concurrent.TimeUnit;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

public final class DaemonManager {
    public static final String DEFAULT_HOST = "127.0.0.1";
    public static final int DEFAULT_PORT = 18080;
    public static final int MIN_PORT = 1024;
    public static final int MAX_PORT = 65535;
    private static final String PREFS_NAME = "minharness_prefs";
    private static final String KEY_BIND_HOST = "daemon_bind_host";
    private static final String KEY_PORT = "daemon_port";
    private static final String KEY_TLS_ENABLED = "daemon_tls_enabled";
    private static final String KEY_TLS_CERT_PATH = "daemon_tls_cert_path";
    private static final long MAX_LOG_BYTES = 2 * 1024 * 1024; // 2MB log rotation cap

    private static volatile String currentHost = DEFAULT_HOST;
    private static volatile int currentPort = DEFAULT_PORT;
    private static volatile boolean currentTlsEnabled = false;
    private static volatile String currentTlsCertPath = "";
    private static volatile boolean initialized = false;
    private static volatile Boolean mountMasterSupported = null;

    public static synchronized void init(Context ctx) {
        if (ctx == null) return;
        SharedPreferences sp = ctx.getApplicationContext().getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        if (sp.contains(KEY_PORT) || sp.contains(KEY_BIND_HOST) || sp.contains(KEY_TLS_ENABLED)) {
            String host = normalizeHost(sp.getString(KEY_BIND_HOST, DEFAULT_HOST));
            int port = sp.getInt(KEY_PORT, DEFAULT_PORT);
            if (port < MIN_PORT || port > MAX_PORT) port = DEFAULT_PORT;
            currentHost = host;
            currentPort = port;
            if (sp.contains(KEY_TLS_ENABLED)) {
                currentTlsEnabled = sp.getBoolean(KEY_TLS_ENABLED, false);
                currentTlsCertPath = sp.getString(KEY_TLS_CERT_PATH, "").trim();
            } else {
                migrateTlsFromToml(ctx, sp);
            }
            initialized = true;
            HarnessApi.configureTlsPin(ctx.getApplicationContext());
            return;
        }
        // Fallback: migrate existing bind / tls_enabled / tls_cert_path from minharness.toml if present
        File cfg = getConfigFile(ctx);
        if (cfg.exists() && cfg.length() > 0 && cfg.length() < 256 * 1024) {
            try (FileInputStream fis = new FileInputStream(cfg)) {
                byte[] data = new byte[(int) cfg.length()];
                int n = fis.read(data);
                if (n > 0) {
                    String toml = new String(data, 0, n, StandardCharsets.UTF_8);
                    Matcher m = Pattern.compile("(?m)^\\s*bind\\s*=\\s*\"([^\"]+)\"").matcher(toml);
                    if (m.find()) {
                        String raw = m.group(1).trim();
                        int colon = raw.lastIndexOf(':');
                        if (colon > 0 && colon < raw.length() - 1) {
                            String h = normalizeHost(raw.substring(0, colon));
                            int p = Integer.parseInt(raw.substring(colon + 1).trim());
                            if (p >= MIN_PORT && p <= MAX_PORT) {
                                currentHost = h;
                                currentPort = p;
                                sp.edit().putString(KEY_BIND_HOST, h).putInt(KEY_PORT, p).apply();
                            }
                        }
                    }
                    Matcher tm = Pattern.compile("(?m)^\\s*tls_enabled\\s*=\\s*(true|false)").matcher(toml);
                    if (tm.find()) {
                        currentTlsEnabled = "true".equals(tm.group(1));
                        sp.edit().putBoolean(KEY_TLS_ENABLED, currentTlsEnabled).apply();
                    }
                    Matcher cm = Pattern.compile("(?m)^\\s*tls_cert_path\\s*=\\s*\"([^\"]*)\"").matcher(toml);
                    if (cm.find()) {
                        currentTlsCertPath = cm.group(1).trim();
                        sp.edit().putString(KEY_TLS_CERT_PATH, currentTlsCertPath).apply();
                    }
                }
            } catch (Exception ignored) {
            }
        }
        initialized = true;
        HarnessApi.configureTlsPin(ctx.getApplicationContext());
    }

    private static String normalizeHost(String raw) {
        if (raw == null) return DEFAULT_HOST;
        String t = raw.trim().replace("[", "").replace("]", "");
        if ("0.0.0.0".equals(t)) return "0.0.0.0";
        return DEFAULT_HOST;
    }

    public static String getBindHost() {
        return currentHost;
    }

    public static String getBindHost(Context ctx) {
        if (!initialized && ctx != null) init(ctx);
        return currentHost;
    }

    public static int getPort() {
        return currentPort;
    }

    public static int getPort(Context ctx) {
        if (!initialized && ctx != null) init(ctx);
        return currentPort;
    }

    public static String getBindAddr() {
        return currentHost + ":" + currentPort;
    }

    public static String getBindAddr(Context ctx) {
        if (!initialized && ctx != null) init(ctx);
        return currentHost + ":" + currentPort;
    }

    /** Always connect locally via loopback even when daemon binds 0.0.0.0 for LAN/Tailscale access. */
    public static String getClientBaseUrl() {
        return (currentTlsEnabled ? "https://127.0.0.1:" : "http://127.0.0.1:") + currentPort;
    }

    public static boolean isTlsEnabled() {
        return currentTlsEnabled;
    }

    public static String getTlsCertPath() {
        return currentTlsCertPath;
    }

    public static synchronized void setTlsConfig(Context ctx, boolean enabled, String certPath) {
        String cleanCert = certPath != null ? certPath.trim() : "";
        currentTlsEnabled = enabled;
        currentTlsCertPath = cleanCert;
        if (ctx != null) {
            SharedPreferences sp = ctx.getApplicationContext().getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
            sp.edit()
                .putBoolean(KEY_TLS_ENABLED, enabled)
                .putString(KEY_TLS_CERT_PATH, cleanCert)
                .apply();
            HarnessApi.configureTlsPin(ctx.getApplicationContext());
        }
    }

    private static void migrateTlsFromToml(Context ctx, SharedPreferences sp) {
        File cfg = getConfigFile(ctx);
        if (!cfg.exists() || cfg.length() == 0 || cfg.length() >= 256 * 1024) return;
        try (FileInputStream fis = new FileInputStream(cfg)) {
            byte[] data = new byte[(int) cfg.length()];
            int n = fis.read(data);
            if (n > 0) {
                String toml = new String(data, 0, n, StandardCharsets.UTF_8);
                Matcher tm = Pattern.compile("(?m)^\\s*tls_enabled\\s*=\\s*(true|false)").matcher(toml);
                if (tm.find()) {
                    currentTlsEnabled = "true".equals(tm.group(1));
                    sp.edit().putBoolean(KEY_TLS_ENABLED, currentTlsEnabled).apply();
                }
                Matcher cm = Pattern.compile("(?m)^\\s*tls_cert_path\\s*=\\s*\"([^\"]*)\"").matcher(toml);
                if (cm.find()) {
                    currentTlsCertPath = cm.group(1).trim();
                    sp.edit().putString(KEY_TLS_CERT_PATH, currentTlsCertPath).apply();
                }
            }
        } catch (Exception ignored) {
        }
    }

    public static File getTlsActiveFingerprintFile(Context ctx) {
        return new File(new File(getTrajectoriesDir(ctx), "tls"), "active.sha256");
    }

    public static File getTlsFingerprintFile(Context ctx) {
        return new File(new File(getTrajectoriesDir(ctx), "tls"), "cert.sha256");
    }

    public static File getTlsCertFile(Context ctx) {
        if (currentTlsCertPath != null && !currentTlsCertPath.isEmpty()) {
            return new File(currentTlsCertPath);
        }
        return new File(new File(getTrajectoriesDir(ctx), "tls"), "cert.pem");
    }

    public static synchronized void setServerBind(Context ctx, String host, int port) throws Exception {
        if (port < MIN_PORT || port > MAX_PORT) {
            throw new IllegalArgumentException("端口必须在 " + MIN_PORT + " ~ " + MAX_PORT + " 之间");
        }
        String cleanHost = normalizeHost(host);
        if (ctx != null) {
            SharedPreferences sp = ctx.getApplicationContext().getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
            sp.edit().putString(KEY_BIND_HOST, cleanHost).putInt(KEY_PORT, port).apply();
            updateBindInToml(ctx, cleanHost + ":" + port);
        }
        currentHost = cleanHost;
        currentPort = port;
        initialized = true;
    }

    private static void updateBindInToml(Context ctx, String bindAddr) {
        File cfg = getConfigFile(ctx);
        if (!cfg.exists() || cfg.length() > 512 * 1024) return;
        try (FileInputStream fis = new FileInputStream(cfg)) {
            byte[] buf = new byte[(int) cfg.length()];
            int n = fis.read(buf);
            if (n <= 0) return;
            String text = new String(buf, 0, n, StandardCharsets.UTF_8);
            String updated;
            Matcher m = Pattern.compile("(?m)^(\\s*bind\\s*=\\s*)\"[^\"]*\"").matcher(text);
            if (m.find()) {
                updated = m.replaceFirst("$1\"" + Matcher.quoteReplacement(bindAddr) + "\"");
            } else if (text.contains("[server]")) {
                updated = text.replace("[server]", "[server]\nbind = \"" + bindAddr + "\"");
            } else {
                updated = text + "\n[server]\nbind = \"" + bindAddr + "\"\n";
            }
            try (FileOutputStream fos = new FileOutputStream(cfg)) {
                fos.write(updated.getBytes(StandardCharsets.UTF_8));
            }
        } catch (Exception ignored) {
        }
    }

    public static File getConfigFile(Context ctx) {
        return new File(ctx.getFilesDir(), "minharness.toml");
    }

    public static File getAuthTokenFile(Context ctx) {
        return new File(ctx.getFilesDir(), ".auth_token");
    }

    public static File getLogFile(Context ctx) {
        return new File(ctx.getFilesDir(), "daemon.log");
    }

    public static File getPidFile(Context ctx) {
        return new File(ctx.getFilesDir(), "daemon.pid");
    }

    public static File getTrajectoriesDir(Context ctx) {
        File dir = new File(ctx.getFilesDir(), "trajectories");
        if (!dir.exists()) {
            dir.mkdirs();
        }
        return dir;
    }

    public static File getBinaryFile(Context ctx) {
        return new File(ctx.getApplicationInfo().nativeLibraryDir, "libminharness.so");
    }

    /**
     * Detect whether the running local daemon was launched from an older/replaced APK binary
     * so MainActivity can restart it seamlessly after an APK upgrade.
     */
    public static boolean isRunningDaemonOutdated(Context ctx, JSONObject status) {
        if (status == null) return false;
        File bin = getBinaryFile(ctx);
        if (!bin.exists()) return false;

        String runningBin = status.optString("daemon_binary", "").trim();
        if (runningBin.isEmpty() || runningBin.contains("(deleted)")) {
            return true;
        }
        try {
            String expected = bin.getCanonicalPath();
            String normalizedRunning = new File(runningBin).getCanonicalPath();
            if (!expected.equals(normalizedRunning)) {
                return true;
            }
        } catch (Exception e) {
            if (!bin.getAbsolutePath().equals(runningBin)) {
                return true;
            }
        }

        long runningSize = status.optLong("daemon_binary_size", -1L);
        if (runningSize > 0 && bin.length() != runningSize) {
            return true;
        }
        long runningMtime = status.optLong("daemon_binary_mtime_ms", -1L);
        if (runningMtime > 0 && Math.abs(bin.lastModified() - runningMtime) > 2000L) {
            return true;
        }
        return false;
    }

    /**
     * Get or generate a cryptographically random 256-bit local API bearer token stored in
     * app-private storage (0600, owned by this app's UID) so no third-party Android app can read it.
     */
    public static synchronized String getOrCreateAuthToken(Context ctx) {
        File f = getAuthTokenFile(ctx);
        if (f.exists() && f.length() >= 32) {
            try (FileInputStream fis = new FileInputStream(f)) {
                byte[] buf = new byte[(int) Math.min(f.length(), 256)];
                int n = fis.read(buf);
                if (n > 0) {
                    String tok = new String(buf, 0, n, StandardCharsets.UTF_8).trim();
                    if (tok.length() >= 32) {
                        return tok;
                    }
                }
            } catch (Exception ignored) {
            }
        }
        byte[] rnd = new byte[32];
        new SecureRandom().nextBytes(rnd);
        StringBuilder sb = new StringBuilder(64);
        for (byte b : rnd) {
            sb.append(String.format("%02x", b & 0xff));
        }
        String token = sb.toString();
        try (FileOutputStream fos = new FileOutputStream(f)) {
            fos.write((token + "\n").getBytes(StandardCharsets.UTF_8));
        } catch (Exception ignored) {
        }
        f.setReadable(false, false);
        f.setReadable(true, true);
        f.setWritable(false, false);
        f.setWritable(true, true);
        return token;
    }

    public static void ensureDefaultConfig(Context ctx) throws Exception {
        init(ctx);
        File cfg = getConfigFile(ctx);
        if (cfg.exists() && cfg.length() > 10) {
            return;
        }
        File trajDir = getTrajectoriesDir(ctx);
        String toml =
            "[model]\n" +
            "base_url = \"https://api.deepseek.com\"\n" +
            "model = \"deepseek-flash\"\n" +
            "reasoning_effort = \"high\"\n" +
            "provider_dialect = \"auto\"\n" +
            "api_key = \"\"\n" +
            "temperature = 0.1\n" +
            "max_tokens = 16384\n" +
            "timeout_secs = 120\n\n" +
            "[device]\n" +
            "transport = \"local\"\n" +
            "serial = \"\"\n" +
            "use_root = true\n" +
            "text_input = \"auto\"\n" +
            "capture_screenshots = true\n" +
            "enable_dex_bridge = true\n" +
            "command_timeout_secs = 25\n" +
            "github_proxy = \"\"\n\n" +
            "[agent]\n" +
            "max_steps = 40\n" +
            "settle_delay_ms = 650\n" +
            "stuck_threshold = 2\n" +
            "include_shell_tool = true\n" +
            "enable_vision = false\n" +
            "enable_streaming = true\n" +
            "max_sessions = 60\n" +
            "data_dir = \"" + trajDir.getAbsolutePath().replace("\\", "\\\\") + "\"\n\n" +
            "[policy]\n" +
            "mode = \"safe_gui\"\n" +
            "enable_volume_killswitch = true\n" +
            "full_auto_protect_payments = true\n" +
            "extra_sensitive_keywords = []\n\n" +
            "[server]\n" +
            "bind = \"" + getBindAddr(ctx) + "\"\n\n" +
            "[dev]\n" +
            "enabled = true\n" +
            "sdk_dir = \"/data/local/tmp/mh-sdk\"\n" +
            "projects_dir = \"/data/local/tmp/mh-projects\"\n" +
            "build_timeout_secs = 180\n";
        try (FileOutputStream fos = new FileOutputStream(cfg)) {
            fos.write(toml.getBytes(StandardCharsets.UTF_8));
        }
    }

    public static boolean checkRoot() {
        try {
            String out = execSu("id -u");
            return "0".equals(out.trim());
        } catch (Exception e) {
            return false;
        }
    }

    private static final Object lifecycleLock = new Object();

    public static String startDaemon(Context ctx) throws Exception {
        synchronized (lifecycleLock) {
            return startLocked(ctx);
        }
    }

    private static String startLocked(Context ctx) throws Exception {
        ensureDefaultConfig(ctx);
        String token = getOrCreateAuthToken(ctx);
        HarnessApi.setAuthToken(token);

        File bin = getBinaryFile(ctx);
        if (!bin.exists()) {
            throw new IllegalStateException("找不到内置 Rust 引擎: " + bin.getAbsolutePath());
        }
        if (!checkRoot()) {
            throw new IllegalStateException("未获取 Root 权限，请先在 KernelSU 管理器中为 MinHarness 授予超级用户权限");
        }

        File cfg = getConfigFile(ctx);
        File tokFile = getAuthTokenFile(ctx);
        File log = getLogFile(ctx);
        File pid = getPidFile(ctx);
        File traj = getTrajectoriesDir(ctx);

        stopOwned(ctx);
        HarnessApi.invalidateTlsPin();
        String bindAddr = getBindAddr(ctx);
        try (java.net.ServerSocket probe = new java.net.ServerSocket()) {
            probe.setReuseAddress(true);
            probe.bind(new java.net.InetSocketAddress(getBindHost(ctx), getPort(ctx)));
        } catch (java.io.IOException e) {
            throw new IllegalStateException("无法绑定 " + bindAddr + "，请检查端口是否已被占用", e);
        }

        // Rotate oversized daemon log so it never consumes unlimited storage
        if (log.exists() && log.length() > MAX_LOG_BYTES) {
            File oldLog = new File(ctx.getFilesDir(), "daemon.log.old");
            if (oldLog.exists()) oldLog.delete();
            log.renameTo(oldLog);
        }

        String cmd =
            "[ ! -L " + q(pid.getAbsolutePath()) + " ] || exit 1; " +
            "chmod 755 " + q(bin.getAbsolutePath()) + " 2>/dev/null || true; " +
            "mkdir -p " + q(traj.getAbsolutePath()) + "; " +
            "echo '=== MinHarness daemon launch ===' >> " + q(log.getAbsolutePath()) + "; " +
            "MH_TRANSPORT=local MH_DATA_DIR=" + q(traj.getAbsolutePath()) + " " +
            "nohup " + q(bin.getAbsolutePath()) + " --config " + q(cfg.getAbsolutePath()) +
            " --transport local serve --bind " + q(bindAddr) +
            " --auth-token-file " + q(tokFile.getAbsolutePath()) +
            " >> " + q(log.getAbsolutePath()) + " 2>&1 </dev/null & " +
            "PID=$!; echo $PID > " + q(pid.getAbsolutePath()) + "; " +
            "echo -900 > /proc/$PID/oom_score_adj 2>/dev/null || true; " +
            "echo $PID";

        String startedPid = execSu(cmd).trim();
        HarnessApi.configureTlsPin(ctx.getApplicationContext());

        for (int i = 0; i < 25; i++) {
            HarnessApi.configureTlsPin(ctx.getApplicationContext());
            if (HarnessApi.isAlive() && startedPid.equals(
                    String.valueOf(HarnessApi.getStatus().optInt("daemon_pid", -1)))) {
                return "引擎已就绪 (PID " + startedPid + ")";
            }
            Thread.sleep(150);
        }
        throw new IllegalStateException("引擎启动超时，日志如下:\n" + readLogTail(ctx, 1200));
    }

    private static void stopOwned(Context ctx) throws Exception {
        execSu(DaemonProcess.stopCommand(ctx.getPackageName(), getBinaryFile(ctx).getAbsolutePath(),
                getConfigFile(ctx).getAbsolutePath(), getAuthTokenFile(ctx).getAbsolutePath(),
                getPidFile(ctx).getAbsolutePath()));
    }

    public static void stopDaemon(Context ctx) {
        synchronized (lifecycleLock) {
            try {
                stopOwned(ctx);
            } catch (Exception e) {
                android.util.Log.w("MinHarness", "无法确认本实例引擎已停止", e);
            }
        }
    }

    public static String readLogTail(Context ctx, int maxBytes) {
        File log = getLogFile(ctx);
        if (!log.exists()) {
            return "(暂无日志)";
        }
        try (RandomAccessFile raf = new RandomAccessFile(log, "r")) {
            long len = raf.length();
            long start = Math.max(0, len - maxBytes);
            raf.seek(start);
            byte[] buf = new byte[(int) (len - start)];
            raf.readFully(buf);
            String raw = new String(buf, StandardCharsets.UTF_8);
            return raw.replaceAll("\u001B\\[[;\\d]*[ -/]*[@-~]", "");
        } catch (Exception e) {
            return "读取日志失败: " + e.getMessage();
        }
    }

    private static synchronized boolean supportsMountMaster() {
        if (mountMasterSupported != null) {
            return mountMasterSupported;
        }
        try {
            String out = execSuArgs(new String[]{"su", "-M", "-c", "id -u"}, 5).trim();
            mountMasterSupported = "0".equals(out);
        } catch (Exception e) {
            mountMasterSupported = false;
        }
        return mountMasterSupported;
    }

    public static String execSu(String command) throws Exception {
        String[] args = supportsMountMaster()
            ? new String[]{"su", "-M", "-c", command}
            : new String[]{"su", "-c", command};
        return execSuArgs(args, 15);
    }

    private static String execSuArgs(String[] args, int timeoutSecs) throws Exception {
        Process proc = new ProcessBuilder(args)
            .redirectErrorStream(true)
            .start();
        StringBuilder sb = new StringBuilder();
        Thread reader = new Thread(() -> {
            try (BufferedReader br = new BufferedReader(new InputStreamReader(proc.getInputStream(), StandardCharsets.UTF_8))) {
                String line;
                while ((line = br.readLine()) != null) {
                    sb.append(line).append('\n');
                }
            } catch (Exception ignored) {
            }
        });
        reader.start();
        boolean finished = proc.waitFor(timeoutSecs, TimeUnit.SECONDS);
        if (!finished) {
            proc.destroyForcibly();
            throw new IllegalStateException("su 命令执行超时（" + timeoutSecs + "秒），请检查 KernelSU 超级用户授权");
        }
        reader.join(1000);
        int code = proc.exitValue();
        if (code != 0) {
            throw new IllegalStateException("su 命令退出码 " + code + ": " + sb.toString().trim());
        }
        return sb.toString();
    }

}
